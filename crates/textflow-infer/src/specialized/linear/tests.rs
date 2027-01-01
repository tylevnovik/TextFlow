use super::*;

fn pool(threads: usize) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
}

fn compare_integer(input: usize, output: usize, rows: usize) -> Result<()> {
    let weights: Vec<_> = (0..input * output)
        .map(|i| match i / input {
            0 => 127i8,
            1 => -128,
            _ => ((17 * i + 13 * (i / input)) % 256) as i8,
        })
        .collect();
    let scales: Vec<_> = (0..output).map(|i| ((i % 13 + 1) as f32) / 391.).collect();
    let bias: Vec<_> = (0..output).map(|i| i as f32 * 0.01 - 0.1).collect();
    let step = |row: usize| [0.125, 1., 0.25, 4., 2.][row % 5];
    let x: Vec<_> = (0..input * rows)
        .map(|i| {
            let row = i / input;
            let q = match i % input {
                0 => 0,
                1..=5 => 255,
                d => (d * 23 + row * 17) % 256,
            };
            (q as f32 - [0., 137., 255., 127., 128.][row % 5]) * step(row)
        })
        .collect();
    let mut expected = Vec::new();
    for (row, a) in x.chunks_exact(input).enumerate() {
        for (j, w) in weights.chunks_exact(input).enumerate() {
            let dot: i32 = a
                .iter()
                .zip(w)
                .map(|(v, c)| (*v / step(row)) as i32 * i32::from(*c))
                .sum();
            expected.push(dot as f32 * step(row) * scales[j] + bias[j]);
        }
    }
    let mut portable = Portable::new(input, &weights, scales.clone())?;
    let mut y = vec![0.; expected.len()];
    let mut q = QuantBuf::default();
    q.fill(&x, input, false)?;
    portable.run(&mut q, &bias, &mut y, false)?;
    assert_eq!(y, expected);
    portable.split = true;
    q.fill(&x, input, false)?;
    portable.run(&mut q, &bias, &mut y, false)?;
    assert_eq!(y, expected);
    let l = Linear::new(
        input,
        Matrix::I8 {
            codes: weights,
            scales,
        },
        bias,
        true,
    )?;
    #[cfg(target_arch = "x86_64")]
    assert_eq!(
        l.kernel_name() == "avx512vnni",
        vnni::Packed::supported(input, output)
    );
    assert_eq!(l.run(&x)?, expected);
    let mut reused = vec![f32::NAN; rows * output];
    l.run_into(&x, &mut reused)?;
    assert_eq!(reused, expected);
    Ok(())
}

#[test]
fn integer_matrix_matches_scalar_for_full_tiles_and_tails() -> Result<()> {
    pool(1).install(|| {
        for rows in 1..=6 {
            compare_integer(32, 96, rows)?;
        }
        for dims in [
            (4, 32, 1),
            (36, 96, 4),
            (19, 33, 5),
            (288, 288, 1),
            (288, 864, 7),
            (384, 64, 6),
            (512, 96, 11),
            (768, 32, 5),
            (1024, 64, 2),
            (4096, 32, 3),
            (288, 9, 7),
        ] {
            compare_integer(dims.0, dims.1, dims.2)?;
        }
        Ok(())
    })
}

#[test]
fn parallel_row_chunks_preserve_order() -> Result<()> {
    pool(3).install(|| compare_integer(384, 96, 25))
}

#[test]
fn exact_float_and_dequantized_classifier_heads() -> Result<()> {
    let x = [-1., 3., 0., 2.];
    for w in [
        Matrix::F32(vec![1., 0.5, -1., 2.]),
        Matrix::I8 {
            codes: vec![2, 1, -1, 2],
            scales: vec![0.5, 1.],
        },
    ] {
        let l = Linear::new(2, w, vec![1., -1.], false)?;
        assert_eq!(l.kernel_name(), "rten-f32");
        assert_eq!(l.run(&x)?, [1.5, 6., 2., 3.]);
        let mut out = [f32::NAN; 4];
        l.run_into(&x, &mut out)?;
        assert_eq!(out, [1.5, 6., 2., 3.]);
        assert!(l.run_into(&x, &mut out[..3]).is_err());
    }
    Ok(())
}

