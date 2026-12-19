# `ether-rs` — Firmware Architecture, Subsystems & Symbol Audit

> Programmatic architecture reference and symbol inventory for `ether-rs` (`v0.1.0`, Rust Edition 2024, `no_std` ESP32-S3 Xtensa + `aarch64-apple-darwin` host test suite).

---

## 0. Scope, Method & Metrics

- **Scope:** All Rust source files tracked under the repository root (`build.rs` and `src/**`), explicitly excluding `firmware-main/` (legacy reference) and `target/`.
- **Method:** Programmatic scan over every `.rs` file for exact line counts, non-restricted `pub` declarations (`fn`, `struct`, `enum`, `trait`, `type`, `static`, `const`, `mod`) with 1-based line numbers, and `#[test]` unit test functions, paired with concurrency and register-level verification.

| Directory | Rust Files | Lines of Code | `pub` Symbols | `#[test]` Count |
| --- | ---: | ---: | ---: | ---: |
| `(root)` | 1 | 17 | 0 | 0 |
| `src/ (root)` | 1 | 441 | 0 | 0 |
| `src/boards/` | 6 | 1,968 | 149 | 0 |
| `src/core/` | 6 | 2,426 | 244 | 18 |
| `src/hal/` | 7 | 1,658 | 83 | 11 |
| `src/storage/` | 5 | 5,428 | 194 | 27 |
| `src/modules/` | 55 | 20,788 | 869 | 106 |
| `src/tasks/` | 15 | 10,750 | 36 | 0 |
| `src/ui/` | 12 | 7,043 | 128 | 17 |
| **Total** | **108** | **50,519** | **1,703** | **179** |

---

## 1. Build System, Cargo Features & Dependencies

### Toolchain & Linker (`.cargo/config.toml` & `build.rs`)
- **Default Target:** `xtensa-esp32s3-none-elf` with `[unstable] build-std = ["alloc", "core"]` and `runner = "espflash flash --monitor"`.
- **Xtensa Experimental Inline ASM:** `#![cfg_attr(target_arch = "xtensa", feature(asm_experimental_arch))]` in `src/main.rs` enables ESP32-S3 PIE 128-bit SIMD assembly (`ee.movi.32.q`, `ee.vst.128.ip`) while keeping host `cargo +stable test` 100% stable-compatible.
- **Linker Flags:** `-C link-arg=-Tlinkall.x` and `-C link-arg=-Wl,--wrap=ieee80211_raw_frame_sanity_check` (enables raw 802.11 management/deauth/beacon frame injection).
- **RAM / PSRAM Environment Flags:**
  - `ESP_HAL_CONFIG_PLACE_SPI_MASTER_DRIVER_IN_RAM = "true"`
  - `ESP_HAL_CONFIG_PLACE_RMT_DRIVER_IN_RAM = "true"`
  - `ESP_HAL_CONFIG_PSRAM_MODE = "octal"` (8 MiB OPI PSRAM)
- **`build.rs` Board-Selection Guard:** Counts `CARGO_FEATURE_BOARD_*` environment variables and emits `cfg(has_board_feature)` when exactly 1 board feature is enabled, or `cfg(multiple_board_features)` if > 1.
- **Release Profile:** `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `debug = 2`, `debug-assertions = false`, `overflow-checks = false`.

### Cargo Feature Matrix (`Cargo.toml`)

| Feature | Enabled Capabilities |
| --- | --- |
| `board-t-embed-cc1101` *(default)* | `has-cc1101`, `has-pn532`, `has-ir`, `has-sd`, `has-audio`, `has-led`, `has-battery-gauge`, `has-nrf24`, `has-gps`, `has-usb`, `has-wifi`, `has-ble`, `has-power-hold`, `has-grove-sensors` |
| `board-minimal-esp32s3` | `has-usb`, `has-wifi`, `has-ble` |
| Individual `has-*` gates | `has-cc1101`, `has-pn532`, `has-ir`, `has-sd`, `has-audio`, `has-led`, `has-battery-gauge`, `has-nrf24`, `has-gps`, `has-usb`, `has-wifi`, `has-ble`, `has-power-hold`, `has-grove-sensors` |

### Core Dependencies
- **Target-independent (`no_std` + host tests):** `embassy-sync 0.6.2`, `embedded-hal 1.0.0`, `embedded-hal-async 1.0.0`, `embedded-graphics 0.8.2`, `embedded-graphics-core 0.4.1`, `embedded-sdmmc 0.10.0`, `static_cell 2.1.1`, `heapless 0.8.0`.
- **Xtensa ESP32-S3 (`cfg(target_arch = "xtensa")`):** `esp-hal 1.0.0-rc.0` (`esp32s3`, `unstable`, `psram`), `esp-hal-embassy 0.9.1`, `esp-bootloader-esp-idf 0.2.0`, `esp-backtrace 0.17.0`, `esp-println 0.15.0`, `embassy-executor 0.7.0` (`task-arena-size-98304`), `embassy-futures 0.1.2`, `embassy-time 0.4.0`, `embassy-embedded-hal 0.3.0`, `embassy-usb 0.4.0`, `embedded-io-async 0.6.1`, `esp-wifi 0.15.0` (`wifi`, `ble`, `coex`, `sniffer`, `esp-alloc`, `builtin-scheduler`), `esp-wifi-sys 0.7.1`, `embassy-net 0.7.1`, `esp-alloc 0.8.0`, `esp-storage 0.7.0`, `embedded-storage 0.3.1`.

---

## 2. Complete Directory Tree & Folder Roles

```text
ether-rs/
├── build.rs                       # Validates single board feature selection
├── Cargo.toml                     # Crate manifest, feature matrix, profiles
├── .cargo/config.toml             # Xtensa target, RAM drivers, Octal PSRAM, raw-frame wrap
├── doc/
│   └── ETHER_RS_ARCHITECTURE_AND_FEATURES.md
└── src/
    ├── main.rs                    # Boot gate, PSRAM/DRAM heap, Dual-Core executor launch, sleep
    ├── boards/                    # Board abstraction contracts, shared ST7789, board maps
    │   ├── api.rs                 # BoardInfo, BoardCapabilities, DisplaySpec, Mux/Resource traits
    │   ├── common/display.rs      # Shared ST7789 strip-DMA display driver
    │   ├── minimal_esp32s3/mod.rs # Minimal ESP32-S3 board profile
    │   └── t_embed_cc1101/        # LilyGO T-Embed CC1101 Plus pins, PCNT, I2C0 filter/recovery, TWAI0, LED
    ├── core/ (crate::sys)         # IPC bus, pure bus logic, 16B-aligned .bss staging, flash USB config, power_ctl
    ├── hal/                       # Shared SPI2/I2C0 gates, PIE 128-bit StripCanvas, PCNT input, power, LED
    ├── storage/                   # Async GDMA SD SPI, FAT32 dirty-bit cleaner, Flipper FS, LFN browser
    ├── modules/                   # Protocol & feature engines
    │   ├── audio/                 # WAV, RTTTL, PDM microphone, fixed-point 64pt FFT spectrum (fft.rs)
    │   ├── ble/                   # BLE HCI & advertising/scanning
    │   ├── cli.rs                 # Serial CLI command parser (status includes cores, soc_temp, sd_khz)
    │   ├── ext/                   # CAN 2.0B/TWAI (can.rs), GPS NMEA, I2C0 Bus Scanner (i2c_scan.rs), Grove I2C sensors, WiGLE CSV v1.4 (wigle.rs)
    │   ├── ir/                    # RMT IR transceiver (CH4, 2 blocks, HW filter), decoders, universal/TV-B-Gone
    │   ├── nfc/                   # PN532 I2C driver, MIFARE/NTAG/SRIX4K, EMV APDU/TLV, NDEF parser/encoder (ndef.rs)
    │   ├── nrf24/                 # nRF24L01+ scanner & sniffer
    │   ├── rf/                    # CC1101 driver, OOK/Sub-GHz decoders, RMT CH6 RX, PSRAM waterfall
    │   ├── script/                # Zero-heap Bruce-compatible .js/.bjs lexer, VM, host API
    │   ├── usb/                   # USB MSC BOT 1.0 + SCSI, BadUSB HID, DuckyScript, keymaps
    │   └── wifi/                  # Scan, sniffer, raw TX, attacks, DHCP, DNS, PSRAM PCAP, Ch/Jam Monitor (monitor.rs), Probe Sniffer (probe.rs), Evil Portal, WebUI
    ├── tasks/                     # 14 Embassy async tasks (Core 0 Priority2, Core 0 Thread-Mode, Core 1)
    └── ui/                        # Responsive layout, menu tree, QWERTY keyboard, modular dashboard
        └── dashboard/             # 8 modular dashboard submodules (mod, navigation, rf, nfc_ir, wifi_ble, files, system, tests)
