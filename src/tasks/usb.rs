//! Composite USB OTG FS task: HID (Keyboard + Mouse + Consumer Control) & USB Mass Storage (MSC).

#[cfg(feature = "has-sd")]
use crate::{
    boards::board::{
        DisplayDevice, DisplayDriver, EncoderInputs, SCREEN_HEIGHT, STRIP_HEIGHT, SdCardDevice,
    },
    hal::{
        bus::{SPI_TRANSACTION_GATE, set_spi_freq_khz},
        display::DisplayBrightness,
    },
    modules::usb::msc::{
        MSC_BATCH_BLOCKS, MscDiagSnapshot, msc_diag_snapshot, wait_usb_msc_configured,
    },
    modules::usb_hid::{UsbMscOnlyDevice, init_usb_msc_only},
    storage::{
        fat32_clean::{Fat32CleanError, RawSectorIo, clear_fat32_dirty_bit},
        sd_spi::EspSdCard,
    },
};
use crate::{
    hal::{board::UsbOtgResources, led::Rgb},
    modules::usb::ducky::{
        DuckyEvent, DuckyParser, HidConsumerReport, HidMouseReport, RELEASE_REPORT,
        keyboard_report_to_wire,
    },
    modules::usb_hid::{UsbCompositeDevice, init_usb_composite},
    sys::bus::{
        APP_EVENTS, AppEvent, DUCKY_ABORT, DUCKY_STREAM, DuckyStreamMsg, LED_COMMANDS, LedCommand,
        STORAGE_COMMANDS, StorageCommand, UI_FIRST_FRAME_USB, USB_COMMANDS, USB_JIGGLER_ACTIVE,
        USB_MSC_ACTIVE, USB_MSC_READ_SECTORS, USB_MSC_WRITE_SECTORS, UsbCommand, active_keymap,
        set_active_keymap,
    },
};
#[cfg(feature = "has-sd")]
use core::fmt::Write as _;
use core::sync::atomic::Ordering;
use embassy_futures::{
    join::join3,
    select::{Either, select},
};
#[cfg(feature = "has-sd")]
use embassy_time::Instant;
use embassy_time::{Duration, Timer};
use embassy_usb::class::hid::HidWriter;
use embassy_usb::driver::EndpointError;
#[cfg(feature = "has-sd")]
use embedded_graphics::{
    mono_font::{
        MonoTextStyle,
        ascii::{FONT_6X10, FONT_9X15_BOLD},
    },
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{PrimitiveStyle, PrimitiveStyleBuilder, Rectangle, RoundedRectangle},
    text::Text,
};
use esp_hal::otg_fs::asynch::Driver as OtgDriver;
#[cfg(feature = "has-sd")]
use heapless::String;
use heapless::Vec;

/// Initial high-speed SD SPI clock for Boot-Time USB Storage Mode (adaptive ladder: 24 -> 20 -> 16 MHz).
#[cfg(feature = "has-sd")]
pub const DEDICATED_MSC_SD_KHZ: u32 = crate::sys::bus_logic::SD_DATA_FREQ_LADDER_KHZ[0];

/// Allocates the Dedicated USB MSC sector batch buffer dynamically in internal DRAM (64 KiB =
/// 128 sectors, with graceful 32/8/0.5 KiB fallback) so Main Menu mode pays 0 B of `.bss`.
#[cfg(feature = "has-sd")]
fn alloc_msc_batch_buf() -> Option<alloc::boxed::Box<[[u8; 512]]>> {
    for &blocks in &[MSC_BATCH_BLOCKS, 64, 16, 1] {
        let Ok(layout) = core::alloc::Layout::array::<[u8; 512]>(blocks) else {
            continue;
        };
        // SAFETY: `blocks >= 1`, `layout` matches `[[u8; 512]; blocks]`, all bytes are zeroed
        // before returning, and `esp_alloc::HEAP` is the global allocator so `Box::drop` frees it.
        unsafe {
            let mut raw = esp_alloc::HEAP
                .alloc_caps(esp_alloc::MemoryCapability::Internal.into(), layout);
            if raw.is_null() {
                raw = alloc::alloc::alloc(layout);
            }
            if !raw.is_null() {
                core::ptr::write_bytes(raw, 0, layout.size());
                let slice_ptr =
                    core::ptr::slice_from_raw_parts_mut(raw.cast::<[u8; 512]>(), blocks);
                return Some(alloc::boxed::Box::from_raw(slice_ptr));
            }
        }
    }
    None
}

