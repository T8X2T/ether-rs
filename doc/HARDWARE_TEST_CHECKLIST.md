# `ether-rs` — Physical Hardware Test Checklist (LilyGO T-Embed CC1101 Plus)

> Workbench validation plan for `ether-rs` (`v0.1.0`, `board-t-embed-cc1101`, ESP32-S3 Dual-Core + 8 MiB Octal PSRAM). Every menu path, CLI command, GPIO pin, I2C address, clock speed, and expected output matches the current firmware (`ed5c8a2`).

---

## Test Environment & Pre-Flight

### Required & Optional Hardware
- **Required:**
  - LilyGO T-Embed CC1101 Plus (ESP32-S3, ST7789 320×170, CC1101, PN532, BQ25896, BQ27220, I2S0 speaker, PDM mic, IR TX/RX, 8× WS2812 ring, PCNT rotary encoder + Back button)
  - FAT32-formatted MicroSD card (e.g., 8–32 GB Class 10 / UHS-I)
  - USB-C data cable connected to host (macOS / Linux)
- **Optional Accessories:**
  - NTAG213/215/216 tag + smartphone with NFC reader (for NDEF read/write verification)
  - MIFARE Classic 1K/4K, EMV contactless card, or ST25TB/SRIX4K tag
  - 433.92 MHz (or 315 / 868 / 915 MHz) OOK remote
  - Standard NEC/Sony/Samsung/RC5 IR remote + TV/receiver
  - Grove UART GPS module (`GPIO43`/`GPIO44`), Grove CAN transceiver (`TX=GPIO43`, `RX=GPIO44`), nRF24L01+ module, or Grove I2C sensor (BME/BMP280, BH1750, INA219)

### Build, Flash & Monitor Commands
```bash
# 1. Pre-flight host unit test suite (179 tests, no hardware required)
cargo +stable test --target aarch64-apple-darwin

# 2. Build, flash, and attach USB-Serial/JTAG monitor
cargo run --release

# 3. Re-attach serial monitor later (replace port as needed)
ls /dev/cu.usbmodem*
espflash monitor --port /dev/cu.usbmodem101
```

### Session Metadata
| Field | Value |
| --- | --- |
| **Date** | `YYYY-MM-DD` |
| **Git Commit Hash** | `ed5c8a2` |
| **Board Revision** | `T-Embed CC1101 Plus (Rev ___)` |
| **MicroSD Model / Size** | |
| **Host OS / Port** | |
| **Tester** | |

---

## 1. Boot, Dual-Core & Serial CLI

- [ ] **1.1 Cold Boot & USB-Serial/JTAG Recovery**
  - **Action:** Power on or reset board (`cargo run --release`).
  - **Expected:** `GPIO15` power hold latches HIGH; ST7789 hardware-resets cleanly on `GPIO40` and renders Main Menu with `SD:OK` + battery `% / V` in header; `USB-Serial/JTAG` enumerates on `/dev/cu.usbmodem*` and prints `ether>` prompt.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **1.2 CLI `help` & `status` (Dual-Core, TSENS, Adaptive SD Clock)**
  - **Action:** In serial monitor, send `help`, then `status`.
  - **Expected:** `help` lists all commands (`help`, `status`, `wifi scan|portal|stop`, `rf scan|stop`, `sd clear-dirty`, `reboot`). `status` prints `ether-rs OK cores=2 soc_temp=<XX.X>C sd_khz=20000` (or `sd_khz=16000` on slower SD cards; `sd_khz=0` if no SD).
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **1.3 CLI Remote Dispatch & `reboot`**
  - **Action:** Send `rf scan` -> `rf stop`, `wifi scan` -> `wifi stop`, `sd clear-dirty`, and `reboot`.
  - **Expected:** Each returns `OK` (or `[sd] FAT32 ... (already clean|cleaned)` for `sd clear-dirty`); `reboot` prints `Rebooting...` and performs clean software reset back to Main Menu.
  - **Result / Notes:** `PASS / FAIL — `

---

## 2. Display (PIE 128-bit SIMD), Input (PCNT) & RGB Ring