```

---

## 3. Boot & Initialization Sequence (`src/main.rs`)

1. **Clock & USB PHY Restore:** Sets `CpuClock::max()` (240 MHz), runs `init_board()`, and calls `restore_usb_serial_jtag_phy()` so `USB-Serial/JTAG` is always reclaimed after a prior `USB0` OTG session.
2. **Embassy Timebase & Board Bring-Up:** Initializes `esp_hal_embassy` on `TIMG0::timer0`, runs `initialize_board()` (latches `GPIO15` power hold, parks `GPIO44`/`GPIO43`, configures LEDC backlight, hardware-resets ST7789 on `GPIO40`, initializes SPI2 GDMA + `SPI_DIN_MODE` cache, runs boot I2C0 recovery + hardware noise filter, initializes RMT @ 80 MHz and PCNT Unit 0 4x quadrature encoder with 10 µs glitch filter, plumbs `TWAI0` into `ExtDevices`).
3. **Boot Gate (`UsbConfig` @ Flash `0xE000` + `LPWR::store7()`):**
   - **Dedicated USB MSC Branch (`usb_msc_enabled && !skip_once`):** Spawns **only** `dedicated_usb_storage_task` (adaptive `24 -> 20 -> 16 MHz` SD clock with GP-SPI2 input timing compensation and MBR verification, FAT32 dirty-bit auto-clean, pre-OTG serial diagnostics, pure BOT 1.0 MSC). Pressing **EXIT** sets `SKIP_MSC_ONCE_MAGIC` (`0x534B4950`) in `LPWR::store7()` and calls `software_reset()`.
   - **Main Menu Dual-Core Branch:**
     1. Arms `TIMG0` WDT0 (`10 s` timeout).
     2. Registers internal DRAM heap (`64 KiB` reclaimed `.dram2_uninit` + `24 KiB` primary `.dram` = `88 KiB`) first so `esp-wifi`/DMA stay in internal RAM, followed by external Octal PSRAM (used on-demand by `PsramWaterfall` and the 256-slot Wi-Fi `PcapRing`).
     3. Initializes `esp-wifi` controller, RNG-seeded WebUI auth token & AP defaults.
     4. Starts **Core 0 (`PRO_CPU`) `Priority2` `InterruptExecutor`** (`HP_EXECUTOR`) and spawns `input_task` (PCNT encoder + buttons + hang-proof 3 s deep-sleep) and `rf_task` (CC1101 + RMT CH6).
     5. Spawns **Core 0 Thread-Mode** cooperative tasks: `power_gauge_task` (or `soc_temp_task`), `rgb_led_task`, `ir_task`, `nfc_task`, `wifi_task`, `ble_task`, `usb_hid_task`, `audio_task`, `ext_task` (nRF24, GPS, Grove sensors, TWAI0 CAN), `cli_task`.
     6. Stages `Core1Tasks` (`display`, 16-byte aligned `strip_buf`, `dash_state`, `sdcard`, `script_vm`) into `CORE1_HANDOFF`, initializes `APP_CORE_STACK` (`8 KiB` in `.bss`, 16-byte aligned), and boots **Core 1 (`APP_CPU`)** via `CpuControl::start_app_core` (with automatic Core 0 fallback on failure), running `ui_task`, `storage_task` (adaptive `20 -> 16 MHz` SD mount + WiGLE CSV logger), and `script_task` on `APP_CORE_EXECUTOR`.
4. **Coordinated Shutdown & Deep Sleep:**
   - `ui_task` (Core 1) handles `InputEvent::DeepSleepRequested`: bumps `SCRIPT_CANCEL_EPOCH` and waits for `!SCRIPT_RUNNING`; stops RF, NFC, and Ext tasks; sets `SD_QUIESCING`, drains `WEBUI_SD_RPC_GATE` / `MSC_SD_RPC_GATE`, and awaits `STORAGE_SLEEP_DONE` (which also flushes any active WiGLE wardriving CSV buffer); stops `input_task` (`INPUT_STOP` -> `INPUT_STOPPED`); turns off RGB ring; sleeps ST7789; signals `SLEEP_READY`; and parks in `pending()`.
   - `main` (Core 0) wakes on `SLEEP_READY`, waits `20 ms` so Core 1 finishes returning `ui_task` to `Pending` and enters WFI with zero spinlocks held, drops `app_core_guard` (`APP_CORE_RUNNING = false`), cuts `GPIO15` power hold, waits for Back button release, and enters RTC deep sleep (`EXT0` wakeup on `GPIO6` LOW).

---

## 4. Board Abstraction Layer (`src/boards/`)

Defines hardware contracts (`DisplaySpec`, `AudioDisplayMuxContract`, `BoardResourceContract`), the shared ST7789 strip-DMA display driver, and board-specific initialization including PCNT Unit 0 quadrature setup, `TWAI0` CAN peripheral plumbing, and I2C0 hardware noise filtering + idle SCL pulse recovery.

| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/boards/api.rs` | 131 | 10 | 0 | `BoardInfo` (L4), `BoardCapabilities` (L11), `BUILD` (L30), `DisplaySpec` (L49), `strip_buffer_bytes` (L61), `SpiFrequencyProfile` (L66), `SdSpiProfile` (L71), `AudioDisplayMuxContract` (L76), `NoopAudioDisplayMux` (L92), `BoardResourceContract` (L120) |
| `src/boards/common/display.rs` | 377 | 23 | 0 | `SWRESET` (L40), `SLPIN` (L41), `SLPOUT` (L42), `NORON` (L43), `INVON` (L44), `DISPON` (L45), `CASET` (L46), `RASET` (L47), `RAMWR` (L48), `MADCTL` (L49), `COLMOD` (L50), `DisplayDevice` (L54), `St7789` (L64), `new` (L76), `set_rotation` (L89), `set_brightness` (L102), *+7 more* |
| `src/boards/minimal_esp32s3/mod.rs` | 330 | 36 | 0 | `BOARD_NAME` (L6), `BOARD_INFO` (L7), `BOARD_CAPABILITIES` (L11), `SCREEN_WIDTH` (L13), `SCREEN_HEIGHT` (L14), `STRIP_HEIGHT` (L15), `DISPLAY_X_OFFSET` (L16), `DISPLAY_Y_OFFSET` (L17), `SPI_FREQ_DISPLAY_KHZ` (L18), `DisplayDevice` (L65), `DisplayDriver` (L66), `LedTxChannel` (L67), `IrRxChannel` (L68), `Cc1101RxChannel` (L69), `IrTxPin` (L70), `IrRxPin` (L71), *+20 more* |
| `src/boards/mod.rs` | 55 | 3 | 0 | `api` (L1), `t_embed_cc1101` (L13), `minimal_esp32s3` (L19) |
| `src/boards/t_embed_cc1101/mod.rs` | 936 | 68 | 0 | `BOARD_NAME` (L6), `BOARD_INFO` (L7), `BOARD_CAPABILITIES` (L12), `SCREEN_WIDTH` (L15), `SCREEN_HEIGHT` (L17), `STRIP_HEIGHT` (L19), `DISPLAY_X_OFFSET` (L21), `DISPLAY_Y_OFFSET` (L23), `LED_COUNT` (L26), `BATTERY_DESIGN_CAPACITY_MAH` (L28), `PN532_I2C_ADDR` (L31), `BQ25896_I2C_ADDR` (L33), `BQ27220_I2C_ADDR` (L35), `SPI_DMA_BUF_SIZE` (L38), `SPI_FREQ_DISPLAY_KHZ` (L40), `SPI_FREQ_SD_INIT_KHZ` (L42), *+52 more* |
| `src/boards/t_embed_cc1101/xtensa_impl/led.rs` | 139 | 9 | 0 | `Ws2812Ring` (L57), `new` (L64), `release_channel` (L74), `reattach` (L81), `set_brightness` (L98), `set_status` (L103), `set_rgb` (L108), `set_color` (L113), `write_all` (L117) |

---

## 5. Hardware Abstraction Layer (`src/hal/`)

Provides cross-core `CriticalSectionRawMutex` shared bus gates (`SPI_TRANSACTION_GATE`, `SPI_BUS`, `I2C_BUS`), GP-SPI2 input timing compensation (`apply_spi2_din_timing`, `set_spi_freq_khz`), ESP32-S3 PIE 128-bit SIMD accelerated RGB565 `StripCanvas` (`fill_rgb565_slice` using `ee.movi.32.q` + `ee.vst.128.ip`), `PcntDetentTracker` & `QuadratureDecoder`, BQ25896/BQ27220 battery telemetry, and WS2812 LED types.

| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/hal/board.rs` | 4 | 0 | 0 | *(none)* |
| `src/hal/bus.rs` | 195 | 14 | 0 | `RecoverableI2cError` (L24), `RecoverableI2c` (L38), `new` (L44), `SharedSpiBus` (L101), `SharedSpiDevice` (L102), `SharedI2cBus` (L105), `SharedI2cDevice` (L106), `SPI_BUS` (L108), `SPI_TRANSACTION_GATE` (L110), `I2C_BUS` (L111), `RfBand` (L114), `init_spi_freq_cache` (L162), `set_spi_freq_khz` (L169), `default_i2c_config` (L186) |
| `src/hal/display.rs` | 416 | 18 | 3 | `ScreenRotation` (L15), `degrees` (L21), `from_degrees` (L28), `next` (L36), `label` (L43), `DisplayBrightness` (L52), `pct` (L61), `label` (L71), `next` (L81), `from_pct` (L91), `gamma_duty_8bit` (L102), `fill_rgb565_slice` (L194), `StripCanvas` (L224), `new` (L230), `begin_strip` (L234), `y` (L240), *+2 more* |
| `src/hal/input.rs` | 476 | 20 | 7 | `InputEvent` (L13), `NavigationDirection` (L32), `BoardInput` (L40), `RotaryBoardInput` (L47), `new` (L53), `RapidPressTracker` (L84), `new` (L93), `record_press` (L104), `reset` (L114), `count` (L118), `QuadratureDecoder` (L124), `new` (L134), `is_sel_locked` (L147), `update` (L153), `PcntDetentTracker` (L208), `DEFAULT_COUNTS_PER_DETENT` (L224), *+4 more* |
| `src/hal/led.rs` | 285 | 16 | 1 | `LedStatus` (L3), `base_color` (L13), `LedColor` (L41), `label` (L52), `base_color` (L63), `next` (L90), `from_label` (L101), `LedBrightness` (L121), `pct` (L131), `label` (L143), `next` (L154), `from_pct` (L165), `gamma_scale` (L179), `Rgb` (L192), `scaled` (L200), `scaled_brightness` (L209) |
| `src/hal/mod.rs` | 9 | 6 | 0 | `board` (L2), `bus` (L4), `display` (L5), `input` (L6), `led` (L7), `power` (L9) |
| `src/hal/power.rs` | 273 | 9 | 0 | `ChargeState` (L6), `BatteryTelemetry` (L14), `BatteryMonitor` (L21), `new` (L26), `i2c_bus` (L30), `init` (L36), `set_otg_boost` (L60), `enter_ship_mode` (L73), `read_telemetry` (L77) |

---

## 6. Core Runtime & IPC (`src/core/` via `crate::sys`)

Houses all cross-core Embassy channels, signals, mutexes, lock-free telemetry (`APP_CORE_RUNNING`, `MAIN_MENU_SD_KHZ`, `SOC_TEMP_C_X10`), monotonic tagged SD RPC (`MSC_SD_REQ`/`WEBUI_SD_REQ`), pure host-testable bus/hardware math (`bus_logic.rs`: TSENS conversion, I2C filter/escalation, RMT filter ticks & disjoint block checks, SPI2 DIN timing & adaptive `24->20->16` / `20->16 MHz` SD fallback ladders, dual-core affinity), `.bss` zero-stack staging slots & 16-byte aligned `AlignedBytes` (`staging.rs`), Flash `UsbConfig` + `LPWR::store7()` (`usb_config.rs`), and RTC deep sleep (`power_ctl.rs`).

| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/core/bus.rs` | 911 | 115 | 0 | `LedCommand` (L33), `RfCommand` (L44), `RfTelemetry` (L69), `IrCommand` (L87), `IrTelemetry` (L98), `NfcCommand` (L104), `WifiCommand` (L117), `WebUiSdRequest` (L150), `WebUiSdResponse` (L183), `TaggedWebUiSdRequest` (L192), `TaggedWebUiSdResponse` (L198), `DeviceTelemetrySnapshot` (L203), `new` (L214), `BleCommand` (L228), `UsbCommand` (L239), `MscSdRequest` (L253), *+99 more* |
| `src/core/bus_logic.rs` | 809 | 49 | 13 | `bus_timeout_backoff_ms` (L5), `i2c_recovery_backoff_ticks` (L18), `match_rpc_response` (L32), `sd_rpc_allowed` (L44), `RmtBorrowState` (L50), `begin_request` (L58), `try_grant` (L63), `cancel_or_timeout` (L74), `release` (L81), `AudioDisplayMuxState` (L89), `new` (L96), `begin_speaker` (L103), `end_speaker` (L107), `can_render_display` (L112), `consume_display_reinit` (L116), `next_idle_stage` (L124), *+33 more* |
| `src/core/mod.rs` | 8 | 5 | 0 | `bus` (L2), `bus_logic` (L3), `power_ctl` (L5), `staging` (L7), `usb_config` (L8) |
| `src/core/power_ctl.rs` | 34 | 2 | 0 | `power_cut_immediate` (L13), `enter_deep_sleep_rtc` (L28) |
| `src/core/staging.rs` | 352 | 56 | 0 | `DISPLAY_STRIP_BUF_BYTES` (L44), `StagingSlot` (L54), `StagingGuard` (L59), `new` (L84), `lock` (L91), `AlignedBytes` (L102), `init_zeroed_aligned_array` (L106), `init_zeroed_array` (L120), `init_zeroed_blocks` (L132), `NfcStagingSlot` (L146), `NfcStagingGuard` (L151), `as_ref` (L156), `as_mut` (L164), `is_none` (L172), `reset_in_place` (L176), `new` (L193), *+40 more* |
| `src/core/usb_config.rs` | 312 | 17 | 5 | `USB_CONFIG_MAGIC` (L7), `USB_CONFIG_VERSION` (L8), `USB_CONFIG_BYTES` (L9), `SKIP_MSC_ONCE_MAGIC` (L10), `should_enter_dedicated_msc` (L17), `take_skip_msc_once_from_reg` (L22), `UsbConfig` (L32), `new` (L47), `to_bytes` (L64), `from_bytes` (L85), `set_skip_msc_once` (L124), `clear_skip_msc_once` (L133), `take_skip_msc_once_with_raw` (L142), `soft_disconnect_usb_otg` (L157), `restore_usb_serial_jtag_phy` (L166), `load_from_flash` (L183), *+1 more* |

---

## 7. Storage Engine (`src/storage/`)

Implements the pure-async continuous-CS GDMA SD SPI driver (`sd_spi.rs`), host-tested FAT32 dirty-bit cleaner (`fat32_clean.rs`), Flipper-compatible `.sub`/`.ir`/`.nfc`/`.cfg` parser & serializer (`flipper_fs.rs`), and bounded LFN directory browser (`sd_browser.rs`).

| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/storage/fat32_clean.rs` | 359 | 11 | 3 | `FAT32_CLEAN_SHUTDOWN_BIT` (L7), `Fat32Layout` (L10), `fat1_lba` (L18), `fat2_lba` (L22), `Fat32CleanReport` (L32), `Fat32CleanError` (L42), `RawSectorIo` (L50), `has_boot_signature` (L55), `find_fat32_partition_lba` (L60), `parse_fat32_bpb` (L94), `clear_fat32_dirty_bit` (L133) |
| `src/storage/flipper_fs.rs` | 3209 | 121 | 15 | `SdSpiError` (L42), `StorageError` (L44), `sd_step_budget_expired` (L48), `SdStepBudgetGuard` (L62), `begin_sd_step_budget` (L72), `AsyncSpiBridgeError` (L91), `AsyncSpiBridge` (L107), `BoundedSdDelay` (L134), `DummyTimeSource` (L166), `SubGhzRawFile` (L183), `is_truncated` (L199), `IrSignalFile` (L205), `format_capture_filename` (L215), `format_sub_raw_header` (L221), `format_sub_raw_chunk` (L231), `format_sub_decoded` (L241), *+105 more* |
| `src/storage/mod.rs` | 4 | 4 | 0 | `fat32_clean` (L1), `flipper_fs` (L2), `sd_browser` (L3), `sd_spi` (L4) |
| `src/storage/sd_browser.rs` | 746 | 38 | 6 | `MAX_PAGE_ENTRIES` (L5), `MAX_LFN_LEN` (L6), `EtherFolder` (L9), `dir_name` (L19), `full_path` (L29), `default_ext` (L39), `DirEntry` (L51), `new` (L62), `new_with_lfn` (L66), `display_name` (L92), `truncate_lfn_into` (L102), `format_lfn_display` (L117), `is_valid_lfn_name` (L162), `derive_short_83_name` (L178), `is_valid_fat_char` (L252), `is_valid_dir_name` (L257), *+22 more* |
| `src/storage/sd_spi.rs` | 1110 | 20 | 3 | `SD_BLOCK_SIZE` (L13), `SdSpiError` (L19), `AsyncSdTransport` (L31), `parse_csd_block_count` (L51), `SdSpiCore` (L78), `new` (L83), `is_sdhc` (L88), `deselect` (L102), `init_and_query_blocks` (L284), `read_blocks` (L390), `write_blocks` (L441), `EspSdCard` (L591), `new` (L600), `set_data_khz` (L610), `data_khz` (L614), `spi_bus` (L618), *+4 more* |

---

## 8. Feature Modules — USB, RF, nRF24 & NFC (`src/modules/`)

### 8.1 USB (`src/modules/usb/`)
| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/usb/ducky.rs` | 954 | 62 | 6 | `HidKeyboardReport` (L5), `RELEASE_REPORT` (L7), `REPORT_ID_KEYBOARD` (L9), `REPORT_ID_MOUSE` (L10), `REPORT_ID_CONSUMER` (L11), `MOUSE_BTN_LEFT` (L13), `MOUSE_BTN_RIGHT` (L14), `MOUSE_BTN_MIDDLE` (L15), `CONSUMER_NEXT_TRACK` (L17), `CONSUMER_PREV_TRACK` (L18), `CONSUMER_PLAY_PAUSE` (L19), `CONSUMER_MUTE` (L20), `CONSUMER_VOL_UP` (L21), `CONSUMER_VOL_DOWN` (L22), `HidMouseReport` (L25), `RELEASE` (L33), *+46 more* |
| `src/modules/usb/hid.rs` | 115 | 4 | 0 | `UsbCompositeDevice` (L23), `UsbMscOnlyDevice` (L30), `init_usb_composite` (L35), `init_usb_msc_only` (L84) |
| `src/modules/usb/keymap.rs` | 357 | 11 | 1 | `MOD_LSHIFT` (L9), `MOD_RALT` (L10), `KEY_ENTER` (L12), `KEY_TAB` (L13), `KEY_SPACE` (L14), `KEY_ISO_NONUS_BSLASH` (L16), `KeyStroke` (L19), `new` (L25), `KeySequence` (L32), `char_to_hid` (L49), `ascii_to_hid_us` (L59) |
| `src/modules/usb/mod.rs` | 6 | 4 | 0 | `ducky` (L1), `hid` (L3), `keymap` (L4), `msc` (L6) |
| `src/modules/usb/msc.rs` | 1483 | 60 | 6 | `USB_CLASS_MSC` (L9), `USB_SUBCLASS_SCSI` (L10), `USB_PROTOCOL_BOT` (L11), `MSC_REQ_GET_MAX_LUN` (L13), `MSC_REQ_BOMSR` (L14), `CBW_SIGNATURE` (L16), `CSW_SIGNATURE` (L17), `CBW_LEN` (L18), `CSW_LEN` (L19), `CSW_STATUS_PASSED` (L21), `CSW_STATUS_FAILED` (L22), `SCSI_TEST_UNIT_READY` (L24), `SCSI_REQUEST_SENSE` (L25), `SCSI_INQUIRY` (L26), `SCSI_MODE_SENSE_6` (L27), `SCSI_START_STOP_UNIT` (L28), *+44 more* |

