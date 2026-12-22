use crate::boards::api::AudioDisplayMuxContract;
use embedded_graphics_core::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Size},
    pixelcolor::{Rgb565, raw::RawU16},
    prelude::*,
    primitives::Rectangle,
};

pub use crate::boards::board::{SCREEN_HEIGHT, SCREEN_WIDTH, STRIP_HEIGHT};

/// Landscape screen orientation (`0°` normal or `180°` flipped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenRotation {
    Deg0,
    Deg180,
}

impl ScreenRotation {
    pub const fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg180 => 180,
        }
    }

    pub const fn from_degrees(deg: u16) -> Option<Self> {
        match deg {
            0 => Some(Self::Deg0),
            180 => Some(Self::Deg180),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg180,
            Self::Deg180 => Self::Deg0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Deg0 => "0 deg",
            Self::Deg180 => "180 deg",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayBrightness {
    Pct5,
    Pct10,
    Pct20,
    Pct40,
    Pct60,
    Pct80,
    Pct100,
}

/// AW9364 1-wire pulse-dimming LED driver constants (LilyGO T-Embed CC1101 `IO21`).
#[allow(dead_code)]
pub const AW9364_MIN_LEVEL: u8 = 1;
#[allow(dead_code)]
pub const AW9364_MAX_LEVEL: u8 = 16;
#[allow(dead_code)]
pub const AW9364_DIM_LEVEL: u8 = 1;
/// Shutdown LOW pulse duration (`>= 2.5 ms` per AW9364 datasheet).
#[allow(dead_code)]
pub const AW9364_SHUTDOWN_US: u32 = 3_500;
/// Power-on start HIGH settle time before first dimming pulse (`>= 20–30 us` per datasheet).
#[allow(dead_code)]
pub const AW9364_START_US: u32 = 35;
/// Single dimming pulse LOW duration (`0.5..500 us` per datasheet).
#[allow(dead_code)]
pub const AW9364_PULSE_LOW_US: u32 = 2;
/// Single dimming pulse HIGH duration (`>= 0.5 us` per datasheet).
#[allow(dead_code)]
pub const AW9364_PULSE_HIGH_US: u32 = 2;

/// Computes the number of AW9364 1-wire dimming pulses required after power-on (`t_START`, which
/// initializes at level `16` = 100%) to select `level` (`1..=16`).
///
/// Level `16` (100%) emits `0` pulses; level `1` (5% / lowest) emits `15` pulses.
#[allow(dead_code)]
pub const fn aw9364_pulses_for_level(level: u8) -> u8 {
    let clamped = if level < AW9364_MIN_LEVEL {
        AW9364_MIN_LEVEL
    } else if level > AW9364_MAX_LEVEL {
        AW9364_MAX_LEVEL
    } else {
        level
    };
    AW9364_MAX_LEVEL - clamped
}

impl DisplayBrightness {
    pub const fn pct(self) -> u8 {
        match self {
            Self::Pct5 => 5,
            Self::Pct10 => 10,
            Self::Pct20 => 20,
            Self::Pct40 => 40,
            Self::Pct60 => 60,
            Self::Pct80 => 80,
            Self::Pct100 => 100,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pct5 => "5%",
            Self::Pct10 => "10%",
            Self::Pct20 => "20%",
            Self::Pct40 => "40%",
            Self::Pct60 => "60%",
            Self::Pct80 => "80%",
            Self::Pct100 => "100%",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Pct5 => Self::Pct10,
            Self::Pct10 => Self::Pct20,
            Self::Pct20 => Self::Pct40,
            Self::Pct40 => Self::Pct60,
            Self::Pct60 => Self::Pct80,
            Self::Pct80 => Self::Pct100,
            Self::Pct100 => Self::Pct5,
        }
    }

    pub const fn from_pct(pct: u8) -> Option<Self> {
        match pct {
            5 => Some(Self::Pct5),
            10 => Some(Self::Pct10),
            20 => Some(Self::Pct20),
            40 => Some(Self::Pct40),
            60 => Some(Self::Pct60),
            80 => Some(Self::Pct80),
            100 => Some(Self::Pct100),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub const fn gamma_duty_8bit(self) -> u32 {
        match self {
            Self::Pct5 => 8,
            Self::Pct10 => 18,
            Self::Pct20 => 34,
            Self::Pct40 => 72,
            Self::Pct60 => 118,
            Self::Pct80 => 178,
            Self::Pct100 => 255,
        }
    }

    /// Maps the 7 UI brightness presets to native AW9364 1-wire current levels (`1..=16`).
    #[allow(dead_code)]
    pub const fn aw9364_level(self) -> u8 {
        match self {
            Self::Pct5 => 1,
            Self::Pct10 => 2,
            Self::Pct20 => 4,
            Self::Pct40 => 7,
            Self::Pct60 => 10,
            Self::Pct80 => 13,
            Self::Pct100 => 16,
        }
    }

    /// Returns the number of AW9364 dimming pulses after `t_START` for this preset.
    #[allow(dead_code)]
    pub const fn aw9364_pulses(self) -> u8 {
        aw9364_pulses_for_level(self.aw9364_level())
    }
}

/// Scalar 2-byte RGB565 fill over complete pixel pairs (`[hi, lo]`).
#[inline]
fn fill_rgb565_scalar(dst: &mut [u8], hi: u8, lo: u8) {
    for px in dst.chunks_exact_mut(2) {
        px[0] = hi;
        px[1] = lo;
    }
}

/// Fast 16-byte aligned middle-span fill: writes `blocks * 16` bytes (`blocks * 8` RGB565 pixels)
/// starting at `ptr`.
///
/// # Safety
/// - `ptr` must be 16-byte aligned and valid for writes of `blocks * 16` bytes.
/// - `blocks` must be `> 0`.
/// - The memory range `[ptr, ptr + blocks * 16)` must not alias any other live reference.
#[cfg(target_arch = "xtensa")]
#[inline]
unsafe fn fill_rgb565_aligned16_blocks(ptr: *mut u8, blocks: usize, hi: u8, lo: u8) {
    // Little-endian Xtensa LX7: `[hi, lo, hi, lo]` in memory corresponds to `from_le_bytes`.
    let word: u32 = u32::from_le_bytes([hi, lo, hi, lo]);
    // SAFETY:
    // - Caller guarantees `ptr` is 16-byte aligned, exclusively owned, and valid for `blocks * 16`
    //   bytes with `blocks > 0`.
    // - Bit 3 (`0x08`) of `CPENABLE` enables ESP32-S3 Coprocessor 3 (PIE / `cop_ai`), preserved
    //   across interrupts by `xtensa-lx-rt`.
    // - `ee.movi.32.q` broadcasts `word` across all four 32-bit lanes of `q0`, and each
    //   `ee.vst.128.ip q0, {ptr}, 16` writes 16 bytes and advances `ptr` by 16.
    // - Only `q0` (PIE scratch, unused by Rust/LLVM codegen and ISRs) plus declared `inout(reg)`
    //   operands `{ptr}`, `{blocks}`, `{tmp}`, `{tmp2}` are modified.
    unsafe {
        core::arch::asm!(
            "rsr.cpenable {tmp}",
            "movi.n {tmp2}, 8",
            "or {tmp}, {tmp}, {tmp2}",
            "wsr.cpenable {tmp}",
            "rsync",
            "ee.movi.32.q q0, {word}, 0",
            "ee.movi.32.q q0, {word}, 1",
            "ee.movi.32.q q0, {word}, 2",
            "ee.movi.32.q q0, {word}, 3",
            "2:",
            "ee.vst.128.ip q0, {ptr}, 16",
            "addi {blocks}, {blocks}, -1",
            "bnez {blocks}, 2b",
            ptr = inout(reg) ptr => _,
            blocks = inout(reg) blocks => _,
            word = in(reg) word,
            tmp = out(reg) _,
            tmp2 = out(reg) _,
            options(nostack),
        );
    }
}

/// Portable 64-bit word-fill for 16-byte aligned spans on non-Xtensa targets (host tests).
///
/// # Safety
/// - `ptr` must be 16-byte aligned (therefore 8-byte aligned) and valid for writes of `blocks * 16`
///   bytes with `blocks > 0`.
/// - The memory range must not alias any other live reference.
#[cfg(not(target_arch = "xtensa"))]
#[inline]
unsafe fn fill_rgb565_aligned16_blocks(ptr: *mut u8, blocks: usize, hi: u8, lo: u8) {
    let word64 = u64::from_ne_bytes([hi, lo, hi, lo, hi, lo, hi, lo]);
    let mut dst64 = ptr.cast::<u64>();
    for _ in 0..blocks {
        // SAFETY: `ptr` is 16-byte aligned and valid for `blocks * 2` `u64` writes.
        unsafe {
            dst64.write(word64);
            dst64.add(1).write(word64);
            dst64 = dst64.add(2);
        }
    }
}

/// Fills complete big-endian RGB565 pixel pairs (`[hi, lo]`) across `dst`.
///
/// Splits `dst` into an unaligned head (`< 16` B), a 16-byte aligned middle span accelerated
/// with ESP32-S3 PIE 128-bit stores (`ee.vst.128.ip`, 8 pixels/instruction) on Xtensa, and a
/// trailing tail (`< 16` B). Odd-aligned pointers or odd trailing bytes are handled safely.
pub fn fill_rgb565_slice(dst: &mut [u8], hi: u8, lo: u8) {
    let even_len = dst.len() & !1;
    if even_len == 0 {
        return;
    }
    let slice = &mut dst[..even_len];
    let align_off = slice.as_mut_ptr().align_offset(16);
    if align_off >= even_len || (align_off & 1) != 0 {
        fill_rgb565_scalar(slice, hi, lo);
        return;
    }

    let (head, rest) = slice.split_at_mut(align_off);
    fill_rgb565_scalar(head, hi, lo);

    let mid_bytes = rest.len() & !15;
    let blocks = mid_bytes / 16;
    if blocks > 0 {
        let (mid, tail) = rest.split_at_mut(mid_bytes);
        // SAFETY: `mid.as_mut_ptr()` was advanced by `align_offset(16)` so it is 16-byte aligned,
        // `mid.len() == blocks * 16` with `blocks > 0`, and `&mut [u8]` guarantees exclusive access.
        unsafe {
            fill_rgb565_aligned16_blocks(mid.as_mut_ptr(), blocks, hi, lo);
        }
        fill_rgb565_scalar(tail, hi, lo);
    } else {
        fill_rgb565_scalar(rest, hi, lo);
    }
}

pub struct StripCanvas {
    y: u16,
    buffer: &'static mut [u8],
}

impl StripCanvas {
    pub const fn new(buffer: &'static mut [u8]) -> Self {
        Self { y: 0, buffer }
    }

    pub fn begin_strip(&mut self, y: u16, bg: Rgb565) {
        self.y = y;
        let [hi, lo] = RawU16::from(bg).into_inner().to_be_bytes();
        fill_rgb565_slice(self.buffer, hi, lo);
    }

    pub fn y(&self) -> u16 {
        self.y
    }

    pub fn bytes(&self) -> &[u8] {
        self.buffer
    }
}

impl OriginDimensions for StripCanvas {
    fn size(&self) -> Size {
        Size::new(SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32)
    }
}

impl DrawTarget for StripCanvas {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        let y_min = self.y as i32;
        let y_max = y_min + STRIP_HEIGHT as i32;
        for Pixel(coord, color) in pixels {
            if coord.x < 0 || coord.x >= SCREEN_WIDTH as i32 || coord.y < y_min || coord.y >= y_max
            {
                continue;
            }
            let local_y = (coord.y - y_min) as usize;
            let idx = (local_y * SCREEN_WIDTH as usize + coord.x as usize) * 2;
            let raw = RawU16::from(color).into_inner().to_be_bytes();
            self.buffer[idx] = raw[0];
            self.buffer[idx + 1] = raw[1];
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Self::Color) -> Result<(), Self::Error> {
        let w = area.size.width as i32;
        let h = area.size.height as i32;
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        let y_min = self.y as i32;
        let y_max = y_min + STRIP_HEIGHT as i32;
        let x0 = area.top_left.x.max(0);
        let x1 = area.top_left.x.saturating_add(w).min(SCREEN_WIDTH as i32);
        let y0 = area.top_left.y.max(y_min);
        let y1 = area.top_left.y.saturating_add(h).min(y_max);
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        let [hi, lo] = RawU16::from(color).into_inner().to_be_bytes();
        let stride = SCREEN_WIDTH as usize * 2;
        let col_start = x0 as usize * 2;
        let col_end = x1 as usize * 2;
        for py in y0..y1 {
            let row_off = (py - y_min) as usize * stride;
            let row_slice = &mut self.buffer[row_off + col_start..row_off + col_end];
            fill_rgb565_slice(row_slice, hi, lo);
        }
        Ok(())
    }
}

pub trait DisplayPort:
    DrawTarget<Color = Rgb565, Error = core::convert::Infallible> + OriginDimensions
{
    type AudioMux: AudioDisplayMuxContract;

    fn begin_strip(&mut self, y: u16, bg: Rgb565);
    async fn flush_strip(&mut self) -> Result<(), ()>;
    #[allow(dead_code)]
    async fn init(&mut self);
    async fn set_rotation(&mut self, rotation: ScreenRotation);
    fn set_brightness(&mut self, brightness: DisplayBrightness);
    fn set_backlight_dim(&mut self);
    fn set_backlight_off(&mut self);
    async fn sleep(&mut self);
    async fn reinit_after_audio(&mut self, rotation: ScreenRotation, brightness: DisplayBrightness);
    fn audio_mux(&self) -> &Self::AudioMux;
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_graphics_core::geometry::Point;

    #[test]
    fn fill_rgb565_slice_matches_reference_across_lengths_and_alignments() {
        #[repr(C, align(16))]
        struct AlignedBacking([u8; 256]);

        const SENTINEL: u8 = 0x5A;
        let lengths = [0usize, 2, 4, 14, 16, 18, 30, 32, 34, 64, 128];
        let offsets = [0usize, 2, 4, 6, 8, 10, 12, 14];
        let colors = [(0x00u8, 0x00u8), (0xFF, 0xFF), (0xF8, 0x00), (0x12, 0x34)];

        for &(hi, lo) in &colors {
            for &off in &offsets {
                for &len in &lengths {
                    let mut actual = AlignedBacking([SENTINEL; 256]);
                    let mut expected = AlignedBacking([SENTINEL; 256]);

                    fill_rgb565_slice(&mut actual.0[off..off + len], hi, lo);
                    for px in expected.0[off..off + len].chunks_exact_mut(2) {
                        px[0] = hi;
                        px[1] = lo;
                    }
                    assert_eq!(
                        actual.0, expected.0,
                        "mismatch for color=({hi:#04x},{lo:#04x}) off={off} len={len}"
                    );
                }
            }
        }

        // Odd-aligned start and odd length: fills complete pairs and leaves trailing byte untouched.
        let mut odd_buf = AlignedBacking([SENTINEL; 256]);
        fill_rgb565_slice(&mut odd_buf.0[1..36], 0xAB, 0xCD);
        assert_eq!(odd_buf.0[0], SENTINEL);
        for i in (1..35).step_by(2) {
            assert_eq!(odd_buf.0[i], 0xAB);
            assert_eq!(odd_buf.0[i + 1], 0xCD);
        }
        assert_eq!(odd_buf.0[35], SENTINEL);
    }

    #[test]
    fn strip_canvas_begin_strip_fills_entire_buffer_with_rgb565() {
        let buf = Box::leak(Box::new([0u8; SCREEN_WIDTH as usize * STRIP_HEIGHT as usize * 2]));
        let mut canvas = StripCanvas::new(buf);
        let bg = Rgb565::new(5, 21, 19);
        let bg_bytes = RawU16::from(bg).into_inner().to_be_bytes();

        canvas.begin_strip(40, bg);
        assert_eq!(canvas.y(), 40);
        for px in canvas.bytes().chunks_exact(2) {
            assert_eq!(px, &bg_bytes);
        }
    }

    #[test]
    fn strip_canvas_fill_solid_clips_to_active_strip() {
        let buf = Box::leak(Box::new([0u8; SCREEN_WIDTH as usize * STRIP_HEIGHT as usize * 2]));
        let mut canvas = StripCanvas::new(buf);
        let bg = Rgb565::new(0, 0, 0);
        let fg = Rgb565::new(31, 0, 0);
        let fg_bytes = RawU16::from(fg).into_inner().to_be_bytes();

        canvas.begin_strip(20, bg);
        // Disjoint rectangle above strip (y=0..10) must not touch strip y=20..30
        canvas
            .fill_solid(&Rectangle::new(Point::new(0, 0), Size::new(100, 10)), fg)
            .unwrap();
        assert!(canvas.bytes().iter().all(|&b| b == 0));

        // Partially overlapping rectangle (x=-2..4, y=18..23) -> clips to x=0..4, local_y=0..3
        canvas
            .fill_solid(&Rectangle::new(Point::new(-2, 18), Size::new(6, 5)), fg)
            .unwrap();
        let stride = SCREEN_WIDTH as usize * 2;
        for ly in 0..STRIP_HEIGHT as usize {
            for x in 0..8usize {
                let idx = ly * stride + x * 2;
                let px = [canvas.bytes()[idx], canvas.bytes()[idx + 1]];
                if ly < 3 && x < 4 {
                    assert_eq!(px, fg_bytes);
                } else {
                    assert_eq!(px, [0, 0]);
                }
            }
        }
    }

    #[test]
    fn display_brightness_steps_gamma_and_roundtrip() {
        let steps = [
            DisplayBrightness::Pct5,
            DisplayBrightness::Pct10,
            DisplayBrightness::Pct20,
            DisplayBrightness::Pct40,
            DisplayBrightness::Pct60,
            DisplayBrightness::Pct80,
            DisplayBrightness::Pct100,
        ];
        let mut cur = steps[0];
        let mut prev_duty = 0u32;
        for &expected in &steps {
            assert_eq!(cur, expected);
            assert_eq!(DisplayBrightness::from_pct(cur.pct()), Some(cur));
            let duty = cur.gamma_duty_8bit();
            assert!(duty > prev_duty && duty <= 255);
            prev_duty = duty;
            cur = cur.next();
        }
        assert_eq!(cur, steps[0]);
        assert_eq!(DisplayBrightness::from_pct(0), None);
        assert_eq!(DisplayBrightness::from_pct(99), None);
    }

    #[test]
    fn aw9364_level_and_pulse_count_mapping() {
        let expected = [
            (DisplayBrightness::Pct5, 1u8, 15u8),
            (DisplayBrightness::Pct10, 2, 14),
            (DisplayBrightness::Pct20, 4, 12),
            (DisplayBrightness::Pct40, 7, 9),
            (DisplayBrightness::Pct60, 10, 6),
            (DisplayBrightness::Pct80, 13, 3),
            (DisplayBrightness::Pct100, 16, 0),
        ];

        let mut prev_level = 0u8;
        for &(preset, level, pulses) in &expected {
            assert_eq!(preset.aw9364_level(), level);
            assert_eq!(preset.aw9364_pulses(), pulses);
            assert_eq!(aw9364_pulses_for_level(level), pulses);
            assert!(level > prev_level && level <= AW9364_MAX_LEVEL);
            prev_level = level;
        }

        // Clamping behavior for out-of-range levels
        assert_eq!(aw9364_pulses_for_level(0), 15);
        assert_eq!(aw9364_pulses_for_level(1), 15);
        assert_eq!(aw9364_pulses_for_level(16), 0);
        assert_eq!(aw9364_pulses_for_level(17), 0);
        assert_eq!(aw9364_pulses_for_level(255), 0);
        assert_eq!(aw9364_pulses_for_level(AW9364_DIM_LEVEL), 15);
    }
}
