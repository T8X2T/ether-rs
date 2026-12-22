//! PSRAM-backed Sub-GHz live spectrum waterfall ring buffer and RGB565 colormap.
//!
//! Allocates the `64 × 96` (`6 KiB`) RSSI history buffer explicitly in external OPI PSRAM
//! (`MemoryCapability::External`) on view entry and frees it immediately on exit so internal
//! DRAM stays untouched.

#[cfg(target_arch = "xtensa")]
use core::alloc::{GlobalAlloc, Layout};
#[cfg(target_arch = "xtensa")]
use core::ptr::NonNull;
#[cfg(target_arch = "xtensa")]
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
#[cfg(target_arch = "xtensa")]
use embedded_graphics_core::pixelcolor::Rgb565;

pub const WATERFALL_BINS: usize = 64;
pub const WATERFALL_ROWS: usize = 96;
pub const WATERFALL_BUF_BYTES: usize = WATERFALL_BINS * WATERFALL_ROWS;

#[derive(Clone, Copy, Debug)]
pub struct WaterfallBand {
    pub label: &'static str,
    pub start_mhz: f64,
    pub step_mhz: f64,
}

impl WaterfallBand {
    pub fn freq_for_bin(&self, bin: usize) -> f64 {
        let clamped = bin.min(WATERFALL_BINS - 1);
        self.start_mhz + (clamped as f64) * self.step_mhz
    }
}

/// 4 CC1101 ISM band presets (64 bins × 0.10 MHz = 6.4 MHz span, strictly inside PLL bounds).
pub const WATERFALL_BANDS: [WaterfallBand; 4] = [
    WaterfallBand {
        label: "315 MHz",
        start_mhz: 311.80,
        step_mhz: 0.10,
    },
    WaterfallBand {
        label: "433.92 MHz",
        start_mhz: 430.72,
        step_mhz: 0.10,
    },
    WaterfallBand {
        label: "868.35 MHz",
        start_mhz: 865.15,
        step_mhz: 0.10,
    },
    WaterfallBand {
        label: "915 MHz",
        start_mhz: 911.80,
        step_mhz: 0.10,
    },
];

/// Maps RSSI dBm (`-115..=-35`) to a cold-to-hot RGB565 `(r5, g6, b5)` color.
/// Pure and host-testable.
pub const fn rssi_to_rgb565_components(dbm: i8) -> (u8, u8, u8) {
    let clamped = if dbm < -115 {
        -115i32
    } else if dbm > -35 {
        -35i32
    } else {
        dbm as i32
    };
    // Normalize 0..=255
    let norm = ((clamped + 115) * 255) / 80;
    let (r8, g8, b8) = if norm < 64 {
        // Deep navy -> Blue
        let t = norm * 4;
        (0, (t / 6) as u8, (24 + (t * 231) / 255) as u8)
    } else if norm < 128 {
        // Blue -> Cyan
        let t = (norm - 64) * 4;
        (0, (42 + (t * 213) / 255) as u8, 255)
    } else if norm < 192 {
        // Cyan -> Yellow
        let t = (norm - 128) * 4;
        (t as u8, 255, (255 - t) as u8)
    } else {
        // Yellow -> Hot Red/White
        let t = (norm - 192) * 4;
        (255, (255 - (t * 200) / 255) as u8, (t / 4) as u8)
    };
    (r8 >> 3, g8 >> 2, b8 >> 3)
}

#[cfg(target_arch = "xtensa")]
#[inline]
pub fn rssi_to_rgb565(dbm: i8) -> Rgb565 {
    let (r, g, b) = rssi_to_rgb565_components(dbm);
    Rgb565::new(r, g, b)
}

/// On-demand PSRAM-allocated waterfall history ring buffer (`64 × 96 = 6,144` bytes).
#[cfg(target_arch = "xtensa")]
pub struct PsramWaterfall {
    ptr: NonNull<i8>,
    layout: Layout,
    head: usize,
    filled: usize,
    pub band_idx: u8,
    pub peak_bin: u8,
    pub peak_dbm: i16,
    pub last_row: [i8; WATERFALL_BINS],
}

// SAFETY: `PsramWaterfall` exclusively owns its PSRAM allocation (`ptr`, `layout`) and is only
// accessed across tasks while synchronized under `WATERFALL_STATE` mutex.
#[cfg(target_arch = "xtensa")]
unsafe impl Send for PsramWaterfall {}

#[cfg(target_arch = "xtensa")]
impl PsramWaterfall {
    /// Allocates `WATERFALL_BUF_BYTES` exclusively in external OPI PSRAM.
    /// Returns `None` if PSRAM is absent or allocation fails.
    pub fn try_new(band_idx: u8) -> Option<Self> {
        let layout = Layout::from_size_align(WATERFALL_BUF_BYTES, 4).ok()?;
        // SAFETY: `layout` has non-zero size (`WATERFALL_BUF_BYTES`) and power-of-two alignment 4.
        let raw = unsafe {
            esp_alloc::HEAP.alloc_caps(esp_alloc::MemoryCapability::External.into(), layout)
        };
        let ptr = NonNull::new(raw as *mut i8)?;
        // SAFETY: `ptr` points to a freshly allocated `WATERFALL_BUF_BYTES`-byte PSRAM region.
        unsafe {
            core::ptr::write_bytes(ptr.as_ptr(), (-120i8) as u8, WATERFALL_BUF_BYTES);
        }
        Some(Self {
            ptr,
            layout,
            head: 0,
            filled: 0,
            band_idx: band_idx % (WATERFALL_BANDS.len() as u8),
            peak_bin: (WATERFALL_BINS / 2) as u8,
            peak_dbm: -120,
            last_row: [-120i8; WATERFALL_BINS],
        })
    }