### 8.2 Sub-GHz RF (`src/modules/rf/`)
| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/rf/cc1101.rs` | 651 | 74 | 3 | `RfBand` (L11), `ISM_SCAN_FREQS_MHZ` (L28), `PEAK_RSSI_THRESHOLD_DBM` (L39), `analyzer_bar_for_freq` (L44), `band_for_freq` (L62), `compute_freq_regs` (L74), `sw_pins_for_band` (L83), `vco_cal_for_freq` (L92), `fast_tune_freq_burst` (L105), `reg` (L112), `IOCFG0` (L113), `PKTCTRL1` (L114), `PKTCTRL0` (L115), `FSCTRL1` (L116), `FSCTRL0` (L117), `FREQ2` (L118), *+58 more* |
| `src/modules/rf/mod.rs` | 5 | 4 | 0 | `cc1101` (L1), `protocols` (L2), `rmt_subghz` (L4), `waterfall` (L5) |
| `src/modules/rf/protocols.rs` | 1331 | 14 | 9 | `MAX_PULSE_TIMINGS` (L3), `SubGhzProtocol` (L6), `flipper_name` (L22), `from_flipper_name` (L39), `somfy_cmd_name` (L58), `DecodedSubGhz` (L74), `fixed` (L90), `keeloq` (L103), `somfy_telis` (L127), `keeloq_hop` (L165), `keeloq_vlow` (L169), `keeloq_repeat` (L173), `encode_ook` (L191), `decode_ook` (L394) |
| `src/modules/rf/rmt_subghz.rs` | 331 | 14 | 3 | `SUBGHZ_HW_FILTER_TICKS` (L21), `pack_pulse_code` (L29), `push_pulse_raw` (L35), `decode_rmt_frames` (L50), `encode_rmt_frames` (L70), `RmtSubGhz` (L108), `new` (L123), `new` (L130), `release_rx` (L140), `reattach_rx` (L156), `reset_rx` (L169), `capture_pulses` (L175), `transmit_with_ch0` (L192), `transmit_dedicated` (L240) |
| `src/modules/rf/waterfall.rs` | 277 | 16 | 2 | `WATERFALL_BINS` (L16), `WATERFALL_ROWS` (L17), `WATERFALL_BUF_BYTES` (L18), `WaterfallBand` (L21), `freq_for_bin` (L28), `WATERFALL_BANDS` (L35), `rssi_to_rgb565_components` (L60), `rssi_to_rgb565` (L92), `PsramWaterfall` (L99), `try_new` (L119), `clear_for_band` (L142), `push_row` (L155), `row_at_age` (L194), `WATERFALL_STATE` (L217), `open_waterfall` (L221), `close_waterfall` (L235) |

### 8.3 nRF24L01+ (`src/modules/nrf24/`)
| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/nrf24/driver.rs` | 548 | 55 | 3 | `CMD_R_REGISTER` (L12), `CMD_W_REGISTER` (L13), `CMD_R_RX_PAYLOAD` (L15), `CMD_FLUSH_RX` (L17), `CMD_NOP` (L19), `REG_CONFIG` (L22), `REG_EN_AA` (L23), `REG_EN_RXADDR` (L24), `REG_SETUP_AW` (L25), `REG_SETUP_RETR` (L27), `REG_RF_CH` (L28), `REG_RF_SETUP` (L29), `REG_STATUS` (L30), `REG_RPD` (L31), `REG_RX_ADDR_P0` (L32), `REG_RX_PW_P0` (L33), *+39 more* |
| `src/modules/nrf24/mod.rs` | 1 | 1 | 0 | `driver` (L1) |

### 8.4 NFC / PN532 & NDEF (`src/modules/nfc/`)
| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/nfc/emv.rs` | 394 | 11 | 2 | `SELECT_PPSE_APDU` (L7), `build_select_aid_apdu` (L14), `build_gpo_apdu` (L27), `build_read_record_apdu` (L40), `EmvCardInfo` (L46), `empty` (L62), `has_any_data` (L77), `brand_name` (L83), `format_pan` (L105), `format_expiry` (L134), `parse_emv_tlv` (L200) |
| `src/modules/nfc/mod.rs` | 4 | 4 | 0 | `emv` (L1), `ndef` (L2), `pn532` (L3), `protocols` (L4) |
| `src/modules/nfc/ndef.rs` | 501 | 11 | 3 | `MAX_NDEF_WRITE_BYTES` (L6), `NDEF_URI_PREFIXES` (L9), `NdefError` (L49), `NdefRecordKind` (L59), `short_label` (L67), `NdefSummary` (L78), `parse_ndef_tlv` (L99), `parse_ndef_record` (L150), `parse_ndef_from_ntag_pages` (L276), `encode_ndef_uri` (L339), `encode_ndef_text` (L362) |
| `src/modules/nfc/pn532.rs` | 1380 | 34 | 5 | `Pn532Error` (L41), `from_frame` (L56), `Pn532TagOps` (L67), `dump_tag_into_with` (L86), `dump_srix_into_with` (L201), `write_srix_dump_with` (L239), `write_dump_with` (L259), `Pn532` (L322), `new` (L371), `i2c_bus` (L380), `irq_is_low` (L384), `reset` (L390), `get_firmware_version` (L397), `sam_configuration` (L420), `start_passive_target_detection` (L432), `wait_irq_low_or_tick` (L440), *+18 more* |
| `src/modules/nfc/protocols.rs` | 649 | 48 | 4 | `DEFAULT_MIFARE_KEYS` (L5), `PN532_PREAMBLE` (L23), `PN532_STARTCODE1` (L24), `PN532_STARTCODE2` (L25), `PN532_POSTAMBLE` (L26), `PN532_HOSTTOPN532` (L27), `PN532_PN532TOHOST` (L28), `PN532_I2C_READY` (L29), `PN532_ACK_FRAME` (L31), `CMD_GETFIRMWAREVERSION` (L33), `CMD_SAMCONFIGURATION` (L35), `CMD_POWERDOWN` (L37), `CMD_INDATAEXCHANGE` (L39), `CMD_INCOMMUNICATETHRU` (L41), `CMD_INLISTPASSIVETARGET` (L42), `CMD_TGINITASTARGET` (L44), *+32 more* |

---

## 9. Feature Modules — IR, Wi-Fi & BLE (`src/modules/`)

### 9.1 Infrared (`src/modules/ir/`)
| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/ir/mod.rs` | 5 | 4 | 0 | `protocols` (L1), `rmt_ir` (L3), `types` (L4), `universal` (L5) |
| `src/modules/ir/protocols.rs` | 720 | 8 | 1 | `IrProtocol` (L4), `carrier_hz` (L19), `flipper_name` (L28), `from_flipper_name` (L43), `IrFrame` (L61), `TVBGONE_CODES` (L79), `encode_ir` (L201), `decode_ir` (L336) |
| `src/modules/ir/rmt_ir.rs` | 351 | 9 | 3 | `IR_HW_FILTER_TICKS` (L21), `push_active_low_pulse` (L29), `IrTransceiver` (L45), `new` (L71), `set_pin_mode` (L100), `reset_rx` (L109), `transmit_raw_with_ch0` (L164), `capture_raw` (L257), `decode` (L282) |
| `src/modules/ir/types.rs` | 48 | 6 | 0 | `IrPinMode` (L3), `label` (L10), `short_pins` (L18), `from_label` (L26), `next` (L39), `MAX_IR_TIMINGS` (L48) |
| `src/modules/ir/universal.rs` | 243 | 12 | 1 | `IrUniversalCategory` (L9), `ALL` (L18), `label` (L20), `short_label` (L29), `next` (L38), `prev` (L48), `codes` (L57), `IrUniversalCode` (L68), `UNIVERSAL_TV_CODES` (L94), `UNIVERSAL_AC_CODES` (L134), `UNIVERSAL_PROJECTOR_CODES` (L163), `UNIVERSAL_AUDIO_CODES` (L187) |

