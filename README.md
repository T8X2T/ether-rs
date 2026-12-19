# `ether-rs`

Bare-metal (`no_std`) Rust multi-tool firmware for the **LilyGO T-Embed CC1101 Plus (ESP32-S3)** built on `esp-hal`, `embassy-executor`, and `embassy-usb`.

> **Design goals:** deterministic dual-core ESP32-S3 execution (Core 0 real-time radio/RF/input + Core 1 UI/storage/script), hardware-offloaded peripherals (PIE 128-bit SIMD display fills, PCNT 4x encoder, TSENS, I2C0 filter/recovery, RMT glitch filter, GP-SPI2 timing compensation, TWAI® CAN), zero-stack-overflow `.bss` staging & Octal PSRAM burst buffers, Embassy task-arena discipline (`Arena<98304>`), and full host-side unit testability (`179` tests on `aarch64-apple-darwin` without hardware).

See [`doc/ETHER_RS_ARCHITECTURE_AND_FEATURES.md`](doc/ETHER_RS_ARCHITECTURE_AND_FEATURES.md) for the complete programmatic architecture reference, symbol tables, and file inventory.

---

## 1. Overview & Hardware Target

| Property | Value |
| --- | --- |
| **Primary Board** | LilyGO T-Embed CC1101 Plus (`board-t-embed-cc1101`, default feature) |
| **Secondary Target** | Minimal ESP32-S3 (`board-minimal-esp32s3`: USB, Wi-Fi, BLE) |
| **SoC / Toolchain** | Dual-Core ESP32-S3 (`xtensa-esp32s3-none-elf`), Rust Edition 2024, Octal PSRAM (8 MiB), On-Chip `SENS` TSENS |
| **Core Runtime** | `esp-hal 1.0.0-rc.0`, `embassy-executor 0.7.0` (`task-arena-size-98304`), `esp-hal-embassy 0.9.1`, `esp-wifi 0.15.0`, `embassy-usb 0.4.0`, `embassy-net 0.7.1` |
| **Display** | ST7789 320×170 RGB565 (`10`-line 16-byte aligned PIE 128-bit SIMD strip renderer, `40 MHz` SPI2 DMA, LEDC backlight) |
| **Shared SPI2 Bus** | `SCK=GPIO11`, `MISO=GPIO10`, `MOSI=GPIO9` with GP-SPI2 `SPI_DIN_MODE` timing compensation (`>= 20 MHz`) — ST7789 (`CS=GPIO41`, `DC=GPIO16`, `RST/I2S_WS=GPIO40`, `BL=GPIO21`), SD (`CS=GPIO13`, 400 kHz init / adaptive `20→16 MHz` Main Menu / adaptive `24→20→16 MHz` USB MSC), CC1101 (`CS=GPIO12`, 4 MHz), optional nRF24 (`CS=GPIO44`, `CE=GPIO43`, 4 MHz) |
| **Shared I2C0 Bus** | `SDA=GPIO8`, `SCL=GPIO18` (`100 kHz`, HW glitch filter `7` APB ticks = `87.5 ns`, non-destructive 9-pulse idle SCL recovery, built-in `0x08..=0x77` Bus Scanner) — PN532 (`0x24`, `IRQ=GPIO17`, `RST=GPIO45`), BQ25896 PMIC (`0x6B`), BQ27220 Fuel Gauge (`0x55`, 1300 mAh), optional Grove sensors (BME/BMP280, BH1750, INA219) |
| **RF / IR / LED** | CC1101 (`GDO0=GPIO3` -> RMT CH6 2-block RX, `GDO2=GPIO38`, `SW1=GPIO47`, `SW0=GPIO48`), RMT IR (`TX=GPIO2`, `RX=GPIO1` -> RMT CH4 2-block RX, 80 MHz APB `3.187 µs` HW glitch filter, alt Grove `GPIO43`/`GPIO44`), 8× WS2812 RGB Ring (`GPIO14`, RMT CH0 4-block TX) |
| **Audio / Input / Power** | I2S0 Speaker (`BCLK=GPIO46`, `WS/TFT_RST=GPIO40`, `DOUT=GPIO7`), PDM Mic (`CLK=GPIO39`, `DATA=GPIO42`), Rotary Encoder (`A=GPIO4`, `B=GPIO5` via HW PCNT Unit 0 4x quadrature + `10 µs` filter, `KEY=GPIO0`), Back Button (`GPIO6`), Power Hold (`GPIO15`) |
| **USB** | Hardware `USB-Serial/JTAG` in Main Menu / CLI mode; full-speed `USB0` OTG (`D+=GPIO20`, `D-=GPIO19`) for Dedicated USB Mass Storage & BadUSB HID |

