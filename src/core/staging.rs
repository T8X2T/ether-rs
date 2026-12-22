//! Static resource cells and cross-task staging buffers (zero heap allocation).

#[cfg(feature = "has-audio")]
use crate::modules::audio::fft::AudioSpectrumSnapshot;
#[cfg(feature = "has-wifi")]
use crate::modules::wifi::{
    monitor::WifiMonitorSnapshot,
    probe::{PROBE_TABLE_CAPACITY, ProbeTable},
};
#[cfg(feature = "has-gps")]
use crate::modules::ext::gps::GpsFix;
#[cfg(feature = "has-grove-sensors")]
use crate::modules::ext::{
    can::{CAN_TABLE_CAPACITY, CanFrameTable},
    i2c_scan::I2cScanResult,
    sensors::ExtSensorSnapshot,
};
#[cfg(feature = "has-nrf24")]
use crate::modules::nrf24::driver::{Nrf24SniffTable, Nrf24Spectrum};
use crate::{
    boards::api::strip_buffer_bytes,
    modules::{
        ir::types::MAX_IR_TIMINGS,
        nfc::{ndef::MAX_NDEF_WRITE_BYTES, protocols::NfcDump},
        rf::protocols::MAX_PULSE_TIMINGS,
        script::{
            api::{ScriptCanvas, ScriptSourceBuf},
            vm::ScriptVm,
        },
    },
    storage::{
        flipper_fs::{DeviceConfig, FilePreview, FileViewerWindow, MAX_CUSTOM_MIFARE_KEYS},
        sd_browser::DirPage,
    },
    sys::{bus::CopyMoveReq, bus_logic::CORE1_STACK_BYTES},
    ui::dashboard::DashboardState,
};
use core::ops::{Deref, DerefMut};
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex,
    mutex::{Mutex, MutexGuard},
};
use esp_hal::system::Stack;
use esp_hal_embassy::{Executor, InterruptExecutor};
#[cfg(any(feature = "has-wifi", feature = "has-ble"))]
use esp_wifi::EspWifiController;
use heapless::Vec;
use static_cell::StaticCell;

pub const DISPLAY_STRIP_BUF_BYTES: usize =
    strip_buffer_bytes::<crate::boards::board::ActiveDisplaySpec>();
const _: () = assert!(
    <crate::boards::board::ActiveDisplaySpec as crate::boards::api::DisplaySpec>::STRIP_LINES > 0
        && <crate::boards::board::ActiveDisplaySpec as crate::boards::api::DisplaySpec>::STRIP_LINES
            <= <crate::boards::board::ActiveDisplaySpec as crate::boards::api::DisplaySpec>::HEIGHT
);

/// Zero-Flash `.bss` staging slot backed by `StaticCell<Option<T>>` so large `Option<T>`
/// buffers are placed in uninitialized `.bss` rather than Flash-initialized `.data`.
pub struct StagingSlot<T: 'static> {
    ptr: Mutex<CriticalSectionRawMutex, Option<&'static mut Option<T>>>,
    cell: StaticCell<Option<T>>,
}

pub struct StagingGuard<'a, T: 'static> {
    guard: MutexGuard<'a, CriticalSectionRawMutex, Option<&'static mut Option<T>>>,
}

impl<T: 'static> Deref for StagingGuard<'_, T> {
    type Target = Option<T>;

    fn deref(&self) -> &Self::Target {
        match self.guard.as_deref() {
            Some(r) => r,
            None => unreachable!(),
        }
    }
}

impl<T: 'static> DerefMut for StagingGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self.guard.as_deref_mut() {
            Some(r) => r,
            None => unreachable!(),
        }
    }
}

impl<T: 'static> StagingSlot<T> {
    pub const fn new() -> Self {
        Self {
            ptr: Mutex::new(None),
            cell: StaticCell::new(),
        }
    }

    pub async fn lock(&'static self) -> StagingGuard<'static, T> {
        let mut guard = self.ptr.lock().await;
        if guard.is_none() {
            *guard = Some(self.cell.init(None));
        }
        StagingGuard { guard }
    }
}

/// 16-byte aligned `.bss` byte buffer (suitable for ESP32-S3 PIE 128-bit `ee.vst.128.ip` stores).
#[repr(C, align(16))]
pub struct AlignedBytes<const N: usize>(pub [u8; N]);

