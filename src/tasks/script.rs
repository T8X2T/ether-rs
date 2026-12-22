//! Cooperative Embassy task running the zero-heap Bruce-compatible `.js` / `.bjs` Script VM.
//!
//! All large state (`ScriptVm`, active source copy `ScriptSourceBuf`, `SCRIPT_CANVAS_STAGING`)
//! resides in `.bss` via `StaticCell` / `StagingSlot` so the Embassy task arena footprint stays
//! minimal within `task-arena-size-65536`.

use crate::{
    hal::led::Rgb,
    modules::{
        ir::protocols::{IrFrame, IrProtocol},
        nfc::protocols::NfcDeviceType,
        rf::{
            cc1101::ModulationProfile,
            protocols::{DecodedSubGhz, SubGhzProtocol},
        },
        script::{
            api::{
                BUILTIN_SCRIPTS, ScriptCanvas, ScriptDrawOp, ScriptHost, ScriptInput,
                ScriptSourceBuf, split_ether_storage_path,
            },
            vm::ScriptVm,
        },
        usb::ducky::{DuckyEvent, DuckyParser},
        wifi::attacks::BeaconSpamMode,
    },
    sys::{
        bus::{
            APP_EVENTS, AUDIO_COMMANDS, AppEvent, AudioCommand, DUCKY_ABORT, DUCKY_STREAM,
            DuckyStreamMsg, IR_COMMANDS, IrCommand, LED_COMMANDS, LedCommand, NFC_COMMANDS,
            NfcCommand, RF_COMMANDS, RfCommand, SCRIPT_CANCEL_EPOCH, SCRIPT_COMMANDS, SCRIPT_INPUT,
            SCRIPT_RUNNING, ScriptCommand, USB_COMMANDS, UsbCommand, WIFI_COMMANDS, WebUiSdRequest,
            WebUiSdResponse, WifiCommand, active_keymap, webui_sd_rpc_read, webui_sd_rpc_write,
        },
        staging::{NFC_SAVE_STAGING, SCRIPT_CANVAS_STAGING, SCRIPT_SOURCE_STAGING},
    },
};
use core::sync::atomic::Ordering;
use embassy_futures::{
    select::{Either, select},
    yield_now,
};
use embassy_time::{Duration, Timer};
use esp_println::println;
use heapless::{String, Vec};
use static_cell::StaticCell;

static ACTIVE_SCRIPT_SRC: StaticCell<ScriptSourceBuf> = StaticCell::new();

struct DeviceScriptHost {
    cancel_epoch: u32,
    used_led: bool,
    used_wifi: bool,
    used_rf: bool,
    used_ir: bool,
    used_nfc: bool,
    used_usb: bool,
    used_audio: bool,
}

impl DeviceScriptHost {
    const fn new(cancel_epoch: u32) -> Self {
        Self {
            cancel_epoch,
            used_led: false,
            used_wifi: false,
            used_rf: false,
            used_ir: false,
            used_nfc: false,
            used_usb: false,
            used_audio: false,
        }
    }

    fn is_aborted(&self) -> bool {
        SCRIPT_CANCEL_EPOCH.load(Ordering::Acquire) != self.cancel_epoch
    }

    async fn send_ducky_abortable(&self, msg: DuckyStreamMsg) -> bool {
        let abort_poll = async {
            loop {
                if self.is_aborted() {
                    break;
                }
                Timer::after(Duration::from_millis(25)).await;
            }
        };
        match select(DUCKY_STREAM.send(msg), abort_poll).await {
            Either::First(()) => true,
            Either::Second(()) => {
                DUCKY_ABORT.signal(());
                false
            }
        }
    }

    async fn abortable_delay(&self, ms: u32) {
        let mut remaining = ms.min(60_000);
        while remaining > 0 {
            if self.is_aborted() {
                break;
            }
            let step = remaining.min(25);
            Timer::after(Duration::from_millis(step as u64)).await;
            remaining = remaining.saturating_sub(step);
        }
    }

    async fn cleanup(&mut self) {
        if self.used_wifi {
            let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
        }
        if self.used_rf {
            let _ = RF_COMMANDS.try_send(RfCommand::StopRx);
        }
        if self.used_ir {
            let _ = IR_COMMANDS.try_send(IrCommand::StopRx);
        }
        if self.used_nfc {
            let _ = NFC_COMMANDS.try_send(NfcCommand::StopPoll);
        }
        if self.used_usb {
            DUCKY_ABORT.signal(());
            let _ = USB_COMMANDS.try_send(UsbCommand::Abort);
        }
        if self.used_audio {
            let _ = AUDIO_COMMANDS.try_send(AudioCommand::Stop);
        }
        if self.used_led {
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
        }
    }

