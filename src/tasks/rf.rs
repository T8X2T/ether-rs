//! Priority-2 Sub-GHz RF task: CC1101 + RMT OOK capture, analyzer sweep, and borrowed-CH0 TX.

#[cfg(feature = "has-led")]
use crate::{
    hal::led::Rgb,
    sys::bus::{LED_COMMANDS, LedCommand, RMT_TX_BORROW_GATE, acquire_led_ch0, release_led_ch0},
};
use crate::{
    modules::rf::{
        cc1101::{Cc1101, ISM_SCAN_FREQS_MHZ, ModulationProfile, analyzer_bar_for_freq},
        protocols::{MAX_PULSE_TIMINGS, decode_ook, encode_ook},
        rmt_subghz::RmtSubGhz,
        waterfall::{WATERFALL_BANDS, WATERFALL_BINS, WATERFALL_STATE},
    },
    sys::{
        bus::{RF_COMMANDS, RF_SLEEP_DONE, RF_TELEMETRY, RfCommand, RfTelemetry},
        staging::{RF_TX_STAGING, SUB_SAVE_STAGING},
    },
};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_time::{Duration, Timer};
use esp_println::println;
use heapless::Vec;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RfMode {
    Idle,
    Rx,
    Analyzer,
    Waterfall(u8),
}

#[embassy_executor::task]
pub async fn rf_task(mut radio: Cc1101, mut rmt_rf: RmtSubGhz) {
    let _ = radio.reset().await;
    let _ = radio.read_part_version().await;
    let _ = radio.configure_profile(ModulationProfile::Ook650Khz).await;
    let mut active_freq_mhz: f64 = 433.92;
    let _ = radio.set_frequency_mhz(active_freq_mhz).await;

    let mut mode = RfMode::Idle;
    let mut total_pulses: u32 = 0;
    let mut pulse_buf: Vec<i32, MAX_PULSE_TIMINGS> = Vec::new();

    loop {
        match mode {
            RfMode::Rx => {
                let mut peak_rssi: i16 = -120;
                let ev = {
                    let rssi_sampler = async {
                        loop {
                            if let Ok(r) = radio.rssi_dbm().await
                                && r > peak_rssi
                            {
                                peak_rssi = r;
                            }
                            Timer::after(Duration::from_millis(5)).await;
                        }
                    };
                    select3(
                        RF_COMMANDS.receive(),
                        rmt_rf.capture_pulses(&mut pulse_buf),
                        rssi_sampler,
                    )
                    .await
                };
                match ev {
                    Either3::First(cmd) => {
                        rmt_rf.reset_rx();
                        mode =
                            handle_rf_cmd(&mut radio, &mut rmt_rf, &mut active_freq_mhz, cmd, mode)
                                .await;
                    }
                    Either3::Second(count) => {
                        if count > 0 {
                            total_pulses = total_pulses.saturating_add(count as u32);
                            let rssi_dbm = if peak_rssi > -120 {
                                peak_rssi
                            } else {
                                radio.rssi_dbm().await.unwrap_or(-120)
                            };
                            let decoded = decode_ook(&pulse_buf);
                            {
                                let mut tx_buf = RF_TX_STAGING.lock().await;
                                tx_buf.clear();
                                let _ = tx_buf.extend_from_slice(&pulse_buf);
                            }
                            {
                                let mut save_buf = SUB_SAVE_STAGING.lock().await;
                                save_buf.clear();
                                let _ = save_buf.extend_from_slice(&pulse_buf);
                            }
                            let _ = RF_TELEMETRY.try_send(RfTelemetry::Sniffed {
                                rssi_dbm,
                                pulse_count: total_pulses,
                                decoded,
                            });
                        } else {
                            Timer::after(Duration::from_millis(5)).await;
                        }
                    }
                    Either3::Third(()) => {}
                }
            }
            RfMode::Analyzer => {
                match select(
                    RF_COMMANDS.receive(),
                    Timer::after(Duration::from_millis(20)),
                )
                .await
                {
                    Either::First(cmd) => {
                        mode =
                            handle_rf_cmd(&mut radio, &mut rmt_rf, &mut active_freq_mhz, cmd, mode)
                                .await;
                    }
                    Either::Second(()) => {
                        let mut rssi = [-120i16; 7];
                        let mut peak_idx = 0usize;
                        let mut peak_dbm = -128i16;
                        for (i, &freq) in ISM_SCAN_FREQS_MHZ.iter().enumerate() {
                            if !RF_COMMANDS.is_empty() {
                                break;
                            }
                            if radio.set_frequency_mhz(freq).await.is_ok()
                                && radio.enter_rx().await.is_ok()
                            {
                                Timer::after(Duration::from_millis(3)).await;
                                let val = radio.rssi_dbm().await.unwrap_or(-120);
                                let bar = analyzer_bar_for_freq(freq);
                                if val > rssi[bar] {
                                    rssi[bar] = val;
                                }
                                if val > peak_dbm {
                                    peak_dbm = val;
                                    peak_idx = i;
                                }
                            }
                        }
                        let _ = RF_TELEMETRY.try_send(RfTelemetry::AnalyzerSweep {
                            rssi,
                            peak_idx,
                            peak_dbm,
                        });
                    }
                }
            }
            RfMode::Waterfall(band_idx) => {
                match select(
                    RF_COMMANDS.receive(),
                    Timer::after(Duration::from_millis(15)),
                )
                .await
                {
                    Either::First(cmd) => {
                        mode =
                            handle_rf_cmd(&mut radio, &mut rmt_rf, &mut active_freq_mhz, cmd, mode)
                                .await;
                    }
                    Either::Second(()) => {
                        let band = &WATERFALL_BANDS[(band_idx as usize) % WATERFALL_BANDS.len()];
                        let mut row = [-120i8; WATERFALL_BINS];
                        let mut aborted = false;
                        for (bin, slot) in row.iter_mut().enumerate() {
                            if !RF_COMMANDS.is_empty() {
                                aborted = true;
                                break;
                            }
                            let freq = band.freq_for_bin(bin);
                            if radio.set_frequency_mhz(freq).await.is_ok()
                                && radio.enter_rx().await.is_ok()
                            {
                                Timer::after(Duration::from_millis(2)).await;
                                let val = radio.rssi_dbm().await.unwrap_or(-120);
                                *slot = val.clamp(-128, 0) as i8;
                            }
                        }
                        if !aborted {
                            let (peak_bin, peak_dbm) = {
                                let mut guard = WATERFALL_STATE.lock().await;
                                if let Some(wf) = guard.as_mut() {
                                    wf.push_row(&row)
                                } else {
                                    let mut best_b = 0u8;
                                    let mut best_v = -128i16;
                                    for (i, &v) in row.iter().enumerate() {
                                        if (v as i16) > best_v {
                                            best_v = v as i16;
                                            best_b = i as u8;
                                        }
                                    }
                                    (best_b, best_v)
                                }
                            };
                            let _ = RF_TELEMETRY
                                .try_send(RfTelemetry::WaterfallRow { peak_bin, peak_dbm });
                        }
                    }
                }
            }
            RfMode::Idle => {
                let cmd = RF_COMMANDS.receive().await;
                mode =
                    handle_rf_cmd(&mut radio, &mut rmt_rf, &mut active_freq_mhz, cmd, mode).await;
            }
        }
    }
}

