//! Zero-heap, `no_std` fixed-point (Q15) 64-point Radix-2 DIT FFT and
//! 16-band audio spectrum analyzer for the built-in PDM microphone.

/// FFT frame length (64 samples at 16 kHz = 4 ms frame, 250 Hz/bin resolution).
pub const FFT_SIZE: usize = 64;
/// Number of spectrum display bars covering bins `1..=32` (`250 Hz .. 8,000 Hz` at 16 kHz).
pub const SPECTRUM_BARS: usize = 16;

/// Precomputed Q15 `cos(2*pi*k/64)` for `k = 0..32`.
const COS_Q15: [i16; FFT_SIZE / 2] = [
    32767, 32609, 32137, 31356, 30273, 28898, 27245, 25329, 23170, 20787, 18204, 15446, 12539,
    9512, 6393, 3212, 0, -3212, -6393, -9512, -12539, -15446, -18204, -20787, -23170, -25329,
    -27245, -28898, -30273, -31356, -32137, -32609,
];

/// Precomputed Q15 `sin(2*pi*k/64)` for `k = 0..32`.
const SIN_Q15: [i16; FFT_SIZE / 2] = [
    0, 3212, 6393, 9512, 12539, 15446, 18204, 20787, 23170, 25329, 27245, 28898, 30273, 31356,
    32137, 32609, 32767, 32609, 32137, 31356, 30273, 28898, 27245, 25329, 23170, 20787, 18204,
    15446, 12539, 9512, 6393, 3212,
];

/// 16-byte aligned 64-sample `i16` frame required by ESP32-S3 PIE 128-bit vector loads/stores.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlignedI16Frame(pub [i16; FFT_SIZE]);

/// Precomputed Q15 Hann window (`0.5 * (1 - cos(2*pi*n/63))`), 16-byte aligned for PIE `ee.vld.128.ip`.
static HANN_Q15: AlignedI16Frame = AlignedI16Frame([
    0, 81, 325, 728, 1286, 1995, 2847, 3833, 4944, 6169, 7495, 8909, 10398, 11946, 13539, 15159,
    16792, 18421, 20029, 21601, 23122, 24575, 25947, 27224, 28393, 29443, 30363, 31145, 31779,
    32260, 32584, 32747, 32747, 32584, 32260, 31779, 31145, 30363, 29443, 28393, 27224, 25947,
    24575, 23122, 21601, 20029, 18421, 16792, 15159, 13539, 11946, 10398, 8909, 7495, 6169, 4944,
    3833, 2847, 1995, 1286, 728, 325, 81, 0,
]);

/// Applies the 64-sample Q15 Hann window (`(src[i] * HANN_Q15[i]) >> 15`) using ESP32-S3 PIE
/// 128-bit SIMD (`ee.vmul.s16`, 8 lanes per instruction) on Xtensa.
#[cfg(target_arch = "xtensa")]
#[inline]
pub fn apply_hann_window_q15(src: &AlignedI16Frame, dst: &mut AlignedI16Frame) {
    let src_ptr = src.0.as_ptr();
    let win_ptr = HANN_Q15.0.as_ptr();
    let dst_ptr = dst.0.as_mut_ptr();
    let blocks: usize = FFT_SIZE / 8; // 8 x 128-bit vectors = 64 x i16 = 128 bytes
    let shift15: u32 = 15;

    // SAFETY:
    // - `src`, `HANN_Q15`, and `dst` are `#[repr(C, align(16))]` arrays of `64 * 2 = 128` bytes,
    //   so all `ee.vld.128.ip` / `ee.vst.128.ip` accesses are 16-byte aligned and stay strictly
    //   within the 8-block (128-byte) bounds.
    // - `&AlignedI16Frame` and `&mut AlignedI16Frame` guarantee non-aliasing exclusive access to `dst`.
    // - Coprocessor 3 (PIE, bit 3 of `CPENABLE`) is enabled with `rsync` prior to executing PIE ops.
    // - `SAR` is saved before setting `SAR = 15` for `ee.vmul.s16` and restored with `rsync` before
    //   returning so Rust/LLVM shift instructions observe the exact original `SAR`.
    // - Only PIE scratch registers `q0..q2` (unused by Rust/LLVM codegen and ISRs) plus declared
    //   `inout`/`out` general-purpose registers are modified.
    unsafe {
        core::arch::asm!(
            "rsr.cpenable {tmp}",
            "movi.n {tmp2}, 8",
            "or {tmp}, {tmp}, {tmp2}",
            "wsr.cpenable {tmp}",
            "rsync",
            "rsr.sar {saved_sar}",
            "wsr.sar {shift15}",
            "rsync",
            "2:",
            "ee.vld.128.ip q0, {src}, 16",
            "ee.vld.128.ip q1, {win}, 16",
            "ee.vmul.s16 q2, q0, q1",
            "ee.vst.128.ip q2, {dst}, 16",
            "addi {blocks}, {blocks}, -1",
            "bnez {blocks}, 2b",
            "wsr.sar {saved_sar}",
            "rsync",
            src = inout(reg) src_ptr => _,
            win = inout(reg) win_ptr => _,
            dst = inout(reg) dst_ptr => _,
            blocks = inout(reg) blocks => _,
            shift15 = in(reg) shift15,
            saved_sar = out(reg) _,
            tmp = out(reg) _,
            tmp2 = out(reg) _,
            options(nostack),
        );
    }
}