#[test]
fn weight_quantization_matches_scalar_at_rounding_boundaries() {
    for width in [19, 288] {
        let mut data = vec![0.; width];
        for unit in [1., 0.125, 0.3] {
            data.push(-127. * unit);
            data.extend((1..width).map(|i| (i as f32 % 253. - 126.5) * unit));
        }
        let (codes, scales) = quantize_rows(width, &data);
        for ((row, actual), scale) in data
            .chunks_exact(width)
            .zip(codes.chunks_exact(width))
            .zip(scales)
        {
            let expected = (row[0].abs() / 127.).max(f32::MIN_POSITIVE);
            assert_eq!(scale, expected);
            for (&x, &code) in row.iter().zip(actual) {
                assert_eq!(code, (x / expected).round_ties_even() as i8);
            }
        }
    }
}

#[test]
fn token_codes_match_scalar_with_signed_ties_extrema_and_tails() -> Result<()> {
    for n in [1, 4, 15, 16, 19, 36, 64, 288, 512, 2048, 4096] {
        for (lo, hi) in [
            (-127., 128.),
            (-255., 0.),
            (0., 255.),
            (-0., 0.),
            (-f32::MIN_POSITIVE, f32::MIN_POSITIVE),
            (-1.8, 3.4),
        ] {
            let mut x: Vec<f32> = (0..n)
                .map(|i| lo + (hi - lo) * ((i % 255) as f32 + 0.5) / 255.)
                .collect();
            x[0] = lo;
            x[n - 1] = hi;
            let mut a = QuantBuf::default();
            a.fill(&x, n, false)?;
            let min = x.iter().copied().fold(0f32, f32::min);
            let max = x.iter().copied().fold(0f32, f32::max);
            let scale = ((max - min) / 255.).max(f32::MIN_POSITIVE);
            let zero = (-min / scale).round_ties_even() as u8;
            assert_eq!(a.scales, [scale]);
            assert_eq!(a.zeros, [zero]);
            for (&v, &code) in x.iter().zip(&a.codes) {
                let expected = (v * scale.recip()).round_ties_even() as i32 + i32::from(zero);
                assert_eq!(code, expected.clamp(0, 255) as u8);
            }
        }
        for invalid in [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for pos in [0, n / 2, n - 1] {
                let mut x = vec![1.; n];
                x[pos] = invalid;
                let mut a = QuantBuf::default();
                assert!(a.fill(&x, n, false).is_err());
            }
        }
    }
    Ok(())
}

#[test]
fn row_quantization_preserves_zero_and_independent_ranges() -> Result<()> {
    let l = Linear::new(
        4,
        Matrix::F32(vec![0., 0., 0., 0., 0., 0., -2., 2.]),
        vec![1., -1.],
        true,
    )?;
    let one = l.run(&[0., 1., 0., 2.])?;
    assert_eq!(one, [1., 3.]);
    let mixed = l.run(&[0., 1., 0., 2., 1e5, -1e5, 7., 9., 0., 0., 0., 0.])?;
    assert_eq!(mixed[..2], one);
    assert_eq!(mixed[4..], [1., -1.]);
    Ok(())
}

#[test]
fn invalid_dimensions_or_non_finite_inputs_return_errors() -> Result<()> {
    assert!(Linear::new(0, Matrix::F32(vec![]), vec![0.], true).is_err());
    assert!(Linear::new(4, Matrix::F32(vec![0.; 3]), vec![0.], false).is_err());
    assert!(Linear::new(4, Matrix::F32(vec![f32::NAN; 4]), vec![0.], true).is_err());
    for s in [vec![], vec![0.], vec![-0.1], vec![f32::INFINITY]] {
        assert!(
            Linear::new(
                4,
                Matrix::I8 {
                    codes: vec![1; 4],
                    scales: s
                },
                vec![0.],
                true
            )
            .is_err()
        );
    }
    let l = Linear::new(4, Matrix::F32(vec![1.; 128]), vec![0.; 32], true)?;
    for x in [
        &[][..],
        &[0., 0., 0.],
        &[0., f32::NAN, 0., 0.],
        &[f32::MAX, -f32::MAX, 0., 1.],
    ] {
        assert!(l.run(x).is_err());
    }
    Ok(())
}

