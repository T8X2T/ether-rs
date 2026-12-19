//! Combined External Hardware task: nRF24L01+ 2.4 GHz (SPI2), GPS NMEA (UART1), and Grove I2C/GPIO Sensors.
//!
//! Combines all three external modules into a single cooperative `embassy-executor` task
//! to conserve `task-arena-size-65536` slots while strictly enforcing `SPI_TRANSACTION_GATE`
//! and board-provided alternate-pin arbitration.

use crate::{
    hal::board::ExtDevices,
    sys::bus::{
        APP_EVENTS, AppEvent, EXT_COMMANDS, EXT_SLEEP_DONE, ExtCommand, GROVE_PINS_LOCK,
        IR_ALT_PINS_ACTIVE, UI_FIRST_FRAME_EXT,
    },
};
#[cfg(any(feature = "has-nrf24", feature = "has-gps", feature = "has-grove-sensors"))]
use crate::{
    hal::led::Rgb,
    sys::bus::{LED_COMMANDS, LedCommand},
};
#[cfg(feature = "has-gps")]
use crate::{
    modules::ext::gps::{
        GPX_FOOTER, GPX_HEADER, GpsBaud, GpsFix, format_gpx_trkpt, parse_nmea_line,
    },
    sys::bus::{WebUiSdRequest, WebUiSdResponse, webui_sd_rpc, webui_sd_rpc_write},
    sys::staging::GPS_FIX_STAGING,
};
#[cfg(feature = "has-grove-sensors")]
use crate::{
    modules::ext::{
        can::{CanBitrate, CanBusMode, decode_twai_rx_buffer},
        i2c_scan::{I2C_SCAN_MAX_ADDR, I2C_SCAN_MIN_ADDR},
        sensors::probe_and_read_sensors,
    },
    sys::staging::{CAN_TABLE_STAGING, EXT_SENSORS_STAGING, I2C_SCAN_STAGING},
};
#[cfg(feature = "has-nrf24")]
use crate::{
    modules::nrf24::driver::{
        Nrf24DataRate, Nrf24Radio, Nrf24Spectrum, parse_promiscuous_esb_frame,
    },
    sys::bus::{NRF24_COMMANDS, Nrf24Command},
    sys::staging::{NRF24_SNIFF_STAGING, NRF24_SPECTRUM_STAGING},
};
#[cfg(feature = "has-gps")]
use core::fmt::Write as _;
use core::sync::atomic::Ordering;
#[cfg(any(feature = "has-nrf24", feature = "has-grove-sensors"))]
use embassy_futures::select::{Either, select};
#[cfg(feature = "has-gps")]
use embassy_futures::select::{Either3, select3};
use embassy_time::{Duration, Instant, Timer};
#[cfg(feature = "has-gps")]
use esp_hal::uart::{Config as UartConfig, Uart};
#[cfg(feature = "has-gps")]
use heapless::String;

#[derive(Clone, Copy)]
enum AnyCmd {
    #[cfg(feature = "has-nrf24")]
    Nrf24(Nrf24Command),
    Ext(ExtCommand),
}

#[cfg(feature = "has-nrf24")]
async fn next_cmd() -> AnyCmd {
    match select(NRF24_COMMANDS.receive(), EXT_COMMANDS.receive()).await {
        Either::First(c) => AnyCmd::Nrf24(c),
        Either::Second(c) => AnyCmd::Ext(c),
    }
}

#[cfg(not(feature = "has-nrf24"))]
async fn next_cmd() -> AnyCmd {
    AnyCmd::Ext(EXT_COMMANDS.receive().await)
}