/// Scalar Q15 Hann window fallback for host unit tests and non-Xtensa targets.
#[cfg(not(target_arch = "xtensa"))]
#[inline]
pub fn apply_hann_window_q15(src: &AlignedI16Frame, dst: &mut AlignedI16Frame) {
    for i in 0..FFT_SIZE {
        let prod = ((src.0[i] as i32) * (HANN_Q15.0[i] as i32)) >> 15;
        dst.0[i] = prod.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    }
}

/// 6-bit bit-reversal for `FFT_SIZE = 64`.
#[inline]
const fn bit_reverse_6(x: usize) -> usize {
    ((x & 0x01) << 5)
        | ((x & 0x02) << 3)
        | ((x & 0x04) << 1)
        | ((x & 0x08) >> 1)
        | ((x & 0x10) >> 3)
        | ((x & 0x20) >> 5)
}

/// In-place fixed-point (Q15 twiddle) 64-point Radix-2 Decimation-In-Time FFT.
/// Scales each butterfly stage by `1/2` to prevent `i32` overflow.
pub fn fft_radix2_64(re: &mut [i32; FFT_SIZE], im: &mut [i32; FFT_SIZE]) {
    // Bit-reversal permutation
    for i in 0..FFT_SIZE {
        let j = bit_reverse_6(i);
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // 6 butterfly stages (m = 2, 4, 8, 16, 32, 64)
    let mut half = 1usize;
    let mut step = FFT_SIZE / 2;
    while half < FFT_SIZE {
        let span = half * 2;
        let mut base = 0usize;
        while base < FFT_SIZE {
            for k in 0..half {
                let tw_idx = k * step;
                let wr = COS_Q15[tw_idx] as i64;
                let wi = -(SIN_Q15[tw_idx] as i64);

                let i0 = base + k;
                let i1 = i0 + half;

                let xr = re[i1] as i64;
                let xi = im[i1] as i64;

                let tr = ((wr * xr - wi * xi) >> 15) as i32;
                let ti = ((wr * xi + wi * xr) >> 15) as i32;

                let ur = re[i0];
                let ui = im[i0];

                re[i0] = (ur + tr) >> 1;
                im[i0] = (ui + ti) >> 1;
                re[i1] = (ur - tr) >> 1;
                im[i1] = (ui - ti) >> 1;
            }
            base += span;
        }
        half = span;
        step >>= 1;
    }
}

/// Exact integer square root on `u64` (zero `libm` / floating-point).
#[inline]
const fn isqrt_u64(n: u64) -> u32 {
    if n == 0 {
        return 0;
    }
    let mut x = n;
    let mut y = x.div_ceil(2);
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x as u32
}

/// Live 16-band PDM microphone FFT spectrum snapshot (stored in `.bss`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioSpectrumSnapshot {
    pub bars: [u8; SPECTRUM_BARS],
    pub peaks: [u8; SPECTRUM_BARS],
    pub peak_freq_hz: u16,
    pub vu_pct: u8,
}