### 9.2 Wi-Fi (`src/modules/wifi/`)
| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/wifi/attacks.rs` | 330 | 14 | 2 | `DEAUTH_FRAME_LEN` (L15), `DEAUTH_REASON_UNSPECIFIED` (L16), `BEACON_FRAME_MAX_LEN` (L17), `BROADCAST_MAC` (L18), `BEACON_CHANNELS` (L19), `BeaconSpamMode` (L64), `ApTarget` (L73), `build_deauth_frame` (L98), `send_deauth_targeted` (L137), `send_deauth_broadcast` (L149), `send_deauth_cycle` (L162), `random_local_bssid` (L176), `build_beacon_frame` (L185), `run_beacon_spam` (L231) |
| `src/modules/wifi/dhcp.rs` | 303 | 2 | 0 | `ACTIVE_DHCP_LEASES` (L42), `run_dhcp_server` (L257) |
| `src/modules/wifi/dns.rs` | 264 | 2 | 3 | `build_dns_response` (L12), `run_dns_server` (L118) |
| `src/modules/wifi/mod.rs` | 17 | 12 | 0 | `attacks` (L1), `dns` (L2), `dhcp` (L4), `net` (L6), `monitor` (L7), `pcap` (L8), `probe` (L9), `raw_tx` (L11), `scan` (L12), `sniffer` (L14), `webui` (L16), `portal` (L17) |
| `src/modules/wifi/monitor.rs` | 244 | 14 | 3 | `WIFI_MONITOR_CHANNELS` (L8), `DEAUTH_ALERT_THRESHOLD_PER_SEC` (L11), `is_deauth_or_disassoc` (L16), `WifiMonitorSnapshot` (L28), `new` (L39), `reset` (L51), `record_dwell` (L57), `update_deauth_rate` (L77), `busiest_channel` (L90), `bar_height` (L103), `set_active` (L127), `is_active` (L141), `on_rx_frame` (L148), `take_dwell_counts` (L162) |
| `src/modules/wifi/net.rs` | 130 | 8 | 0 | `NET_SOCKET_COUNT` (L21), `AP_IP` (L24), `WIFI_NET_RESOURCES` (L27), `WifiMode` (L32), `WifiNetSession` (L43), `start_ap` (L52), `start_sta` (L92), `stop` (L126) |
| `src/modules/wifi/pcap.rs` | 898 | 34 | 4 | `RING_SLOTS` (L41), `FALLBACK_RING_SLOTS` (L43), `SLOT_BYTES` (L44), `FLUSH_THRESHOLD_SLOTS` (L46), `PCAP_DIR` (L50), `PCAP_MAGIC` (L51), `PCAP_VERSION_MAJOR` (L52), `PCAP_VERSION_MINOR` (L53), `PCAP_SNAPLEN` (L54), `LINKTYPE_IEEE802_11` (L55), `GLOBAL_HDR_LEN` (L56), `REC_HDR_LEN` (L57), `SD_CHUNK_BYTES` (L58), `CaptureKind` (L62), `PcapStats` (L69), `flush_threshold_for_capacity` (L95), *+18 more* |
| `src/modules/wifi/portal.rs` | 396 | 7 | 5 | `PORTAL_CAPTURED_COUNT` (L8), `parse_portal_http_header` (L15), `portal_parse_content_length` (L28), `is_captive_probe` (L40), `parse_portal_creds` (L56), `format_cred_line` (L131), `run_portal_server` (L150) |
| `src/modules/wifi/probe.rs` | 280 | 15 | 3 | `PROBE_TABLE_CAPACITY` (L9), `is_active` (L13), `set_active` (L17), `ProbeRequestHit` (L22), `parse_probe_request` (L32), `ProbeRecord` (L77), `empty` (L85), `ProbeTable` (L97), `new` (L111), `clear` (L120), `len` (L129), `is_empty` (L134), `as_slice` (L138), `upsert` (L144), `format_probe_line` (L168) |
| `src/modules/wifi/raw_tx.rs` | 109 | 7 | 0 | `MIN_RAW_80211_LEN` (L13), `MAX_RAW_80211_LEN` (L14), `RawTxInterface` (L19), `RawTxError` (L27), `set_channel` (L49), `send_raw_80211` (L68), `send_raw_80211_sniffer` (L99) |
| `src/modules/wifi/scan.rs` | 341 | 12 | 2 | `WIFI_PRIORITY_CHANNELS` (L4), `WIFI_ALL_CHANNELS` (L6), `WifiAuthMode` (L28), `as_str` (L38), `WifiApRecord` (L51), `parse_mgmt_frame` (L61), `WifiApTable` (L167), `new` (L178), `clear` (L182), `as_slice` (L186), `upsert` (L190), `sort_by_rssi` (L217) |
| `src/modules/wifi/sniffer.rs` | 124 | 9 | 0 | `WIFI_SNIFFER_QUEUE` (L19), `WIFI_PROBE_QUEUE` (L20), `WifiScanner` (L49), `start` (L56), `start_tx_only` (L77), `dwell_channel` (L93), `dwell_channel_ms` (L98), `send_raw` (L106), `stop` (L115) |
| `src/modules/wifi/webui.rs` | 908 | 10 | 0 | `WEBUI_CHANNEL` (L42), `WEBUI_PORT` (L43), `init_auth_token` (L54), `init_default_ap_config` (L59), `format_auth_token` (L72), `get_ap_config` (L111), `set_ap_config` (L118), `load_ap_config_from_sd` (L125), `save_ap_config_to_sd` (L156), `run_webui_server` (L756) |

### 9.3 Bluetooth Low Energy (`src/modules/ble/`)
| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/ble/advert.rs` | 733 | 66 | 4 | `MAX_BLE_ADV_LEN` (L3), `AD_TYPE_FLAGS` (L5), `AD_TYPE_INCOMPLETE_UUID16` (L6), `AD_TYPE_COMPLETE_UUID16` (L7), `AD_TYPE_SHORT_NAME` (L8), `AD_TYPE_COMPLETE_NAME` (L9), `AD_TYPE_TX_POWER` (L10), `AD_TYPE_SERVICE_DATA_16` (L12), `AD_TYPE_MANUFACTURER_DATA` (L13), `ADV_FLAGS_LE_GENERAL_NO_BREDR` (L15), `COMPANY_ID_MICROSOFT` (L16), `COMPANY_ID_APPLE` (L17), `COMPANY_ID_SAMSUNG` (L18), `UUID16_FASTPAIR` (L19), `APPLE_PROXIMITY_DEVICES` (L22), `APPLE_NEARBY_ACTIONS` (L29), *+50 more* |
| `src/modules/ble/hci.rs` | 226 | 9 | 0 | `BleRadio` (L15), `new` (L23), `init_controller` (L32), `set_random_address` (L48), `start_scan` (L53), `stop_scan` (L64), `start_advertising` (L69), `stop_advertising` (L88), `poll_adv_reports` (L94) |
| `src/modules/ble/mod.rs` | 3 | 2 | 0 | `advert` (L1), `hci` (L3) |

---

## 10. Feature Modules — Audio, Ext/GPS/Wardriving/CAN, Script VM & CLI (`src/modules/`)

| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/modules/mod.rs` | 26 | 11 | 0 | `audio` (L1), `ble` (L2), `cli` (L3), `ext` (L4), `ir` (L5), `nfc` (L6), `nrf24` (L7), `rf` (L8), `script` (L9), `usb` (L10), `wifi` (L11) |
| `src/modules/cli.rs` | 197 | 6 | 4 | `CLI_HELP_TEXT` (L1), `CliCommand` (L15), `parse_cli_line` (L28), `LineBuffer` (L82), `new` (L88), `push_byte` (L95) |
| `src/modules/audio/mod.rs` | 5 | 4 | 0 | `fft` (L2), `mic` (L3), `rtttl` (L4), `wav` (L5) |
| `src/modules/audio/fft.rs` | 294 | 9 | 3 | `FFT_SIZE` (L5), `SPECTRUM_BARS` (L7), `fft_radix2_64` (L45), `AudioSpectrumSnapshot` (L108), `new` (L116), `reset` (L125), `process_pcm_frame` (L133), `bar_height` (L209), `peak_height` (L218) |
| `src/modules/audio/mic.rs` | 114 | 7 | 1 | `MIC_PCM_RATE_HZ` (L5), `PDM_DECIMATION_BITS` (L7), `PDM_BYTES_PER_SAMPLE` (L8), `PdmDecimator` (L12), `new` (L19), `decimate` (L29), `compute_vu_pct` (L72) |
| `src/modules/audio/rtttl.rs` | 366 | 9 | 2 | `BUILTIN_RTTTLS` (L4), `RtttlHeader` (L25), `RtttlNote` (L34), `RtttlIter` (L58), `parse` (L64), `WaveShape` (L213), `ToneSynth` (L219), `new` (L226), `render_stereo` (L236) |
| `src/modules/audio/wav.rs` | 203 | 5 | 2 | `WavHeader` (L4), `bytes_per_frame` (L13), `parse_wav_header` (L20), `build_wav_header` (L84), `pcm_chunk_to_i2s_stereo` (L113) |
| `src/modules/ext/mod.rs` | 5 | 5 | 0 | `can` (L1), `gps` (L2), `i2c_scan` (L3), `sensors` (L4), `wigle` (L5) |
| `src/modules/ext/can.rs` | 361 | 19 | 3 | `CAN_TABLE_CAPACITY` (L8), `CanBitrate` (L11), `label` (L19), `bps` (L29), `next` (L38), `CanBusMode` (L49), `label` (L57), `toggle` (L64), `CanFrameRecord` (L73), `empty` (L83), `decode_twai_rx_buffer` (L97), `CanFrameTable` (L135), `new` (L145), `clear` (L156), `len` (L165), `is_empty` (L170), *+3 more* |
| `src/modules/ext/gps.rs` | 257 | 12 | 1 | `GpsBaud` (L8), `bps` (L15), `label` (L23), `next` (L31), `GpsFix` (L41), `empty` (L55), `verify_nmea_checksum` (L72), `parse_nmea_line` (L116), `GPX_HEADER` (L180), `GPX_FOOTER` (L182), `format_gpx_trkpt` (L185), `format_gps_tag_comment` (L206) |
| `src/modules/ext/i2c_scan.rs` | 156 | 10 | 3 | `I2C_SCAN_MIN_ADDR` (L6), `I2C_SCAN_MAX_ADDR` (L7), `I2C_SCAN_MAX_DEVICES` (L8), `known_i2c_chip_name` (L11), `I2cScanResult` (L30), `new` (L44), `reset` (L53), `push_addr` (L60), `as_slice` (L88), `format_entry` (L95) |
| `src/modules/ext/sensors.rs` | 344 | 17 | 2 | `BMP_BME_ADDR_LO` (L7), `BMP_BME_ADDR_HI` (L8), `BH1750_ADDR_LO` (L9), `BH1750_ADDR_HI` (L10), `INA219_ADDR` (L11), `CHIP_ID_BMP280` (L13), `CHIP_ID_BME280` (L14), `Bme280Calib` (L18), `from_raw` (L41), `compensate_temp` (L75), `compensate_press_pa` (L85), `compensate_hum_x100` (L104), `bh1750_raw_to_lux_x10` (L125), `ina219_bus_mv` (L130), `ina219_shunt_ma_0r1` (L135), `ExtSensorSnapshot` (L140), *+1 more* |
| `src/modules/ext/wigle.rs` | 351 | 17 | 4 | `WIGLE_HEADER_LINE1` (L13), `WIGLE_HEADER_LINE2` (L15), `WIGLE_HEADER` (L16), `WIGLE_SEEN_CAPACITY` (L19), `wigle_auth_mode_str` (L23), `format_wigle_filename` (L35), `format_wigle_timestamp` (L51), `format_wigle_wifi_row` (L122), `format_wigle_ble_row` (L148), `WigleSeenSet` (L170), `new` (L176), `clear` (L183), `len` (L188), `is_empty` (L193), `is_full` (L198), `contains` (L202), *+1 more* |
| `src/modules/script/mod.rs` | 5 | 3 | 0 | `api` (L3), `lexer` (L4), `vm` (L5) |
| `src/modules/script/api.rs` | 261 | 23 | 0 | `MAX_SCRIPT_SOURCE_BYTES` (L7), `MAX_CONSOLE_LINES` (L8), `MAX_DRAW_OPS` (L9), `ScriptSourceBuf` (L12), `empty` (L19), `as_str` (L27), `set_from_str` (L31), `ScriptVal` (L44), `as_bool` (L52), `as_i32` (L61), `to_str64` (L70), `ScriptInput` (L91), `as_str` (L100), `ScriptDrawOp` (L112), `ScriptCanvas` (L118), `empty` (L127), *+7 more* |
| `src/modules/script/lexer.rs` | 382 | 10 | 0 | `Cursor` (L6), `TokenKind` (L12), `Token` (L71), `Lexer` (L76), `new` (L83), `save` (L91), `restore` (L98), `line` (L103), `peek` (L107), `next_token` (L165) |
| `src/modules/script/vm.rs` | 1801 | 13 | 3 | `MAX_VARS` (L14), `MAX_FUNCS` (L15), `MAX_CALL_DEPTH` (L16), `MAX_ARGS` (L17), `DEFAULT_MAX_STEPS` (L18), `ScriptError` (L22), `format_short` (L35), `ScriptVm` (L108), `new` (L118), `set_max_steps` (L130), `reset` (L134), `get_var_for_test` (L143), `run` (L218) |

---

## 11. Async Embassy Tasks (`src/tasks/`)

Fourteen Embassy tasks partitioned across Core 0 (`Priority2` interrupt executor + Thread-Mode cooperative executor) and Core 1 (`APP_CPU` Thread-Mode executor).

| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/tasks/audio.rs` | 871 | 1 | 0 | `audio_task` (L91) |
| `src/tasks/ble.rs` | 238 | 1 | 0 | `ble_task` (L48) |
| `src/tasks/cli.rs` | 131 | 2 | 0 | `dispatch_cli_command` (L31), `cli_task` (L107) |
| `src/tasks/ext.rs` | 664 | 1 | 0 | `ext_task` (L620) |
| `src/tasks/input.rs` | 288 | 1 | 0 | `input_task` (L28) |
| `src/tasks/ir.rs` | 255 | 1 | 0 | `ir_task` (L172) |
| `src/tasks/mod.rs` | 27 | 14 | 0 | `audio` (L2), `ble` (L4), `cli` (L5), `ext` (L11), `input` (L12), `ir` (L14), `nfc` (L16), `rf` (L18), `script` (L19), `storage` (L21), `system` (L22), `ui` (L23), `usb` (L25), `wifi` (L27) |
| `src/tasks/nfc.rs` | 746 | 1 | 0 | `nfc_task` (L83) |
| `src/tasks/rf.rs` | 438 | 1 | 0 | `rf_task` (L34) |
| `src/tasks/script.rs` | 516 | 1 | 0 | `script_task` (L436) |
| `src/tasks/storage.rs` | 2420 | 1 | 0 | `storage_task` (L1203) |
| `src/tasks/system.rs` | 325 | 6 | 0 | `SocTempSensor` (L37), `new` (L42), `sample_c_x10` (L63), `soc_temp_task` (L112), `power_gauge_task` (L126), `rgb_led_task` (L252) |
| `src/tasks/ui.rs` | 2337 | 1 | 0 | `ui_task` (L1994) |
| `src/tasks/usb.rs` | 804 | 3 | 0 | `DEDICATED_MSC_SD_KHZ` (L68), `dedicated_usb_storage_task` (L193), `usb_hid_task` (L564) |
| `src/tasks/wifi.rs` | 690 | 1 | 0 | `wifi_task` (L34) |