#[test]
fn activation_codes_match_rten_for_ties_and_partial_vectors() -> Result<()> {
    use rten_vecmath::{ExtendInit, Quantize};
    for input in [4, 7, 16, 19, 33, 36, 63, 64, 65, 288, 512, 2048] {
        let mut data = vec![0.; input];
        for (step, zero) in [(1., 0.), (0.5, 137.), (0.1, 255.), (1e-8, 129.)] {
            data.extend((0..input).map(|i| {
                let code = match i {
                    0 => 0.,
                    1 => 255.,
                    _ => ((i * 97) % 255) as f32 + 0.5,
                };
                (code - zero) * step
            }));
        }
        let mut actual = QuantBuf::default();
        actual.fill(&data, input, false)?;
        let mut expected = Vec::with_capacity(data.len());
        for (r, row) in data.chunks_exact(input).enumerate() {
            let (lo, hi) = MinMax::new(row).dispatch();
            let lo = lo.min(0.);
            let scale = ((hi.max(0.) - lo) / 255.).max(f32::MIN_POSITIVE);
            let z = (-lo / scale).round_ties_even() as u8;
            assert_eq!(actual.scales[r].to_bits(), scale.to_bits());
            assert_eq!(actual.zeros[r], z);
            expected.extend_init(|spare| {
                Quantize::new(row, &mut spare[..input], 1. / scale, z).dispatch()
            });
        }
        assert_eq!(actual.codes, expected);
    }
    Ok(())
}

#[test]
fn avx512_f32_and_fused_gelu_match_reference() -> Result<()> {
    for (k, n, m) in [(64, 64, 1), (64, 128, 2), (128, 96, 13), (384, 1536, 7)] {
        let weights: Vec<f32> = (0..k * n)
            .map(|i| (((i * 37) % 211) as f32 - 105.0) * 0.005)
            .collect();
        let bias: Vec<f32> = (0..n).map(|i| (i as f32 * 0.01) - 0.5).collect();
        let x: Vec<f32> = (0..m * k)
            .map(|i| (((i * 53) % 199) as f32 - 99.0) * 0.02)
            .collect();

        let linear = Linear::new(k, Matrix::F32(weights.clone()), bias.clone(), false)?;
        let mut actual = vec![f32::NAN; m * n];
        linear.run_into(&x, &mut actual)?;
        let mut actual_gelu = vec![f32::NAN; m * n];
        let mut q_tmp = QuantBuf::default();
        let mut q_out = QuantBuf::default();
        let prequant =
            linear.run_ffn_up_gelu(&x, None, &mut q_tmp, &mut actual_gelu, &mut q_out, false)?;
        assert!(!prequant);

        for r in 0..m {
            for j in 0..n {
                let mut acc = bias[j];
                for d in 0..k {
                    acc += x[r * k + d] * weights[j * k + d];
                }
                assert!(
                    (actual[r * n + j] - acc).abs() < 1e-4,
                    "f32 mismatch ({k},{n},{m}) at ({r},{j}): {} vs {acc}",
                    actual[r * n + j]
                );
                let mut g = [acc];
                Gelu {}.map_mut(&mut g);
                assert!(
                    (actual_gelu[r * n + j] - g[0]).abs() < 1e-4,
                    "gelu mismatch ({k},{n},{m}) at ({r},{j}): {} vs {}",
                    actual_gelu[r * n + j],
                    g[0]
                );
            }
        }
    }
    Ok(())
}

#[test]
fn vnni_fused_gelu_ranges_match_standalone_quantize() -> Result<()> {
    for (k, n, m) in [(64, 128, 1), (64, 192, 2), (128, 160, 14), (256, 96, 5)] {
        let weights: Vec<i8> = (0..k * n)
            .map(|i| (((i * 29 + 7) % 200) as i32 - 100) as i8)
            .collect();
        let scales: Vec<f32> = (0..n).map(|i| ((i % 11 + 1) as f32) / 512.0).collect();
        let bias: Vec<f32> = (0..n).map(|i| (i as f32 * 0.02) - 1.0).collect();
        let x: Vec<f32> = (0..m * k)
            .map(|i| (((i * 41) % 193) as f32 - 96.0) * 0.05)
            .collect();
        let linear = Linear::new(
            k,
            Matrix::I8 {
                codes: weights,
                scales,
            },
            bias,
            true,
        )?;
        let mut plain = vec![0.0f32; m * n];
        linear.run_into(&x, &mut plain)?;
        apply_gelu(&mut plain, false);
        let mut q_ref = QuantBuf::default();
        q_ref.fill(&plain, n, false)?;

        let mut fused = vec![0.0f32; m * n];
        let mut q_tmp = QuantBuf::default();
        let mut q_fused = QuantBuf::default();
        let populated =
            linear.run_ffn_up_gelu(&x, None, &mut q_tmp, &mut fused, &mut q_fused, false)?;
        if linear.is_vnni() {
            assert!(populated);
            assert_eq!(q_fused.zeros, q_ref.zeros);
            assert_eq!(q_fused.scales, q_ref.scales);
            assert_eq!(q_fused.codes, q_ref.codes);
        }
    }
    Ok(())
}