---

## 2. Architecture & Module Map

```mermaid
flowchart TB
    BOOT["src/main.rs\nBoot Gate (Flash UsbConfig + LPWR::store7 SKIP_MSC_ONCE)"]
    BOOT -->|"usb_msc_enabled && !skip_once"| MSC["Dedicated USB Storage Mode\nsrc/tasks/usb.rs::dedicated_usb_storage_task\nEspSdCard + fat32_clean + MscEngine (BOT 1.0)"]
    BOOT -->|"Normal Boot / EXIT Reboot"| MENU["Main Menu Runtime\n(USB-Serial/JTAG Active)"]

    subgraph Core["Core & HAL (src/core/, src/hal/, src/boards/)"]
        BUS["core/bus.rs & bus_logic.rs\nChannels, Signals, GROVE_PINS_LOCK, MSC/WebUI RPC"]
        STG["core/staging.rs\n.bss Staging, ByteScratchSlot<N>, APP_CORE_STACK (8 KiB)"]
        CFG["core/usb_config.rs\nFlash 0xE000 UsbConfig + LPWR::store7()"]
        PWR["core/power_ctl.rs\nDeep Sleep & Power-Cut"]
        HAL["hal/bus.rs, display.rs, input.rs, power.rs\nSPI2 DIN Comp, I2C0 HW Filter/Recovery, PCNT, StripCanvas"]
    end

    subgraph Core0["Core 0 — PRO_CPU (Radio, Real-Time Input & Peripherals)"]
        HP0["Priority-2 InterruptExecutor\ninput.rs (HW PCNT) | rf.rs (CC1101 + RMT CH6)"]
        TM0["Thread-Mode Executor\nsystem.rs (WDT0, PMIC, TSENS) | nfc.rs | ir.rs | wifi.rs | ble.rs | usb.rs | audio.rs | ext.rs | cli.rs"]
    end

    subgraph Core1["Core 1 — APP_CPU (UI, Storage & Scripting)"]
        UI["ui.rs + ui/dashboard/\nST7789 Strip-DMA, Idle Dim/Off, Sleep Coordinator"]
        STO["storage.rs\nFAT32, File Browser, Capture Saves, Ducky Stream"]
        SCR["script.rs\nZero-Heap .js/.bjs Script VM"]
    end

    MENU --> Core0
    MENU --> Core1
    Core0 <--> Core
    Core1 <--> Core
    MSC <--> Core
```

### Directory Breakdown

