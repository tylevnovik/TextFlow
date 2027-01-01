// Adapted from di404/lvdou-tts src/lvdou.cpp @ 385eb2d0e4ef8729466e5b89a149e0821aef1f89.
// Copyright (c) 2026-2027 di404. MIT, see tools/native-dist/licenses/LVDOU.txt.
// Linked into textflow-infer only. One verified model per worker thread.
// 绿豆 TTS 推理引擎：拼音 -> 24 kHz 波形。单文件，无第三方依赖。
// 结构与 lvdou/model.py、lvdou/dsp.py 一一对应，数值由 scripts/parity.py 核对。
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <new>

static constexpr int SR = 24000, HOP = 256, SUB = 128, WIN = 512, N = 1024, BINS = N / 2 + 1;
static constexpr int VOCAB = 67, NBRK = 6, NTONE = 6;
static constexpr double PI = 3.14159265358979323846;
enum { ID_BOS = 1, ID_EOS = 2, ID_PAU = 5, ID_Q = 6, ID_EX = 7 };

// ---- 内存：合成过程中的缓冲统一登记，结束时一次释放 ----
struct Arena {
    void* p[256]; int n = 0;
    template <class T> T* get(size_t c) {
        if (n == 256) throw std::bad_alloc();
        T* q = (T*)std::malloc(c * sizeof(T) + 16);
        if (!q) throw std::bad_alloc();
        std::memset((void*)q, 0, c * sizeof(T) + 16);
        p[n++] = q; return q;
    }
    ~Arena() { while (n) std::free(p[--n]); }
};

// ---- 自适应二进制算术解码 ----
struct Bit { uint16_t p = 32768, n = 0; };
struct Dec {
    const uint8_t *b, *e; uint32_t range = 0xFFFFFFFFu, code = 0;
    Dec(const uint8_t* s, const uint8_t* t) : b(s), e(t) { for (int i = 0; i < 4; i++) code = code << 8 | next(); }
    uint32_t next() { return b < e ? *b++ : 0; }
    int bit(uint32_t p0) {
        uint32_t bound = (range >> 16) * p0; int r;
        if (code < bound) { range = bound; r = 0; } else { code -= bound; range -= bound; r = 1; }
        while (range < (1u << 24)) { range <<= 8; code = code << 8 | next(); }
        return r;
    }
    int bit(Bit& c) {
        int r = bit((uint32_t)c.p);
        int p = c.p, d = c.n + 2;
        p += r ? -(p / d) : (65536 - p) / d;
        c.p = (uint16_t)(p < 64 ? 64 : p > 65472 ? 65472 : p);
        if (c.n < 254) c.n++;
        return r;
    }
};
struct IntCoder {  // 小范围整数用一元码，大范围用自适应位长加原始尾数
    Bit z, s, u[16];
    int get(Dec& d, int q) {
        if (!d.bit(z)) return 0;
        int neg = d.bit(s), m = 1;
        if (q <= 15) { while (m < q && d.bit(u[m])) m++; }
        else {
            int k = 0; while (k < 8 && d.bit(u[k])) k++;
            for (int i = 0; i < k; i++) m = m << 1 | d.bit(32768u);
        }
        return neg ? -m : m;
    }
};

struct Block { float *dw, *w1, *w2, *g, *b, *b1; };
struct Model {
    int d, h, enc, pit, dec, dp, kh, kn, kp, ke, kd, bits;
    float *e_ph, *e_tone, *e_brk, *e_prev, *dur_w, *dur_b, *p_in, *p_pos, *p_out, *p_b, *d_pos, *out, *out_b, *phase, *nmod;
    Block blk[32];
};

