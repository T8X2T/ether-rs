use crate::{
    storage::flipper_fs::DeviceConfig,
    sys::{
        bus::{
            APP_EVENTS, AUDIO_COMMANDS, AppEvent, AudioCommand, CopyMoveReq, STORAGE_COMMANDS,
            StorageCommand, WIFI_COMMANDS, WifiCommand, set_active_keymap, trunc_string,
        },
        staging::{COPY_MOVE_REQ_STAGING, DEVICE_CONFIG_STAGING},
    },
    ui::dashboard::{ActiveView, DashboardState},
};
use heapless::String;

#[inline(never)]
pub(super) fn send_list_path(path: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::ListPath {
        path: trunc_string(path),
        page,
    });
}

#[inline(never)]
pub(super) fn send_inspect_path(path: &str, filename: &str) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::InspectPath {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
pub(super) fn send_load_viewer(path: &str, filename: &str, offset: u32) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadViewerWindow {
        path: trunc_string(path),
        filename: trunc_string(filename),
        offset,
    });
}

#[inline(never)]
pub(super) fn send_load_sub(path: &str, filename: &str) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadSubForTx {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
pub(super) fn send_load_ir(path: &str, filename: &str, signal_idx: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadIrForTx {
        path: trunc_string(path),
        filename: trunc_string(filename),
        signal_idx,
    });
}

#[inline(never)]
pub(super) fn send_load_ducky(path: &str, filename: &str) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadDuckyForHid {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
pub(super) fn send_load_script(path: &str, filename: &str, cancel_epoch: u32) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadScriptForVm {
        path: trunc_string(path),
        filename: trunc_string(filename),
        cancel_epoch,
    });
}

#[inline(never)]
pub(super) fn send_load_nfc(path: &str, filename: &str, emulate: bool) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::LoadNfcForAction {
        path: trunc_string(path),
        filename: trunc_string(filename),
        emulate,
    });
}

#[inline(never)]
pub(super) fn send_delete_entry(path: &str, name: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::DeleteEntry {
        path: trunc_string(path),
        name: trunc_string(name),
        page,
    });
}

#[inline(never)]
pub(super) fn send_rename_file(path: &str, old_name: &str, new_name: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::RenameFile {
        path: trunc_string(path),
        old_name: trunc_string(old_name),
        new_name: trunc_string(new_name),
        page,
    });
}

#[inline(never)]
pub(super) fn send_make_dir(path: &str, dirname: &str, page: usize) {
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::MakeDir {
        path: trunc_string(path),
        dirname: trunc_string(dirname),
        page,
    });
}

#[inline(never)]
pub(super) fn send_app_toast(msg: &'static str) {
    let _ = APP_EVENTS.try_send(AppEvent::SavedFile(msg));
}

#[inline(never)]
pub(super) fn send_wifi_stop() {
    let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
}

#[inline(never)]
pub(super) fn send_audio_stop() {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::Stop);
}

#[inline(never)]
pub(super) fn send_audio_set_vol(volume: u8) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
}

#[inline(never)]
pub(super) fn send_audio_play_builtin(volume: u8, idx: u8, sine: bool) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayBuiltinRtttl { idx, sine });
}

#[inline(never)]
pub(super) fn send_audio_start_mic() {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::StartMicRec);
}

#[inline(never)]
pub(super) fn send_audio_start_spectrum() {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::StartSpectrum);
}

#[inline(never)]
pub(super) fn send_audio_play_wav(volume: u8, path: &str, filename: &str) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayWav {
        path: trunc_string(path),
        filename: trunc_string(filename),
    });
}

#[inline(never)]
pub(super) fn send_audio_play_rtttl_file(volume: u8, path: &str, filename: &str, sine: bool) {
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::SetVolume(volume));
    let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayRtttlFile {
        path: trunc_string(path),
        filename: trunc_string(filename),
        sine,
    });
}

#[inline(never)]
pub(super) fn send_copy_move_from_clipboard(dash: &mut DashboardState) {
    let Some(clip) = dash.clipboard.clone() else {
        return;
    };
    let folder = dash.dir_page.folder;
    dash.active_view = ActiveView::FileBrowser(folder);
    dash.active_title = "SD Explorer";
    dash.dir_loading = true;
    dash.dirty_status = true;
    dash.dirty_body = true;
    let is_move = clip.is_move;
    if is_move {
        dash.clipboard = None;
    }
    COPY_MOVE_REQ_STAGING.lock(|cell| {
        *cell.borrow_mut() = Some(CopyMoveReq {
            src_path: clip.src_path,
            src_name: clip.src_name,
            dst_path: dash.dir_path.clone(),
            dst_name: String::new(),
            page: dash.dir_page.page,
            is_move,
        });
    });
    let _ = STORAGE_COMMANDS.try_send(StorageCommand::RunCopyMove);
}

#[inline(never)]
pub(super) async fn sync_and_save_config(dash: &DashboardState) {
    let should_save = {
        let mut slot = DEVICE_CONFIG_STAGING.lock().await;
        if let Some(cfg) = slot.as_mut() {
            cfg.display_brightness = dash.display_brightness;
            cfg.led_color = dash.led_color;
            cfg.led_brightness = dash.led_brightness;
            cfg.rf_freq_mhz_x100 = (dash.freq_mhz * 100.0 + 0.5) as u32;
            cfg.wifi_hop_all = dash.wifi_hop_all;
            cfg.theme = dash.theme;
            cfg.rotation = dash.rotation;
            cfg.screen_timeout_s = dash.screen_timeout_s;
            cfg.boot_app = dash.boot_app;
            cfg.keymap = dash.keymap;
            cfg.volume = dash.volume;
            cfg.ir_pin_mode = dash.ir_pin_mode;
            cfg.favorites = dash.favorites;
            cfg.wifi_sta_ssid = dash.wifi_sta_ssid.clone();
            cfg.wifi_sta_pass = dash.wifi_sta_pass.clone();
            true
        } else {
            false
        }
    };
    if should_save {
        let _ = STORAGE_COMMANDS.try_send(StorageCommand::SaveConfig);
    }
}

#[inline(never)]
pub(super) fn apply_config_to_dashboard(dash: &mut DashboardState, cfg: &DeviceConfig) {
    dash.display_brightness = cfg.display_brightness;
    dash.led_color = cfg.led_color;
    dash.led_brightness = cfg.led_brightness;
    dash.freq_mhz = cfg.rf_freq_mhz_x100 as f64 / 100.0;
    dash.wifi_hop_all = cfg.wifi_hop_all;
    dash.theme = cfg.theme;
    dash.rotation = cfg.rotation;
    dash.screen_timeout_s = cfg.screen_timeout_s;
    dash.boot_app = cfg.boot_app;
    dash.keymap = cfg.keymap;
    dash.volume = cfg.volume;
    dash.ir_pin_mode = cfg.ir_pin_mode;
    dash.favorites = cfg.favorites;
    dash.wifi_sta_ssid = cfg.wifi_sta_ssid.clone();
    dash.wifi_sta_pass = cfg.wifi_sta_pass.clone();
    set_active_keymap(dash.keymap);
}