    async fn dispatch_ducky_line(&self, line: &str) {
        while DUCKY_STREAM.try_receive().is_ok() {}
        DUCKY_ABORT.reset();
        let mut parser = DuckyParser::with_layout(active_keymap());
        let mut events: Vec<DuckyEvent, 128> = Vec::new();
        let mut ev_overflow = false;
        if parser
            .parse_line_with(line, |ev| {
                if events.push(ev).is_err() {
                    ev_overflow = true;
                }
            })
            .is_err()
            || ev_overflow
        {
            println!("[ducky] line overflow/parse err");
            return;
        }
        let _ = USB_COMMANDS.try_send(UsbCommand::RunStream);
        for &ev in &events {
            if !self.send_ducky_abortable(DuckyStreamMsg::Event(ev)).await {
                return;
            }
        }
        let _ = DUCKY_STREAM.try_send(DuckyStreamMsg::LineDone);
        if !self
            .send_ducky_abortable(DuckyStreamMsg::EndOfScript)
            .await
        {
            return;
        }
        self.abortable_delay(60).await;
    }
}

impl ScriptHost for DeviceScriptHost {
    async fn delay_ms(&mut self, ms: u32) {
        self.abortable_delay(ms).await;
    }

    async fn print(&mut self, msg: &str, _newline: bool) {
        {
            let mut slot = SCRIPT_CANVAS_STAGING.lock().await;
            let canvas = slot.get_or_insert_with(ScriptCanvas::empty);
            canvas.push_console(msg);
        }
        let _ = APP_EVENTS.try_send(AppEvent::ScriptUpdated);
    }

    async fn display_clear(&mut self) {
        {
            let mut slot = SCRIPT_CANVAS_STAGING.lock().await;
            let canvas = slot.get_or_insert_with(ScriptCanvas::empty);
            canvas.draw_ops.clear();
        }
        let _ = APP_EVENTS.try_send(AppEvent::ScriptUpdated);
    }

    async fn display_text(&mut self, x: i16, y: i16, text: &str) {
        {
            let mut slot = SCRIPT_CANVAS_STAGING.lock().await;
            let canvas = slot.get_or_insert_with(ScriptCanvas::empty);
            let mut s: String<36> = String::new();
            for ch in text.chars().take(36) {
                let _ = s.push(ch);
            }
            let _ = canvas.draw_ops.push(ScriptDrawOp::Text { x, y, text: s });
        }
        let _ = APP_EVENTS.try_send(AppEvent::ScriptUpdated);
    }

    async fn display_rect(&mut self, x: i16, y: i16, w: u16, h: u16) {
        {
            let mut slot = SCRIPT_CANVAS_STAGING.lock().await;
            let canvas = slot.get_or_insert_with(ScriptCanvas::empty);
            let _ = canvas.draw_ops.push(ScriptDrawOp::Rect { x, y, w, h });
        }
        let _ = APP_EVENTS.try_send(AppEvent::ScriptUpdated);
    }

    async fn input_read(&mut self) -> ScriptInput {
        SCRIPT_INPUT.try_receive().unwrap_or(ScriptInput::None)
    }

    async fn input_wait(&mut self) -> ScriptInput {
        loop {
            if self.is_aborted() {
                return ScriptInput::Back;
            }
            if let Ok(ev) = SCRIPT_INPUT.try_receive() {
                return ev;
            }
            Timer::after(Duration::from_millis(20)).await;
        }
    }

