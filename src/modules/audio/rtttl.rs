//! Zero-heap RTTTL ringtone parser and integer square/sine waveform synthesizer.

/// Built-in RTTTL alert/demo melodies stored in Flash.
pub const BUILTIN_RTTTLS: [(&str, &str); 4] = [
    (
        "CyberAlert",
        "CyberAlert:d=16,o=6,b=160:c,e,g,c7,8p,g,c7,4e7",
    ),
    (
        "SuccessChime",
        "Success:d=16,o=5,b=180:c,e,g,8c6,p,g,4c6",
    ),
    (
        "RetroMario",
        "Mario:d=4,o=5,b=125:16e6,16e6,32p,8e6,16c6,8e6,8g6,8p,8g,8p",
    ),
    (
        "ClassicNokia",
        "Nokia:d=4,o=5,b=180:8e6,8d6,f#,g#,8c#6,8b,d,e,8b,8a,c#,e,2a",
    ),
];

/// Parsed RTTTL header defaults (`d`, `o`, `b`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RtttlHeader<'a> {
    pub title: &'a str,
    pub default_dur: u8,
    pub default_oct: u8,
    pub bpm: u16,
}

/// Single parsed RTTTL note or rest (`freq_hz == 0` for pause).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RtttlNote {
    pub freq_hz: u16,
    pub duration_ms: u16,
}

/// Base semitone frequencies in Hz for Octave 4 (`C4..=B4`).
/// Higher octaves (`5..=7`) shift left by `(octave - 4)`.
const OCTAVE4_HZ: [u16; 12] = [
    262, // C4
    277, // C#4
    294, // D4
    311, // D#4
    330, // E4
    349, // F4
    370, // F#4
    392, // G4
    415, // G#4
    440, // A4
    466, // A#4
    494, // B4
];

/// Streaming zero-heap RTTTL melody iterator.
#[derive(Clone, Debug)]
pub struct RtttlIter<'a> {
    pub header: RtttlHeader<'a>,
    rest: &'a str,
}

impl<'a> RtttlIter<'a> {
    pub fn parse(src: &'a str) -> Option<Self> {
        let trimmed = src.trim();
        let (title, after_title) = trimmed.split_once(':')?;
        let (defaults_str, notes_str) = after_title.split_once(':')?;

        let mut default_dur: u8 = 4;
        let mut default_oct: u8 = 6;
        let mut bpm: u16 = 63;

        for part in defaults_str.split(',') {
            let p = part.trim();
            if let Some((k, v)) = p.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if key.eq_ignore_ascii_case("d") {
                    if let Ok(d) = val.parse::<u8>()
                        && matches!(d, 1 | 2 | 4 | 8 | 16 | 32)
                    {
                        default_dur = d;
                    }
                } else if key.eq_ignore_ascii_case("o") {
                    if let Ok(o) = val.parse::<u8>()
                        && (4..=7).contains(&o)
                    {
                        default_oct = o;
                    }
                } else if key.eq_ignore_ascii_case("b")
                    && let Ok(b) = val.parse::<u16>()
                    && (20..=900).contains(&b)
                {
                    bpm = b;
                }
            }
        }

        Some(Self {
            header: RtttlHeader {
                title: title.trim(),
                default_dur,
                default_oct,
                bpm,
            },
            rest: notes_str.trim(),
        })
    }
}

impl Iterator for RtttlIter<'_> {
    type Item = RtttlNote;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.rest.is_empty() {
            let (tok_raw, rem) = match self.rest.split_once(',') {
                Some((t, r)) => (t, r),
                None => (self.rest, ""),
            };
            self.rest = rem;
            let tok = tok_raw.trim();
            if tok.is_empty() {
                continue;
            }
            if let Some(note) = parse_single_note(tok, &self.header) {
                return Some(note);
            }
        }
        None
    }
}