#[cfg(feature = "has-sd")]
async fn draw_usb_storage_screen(
    display: &mut DisplayDriver,
    connected: bool,
    selftest_line: &str,
    diag: Option<MscDiagSnapshot>,
) {
    let bg = Rgb565::new(2, 4, 6);
    let body_fill = Rgb565::new(6, 12, 16);
    let border = Rgb565::new(0, 48, 28);
    let tip_color = if connected {
        Rgb565::new(0, 56, 8) // GREEN when configured by host PC
    } else {
        Rgb565::new(28, 6, 4) // RED when disconnected
    };
    let text_pri = MonoTextStyle::new(&FONT_9X15_BOLD, Rgb565::WHITE);
    let text_sub = MonoTextStyle::new(&FONT_6X10, tip_color);
    let text_dim = MonoTextStyle::new(&FONT_6X10, Rgb565::new(18, 40, 22));
    let text_err = MonoTextStyle::new(&FONT_6X10, Rgb565::new(28, 12, 6));
    let text_exit = MonoTextStyle::new(&FONT_6X10, Rgb565::BLACK);

    let mut diag_line: String<48> = String::new();
    let has_err = diag.is_some_and(|d| d.errs > 0);
    if let Some(d) = diag {
        let _ = write!(
            diag_line,
            "R={} W={} E={} L=0x{:02X}",
            d.reads, d.writes, d.errs, d.last_opcode
        );
    }

    let mut y = 0u16;
    while y < SCREEN_HEIGHT {
        display.begin_strip(y, bg);

        // Top bar: EXIT indicator + title
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(8, 6), Size::new(54, 20)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(28, 36, 4)))
        .draw(display);
        let _ = Text::new("EXIT", Point::new(22, 19), text_exit).draw(display);
        let _ = Text::new("USB STORAGE", Point::new(104, 20), text_pri).draw(display);

        // Center: USB Flash Drive body
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(92, 46), Size::new(104, 52)),
            Size::new(8, 8),
        )
        .into_styled(
            PrimitiveStyleBuilder::new()
                .fill_color(body_fill)
                .stroke_color(border)
                .stroke_width(2)
                .build(),
        )
        .draw(display);
        let _ = Rectangle::new(Point::new(108, 66), Size::new(52, 12))
            .into_styled(PrimitiveStyle::with_fill(border))
            .draw(display);

        // USB Flash Drive connector tip (RED = disconnected, GREEN = connected)
        let _ = Rectangle::new(Point::new(196, 56), Size::new(34, 32))
            .into_styled(PrimitiveStyle::with_fill(tip_color))
            .draw(display);
        let _ = Rectangle::new(Point::new(208, 63), Size::new(12, 5))
            .into_styled(PrimitiveStyle::with_fill(bg))
            .draw(display);
        let _ = Rectangle::new(Point::new(208, 76), Size::new(12, 5))
            .into_styled(PrimitiveStyle::with_fill(bg))
            .draw(display);

        // Connection status line
        let (status, status_x) = if connected {
            ("CONNECTED  (BACK/OK TO EXIT)", 74)
        } else {
            ("DISCONNECTED  (BACK/OK TO EXIT)", 65)
        };
        let _ = Text::new(status, Point::new(status_x, 122), text_sub).draw(display);

        // Bottom: static one-time pre-USB SD self-test + idle/error MSC diagnostic line
        let _ = Text::new(selftest_line, Point::new(10, 144), text_dim).draw(display);
        if !diag_line.is_empty() {
            let style = if has_err { text_err } else { text_dim };
            let _ = Text::new(&diag_line, Point::new(10, 160), style).draw(display);
        }

        let _ = display.flush_strip().await;
        y += STRIP_HEIGHT;
    }
}

