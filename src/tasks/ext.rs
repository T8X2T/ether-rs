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
#[cfg(any(feature = "has-nrf24", feature = "has-gps"))]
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
use crate::{modules::ext::sensors::probe_and_read_sensors, sys::staging::EXT_SENSORS_STAGING};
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
            AnyCmd::Ext(ExtCommand::Stop) => None,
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
            AnyCmd::Ext(ExtCommand::StartSensors) => None,
            #[cfg(not(feature = "has-gps"))]
            AnyCmd::Ext(ExtCommand::StartGps { .. } | ExtCommand::ToggleGpsLog) => None,
        };
    }
}