- **`src/main.rs`** — Boot initialization, Octal PSRAM allocator setup, `UsbConfig` + `LPWR::store7()` boot gate, dedicated MSC task spawn vs. Dual-Core Main Menu launch (Core 0 `PRO_CPU` + Core 1 `APP_CPU` with automatic Core 0 fallback) and coordinated deep-sleep shutdown.
- **`src/boards/`** — Board abstraction (`api.rs`), shared ST7789 driver (`common/display.rs`), LilyGO T-Embed CC1101 Plus board map with PCNT Unit 0 & I2C0 HW filter/recovery (`t_embed_cc1101/mod.rs`), and minimal ESP32-S3 profile (`minimal_esp32s3/mod.rs`).
- **`src/core/`** (re-exported via `crate::sys`) — Inter-task channels/locks/RPC (`bus.rs`), pure host-testable bus/hardware math (`bus_logic.rs`), `.bss` zero-initialized staging & Core 1 stack (`staging.rs`), flash-backed USB config + RTC scratch magic (`usb_config.rs`), and RTC deep-sleep/power-cut helpers (`power_ctl.rs`).
- **`src/hal/`** — Shared SPI2/I2C0 bus helpers & GP-SPI2 input timing compensation (`bus.rs`), clipped `StripCanvas` & `DisplayPort` (`display.rs`), BQ25896/BQ27220 power telemetry (`power.rs`), `PcntDetentTracker`/quadrature input & WS2812 LED traits (`input.rs`, `led.rs`).
- **`src/storage/`** — Continuous-CS async GDMA SD SPI block driver (`sd_spi.rs`), pure FAT32 dirty-bit cleaner (`fat32_clean.rs`), structured `.sub`/`.ir`/`.nfc` capture filesystem & config manager (`flipper_fs.rs`), and LFN directory browser (`sd_browser.rs`).
- **`src/modules/`** — Protocol and feature engines:
  - `usb/` — USB MSC BOT 1.0 + SCSI engine (`msc.rs`), USB HID / BadUSB (`hid.rs`, `ducky.rs`, `keymap.rs`).
  - `rf/` — CC1101 driver with single-lock `tune_and_rx_fast` (`cc1101.rs`), OOK/Sub-GHz decoders (`protocols.rs`), RMT CH6 2-block Sub-GHz RX with HW glitch filter (`rmt_subghz.rs`), PSRAM waterfall (`waterfall.rs`).
  - `nfc/` — PN532 I2C driver with cooperative dump cancellation (`pn532.rs`), MIFARE/NTAG/SRIX4K structures (`protocols.rs`), EMV APDU/TLV parser (`emv.rs`), NTAG21x NDEF reader/writer (`ndef.rs`).
  - `ir/` — RMT CH4 2-block IR transceiver with HW glitch filter (`rmt_ir.rs`), protocol encoders/decoders (`protocols.rs`), TV-B-Gone & universal sweeps (`universal.rs`).
  - `wifi/` — Scan, raw TX/deauth/beacon, 256-slot PSRAM PCAP (`pcap.rs`), 2.4 GHz Channel/Jam Monitor (`monitor.rs`), Passive Probe Request Sniffer (`probe.rs`), DHCP (`dhcp.rs`), DNS (`dns.rs`), WebUI (`webui.rs`), Evil Portal (`portal.rs`).
  - `ble/`, `nrf24/`, `ext/` (GPS NMEA, WiGLE CSV v1.4 wardriving `wigle.rs`, Grove sensors, I2C0 Bus Scanner `i2c_scan.rs`, ESP32-S3 TWAI® CAN Bus `can.rs`), `audio/` (WAV, RTTTL, PDM mic, 64-pt Q15 FFT spectrum `fft.rs`), `script/` (VM/lexer/API), and `cli.rs` (serial command parser).
- **`src/tasks/`** — 14 Embassy async tasks split across Core 0 (`input.rs`, `rf.rs`, `system.rs`, `nfc.rs`, `ir.rs`, `wifi.rs`, `ble.rs`, `usb.rs`, `audio.rs`, `ext.rs`, `cli.rs`) and Core 1 (`ui.rs`, `storage.rs`, `script.rs`).
- **`src/ui/`** — Modular dashboard (`dashboard/` — 8 submodules: `mod.rs`, `navigation.rs`, `rf.rs`, `nfc_ir.rs`, `wifi_ble.rs`, `files.rs`, `system.rs`, `tests.rs`), responsive layout scaling (`layout.rs`), menu tree (`menu.rs`), on-screen QWERTY keyboard (`keyboard.rs`).
- **`doc/`** — Full programmatic architecture and symbol reference ([`doc/ETHER_RS_ARCHITECTURE_AND_FEATURES.md`](doc/ETHER_RS_ARCHITECTURE_AND_FEATURES.md)).

---

## 3. Subsystems & Key Features