#[cfg(feature = "has-sd")]
struct EspSdSectorIo<'a>(&'a mut EspSdCard);

#[cfg(feature = "has-sd")]
impl RawSectorIo for EspSdSectorIo<'_> {
    async fn read_sector(&mut self, lba: u32, out: &mut [u8; 512]) -> bool {
        self.0
            .read_blocks(lba, core::slice::from_mut(out))
            .await
            .is_ok()
    }

    async fn write_sector(&mut self, lba: u32, data: &[u8; 512]) -> bool {
        self.0
            .write_blocks(lba, core::slice::from_ref(data))
            .await
            .is_ok()
    }
}

/// Dedicated, maximum-speed Boot-Time USB Storage Mode task.
///
/// Spawned as an independent Embassy task ONLY when Dedicated USB Storage Mode is active so its
/// async state machine uses **0 bytes** of the Embassy task arena during normal Main Menu boots.
#[cfg(feature = "has-sd")]
#[allow(dead_code, clippy::too_many_arguments)]
#[embassy_executor::task]
pub async fn dedicated_usb_storage_task(
    display_dev: DisplayDevice,
    strip_buf: &'static mut [u8],
    mut enc: EncoderInputs,
    sd_dev: SdCardDevice,
    usb_res: UsbOtgResources,
    reset_reason: Option<esp_hal::rtc_cntl::SocResetReason>,
    skip_reg: u32,
    skip_once: bool,
) -> ! {
    let mut display = DisplayDriver::new(display_dev, strip_buf);
    display.init().await;

    // Adaptive SD clock init + self-test (24 MHz -> 20 MHz -> 16 MHz) with GP-SPI2 input timing
    // compensation: if a high-speed candidate fails init or 1s/32 KiB read verification, step down.
    let mut candidate_khz = DEDICATED_MSC_SD_KHZ;
    let mut sd = EspSdCard::new(sd_dev, candidate_khz);
    let mut heap_batch_buf = alloc_msc_batch_buf();
    let mut fallback_sector = [[0u8; 512]; 1];
    let batch_buf: &mut [[u8; 512]] = match heap_batch_buf.as_deref_mut() {
        Some(buf) => buf,
        None => &mut fallback_sector,
    };

    // One-time Pre-USB SD self-test (1-sector CMD17 latency + 64 sequential sectors = 32 KiB + MBR 0x55AA)
    let mut selftest_line: String<48> = String::new();
    let mut err_detail: String<32> = String::new();
    let mut initial_blocks: u32;
    let mut sd_ok = false;
    let mut one_sec_us: u64;
    let mut elapsed_ms: u64;
    let mut mbr_ok: bool;

    loop {
        selftest_line.clear();
        err_detail.clear();
        initial_blocks = 0;
        one_sec_us = 0;
        elapsed_ms = 0;
        mbr_ok = false;

        sd.set_data_khz(candidate_khz);
        match sd.init_and_query_blocks().await {
            Ok(blocks) if blocks > 0 => {
                initial_blocks = blocks;
                // Measure 1-sector CMD17 latency
                let t1 = Instant::now();
                let one_res = sd.read_blocks(0, &mut batch_buf[..1]).await;
                one_sec_us = t1.elapsed().as_micros();
                if let Err(e) = one_res {
                    let _ = write!(err_detail, "Read1({:?})", e);
                    let _ = write!(selftest_line, "SD ERR: Read1({:?})", e);
                } else {
                    mbr_ok = batch_buf[0][510] == 0x55 && batch_buf[0][511] == 0xAA;
                    let t0 = Instant::now();
                    let test_sectors = blocks.min(64);
                    let mut lba = 0u32;
                    let mut read_err = None;
                    while lba < test_sectors {
                        let chunk = ((test_sectors - lba) as usize).min(batch_buf.len());
                        if let Err(e) = sd.read_blocks(lba, &mut batch_buf[..chunk]).await {
                            read_err = Some(e);
                            break;
                        }
                        lba += chunk as u32;
                    }
                    elapsed_ms = t0.elapsed().as_millis();
                    match read_err {
                        None => {
                            if let Some(next_khz) =
                                crate::sys::bus_logic::should_step_down_sd_freq(
                                    true,
                                    mbr_ok,
                                    candidate_khz,
                                )
                            {
                                let _ = write!(err_detail, "MbrMismatch");
                                candidate_khz = next_khz;
                                continue;
                            }
                            sd_ok = true;
                            let _ = write!(err_detail, "none");
                            let _ = write!(
                                selftest_line,
                                "SD {}MHz 1s={}us 32K={}ms MBR:{}",
                                sd.data_khz() / 1000,
                                one_sec_us,
                                elapsed_ms,
                                if mbr_ok { "OK" } else { "NO" }
                            );
                            break;
                        }
                        Some(e) => {
                            let _ = write!(err_detail, "Read({:?})", e);
                            let _ = write!(selftest_line, "SD ERR: Read({:?})", e);
                        }
                    }
                }
            }
            Ok(_) => {
                let _ = write!(err_detail, "ZeroBlocks");
                let _ = write!(selftest_line, "SD ERR: ZeroBlocks");
            }
            Err(e) => {
                let _ = write!(err_detail, "Init({:?})", e);
                let _ = write!(selftest_line, "SD ERR: Init({:?})", e);
            }
        }

        if let Some(next_khz) = crate::sys::bus_logic::next_fallback_sd_freq_khz(candidate_khz) {
            candidate_khz = next_khz;
        } else {
            break;
        }
    }

    // Auto-clear FAT32 dirty bit (non-fatal) before USB-OTG takes over so macOS FSKit mounts
    // immediately without running slow fsck_msdos.
    let dirty_status = if sd_ok && mbr_ok {
        match clear_fat32_dirty_bit(&mut EspSdSectorIo(&mut sd)).await {
            Ok(rep) if rep.modified => "cleaned",
            Ok(_) => "clean",
            Err(Fat32CleanError::NotFat32) => "skip",
            Err(_) => "err",
        }
    } else {
        "skip"
    };

    draw_usb_storage_screen(&mut display, false, &selftest_line, None).await;
    display.set_brightness(DisplayBrightness::Pct80);

    // Restore SD clock after initial display draw so USB-MSC starts with zero clock switch overhead.
    {
        let _gate = SPI_TRANSACTION_GATE.lock().await;
        let _ = set_spi_freq_khz(sd.spi_bus(), sd.data_khz()).await;
    }

    USB_MSC_READ_SECTORS.store(0, Ordering::Relaxed);
    USB_MSC_WRITE_SECTORS.store(0, Ordering::Relaxed);
    USB_MSC_ACTIVE.store(true, Ordering::Release);
    crate::modules::usb::msc::reset_usb_msc_state();
    // Ensure LPWR::store7 is cleared while Dedicated MSC is active so only an explicit EXIT sets it.
    crate::sys::usb_config::clear_skip_msc_once();

    // Mandatory pre-OTG serial boot diagnostics (printed while hardware USB-Serial/JTAG is still active).
    esp_println::println!(
        "[msc-boot] rst={:?} skip_reg=0x{:08X} skip_once={}",
        reset_reason,
        skip_reg,
        skip_once
    );
    let (buf_halves, half_kb) = if batch_buf.len() >= 2 {
        (2usize, ((batch_buf.len() / 2) * 512) / 1024)
    } else {
        (1usize, (batch_buf.len() * 512) / 1024)
    };
    esp_println::println!(
        "[msc-boot] sd_ok={} sd_khz={} buf={}x{}KB blocks={} 1s_us={} 32k_ms={} mbr={} dirty={} err={}",
        sd_ok,
        sd.data_khz(),
        buf_halves,
        half_kb,
        initial_blocks,
        one_sec_us,
        elapsed_ms,
        if mbr_ok { "ok" } else { "err" },
        dirty_status,
        err_detail.as_str()
    );
    Timer::after(Duration::from_millis(60)).await;

    // Ensure any held button on power-on is released before arming EXIT.
    if enc.key.is_low() {
        enc.key.wait_for_high().await;
    }
    if enc.back.is_low() {
        enc.back.wait_for_high().await;
    }

    let UsbMscOnlyDevice {
        mut device,
        mut msc,
    } = init_usb_msc_only(usb_res);
    msc.set_initial_blocks(initial_blocks);

    let exit_fut = async {
        loop {
            if !enc.back.is_low() && !enc.key.is_low() {
                let _ = select(enc.back.wait_for_low(), enc.key.wait_for_low()).await;
            }
            Timer::after(Duration::from_millis(25)).await;
            if enc.back.is_low() || enc.key.is_low() {
                break;
            }
        }
    };

    let spi_bus = sd.spi_bus();
    let active_data_khz = sd.data_khz();
    {
        // Zero-interference UI watcher: redraws on USB connect/disconnect transitions, or ONLY after
        // >2.5s of complete USB idle (or on I/O error) so active transfers are never interrupted.
        let ui_watcher = async {
            let mut last_connected = false;
            let mut last_diag = MscDiagSnapshot::default();
            loop {
                match select(
                    wait_usb_msc_configured(),
                    Timer::after(Duration::from_millis(2600)),
                )
                .await
                {
                    Either::First(connected) => {
                        if connected != last_connected {
                            last_connected = connected;
                            let d = msc_diag_snapshot();
                            let show = (d.reads > 0 || d.writes > 0 || d.errs > 0).then_some(d);
                            draw_usb_storage_screen(&mut display, connected, &selftest_line, show)
                                .await;
                            let _gate = SPI_TRANSACTION_GATE.lock().await;
                            let _ = set_spi_freq_khz(spi_bus, active_data_khz).await;
                            last_diag = d;
                        }
                    }
                    Either::Second(()) => {
                        let d = msc_diag_snapshot();
                        let now_ms = Instant::now().as_millis() as u32;
                        let idle_ms = now_ms.wrapping_sub(d.last_activity_ms);
                        let changed = d.reads != last_diag.reads
                            || d.writes != last_diag.writes
                            || d.errs != last_diag.errs
                            || d.last_opcode != last_diag.last_opcode;
                        if changed && (d.errs > last_diag.errs || idle_ms >= 2500) {
                            draw_usb_storage_screen(
                                &mut display,
                                last_connected,
                                &selftest_line,
                                Some(d),
                            )
                            .await;
                            let _gate = SPI_TRANSACTION_GATE.lock().await;
                            let _ = set_spi_freq_khz(spi_bus, active_data_khz).await;
                            last_diag = d;
                        }
                    }
                }
            }
        };

        let usb_work = join3(
            device.run(),
            msc.run_direct(&mut sd, batch_buf),
            ui_watcher,
        );
        let _ = select(usb_work, exit_fut).await;
    }

    // Bulletproof EXIT teardown (strict order prevents clock-gated USB0 AHB hang):
    // 1. Persist one-shot SKIP_MSC_ONCE in RTC LPWR::store7 FIRST so even any fault still boots Main Menu.
    crate::sys::usb_config::set_skip_msc_once();
    USB_MSC_ACTIVE.store(false, Ordering::Release);

    // 2. Soft-disconnect D+ pull-up WHILE USB0 peripheral clock is still enabled (BEFORE drop(device)!).
    crate::sys::usb_config::soft_disconnect_usb_otg();
    Timer::after(Duration::from_millis(40)).await;
    let _ = msc;
    drop(device);

    // 3. Restore internal USB PHY routing back to hardware USB-Serial/JTAG (safe after USB0 is dropped).
    crate::sys::usb_config::restore_usb_serial_jtag_phy();

    // 4. Turn off backlight and force SD_CS HIGH (pure GPIO write, zero async DMA hang risk), then reset.
    display.set_backlight_off();
    sd.force_cs_high();
    Timer::after(Duration::from_millis(40)).await;
    esp_hal::system::software_reset();
}