#[cfg(target_arch = "x86_64")]
#[test]
fn avx2_fma_and_avx2_i8_single_pass_match_reference_with_extremes() -> Result<()> {
    // Direct tests on AVX2+FMA and saturation-free single-pass AVX2 I8 (no 7-bit split).
    if avx2_f32::Packed::supported(64, 64) {
        for (k, n, m) in [(64, 64, 1), (128, 96, 13), (1024, 64, 49)] {
            let weights: Vec<f32> = (0..k * n)
                .map(|i| (((i * 37) % 211) as f32 - 105.0) * 0.005)
                .collect();
            let bias: Vec<f32> = (0..n).map(|i| (i as f32 * 0.01) - 0.5).collect();
            let x: Vec<f32> = (0..m * k)
                .map(|i| (((i * 53) % 199) as f32 - 99.0) * 0.02)
                .collect();
            let packed = avx2_f32::Packed::new(k, &weights, n);
            let mut out = vec![f32::NAN; m * n];
            packed.run_into(&x, &bias, &mut out, false)?;
            let mut out_par = vec![f32::NAN; m * n];
            pool(3).install(|| packed.run_into(&x, &bias, &mut out_par, true))?;
            assert_eq!(out, out_par);
            let mut out_gelu = vec![f32::NAN; m * n];
            packed.run_into_gelu(&x, &bias, &mut out_gelu, false)?;
            for r in [0, m - 1] {
                for j in [0, 15, n - 1] {
                    let mut acc = bias[j];
                    for d in 0..k {
                        acc += x[r * k + d] * weights[j * k + d];
                    }
                    assert!((out[r * n + j] - acc).abs() < 2e-4);
                    let mut g = [acc];
                    Gelu {}.map_mut(&mut g);
                    assert!((out_gelu[r * n + j] - g[0]).abs() < 2e-4);
                }
            }
            let mut bad = x.clone();
            let last = bad.len() - 1;
            bad[last] = f32::NAN;
            assert!(packed.run_into(&bad, &bias, &mut out, false).is_err());
        }
    }

    if avx2_i8::PackedAvx2::supported(64, 64) {
        // Test worst-case saturation values (u8=255, i8=-128) across KC=128 pairs boundary.
        for (k, n, m) in [(4, 32, 1), (36, 96, 7), (512, 64, 53)] {
            let weights: Vec<i8> = (0..k * n)
                .map(|i| match i / k {
                    0 => 127i8,
                    1 => -128,
                    _ => ((17 * i + 13 * (i / k)) % 256) as i8,
                })
                .collect();
            let scales: Vec<f32> = (0..n).map(|i| ((i % 13 + 1) as f32) / 391.).collect();
            let bias: Vec<f32> = (0..n).map(|i| i as f32 * 0.01 - 0.1).collect();
            let mut q = QuantBuf::default();
            q.prepare(m, k);
            for (i, v) in q.codes.iter_mut().enumerate() {
                *v = match i % k {
                    0 => 0,
                    1..=5 => 255,
                    _ => ((i * 23) % 256) as u8,
                };
            }
            for (r, z) in q.zeros.iter_mut().enumerate() {
                *z = [0u8, 137, 255, 128][r % 4];
            }
            for (r, s) in q.scales.iter_mut().enumerate() {
                *s = [0.125f32, 1.0, 0.25, 0.5][r % 4];
            }
            let packed = avx2_i8::PackedAvx2::new(k, &weights, scales.clone());
            let mut actual = vec![f32::NAN; m * n];
            packed.run(&q, &bias, &mut actual, false);
            let mut actual_par = vec![f32::NAN; m * n];
            pool(3).install(|| packed.run(&q, &bias, &mut actual_par, true));
            assert_eq!(actual, actual_par);
            for r in 0..m {
                for j in 0..n {
                    let mut dot = 0i32;
                    for d in 0..k {
                        let a = i32::from(q.codes[r * k + d]) - i32::from(q.zeros[r]);
                        dot += a * i32::from(weights[j * k + d]);
                    }
                    let exp = (dot as f32 * q.scales[r]) * scales[j] + bias[j];
                    assert_eq!(
                        actual[r * n + j].to_bits(),
                        exp.to_bits(),
                        "avx2i8 mismatch ({k},{n},{m}) at ({r},{j})"
                    );
                }
            }
        }
    }

    // Verify BLIS MC/KC blocking on BGE-M3 dimensions (k=1024, 4096) for AVX-512 FP32 & VNNI.
    if avx512_f32::Packed::supported(1024, 1024) {
        for (k, n, m) in [(1024, 64, 52), (4096, 64, 19), (1024, 96, 2)] {
            let weights: Vec<f32> = (0..k * n)
                .map(|i| (((i * 31) % 197) as f32 - 98.0) * 0.002)
                .collect();
            let bias: Vec<f32> = (0..n).map(|i| i as f32 * 0.01).collect();
            let x: Vec<f32> = (0..m * k)
                .map(|i| (((i * 19) % 193) as f32 - 96.0) * 0.01)
                .collect();
            let l = Linear::new(k, Matrix::F32(weights.clone()), bias.clone(), false)?;
            let mut out = vec![f32::NAN; m * n];
            l.run_into(&x, &mut out)?;
            for r in [0, m - 1] {
                for j in [0, n - 1] {
                    let mut acc = bias[j];
                    for d in 0..k {
                        acc += x[r * k + d] * weights[j * k + d];
                    }
                    assert!((out[r * n + j] - acc).abs() < 1e-3);
                }
            }
            let mut bad = x;
            bad[k * (m / 2) + k - 1] = f32::INFINITY;
            assert!(l.run_into(&bad, &mut out).is_err());
        }
    }
    Ok(())
}