static thread_local Arena weights;
static float* tensor(Dec& dc, int rows, int cols, int bits) {
    float* w = weights.get<float>((size_t)rows * cols);
    if (!w) return nullptr;
    IntCoder ci, cs; int q = (1 << (bits - 1)) - 1, e = -40;
    for (int r = 0; r < rows; r++) {
        e += cs.get(dc, 255);
        float st = (float)std::exp((double)e * 0.125 * 0.6931471805599453);
        for (int c = 0; c < cols; c++) w[r * cols + c] = st * (float)ci.get(dc, q);
    }
    return w;
}
static bool load(Model& M, const uint8_t* b, int len) {
    if (len < 24 || std::memcmp(b, "LVD2", 4)) return false;
    int* f[] = {&M.d,&M.h,&M.enc,&M.pit,&M.dec,&M.dp,&M.kh,&M.kn,&M.kp,&M.ke,&M.kd,&M.bits};
    for (int i = 0; i < 12; i++) *f[i] = b[4 + i];
    int nb = M.enc + M.pit + M.dec, B = M.bits;
    if (nb > 32 || !M.d || !M.h) return false;
    auto mx = [&](int x) { return x > B ? x : B; };
    Dec dc(b + 16, b + len); int d = M.d, dp = M.dp, K = M.kh + M.kn + M.kp;
    M.e_ph = tensor(dc, VOCAB, d, mx(5)); M.e_tone = tensor(dc, NTONE, d, mx(6));
    M.e_brk = tensor(dc, NBRK, d, mx(6)); M.e_prev = tensor(dc, NBRK, d, mx(6));
    M.dur_w = tensor(dc, 1, d, mx(8)); M.dur_b = tensor(dc, 1, 1, 8);
    M.p_in = tensor(dc, dp, d, B); M.p_pos = tensor(dc, dp, 4, mx(6));
    M.p_out = tensor(dc, 1, dp, mx(8)); M.p_b = tensor(dc, 1, 1, 8);
    M.d_pos = tensor(dc, d, 5, mx(6)); M.out = tensor(dc, K, d, mx(6)); M.out_b = tensor(dc, 1, K, 8);
    for (int i = 0; i < nb; i++) {
        bool p = i >= M.enc && i < M.enc + M.pit;
        int D = p ? dp : d, H = p ? 2 * dp : M.h, k = i < M.enc ? M.ke : M.kd;
        M.blk[i] = { tensor(dc, D, k, mx(5)), tensor(dc, H, D, B), tensor(dc, D, H, B), tensor(dc, 1, D, 8), tensor(dc, 1, D, 8), tensor(dc, 1, H, 8) };
    }
    M.phase = tensor(dc, 1, 16, 8); M.nmod = tensor(dc, 1, 2, 8);
    return M.nmod != nullptr;
}

// ---- 网络 ----
static inline float dot(const float* a, const float* b, int n) {
    float s0 = 0, s1 = 0, s2 = 0, s3 = 0; int i = 0;
    for (; i + 4 <= n; i += 4) { s0 += a[i] * b[i]; s1 += a[i + 1] * b[i + 1]; s2 += a[i + 2] * b[i + 2]; s3 += a[i + 3] * b[i + 3]; }
    for (; i < n; i++) s0 += a[i] * b[i];
    return s0 + s1 + s2 + s3;
}
static void run_block(const Block& B, float* x, int T, int d, int h, int k, int dil, float* tmp, float* hid) {
    for (int t = 0; t < T; t++) {
        float* y = tmp + t * d; double e = 0;
        for (int c = 0; c < d; c++) y[c] = 0;
        for (int j = 0; j < k; j++) {
            int s = t + (j - k / 2) * dil; if (s < 0 || s >= T) continue;
            const float* xs = x + s * d;
            for (int c = 0; c < d; c++) y[c] += B.dw[c * k + j] * xs[c];
        }
        for (int c = 0; c < d; c++) e += (double)y[c] * y[c];
        float n = (float)(1.0 / std::sqrt(e / d + 1e-5));
        for (int c = 0; c < d; c++) y[c] = y[c] * n * B.g[c] + B.b[c];
    }
    for (int t = 0; t < T; t++) {
        const float* y = tmp + t * d; float* xo = x + t * d;
        for (int i = 0; i < h; i++) { float v = dot(B.w1 + i * d, y, d) + B.b1[i]; hid[i] = v > 0 ? v : 0; }
        for (int c = 0; c < d; c++) xo[c] += dot(B.w2 + c * h, hid, h);
    }
}

// ---- FFT（复数基 2，长度 1024）----
struct FFT {
    float c[N / 2], s[N / 2]; uint16_t rev[N];
    void init() {
        for (int i = 0; i < N / 2; i++) { c[i] = (float)std::cos(2 * PI * i / N); s[i] = (float)-std::sin(2 * PI * i / N); }
        for (int i = 0; i < N; i++) { int r = 0; for (int b = 0; b < 10; b++) r |= ((i >> b) & 1) << (9 - b); rev[i] = (uint16_t)r; }
    }
    void run(float* re, float* im) const {
        for (int i = 0; i < N; i++) { int j = rev[i]; if (j > i) { float a = re[i]; re[i] = re[j]; re[j] = a; a = im[i]; im[i] = im[j]; im[j] = a; } }
        for (int L = 1, st = N / 2; L < N; L <<= 1, st >>= 1)
            for (int i = 0; i < N; i += 2 * L)
                for (int k = 0; k < L; k++) {
                    float wr = c[k * st], wi = s[k * st]; int a = i + k, b = a + L;
                    float xr = re[b] * wr - im[b] * wi, xi = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - xr; im[b] = im[a] - xi; re[a] += xr; im[a] += xi;
                }
    }
};