enum HidWriteError {
    Endpoint(EndpointError),
    Timeout,
}

async fn write_hid_wire<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 16>,
    wire: &[u8],
) -> Result<(), HidWriteError> {
    let io = async {
        writer.ready().await;
        writer.write(wire).await
    };
    match embassy_time::with_timeout(Duration::from_millis(250), io).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(HidWriteError::Endpoint(err)),
        Err(_) => Err(HidWriteError::Timeout),
    }
}

fn log_hid_write_error(error: HidWriteError) {
    match error {
        HidWriteError::Endpoint(err) => {
            esp_println::println!("[usb] HID endpoint write failed: {:?}", err);
        }
        HidWriteError::Timeout => esp_println::println!("[usb] HID write timed out"),
    }
}

async fn release_hid_reports<'d>(writer: &mut HidWriter<'d, OtgDriver<'d>, 16>) {
    let rel_kb = keyboard_report_to_wire(&RELEASE_REPORT);
    for result in [
        write_hid_wire(writer, &rel_kb).await,
        write_hid_wire(writer, &HidMouseReport::RELEASE.to_wire()).await,
        write_hid_wire(writer, &HidConsumerReport::RELEASE.to_wire()).await,
    ] {
        if let Err(error) = result {
            log_hid_write_error(error);
        }
    }
}