### Dedicated Boot-Time USB Mass Storage (MSC)
- Controlled by the persistent **USB Storage** toggle stored in internal flash at `0xE000` (`src/core/usb_config.rs`, magic `USBC`, checksummed 8-byte record).
- When `usb_msc_enabled == true` and `SKIP_MSC_ONCE` is not set, `main.rs` spawns **`dedicated_usb_storage_task`** (`src/tasks/usb.rs`) exclusively — Wi-Fi, BLE, NFC, RF, CLI, and the main UI are not started, keeping the main task lean and dedicating SPI2 + USB0 to storage.
- **Pre-OTG diagnostics & auto-clean:** Before switching the USB PHY from `USB-Serial/JTAG` to `USB0` OTG, the task:
  1. Initializes the SD card via `EspSdCard` (`src/storage/sd_spi.rs`, `400 kHz` init -> adaptive `24→20→16 MHz` data clock with GP-SPI2 `SPI_DIN_MODE` timing compensation and DRAM-backed GDMA buffers).
  2. Runs a one-time self-test: 1-sector `CMD17` latency (`1s_us`), 64-sector (`32 KiB`) sequential read timing (`32k_ms`), and MBR `0x55AA` verification (automatically stepping down the clock on read error or MISO bit-shift MBR mismatch).
  3. Runs **`clear_fat32_dirty_bit`** (`src/storage/fat32_clean.rs`) non-fatally so macOS FSKit mounts immediately without launching slow `fsck_msdos`.
  4. Prints two pre-OTG diagnostic lines over `USB-Serial/JTAG` and waits 60 ms so `espflash --monitor` captures them:
     ```text
     [msc-boot] rst=Some(...) skip_reg=0x00000000 skip_once=false
     [msc-boot] sd_ok=true sd_khz=24000 blocks=61071360 1s_us=340 32k_ms=23 mbr=ok dirty=clean err=none
     ```
- **BOT 1.0 / SCSI engine (`src/modules/usb/msc.rs`):** Pure single-interface MSC (`bDeviceClass = 0`), `GET_MAX_LUN` + `BULK_ONLY_MASS_STORAGE_RESET`, 8 KiB (`16`-sector) `.bss` batching (`MSC_BATCH_BUF`), full `READ_10`/`WRITE_10`/`READ_CAPACITY_10`/`MODE_SENSE_6`/`10`/`REQUEST_SENSE` compliance, and zero background screen redraws during transfers.
- **EXIT -> Main Menu recovery:** Pressing Back (`GPIO6`) or Encoder click (`GPIO0`) disconnects USB-OTG, deselects all SPI2 CS pins, writes `SKIP_MSC_ONCE_MAGIC` (`0x534B4950`) to **`LPWR::store7()`**, and triggers a full system reset. On reboot, `main.rs` consumes `store7()`, leaves hardware `USB-Serial/JTAG` attached, performs a clean ST7789 hardware reset (`GPIO40`), and boots directly into the Main Menu.

### FAT32 Dirty-Bit Cleaner
- Implemented in `src/storage/fat32_clean.rs` (pure `RawSectorIo` trait, unit-tested on host).
- Parses MBR (LBA 0) for FAT32 partition types `0x0B`/`0x0C` (or superfloppy VBR at LBA 0), validates BPB (`0x55AA`, `512` B/sector, `reserved_sectors`, `num_fats`, `BPB_FATSz32`), inspects `FAT[1]` bit 27 (`0x0800_0000`, `ClnShutBitMask`), and sets it cleanly on FAT1 and FAT2 if dirty.
- Runs **automatically** during Dedicated USB Storage boot (`dirty=clean|cleaned|skip|err`) and **on demand** via the `sd clear-dirty` serial CLI command.