/// Initializes a `StaticCell<AlignedBytes<N>>` directly in `.bss` with zeroes (no stack temporary).
#[allow(clippy::mut_from_ref)]
pub fn init_zeroed_aligned_array<const N: usize>(
    cell: &'static StaticCell<AlignedBytes<N>>,
) -> &'static mut [u8; N] {
    let slot = cell.uninit();
    // SAFETY: `StaticCell::uninit()` enforces one-time exclusive initialization via an atomic
    // flag, and all-zero bytes are a valid bit pattern for `AlignedBytes<N>`.
    unsafe {
        core::ptr::write_bytes(slot.as_mut_ptr(), 0, 1);
        &mut slot.assume_init_mut().0
    }
}

/// Initializes a `StaticCell<[u8; N]>` directly in `.bss` with zeroes (no stack temporary).
#[allow(clippy::mut_from_ref)]
pub fn init_zeroed_array<const N: usize>(cell: &'static StaticCell<[u8; N]>) -> &'static mut [u8; N] {
    let slot = cell.uninit();
    // SAFETY: `StaticCell::uninit()` enforces one-time exclusive initialization via an atomic
    // flag, and all-zero bytes are a valid bit pattern for `[u8; N]`.
    unsafe {
        core::ptr::write_bytes(slot.as_mut_ptr(), 0, 1);
        slot.assume_init_mut()
    }
}

/// Initializes a `StaticCell<[[u8; B]; N]>` directly in `.bss` with zeroes (no stack temporary).
#[allow(clippy::mut_from_ref)]
pub fn init_zeroed_blocks<const B: usize, const N: usize>(
    cell: &'static StaticCell<[[u8; B]; N]>,
) -> &'static mut [[u8; B]; N] {
    let slot = cell.uninit();
    // SAFETY: `StaticCell::uninit()` enforces one-time exclusive initialization via an atomic
    // flag, and all-zero bytes are a valid bit pattern for `[[u8; B]; N]`.
    unsafe {
        core::ptr::write_bytes(slot.as_mut_ptr(), 0, 1);
        slot.assume_init_mut()
    }
}

/// Zero-stack `.bss` staging slot for `NfcDump` (~5.2 KiB): initializes `NfcDump` directly in
/// `.bss` via `NfcDump::init_in_place` so a 5.2 KiB temporary is never placed on the stack.
pub struct NfcStagingSlot {
    state: Mutex<CriticalSectionRawMutex, (Option<&'static mut NfcDump>, bool)>,
    cell: StaticCell<NfcDump>,
}

pub struct NfcStagingGuard<'a> {
    guard: MutexGuard<'a, CriticalSectionRawMutex, (Option<&'static mut NfcDump>, bool)>,
}

impl NfcStagingGuard<'_> {
    pub fn as_ref(&self) -> Option<&NfcDump> {
        if self.guard.1 {
            self.guard.0.as_deref()
        } else {
            None
        }
    }

    pub fn as_mut(&mut self) -> Option<&mut NfcDump> {
        if self.guard.1 {
            self.guard.0.as_deref_mut()
        } else {
            None
        }
    }

    pub fn is_none(&self) -> bool {
        !self.guard.1
    }

    pub fn reset_in_place(
        &mut self,
        device_type: crate::modules::nfc::protocols::NfcDeviceType,
        uid: Vec<u8, 10>,
        atqa: [u8; 2],
        sak: u8,
    ) -> &mut NfcDump {
        self.guard.1 = true;
        let Some(dump) = self.guard.0.as_deref_mut() else {
            unreachable!("NfcStagingSlot::lock initializes guard.0 before returning guard");
        };
        dump.reset_in_place(device_type, uid, atqa, sak);
        dump
    }
}

impl NfcStagingSlot {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new((None, false)),
            cell: StaticCell::new(),
        }
    }

    pub async fn lock(&'static self) -> NfcStagingGuard<'static> {
        let mut guard = self.state.lock().await;
        if guard.0.is_none() {
            guard.0 = Some(NfcDump::init_in_place(self.cell.uninit()));
        }
        NfcStagingGuard { guard }
    }
}

/// Reusable, cancel-safe `.bss` byte scratch slot backed by `StaticCell<[u8; N]>`.
/// Lazily zero-initialized in place on first lock (never panics on re-entry, zero stack temporary).
pub struct ByteScratchSlot<const N: usize> {
    ptr: Mutex<CriticalSectionRawMutex, Option<&'static mut [u8; N]>>,
    cell: StaticCell<[u8; N]>,
}

pub struct ByteScratchGuard<'a, const N: usize> {
    guard: MutexGuard<'a, CriticalSectionRawMutex, Option<&'static mut [u8; N]>>,
}

impl<const N: usize> Deref for ByteScratchGuard<'_, N> {
    type Target = [u8; N];

    fn deref(&self) -> &Self::Target {
        match self.guard.as_deref() {
            Some(r) => r,
            None => unreachable!(),
        }
    }
}