fn parse_single_note(tok: &str, hdr: &RtttlHeader<'_>) -> Option<RtttlNote> {
    let bytes = tok.as_bytes();
    let mut i = 0usize;

    // 1. Optional leading duration (1, 2, 4, 8, 16, 32)
    let mut dur_num: u16 = 0;
    let mut has_dur = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        dur_num = dur_num.saturating_mul(10).saturating_add((bytes[i] - b'0') as u16);
        has_dur = true;
        i += 1;
    }
    let dur_div = if has_dur && matches!(dur_num, 1 | 2 | 4 | 8 | 16 | 32) {
        dur_num as u32
    } else {
        hdr.default_dur as u32
    };

    if i >= bytes.len() {
        return None;
    }

    // 2. Note letter (c, d, e, f, g, a, b/h, p)
    let letter = bytes[i].to_ascii_lowercase();
    i += 1;
    let mut semitone: Option<usize> = match letter {
        b'c' => Some(0),
        b'd' => Some(2),
        b'e' => Some(4),
        b'f' => Some(5),
        b'g' => Some(7),
        b'a' => Some(9),
        b'b' | b'h' => Some(11),
        b'p' => None,
        _ => return None,
    };

    // 3. Optional sharp '#' or '_'
    if i < bytes.len() && (bytes[i] == b'#' || bytes[i] == b'_') {
        if let Some(s) = semitone {
            semitone = Some((s + 1).min(11));
        }
        i += 1;
    }

    // 4. Optional dot '.' and octave digit ('4'..='7') in either order
    let mut dotted = false;
    let mut octave = hdr.default_oct;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'.' {
            dotted = true;
        } else if (b'4'..=b'7').contains(&b) {
            octave = b - b'0';
        }
        i += 1;
    }

    let whole_ms = 240_000u32 / (hdr.bpm.max(20) as u32);
    let mut dur_ms = (whole_ms / dur_div.max(1)).max(10);
    if dotted {
        dur_ms = (dur_ms * 3) / 2;
    }

    let freq_hz = match semitone {
        Some(idx) => {
            let base = OCTAVE4_HZ[idx] as u32;
            let shift = octave.clamp(4, 7) - 4;
            (base << shift).min(20_000) as u16
        }
        None => 0,
    };

    Some(RtttlNote {
        freq_hz,
        duration_ms: dur_ms.min(10_000) as u16,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveShape {
    Square,
    SineApprox,
}

/// Zero-heap phase-accumulator tone synthesizer outputting stereo 16-bit PCM frames.
pub struct ToneSynth {
    sample_rate: u32,
    phase: u32,
    pub shape: WaveShape,
}

impl ToneSynth {
    pub const fn new(sample_rate: u32, shape: WaveShape) -> Self {
        Self {
            sample_rate,
            phase: 0,
            shape,
        }
    }

    /// Synthesizes `frames` stereo `[L, R]` `i16` samples into `out` (`out.len() >= frames * 2`),
    /// scaled by `volume` (`0..=100`), with a short tail gap to articulate consecutive notes.
    pub fn render_stereo(
        &mut self,
        freq_hz: u16,
        volume: u8,
        sample_offset: u32,
        total_note_samples: u32,
        out: &mut [i16],
    ) -> usize {
        let frames = out.len() / 2;
        let vol = volume.min(100) as i32;
        if freq_hz == 0 || vol == 0 || self.sample_rate == 0 {
            for s in &mut out[..frames * 2] {
                *s = 0;
            }
            return frames * 2;
        }
        let step = (((freq_hz as u64) << 32) / (self.sample_rate as u64)) as u32;
        // Max amplitude ~12000 (headroom against Class-D clipping) scaled by volume 0..100
        let amp = (12_000i32 * vol) / 100;
        let fade_samples = (self.sample_rate / 250).max(16); // ~4 ms anti-click ramp

        for f in 0..frames {
            let cur_idx = sample_offset.saturating_add(f as u32);
            let env_num = if cur_idx < fade_samples {
                cur_idx as i32
            } else if cur_idx + fade_samples > total_note_samples {
                total_note_samples.saturating_sub(cur_idx) as i32
            } else {
                fade_samples as i32
            };
            let env_amp = (amp * env_num) / (fade_samples as i32);

            let sample = match self.shape {
                WaveShape::Square => {
                    if (self.phase & 0x8000_0000) == 0 {
                        env_amp as i16
                    } else {
                        (-env_amp) as i16
                    }
                }
                WaveShape::SineApprox => {
                    // Fast integer parabola approximation of sin(2*pi*phase):
                    // x in -16384..16384 -> y = x * (16384 - |x|) >> 13 in -8192..8192
                    let p16 = (self.phase >> 16) as i32; // 0..65535
                    let tri = if p16 < 32768 {
                        p16 - 16384
                    } else {
                        49152 - p16
                    };
                    let parab = (tri * (16384 - tri.abs())) >> 13; // -8192..8192
                    ((parab * env_amp) >> 13).clamp(-32767, 32767) as i16
                }
            };
            self.phase = self.phase.wrapping_add(step);
            out[f * 2] = sample;
            out[f * 2 + 1] = sample;
        }
        frames * 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heapless::Vec;

    #[test]
    fn rtttl_parses_header_notes_dots_and_pauses() {
        let iter = RtttlIter::parse("Test:d=8,o=5,b=120:4a4,c#,p,16e6.,g.5").expect("valid RTTTL");
        assert_eq!(iter.header.title, "Test");
        assert_eq!(iter.header.default_dur, 8);
        assert_eq!(iter.header.default_oct, 5);
        assert_eq!(iter.header.bpm, 120);

        let notes: Vec<RtttlNote, 8> = iter.collect();
        assert_eq!(notes.len(), 5);
        // b=120 -> whole = 2000 ms, 4th = 500 ms, 8th = 250 ms, 16th = 125 ms
        assert_eq!(
            notes[0],
            RtttlNote {
                freq_hz: 440,
                duration_ms: 500
            }
        );
        assert_eq!(
            notes[1],
            RtttlNote {
                freq_hz: 277 * 2, // C#5
                duration_ms: 250
            }
        );
        assert_eq!(
            notes[2],
            RtttlNote {
                freq_hz: 0,
                duration_ms: 250
            }
        );
        assert_eq!(
            notes[3],
            RtttlNote {
                freq_hz: 330 * 4, // E6
                duration_ms: 187  // 125 * 1.5
            }
        );
        assert_eq!(
            notes[4],
            RtttlNote {
                freq_hz: 392 * 2, // G5 dotted 8th
                duration_ms: 375
            }
        );
    }

    #[test]
    fn tone_synth_respects_volume_and_zero_rest() {
        let mut synth = ToneSynth::new(16_000, WaveShape::SineApprox);
        let mut buf = [0i16; 128];
        let n = synth.render_stereo(0, 80, 0, 1000, &mut buf);
        assert_eq!(n, 128);
        assert!(buf.iter().all(|&s| s == 0));

        let _ = synth.render_stereo(440, 80, 200, 2000, &mut buf);
        assert!(buf.iter().any(|&s| s > 1000));
        assert!(buf.iter().any(|&s| s < -1000));

        synth.shape = WaveShape::Square;
        let _ = synth.render_stereo(880, 50, 200, 2000, &mut buf);
        assert!(buf.iter().any(|&s| s == 6000 || s == -6000));
    }
}
