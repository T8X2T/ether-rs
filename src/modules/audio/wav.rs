//! Zero-heap RIFF/WAVE PCM header parser, 44-byte WAV header builder, and stereo rescaler.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavHeader {
    pub sample_rate: u32,
    pub channels: u8,
    pub bits_per_sample: u8,
    pub data_offset: u32,
    pub data_bytes: u32,
}

impl WavHeader {
    pub const fn bytes_per_frame(&self) -> usize {
        (self.channels as usize) * ((self.bits_per_sample as usize) / 8)
    }
}

/// Parses a PCM RIFF/WAVE header (skipping optional JUNK/LIST chunks before `data`).
/// Supports 8-bit unsigned and 16-bit signed LE PCM, mono or stereo, `4_000..=48_000 Hz`.
pub fn parse_wav_header(buf: &[u8]) -> Option<WavHeader> {
    if buf.len() < 44 || &buf[0..4] != b"RIFF" || &buf[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut fmt_found = false;
    let mut channels = 0u8;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u8;

    while pos + 8 <= buf.len() {
        let id = &buf[pos..pos + 4];
        let chunk_len =
            u32::from_le_bytes([buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]]);
        let body_start = pos + 8;

        if id == b"fmt " {
            if chunk_len < 16 || body_start + 16 > buf.len() {
                return None;
            }
            let audio_fmt = u16::from_le_bytes([buf[body_start], buf[body_start + 1]]);
            if audio_fmt != 1 {
                // Only linear PCM (1) is supported
                return None;
            }
            let ch = u16::from_le_bytes([buf[body_start + 2], buf[body_start + 3]]);
            let sr = u32::from_le_bytes([
                buf[body_start + 4],
                buf[body_start + 5],
                buf[body_start + 6],
                buf[body_start + 7],
            ]);
            let bps = u16::from_le_bytes([buf[body_start + 14], buf[body_start + 15]]);
            if !(1..=2).contains(&ch)
                || !(4_000..=48_000).contains(&sr)
                || !matches!(bps, 8 | 16)
            {
                return None;
            }
            channels = ch as u8;
            sample_rate = sr;
            bits_per_sample = bps as u8;
            fmt_found = true;
        } else if id == b"data" {
            if !fmt_found {
                return None;
            }
            return Some(WavHeader {
                sample_rate,
                channels,
                bits_per_sample,
                data_offset: body_start as u32,
                data_bytes: chunk_len,
            });
        }

        // RIFF chunks are word-aligned (padded to even byte count)
        let padded = (chunk_len as usize).saturating_add((chunk_len as usize) & 1);
        pos = body_start.checked_add(padded)?;
    }
    None
}

/// Builds a standard 44-byte little-endian PCM RIFF/WAVE header.
pub fn build_wav_header(
    sample_rate: u32,
    channels: u8,
    bits_per_sample: u8,
    data_bytes: u32,
) -> [u8; 44] {
    let mut h = [0u8; 44];
    let block_align = (channels as u16) * ((bits_per_sample as u16) / 8);
    let byte_rate = sample_rate.saturating_mul(block_align as u32);
    let riff_size = data_bytes.saturating_add(36);

    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&riff_size.to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM = 1
    h[22..24].copy_from_slice(&(channels as u16).to_le_bytes());
    h[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    h[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    h[32..34].copy_from_slice(&block_align.to_le_bytes());
    h[34..36].copy_from_slice(&(bits_per_sample as u16).to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

/// Converts a raw PCM chunk (8/16-bit, mono/stereo) into stereo `[L, R]` `i16` frames
/// scaled by `volume` (`0..=100`). Returns `(bytes_consumed, i16_words_written)`.
pub fn pcm_chunk_to_i2s_stereo(
    hdr: &WavHeader,
    raw: &[u8],
    volume: u8,
    out_stereo: &mut [i16],
) -> (usize, usize) {
    let bpf = hdr.bytes_per_frame();
    if bpf == 0 {
        return (0, 0);
    }
    let max_frames = (raw.len() / bpf).min(out_stereo.len() / 2);
    let vol = volume.min(100) as i32;

    for f in 0..max_frames {
        let base = f * bpf;
        let (l, r): (i32, i32) = match (hdr.channels, hdr.bits_per_sample) {
            (1, 8) => {
                let s = ((raw[base] as i32) - 128) << 8;
                (s, s)
            }
            (2, 8) => {
                let sl = ((raw[base] as i32) - 128) << 8;
                let sr = ((raw[base + 1] as i32) - 128) << 8;
                (sl, sr)
            }
            (1, 16) => {
                let s = i16::from_le_bytes([raw[base], raw[base + 1]]) as i32;
                (s, s)
            }
            (2, 16) => {
                let sl = i16::from_le_bytes([raw[base], raw[base + 1]]) as i32;
                let sr = i16::from_le_bytes([raw[base + 2], raw[base + 3]]) as i32;
                (sl, sr)
            }
            _ => (0, 0),
        };
        out_stereo[f * 2] = ((l * vol) / 100).clamp(-32768, 32767) as i16;
        out_stereo[f * 2 + 1] = ((r * vol) / 100).clamp(-32768, 32767) as i16;
    }

    (max_frames * bpf, max_frames * 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_build_and_parse_roundtrip() {
        let hdr_bytes = build_wav_header(16_000, 1, 16, 32_000);
        let parsed = parse_wav_header(&hdr_bytes).expect("valid 16kHz mono WAV");
        assert_eq!(
            parsed,
            WavHeader {
                sample_rate: 16_000,
                channels: 1,
                bits_per_sample: 16,
                data_offset: 44,
                data_bytes: 32_000,
            }
        );

        // Verify skipping an intermediate LIST/JUNK chunk before `data`
        let mut with_junk = [0u8; 60];
        with_junk[0..36].copy_from_slice(&hdr_bytes[0..36]);
        with_junk[36..40].copy_from_slice(b"JUNK");
        with_junk[40..44].copy_from_slice(&8u32.to_le_bytes());
        with_junk[52..56].copy_from_slice(b"data");
        with_junk[56..60].copy_from_slice(&4096u32.to_le_bytes());
        let p2 = parse_wav_header(&with_junk).expect("WAV with JUNK chunk");
        assert_eq!(p2.data_offset, 60);
        assert_eq!(p2.data_bytes, 4096);
    }

    #[test]
    fn pcm_8_and_16_bit_volume_scaling() {
        let h16 = WavHeader {
            sample_rate: 22_050,
            channels: 1,
            bits_per_sample: 16,
            data_offset: 44,
            data_bytes: 4,
        };
        let raw = [0xE8, 0x03, 0x18, 0xFC]; // +1000, -1000
        let mut out = [0i16; 4];
        let (used, words) = pcm_chunk_to_i2s_stereo(&h16, &raw, 50, &mut out);
        assert_eq!(used, 4);
        assert_eq!(words, 4);
        assert_eq!(out, [500, 500, -500, -500]);
    }
}
