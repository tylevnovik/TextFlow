# 本地朗读与语音合成

## 听开屏和精灵球的讲解

首次使用和没有朗读偏好的旧版升级后，开屏与精灵球都默认只显示文字。点播放三角只朗读当前讲解，再点一次停止。翻页、返回、收起精灵球或换项目会中止旧讲解。朗读结束后页面会等你操作。

点播放按钮旁的扬声器，或打开“设置 → 语音与朗读”。设置只保存在这台电脑。

- **音色**默认选用 Kokoro 1.1 中文女声。先选模型，再点音色名展开列表。Kokoro 1.0 提供原版中文、美式和英式英语音色，1.1 提供中文和美式英语音色。也可选择绿豆中文。切换后点播放试听，翻页无需重新选择。选择 Kokoro 时可在“计算设备”切换 `CPU` 或 `Vulkan GPU`。
- **音量**默认 25%，范围 0 到 100%。调到 0 会停止播放。音量只影响引导与本机试听，不调整系统音量，不改变导出的 WAV。
- **引导语速**默认 1.2 倍，可选 0.9、1、1.2、1.35 倍。语速从下一次播放生效。Kokoro 根据文本和音色预测时长与音高，按短句边合成边播放。绿豆在引导时会按标点调整停顿、语速和音高。节点和命令行有各自的参数。
- **自动朗读新讲解**需要主动开启。关闭它仍可随时单独播放当前段。开屏时按 R 播放或停止，按 M 切换自动朗读，按减号或加号调节音量。

声音缺失时可继续看文字。先查看音量和播放位置的提示，检查默认音频输出设备，并在[模型中心](model-center.md)选择“语音”，校验所选版本的 Kokoro 或绿豆 TTS。阅读和合成都不需要联网。

## 从表格生成 WAV

1. 打开工作流，添加能输出一张表的上游节点。例如在“读取数据表”中粘贴一列带表头的文本。
2. 在“图表与导出”找到“语音合成”，连接上游表。打开节点，选择文本列，设置音色、计算设备、文件名前缀与语速。为兼容已有流程，省略音色时仍用绿豆，省略计算设备时仍用 CPU。Kokoro 1.1 与 1.0 可选 `Vulkan GPU`（配置键 `speech_backend = "specialized_gpu"`）。1 为原速，可选 0.5 到 2 倍。
3. 运行后，点分析结果工具栏中的扬声器，选择文件试听。再次点同一按钮可停止播放。切换到运行历史可以试听对应运行的原件。选择“导出本次运行的全部 WAV”可复制所选运行的所有音频，原件缺失或校验失败时请重新运行。
4. 不用项目时可在 [Compute](compute.md) 中运行 `--speech`，Kokoro 音色可附加 `--backend specialized_gpu`（或 `--backend vulkan`）启用显卡加速。计算和播放彼此独立，关闭精灵球也能生成 WAV。

一张表只选择一列。按原行序拼接，空白和缺失值跳过，数值列应先转为文本。合计最多 65,536 个 UTF-8 字节，含行间换行。每个节点输出一份单声道、24 kHz、16 位 PCM 文件，音频上限为 256 MiB。句末和换行处留有停顿，长句分段合成。Kokoro 允许同句使用中文和英文，按选择的音色朗读，数字、小数和百分比也按该语言展开。英文按词典查音，未知单词可能逐字母拼读。生僻字、多音字和复杂的日期、符号可能误读或略过，交付前请试听。运行记录保留上游结果键、原始行号、列名、语速、引擎版本和模型指纹。试听与复制校验原件，历史结果不会用当前文本或新模型替换。

## 来源与使用范围

### Kokoro 1.1

