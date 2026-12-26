use super::*;
use crate::modules::script::api::{ScriptInput, split_ether_storage_path};
use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
};

fn block_on<F: Future>(mut fut: F) -> F::Output {
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(core::ptr::null(), &VTABLE)
    }
    fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = unsafe { Pin::new_unchecked(&mut fut) };
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

struct MockHost {
    logs: Vec<String<64>, 16>,
    delays_ms: u32,
    led_rgb: (u8, u8, u8),
    wifi_deauths: u8,
    wifi_beacons: u8,
    subghz_txs: u8,
    ir_txs: u8,
    nfc_uids: u8,
    badusb_strings: u8,
    badusb_keys: u8,
    audio_tones: u8,
    stored_file: String<64>,
    yields: u32,
}

impl MockHost {
    fn new() -> Self {
        Self {
            logs: Vec::new(),
            delays_ms: 0,
            led_rgb: (0, 0, 0),
            wifi_deauths: 0,
            wifi_beacons: 0,
            subghz_txs: 0,
            ir_txs: 0,
            nfc_uids: 0,
            badusb_strings: 0,
            badusb_keys: 0,
            audio_tones: 0,
            stored_file: String::new(),
            yields: 0,
        }
    }
}

impl ScriptHost for MockHost {
    async fn delay_ms(&mut self, ms: u32) {
        self.delays_ms += ms;
    }
    async fn print(&mut self, msg: &str, _newline: bool) {
        let mut s: String<64> = String::new();
        let _ = s.push_str(msg);
        let _ = self.logs.push(s);
    }
    async fn display_clear(&mut self) {}
    async fn display_text(&mut self, _x: i16, _y: i16, _text: &str) {}
    async fn display_rect(&mut self, _x: i16, _y: i16, _w: u16, _h: u16) {}
    async fn input_read(&mut self) -> ScriptInput {
        ScriptInput::None
    }
    async fn input_wait(&mut self) -> ScriptInput {
        ScriptInput::Select
    }
    async fn led_set(&mut self, r: u8, g: u8, b: u8) {
        self.led_rgb = (r, g, b);
    }
    async fn led_off(&mut self) {
        self.led_rgb = (0, 0, 0);
    }
    async fn wifi_deauth(&mut self, _bssid: [u8; 6], _ch: u8, _ms: u32) {
        self.wifi_deauths += 1;
    }
    async fn wifi_beacon_spam(&mut self, _ms: u32) {
        self.wifi_beacons += 1;
    }
    async fn wifi_scan(&mut self) -> i32 {
        7
    }
    async fn subghz_tx(&mut self, _freq_mhz: i32, _proto: &str, _code: u64, _bits: u8) {
        self.subghz_txs += 1;
    }
    async fn ir_tx(&mut self, _proto: &str, _addr: u16, _cmd: u8) {
        self.ir_txs += 1;
    }
    async fn nfc_emulate(&mut self, uid: &[u8]) {
        if !uid.is_empty() {
            self.nfc_uids += 1;
        }
    }
    async fn badusb_string(&mut self, _text: &str) {
        self.badusb_strings += 1;
    }
    async fn badusb_key(&mut self, _key: &str) {
        self.badusb_keys += 1;
    }
    async fn storage_read(&mut self, path: &str) -> String<64> {
        if split_ether_storage_path(path).is_some() {
            self.stored_file.clone()
        } else {
            String::new()
        }
    }
    async fn storage_write(&mut self, path: &str, data: &str) -> bool {
        if split_ether_storage_path(path).is_some() {
            self.stored_file.clear();
            let _ = self.stored_file.push_str(data);
            true
        } else {
            false
        }
    }
    async fn audio_tone(&mut self, _freq_hz: u16, _ms: u32) {
        self.audio_tones += 1;
    }
    async fn audio_rtttl(&mut self, _rtttl: &str) {}
    fn check_abort(&mut self) -> bool {
        false
    }
    async fn yield_step(&mut self) {
        self.yields += 1;
    }
}

#[test]
fn script_vm_evaluates_vars_loops_conditionals_and_functions() {
    let src = r#"
        // Arithmetic, conditionals, loops, and functions
        const base = 10;
        let sum = 0;
        function addMul(a, b) {
            return a + b * 2;
        }
        for (let i = 1; i <= 5; i++) {
            if (i == 3) {
                continue;
            }
            sum += i;
        }
        let r = addMul(base, sum);
        /* sum = 1+2+4+5 = 12; addMul(10, 12) = 34 */
        println("RES=" + r);
    "#;
    let mut vm = ScriptVm::new();
    let mut host = MockHost::new();
    block_on(vm.run(src, &mut host)).expect("script should succeed");
    assert_eq!(vm.get_var_for_test("sum"), Some(&ScriptVal::Int(12)));
    assert_eq!(vm.get_var_for_test("r"), Some(&ScriptVal::Int(34)));
    assert_eq!(host.logs.len(), 1);
    assert_eq!(host.logs[0].as_str(), "RES=34");
}

#[test]
fn script_vm_protects_against_infinite_loops_with_step_limit() {
    let src = r#"
        let x = 0;
        while (true) {
            x++;
        }
    "#;
    let mut vm = ScriptVm::new();
    vm.set_max_steps(300);
    let mut host = MockHost::new();
    let err = block_on(vm.run(src, &mut host)).unwrap_err();
    assert_eq!(err, ScriptError::StepLimitExceeded);
    assert!(host.yields >= 4);
}

#[test]
fn script_vm_dispatches_hardware_apis_and_confines_storage_paths() {
    let src = r#"
        led.set(10, 20, 30);
        delay(150);
        let aps = wifi.scan();
        wifi.deauth("AA:BB:CC:DD:EE:FF", 6, 200);
        wifi.beaconSpam(100);
        subghz.tx(433, "Princeton", 0x123456, 24);
        ir.tx("Samsung32", 0x07, 0x02);
        nfc.emulate("04A1B2C3");
        badusb.string("hello");
        badusb.key("ENTER");
        audio.tone(880, 100);
        let bad = storage.write("/etc/PASSWD", "nope");
        let ok = storage.write("/ether/scripts/OUT.TXT", "OK42");
        let rd = storage.read("/ether/scripts/OUT.TXT");
        println("APS=" + aps + " RD=" + rd);
    "#;
    let mut vm = ScriptVm::new();
    let mut host = MockHost::new();
    block_on(vm.run(src, &mut host)).expect("hardware script should succeed");
    assert_eq!(host.led_rgb, (10, 20, 30));
    assert_eq!(host.delays_ms, 150);
    assert_eq!(host.wifi_deauths, 1);
    assert_eq!(host.wifi_beacons, 1);
    assert_eq!(host.subghz_txs, 1);
    assert_eq!(host.ir_txs, 1);
    assert_eq!(host.nfc_uids, 1);
    assert_eq!(host.badusb_strings, 1);
    assert_eq!(host.badusb_keys, 1);
    assert_eq!(host.audio_tones, 1);
    assert_eq!(vm.get_var_for_test("bad"), Some(&ScriptVal::Bool(false)));
    assert_eq!(vm.get_var_for_test("ok"), Some(&ScriptVal::Bool(true)));
    assert_eq!(host.logs[0].as_str(), "APS=7 RD=OK42");
}