async fn transmit_ook_borrowed(
    radio: &mut Cc1101,
    rmt_rf: &mut RmtSubGhz,
    tx_freq_mhz: f64,
    tx_preset: ModulationProfile,
    restore_freq_mhz: f64,
    return_to_rx: bool,
    repeats: u8,
) {
    #[cfg(feature = "has-led")]
    let _tx_gate = RMT_TX_BORROW_GATE.lock().await;
    let pulses = RF_TX_STAGING.lock().await;
    if pulses.is_empty() {
        return;
    }

    #[cfg(feature = "has-led")]
    let Some(mut ch0) = acquire_led_ch0().await else {
        return;
    };

    let ch6 = rmt_rf.release_rx();
    let switched_preset = tx_preset != ModulationProfile::Ook650Khz;
    let profile_ok = if switched_preset {
        radio.configure_profile(tx_preset).await.is_ok()
    } else {
        true
    };
    let tx_ok = if profile_ok
        && radio.set_frequency_mhz(tx_freq_mhz).await.is_ok()
        && radio.enter_tx().await.is_ok()
    {
        #[cfg(feature = "has-led")]
        {
            let (res, returned_ch0) = rmt_rf
                .transmit_with_ch0(ch0, &pulses, repeats.clamp(1, 10))
                .await;
            ch0 = returned_ch0;
            res.is_ok()
        }
        #[cfg(not(feature = "has-led"))]
        {
            match rmt_rf
                .transmit_dedicated(&pulses, repeats.clamp(1, 10))
                .await
            {
                Some(Ok(())) => true,
                Some(Err(e)) => {
                    println!("[rf] TX failed: {:?}", e);
                    false
                }
                None => {
                    println!("[rf] dedicated TX channel unavailable");
                    false
                }
            }
        }
    } else {
        false
    };
    if !tx_ok {
        println!(
            "[rf] TX setup/transmit failed (freq={:.2} MHz)",
            tx_freq_mhz
        );
    }
    drop(pulses);

    if switched_preset {
        let _ = radio.configure_profile(ModulationProfile::Ook650Khz).await;
    }
    let _ = radio.set_frequency_mhz(restore_freq_mhz).await;
    if return_to_rx {
        let _ = radio.enter_rx().await;
    } else {
        let _ = radio.set_idle().await;
    }

    if let Some(ch6) = ch6 {
        rmt_rf.reattach_rx(ch6);
    }
    #[cfg(feature = "has-led")]
    release_led_ch0(ch0).await;
}