### ESP32-S3 Silicon-Level Optimizations
- **Dual-Core Execution (`src/main.rs`):** Core 0 (`PRO_CPU`) runs Priority-2 `input_task` & `rf_task` plus all radio/peripheral tasks, while Core 1 (`APP_CPU`, `8 KiB` `.bss` stack) offloads `ui_task`, `storage_task`, and `script_task` with automatic Core 0 fallback and race-free deep-sleep quiescing.
- **ESP32-S3 PIE 128-bit SIMD `StripCanvas` (`src/hal/display.rs`, `src/core/staging.rs`):** 16-byte aligned `.bss` `DISPLAY_STRIP_BUF` + inline Xtensa PIE assembly (`ee.movi.32.q`, `ee.vst.128.ip`) writing 8 RGB565 pixels per instruction across aligned spans for frame clears and solid fills.
- **Hardware PCNT Rotary Encoder (`src/boards/t_embed_cc1101/mod.rs`, `src/hal/input.rs`):** PCNT Unit 0 decodes 4x quadrature edges in silicon with a `10 µs` (`800` APB ticks) hardware glitch filter; `PcntDetentTracker` handles full `i16` wraparound, velocity acceleration, stale partial-step flushing, and button-press lockout.
- **On-Chip SoC Temperature Telemetry (`src/tasks/system.rs`, `src/core/bus_logic.rs`):** `SocTempSensor` reads `SENS.SAR_TSENS_CTRL` every 2 s with a cancel-safe RAII power-down/clock-gating guard (`TsensPowerGuard`), feeding the dashboard System Info / Battery views and CLI `status`.
- **I2C0 Hardware Noise Filter & Idle SCL Recovery (`src/boards/t_embed_cc1101/mod.rs`, `src/hal/bus.rs`):** Enables `I2C_FILTER_CFG_REG` (`7` APB ticks ≈ `87.5 ns` on SCL/SDA) and attempts non-destructive 9-pulse hardware idle SCL recovery (`I2C_SCL_SP_CONF_REG`) before escalating to GPIO bit-bang + peripheral rebuild.
- **RMT RX Hardware Glitch Filter & Multi-Block Capture (`src/modules/ir/rmt_ir.rs`, `src/modules/rf/rmt_subghz.rs`):** Enables the 80 MHz APB glitch filter (`255` ticks = `3.187 µs`) and compile-time verified disjoint 2-block RX RAM allocations (`CH4` blocks `4..6` for IR, `CH6` blocks `6..8` for Sub-GHz; `CH0` blocks `0..4` for borrowable TX).
- **GP-SPI2 Input Timing Compensation & Adaptive SD Clocks (`src/hal/bus.rs`, `src/core/bus_logic.rs`):** Dynamically sets `SPI_DIN_MODE_REG` / `SPI_DIN_NUM_REG` + `SPI_CMD_REG.update` at `>= 20 MHz` (`40 MHz` ST7789, adaptive `24→20→16 MHz` USB MSC SD, adaptive `20→16 MHz` Main Menu SD) and clears compensation below `20 MHz` (`16 MHz` SD fallback, `4 MHz` CC1101/nRF24, `400 kHz` SD init).
- **Octal PSRAM 256-Slot Wi-Fi PCAP Ring Buffer (`src/modules/wifi/pcap.rs`):** Dynamically allocates a 256-slot (`~84 KiB`) burst capture ring in Octal PSRAM while active (freeing ~8.1 KiB of internal DRAM `.bss`, with automatic 16-slot DRAM fallback when PSRAM is absent).