struct Rng {
    uint32_t x = 0x9E3779B9u; float spare = 0; bool has = false;
    double u() { x ^= x << 13; x ^= x >> 17; x ^= x << 5; return (x + 0.5) / 4294967296.0; }
    float gauss() {
        if (has) { has = false; return spare; }
        double r = std::sqrt(-2.0 * std::log(u())), a = 2 * PI * u();
        spare = (float)(r * std::sin(a)); has = true; return (float)(r * std::cos(a));
    }
};

static void interp_table(int k, int* idx, float* w) {
    double top = 2595 * std::log10(1 + SR / 2 / 700.0); int i = 1;
    auto hz = [&](int j) { return 700 * (std::pow(10.0, top * j / (k - 1) / 2595) - 1); };
    for (int b = 0; b < BINS; b++) {
        double f = (double)b * SR / N;
        while (i < k - 1 && hz(i) <= f) i++;
        double a = (f - hz(i - 1)) / (hz(i) - hz(i - 1));
        idx[b] = i - 1; w[b] = (float)(a < 0 ? 0 : a > 1 ? 1 : a);
    }
}

// 把频谱包络沿频率拉伸：a > 1 相当于声道变短。
static void warp(float* x, float a, float* tmp) {
    for (int k = 0; k < BINS; k++) {
        float p = k / a; if (p > BINS - 1.001f) p = BINS - 1.001f;
        int i = (int)p; float w = p - i; tmp[k] = x[i] * (1 - w) + x[i + 1] * w;
    }
    std::memcpy(x, tmp, BINS * sizeof(float));
}
// 声带和气流两路声音分别写进 out_h、out_n。tract 是每帧的声道长度系数，可以为空。
static void vocode(const Model& M, const float* lf0, const float* env, int T, const float* ext_noise, const float* tract, float* out_h, float* out_n, uint32_t seed = 0x9E3779B9u) {
    Arena A; int n = T * HOP, K = M.kh + M.kn + M.kp;
    float *pul = A.get<float>(n + WIN), *noi = A.get<float>(n + WIN), *lg = A.get<float>(BINS * 2), *f0 = A.get<float>(T + 1);
    FFT* F = A.get<FFT>(1); F->init(); Rng rng; rng.x = seed;
    for (int t = 0; t < T; t++) f0[t] = 220.0f * std::exp(lf0[t]);
    f0[T] = f0[T - 1];
    double depth = 0.9 / (1 + std::exp(-(double)M.nmod[0])), off = M.nmod[1], ph0 = 0;
    for (int t = 0; t < T; t++) {
        double a = f0[t], df = f0[t + 1] - a;
        for (int i = 0; i < HOP; i++) {
            double ph = ph0 + (a * i + df * i * (i - 1) / (2 * HOP)) / SR; ph -= std::floor(ph);
            double h = 0.48 * SR / (a + df * i / HOP), nh = std::floor(h), d = ph > 0.5 ? ph - 1 : ph, s = 2 * std::sin(PI * d);
            double dk = std::fabs(s) < 1e-4 ? nh : std::sin(2 * PI * (nh + 0.5) * d) / s - 0.5;
            int j = t * HOP + i;
            pul[j] = (float)((dk + (h - nh) * std::cos(2 * PI * (nh + 1) * d)) * std::sqrt(2 / h));
            noi[j] = (float)((ext_noise ? ext_noise[j] : rng.gauss()) * (1 + depth * std::cos(2 * PI * ph + off)));
        }
        ph0 += (a * HOP + df * (HOP - 1) / 2.0) / SR; ph0 -= std::floor(ph0);
    }
    int *ih = A.get<int>(BINS), *in = A.get<int>(BINS);
    float *wh = A.get<float>(BINS), *wn = A.get<float>(BINS), *gp = A.get<float>(BINS), *ex = A.get<float>(BINS), *win = A.get<float>(WIN);
    float *re = A.get<float>(N), *im = A.get<float>(N), *xr = A.get<float>(N), *xi = A.get<float>(N), *yr = A.get<float>(N), *yi = A.get<float>(N), *fr = A.get<float>(K), *sf = A.get<float>(M.kp * BINS + 1);
    interp_table(M.kh, ih, wh); interp_table(M.kn, in, wn);
    for (int b = 0; b < BINS; b++) { double s = 0; for (int q = 1; q <= 16; q++) s += M.phase[q - 1] * std::sin(q * PI * b / (N / 2)) / (1 + q / 4.0); gp[b] = (float)s; }
    for (int q = 1; q <= M.kp; q++) for (int b = 0; b < BINS; b++) sf[(q - 1) * BINS + b] = (float)(std::sin(q * PI * b / (N / 2)) / (1 + q / 4.0));
    for (int i = 0; i < WIN; i++) win[i] = (float)(0.25 - 0.25 * std::cos(2 * PI * i / WIN));
    for (int i = 0; i < n; i++) out_h[i] = out_n[i] = 0;
    for (int m = 0; m <= 2 * T; m++) {
        int i0 = m ? (m - 1) >> 1 : -1; float w = m & 1 ? 0.0f : 0.5f;
        int a = i0 < 0 ? 0 : i0 > T - 1 ? T - 1 : i0, b = i0 + 1 > T - 1 ? T - 1 : i0 + 1;
        for (int k = 0; k < K; k++) fr[k] = env[a * K + k] * (1 - w) + env[b * K + k] * w;
        float *lh = lg, *ln = lg + BINS;
        for (int k = 0; k < BINS; k++) {
            lh[k] = fr[ih[k]] * (1 - wh[k]) + fr[ih[k] + 1] * wh[k];
            ln[k] = fr[M.kh + in[k]] * (1 - wn[k]) + fr[M.kh + in[k] + 1] * wn[k];
        }
        if (tract) {
            float al = tract[a] * (1 - w) + tract[b] * w;
            if (al != 1.0f) { warp(lh, al, ex); warp(ln, al, ex); }
        }
        const float* fp = fr + M.kh + M.kn;
        for (int k = 0; k < BINS; k++) ex[k] = gp[k];
        for (int q = 0; q < M.kp; q++) for (int k = 0; k < BINS; k++) ex[k] += fp[q] * sf[q * BINS + k];
        // 两个实偶谱合并成一次复数变换，求倒谱后折叠成最小相位
        for (int k = 0; k < N; k++) { int q = k < BINS ? k : N - k; re[k] = lh[q] / N; im[k] = ln[q] / N; }
        F->run(re, im);
        for (int k = 1; k < N / 2; k++) { re[k] *= 2; im[k] *= 2; re[N - k] = 0; im[N - k] = 0; }
        F->run(re, im);
        for (int i = 0; i < N; i++) {
            int j = m * SUB - 2 * SUB + i; bool in_ = i < WIN && j >= 0 && j < n;
            xr[i] = in_ ? pul[j] * win[i] : 0; xi[i] = in_ ? noi[j] * win[i] : 0;
        }
        F->run(xr, xi);
        for (int k = 0; k < BINS; k++) {
            int q = (N - k) & (N - 1);
            // re/im 是两个实序列的合并谱：各自的虚部就是相位
            float ph = 0.5f * (im[k] - im[q]) + ex[k], pn = -0.5f * (re[k] - re[q]);
            float ar = 0.5f * (xr[k] + xr[q]), ai = 0.5f * (xi[k] - xi[q]), br = 0.5f * (xi[k] + xi[q]), bi = -0.5f * (xr[k] - xr[q]);
            auto cl = [](float v) { return v < -14 ? -14.0f : v > 6 ? 6.0f : v; };
            float gh = std::exp(cl(lh[k])), gn = std::exp(cl(ln[k]));
            float hr = gh * std::cos(ph), hi = gh * std::sin(ph), nr = gn * std::cos(pn), ni = gn * std::sin(pn);
            float Hr = ar * hr - ai * hi, Hi = ar * hi + ai * hr, Nr = br * nr - bi * ni, Ni = br * ni + bi * nr;
            if (k == 0 || k == N / 2) Hi = Ni = 0;
            // 两个实信号合并成 h + i·n 做一次逆变换；写成共轭后用正变换计算，结果是 h - i·n
            yr[k] = (Hr - Ni) / N; yi[k] = -(Hi + Nr) / N;
            if (k && k < N / 2) { yr[N - k] = (Hr + Ni) / N; yi[N - k] = (Hi - Nr) / N; }
        }
        F->run(yr, yi);
        for (int i = 0; i < N; i++) { int j = m * SUB - 2 * SUB + i; if (j >= 0 && j < n) { out_h[j] += yr[i]; out_n[j] -= yi[i]; } }
    }
}