    async fn led_set(&mut self, r: u8, g: u8, b: u8) {
        self.used_led = true;
        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb { r, g, b }));
    }

    async fn led_off(&mut self) {
        self.used_led = true;
        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb { r: 0, g: 0, b: 0 }));
    }

    async fn wifi_deauth(&mut self, bssid: [u8; 6], ch: u8, ms: u32) {
        self.used_wifi = true;
        let _ = WIFI_COMMANDS.try_send(WifiCommand::StartDeauth {
            ap: bssid,
            client: None,
            channel: ch.clamp(1, 14),
        });
        self.abortable_delay(ms.clamp(50, 30_000)).await;
        let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
    }

    async fn wifi_beacon_spam(&mut self, ms: u32) {
        self.used_wifi = true;
        let _ = WIFI_COMMANDS.try_send(WifiCommand::StartBeaconSpam {
            mode: BeaconSpamMode::Funny,
        });
        self.abortable_delay(ms.clamp(50, 30_000)).await;
        let _ = WIFI_COMMANDS.try_send(WifiCommand::Stop);
    }

    async fn wifi_scan(&mut self) -> i32 {
        self.used_wifi = true;
        if WIFI_COMMANDS
            .try_send(WifiCommand::StartScan { hop_all: false })
            .is_err()
        {
            return -1;
        }
        self.abortable_delay(1200).await;
        let _ = WIFI_COMMANDS.try_send(WifiCommand::StopScan);
        0
    }

    async fn subghz_tx(&mut self, freq_mhz: i32, proto: &str, code: u64, bits: u8) {
        self.used_rf = true;
        let protocol = SubGhzProtocol::from_flipper_name(proto).unwrap_or(SubGhzProtocol::Princeton);
        let decoded = DecodedSubGhz::fixed(protocol, code, bits.clamp(12, 64), 350);
        let freq = if (300..=928).contains(&freq_mhz) {
            freq_mhz as f64
        } else {
            433.92
        };
        if RF_COMMANDS
            .try_send(RfCommand::TransmitCustom {
                freq_mhz: freq,
                preset: ModulationProfile::Ook650Khz,
                decoded: Some(decoded),
                raw_pattern: 0,
                repeats: 4,
            })
            .is_err()
        {
            println!("[script] rf queue full");
            return;
        }
        self.abortable_delay(180).await;
    }

    async fn ir_tx(&mut self, proto: &str, addr: u16, cmd: u8) {
        self.used_ir = true;
        let protocol = IrProtocol::from_flipper_name(proto).unwrap_or(IrProtocol::Nec);
        let frame = IrFrame {
            protocol,
            address: addr,
            command: cmd,
            repeat: false,
        };
        if IR_COMMANDS.try_send(IrCommand::SendFrame(frame)).is_err() {
            println!("[script] ir queue full");
            return;
        }
        self.abortable_delay(80).await;
    }

    async fn nfc_emulate(&mut self, uid: &[u8]) {
        if uid.is_empty() {
            println!("[script] nfc_emulate: empty UID");
            return;
        }
        self.used_nfc = true;
        let mut uid_vec: Vec<u8, 10> = Vec::new();
        for &b in uid.iter().take(10) {
            let _ = uid_vec.push(b);
        }
        {
            let mut slot = NFC_SAVE_STAGING.lock().await;
            slot.reset_in_place(NfcDeviceType::Iso14443a, uid_vec, [0x04, 0x00], 0x08);
        }
        if NFC_COMMANDS.try_send(NfcCommand::StartEmulate).is_err() {
            println!("[script] nfc queue full");
        }
    }

    async fn badusb_string(&mut self, text: &str) {
        self.used_usb = true;
        let mut line: String<80> = String::new();
        let _ = line.push_str("STRING ");
        for ch in text.chars().take(64) {
            let _ = line.push(ch);
        }
        self.dispatch_ducky_line(line.as_str()).await;
    }

    async fn badusb_key(&mut self, key: &str) {
        self.used_usb = true;
        self.dispatch_ducky_line(key).await;
    }

    async fn storage_read(&mut self, path: &str) -> String<64> {
        let mut out: String<64> = String::new();
        let Some((dir, file)) = split_ether_storage_path(path) else {
            return out;
        };
        let (Ok(dir_s), Ok(file_s)) = (String::<128>::try_from(dir), String::<64>::try_from(file))
        else {
            return out;
        };
        let mut buf = [0u8; 64];
        if let Some((n, _)) = webui_sd_rpc_read(
            WebUiSdRequest::ReadChunk {
                path: dir_s,
                filename: file_s,
                offset: 0,
                max_len: 64,
            },
            &mut buf,
        )
        .await
            && let Ok(s) = core::str::from_utf8(&buf[..n])
        {
            for ch in s.chars().take(64) {
                let _ = out.push(ch);
            }
        }
        out
    }

    async fn storage_write(&mut self, path: &str, data: &str) -> bool {
        let Some((dir, file)) = split_ether_storage_path(path) else {
            return false;
        };
        let (Ok(dir_s), Ok(file_s)) = (String::<128>::try_from(dir), String::<64>::try_from(file))
        else {
            return false;
        };
        let bytes = data.as_bytes();
        if bytes.len() > 512 {
            return false;
        }
        let len = bytes.len();
        matches!(
            webui_sd_rpc_write(
                &bytes[..len],
                WebUiSdRequest::WriteChunk {
                    path: dir_s,
                    filename: file_s,
                    len: len as u16,
                    truncate: true,
                },
            )
            .await,
            Some(WebUiSdResponse::Ok(true))
        )
    }

    async fn audio_tone(&mut self, freq_hz: u16, ms: u32) {
        self.used_audio = true;
        let dur = ms.clamp(20, 5000) as u16;
        let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayTone {
            freq_hz,
            duration_ms: dur,
        });
        self.abortable_delay(dur as u32 + 40).await;
    }

    async fn audio_rtttl(&mut self, rtttl: &str) {
        self.used_audio = true;
        let mut s: String<128> = String::new();
        for ch in rtttl.chars().take(128) {
            let _ = s.push(ch);
        }
        let _ = AUDIO_COMMANDS.try_send(AudioCommand::PlayRtttlInline {
            rtttl: s,
            sine: false,
        });
    }

    fn check_abort(&mut self) -> bool {
        self.is_aborted()
    }

    async fn yield_step(&mut self) {
        yield_now().await;
    }
}