---

## 12. User Interface & Modular Dashboard (`src/ui/`)

Responsive layout scaling (`layout.rs`), capability-filtered menu tree (`menu.rs`), on-screen QWERTY keyboard (`keyboard.rs` — including NDEF URL/Text entry), and the modular 8-file `src/ui/dashboard/` renderer and state machine (including `ActiveView::Wardriving`, `ActiveView::WifiMonitor`, `ActiveView::WifiProbeSniffer`, `ActiveView::AudioSpectrum`, `ActiveView::ExtI2cScan`, `ActiveView::ExtCan`, and NFC Inspector NDEF decoding).

| File | Lines | `pub` | Tests | Key `pub` Symbols (with Line Numbers) |
| --- | ---: | ---: | ---: | --- |
| `src/ui/dashboard/files.rs` | 614 | 13 | 0 | `set_dir_page` (L4), `set_file_preview` (L15), `selected_dir_entry` (L24), `navigate_selected_dir` (L28), `enter_file_browser` (L47), `available_file_actions` (L65), `open_file_actions` (L99), `open_file_actions_with_display` (L103), `open_file_viewer` (L121), `toggle_viewer_mode` (L132), `open_confirm_delete` (L138), `open_qwerty` (L146), `close_qwerty` (L162) |
| `src/ui/dashboard/mod.rs` | 873 | 24 | 0 | `visible_window_start` (L72), `format_battery_status` (L81), `waterfall_cell_rect` (L94), `ActiveView` (L110), `CustomTxMod` (L155), `label` (L161), `next` (L168), `profile` (L175), `CustomTxProtocol` (L184), `label` (L192), `next` (L201), `step_valid_cc1101_freq` (L213), `WifiOpMode` (L249), `ClipboardEntry` (L257), `FileActionItem` (L265), `label` (L279), *+8 more* |
| `src/ui/dashboard/navigation.rs` | 800 | 4 | 0 | `record_input` (L4), `move_selection` (L12), `select` (L172), `back` (L719) |
| `src/ui/dashboard/nfc_ir.rs` | 531 | 1 | 0 | `open_nfc_inspector` (L4) |
| `src/ui/dashboard/rf.rs` | 614 | 8 | 0 | `open_subghz_hex_qwerty` (L4), `open_subghz_label_qwerty` (L16), `waterfall_cursor_freq_mhz` (L27), `waterfall_cycle_band` (L32), `waterfall_jump_to_rx` (L41), `custom_tx_press_select` (L54), `custom_tx_hold_select` (L86), `build_custom_tx_frame` (L108) |
| `src/ui/dashboard/system.rs` | 1124 | 2 | 0 | `enter_ducky_view` (L4), `enter_script_runner` (L17) |
| `src/ui/dashboard/tests.rs` | 552 | 0 | 11 | *(none)* |
| `src/ui/dashboard/wifi_ble.rs` | 627 | 5 | 0 | `open_wifi_detail` (L4), `selected_wifi_ap` (L17), `open_wifi_attack` (L30), `clear_wifi_op` (L50), `open_ble_detail` (L59) |
| `src/ui/keyboard.rs` | 437 | 24 | 2 | `QWERTY_KEY_COUNT` (L16), `QWERTY_MAX_LEN` (L17), `KEY_SHIFT` (L19), `KEY_BKSP` (L20), `KEY_SYM` (L21), `KEY_SPACE` (L22), `KEY_OK` (L23), `KEY_CANCEL` (L24), `KeyboardPurpose` (L42), `title` (L66), `max_len` (L81), `default_shifted` (L96), `force_uppercase` (L103), `QwertyKey` (L109), `QwertyOutcome` (L120), `QwertyState` (L127), *+8 more* |
| `src/ui/layout.rs` | 310 | 28 | 2 | `DESIGN_WIDTH` (L6), `DESIGN_HEIGHT` (L7), `FontMetrics` (L10), `Region` (L16), `right` (L24), `bottom` (L28), `inset` (L32), `Layout` (L44), `new` (L54), `active` (L101), `height` (L122), `safe_bounds` (L126), `font` (L135), `header` (L139), `body` (L143), `footer` (L147), *+12 more* |
| `src/ui/menu.rs` | 557 | 15 | 2 | `MenuId` (L5), `title` (L21), `MenuAction` (L40), `OptionItem` (L119), `OptionList` (L126), `new` (L132), `push` (L139), `as_slice` (L148), `build_menu` (L153), `MenuNavigator` (L313), `new` (L321), `move_by` (L330), `selected_item` (L338), `enter_submenu` (L343), `pop` (L350) |
| `src/ui/mod.rs` | 4 | 4 | 0 | `dashboard` (L1), `keyboard` (L2), `layout` (L3), `menu` (L4) |

---

## 13. Data Flows, Dual-Core Concurrency & Hardware Arbitration

```mermaid
flowchart TB
    subgraph Core0["Core 0 (PRO_CPU — Radio, Real-Time Input & Peripherals)"]
        subgraph HP["Priority-2 InterruptExecutor (HP_EXECUTOR)"]
            INP["input_task
PCNT Unit0 4x Quadrature (10 us filter)
5x Reset & 3s Hang-Proof Sleep"]
            RF["rf_task
CC1101 SPI2 (4 MHz) + RMT CH6 RX (2 blk, 3.2 us filter)"]
        end
        subgraph TM0["Thread-Mode Executor (Core 0)"]
            SYS["power_gauge_task / soc_temp_task
TIMG0 WDT0 (10s), BQ25896/BQ27220, SENS TSENS"]
            LED["rgb_led_task
WS2812 Ring (RMT CH0, 4 blk borrowable)"]
            IR["ir_task
RMT CH4 RX (2 blk, 3.2 us filter) + CH0 TX borrow"]
            NFC["nfc_task
PN532 I2C0 (Poll/Dump/EMV/SRIX/WriteNdef)"]
            WIFI["wifi_task & ble_task
esp-wifi Coex, WebUI, Evil Portal, 256-slot PSRAM PCAP"]
            AUX["usb_hid_task / audio_task / ext_task (GPS, nRF24, TWAI0 CAN) / cli_task"]
        end
    end

    subgraph Core1["Core 1 (APP_CPU — APP_CORE_EXECUTOR, 8 KiB .bss Stack)"]
        UI["ui_task
ST7789 320x170 PIE 128-bit StripCanvas (40 MHz)
Modular Dashboard, Wardriving, CAN & Sleep Coordinator"]
        STO["storage_task
Adaptive 20->16 MHz SD, FAT32, WiGLE CSV Logger, SD RPC"]
        SCR["script_task
Zero-Heap .js/.bjs VM (SCRIPT_RUNNING guard)"]
    end

    subgraph Shared["Cross-Core Sync & Hardware Arbitration (CriticalSectionRawMutex)"]
        IPC["core/bus.rs & core/staging.rs
Channels, Signals, Tagged SD RPC, 16B-Aligned .bss Staging"]
        SPI["SPI2 Bus (SPI_TRANSACTION_GATE + SPI_BUS)
GP-SPI2 DIN Timing Comp (>=20 MHz)
40 MHz TFT | 24->20->16 MHz MSC | 20->16 MHz Main SD | 4 MHz CC1101/nRF24"]
        I2C["I2C0 Bus (I2C_BUS)
HW Noise Filter (7 APB ticks = 87.5 ns)
Idle 9-Pulse SCL Recovery -> Bit-Bang Rebuild"]
        MUX["Pin Muxes
GROVE_PINS_LOCK (GPIO43/44: GPS/nRF24/TWAI0/Alt IR) | AUDIO_DISPLAY_LOCK (GPIO40)"]
    end

    Core0 <--> IPC
    Core1 <--> IPC
    UI & STO & RF & AUX <--> SPI
    SYS & NFC & AUX <--> I2C
    IR & AUX & UI <--> MUX
```

