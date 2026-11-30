//! Static resource cells and cross-task staging buffers (zero heap allocation).

use crate::{
    hal::display::STRIP_BUF_BYTES,
    modules::{
        ir::rmt_ir::MAX_IR_TIMINGS, nfc::protocols::NfcDump, rf::rmt_subghz::MAX_PULSE_TIMINGS,
        usb::ducky::DuckyEvent,
    },
    storage::{flipper_fs::FilePreview, sd_browser::DirPage},
    ui::dashboard::DashboardState,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use esp_hal_embassy::InterruptExecutor;
use esp_wifi::EspWifiController;
use heapless::Vec;
use static_cell::StaticCell;

pub static HP_EXECUTOR: StaticCell<InterruptExecutor<0>> = StaticCell::new();
pub static ESP_WIFI_CTRL: StaticCell<EspWifiController<'static>> = StaticCell::new();
pub static DISPLAY_STRIP_BUF: StaticCell<[u8; STRIP_BUF_BYTES]> = StaticCell::new();
pub static DASHBOARD_STATE: StaticCell<DashboardState> = StaticCell::new();

pub static DIR_PAGE_STAGING: Mutex<CriticalSectionRawMutex, Option<DirPage>> = Mutex::new(None);
pub static FILE_PREVIEW_STAGING: Mutex<CriticalSectionRawMutex, Option<FilePreview>> =
    Mutex::new(None);
pub static RF_TX_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
pub static SUB_SAVE_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_PULSE_TIMINGS>> =
    Mutex::new(Vec::new());
pub static IR_RAW_STAGING: Mutex<CriticalSectionRawMutex, Vec<i32, MAX_IR_TIMINGS>> =
    Mutex::new(Vec::new());
pub static NFC_SAVE_STAGING: Mutex<CriticalSectionRawMutex, Option<NfcDump>> = Mutex::new(None);
pub static DUCKY_STAGING: Mutex<CriticalSectionRawMutex, Vec<DuckyEvent, 512>> =
    Mutex::new(Vec::new());