#[cfg(feature = "has-nrf24")]
async fn run_nrf24_scanner(dev: &mut ExtDevices) -> Option<AnyCmd> {
    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SET IR PINS ONBOARD"));
        let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: false });
        return None;
    }
    let _grove_lock = GROVE_PINS_LOCK.lock().await;
    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: false });
        return None;
    }

    // SAFETY: `_grove_lock` (`GROVE_PINS_LOCK`) is held and `IR_ALT_PINS_ACTIVE` was verified false.
    let mut radio =
        unsafe { Nrf24Radio::acquire(dev.spi_bus, &dev.grove_pins, dev.nrf24_spi_profile) };
    if !radio.probe().await {
        radio.park_idle().await;
        let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: false });
        return None;
    }

    let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: true });
    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
        r: 0,
        g: 180,
        b: 255,
    }));

    radio.init_scanner().await;
    let mut local_spec = Nrf24Spectrum::new();
    {
        let mut st = NRF24_SPECTRUM_STAGING.lock().await;
        *st = local_spec.clone();
    }

    let ret = loop {
        radio.sweep_once(&mut local_spec).await;
        {
            let mut st = NRF24_SPECTRUM_STAGING.lock().await;
            *st = local_spec.clone();
        }
        let _ = APP_EVENTS.try_send(AppEvent::Nrf24SpectrumReady);
        if let Either::First(cmd) =
            select(next_cmd(), Timer::after(Duration::from_millis(25))).await
        {
            break Some(cmd);
        }
    };

    radio.park_idle().await;
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
    ret
}

#[cfg(feature = "has-nrf24")]
async fn run_nrf24_sniffer(
    dev: &mut ExtDevices,
    mut channel: u8,
    mut rate: Nrf24DataRate,
) -> Option<AnyCmd> {
    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SET IR PINS ONBOARD"));
        let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: false });
        return None;
    }
    let _grove_lock = GROVE_PINS_LOCK.lock().await;
    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: false });
        return None;
    }

    // SAFETY: `_grove_lock` (`GROVE_PINS_LOCK`) is held and `IR_ALT_PINS_ACTIVE` was verified false.
    let mut radio =
        unsafe { Nrf24Radio::acquire(dev.spi_bus, &dev.grove_pins, dev.nrf24_spi_profile) };
    if !radio.probe().await {
        radio.park_idle().await;
        let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: false });
        return None;
    }

    let _ = APP_EVENTS.try_send(AppEvent::Nrf24Status { detected: true });
    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
        r: 180,
        g: 40,
        b: 255,
    }));

    {
        let mut tbl = NRF24_SNIFF_STAGING.lock().await;
        tbl.clear();
    }
    radio.init_promiscuous_rx(channel, rate).await;

    let mut raw = [0u8; 32];
    let ret = loop {
        match select(next_cmd(), Timer::after(Duration::from_millis(8))).await {
            Either::First(AnyCmd::Nrf24(Nrf24Command::SetChannel(ch))) => {
                channel = ch.min(125);
                radio.set_channel(channel).await;
            }
            Either::First(AnyCmd::Nrf24(Nrf24Command::SetRate(r))) => {
                rate = r;
                radio.init_promiscuous_rx(channel, rate).await;
            }
            Either::First(cmd) => break Some(cmd),
            Either::Second(()) => {
                for _ in 0..4 {
                    if !radio.poll_raw_rx(&mut raw).await {
                        break;
                    }
                    if let Some(frame) = parse_promiscuous_esb_frame(channel, &raw) {
                        {
                            let mut tbl = NRF24_SNIFF_STAGING.lock().await;
                            tbl.record(frame);
                        }
                        let _ = APP_EVENTS.try_send(AppEvent::Nrf24SniffReady);
                    }
                }
            }
        }
    };

    radio.park_idle().await;
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
    ret
}