### Key Hardware & Concurrency Invariants
- **Zero `NoopRawMutex`:** Every cross-task/cross-core primitive (`Channel`, `Mutex`, `Signal`, `BlockingMutex`) uses `CriticalSectionRawMutex` (ESP32-S3 hardware spinlock + interrupt mask).
- **Zero Heap Spill for Large Static Buffers + On-Demand PSRAM:** `DISPLAY_STRIP_BUF` (16-byte aligned 6.4 KiB), `MSC_BATCH_BUF` (8 KiB), `NfcDump` (~5.2 KiB), `APP_CORE_STACK` (8 KiB), `WardriveSession` (~2.1 KiB), `CAN_TABLE_STAGING` (~0.9 KiB), `CopyMoveScratch` (~15.1 KiB), and Wi-Fi DHCP/DNS/HTTP scratch (8.5 KiB) live in `.bss`; `PsramWaterfall` (6 KiB) and Wi-Fi `PcapRing` (256 slots ≈ 84 KiB, 16-slot DRAM fallback) are allocated dynamically in Octal PSRAM only while active.
- **ESP32-S3 PIE 128-bit SIMD (`TRM Ch. 1`):** `fill_rgb565_slice` enables `CPENABLE` bit 3 (`cop_ai`), broadcasts 2 pixels into `q0` via `ee.movi.32.q`, and writes 16 bytes (8 RGB565 pixels) per `ee.vst.128.ip` instruction across 16-byte aligned spans.
- **Disjoint RMT RAM Partitioning (compile-time asserted):** CH0 TX uses 4 blocks (`0..4`, borrowable by IR/RF TX from `rgb_led_task`), CH4 IR RX uses 2 blocks (`4..6`), and CH6 Sub-GHz RX uses 2 blocks (`6..8`). Both RX channels enable the 80 MHz APB hardware glitch filter (`255` ticks = `3.187 µs`).
- **GP-SPI2 Input Timing Compensation (`TRM 30.8`):** `apply_spi2_din_timing()` enables `dinN_mode = 1`, `dinN_num = 0`, `timing_hclk_active = true` + `SPI_CMD_REG.update` at `>= 20 MHz` (40 MHz ST7789, 24/20 MHz MSC SD, 20 MHz Main Menu SD) and clears compensation below `20 MHz` (16 MHz SD fallback, 4 MHz CC1101/nRF24, 400 kHz SD init).

---

## 14. Hardware Pinout & Bus Profile Reference (`board-t-embed-cc1101`)

| Bus / Subsystem | Signal / Peripheral | GPIO / Addr | Clock / Notes |
| --- | --- | --- | --- |
| **Shared SPI2** | `SCK` / `MISO` / `MOSI` | `GPIO11` / `GPIO10` / `GPIO9` | DMA CH0, Mode 0, `SPI_DIN_MODE` comp `>= 20 MHz` |
| **ST7789 Display** | `CS` / `DC` / `RST(I2S_WS)` / `BL` | `GPIO41` / `GPIO16` / `GPIO40` / `GPIO21` | `40 MHz` SPI2, 320×170 RGB565, PIE 128-bit strip fills, LEDC 1 kHz PWM |
| **MicroSD Card** | `SD_CS` | `GPIO13` | `400 kHz` init; adaptive `20 -> 16 MHz` Main Menu; adaptive `24 -> 20 -> 16 MHz` Dedicated MSC |
| **CC1101 Sub-GHz** | `CS` / `GDO0` / `GDO2` / `SW1` / `SW0` | `GPIO12` / `GPIO3` / `GPIO38` / `GPIO47` / `GPIO48` | `4 MHz` SPI2; `GDO0` -> RMT CH6 RX (2 blocks) |
| **Shared I2C0** | `SDA` / `SCL` | `GPIO8` / `GPIO18` | `100 kHz`, HW filter `7` APB ticks (`87.5 ns`), 9-pulse idle SCL recovery |
| **PN532 NFC** | I2C `0x24`, `IRQ` / `RST` | `GPIO17` / `GPIO45` | ISO14443A, EMV, SRIX4K, NTAG21x NDEF Read/Write, cooperative cancel |
| **Power & Gauge** | BQ25896 (`0x6B`), BQ27220 (`0x55`) | `I2C0` | `1300 mAh` design capacity, OTG boost control |
| **Power Hold** | `BOARD_PWR_EN` | `GPIO15` | Latched HIGH at boot (`>= 20 ms` settle); LOW on power-off |
| **Rotary & Buttons** | `ENC_A` / `ENC_B` / `KEY` / `BACK` | `GPIO4` / `GPIO5` / `GPIO0` / `GPIO6` | PCNT Unit 0 4x quadrature (`800` APB ticks = `10 µs` filter); `GPIO6` EXT0 wake |
| **IR & RGB Ring** | `IR_TX` / `IR_RX` / `WS2812` | `GPIO2` / `GPIO1` / `GPIO14` | RMT CH4 RX (2 blocks), CH0 TX (4 blocks, 8 LEDs) |
| **Grove Shared** | `GROVE_A` (`CE`/`TX`/`CAN_TX`) / `GROVE_B` (`CS`/`RX`/`CAN_RX`) | `GPIO43` / `GPIO44` | Arbitrated by `GROVE_PINS_LOCK` (nRF24 `4 MHz`, UART1 GPS, `TWAI0` CAN 125k–1M, Alt IR, I2C sensors) |
| **Audio (I2S0)** | `BCLK` / `WS(TFT_RST)` / `DOUT` / `MCLK(MIC_CLK)` / `MIC_DATA` | `GPIO46` / `GPIO40` / `GPIO7` / `GPIO39` / `GPIO42` | DMA CH1; `AUDIO_DISPLAY_LOCK` re-inits ST7789 after speaker use |
| **USB** | `USB0` OTG (`D+` / `D-`) / `USB-Serial/JTAG` | `GPIO20` / `GPIO19` | Full-speed OTG for Dedicated MSC & BadUSB HID; HW JTAG/Serial for CLI |
| **On-Chip Sensors** | `SENS` TSENS | Internal | Clamped `-40.0..=125.0 °C`, polled every `2 s`, cancel-safe power-down |

---

## 15. Verification, Testing & Audit Findings

### Verification Status
- **Host Unit Tests (`cargo +stable test --target aarch64-apple-darwin`):** `179` passed, `0` failed.
- **ESP32-S3 Release Check & Clippy (`-D warnings`):** `0` errors, `0` warnings on both `board-t-embed-cc1101` and `board-minimal-esp32s3`.

### Recent Upgrades & Audit Fixes
1. **Cross-Core Deep-Sleep Shutdown Safety:** `SCRIPT_RUNNING` RAII guard + `SCRIPT_CANCEL_EPOCH` wait in `ui_task`, plus `20 ms` Core 1 WFI settle delay in `main.rs` before `drop(app_core_guard)`.
2. **TSENS Cancel-Safe Power-Down & PCNT `sel_locked` Flush:** RAII `TsensPowerGuard` in `SocTempSensor::sample_c_x10()` and partial sub-detent flush on `sel_locked` even when `delta == 0`.
3. **Adaptive Main Menu `20 -> 16 MHz` SD Clock:** LBA 0 + MBR verification with GP-SPI2 `SPI_DIN_MODE` timing compensation and lock-free `MAIN_MENU_SD_KHZ` reported in CLI `status`.
4. **ESP32-S3 PIE 128-bit SIMD `StripCanvas`:** 16-byte aligned `.bss` `DISPLAY_STRIP_BUF` + `ee.movi.32.q`/`ee.vst.128.ip` 8-pixel-per-instruction RGB565 fills.
5. **PSRAM-Backed 256-Slot Wi-Fi PCAP Ring Buffer:** Saves ~8.1 KiB internal DRAM `.bss`, expands burst capacity 10.6× in Octal PSRAM (16-slot DRAM fallback when PSRAM absent).
6. **Wi-Fi + BLE Wardriving (WiGLE CSV v1.4):** `src/modules/ext/wigle.rs`, bounded `WigleSeenSet<256>`, `.bss` `WardriveSession` streaming to `/ether/gps/WIGLE###.CSV`, and `ActiveView::Wardriving`.
7. **NFC NDEF Reader & Writer (NTAG21x):** `src/modules/nfc/ndef.rs` (Type 2 Tag TLV + URI/Text/MIME/SmartPoster), decoded NDEF banner in NFC Inspector, and QWERTY-driven NDEF URL/Text page-by-page writer via `NfcCommand::StartWriteNdef`.
8. **ESP32-S3 Hardware TWAI® / CAN Bus Sniffer & Replay (TRM Ch. 31):** `src/modules/ext/can.rs` (11-bit/29-bit CAN 2.0B model, `CanFrameTable<32>`, TWAI RX FIFO decoder), `TWAI0` on Grove `TX=GPIO43 / RX=GPIO44` under `GROVE_PINS_LOCK` with Listen-Only / Normal replay modes (`125k`–`1M` bps), and `ActiveView::ExtCan`.
9. **2.4 GHz Wi-Fi Channel Utilization & Deauth/Jam Detector:** `src/modules/wifi/monitor.rs` (lock-free promiscuous RX frame & Deauth/Disassoc counters, peak-hold decay, `DEAUTH_ALERT_THRESHOLD_PER_SEC = 5`), `.bss` `WIFI_MONITOR_STAGING`, red LED alert feedback, and 13-channel bar chart in `ActiveView::WifiMonitor`.
10. **Live PDM Microphone Fixed-Point FFT Spectrum Analyzer:** `src/modules/audio/fft.rs` (zero-heap Q15 64-point Radix-2 DIT FFT with Hann window, 16 frequency bands, decaying peak-hold caps, dominant frequency & VU meter), input-only I2S0 PDM RX on `GPIO39`/`GPIO42` (zero display mux contention), `.bss` `AUDIO_SPECTRUM_STAGING`, and `ActiveView::AudioSpectrum`.
11. **I2C0 Bus Scanner (`0x08..=0x77` + Known Chip Lookup):** `src/modules/ext/i2c_scan.rs` (`known_i2c_chip_name` for on-board PN532/BQ27220/BQ25896 and Grove chips, sorted deduplicated `I2cScanResult`), bounded 20 ms per-address probes on `I2C_BUS` with cooperative yields, `.bss` `I2C_SCAN_STAGING`, and `ActiveView::ExtI2cScan`.
12. **Passive Wi-Fi Probe Request Sniffer:** `src/modules/wifi/probe.rs` (zero-heap 802.11 Probe Request parser filtering wildcard/empty/control SSIDs, `ProbeTable<32>` deduplicating by `(client_mac, ssid)`), non-blocking `WIFI_PROBE_QUEUE`, `.bss` `WIFI_PROBE_STAGING`, and `ActiveView::WifiProbeSniffer`.