### Radio, Peripherals, UI & Power
- **Sub-GHz RF (`src/tasks/rf.rs`, `src/modules/rf/cc1101.rs`):** CC1101 OOK/2-FSK/GFSK RX/TX, `.sub` capture save/replay, 57-frequency Analyzer, and PSRAM Spectrum Waterfall. Uses a single-lock `Cc1101::tune_and_rx_fast(freq_mhz)` (relying on `MCSM0=0x18` auto-calibration and a contiguous `FREQ2..FREQ0` burst write) and a 35 ms throttled RSSI sampler so Priority-2 RF polling never stutters ST7789/SD SPI2 transfers.
- **Infrared, TWAI® CAN, I2C0 Scanner & Grove Arbitration (`src/tasks/ir.rs`, `src/tasks/ext.rs`):** RMT IR RX/TX, TV-B-Gone, universal sweeps, and onboard/Grove pin switching (`GPIO43`/`GPIO44`) arbitrated via non-starving `GROVE_PINS_LOCK.try_lock()` and `IR_ALT_PINS_ACTIVE`. Includes ESP32-S3 hardware **TWAI® CAN 2.0B** sniffer & frame replay (`src/modules/ext/can.rs`, `125k`–`1M` bps, Listen-Only/Normal), **I2C0 Bus Scanner** (`src/modules/ext/i2c_scan.rs`, `0x08..=0x77` + known-chip lookup), GPS NMEA + GPX logging, and Grove I2C sensor polling.
- **NFC (`src/tasks/nfc.rs`, `src/modules/nfc/`):** PN532 ISO14443A (MIFARE Classic 1K/4K, NTAG213/215/216, Ultralight), **NTAG21x NDEF Reader & Writer** (`ndef.rs` — URI/Text/MIME decoding in NFC Inspector + QWERTY URL/Text page-by-page writer), EMV contactless APDU/TLV reader, ST25TB/SRIX4K read/write, and UID emulation. Cooperative cancellation between sector/page reads protects BQ27220 on the shared I2C0 bus.
- **BLE, Wi-Fi & Wardriving (`src/tasks/ble.rs`, `src/tasks/wifi.rs`, `src/modules/ext/wigle.rs`):** BLE scanner and beacon/advertiser (iBeacon, SwiftPair, Apple, FastPair, Samsung); Wi-Fi AP/STA, WebUI file manager, Evil Portal (concurrent runner/DHCP/DNS/HTTP), raw TX/256-slot PSRAM PCAP, **2.4 GHz Channel Utilization & Deauth/Jam Monitor** (`monitor.rs`), **Passive Wi-Fi Probe Request Sniffer** (`probe.rs`), and **Wi-Fi + BLE Wardriving** streaming standard **WiGLE CSV v1.4** to `/ether/gps/WIGLE###.CSV`.
- **UI, Audio FFT, Scripting & Power:** PIE-accelerated `StripCanvas` + off-strip header skipping in `src/ui/dashboard/`; I2S WAV/RTTTL playback, PDM mic recorder, and live **PDM Microphone 64-pt Q15 Fixed-Point FFT Spectrum Analyzer** (`src/modules/audio/fft.rs`, input-only I2S0 RX with zero display mux contention); BadUSB DuckyScript streaming (`src/tasks/storage.rs`, `src/modules/usb/ducky.rs`) and built-in script VM (`src/tasks/script.rs`); BQ25896/BQ27220 + SoC TSENS telemetry with watchdog-guarded I2C0 recovery (`src/tasks/system.rs`, `src/hal/power.rs`) and clean cross-core deep-sleep parking (`src/tasks/ui.rs`, `src/core/power_ctl.rs`).

---

## 4. Build, Flash & Testing Workflows

### Prerequisites
- **Host tests:** standard Rust stable toolchain (`rustup toolchain install stable`).
- **ESP32-S3 firmware:** Espressif Xtensa Rust toolchain (`espup install`) + `espflash` (`cargo install espflash`).
- Target and linker flags are preconfigured in `.cargo/config.toml` (`xtensa-esp32s3-none-elf`, `build-std = ["alloc", "core"]`, Octal PSRAM, SPI/RMT drivers placed in RAM).

### Commands

```bash
# 1. Run all host unit tests (179 tests, no hardware required)
cargo +stable test --target aarch64-apple-darwin

# 2. Type-check / compile ESP32-S3 release firmware (default: board-t-embed-cc1101)
cargo check --release

# 3. Build, flash, and open serial monitor (via .cargo/config.toml runner)
cargo run --release

# 4. Build for minimal ESP32-S3 board profile
cargo check --release --no-default-features --features board-minimal-esp32s3

# 5. Strict Clippy checks for both board profiles
cargo clippy --release -- -D warnings
cargo clippy --release --no-default-features --features board-minimal-esp32s3 -- -D warnings
```