#[cfg(feature = "has-gps")]
async fn run_gps_reader(dev: &mut ExtDevices, baud: GpsBaud) -> Option<AnyCmd> {
    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SET IR PINS ONBOARD"));
        return None;
    }
    let _grove_lock = GROVE_PINS_LOCK.lock().await;
    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        return None;
    }

    let cfg = UartConfig::default().with_baudrate(baud.bps());
    let Ok(uart) = Uart::new(dev.uart1.reborrow(), cfg) else {
        // SAFETY: the Grove pin lock is held for this reader.
        unsafe { dev.grove_pins.park() };
        return None;
    };
    let mut uart = uart
        // SAFETY: the Grove pin lock is held and onboard IR was checked above.
        .with_rx(unsafe { dev.grove_pins.gps_rx() })
        .with_tx(unsafe { dev.grove_pins.gps_tx() })
        .into_async();

    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
        r: 0,
        g: 200,
        b: 80,
    }));

    let mut fix = GpsFix::empty();
    let mut line: String<128> = String::new();
    let mut rx_buf = [0u8; 64];
    let mut logging = false;
    let mut log_file: String<64> = String::new();
    let mut log_points: u32 = 0;
    let mut log_errors: u32 = 0;
    let mut last_log = Instant::now();
    let mut last_ui = Instant::now();
    let mut trk_buf: String<160> = String::new();

    let ret = loop {
        match select3(
            next_cmd(),
            embedded_io_async::Read::read(&mut uart, &mut rx_buf),
            Timer::after(Duration::from_millis(500)),
        )
        .await
        {
            Either3::First(AnyCmd::Ext(ExtCommand::ToggleGpsLog)) => {
                if !logging {
                    let seq = match webui_sd_rpc(WebUiSdRequest::NextGpsSeq).await {
                        Some(WebUiSdResponse::Seq(s)) if s > 0 => s,
                        _ => 0,
                    };
                    if seq > 0 {
                        log_file.clear();
                        let _ = write!(log_file, "TRK_{:04}.GPX", seq);
                        let mut dir: String<128> = String::new();
                        let _ = dir.push_str("/ether/gps");
                        let ok = matches!(
                            webui_sd_rpc_write(
                                GPX_HEADER.as_bytes(),
                                WebUiSdRequest::WriteChunk {
                                    path: dir,
                                    filename: log_file.clone(),
                                    len: GPX_HEADER.len() as u16,
                                    truncate: true,
                                },
                            )
                            .await,
                            Some(WebUiSdResponse::Ok(true))
                        );
                        if ok {
                            logging = true;
                            log_points = 0;
                            log_errors = 0;
                            let _ = APP_EVENTS.try_send(AppEvent::SavedFile("GPX LOG START"));
                        } else {
                            let _ = APP_EVENTS.try_send(AppEvent::SavedFile("GPX SD ERR"));
                        }
                    } else {
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("NO SD FOR GPX"));
                    }
                } else {
                    let mut dir: String<128> = String::new();
                    let _ = dir.push_str("/ether/gps");
                    let footer_ok = matches!(
                        webui_sd_rpc_write(
                            GPX_FOOTER.as_bytes(),
                            WebUiSdRequest::WriteChunk {
                                path: dir,
                                filename: log_file.clone(),
                                len: GPX_FOOTER.len() as u16,
                                truncate: false,
                            },
                        )
                        .await,
                        Some(WebUiSdResponse::Ok(true))
                    );
                    logging = false;
                    let status = if footer_ok && log_errors == 0 {
                        "GPX LOG SAVED"
                    } else {
                        "GPX SAVE ERR"
                    };
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile(status));
                }
                let _ = APP_EVENTS.try_send(AppEvent::GpsUpdate {
                    logging,
                    points: log_points,
                });
            }
            Either3::First(cmd) => break Some(cmd),
            Either3::Second(Ok(n)) => {
                let mut parsed_any = false;
                for &b in &rx_buf[..n] {
                    if b == b'\n' {
                        if parse_nmea_line(line.as_str(), &mut fix) {
                            parsed_any = true;
                        }
                        line.clear();
                    } else if b != b'\r' && b.is_ascii() {
                        let _ = line.push(b as char);
                    }
                }
                if parsed_any {
                    {
                        let mut slot = GPS_FIX_STAGING.lock().await;
                        *slot = fix;
                    }
                    if logging && fix.valid && last_log.elapsed() >= Duration::from_secs(2) {
                        last_log = Instant::now();
                        format_gpx_trkpt(&fix, &mut trk_buf);
                        let mut dir: String<128> = String::new();
                        let _ = dir.push_str("/ether/gps");
                        if matches!(
                            webui_sd_rpc_write(
                                trk_buf.as_bytes(),
                                WebUiSdRequest::WriteChunk {
                                    path: dir,
                                    filename: log_file.clone(),
                                    len: trk_buf.len() as u16,
                                    truncate: false,
                                },
                            )
                            .await,
                            Some(WebUiSdResponse::Ok(true))
                        ) {
                            log_points = log_points.saturating_add(1);
                        } else {
                            log_errors = log_errors.saturating_add(1);
                        }
                    }
                    if last_ui.elapsed() >= Duration::from_millis(350) {
                        last_ui = Instant::now();
                        let _ = APP_EVENTS.try_send(AppEvent::GpsUpdate {
                            logging,
                            points: log_points,
                        });
                    }
                }
            }
            Either3::Second(Err(_)) | Either3::Third(()) => {
                if last_ui.elapsed() >= Duration::from_secs(1) {
                    last_ui = Instant::now();
                    let _ = APP_EVENTS.try_send(AppEvent::GpsUpdate {
                        logging,
                        points: log_points,
                    });
                }
            }
        }
    };

    if logging {
        let mut dir: String<128> = String::new();
        let _ = dir.push_str("/ether/gps");
        let footer_ok = matches!(
            webui_sd_rpc_write(
                GPX_FOOTER.as_bytes(),
                WebUiSdRequest::WriteChunk {
                    path: dir,
                    filename: log_file,
                    len: GPX_FOOTER.len() as u16,
                    truncate: false,
                },
            )
            .await,
            Some(WebUiSdResponse::Ok(true))
        );
        if !footer_ok || log_errors > 0 {
            let _ = APP_EVENTS.try_send(AppEvent::SavedFile("GPX SAVE ERR"));
        }
    }

    drop(uart);
    // SAFETY: the Grove pin lock is held until this function returns.
    unsafe { dev.grove_pins.park() };
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
    ret
}