#[cfg(target_arch = "x86_64")]
#[test]
fn non_avx512_dispatch_selects_avx2_kernels_without_split() -> Result<()> {
    if !avx2_f32::avx2_fma_supported() || !avx2_i8::PackedAvx2::supported(64, 64) {
        return Ok(());
    }
    let k = 64;
    let n = 64;
    let weights_f = vec![0.1f32; k * n];
    let bias = vec![0.0f32; n];
    let f_kernel = Kernel::Avx2F32(avx2_f32::Packed::new(k, &weights_f, n));
    let f_lin = Linear {
        input: k,
        bias: bias.clone(),
        kernel: f_kernel,
    };
    assert_eq!(f_lin.kernel_name(), "avx2fma");

    let weights_i = vec![127i8; k * n];
    let scales = vec![0.01f32; n];
    let i_lin = Linear {
        input: k,
        bias,
        kernel: Kernel::Avx2I8(avx2_i8::PackedAvx2::new(k, &weights_i, scales)),
    };
    assert_eq!(i_lin.kernel_name(), "avx2i8");
    assert!(i_lin.is_vnni());
    Ok(())
}

#[cfg(target_arch = "x86_64")]
#[test]
fn vnni_fused_run_gelu_quantize_matches_separate_1t_and_3t() -> Result<()> {
    let (k, n, m) = (1024usize, 4096usize, 53usize);
    if !vnni::Packed::supported(k, n) {
        return Ok(());
    }
    let weights: Vec<i8> = (0..k * n)
        .map(|i| (((i * 29 + 7) % 200) as i32 - 100) as i8)
        .collect();
    let scales: Vec<f32> = (0..n).map(|i| ((i % 13 + 1) as f32) / 512.0).collect();
    let bias: Vec<f32> = (0..n).map(|i| (i as f32 * 0.001) - 1.0).collect();
    let x: Vec<f32> = (0..m * k)
        .map(|i| (((i * 41) % 193) as f32 - 96.0) * 0.04)
        .collect();
    let mut q_in = QuantBuf::default();
    q_in.fill(&x, k, false)?;
    let packed = vnni::Packed::new(k, &weights, scales);

    let mut ff_sep = vec![0.0f32; m * n];
    packed.run(&q_in, &bias, &mut ff_sep, false);
    apply_gelu(&mut ff_sep, false);
    let mut q_sep = QuantBuf::default();
    q_sep.fill(&ff_sep, n, false)?;

    let mut ff_1t = vec![0.0f32; m * n];
    let mut q_1t = QuantBuf::default();
    packed.run_gelu_quantize(&q_in, &bias, &mut ff_1t, &mut q_1t, false)?;
    assert_eq!(q_1t.zeros, q_sep.zeros);
    assert_eq!(q_1t.scales, q_sep.scales);
    assert_eq!(q_1t.codes, q_sep.codes);

    let mut ff_3t = vec![0.0f32; m * n];
    let mut q_3t = QuantBuf::default();
    pool(3).install(|| packed.run_gelu_quantize(&q_in, &bias, &mut ff_3t, &mut q_3t, true))?;
    assert_eq!(q_3t.zeros, q_sep.zeros);
    assert_eq!(q_3t.scales, q_sep.scales);
    assert_eq!(q_3t.codes, q_sep.codes);
    Ok(())
}