impl AudioSpectrumSnapshot {
    pub const fn new() -> Self {
        Self {
            bars: [0; SPECTRUM_BARS],
            peaks: [0; SPECTRUM_BARS],
            peak_freq_hz: 0,
            vu_pct: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Processes a block of 16-bit PCM samples (`>= 64` uses the first 64 samples; shorter blocks
    /// are zero-padded): removes mean DC, applies the Q15 Hann window, runs the 64-point Radix-2
    /// FFT, and updates the 16 normalized spectrum bars, decaying peak-hold caps, `peak_freq_hz`,
    /// and `vu_pct`.
    pub fn process_pcm_frame(&mut self, samples: &[i16], sample_rate_hz: u32) {
        if samples.is_empty() {
            self.vu_pct = 0;
            self.peak_freq_hz = 0;
            for i in 0..SPECTRUM_BARS {
                self.bars[i] = 0;
                self.peaks[i] = self.peaks[i].saturating_sub(4);
            }
            return;
        }

        let n = samples.len().min(FFT_SIZE);
        let mut sum: i64 = 0;
        let mut peak_abs: i32 = 0;
        for &s in &samples[..n] {
            sum += s as i64;
        }
        let mean = (sum / (n as i64)) as i32;

        let mut centered = AlignedI16Frame([0i16; FFT_SIZE]);
        for (&sample, dst_slot) in samples[..n].iter().zip(centered.0[..n].iter_mut()) {
            let c = (sample as i32) - mean;
            let a = c.abs();
            if a > peak_abs {
                peak_abs = a;
            }
            *dst_slot = c.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
        self.vu_pct = ((peak_abs.saturating_mul(100)) / 16_384).clamp(0, 100) as u8;

        let mut windowed = AlignedI16Frame([0i16; FFT_SIZE]);
        apply_hann_window_q15(&centered, &mut windowed);

        let mut re = [0i32; FFT_SIZE];
        let mut im = [0i32; FFT_SIZE];
        for (dst_re, &w) in re.iter_mut().zip(windowed.0.iter()) {
            *dst_re = w as i32;
        }

        fft_radix2_64(&mut re, &mut im);

        // Compute integer magnitudes for non-DC bins 1..=32 (250 Hz .. 8,000 Hz at 16 kHz)
        let mut mags = [0u32; FFT_SIZE / 2];
        let mut best_bin: usize = 0;
        let mut best_mag: u32 = 0;
        for bin in 1..=(FFT_SIZE / 2) {
            let rr = re[bin] as i64;
            let ii = im[bin] as i64;
            let mag = isqrt_u64((rr * rr + ii * ii) as u64);
            mags[bin - 1] = mag;
            if mag > best_mag {
                best_mag = mag;
                best_bin = bin;
            }
        }

        // Only report a dominant frequency above noise floor (~40)
        if best_mag >= 40 && sample_rate_hz > 0 {
            self.peak_freq_hz =
                (((best_bin as u64) * (sample_rate_hz as u64)) / (FFT_SIZE as u64))
                    .min(u16::MAX as u64) as u16;
        } else {
            self.peak_freq_hz = 0;
        }

        // Group 32 non-DC bins into 16 display bars (2 bins per bar, taking max magnitude).
        // Full-scale single-tone Hann-windowed bin magnitude is ~4096 (after 1/64 stage scaling).
        const FULL_SCALE_MAG: u32 = 2_048;
        for bar in 0..SPECTRUM_BARS {
            let m0 = mags[bar * 2];
            let m1 = mags[bar * 2 + 1];
            let m = if m0 >= m1 { m0 } else { m1 };
            let level = ((m.saturating_mul(100)) / FULL_SCALE_MAG).min(100) as u8;
            self.bars[bar] = level;
            if level >= self.peaks[bar] {
                self.peaks[bar] = level;
            } else {
                self.peaks[bar] = self.peaks[bar].saturating_sub(4).max(level);
            }
        }
    }

    /// Scales bar `idx` (`0..16`) into a vertical bar height in `0..=max_px`.
    #[inline]
    pub fn bar_height(&self, idx: usize, max_px: u16) -> u16 {
        if idx >= SPECTRUM_BARS || max_px == 0 {
            return 0;
        }
        (((self.bars[idx] as u32) * (max_px as u32)) / 100).min(max_px as u32) as u16
    }

    /// Scales peak-hold cap `idx` (`0..16`) into a vertical height in `0..=max_px`.
    #[inline]
    pub fn peak_height(&self, idx: usize, max_px: u16) -> u16 {
        if idx >= SPECTRUM_BARS || max_px == 0 {
            return 0;
        }
        (((self.peaks[idx] as u32) * (max_px as u32)) / 100).min(max_px as u32) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_and_dc_only_produce_zero_vu_and_near_zero_bars() {
        let mut spec = AudioSpectrumSnapshot::new();

        // Pure silence
        let zeros = [0i16; FFT_SIZE];
        spec.process_pcm_frame(&zeros, 16_000);
        assert_eq!(spec.vu_pct, 0);
        assert_eq!(spec.peak_freq_hz, 0);
        assert!(spec.bars.iter().all(|&b| b == 0));

        // Constant DC offset (+5000) is removed before FFT -> zero VU and zero bars
        let dc = [5000i16; FFT_SIZE];
        spec.process_pcm_frame(&dc, 16_000);
        assert_eq!(spec.vu_pct, 0);
        assert_eq!(spec.peak_freq_hz, 0);
        assert!(spec.bars.iter().all(|&b| b == 0));
    }

    #[test]
    fn pure_sine_waves_peak_at_expected_frequency_bins() {
        let sample_rate = 16_000u32;
        let bin_hz = (sample_rate / FFT_SIZE as u32) as i32; // 250 Hz

        for target_hz in [1_000u32, 2_500u32] {
            let mut pcm = [0i16; FFT_SIZE];
            for (n, slot) in pcm.iter_mut().enumerate() {
                let phase = 2.0 * core::f64::consts::PI * (target_hz as f64) * (n as f64)
                    / (sample_rate as f64);
                *slot = (phase.sin() * 14_000.0) as i16;
            }
            let mut spec = AudioSpectrumSnapshot::new();
            spec.process_pcm_frame(&pcm, sample_rate);
            let err = (spec.peak_freq_hz as i32 - target_hz as i32).abs();
            assert!(
                err <= bin_hz,
                "target={target_hz} Hz, got={} Hz (bin_hz={bin_hz})",
                spec.peak_freq_hz
            );
            assert!(spec.vu_pct >= 70);
        }
    }

    #[test]
    fn peak_hold_decay_and_bar_height_clamping() {
        let mut spec = AudioSpectrumSnapshot::new();
        let mut pcm = [0i16; FFT_SIZE];
        for (n, slot) in pcm.iter_mut().enumerate() {
            let phase = 2.0 * core::f64::consts::PI * 1_000.0 * (n as f64) / 16_000.0;
            *slot = (phase.sin() * 16_000.0) as i16;
        }
        spec.process_pcm_frame(&pcm, 16_000);
        // Bin 4 (1000 Hz) maps to bar index 1 ((4 - 1) / 2 = 1)
        let peak_before = spec.peaks[1];
        assert!(peak_before > 20);
        assert!(spec.bar_height(1, 60) <= 60);
        assert!(spec.peak_height(1, 60) <= 60);
        assert_eq!(spec.bar_height(99, 60), 0);

        // Feeding silence decays peak-hold smoothly by 4 per frame
        spec.process_pcm_frame(&[0i16; FFT_SIZE], 16_000);
        assert_eq!(spec.bars[1], 0);
        assert_eq!(spec.peaks[1], peak_before.saturating_sub(4));
    }

    #[test]
    fn hann_window_q15_alignment_symmetry_and_saturation_bounds() {
        assert_eq!(core::mem::align_of::<AlignedI16Frame>(), 16);
        assert_eq!(core::mem::size_of::<AlignedI16Frame>(), FFT_SIZE * 2);

        let mut src = AlignedI16Frame([i16::MAX; FFT_SIZE]);
        let mut dst = AlignedI16Frame([0i16; FFT_SIZE]);
        apply_hann_window_q15(&src, &mut dst);

        // Endpoints taper to exact 0; center peaks near Q15 max; symmetric across midpoint
        assert_eq!(dst.0[0], 0);
        assert_eq!(dst.0[FFT_SIZE - 1], 0);
        assert!(dst.0[31] > 32_700);
        assert_eq!(dst.0[31], dst.0[32]);
        for i in 0..(FFT_SIZE / 2) {
            assert_eq!(dst.0[i], dst.0[FFT_SIZE - 1 - i]);
        }

        // Negative extreme saturation does not wrap or panic
        src.0.fill(i16::MIN);
        apply_hann_window_q15(&src, &mut dst);
        assert_eq!(dst.0[0], 0);
        assert_eq!(dst.0[FFT_SIZE - 1], 0);
        assert!(dst.0[31] < -32_700);
    }

    #[test]
    fn fft_multi_frequency_accuracy_dc_rejection_and_short_blocks() {
        let sample_rate = 16_000u32;
        let bin_hz = (sample_rate / FFT_SIZE as u32) as i32;

        // Verify bins across low, mid, and high spectrum with superimposed DC offset
        for target_hz in [500u32, 1_500u32, 4_000u32, 6_000u32] {
            let mut pcm = [0i16; FFT_SIZE];
            for (n, slot) in pcm.iter_mut().enumerate() {
                let phase = 2.0 * core::f64::consts::PI * (target_hz as f64) * (n as f64)
                    / (sample_rate as f64);
                let val = (phase.sin() * 12_000.0) as i32 - 8_000; // strong negative DC offset
                *slot = val as i16;
            }
            let mut spec = AudioSpectrumSnapshot::new();
            spec.process_pcm_frame(&pcm, sample_rate);
            let err = (spec.peak_freq_hz as i32 - target_hz as i32).abs();
            assert!(
                err <= bin_hz,
                "target={target_hz} Hz, got={} Hz",
                spec.peak_freq_hz
            );
            assert!(spec.bars.iter().all(|&b| b <= 100));
            assert!(spec.peaks.iter().all(|&p| p <= 100));
        }

        // Empty slice decays peaks cleanly and reports 0 VU / 0 Hz
        let mut spec = AudioSpectrumSnapshot::new();
        spec.peaks[0] = 10;
        spec.process_pcm_frame(&[], sample_rate);
        assert_eq!(spec.vu_pct, 0);
        assert_eq!(spec.peak_freq_hz, 0);
        assert_eq!(spec.peaks[0], 6);
    }
}