#[cfg(feature = "has-grove-sensors")]
async fn run_sensors_monitor(dev: &mut ExtDevices) -> Option<AnyCmd> {
    loop {
        // Probe I2C sensors without holding GROVE_PINS_LOCK across the ~137 ms conversion sleeps.
        let mut snap = probe_and_read_sensors(&mut dev.i2c, None).await;
        if !IR_ALT_PINS_ACTIVE.load(Ordering::Acquire)
            && let Ok(_grove_lock) = GROVE_PINS_LOCK.try_lock()
            && !IR_ALT_PINS_ACTIVE.load(Ordering::Acquire)
        {
            // SAFETY: Grove pin lock is held and alternate IR pins are inactive.
            let (a_high, b_high) = unsafe { dev.grove_pins.sample_levels() };
            snap.grove_gpio_valid = true;
            snap.grove_a_high = a_high;
            snap.grove_b_high = b_high;
        }
        {
            let mut slot = EXT_SENSORS_STAGING.lock().await;
            *slot = snap;
        }
        let _ = APP_EVENTS.try_send(AppEvent::ExtSensorsReady);

        if let Either::First(cmd) =
            select(next_cmd(), Timer::after(Duration::from_millis(900))).await
        {
            return Some(cmd);
        }
    }
}

#[cfg(feature = "has-grove-sensors")]
async fn run_can_sniffer(
    dev: &mut ExtDevices,
    bitrate: CanBitrate,
    mode: CanBusMode,
) -> Option<AnyCmd> {
    use esp_hal::peripherals::TWAI0;
    use esp_hal::twai::{BaudRate, EspTwaiFrame, ExtendedId, StandardId, TwaiConfiguration, TwaiMode};

    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SET IR PINS ONBOARD"));
        return None;
    }
    let _grove_lock = GROVE_PINS_LOCK.lock().await;
    if IR_ALT_PINS_ACTIVE.load(Ordering::Acquire) {
        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("SET IR PINS ONBOARD"));
        return None;
    }

    // SAFETY: `_grove_lock` (`GROVE_PINS_LOCK`) is held and `IR_ALT_PINS_ACTIVE` was verified false.
    unsafe { dev.grove_pins.park() };
    let baud = match bitrate {
        CanBitrate::Kbps125 => BaudRate::B125K,
        CanBitrate::Kbps250 => BaudRate::B250K,
        CanBitrate::Kbps500 => BaudRate::B500K,
        CanBitrate::Kbps1000 => BaudRate::B1000K,
    };
    let twai_mode = match mode {
        CanBusMode::ListenOnly => TwaiMode::ListenOnly,
        CanBusMode::Normal => TwaiMode::Normal,
    };

    // SAFETY: `_grove_lock` is held and `IR_ALT_PINS_ACTIVE` is false; `TWAI0` is owned by `ExtDevices`.
    let can_rx = unsafe { dev.grove_pins.can_rx() };
    let can_tx = unsafe { dev.grove_pins.can_tx() };
    let mut twai = TwaiConfiguration::new(dev.twai0.reborrow(), can_rx, can_tx, baud, twai_mode)
        .into_async()
        .start();

    {
        let mut tbl = CAN_TABLE_STAGING.lock().await;
        tbl.clear();
    }
    let _ = APP_EVENTS.try_send(AppEvent::CanUpdated);
    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(match mode {
        CanBusMode::ListenOnly => Rgb { r: 0, g: 180, b: 140 },
        CanBusMode::Normal => Rgb { r: 255, g: 120, b: 0 },
    }));

    let ret = loop {
        match select(next_cmd(), Timer::after(Duration::from_millis(15))).await {
            Either::First(AnyCmd::Ext(ExtCommand::ReplayCanFrame(rec))) => {
                if mode == CanBusMode::ListenOnly {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("CAN IN LISTEN MODE"));
                    continue;
                }
                let frame_opt = if rec.extended {
                    ExtendedId::new(rec.id & 0x1FFF_FFFF).and_then(|id| {
                        if rec.rtr {
                            EspTwaiFrame::new_remote(id, rec.dlc.min(8) as usize)
                        } else {
                            EspTwaiFrame::new(id, &rec.data[..rec.dlc.min(8) as usize])
                        }
                    })
                } else {
                    StandardId::new((rec.id & 0x7FF) as u16).and_then(|id| {
                        if rec.rtr {
                            EspTwaiFrame::new_remote(id, rec.dlc.min(8) as usize)
                        } else {
                            EspTwaiFrame::new(id, &rec.data[..rec.dlc.min(8) as usize])
                        }
                    })
                };
                if let Some(frame) = frame_opt {
                    let ok = embassy_time::with_timeout(
                        Duration::from_millis(150),
                        twai.transmit_async(&frame),
                    )
                    .await
                    .is_ok_and(|r| r.is_ok());
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if ok {
                        "CAN TX OK"
                    } else {
                        "CAN TX ERR"
                    }));
                } else {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("CAN BAD FRAME"));
                }
            }
            Either::First(AnyCmd::Ext(ExtCommand::StopCan | ExtCommand::Stop)) => break None,
            Either::First(cmd) => break Some(cmd),
            Either::Second(()) => {
                let mut changed = false;
                let mut drained = 0u8;
                let regs = TWAI0::regs();
                while twai.num_available_messages() > 0 && drained < 16 {
                    let mut raw = [0u8; 13];
                    for (i, slot) in raw.iter_mut().enumerate() {
                        *slot = regs.data(i).read().bits() as u8;
                    }
                    regs.cmd().write(|w| w.release_buf().set_bit());
                    let rec = decode_twai_rx_buffer(&raw);
                    {
                        let mut tbl = CAN_TABLE_STAGING.lock().await;
                        let _ = tbl.upsert(rec);
                    }
                    changed = true;
                    drained += 1;
                }
                let rx_err = twai.receive_error_count();
                let tx_err = twai.transmit_error_count();
                let bus_off = twai.is_bus_off();
                {
                    let mut tbl = CAN_TABLE_STAGING.lock().await;
                    if tbl.rx_errors != rx_err || tbl.tx_errors != tx_err || tbl.bus_off != bus_off {
                        tbl.rx_errors = rx_err;
                        tbl.tx_errors = tx_err;
                        tbl.bus_off = bus_off;
                        changed = true;
                    }
                }
                if changed {
                    let _ = APP_EVENTS.try_send(AppEvent::CanUpdated);
                }
            }
        }
    };

    let _ = twai.stop();
    // SAFETY: the Grove pin lock is held until this function returns.
    unsafe { dev.grove_pins.park() };
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
    ret
}