impl<const N: usize> DerefMut for ByteScratchGuard<'_, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self.guard.as_deref_mut() {
            Some(r) => r,
            None => unreachable!(),
        }
    }
}

impl<const N: usize> ByteScratchSlot<N> {
    pub const fn new() -> Self {
        Self {
            ptr: Mutex::new(None),
            cell: StaticCell::new(),
        }
    }

    pub async fn lock(&'static self) -> ByteScratchGuard<'static, N> {
        let mut guard = self.ptr.lock().await;
        if guard.is_none() {
            *guard = Some(init_zeroed_array(&self.cell));
        }
        ByteScratchGuard { guard }
    }
}

/// Initializes the Core 1 (`APP_CPU`) `Stack<CORE1_STACK_BYTES>` directly in `.bss`
/// without creating an 8 KiB stack temporary on Core 0.
#[allow(clippy::mut_from_ref)]
pub fn init_app_core_stack(
    cell: &'static StaticCell<Stack<CORE1_STACK_BYTES>>,
) -> &'static mut Stack<CORE1_STACK_BYTES> {
    let slot = cell.uninit();
    // SAFETY: `Stack<N>` is a transparent wrapper around `MaybeUninit<[u8; N]>` with 16-byte
    // alignment, so uninitialized bytes are valid and `StaticCell::uninit()` guarantees one-time
    // exclusive mutable access.
    unsafe { slot.assume_init_mut() }
}