async fn handle_rf_cmd(
    radio: &mut Cc1101,
    rmt_rf: &mut RmtSubGhz,
    active_freq_mhz: &mut f64,
    cmd: RfCommand,
    mode: RfMode,
) -> RfMode {
    match cmd {
        RfCommand::SetFreq(mhz) => {
            *active_freq_mhz = mhz;
            let _ = radio.set_frequency_mhz(mhz).await;
            if mode == RfMode::Rx {
                let _ = radio.enter_rx().await;
            }
            mode
        }
        RfCommand::StartRx => {
            let _ = radio.set_frequency_mhz(*active_freq_mhz).await;
            let _ = radio.enter_rx().await;
            #[cfg(feature = "has-led")]
            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 180,
                b: 255,
            }));
            RfMode::Rx
        }
        RfCommand::StartAnalyzer => {
            #[cfg(feature = "has-led")]
            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 180,
                b: 255,
            }));
            RfMode::Analyzer
        }
        RfCommand::StartWaterfall { band_idx } => {
            #[cfg(feature = "has-led")]
            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 0,
                g: 180,
                b: 255,
            }));
            RfMode::Waterfall(band_idx % (WATERFALL_BANDS.len() as u8))
        }
        RfCommand::SetWaterfallBand(band_idx) => {
            let idx = band_idx % (WATERFALL_BANDS.len() as u8);
            {
                let mut guard = WATERFALL_STATE.lock().await;
                if let Some(wf) = guard.as_mut() {
                    wf.clear_for_band(idx);
                }
            }
            if matches!(mode, RfMode::Waterfall(_)) {
                RfMode::Waterfall(idx)
            } else {
                mode
            }
        }
        RfCommand::StopRx => {
            let _ = radio.set_idle().await;
            let _ = radio.set_frequency_mhz(*active_freq_mhz).await;
            #[cfg(feature = "has-led")]
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
            RfMode::Idle
        }
        RfCommand::TransmitRaw => {
            transmit_ook_borrowed(
                radio,
                rmt_rf,
                *active_freq_mhz,
                ModulationProfile::Ook650Khz,
                *active_freq_mhz,
                mode == RfMode::Rx,
                3,
            )
            .await;
            mode
        }
        RfCommand::TransmitTempFreq { freq_mhz, preset } => {
            transmit_ook_borrowed(
                radio,
                rmt_rf,
                freq_mhz,
                preset,
                *active_freq_mhz,
                mode == RfMode::Rx,
                3,
            )
            .await;
            mode
        }
        RfCommand::TransmitCustom {
            freq_mhz,
            preset,
            decoded,
            raw_pattern,
            repeats,
        } => {
            {
                let mut tx_buf = RF_TX_STAGING.lock().await;
                tx_buf.clear();
                if let Some(dec) = decoded {
                    let encoded = encode_ook(&dec);
                    let _ = tx_buf.extend_from_slice(&encoded);
                } else {
                    // Raw 16-bit OOK pulse train (TE = 350 us)
                    let te = 350i32;
                    for i in (0..16).rev() {
                        if ((raw_pattern >> i) & 1) == 1 {
                            let _ = tx_buf.push(3 * te);
                            let _ = tx_buf.push(-te);
                        } else {
                            let _ = tx_buf.push(te);
                            let _ = tx_buf.push(-(3 * te));
                        }
                    }
                    let _ = tx_buf.push(te);
                    let _ = tx_buf.push(-(31 * te));
                }
            }
            #[cfg(feature = "has-led")]
            let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                r: 255,
                g: 90,
                b: 0,
            }));
            transmit_ook_borrowed(
                radio,
                rmt_rf,
                freq_mhz,
                preset,
                *active_freq_mhz,
                mode == RfMode::Rx,
                repeats,
            )
            .await;
            #[cfg(feature = "has-led")]
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
            mode
        }
        RfCommand::Sleep => {
            let _ = radio.sleep().await;
            RF_SLEEP_DONE.signal(());
            RfMode::Idle
        }
    }
}