- [ ] **2.1 Fast Rotary Encoder Scrolling (HW PCNT Unit 0 4x Quadrature)**
  - **Action:** Spin rotary encoder (`GPIO4`/`GPIO5`, 10 µs HW glitch filter) slowly 1 detent at a time, then rapidly CW/CCW across the Root Menu and `Config / Info`.
  - **Expected:** Crisp 1-step-per-detent movement at slow speed, smooth velocity acceleration at fast speed, zero skipped or reversed detents.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **2.2 Encoder Press Lockout (`sel_locked`) Sub-Detent Flush**
  - **Action:** Slightly nudge the encoder wheel while pressing/holding the Encoder button (`GPIO0`), then release.
  - **Expected:** No phantom scroll step fires upon button release; `Config / Info` -> `Device Info & I/O` shows clean tick count and `SEL` label.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **2.3 ST7789 PIE 128-bit SIMD Strip Rendering, Rotation & Gamma Brightness**
  - **Action:** Navigate `Config / Info` -> `Display Brightness`, `UI Theme`, and `Screen Rotation` (`0°` / `180°`).
  - **Expected:** Zero horizontal tearing, snow, or color-band artifacts on solid fills (`ee.vst.128.ip` 8-pixel stores); `180°` flips display and automatically inverts encoder direction; brightness steps smoothly via LEDC 1 kHz PWM (`GPIO21`).
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **2.4 WS2812 RGB Ring (`GPIO14`, RMT CH0)**
  - **Action:** From Root Menu (or `Config / Info`), cycle `LED Color` and `LED Brightness`.
  - **Expected:** All 8 WS2812 LEDs update uniformly without flicker or wrong-color glitches; settings persist across reboot via `/ether/config.cfg`.
  - **Result / Notes:** `PASS / FAIL — `

---

## 3. Power, Battery & Thermal

- [ ] **3.1 BQ25896 PMIC (`0x6B`), BQ27220 Gauge (`0x55`) & On-Chip TSENS**
  - **Action:** Open `Config / Info` -> `Battery & PMIC`; plug/unplug USB-C power; observe for 10 s.
  - **Expected:** Displays live `Battery SoC`, `Voltage` (mV), `Current` (mA, positive when charging, negative when discharging), `CHARGING`/`DISCHARGING`, and `SoC Temp` (updating every 2 s from `SENS` TSENS, plausible ambient/die temp ~25–55 °C).
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **3.2 USB 5 V OTG Boost Toggle**
  - **Action:** Unplug USB-C host; toggle `Config / Info` -> `USB 5V OTG Boost` ON/OFF (optional: verify 5 V on USB-C VBUS with meter).
  - **Expected:** BQ25896 OTG boost toggles cleanly without I2C errors or brownout.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **3.3 10 s WDT0 Stability & 3 s BACK Deep Sleep (`EXT0` Wake)**
  - **Action:** Let device idle for > 15 s (confirm no WDT reset). Hold Back button (`GPIO6`) for 3 s.
  - **Expected:** Header shows `DEEP SLEEP IN 3/3` -> `2/3` -> `1/3`; Core 1 cleanly quiesces storage/scripts/display, RGB ring turns off, `GPIO15` power hold drops, device enters RTC deep sleep. Short-press Back (`GPIO6`) wakes board cleanly into Main Menu.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **3.4 5× Rapid Back Press Reset**
  - **Action:** Press Back (`GPIO6`) rapidly 5 times in a row.
  - **Expected:** Hang-proof `input_task` (Priority-2) triggers immediate software reset back to Main Menu.
  - **Result / Notes:** `PASS / FAIL — `

---

## 4. Storage (Adaptive `20→16 MHz` SD) & Dedicated USB MSC (`24→20→16 MHz`)

