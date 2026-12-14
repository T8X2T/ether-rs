//! PDM-to-PCM symmetric `sinc²` (Bartlett) decimator, DC-blocking filter, and VU meter calculator.

/// Target PCM WAV recording sample rate (`16 kHz` mono 16-bit).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const MIC_PCM_RATE_HZ: u32 = 16_000;
/// Oversampling ratio (`64` PDM 1-bit clocks per PCM sample -> `1.024 MHz` PDM clock on `GPIO39`).
pub const PDM_DECIMATION_BITS: usize = 64;
pub const PDM_BYTES_PER_SAMPLE: usize = PDM_DECIMATION_BITS / 8;

/// Zero-heap symmetric triangular (`sinc²`) 64-tap PDM decimator with anti-pop DC blocker.
#[derive(Clone, Debug, Default)]
pub struct PdmDecimator {
    prev_x: i32,
    prev_y: i32,
    primed: bool,
}

impl PdmDecimator {
    pub const fn new() -> Self {
        Self {
            prev_x: 0,
            prev_y: 0,
            primed: false,
        }
    }

    /// Decimates raw PDM bitstream bytes (`8 bytes = 64 bits` per output `i16` PCM sample).
    /// Returns `(bytes_consumed, pcm_samples_written)`.
    pub fn decimate(&mut self, pdm_bytes: &[u8], out_pcm: &mut [i16]) -> (usize, usize) {
        let count = (pdm_bytes.len() / PDM_BYTES_PER_SAMPLE).min(out_pcm.len());
        for idx in 0..count {
            let chunk = &pdm_bytes[idx * PDM_BYTES_PER_SAMPLE..(idx + 1) * PDM_BYTES_PER_SAMPLE];
            // Symmetric 64-tap Bartlett (`sinc²`) window: weights 1..=32 then 32..=1 (sum = 1056).
            // Cancels alternating 0xAA / 0x55 idle sigma-delta patterns to exact 0 without phase bias.
            let mut acc: i32 = 0;
            let mut k: i32 = 0;
            for &byte in chunk {
                let mut b = byte;
                for _ in 0..8 {
                    let w = if k < 32 { k + 1 } else { 64 - k };
                    if (b & 0x80) != 0 {
                        acc += w;
                    } else {
                        acc -= w;
                    }
                    b <<= 1;
                    k += 1;
                }
            }

            if !self.primed {
                self.prev_x = acc;
                self.prev_y = 0;
                self.primed = true;
                out_pcm[idx] = 0;
                continue;
            }

            // 1st-order DC-blocking high-pass (`y[n] = x[n] - x[n-1] + 31/32*y[n-1]`)
            let y = (acc - self.prev_x) + ((self.prev_y * 31) >> 5);
            self.prev_x = acc;
            self.prev_y = y;

            // Full-scale swing ±2112 * 15 = ±31680
            out_pcm[idx] = (y * 15).clamp(-32768, 32767) as i16;
        }
        (count * PDM_BYTES_PER_SAMPLE, count)
    }
}

/// Computes a `0..=100%` VU meter level from a block of 16-bit PCM samples.
pub fn compute_vu_pct(samples: &[i16]) -> u8 {
    if samples.is_empty() {
        return 0;
    }
    let mut peak: i32 = 0;
    for &s in samples {
        let a = (s as i32).abs();
        if a > peak {
            peak = a;
        }
    }
    // Map 0..16384 speech peak to 0..100%
    ((peak.saturating_mul(100)) / 16_384).clamp(0, 100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdm_decimator_rejects_dc_and_passes_ac_tone() {
        let mut dec = PdmDecimator::new();
        // Alternating 0xAA (50% duty sigma-delta silence) cancels to exact 0
        let silence = [0xAAu8; 64];
        let mut pcm = [0i16; 8];
        let (used, written) = dec.decimate(&silence, &mut pcm);
        assert_eq!(used, 64);
        assert_eq!(written, 8);
        assert_eq!(pcm[7], 0);
        assert_eq!(compute_vu_pct(&pcm), 0);

        // Strong AC modulation (all-1s vs all-0s blocks) produces high amplitude & VU > 50%
        let loud = [
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let mut loud_pcm = [0i16; 4];
        let _ = dec.decimate(&loud, &mut loud_pcm);
        assert!(compute_vu_pct(&loud_pcm) > 50);
    }
}