#[cfg(feature = "has-grove-sensors")]
async fn run_i2c_scan(dev: &mut ExtDevices) -> Option<AnyCmd> {
    {
        let mut res = I2C_SCAN_STAGING.lock().await;
        res.reset();
        res.scanning = true;
    }
    let _ = APP_EVENTS.try_send(AppEvent::I2cScanUpdated);

    let mut aborted_cmd: Option<AnyCmd> = None;
    for addr in I2C_SCAN_MIN_ADDR..=I2C_SCAN_MAX_ADDR {
        if let Ok(cmd) = EXT_COMMANDS.try_receive() {
            aborted_cmd = Some(AnyCmd::Ext(cmd));
            break;
        }
        let ack = matches!(
            embassy_time::with_timeout(
                Duration::from_millis(20),
                embedded_hal_async::i2c::I2c::write(&mut dev.i2c, addr, &[]),
            )
            .await,
            Ok(Ok(()))
        );
        if ack {
            let mut res = I2C_SCAN_STAGING.lock().await;
            res.push_addr(addr);
        }
        // Yield every 8 addresses so power_gauge_task and nfc_task are never starved on I2C0.
        if (addr & 0x07) == 0x07 {
            Timer::after(Duration::from_millis(1)).await;
        }
    }

    {
        let mut res = I2C_SCAN_STAGING.lock().await;
        res.scanning = false;
        if aborted_cmd.is_none() {
            res.scan_runs = res.scan_runs.wrapping_add(1);
        }
    }
    let _ = APP_EVENTS.try_send(AppEvent::I2cScanUpdated);
    aborted_cmd
}