- [ ] **4.1 Main Menu Adaptive SD Mount & File Browser**
  - **Action:** Check `status` (`sd_khz=20000` or `16000`). Open `Files (SD)` -> `SD Card Info / Refresh`, then `Browse Root /`.
  - **Expected:** Displays `SD Status : MOUNTED (<size>)`; LFN filenames scroll/marquee cleanly; open a text/capture file in Preview & Hex/Text Viewer; test Copy/Rename/Delete on a scratch file.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **4.2 Dedicated USB Storage Mode (MSC Boot, Dirty-Bit Clean & EXIT Skip-Once)**
  - **Action:** Enable `Config / Info` -> `USB Storage`, then `reboot` via CLI (or power cycle) while watching serial monitor.
  - **Expected:**
    1. Pre-OTG serial prints `[msc-boot] sd_ok=true sd_khz=24000 (or 20000/16000) ... mbr=ok dirty=clean|cleaned err=none`.
    2. Host mounts MicroSD promptly without slow `fsck_msdos`.
    3. Copy a ≥ 1 MB file to and from the mounted volume and verify checksum; cleanly eject (`diskutil eject`).
    4. Press **EXIT** (Back or Encoder click) on device -> writes `SKIP_MSC_ONCE_MAGIC` (`0x534B4950`) to `LPWR::store7()` and reboots directly into Main Menu with `USB-Serial/JTAG` restored.
  - **Result / Notes:** `PASS / FAIL — `

---

## 5. USB BadUSB HID & DuckyScript

- [ ] **5.1 Quick Test Payload & Keymap Verification**
  - **Action:** Open a blank text editor on host. Set `USB HID` -> `Keymap Layout` to match host OS. Run `USB HID` -> `Quick Test Payload` (or `Run /scripts/*.txt` with a test `.txt` script).
  - **Expected:** Device enumerates as USB HID keyboard, types expected payload with correct layout/characters, and updates line/report counters on screen.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **5.2 Jiggler / Media Remote & Clean Return to Serial/JTAG**
  - **Action:** Open `USB HID` -> `Jiggler / Media`, test mouse jiggler / media keys, press `BACK`, then reboot.
  - **Expected:** Host receives mouse/consumer HID reports; after reboot, `USB-Serial/JTAG` enumerates cleanly again.
  - **Result / Notes:** `PASS / FAIL — `

---

## 6. Sub-GHz RF (CC1101 + RMT CH6 2-Block / 3.2 µs HW Filter)

- [ ] **6.1 Frequency Analyzer & PSRAM Spectrum Waterfall**
  - **Action:** Open `Sub-GHz` -> `Freq Analyzer`, transmit from a 433.92 MHz (or 315/868/915 MHz) remote. Then open `Sub-GHz` -> `Spectrum Waterfall`; rotate cursor, hold `SEL` to cycle band, short-press `SEL` to jump to RX.
  - **Expected:** Analyzer highlights peak frequency and RSSI dBm; Waterfall allocates in Octal PSRAM (no OOM), renders scrolling color bands cleanly, and jumps to `Read / Sniff` tuned to cursor frequency.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **6.2 OOK Capture/Decode, `.sub` Save & Replay (RMT CH0 Borrow)**
  - **Action:** Open `Sub-GHz` -> `Read / Sniff`, press remote button, hold `SEL` to save `.sub`. Open `Sub-GHz` -> `Saved .sub Files`, select saved file, and transmit. Also test `Custom TX Builder`.
  - **Expected:** Captures clean pulses (minimal noise thanks to 3.2 µs RMT HW filter), saves to `/ether/subghz/`, borrows RMT CH0 from WS2812 ring to transmit, and restores LED ring color cleanly after TX.
  - **Result / Notes:** `PASS / FAIL — `

---

## 7. Infrared (RMT CH4 2-Block / 3.2 µs HW Filter)

- [ ] **7.1 IR Capture, `.ir` Save & Replay**
  - **Action:** Open `Infrared` -> `Read IR`, press a button on an IR remote (`GPIO1` RX), hold `SEL` to save `.ir`, then replay from `Saved .ir Files` (`GPIO2` TX).
  - **Expected:** Decodes protocol (e.g., NEC/Samsung/Sony/RC5) with address & command; replay borrows RMT CH0, toggles target device, and restores WS2812 ring.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **7.2 TV-B-Gone, Universal Remotes & Grove Alt-IR Pin Mode**
  - **Action:** Test `Infrared` -> `TV-B-Gone` and `Universal Remotes` (cycle category, single code TX, auto-sweep). Toggle `IR Pins (Grove)` (`GPIO43`/`GPIO44`) and toggle back to onboard.
  - **Expected:** Progress bar advances smoothly and stops immediately on `BACK`; Grove pin toggle succeeds when GPS/CAN/nRF24 are idle (and shows `GROVE PINS BUSY` if another Grove user is active).
  - **Result / Notes:** `PASS / FAIL — `