### Cargo Features (`Cargo.toml`)
- `default = ["board-t-embed-cc1101"]` — enables `has-cc1101`, `has-pn532`, `has-ir`, `has-sd`, `has-audio`, `has-led`, `has-battery-gauge`, `has-nrf24`, `has-gps`, `has-usb`, `has-wifi`, `has-ble`, `has-power-hold`, `has-grove-sensors`.
- `board-minimal-esp32s3` — enables `has-usb`, `has-wifi`, `has-ble`.

### Bootloader Entry (if device is in USB-OTG MSC mode)
When Dedicated USB Storage Mode is active, `USB0` OTG owns the USB pins instead of `USB-Serial/JTAG`. To flash:
- **Preferred:** Press **EXIT** (Back or Encoder click) on the USB Storage screen — the board reboots into Main Menu with `USB-Serial/JTAG` (`/dev/cu.usbmodem*`) active.
- **Hardware fallback:** Hold the Encoder button (`GPIO0` / `BOOT`), press/toggle Reset (or reconnect USB), release `GPIO0`, then run `cargo run --release`.

---

## 5. Serial CLI & Operations Guide

When booted into the Main Menu with Serial CLI enabled (`serial_cli_enabled = true`, default), `ether-rs` exposes an interactive `ether>` prompt over hardware `USB-Serial/JTAG` (`/dev/cu.usbmodem*`, `115200` baud).

### Available Commands (`src/modules/cli.rs`)

| Command | Action |
| --- | --- |
| `help` | Print command list |
| `status` | Print device telemetry/status (`ether-rs OK cores=<1\|2> soc_temp=<XX.XC\|n/a> sd_khz=<0\|16000\|20000>`) |
| `wifi scan` | Start Wi-Fi AP scan |
| `wifi portal` | Start Wi-Fi captive portal |
| `wifi stop` | Stop active Wi-Fi task |
| `rf scan` | Start Sub-GHz RF scan |
| `rf stop` | Stop active Sub-GHz RF task |
| `sd clear-dirty` | Clear FAT32 dirty bit (`FAT[1]` bit 27) directly over SPI in ~5 ms |
| `reboot` | Software reboot |

### Connecting & Freeing Busy Ports (macOS)

```bash
# Find the ESP32-S3 USB-Serial/JTAG port
ls /dev/cu.usbmodem*

# If another monitor/terminal holds the port, identify and free it
lsof /dev/cu.usbmodem*

# Connect interactively with espflash
espflash monitor --port /dev/cu.usbmodem101

# Or send a one-shot CLI command (e.g., sd clear-dirty) via stty/printf/cat
PORT=/dev/cu.usbmodem101
stty -f "$PORT" 115200 cs8 -cstopb -parenb raw -echo
printf 'sd clear-dirty\r\n' > "$PORT"
```

### macOS FSKit, Spotlight & Clean Eject Notes
- **Dirty-bit mount stalls:** macOS FSKit (`com.apple.fskit.msdos`) runs a slow `fsck_msdos` over Full-Speed USB whenever a FAT32 volume has `ClnShutBitMask == 0`. `ether-rs` auto-clears the dirty bit before USB-OTG starts and also provides `sd clear-dirty` over serial CLI.
- **Prevent Spotlight indexing on the SD card:** Once mounted, create `.metadata_never_index` at the volume root to eliminate background metadata storms over Full-Speed USB:
  ```bash
  touch /Volumes/FLASHDEVICE/.metadata_never_index
  ```
- **Always eject cleanly** (`diskutil eject /dev/disk4`) before pressing **EXIT** or unplugging USB so macOS marks the FAT32 volume clean before detach.

---

## 6. Memory, Concurrency & Reliability Notes