#[embassy_executor::task]
pub async fn script_task(vm: &'static mut ScriptVm) {
    let active_src = ScriptSourceBuf::init_in_place(ACTIVE_SCRIPT_SRC.uninit());

    loop {
        let cmd = SCRIPT_COMMANDS.receive().await;
        match cmd {
            ScriptCommand::RunBuiltin { idx, cancel_epoch } => {
                let (name, code) = BUILTIN_SCRIPTS[(idx as usize) % BUILTIN_SCRIPTS.len()];
                active_src.set_from_str(name, code);
                run_loaded_script(vm, active_src, cancel_epoch).await;
            }
            ScriptCommand::RunStaged { cancel_epoch } => {
                active_src.name.clear();
                active_src.len = 0;
                {
                    let slot = SCRIPT_SOURCE_STAGING.lock().await;
                    if let Some(staged) = slot.as_ref() {
                        for ch in staged.name.as_str().chars().take(32) {
                            let _ = active_src.name.push(ch);
                        }
                        let n = staged.len.min(active_src.data.len());
                        active_src.data[..n].copy_from_slice(&staged.data[..n]);
                        active_src.len = n;
                    }
                }
                if active_src.len > 0 {
                    run_loaded_script(vm, active_src, cancel_epoch).await;
                }
            }
        }
    }
}

async fn run_loaded_script(vm: &mut ScriptVm, src_buf: &ScriptSourceBuf, cancel_epoch: u32) {
    if SCRIPT_CANCEL_EPOCH.load(Ordering::Acquire) != cancel_epoch {
        return;
    }
    struct ScriptRunningGuard;
    impl Drop for ScriptRunningGuard {
        fn drop(&mut self) {
            SCRIPT_RUNNING.store(false, Ordering::Release);
        }
    }
    SCRIPT_RUNNING.store(true, Ordering::Release);
    let _running_guard = ScriptRunningGuard;
    while SCRIPT_INPUT.try_receive().is_ok() {}

    {
        let mut slot = SCRIPT_CANVAS_STAGING.lock().await;
        let canvas = slot.get_or_insert_with(ScriptCanvas::empty);
        canvas.reset(src_buf.name.as_str());
    }
    let _ = APP_EVENTS.try_send(AppEvent::ScriptUpdated);

    let mut host = DeviceScriptHost::new(cancel_epoch);
    let result = vm.run(src_buf.as_str(), &mut host).await;

    host.cleanup().await;

    let mut status_msg: String<40> = String::new();
    match result {
        Ok(()) => {
            let _ = status_msg.push_str("DONE");
        }
        Err(err) => err.format_short(&mut status_msg),
    }

    println!(
        "[script] {} -> {} (steps={})",
        src_buf.name.as_str(),
        status_msg.as_str(),
        vm.steps
    );
    {
        let mut slot = SCRIPT_CANVAS_STAGING.lock().await;
        let canvas = slot.get_or_insert_with(ScriptCanvas::empty);
        canvas.running = false;
        canvas.status_msg = status_msg;
    }
    let _ = APP_EVENTS.try_send(AppEvent::ScriptUpdated);
}