---

## 8. NFC / RFID (PN532 I2C0 `0x24`)

- [ ] **8.1 Tag Read, Full Dump & Cooperative Cancellation**
  - **Action:** Open `RFID / NFC` -> `Read Tag` and `MIFARE / NTAG Dump` with an NTAG21x or MIFARE Classic tag. Also test pressing `BACK` mid-dump. Optional: test `EMV Card Reader` and `SRIX4K / ST25TB`.
  - **Expected:** PN532 firmware version detected (`ok`), UID/ATQA/SAK displayed, pages/sectors dumped, and `BACK` cancels cleanly between pages without hanging `I2C0` or disturbing `BQ27220`.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **8.2 NFC Inspector NDEF Decoding & `.nfc` Save/Load**
  - **Action:** After dumping an NTAG21x tag containing an NDEF record, rotate encoder to open **NFC Inspector**; hold `SEL` in `Read Tag`/`Dump` to save `.nfc`, then reopen from `Saved .nfc Files`.
  - **Expected:** NFC Inspector displays decoded `NDEF URL: https://...` or `NDEF TXT: ...` banner above the hex page dump; `.nfc` round-trips cleanly.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **8.3 Write NDEF URL & Write NDEF Text (NTAG21x)**
  - **Action:** Open `RFID / NFC` -> `Write NDEF URL`, enter `https://github.com` on QWERTY keyboard, submit, and tap a blank/writable NTAG21x tag. Repeat with `Write NDEF Text`. Scan tag with a smartphone.
  - **Expected:** Device writes 4-byte pages starting at page `4` and reports success toast; smartphone opens the URL / reads the exact text record.
  - **Result / Notes:** `PASS / FAIL — `

---

## 9. Wi-Fi Suite

- [ ] **9.1 AP Scan & Channel Hop Mode**
  - **Action:** Open `Wi-Fi` -> `Scan APs` (test both `All` and `1-6-11` via `Hop Mode: All / 1-6-11`), select an AP to view `AP Detail`.
  - **Expected:** Lists nearby APs sorted by RSSI with SSID, BSSID, channel, and auth mode.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **9.2 2.4 GHz Channel / Jam Monitor**
  - **Action:** Open `Wi-Fi` -> `Channel / Jam Mon`; observe 13-bar chart for 15 s (optional: generate a controlled deauth burst on a lab test AP).
  - **Expected:** 13 vertical bars update smoothly across channels `1..=13` with busiest channel & packet count; exceeding `5 deauth/s` displays `!! DEAUTH / JAM FLOOD ALERT !!` and switches RGB ring red until rate subsides.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **9.3 Passive Wi-Fi Probe Request Sniffer**
  - **Action:** Open `Wi-Fi` -> `Probe Sniffer`; toggle Wi-Fi on a nearby phone/laptop so it probes saved networks; scroll list, press `SEL` to clear, press `BACK` to stop.
  - **Expected:** Captures non-wildcard probed SSIDs with RSSI, count, and selected client `STA:` MAC in footer; `SEL` clears table; `BACK` stops cleanly and restores LED.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **9.4 256-Slot PSRAM PCAP Capture & SD Flush**
  - **Action:** Open `Wi-Fi` -> `PCAP Capture`; run for 30 s in a busy Wi-Fi environment, then press `BACK`. Inspect saved `.pcap` on SD (e.g., in Wireshark).
  - **Expected:** Allocates 256-slot ring in Octal PSRAM (no DRAM OOM), flushes cleanly to `/ether/wifi/` with valid `LINKTYPE_IEEE802_11` header and zero/minimal drops.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **9.5 SoftAP WebUI, Evil Portal & Raw TX (Lab Network Only)**
  - **Action:** Test `Wi-Fi` -> `WebUI (SoftAP)` (connect client to `192.168.4.1`, enter auth token, browse/download SD file), `Evil Portal` (captive redirect + test form submit), and `Beacon Spam` / targeted `Deauth` on an owned lab AP.
  - **Expected:** DHCP/DNS/HTTP serve smoothly with zero crashes; `BACK` cleanly tears down `WifiNetSession` / `WifiScanner` and restores idle LED.
  - **Result / Notes:** `PASS / FAIL — `

---