- **Embassy Task Arena (`98304` bytes) & `.bss` Staging:** Large multi-KiB buffers (`NfcDump` ~5.2 KiB, `MSC_BATCH_BUF` 8 KiB, `DISPLAY_STRIP_BUF` 6.4 KiB, `storage_task` copy/move scratch ~15.1 KiB, and Wi-Fi DHCP/DNS/HTTP scratch ~8.5 KiB) live in `.bss` (`src/core/staging.rs`, `src/tasks/storage.rs`) and are initialized in place (`init_zeroed_array` / `init_zeroed_blocks` / `NfcDump::reset_in_place`) rather than materialized on the Thread-Mode stack or pinned inside async task state machines. Dedicated USB Storage Mode runs in its own `#[embassy_executor::task]` so it consumes `0` bytes of the arena during normal Main Menu boots.
- **GDMA Buffer Placement:** All ESP32-S3 SPI GDMA TX/RX buffers (`src/storage/sd_spi.rs`, `src/boards/t_embed_cc1101/mod.rs`) reside in internal DRAM (`.data`/`.bss`/stack) — never Flash `.rodata`.
- **Shared Bus Arbitration:**
  - **SPI2** (ST7789, SD, CC1101, nRF24) is serialized via `SPI_TRANSACTION_GATE` (`src/hal/bus.rs`) with cached per-device clock switching (`set_spi_freq_khz`) and all CS pins driven HIGH at boot.
  - **I2C0** (PN532, BQ25896, BQ27220, Grove sensors) is shared via `I2C_BUS`; transfers are never dropped mid-byte, and `recover_i2c0_runtime` clocks out stuck slaves if needed.
  - **MSC / WebUI SD RPC** (`src/core/bus.rs`, `src/tasks/storage.rs`) tags every request/response with a monotonic `req_id` and drains stale replies on timeout.
- **Watchdog Rules:** Long I2C/PMIC operations in `src/tasks/system.rs` feed `wdt` around recovery/init and wrap telemetry reads in `with_timeout(Duration::from_secs(2), ...)`.

---

## 7. Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| `espflash` fails with `Resource busy` or `Permission denied` on `/dev/cu.usbmodem*` | An existing `espflash monitor`, `screen`, or `cat` holds the port | Run `lsof /dev/cu.usbmodem*`, terminate the holder, and retry |
| No `/dev/cu.usbmodem*` port appears | Device booted into Dedicated USB Storage Mode (`USB0` OTG owns D+/D-) | Press **EXIT** on the USB Storage screen (reboots to Main Menu with `USB-Serial/JTAG`), or hold `GPIO0` (`BOOT`) + reset |
| macOS `diskutil mount` hangs or logs `Device is dirty` / `fskitd` lock | FAT32 dirty bit (`FAT[1]` bit 27 = `0`) triggered `fsck_msdos`, or stale `fskitd` process holds the disk | Check `[msc-boot] ... dirty=clean\|cleaned` in serial log, run `sd clear-dirty` via CLI, and always `diskutil eject` before pressing EXIT |
| `diskutil eject` refused ("Volume in use by Finder/mds") | macOS Spotlight indexing (`mds_stores`) scanning the volume | Create `/Volumes/<NAME>/.metadata_never_index`, then `diskutil eject /dev/diskN` |
| `embassy-executor: task arena is full` panic during development | A new large array or sub-future was embedded directly in `main()` or an `async fn` across `.await` | Move buffers ≥ 512 B into `.bss` via `StaticCell` + `init_zeroed_array` / `ByteScratchSlot<N>` in `src/core/staging.rs`, or spawn mutually-exclusive modes as separate tasks |
| `GROVE PINS BUSY` toast when switching IR pins | GPS or nRF24 currently owns `GROVE_PINS_LOCK` (`GPIO43`/`GPIO44`) | Stop GPS/nRF24 first, then switch IR pin mode |
| Blank LCD after reset during custom display changes | Missing `GPIO40` hardware reset or shared I2S0/TFT_RST pin conflict | Ensure `DisplayDriver::init()` runs with `BOARD_POWERON` (`GPIO15`) HIGH and `reinit_after_audio` restores ST7789 after speaker use |