#[embassy_executor::task]
pub async fn ext_task(mut dev: ExtDevices) {
    UI_FIRST_FRAME_EXT.wait().await;
    let mut pending: Option<AnyCmd> = None;

    loop {
        let cmd = match pending.take() {
            Some(c) => c,
            None => next_cmd().await,
        };

        pending = match cmd {
            #[cfg(feature = "has-nrf24")]
            AnyCmd::Nrf24(Nrf24Command::StartScanner) => run_nrf24_scanner(&mut dev).await,
            #[cfg(feature = "has-nrf24")]
            AnyCmd::Nrf24(Nrf24Command::StartSniffer { channel, rate }) => {
                run_nrf24_sniffer(&mut dev, channel, rate).await
            }
            #[cfg(feature = "has-gps")]
            AnyCmd::Ext(ExtCommand::StartGps { baud }) => run_gps_reader(&mut dev, baud).await,
            #[cfg(feature = "has-grove-sensors")]
            AnyCmd::Ext(ExtCommand::StartSensors) => run_sensors_monitor(&mut dev).await,
            #[cfg(feature = "has-grove-sensors")]
            AnyCmd::Ext(ExtCommand::StartI2cScan) => run_i2c_scan(&mut dev).await,
            #[cfg(feature = "has-grove-sensors")]
            AnyCmd::Ext(ExtCommand::StartCan { bitrate, mode }) => {
                run_can_sniffer(&mut dev, bitrate, mode).await
            }
            AnyCmd::Ext(
                ExtCommand::Stop | ExtCommand::StopCan | ExtCommand::ReplayCanFrame(_),
            ) => None,
            AnyCmd::Ext(ExtCommand::Quiesce { generation }) => {
                EXT_SLEEP_DONE.store(generation, Ordering::Release);
                None
            }
            #[cfg(feature = "has-nrf24")]
            AnyCmd::Nrf24(
                Nrf24Command::Stop | Nrf24Command::SetChannel(_) | Nrf24Command::SetRate(_),
            ) => None,
            #[cfg(feature = "has-gps")]
            AnyCmd::Ext(ExtCommand::ToggleGpsLog) => None,
            #[cfg(not(feature = "has-grove-sensors"))]
            AnyCmd::Ext(
                ExtCommand::StartSensors | ExtCommand::StartI2cScan | ExtCommand::StartCan { .. },
            ) => None,
            #[cfg(not(feature = "has-gps"))]
            AnyCmd::Ext(ExtCommand::StartGps { .. } | ExtCommand::ToggleGpsLog) => None,
        };
    }
}