// ---- 拼音解析，规则与 lvdou/frontend.py 相同 ----
static const char* const SYMS[VOCAB] = {
    "<pad>", "<bos>", "<eos>", "<sp>", "<unk>", "_", "?", "!", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "j", "q", "x",
    "zh", "ch", "sh", "r", "z", "c", "s", "a", "o", "e", "i", "u", "v", "er", "ix", "iy", "ai", "ei", "ao", "ou", "ia", "ie", "ua", "uo", "ve",
    "iao", "iou", "uai", "uei", "an", "en", "in", "vn", "ian", "uan", "van", "uen", "ang", "eng", "ing", "ong", "iang", "uang", "iong", "ueng" };
static const char* const ZERO[][2] = {
    {"yi", "i"}, {"yin", "in"}, {"ying", "ing"}, {"ya", "ia"}, {"yo", "uo"}, {"ye", "ie"}, {"yai", "ai"}, {"yao", "iao"}, {"you", "iou"}, {"yan", "ian"},
    {"yang", "iang"}, {"yong", "iong"}, {"wu", "u"}, {"wa", "ua"}, {"wo", "uo"}, {"wai", "uai"}, {"wei", "uei"}, {"wan", "uan"}, {"wen", "uen"},
    {"wang", "uang"}, {"weng", "ueng"}, {"yu", "v"}, {"yue", "ve"}, {"yuan", "van"}, {"yun", "vn"}, {"ng", "eng"}, {"hng", "eng"}, {"m", "en"}, {"n", "en"}, {"hm", "en"} };
