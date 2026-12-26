//! PDM-to-PCM symmetric `sinc²` (Bartlett) decimator, DC-blocking filter, and VU meter calculator.
//!
//! Note on ESP32-S3 hardware PDM2PCM (`I2S0`): on the LilyGO T-Embed CC1101, `SPM1423HM4H-B`
//! `MIC_CLK` is wired to `GPIO39` (used as I2S `BCLK` at 1.024 MHz) while `GPIO40` (`WS`) is
//! shared with `TFT_RST`, and `esp-hal 1.0.0-rc.0` does not expose a safe PDM2PCM master RX API.
//! Instead, [`PdmDecimator`] accelerates the 64-tap symmetric Bartlett window via two 256-byte
//! flash lookup tables + branchless popcount, eliminating all per-bit inner-loop branching while
//! maintaining bit-exact numerical equivalence to the reference 64-tap dot product.

/// Target PCM WAV recording sample rate (`16 kHz` mono 16-bit).
#[cfg_attr(not(target_arch = "xtensa"), allow(dead_code))]
pub const MIC_PCM_RATE_HZ: u32 = 16_000;
/// Oversampling ratio (`64` PDM 1-bit clocks per PCM sample -> `1.024 MHz` PDM clock on `GPIO39`).
pub const PDM_DECIMATION_BITS: usize = 64;
pub const PDM_BYTES_PER_SAMPLE: usize = PDM_DECIMATION_BITS / 8;

/// Builds the ascending intra-byte Bartlett weight sum for each byte value `0..=255`:
/// `sum_{j=0..7} sign(bit_{7-j}(b)) * (j + 1)` (range `[-36, +36]`).
const fn build_bartlett_asc_lut() -> [i8; 256] {
    let mut lut = [0i8; 256];
    let mut b = 0usize;
    while b < 256 {
        let mut acc: i32 = 0;
        let mut j = 0usize;
        while j < 8 {
            let w = (j + 1) as i32;
            if ((b >> (7 - j)) & 1) != 0 {
                acc += w;
            } else {
                acc -= w;
            }
            j += 1;
        }
        lut[b] = acc as i8;
        b += 1;
    }
    lut
}

/// Builds the descending intra-byte Bartlett weight sum for each byte value `0..=255`:
/// `sum_{j=0..7} sign(bit_{7-j}(b)) * (8 - j)` (range `[-36, +36]`).
const fn build_bartlett_desc_lut() -> [i8; 256] {
    let mut lut = [0i8; 256];
    let mut b = 0usize;
    while b < 256 {
        let mut acc: i32 = 0;
        let mut j = 0usize;
        while j < 8 {
            let w = (8 - j) as i32;
            if ((b >> (7 - j)) & 1) != 0 {
                acc += w;
            } else {
                acc -= w;
            }
            j += 1;
        }
        lut[b] = acc as i8;
        b += 1;
    }
    lut
}

static BARTLETT_ASC_LUT: [i8; 256] = build_bartlett_asc_lut();
static BARTLETT_DESC_LUT: [i8; 256] = build_bartlett_desc_lut();

/// Signed bit balance of a byte: `(#ones - #zeros) = 2 * popcount(b) - 8` (range `[-8, +8]`).
#[inline(always)]
const fn signed_popcount(b: u8) -> i32 {
    (b.count_ones() as i32) * 2 - 8
}

/// Branchless 64-tap symmetric Bartlett (`sinc²`) dot product over 8 PDM bytes (weights `1..=32` then `32..=1`).
///
/// Cancels alternating `0xAA` / `0x55` idle sigma-delta patterns to exact 0 without phase bias.
#[inline(always)]
fn bartlett_64_dot(chunk: &[u8; PDM_BYTES_PER_SAMPLE]) -> i32 {
    let base = (signed_popcount(chunk[1]) + signed_popcount(chunk[6])) * 8
        + (signed_popcount(chunk[2]) + signed_popcount(chunk[5])) * 16
        + (signed_popcount(chunk[3]) + signed_popcount(chunk[4])) * 24;
    base + BARTLETT_ASC_LUT[chunk[0] as usize] as i32
        + BARTLETT_ASC_LUT[chunk[1] as usize] as i32
        + BARTLETT_ASC_LUT[chunk[2] as usize] as i32
        + BARTLETT_ASC_LUT[chunk[3] as usize] as i32
        + BARTLETT_DESC_LUT[chunk[4] as usize] as i32
        + BARTLETT_DESC_LUT[chunk[5] as usize] as i32
        + BARTLETT_DESC_LUT[chunk[6] as usize] as i32
        + BARTLETT_DESC_LUT[chunk[7] as usize] as i32
}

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
        let (chunks, _) = pdm_bytes[..count * PDM_BYTES_PER_SAMPLE].as_chunks::<PDM_BYTES_PER_SAMPLE>();
        for (idx, chunk) in chunks.iter().enumerate() {
            let acc = bartlett_64_dot(chunk);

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

    /// Reference bit-by-bit 64-tap symmetric Bartlett dot product for equivalence testing.
    fn reference_bartlett_64_dot(chunk: &[u8; PDM_BYTES_PER_SAMPLE]) -> i32 {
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
        acc
    }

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

    #[test]
    fn lut_bartlett_matches_bit_by_bit_reference_exactly() {
        // Edge patterns
        for &fill in &[0x00u8, 0xFF, 0xAA, 0x55, 0xF0, 0x0F, 0x81, 0x7E] {
            let chunk = [fill; PDM_BYTES_PER_SAMPLE];
            assert_eq!(bartlett_64_dot(&chunk), reference_bartlett_64_dot(&chunk));
        }

        // Single-bit impulse at every one of the 64 bit positions
        for bit in 0..64 {
            let mut chunk = [0u8; PDM_BYTES_PER_SAMPLE];
            chunk[bit / 8] = 0x80 >> (bit % 8);
            assert_eq!(
                bartlett_64_dot(&chunk),
                reference_bartlett_64_dot(&chunk),
                "mismatch at impulse bit {bit}"
            );
        }

        // Deterministic PRNG stream of 256 samples (2048 PDM bytes)
        let mut state: u32 = 0x1357_9BDF;
        let mut ref_prev_x = 0i32;
        let mut ref_prev_y = 0i32;
        let mut ref_primed = false;
        let mut fast = PdmDecimator::new();

        for _ in 0..256 {
            let mut chunk = [0u8; PDM_BYTES_PER_SAMPLE];
            for b in chunk.iter_mut() {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                *b = (state & 0xFF) as u8;
            }
            let ref_acc = reference_bartlett_64_dot(&chunk);
            assert_eq!(bartlett_64_dot(&chunk), ref_acc);

            let ref_out = if !ref_primed {
                ref_prev_x = ref_acc;
                ref_prev_y = 0;
                ref_primed = true;
                0i16
            } else {
                let y = (ref_acc - ref_prev_x) + ((ref_prev_y * 31) >> 5);
                ref_prev_x = ref_acc;
                ref_prev_y = y;
                (y * 15).clamp(-32768, 32767) as i16
            };

            let mut fast_out = [0i16; 1];
            let (consumed, written) = fast.decimate(&chunk, &mut fast_out);
            assert_eq!((consumed, written), (8, 1));
            assert_eq!(fast_out[0], ref_out);
        }
    }
}