---

## Appendix A: Complete Rust File Inventory

| File | Lines | `pub` | Tests |
| --- | ---: | ---: | ---: |
| `build.rs` | 17 | 0 | 0 |
| `src/boards/api.rs` | 131 | 10 | 0 |
| `src/boards/common/display.rs` | 377 | 23 | 0 |
| `src/boards/minimal_esp32s3/mod.rs` | 330 | 36 | 0 |
| `src/boards/mod.rs` | 55 | 3 | 0 |
| `src/boards/t_embed_cc1101/mod.rs` | 936 | 68 | 0 |
| `src/boards/t_embed_cc1101/xtensa_impl/led.rs` | 139 | 9 | 0 |
| `src/core/bus.rs` | 911 | 115 | 0 |
| `src/core/bus_logic.rs` | 809 | 49 | 13 |
| `src/core/mod.rs` | 8 | 5 | 0 |
| `src/core/power_ctl.rs` | 34 | 2 | 0 |
| `src/core/staging.rs` | 352 | 56 | 0 |
| `src/core/usb_config.rs` | 312 | 17 | 5 |
| `src/hal/board.rs` | 4 | 0 | 0 |
| `src/hal/bus.rs` | 195 | 14 | 0 |
| `src/hal/display.rs` | 416 | 18 | 3 |
| `src/hal/input.rs` | 476 | 20 | 7 |
| `src/hal/led.rs` | 285 | 16 | 1 |
| `src/hal/mod.rs` | 9 | 6 | 0 |
| `src/hal/power.rs` | 273 | 9 | 0 |
| `src/main.rs` | 441 | 0 | 0 |
| `src/modules/audio/fft.rs` | 294 | 9 | 3 |
| `src/modules/audio/mic.rs` | 114 | 7 | 1 |
| `src/modules/audio/mod.rs` | 5 | 4 | 0 |
| `src/modules/audio/rtttl.rs` | 366 | 9 | 2 |
| `src/modules/audio/wav.rs` | 203 | 5 | 2 |
| `src/modules/ble/advert.rs` | 733 | 66 | 4 |
| `src/modules/ble/hci.rs` | 226 | 9 | 0 |
| `src/modules/ble/mod.rs` | 3 | 2 | 0 |
| `src/modules/cli.rs` | 197 | 6 | 4 |
| `src/modules/ext/can.rs` | 361 | 19 | 3 |
| `src/modules/ext/gps.rs` | 257 | 12 | 1 |
| `src/modules/ext/i2c_scan.rs` | 156 | 10 | 3 |
| `src/modules/ext/mod.rs` | 5 | 5 | 0 |
| `src/modules/ext/sensors.rs` | 344 | 17 | 2 |
| `src/modules/ext/wigle.rs` | 351 | 17 | 4 |
| `src/modules/ir/mod.rs` | 5 | 4 | 0 |
| `src/modules/ir/protocols.rs` | 720 | 8 | 1 |
| `src/modules/ir/rmt_ir.rs` | 351 | 9 | 3 |
| `src/modules/ir/types.rs` | 48 | 6 | 0 |
| `src/modules/ir/universal.rs` | 243 | 12 | 1 |
| `src/modules/mod.rs` | 26 | 11 | 0 |
| `src/modules/nfc/emv.rs` | 394 | 11 | 2 |
| `src/modules/nfc/mod.rs` | 4 | 4 | 0 |
| `src/modules/nfc/ndef.rs` | 501 | 11 | 3 |
| `src/modules/nfc/pn532.rs` | 1380 | 34 | 5 |
| `src/modules/nfc/protocols.rs` | 649 | 48 | 4 |
| `src/modules/nrf24/driver.rs` | 548 | 55 | 3 |
| `src/modules/nrf24/mod.rs` | 1 | 1 | 0 |
| `src/modules/rf/cc1101.rs` | 651 | 74 | 3 |
| `src/modules/rf/mod.rs` | 5 | 4 | 0 |
| `src/modules/rf/protocols.rs` | 1331 | 14 | 9 |
| `src/modules/rf/rmt_subghz.rs` | 331 | 14 | 3 |
| `src/modules/rf/waterfall.rs` | 277 | 16 | 2 |
| `src/modules/script/api.rs` | 261 | 23 | 0 |
| `src/modules/script/lexer.rs` | 382 | 10 | 0 |
| `src/modules/script/mod.rs` | 5 | 3 | 0 |
| `src/modules/script/vm.rs` | 1801 | 13 | 3 |
| `src/modules/usb/ducky.rs` | 954 | 62 | 6 |
| `src/modules/usb/hid.rs` | 115 | 4 | 0 |
| `src/modules/usb/keymap.rs` | 357 | 11 | 1 |
| `src/modules/usb/mod.rs` | 6 | 4 | 0 |
| `src/modules/usb/msc.rs` | 1483 | 60 | 6 |
| `src/modules/wifi/attacks.rs` | 330 | 14 | 2 |
| `src/modules/wifi/dhcp.rs` | 303 | 2 | 0 |
| `src/modules/wifi/dns.rs` | 264 | 2 | 3 |
| `src/modules/wifi/mod.rs` | 17 | 12 | 0 |
| `src/modules/wifi/monitor.rs` | 244 | 14 | 3 |
| `src/modules/wifi/net.rs` | 130 | 8 | 0 |
| `src/modules/wifi/pcap.rs` | 898 | 34 | 4 |
| `src/modules/wifi/portal.rs` | 396 | 7 | 5 |
| `src/modules/wifi/probe.rs` | 280 | 15 | 3 |
| `src/modules/wifi/raw_tx.rs` | 109 | 7 | 0 |
| `src/modules/wifi/scan.rs` | 341 | 12 | 2 |
| `src/modules/wifi/sniffer.rs` | 124 | 9 | 0 |
| `src/modules/wifi/webui.rs` | 908 | 10 | 0 |
| `src/storage/fat32_clean.rs` | 359 | 11 | 3 |
| `src/storage/flipper_fs.rs` | 3209 | 121 | 15 |
| `src/storage/mod.rs` | 4 | 4 | 0 |
| `src/storage/sd_browser.rs` | 746 | 38 | 6 |
| `src/storage/sd_spi.rs` | 1110 | 20 | 3 |
| `src/tasks/audio.rs` | 871 | 1 | 0 |
| `src/tasks/ble.rs` | 238 | 1 | 0 |
| `src/tasks/cli.rs` | 131 | 2 | 0 |
| `src/tasks/ext.rs` | 664 | 1 | 0 |
| `src/tasks/input.rs` | 288 | 1 | 0 |
| `src/tasks/ir.rs` | 255 | 1 | 0 |
| `src/tasks/mod.rs` | 27 | 14 | 0 |
| `src/tasks/nfc.rs` | 746 | 1 | 0 |
| `src/tasks/rf.rs` | 438 | 1 | 0 |
| `src/tasks/script.rs` | 516 | 1 | 0 |
| `src/tasks/storage.rs` | 2420 | 1 | 0 |
| `src/tasks/system.rs` | 325 | 6 | 0 |
| `src/tasks/ui.rs` | 2337 | 1 | 0 |
| `src/tasks/usb.rs` | 804 | 3 | 0 |
| `src/tasks/wifi.rs` | 690 | 1 | 0 |
| `src/ui/dashboard/files.rs` | 614 | 13 | 0 |
| `src/ui/dashboard/mod.rs` | 873 | 24 | 0 |
| `src/ui/dashboard/navigation.rs` | 800 | 4 | 0 |
| `src/ui/dashboard/nfc_ir.rs` | 531 | 1 | 0 |
| `src/ui/dashboard/rf.rs` | 614 | 8 | 0 |
| `src/ui/dashboard/system.rs` | 1124 | 2 | 0 |
| `src/ui/dashboard/tests.rs` | 552 | 0 | 11 |
| `src/ui/dashboard/wifi_ble.rs` | 627 | 5 | 0 |
| `src/ui/keyboard.rs` | 437 | 24 | 2 |
| `src/ui/layout.rs` | 310 | 28 | 2 |
| `src/ui/menu.rs` | 557 | 15 | 2 |
| `src/ui/mod.rs` | 4 | 4 | 0 |
| **Total (108 files)** | **50,519** | **1,703** | **179** |