static const char* const NORM[][2] = { {"iu", "iou"}, {"ui", "uei"}, {"un", "uen"}, {"ue", "ve"}, {"io", "uo"}, {"ng", "eng"}, {"m", "en"}, {"n", "en"} };
static bool eq(const char* a, const char* b) { return !std::strcmp(a, b); }
static int sym(const char* s, int lo) { for (int i = lo; i < VOCAB; i++) if (eq(SYMS[i], s)) return i; return -1; }
static bool split(const char* s, int& ini, int& fin) {
    ini = -1;
    for (auto& z : ZERO) if (eq(s, z[0])) { fin = sym(z[1], 29); return true; }
    const char* f = s;
    for (int pass = 2; pass && ini < 0; pass--)
        for (int i = 8; i < 29; i++) { int n = (int)std::strlen(SYMS[i]); if (n == pass && (int)std::strlen(s) > n && !std::memcmp(s, SYMS[i], n)) { ini = i; f = s + n; break; } }
    char c = ini >= 0 ? SYMS[ini][0] : 0; bool jqx = c == 'j' || c == 'q' || c == 'x', h2 = ini >= 0 && SYMS[ini][1];
    if (jqx && f[0] == 'u') { if (eq(f, "u")) f = "v"; else if (eq(f, "ue")) f = "ve"; else if (eq(f, "uan")) f = "van"; else if (eq(f, "un")) f = "vn"; }
    if (eq(f, "i") && (h2 || c == 'r')) f = "iy";
    else if (eq(f, "i") && (c == 'z' || c == 'c' || c == 's')) f = "ix";
    else for (auto& z : NORM) if (eq(f, z[0])) { f = z[1]; break; }
    fin = sym(f, 29); return fin >= 0;
}
static int parse(const char* s, int* ids, int* tones, int* brk) {
    int n = 0, start = 0, endp = 0;
    auto push = [&](int i, int t, int b) { ids[n] = i; tones[n] = t; brk[n++] = b; };
    push(ID_BOS, 0, 5);
    while (*s) {
        char c = *s;
        if (c == '_' || c == '?' || c == '!' || c == ',' || c == '.' || c == ';') {
            endp = c == '?' ? ID_Q : c == '!' ? ID_EX : 0; s++;
            if (ids[n - 1] != ID_BOS && ids[n - 1] != ID_PAU) { for (int i = start; i < n; i++) brk[i] = 3; push(ID_PAU, 0, 3); }
            continue;
        }
        char b[12]; int k = 0;
        for (;; s++) {
            c = *s; if (c >= 'A' && c <= 'Z') c += 32;
            if ((uint8_t)c == 0xC3 && ((uint8_t)s[1] == 0xBC || (uint8_t)s[1] == 0x9C)) { s++; c = 'v'; }
            if (c == ':' && k && b[k - 1] == 'u') { b[k - 1] = 'v'; continue; }
            if (c < 'a' || c > 'z') break;
            if (k < 11) b[k++] = c;
        }
        b[k] = 0; if (!k) { s++; continue; }
        int tone = *s >= '1' && *s <= '5' ? *s++ - '0' : 5, ini, fin;
        bool er = k > 2 && b[k - 1] == 'r'; if (er) b[k - 1] = 0;
        if (!split(b, ini, fin)) continue;
        endp = 0; start = n;
        if (ini >= 0) push(ini, tone, 5);
        push(fin, tone, 5); if (er) push(35, 5, 5);
    }
    if (n < 2) return 0;
    if (ids[n - 1] == ID_PAU) n--;
    for (int i = start; i < n; i++) brk[i] = 4;
    if (endp) push(endp, 0, 4);
    push(ID_EOS, 0, 4);
    return n;
}