## 10. BLE Suite

- [ ] **10.1 BLE Scan & Advertising Modes**
  - **Action:** Open `BLE` -> `BLE Scan` (scroll & open `BLE Detail`), then test `Advert: iBeacon`, `SwiftPair`, `Apple`, `FastPair`, and `Samsung` (verify with nRF Connect on phone).
  - **Expected:** Discovers nearby BLE peripherals with MAC/RSSI/name; advertising modes broadcast expected payloads and stop cleanly on `BACK`.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **10.2 Wi-Fi / BLE Coexistence Transition**
  - **Action:** Switch directly from `Wi-Fi` -> `Scan APs` -> `BACK` -> `BLE` -> `BLE Scan` -> `BACK` -> `Wi-Fi` -> `Probe Sniffer`.
  - **Expected:** Zero `esp-wifi` init errors, panics, or radio lockups across mode transitions.
  - **Result / Notes:** `PASS / FAIL — `

---

## 11. Audio (I2S0 Speaker & PDM Mic)

- [ ] **11.1 RTTTL Synth & WAV Playback (`AUDIO_DISPLAY_LOCK` / `GPIO40` Mux)**
  - **Action:** Open `Audio (I2S/PDM)` -> `RTTTL Synth Player`, play a built-in RTTTL (both Square & Sine wave) and adjust `Config / Info` -> `Audio Volume`.
  - **Expected:** Clear audio from speaker; display pauses cleanly during speaker TX (shared `GPIO40` `WS`/`TFT_RST`) and automatically re-initializes ST7789 with zero corruption upon stop/completion.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **11.2 PDM Mic `.WAV` Recorder**
  - **Action:** Open `Audio (I2S/PDM)` -> `PDM Mic Recorder`, speak into mic for 5–10 s, press `BACK` to save, then play back from `Saved /ether/audio`.
  - **Expected:** Live VU bar responds to voice; saves valid 16 kHz 16-bit mono `REC_XXXX.WAV` with patched RIFF header and audible playback.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **11.3 Live PDM Microphone 64-pt Q15 FFT Spectrum Analyzer**
  - **Action:** Open `Audio (I2S/PDM)` -> `Mic Spectrum (FFT)`. Test silence, whistling, and a known tone (e.g., `1000 Hz` and `2500 Hz` phone tone generator).
  - **Expected:** Display renders live at ~18 FPS concurrently with PDM mic capture (no `GPIO40` mux stall); silence shows near-zero bars; `1000 Hz` / `2500 Hz` tones peak accurately at `Peak: 1000Hz` / `2500Hz` (±250 Hz bin width) with smooth decaying peak-hold caps and VU meter.
  - **Result / Notes:** `PASS / FAIL — `

---

## 12. External / Grove (`GPIO43`/`GPIO44` & `I2C0`)

- [ ] **12.1 I2C0 Bus Scanner (`0x08..=0x77`)**
  - **Action:** Open `External / 2.4G` -> `I2C Bus Scanner`. Wait for scan completion, scroll list, press `SEL` to rescan.
  - **Expected:** Shows `FOUND N (#1)` (and `#2` on rescan) listing at minimum on-board `0x24  PN532 NFC`, `0x55  BQ27220 Gauge`, and `0x6B  BQ25896 PMIC` (plus any attached Grove I2C devices); no I2C timeout or battery gauge glitch.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **12.2 GPS NMEA Tracker & Wi-Fi + BLE Wardriving (WiGLE CSV v1.4)** *(requires Grove GPS)*
  - **Action:** Attach Grove GPS (`GPIO43`/`GPIO44`). Verify fix in `External / 2.4G` -> `GPS NMEA Tracker`. Then open `Wi-Fi` -> `Wardriving (WiGLE)`, let it log Wi-Fi/BLE hits for 30 s, press `BACK`. Inspect `/ether/gps/WIGLE###.CSV`.
  - **Expected:** Live GPS fix/sats/coords and Wi-Fi/BLE/row counters increment; CSV begins with valid `WigleWifi-1.4,...` 2-line header and well-formed `WIFI`/`BLE` rows; `BACK` flushes cleanly and stops GPS/Wi-Fi/BLE.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **12.3 ESP32-S3 Hardware TWAI® CAN Bus Sniffer & Replay**
  - **Action:** Open `External / 2.4G` -> `CAN Bus (TWAI)`. Verify default `LISTEN` mode: press `SEL` to cycle bitrate (`125k` -> `250k` -> `500k` -> `1M`); hold `SEL` to toggle `LISTEN` <-> `TX` mode. *(With CAN transceiver on `TX=GPIO43`, `RX=GPIO44` connected to a CAN bus)*: verify live 11-bit/29-bit frame reception, scroll, and replay a frame in `TX` mode.
  - **Expected:** Safe `LISTEN` default never ACKs/disturbs bus; bitrate/mode switch cleanly; `BACK` stops `TWAI0` and parks Grove pins.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **12.4 Optional Grove I2C Sensors & nRF24L01+** *(if attached)*
  - **Action:** Open `External / 2.4G` -> `Grove I2C Sensors` (BME/BMP280, BH1750, INA219) and/or `nRF24 2.4G Scanner` / `nRF24 ESB Sniffer`.
  - **Expected:** Reads live sensor telemetry / 2.4 GHz spectrum without interfering with `I2C0` or `SPI2`.
  - **Result / Notes:** `PASS / FAIL — `