async fn send_hid_report_or_abort<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 16>,
    wire: &[u8],
    reports_sent: &mut u32,
) -> bool {
    match select(write_hid_wire(writer, wire), USB_COMMANDS.receive()).await {
        Either::First(Ok(())) => {
            *reports_sent = reports_sent.saturating_add(1);
            Timer::after(Duration::from_millis(5)).await;
            false
        }
        Either::First(Err(error)) => {
            log_hid_write_error(error);
            true
        }
        Either::Second(cmd) => {
            if !matches!(cmd, UsbCommand::Abort) {
                let _ = USB_COMMANDS.try_send(cmd);
            }
            true
        }
    }
}

async fn send_ducky_event<'d>(
    writer: &mut HidWriter<'d, OtgDriver<'d>, 16>,
    ev: DuckyEvent,
    reports_sent: &mut u32,
) -> bool {
    match ev {
        DuckyEvent::Report(rep) => {
            let wire = keyboard_report_to_wire(&rep);
            send_hid_report_or_abort(writer, &wire, reports_sent).await
        }
        DuckyEvent::Mouse(rep) => {
            let wire = rep.to_wire();
            send_hid_report_or_abort(writer, &wire, reports_sent).await
        }
        DuckyEvent::Consumer(rep) => {
            let wire = rep.to_wire();
            send_hid_report_or_abort(writer, &wire, reports_sent).await
        }
        DuckyEvent::DelayMs(ms) => {
            match select(
                Timer::after(Duration::from_millis(ms as u64)),
                USB_COMMANDS.receive(),
            )
            .await
            {
                Either::First(()) => false,
                Either::Second(cmd) => {
                    if !matches!(cmd, UsbCommand::Abort) {
                        let _ = USB_COMMANDS.try_send(cmd);
                    }
                    true
                }
            }
        }
    }
}