    pub fn clear_for_band(&mut self, band_idx: u8) {
        self.band_idx = band_idx % (WATERFALL_BANDS.len() as u8);
        self.head = 0;
        self.filled = 0;
        self.peak_bin = (WATERFALL_BINS / 2) as u8;
        self.peak_dbm = -120;
        self.last_row = [-120i8; WATERFALL_BINS];
        // SAFETY: `self.ptr` is uniquely owned for `&mut self` and spans `WATERFALL_BUF_BYTES`.
        unsafe {
            core::ptr::write_bytes(self.ptr.as_ptr(), (-120i8) as u8, WATERFALL_BUF_BYTES);
        }
    }

    pub fn push_row(&mut self, row: &[i8; WATERFALL_BINS]) -> (u8, i16) {
        self.last_row = *row;
        let offset = self.head * WATERFALL_BINS;
        // SAFETY: `self.head < WATERFALL_ROWS`, so `offset + WATERFALL_BINS <= WATERFALL_BUF_BYTES`,
        // and `row` (stack) cannot overlap with `self.ptr` (PSRAM).
        unsafe {
            core::ptr::copy_nonoverlapping(
                row.as_ptr(),
                self.ptr.as_ptr().add(offset),
                WATERFALL_BINS,
            );
        }
        self.head = (self.head + 1) % WATERFALL_ROWS;
        if self.filled < WATERFALL_ROWS {
            self.filled += 1;
        }
        let mut best_bin = 0u8;
        let mut best_dbm = -128i16;
        for (i, &v) in row.iter().enumerate() {
            if (v as i16) > best_dbm {
                best_dbm = v as i16;
                best_bin = i as u8;
            }
        }
        if best_dbm >= self.peak_dbm {
            self.peak_dbm = best_dbm;
            self.peak_bin = best_bin;
        } else {
            // Gentle peak-hold decay so peak tracks active emitters
            self.peak_dbm = (self.peak_dbm - 1).max(best_dbm);
            if best_dbm >= self.peak_dbm {
                self.peak_bin = best_bin;
            }
        }
        (self.peak_bin, self.peak_dbm)
    }

    /// Reads the `age`-th newest row (`age = 0` is the most recent sweep).
    #[inline]
    pub fn row_at_age(&self, age: usize) -> Option<&[i8]> {
        if age >= self.filled {
            return None;
        }
        let idx = (self.head + WATERFALL_ROWS - 1 - age) % WATERFALL_ROWS;
        let offset = idx * WATERFALL_BINS;
        // SAFETY: `idx < WATERFALL_ROWS`, so `offset + WATERFALL_BINS <= WATERFALL_BUF_BYTES`,
        // and all bytes were initialized in `try_new` / `clear_for_band`.
        Some(unsafe { core::slice::from_raw_parts(self.ptr.as_ptr().add(offset), WATERFALL_BINS) })
    }
}

#[cfg(target_arch = "xtensa")]
impl Drop for PsramWaterfall {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` was allocated from `esp_alloc::HEAP` with `self.layout` in `try_new`.
        unsafe {
            esp_alloc::HEAP.dealloc(self.ptr.as_ptr() as *mut u8, self.layout);
        }
    }
}

#[cfg(target_arch = "xtensa")]
pub static WATERFALL_STATE: Mutex<CriticalSectionRawMutex, Option<PsramWaterfall>> =
    Mutex::new(None);

#[cfg(target_arch = "xtensa")]
#[inline(never)]
pub async fn open_waterfall(band_idx: u8) -> bool {
    let mut guard = WATERFALL_STATE.lock().await;
    if let Some(wf) = guard.as_mut() {
        wf.clear_for_band(band_idx);
        true
    } else if let Some(wf) = PsramWaterfall::try_new(band_idx) {
        *guard = Some(wf);
        true
    } else {
        false
    }
}

#[cfg(target_arch = "xtensa")]
#[inline(never)]
pub async fn close_waterfall() {
    let mut guard = WATERFALL_STATE.lock().await;
    *guard = None; // Drops PsramWaterfall -> frees PSRAM immediately
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::rf::cc1101::band_for_freq;

    #[test]
    fn waterfall_bands_stay_inside_cc1101_pll_bounds() {
        for band in &WATERFALL_BANDS {
            let f_min = band.freq_for_bin(0);
            let f_max = band.freq_for_bin(WATERFALL_BINS - 1);
            assert!(
                band_for_freq(f_min).is_some(),
                "{} start {} MHz out of CC1101 band",
                band.label,
                f_min
            );
            assert!(
                band_for_freq(f_max).is_some(),
                "{} end {} MHz out of CC1101 band",
                band.label,
                f_max
            );
            assert!(f_max > f_min);
        }
    }

    #[test]
    fn waterfall_colormap_is_monotonic_cold_to_hot() {
        let (r_cold, _g_cold, b_cold) = rssi_to_rgb565_components(-115);
        let (_r_mid, g_mid, _b_mid) = rssi_to_rgb565_components(-75);
        let (r_hot, _g_hot, b_hot) = rssi_to_rgb565_components(-35);
        assert_eq!(r_cold, 0);
        assert!(b_cold > 0);
        assert!(g_mid > 30);
        assert_eq!(r_hot, 31);
        assert!(r_hot > b_hot);
    }
}