[hexgrad/Kokoro-82M-v1.1-zh](https://huggingface.co/hexgrad/Kokoro-82M-v1.1-zh/tree/01e7505bd6a7a2ac4975463114c3a7650a9f7218) 采用 Apache-2.0 许可。模型编号为 `kokoro-zh`。六种音色共用 82,516,422 字节的权重，加上音色、符号和两份词典共 91,905,601 字节。Michael 和 Fenrir 来自 1.0，选择下表标识会用 1.1 权重合成。转换来源和变更见包内 `model-licenses/MODEL-NOTICES.txt`。

| 音色 | Compute 和工作流标识 | 上游名称 |
| --- | --- | --- |
| 中文女声 | `kokoro_female` | `zf_028` |
| 中文男声 | `kokoro_male` | `zm_011` |
| 英语 Maple | `kokoro_maple` | `af_maple` |
| 英语 Sol | `kokoro_sol` | `af_sol` |
| 英语 Michael | `kokoro_michael` | `am_michael` |
| 英语 Fenrir | `kokoro_fenrir` | `am_fenrir` |

### Kokoro 1.0

[hexgrad/Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M/tree/f3ff3571791e39611d31c381e3a41a3af07b4987) 采用 Apache-2.0 许可。模型编号为 `kokoro-v1`。独立的 1.0 权重为 82,516,422 字节，加上 36 种原版音色、符号和中、美、英三份词典共 112,275,228 字节。在下表的原名之前加 `kokoro_v1_` 得到 Compute 和工作流标识。例如 `kokoro_v1_am_michael` 使用 1.0 权重。

| 音色 | 上游名称 |
| --- | --- |
| 中文女声 | `zf_xiaobei`、`zf_xiaoni`、`zf_xiaoxiao`、`zf_xiaoyi` |
| 中文男声 | `zm_yunjian`、`zm_yunxi`、`zm_yunxia`、`zm_yunyang` |
| 美式女声 | `af_alloy`、`af_aoede`、`af_bella`、`af_heart`、`af_jessica`、`af_kore`、`af_nicole`、`af_nova`、`af_river`、`af_sarah`、`af_sky` |
| 美式男声 | `am_adam`、`am_echo`、`am_eric`、`am_fenrir`、`am_liam`、`am_michael`、`am_onyx`、`am_puck`、`am_santa` |
| 英式女声 | `bf_alice`、`bf_emma`、`bf_isabella`、`bf_lily` |
| 英式男声 | `bm_daniel`、`bm_fable`、`bm_george`、`bm_lewis` |

### 两版的合成记录

Kokoro 的合成记录还包含音色、内核和计算精度。CPU 模式下，在支持 AVX-512 VNNI、AVX2 或 ARM DotProd 的机器上，声码器的部分卷积采用动态八位计算。Vulkan GPU 模式（Windows x64）采用全链路显卡加速：12 层 ALBERT 与 CPU `phones`（TextCNN + BiLSTM）并行执行，随后 `F0 / N / encode / decode.0..3 → 零拷贝裁剪 → 谐波源 / 正向 STFT → 两级 iSTFTNet 声码器 → 反向 STFT` 在单次命令提交内常驻显存，仅回读最终 24 kHz 波形。在兼容显卡上自动选择 `vk-coop-f16`（`VK_KHR_cooperative_matrix` FP16 协作矩阵，`W8-F32+gpu-FP16`）或 `vk-tiled-f32`（Vulkan 1.1 FP32 分块回退，`W8-F32+gpu-FP32`），并在回执中记录 `backend` 与 `device`。显式选择 Vulkan GPU 但驱动或显卡不可用（或选择绿豆 TTS）时直接报错，不静默回退 CPU。不同内核可能产生细微音色差异，精确重听时请用历史原件。

### 绿豆 TTS


本版固定 [di404/lvdou-tts 的修订 385eb2d](https://github.com/di404/lvdou-tts/tree/385eb2d0e4ef8729466e5b89a149e0821aef1f89)。模型编号为 `lvdou-tts`。三个文件合计 115,880 字节，各自的 SHA-256 可在模型中心查看。

| 文件 | 内容 |
| --- | --- |
| `lvdou.lvd` | 89,163 字节的语音权重 |
| `g2p.zg2u` | 汉字转带调拼音的权重 |
| `g2p.wasm` | 配套的芝麻拼音转换模块，在独立工作进程内运行，不开放系统调用 |

源码和文档使用 MIT 许可。两套权重使用标贝 BZNSYP 资料，拼音转换还使用 pypinyin 词典。根据[模型授权说明](https://github.com/di404/lvdou-tts/blob/385eb2d0e4ef8729466e5b89a149e0821aef1f89/MODEL_LICENSE.md)，仅限非商业用途。再分发须保留声明、来源和相关第三方许可，并核对第三方权利。商业使用另需授权。完整声明见包内 `model-licenses/LVDOU.txt`。