/// Initializes a `StaticCell<ScriptVm>` directly in `.bss` (zero stack temporary on Core 0).
#[allow(clippy::mut_from_ref)]
pub fn init_script_vm(cell: &'static StaticCell<ScriptVm>) -> &'static mut ScriptVm {
    ScriptVm::init_in_place(cell.uninit())
}

/// One-time exclusive take cell for large `const`-initialized statics (avoids constructing an
/// 8+ KiB temporary on Core 0's stack during boot).
pub struct StaticTake<T> {
    taken: core::sync::atomic::AtomicBool,
    value: core::cell::UnsafeCell<T>,
}

// SAFETY: `StaticTake::take` enforces single-owner transfer via an atomic `swap(true, AcqRel)`.
unsafe impl<T: Send> Sync for StaticTake<T> {}

impl<T> StaticTake<T> {
    pub const fn new(value: T) -> Self {
        Self {
            taken: core::sync::atomic::AtomicBool::new(false),
            value: core::cell::UnsafeCell::new(value),
        }
    }

    #[allow(clippy::mut_from_ref)]
    pub fn take(&'static self) -> Option<&'static mut T> {
        if self
            .taken
            .swap(true, core::sync::atomic::Ordering::AcqRel)
        {
            return None;
        }
        // SAFETY: The atomic `swap` guarantees at most one caller ever obtains `&'static mut T`.
        Some(unsafe { &mut *self.value.get() })
    }
}

pub static HP_EXECUTOR: StaticCell<InterruptExecutor<0>> = StaticCell::new();
pub static APP_CORE_EXECUTOR: StaticCell<Executor> = StaticCell::new();
pub static APP_CORE_STACK: StaticCell<Stack<CORE1_STACK_BYTES>> = StaticCell::new();
#[cfg(any(feature = "has-wifi", feature = "has-ble"))]
pub static ESP_WIFI_CTRL: StaticCell<EspWifiController<'static>> = StaticCell::new();
pub static DISPLAY_STRIP_BUF: StaticCell<AlignedBytes<DISPLAY_STRIP_BUF_BYTES>> = StaticCell::new();
pub static DASHBOARD_STATE: StaticTake<DashboardState> = StaticTake::new(DashboardState::new_const());

pub static DIR_PAGE_STAGING: StagingSlot<DirPage> = StagingSlot::new();
pub static COPY_MOVE_REQ_STAGING: embassy_sync::blocking_mutex::Mutex<
    CriticalSectionRawMutex,
    core::cell::RefCell<Option<CopyMoveReq>>,
> = embassy_sync::blocking_mutex::Mutex::new(core::cell::RefCell::new(None));
pub static FILE_PREVIEW_STAGING: StagingSlot<FilePreview> = StagingSlot::new();
pub static FILE_VIEWER_STAGING: StagingSlot<FileViewerWindow> = StagingSlot::new();
pub static DEVICE_CONFIG_STAGING: StagingSlot<DeviceConfig> = StagingSlot::new();
pub static RF_TX_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
pub static SUB_SAVE_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
pub static IR_RAW_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_IR_TIMINGS>> =
    Mutex::new(Vec::new());
pub static NFC_SAVE_STAGING: NfcStagingSlot = NfcStagingSlot::new();
pub static NFC_CUSTOM_KEYS: Mutex<CriticalSectionRawMutex, Vec<[u8; 6], MAX_CUSTOM_MIFARE_KEYS>> =
    Mutex::new(Vec::new());
pub static NFC_NDEF_TX_STAGING: Mutex<CriticalSectionRawMutex, Vec<u8, MAX_NDEF_WRITE_BYTES>> =
    Mutex::new(Vec::new());
pub static WEBUI_SD_BUF: Mutex<CriticalSectionRawMutex, [u8; 512]> = Mutex::new([0u8; 512]);
/// On-demand heap-allocated 4 KiB buffer for streaming WebUI SD uploads & downloads (0 B `.bss`).
pub static WEBUI_STREAM_BUF: Mutex<
    CriticalSectionRawMutex,
    Option<alloc::boxed::Box<[u8; crate::sys::bus::WEBUI_STREAM_CHUNK]>>,
> = Mutex::new(None);
pub static WEBUI_DIR_STAGING: StagingSlot<DirPage> = StagingSlot::new();
pub static MSC_SECTOR_BUF: Mutex<CriticalSectionRawMutex, [u8; 512]> = Mutex::new([0u8; 512]);
#[cfg(feature = "has-wifi")]
pub static WIFI_DHCP_SCRATCH: ByteScratchSlot<2304> = ByteScratchSlot::new();
#[cfg(feature = "has-wifi")]
pub static WIFI_DNS_SCRATCH: ByteScratchSlot<2048> = ByteScratchSlot::new();
#[cfg(feature = "has-wifi")]
pub static WIFI_HTTP_SCRATCH: ByteScratchSlot<4096> = ByteScratchSlot::new();
#[cfg(feature = "has-audio")]
pub static AUDIO_SPECTRUM_STAGING: Mutex<CriticalSectionRawMutex, AudioSpectrumSnapshot> =
    Mutex::new(AudioSpectrumSnapshot::new());
#[cfg(feature = "has-wifi")]
pub static WIFI_MONITOR_STAGING: Mutex<CriticalSectionRawMutex, WifiMonitorSnapshot> =
    Mutex::new(WifiMonitorSnapshot::new());
#[cfg(feature = "has-wifi")]
pub static WIFI_PROBE_STAGING: Mutex<CriticalSectionRawMutex, ProbeTable<PROBE_TABLE_CAPACITY>> =
    Mutex::new(ProbeTable::new());
#[cfg(feature = "has-nrf24")]
pub static NRF24_SPECTRUM_STAGING: Mutex<CriticalSectionRawMutex, Nrf24Spectrum> =
    Mutex::new(Nrf24Spectrum::new());
#[cfg(feature = "has-nrf24")]
pub static NRF24_SNIFF_STAGING: Mutex<CriticalSectionRawMutex, Nrf24SniffTable> =
    Mutex::new(Nrf24SniffTable::new());
#[cfg(feature = "has-gps")]
pub static GPS_FIX_STAGING: Mutex<CriticalSectionRawMutex, GpsFix> = Mutex::new(GpsFix::empty());
#[cfg(feature = "has-grove-sensors")]
pub static EXT_SENSORS_STAGING: Mutex<CriticalSectionRawMutex, ExtSensorSnapshot> =
    Mutex::new(ExtSensorSnapshot {
        has_bme280: false,
        has_bmp280: false,
        bme_addr: 0,
        temp_c_x100: 0,
        press_hpa_x10: 0,
        hum_pct_x100: 0,
        has_bh1750: false,
        bh1750_addr: 0,
        lux_x10: 0,
        has_ina219: false,
        ina_bus_mv: 0,
        ina_shunt_ma: 0,
        grove_gpio_valid: false,
        grove_a_high: false,
        grove_b_high: false,
    });
#[cfg(feature = "has-grove-sensors")]
pub static CAN_TABLE_STAGING: Mutex<CriticalSectionRawMutex, CanFrameTable<CAN_TABLE_CAPACITY>> =
    Mutex::new(CanFrameTable::new());
#[cfg(feature = "has-grove-sensors")]
pub static I2C_SCAN_STAGING: Mutex<CriticalSectionRawMutex, I2cScanResult> =
    Mutex::new(I2cScanResult::new());
pub static SCRIPT_SOURCE_STAGING: StagingSlot<ScriptSourceBuf> = StagingSlot::new();
pub static SCRIPT_CANVAS_STAGING: StagingSlot<ScriptCanvas> = StagingSlot::new();
pub static SCRIPT_VM_STAGING: StaticCell<ScriptVm> = StaticCell::new();