---

## 13. Script VM (`.js` / `.bjs`)

- [ ] **13.1 Built-in Demo Scripts & Mid-Run Cancellation**
  - **Action:** Open `Scripts (.js)` -> run `Demo: LED Rainbow`, `Demo: IR TV Power`, and `Demo: Canvas+Input` (test encoder/select input and `BACK` abort).
  - **Expected:** Script renders draw ops / console output on Core 1 without stalling Core 0; `BACK` aborts cleanly via `SCRIPT_CANCEL_EPOCH`.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **13.2 Deep Sleep While Script Is Running (`SCRIPT_RUNNING` Guard)**
  - **Action:** Start `Demo: Canvas+Input`, then hold `BACK` (`GPIO6`) for 3 s to trigger Deep Sleep while the script is active.
  - **Expected:** `ui_task` bumps `SCRIPT_CANCEL_EPOCH`, waits for `!SCRIPT_RUNNING`, and completes deep sleep cleanly with zero panic or Core 1 hang.
  - **Result / Notes:** `PASS / FAIL — `

---

## 14. Cross-Core Stress & Contention Tests

- [ ] **14.1 SPI2 Contention (ST7789 + SD + CC1101)**
  - **Action:** Run `Sub-GHz` -> `Spectrum Waterfall` or `Read / Sniff` while rapidly scrolling/saving `.sub` files, then immediately open `Files (SD)` -> `Browse Root /`.
  - **Expected:** `SPI_TRANSACTION_GATE` and `set_spi_freq_khz` cleanly switch between `40 MHz` ST7789, `20/16 MHz` SD, and `4 MHz` CC1101 with zero display glitches, SD errors, or CC1101 lockups.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **14.2 I2C0 Contention (I2C Scanner + BQ27220/BQ25896 + PN532)**
  - **Action:** Run `I2C Bus Scanner` (`SEL` rescan 5× in a row), then immediately run `RFID / NFC` -> `MIFARE / NTAG Dump` and check `Battery & PMIC`.
  - **Expected:** Zero I2C bus lockups; header battery `% / V` continues updating smoothly throughout.
  - **Result / Notes:** `PASS / FAIL — `
- [ ] **14.3 Long-Running Stability (≥ 5 Minutes)**
  - **Action:** Leave `Wi-Fi` -> `Channel / Jam Mon` or `Probe Sniffer` running for ≥ 5 minutes while monitoring serial output and `status`.
  - **Expected:** Zero WDT0 resets, zero panics, zero DRAM OOM, stable `soc_temp` and responsive UI/CLI.
  - **Result / Notes:** `PASS / FAIL — `

---

## Issue & Sign-Off Log

| ID | Section | Symptom | Serial Log Snippet | Severity | Status |
| --- | --- | --- | --- | --- | --- |
| `HW-01` | | | | | |
| `HW-02` | | | | | |
| `HW-03` | | | | | |

**Overall Sign-Off:** `[ ] PASS` / `[ ] PASS WITH ISSUES` / `[ ] FAIL` — **Tester:** _________________ **Date:** _________________