// 合成分三步，每一步的结果都可以在下一步之前修改：
// plan 决定读音和每个音素的时长，pitch 决定每帧音高，render 决定音色并生成波形。
struct Job {
    int L = 0, T = 0, *ids = nullptr, *tones = nullptr, *dur = nullptr, *ix = nullptr;
    float *x = nullptr, *len = nullptr, *pos = nullptr;
    float *lf0 = nullptr;  // 实际发声的音高，单位是相对 220 Hz 的自然对数
    float *net = nullptr;  // 音色网络看到的音高。变声时保持原样，音色才不会超出训练范围
    float *tract = nullptr, *env = nullptr, *h = nullptr, *n = nullptr;
};
static bool plan(const Model& M, Job& J, Arena& A, const char* text) {
    int cap = (int)std::strlen(text) * 3 + 8, d = M.d;
    J.ids = A.get<int>(cap); J.tones = A.get<int>(cap); int* brk = A.get<int>(cap);
    if (!brk) return false;
    int L = J.L = parse(text, J.ids, J.tones, brk); if (!L) return false;
    float *x = J.x = A.get<float>(L * d), *hid = A.get<float>(M.h), *tmp = A.get<float>(L * d);
    J.len = A.get<float>(L); J.dur = A.get<int>(L); if (!J.dur) return false;
    for (int i = 0; i < L; i++) {
        const float *a = M.e_ph + J.ids[i] * d, *b = M.e_tone + J.tones[i] * d, *c = M.e_brk + brk[i] * d, *p = M.e_prev + (i ? brk[i - 1] : 4) * d;
        for (int k = 0; k < d; k++) x[i * d + k] = a[k] + b[k] + c[k] + p[k];
    }
    for (int l = 0; l < M.enc; l++) run_block(M.blk[l], x, L, d, M.h, M.ke, 1 + l % 3, tmp, hid);
    for (int i = 0; i < L; i++) J.len[i] = std::expm1(dot(M.dur_w, x + i * d, d) + M.dur_b[0]);
    return true;
}
// 用 plan 算出的长度除以语速，取整成帧数
// A clause starts slightly slower, moves along in the middle and lets
// its final syllable settle. Preserve the predicted relative phone lengths.
static void set_speed(Job& J, float speed, bool narration) {
    double acc = 0; int last = 0;
    int start = 0, end = 0;
    for (int i = 0; i < J.L; i++) {
        double v = (double)J.len[i] / speed;
        if (narration) {
            if (J.ids[i] == ID_PAU) v *= 0.78;
            else {
                if (i >= end) {
                    start = i;
                    end = i + 1;
                    while (end < J.L && J.ids[end] != ID_PAU) ++end;
                }
                double phase = (i - start + 0.5) / (end - start);
                v *= 1.04 - 0.11 * std::sin(PI * phase) + 0.07 * phase * phase;
            }
        }
        acc += v < 1 ? 1 : v;
        int e = (int)std::floor(acc + 0.5); J.dur[i] = e - last; last = e;
    }
}
static bool pitch(const Model& M, Job& J, Arena& A) {
    int d = M.d, dp = M.dp, T = 0;
    for (int i = 0; i < J.L; i++) { if (J.dur[i] < 1) J.dur[i] = 1; T += J.dur[i]; }
    if (T > 8192) return false;
    J.T = T; int* ix = J.ix = A.get<int>(T); float* pos = J.pos = A.get<float>(T * 5);
    float *u = A.get<float>(T * dp), *tm = A.get<float>(T * dp), *hid = A.get<float>(2 * dp);
    J.lf0 = A.get<float>(T); J.net = A.get<float>(T); J.tract = A.get<float>(T); if (!J.tract) return false;
    for (int i = 0, t = 0; i < J.L; i++)
        for (int o = 0; o < J.dur[i]; o++, t++) {
            int n = J.dur[i], e = o < n - 1 - o ? o : n - 1 - o; float r = (o + 0.5f) / n, *p = pos + t * 5;
            ix[t] = i; p[0] = r; p[1] = 1 - r; p[2] = std::log1p((float)n) * 0.25f; p[3] = (e > 8 ? 8 : e) / 8.0f;
        }
    for (int t = 0; t < T; t++) for (int k = 0; k < dp; k++) u[t * dp + k] = dot(M.p_in + k * d, J.x + ix[t] * d, d) + dot(M.p_pos + k * 4, pos + t * 5, 4);
    for (int l = 0; l < M.pit; l++) run_block(M.blk[M.enc + l], u, T, dp, 2 * dp, M.kd, 1 << (l % 3), tm, hid);
    for (int t = 0; t < T; t++) { J.lf0[t] = J.net[t] = dot(M.p_out, u + t * dp, dp) + M.p_b[0]; J.tract[t] = 1; }
    return true;
}
// Shape pitch in log-frequency, keeping the network's lexical tone contour
// and timbre input intact. No resampling and no random modulation.
static void phrasing(Job& job) {
    const bool question = job.L >= 2 && job.ids[job.L-2] == ID_Q;
    for (int t = 0; t < job.T; ++t) {
        const double phase = (t + 0.5) / job.T;
        const double inflection = question ? 0.09 * std::pow(phase, 5) : -0.055 * phase;
        const double spread = 0.09 * job.net[t];
        job.lf0[t] += (float)std::fmax(-0.10, std::fmin(0.10, spread + 0.032 + inflection));
    }
}
static bool render(const Model& M, Job& J, Arena& A, const float* noise, uint32_t seed) {
    int d = M.d, T = J.T, K = M.kh + M.kn + M.kp;
    float *y = A.get<float>(T * d), *tm = A.get<float>(T * d), *hid = A.get<float>(M.h);
    J.env = A.get<float>(T * K); J.h = A.get<float>(T * HOP); J.n = A.get<float>(T * HOP); if (!J.n) return false;
    for (int t = 0; t < T; t++) J.pos[t * 5 + 4] = J.net[t] * 2;
    for (int t = 0; t < T; t++) for (int k = 0; k < d; k++) y[t * d + k] = J.x[J.ix[t] * d + k] + dot(M.d_pos + k * 5, J.pos + t * 5, 5);
    for (int l = 0; l < M.dec; l++) run_block(M.blk[M.enc + M.pit + l], y, T, d, M.h, M.kd, 1 << (l % 3), tm, hid);
    for (int t = 0; t < T; t++) for (int k = 0; k < K; k++) J.env[t * K + k] = dot(M.out + k * d, y + t * d, d) + M.out_b[k];
    vocode(M, J.lf0, J.env, T, noise, J.tract, J.h, J.n, seed); return true;
}

static thread_local Model voice;
extern "C" bool lv_load(const uint8_t* data, int len) noexcept {
    try { return load(voice, data, len); } catch (...) { return false; }
}

// Copy the mixed waveform out before the per-sentence arena goes away.
extern "C" int lv_say(const char* reading, float speed, bool narration, float* pcm, int capacity) noexcept {
    try {
        Arena arena;
        Job job;
        if (!plan(voice, job, arena, reading)) return 0;
        set_speed(job, speed, narration);
        if (!pitch(voice, job, arena) || job.T * HOP > capacity) return 0;
        if (narration) phrasing(job);
        if (!render(voice, job, arena, nullptr, 1)) return 0;
        for (int i = 0; i < job.T * HOP; ++i) pcm[i] = job.h[i] + job.n[i];
        return job.T * HOP;
    } catch (...) { return 0; }
}