#[embassy_executor::task]
pub async fn usb_hid_task(usb_res: UsbOtgResources) {
    UI_FIRST_FRAME_USB.wait().await;

    let first_cmd = loop {
        match USB_COMMANDS.receive().await {
            UsbCommand::Abort | UsbCommand::StopJiggler | UsbCommand::StopMsc => continue,
            UsbCommand::SetKeymap(km) => {
                set_active_keymap(km);
                continue;
            }
            cmd => break cmd,
        }
    };

    let start_in_msc = matches!(first_cmd, UsbCommand::StartMsc);
    let mut initial_blocks: u32 = 0;
    if start_in_msc {
        // Wait for storage_task to finish mounting SD (up to 3 s) so valid geometry is ready
        // BEFORE attaching the USB D+ pull-up to macOS.
        for _ in 0..30 {
            let blocks = crate::sys::bus::msc_sd_block_count().await;
            if blocks > 0 {
                initial_blocks = blocks;
                break;
            }
            Timer::after(Duration::from_millis(100)).await;
        }
        USB_MSC_READ_SECTORS.store(0, Ordering::Relaxed);
        USB_MSC_WRITE_SECTORS.store(0, Ordering::Relaxed);
        crate::modules::usb::msc::reset_usb_msc_state();
        USB_MSC_ACTIVE.store(true, Ordering::Release);
    }

    // Clean soft-disconnect of USB-Serial/JTAG pull-up (100 ms) before attaching USB_OTG PHY
    // so macOS reliably detects a fresh attach and issues BUS_RESET + GET_DESCRIPTOR.
    esp_hal::peripherals::USB_DEVICE::regs()
        .conf0()
        .modify(|_, w| w.dp_pullup().clear_bit().usb_pad_enable().clear_bit());
    Timer::after(Duration::from_millis(100)).await;

    let UsbCompositeDevice {
        mut device,
        mut hid_writer,
        mut msc,
    } = init_usb_composite(usb_res);
    if initial_blocks > 0 {
        msc.set_initial_blocks(initial_blocks);
    }

    let hid_fut = async move {
        let mut pending = if start_in_msc {
            None
        } else {
            // Give host OS time to enumerate and bind the Composite HID driver.
            let _ = embassy_time::with_timeout(Duration::from_millis(2500), hid_writer.ready())
                .await;
            Timer::after(Duration::from_millis(150)).await;
            Some(first_cmd)
        };
        let mut jiggler_dir: i8 = 1;

        loop {
            let cmd = match pending.take() {
                Some(c) => c,
                None => {
                    if USB_JIGGLER_ACTIVE.load(Ordering::Acquire) {
                        match select(USB_COMMANDS.receive(), Timer::after(Duration::from_secs(4)))
                            .await
                        {
                            Either::First(c) => c,
                            Either::Second(()) => {
                                let rep = HidMouseReport {
                                    buttons: 0,
                                    x: jiggler_dir * 4,
                                    y: 0,
                                    wheel: 0,
                                };
                                jiggler_dir = -jiggler_dir;
                                if let Err(error) =
                                    write_hid_wire(&mut hid_writer, &rep.to_wire()).await
                                {
                                    log_hid_write_error(error);
                                    USB_JIGGLER_ACTIVE.store(false, Ordering::Release);
                                    release_hid_reports(&mut hid_writer).await;
                                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                                }
                                continue;
                            }
                        }
                    } else {
                        USB_COMMANDS.receive().await
                    }
                }
            };

            match cmd {
                UsbCommand::Abort => {
                    DUCKY_ABORT.signal(());
                    while DUCKY_STREAM.try_receive().is_ok() {}
                    USB_JIGGLER_ACTIVE.store(false, Ordering::Release);
                    if USB_MSC_ACTIVE.swap(false, Ordering::AcqRel) {
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    }
                    continue;
                }
                UsbCommand::SetKeymap(km) => {
                    set_active_keymap(km);
                    continue;
                }
                UsbCommand::SendMouse(rep) => {
                    if let Err(error) = write_hid_wire(&mut hid_writer, &rep.to_wire()).await {
                        log_hid_write_error(error);
                        release_hid_reports(&mut hid_writer).await;
                        continue;
                    }
                    if rep.buttons != 0 {
                        Timer::after(Duration::from_millis(25)).await;
                        if let Err(error) =
                            write_hid_wire(&mut hid_writer, &HidMouseReport::RELEASE.to_wire())
                                .await
                        {
                            log_hid_write_error(error);
                            release_hid_reports(&mut hid_writer).await;
                        }
                    }
                    continue;
                }
                UsbCommand::SendConsumer(rep) => {
                    if let Err(error) = write_hid_wire(&mut hid_writer, &rep.to_wire()).await {
                        log_hid_write_error(error);
                        release_hid_reports(&mut hid_writer).await;
                        continue;
                    }
                    if rep.usage != 0 {
                        Timer::after(Duration::from_millis(25)).await;
                        if let Err(error) =
                            write_hid_wire(&mut hid_writer, &HidConsumerReport::RELEASE.to_wire())
                                .await
                        {
                            log_hid_write_error(error);
                            release_hid_reports(&mut hid_writer).await;
                        }
                    }
                    continue;
                }
                UsbCommand::StartJiggler => {
                    USB_JIGGLER_ACTIVE.store(true, Ordering::Release);
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 160,
                        b: 220,
                    }));
                    continue;
                }
                UsbCommand::StopJiggler => {
                    USB_JIGGLER_ACTIVE.store(false, Ordering::Release);
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                    continue;
                }
                UsbCommand::StartMsc => {
                    USB_MSC_READ_SECTORS.store(0, Ordering::Relaxed);
                    USB_MSC_WRITE_SECTORS.store(0, Ordering::Relaxed);
                    crate::modules::usb::msc::reset_usb_msc_state();
                    USB_MSC_ACTIVE.store(true, Ordering::Release);
                    continue;
                }
                UsbCommand::StopMsc => {
                    let was = USB_MSC_ACTIVE.swap(false, Ordering::AcqRel);
                    if was {
                        let _ = STORAGE_COMMANDS.try_send(StorageCommand::MountRefresh);
                    }
                    continue;
                }
                UsbCommand::RunQuickTest | UsbCommand::RunStream => {}
            }

            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 220,
                b: 32,
            }));
            let mut lines: u16 = 0;
            let mut reports: u32 = 0;
            let mut aborted = false;

            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: true,
            });

            match cmd {
                UsbCommand::RunQuickTest => {
                    const QUICK_LINES: [&str; 3] =
                        ["DELAY 300", "STRING Ether-RS HID OK @123/:", "ENTER"];
                    let mut parser = DuckyParser::with_layout(active_keymap());
                    let mut line_evs: Vec<DuckyEvent, 64> = Vec::new();
                    'quick: for line in QUICK_LINES {
                        line_evs.clear();
                        if parser.parse_line(line, &mut line_evs).is_ok() {
                            lines = lines.saturating_add(1);
                            for &ev in &line_evs {
                                if send_ducky_event(&mut hid_writer, ev, &mut reports).await {
                                    aborted = true;
                                    break 'quick;
                                }
                            }
                        } else {
                            esp_println::println!("[ducky] quick test parse err");
                        }
                    }
                }
                UsbCommand::RunStream => {
                    let mut ev_idx: u32 = 0;
                    loop {
                        match select(DUCKY_STREAM.receive(), USB_COMMANDS.receive()).await {
                            Either::First(DuckyStreamMsg::Event(ev)) => {
                                if send_ducky_event(&mut hid_writer, ev, &mut reports).await {
                                    aborted = true;
                                    break;
                                }
                                ev_idx = ev_idx.wrapping_add(1);
                                if ev_idx & 7 == 7 {
                                    let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                                        lines,
                                        reports,
                                        running: true,
                                    });
                                }
                            }
                            Either::First(DuckyStreamMsg::LineDone) => {
                                lines = lines.saturating_add(1);
                            }
                            Either::First(DuckyStreamMsg::EndOfScript) => {
                                break;
                            }
                            Either::Second(next_cmd) => {
                                if !matches!(next_cmd, UsbCommand::Abort) {
                                    pending = Some(next_cmd);
                                }
                                aborted = true;
                                break;
                            }
                        }
                    }
                    if aborted {
                        DUCKY_ABORT.signal(());
                        while DUCKY_STREAM.try_receive().is_ok() {}
                    }
                }
                _ => {}
            }

            if aborted {
                release_hid_reports(&mut hid_writer).await;
            }

            let _ = APP_EVENTS.try_send(AppEvent::UsbProgress {
                lines,
                reports,
                running: false,
            });
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
        }
    };

    let _ = join3(device.run(), hid_fut, msc.run()).await;
}
