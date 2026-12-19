//! PN532 I2C NFC task: full 1K/4K/NTAG216 dump, write/clone, TgInitAsTarget emulate, and I2C recovery.

use crate::{
    hal::{
        board::{Pn532Device, recover_i2c0_runtime},
        led::Rgb,
    },
    modules::{
        nfc::protocols::{NfcDeviceType, classify_iso14443a, is_writable_ntag_page},
        pn532_hardware::Pn532,
    },
    sys::{
        bus::{
            APP_EVENTS, AppEvent, LED_COMMANDS, LedCommand, NFC_COMMANDS, NFC_SLEEP_DONE,
            NfcCommand,
        },
        staging::{NFC_CUSTOM_KEYS, NFC_NDEF_TX_STAGING, NFC_SAVE_STAGING},
    },
};
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer};
use esp_println::println;
use heapless::Vec;

#[derive(Clone, Copy, PartialEq, Eq)]
enum NfcMode {
    Idle,
    Poll { dump: bool },
    Emv,
    Srix,
    SrixWrite,
    Write,
    WriteNdef,
    Emulate,
}

async fn probe_and_configure_pn532(pn532: &mut Pn532) -> Option<(u8, u8)> {
    pn532.reset().await;
    match pn532.get_firmware_version().await {
        Ok(fw) => {
            let sam_ok = pn532.sam_configuration().await.is_ok();
            let irq_low = pn532.irq_is_low();
            println!(
                "[nfc] PN532 fw=0x{:02X} v{}.{} irq={} sam={}",
                fw.ic, fw.ver, fw.rev, irq_low as u8, sam_ok as u8
            );
            let _ = APP_EVENTS.try_send(AppEvent::NfcStatus {
                ok: sam_ok,
                ver: fw.ver,
                rev: fw.rev,
                irq_low,
            });
            sam_ok.then_some((fw.ver, fw.rev))
        }
        Err(_) => {
            let irq_low = pn532.irq_is_low();
            println!("[nfc] PN532 probe failed irq={}", irq_low as u8);
            let _ = APP_EVENTS.try_send(AppEvent::NfcStatus {
                ok: false,
                ver: 0,
                rev: 0,
                irq_low,
            });
            None
        }
    }
}

async fn flash_nfc_led_and_restore(rgb: Rgb, pending_cmd: &mut Option<NfcCommand>) {
    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(rgb));
    if let Either::First(cmd) = select(
        NFC_COMMANDS.receive(),
        Timer::after(Duration::from_millis(180)),
    )
    .await
    {
        *pending_cmd = Some(cmd);
    }
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
}

#[embassy_executor::task]
pub async fn nfc_task(dev: Pn532Device) {
    let mut pn532 = Pn532::new(dev);
    let mut fw_info = probe_and_configure_pn532(&mut pn532).await;
    let mut mode = NfcMode::Idle;
    let mut armed = false;
    let mut idle_ticks: u16 = 0;
    let mut consecutive_i2c_errs: u8 = 0;
    let mut pending_cmd: Option<NfcCommand> = None;

    loop {
        match mode {
            NfcMode::Idle => match match pending_cmd.take() {
                Some(c) => c,
                None => NFC_COMMANDS.receive().await,
            } {
                NfcCommand::StartPoll { dump } => {
                    if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                        fw_info = probe_and_configure_pn532(&mut pn532).await;
                    }
                    armed =
                        fw_info.is_some() && pn532.start_passive_target_detection().await.is_ok();
                    if let Some((ver, rev)) = fw_info {
                        let _ = APP_EVENTS.try_send(AppEvent::NfcStatus {
                            ok: true,
                            ver,
                            rev,
                            irq_low: pn532.irq_is_low(),
                        });
                    }
                    idle_ticks = 0;
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 255,
                        g: 128,
                        b: 0,
                    }));
                    mode = NfcMode::Poll { dump };
                }
                NfcCommand::StartEmv => {
                    if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                        fw_info = probe_and_configure_pn532(&mut pn532).await;
                    }
                    armed =
                        fw_info.is_some() && pn532.start_passive_target_detection().await.is_ok();
                    idle_ticks = 0;
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 0,
                        g: 160,
                        b: 255,
                    }));
                    mode = NfcMode::Emv;
                }
                NfcCommand::StartSrix => {
                    if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                        fw_info = probe_and_configure_pn532(&mut pn532).await;
                    }
                    armed = false;
                    idle_ticks = 0;
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 255,
                        g: 180,
                        b: 0,
                    }));
                    mode = NfcMode::Srix;
                }
                NfcCommand::StartWrite => {
                    if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                        fw_info = probe_and_configure_pn532(&mut pn532).await;
                    }
                    let is_srix = {
                        let guard = NFC_SAVE_STAGING.lock().await;
                        guard
                            .as_ref()
                            .is_some_and(|d| d.device_type == NfcDeviceType::Srix4k)
                    };
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 255,
                        g: 64,
                        b: 0,
                    }));
                    idle_ticks = 0;
                    if is_srix {
                        armed = false;
                        mode = NfcMode::SrixWrite;
                    } else {
                        armed = fw_info.is_some()
                            && pn532.start_passive_target_detection().await.is_ok();
                        mode = NfcMode::Write;
                    }
                }
                NfcCommand::StartWriteNdef => {
                    if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                        fw_info = probe_and_configure_pn532(&mut pn532).await;
                    }
                    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                        r: 255,
                        g: 120,
                        b: 0,
                    }));
                    idle_ticks = 0;
                    armed = fw_info.is_some()
                        && pn532.start_passive_target_detection().await.is_ok();
                    mode = NfcMode::WriteNdef;
                }
                NfcCommand::StartEmulate => {
                    if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                        fw_info = probe_and_configure_pn532(&mut pn532).await;
                    }
                    let emu_params = {
                        let guard = NFC_SAVE_STAGING.lock().await;
                        guard.as_ref().map(|d| (d.uid.clone(), d.atqa, d.sak))
                    };
                    if let Some((uid, atqa, sak)) = emu_params
                        && fw_info.is_some()
                        && pn532.start_emulate_iso14443a(&uid, atqa, sak).await.is_ok()
                    {
                        let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                            r: 180,
                            g: 0,
                            b: 255,
                        }));
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("NFC EMU ON"));
                        mode = NfcMode::Emulate;
                    } else {
                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile("EMU FAIL"));
                    }
                }
                NfcCommand::StopPoll => {
                    armed = false;
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                }
                NfcCommand::PowerDown => {
                    armed = false;
                    let _ = pn532.power_down().await;
                    NFC_SLEEP_DONE.signal(());
                }
            },
            NfcMode::Emulate => match select(
                NFC_COMMANDS.receive(),
                Timer::after(Duration::from_millis(250)),
            )
            .await
            {
                Either::First(cmd) => match cmd {
                    NfcCommand::StopPoll => {
                        let _ = pn532.sam_configuration().await;
                        let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                        mode = NfcMode::Idle;
                    }
                    NfcCommand::PowerDown => {
                        let _ = pn532.power_down().await;
                        NFC_SLEEP_DONE.signal(());
                        mode = NfcMode::Idle;
                    }
                    other => {
                        pending_cmd = Some(other);
                        mode = NfcMode::Idle;
                    }
                },
                Either::Second(()) => {}
            },
            NfcMode::Srix | NfcMode::SrixWrite => {
                match select(
                    NFC_COMMANDS.receive(),
                    Timer::after(Duration::from_millis(80)),
                )
                .await
                {
                    Either::First(cmd) => match cmd {
                        NfcCommand::StopPoll => {
                            let _ = pn532.sam_configuration().await;
                            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                            mode = NfcMode::Idle;
                        }
                        NfcCommand::PowerDown => {
                            let _ = pn532.power_down().await;
                            NFC_SLEEP_DONE.signal(());
                            mode = NfcMode::Idle;
                        }
                        other => {
                            pending_cmd = Some(other);
                            mode = NfcMode::Idle;
                        }
                    },
                    Either::Second(()) => {
                        if let Some(uid) = pn532.srix_initiate_and_select().await {
                            if mode == NfcMode::SrixWrite {
                                let written = {
                                    let slot = NFC_SAVE_STAGING.lock().await;
                                    if let Some(dump_ref) = slot.as_ref() {
                                        let (w, _s) = pn532.write_srix_dump(dump_ref).await;
                                        w
                                    } else {
                                        0
                                    }
                                };
                                let _ = APP_EVENTS.try_send(AppEvent::SavedFile(if written > 0 {
                                    "SRIX WRITTEN"
                                } else {
                                    "WRITE FAIL"
                                }));
                                flash_nfc_led_and_restore(
                                    if written > 0 {
                                        Rgb {
                                            r: 0,
                                            g: 220,
                                            b: 48,
                                        }
                                    } else {
                                        Rgb { r: 220, g: 0, b: 0 }
                                    },
                                    &mut pending_cmd,
                                )
                                .await;
                                mode = NfcMode::Idle;
                                continue;
                            }
                            let (cancelled, pages, uid_out) = {
                                let mut slot = NFC_SAVE_STAGING.lock().await;
                                let out = slot.reset_in_place(
                                    NfcDeviceType::Srix4k,
                                    Vec::new(),
                                    [0, 0],
                                    0,
                                );
                                let cancelled = pn532
                                    .dump_srix_into(&uid, out, || !NFC_COMMANDS.is_empty())
                                    .await;
                                (cancelled, out.pages.len() as u16, out.uid.clone())
                            };
                            if cancelled {
                                if let Ok(cmd) = NFC_COMMANDS.try_receive() {
                                    match cmd {
                                        NfcCommand::StopPoll => {
                                            let _ = pn532.sam_configuration().await;
                                            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                                            mode = NfcMode::Idle;
                                        }
                                        NfcCommand::PowerDown => {
                                            let _ = pn532.power_down().await;
                                            NFC_SLEEP_DONE.signal(());
                                            mode = NfcMode::Idle;
                                        }
                                        other => {
                                            pending_cmd = Some(other);
                                            mode = NfcMode::Idle;
                                        }
                                    }
                                } else {
                                    mode = NfcMode::Idle;
                                }
                                continue;
                            }
                            let _ = embassy_time::with_timeout(
                                Duration::from_millis(50),
                                APP_EVENTS.send(AppEvent::NfcTag {
                                    device_type: NfcDeviceType::Srix4k,
                                    uid: uid_out,
                                    atqa: [0x00, 0x00],
                                    sak: 0x00,
                                    blocks: 0,
                                    pages,
                                }),
                            )
                            .await;
                            flash_nfc_led_and_restore(
                                Rgb {
                                    r: 0,
                                    g: 220,
                                    b: 48,
                                },
                                &mut pending_cmd,
                            )
                            .await;
                            mode = NfcMode::Idle;
                        }
                    }
                }
            }
            NfcMode::Poll { .. } | NfcMode::Emv | NfcMode::Write | NfcMode::WriteNdef => {
                if !armed {
                    match select(
                        NFC_COMMANDS.receive(),
                        Timer::after(Duration::from_millis(250)),
                    )
                    .await
                    {
                        Either::First(cmd) => match cmd {
                            NfcCommand::StartPoll { dump: d } => mode = NfcMode::Poll { dump: d },
                            NfcCommand::StartEmv => mode = NfcMode::Emv,
                            NfcCommand::StartSrix => mode = NfcMode::Srix,
                            NfcCommand::StartWrite => {
                                pending_cmd = Some(NfcCommand::StartWrite);
                                mode = NfcMode::Idle;
                            }
                            NfcCommand::StartWriteNdef => {
                                pending_cmd = Some(NfcCommand::StartWriteNdef);
                                mode = NfcMode::Idle;
                            }
                            NfcCommand::StartEmulate => {
                                pending_cmd = Some(NfcCommand::StartEmulate);
                                mode = NfcMode::Idle;
                            }
                            NfcCommand::StopPoll => {
                                let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                                mode = NfcMode::Idle;
                            }
                            NfcCommand::PowerDown => {
                                let _ = pn532.power_down().await;
                                NFC_SLEEP_DONE.signal(());
                                mode = NfcMode::Idle;
                            }
                        },
                        Either::Second(()) => {
                            if fw_info.is_none() || pn532.sam_configuration().await.is_err() {
                                fw_info = probe_and_configure_pn532(&mut pn532).await;
                            }
                            armed = fw_info.is_some()
                                && pn532.start_passive_target_detection().await.is_ok();
                            if armed {
                                consecutive_i2c_errs = 0;
                            } else {
                                consecutive_i2c_errs = consecutive_i2c_errs.saturating_add(1);
                                if consecutive_i2c_errs >= 3 {
                                    recover_i2c0_runtime(pn532.i2c_bus()).await;
                                    fw_info = probe_and_configure_pn532(&mut pn532).await;
                                    consecutive_i2c_errs = 0;
                                }
                            }
                            idle_ticks = 0;
                        }
                    }
                    continue;
                }

                match select(NFC_COMMANDS.receive(), pn532.wait_irq_low_or_tick(40)).await {
                    Either::First(cmd) => match cmd {
                        NfcCommand::StartPoll { dump: d } => {
                            armed = fw_info.is_some()
                                && pn532.start_passive_target_detection().await.is_ok();
                            idle_ticks = 0;
                            mode = NfcMode::Poll { dump: d };
                        }
                        NfcCommand::StartEmv => {
                            armed = fw_info.is_some()
                                && pn532.start_passive_target_detection().await.is_ok();
                            idle_ticks = 0;
                            mode = NfcMode::Emv;
                        }
                        NfcCommand::StartSrix => {
                            armed = false;
                            idle_ticks = 0;
                            mode = NfcMode::Srix;
                        }
                        NfcCommand::StartWrite => {
                            armed = false;
                            pending_cmd = Some(NfcCommand::StartWrite);
                            mode = NfcMode::Idle;
                        }
                        NfcCommand::StartWriteNdef => {
                            armed = false;
                            pending_cmd = Some(NfcCommand::StartWriteNdef);
                            mode = NfcMode::Idle;
                        }
                        NfcCommand::StartEmulate => {
                            armed = false;
                            pending_cmd = Some(NfcCommand::StartEmulate);
                            mode = NfcMode::Idle;
                        }
                        NfcCommand::StopPoll => {
                            armed = false;
                            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                            mode = NfcMode::Idle;
                        }
                        NfcCommand::PowerDown => {
                            armed = false;
                            let _ = pn532.power_down().await;
                            NFC_SLEEP_DONE.signal(());
                            mode = NfcMode::Idle;
                        }
                    },
                    Either::Second(irq_ready) => {
                        let ready = irq_ready || pn532.poll_i2c_ready().await;
                        if ready {
                            armed = false;
                            if let Ok(Some(tag)) = pn532.read_detected_passive_target().await {
                                let custom_keys = NFC_CUSTOM_KEYS.lock().await;
                                match mode {
                                    NfcMode::Poll { dump } => {
                                        let mut slot = NFC_SAVE_STAGING.lock().await;
                                        let out = slot.reset_in_place(
                                            NfcDeviceType::Iso14443a,
                                            Vec::new(),
                                            [0, 0],
                                            0,
                                        );
                                        let cancelled_cmd = if dump {
                                            let cancelled = pn532
                                                .dump_tag_into(&tag, &custom_keys, out, || {
                                                    !NFC_COMMANDS.is_empty()
                                                })
                                                .await;
                                            if cancelled {
                                                NFC_COMMANDS.try_receive().ok()
                                            } else {
                                                None
                                            }
                                        } else {
                                            let dev_type =
                                                classify_iso14443a(tag.atqa, tag.sak, None);
                                            out.device_type = dev_type;
                                            out.uid.clear();
                                            let _ = out.uid.extend_from_slice(&tag.uid);
                                            out.atqa = tag.atqa;
                                            out.sak = tag.sak;
                                            out.ats.clear();
                                            let _ = out.ats.extend_from_slice(&tag.ats);
                                            out.blocks.clear();
                                            out.pages.clear();
                                            out.emv = None;
                                            None
                                        };
                                        if let Some(cmd) = cancelled_cmd {
                                            drop(slot);
                                            drop(custom_keys);
                                            match cmd {
                                                NfcCommand::StopPoll => {
                                                    let _ = pn532.sam_configuration().await;
                                                    let _ = LED_COMMANDS
                                                        .try_send(LedCommand::RestoreUser);
                                                    mode = NfcMode::Idle;
                                                }
                                                NfcCommand::PowerDown => {
                                                    let _ = pn532.power_down().await;
                                                    NFC_SLEEP_DONE.signal(());
                                                    mode = NfcMode::Idle;
                                                }
                                                other => {
                                                    pending_cmd = Some(other);
                                                    mode = NfcMode::Idle;
                                                }
                                            }
                                            continue;
                                        }
                                        let blocks = out.blocks.len() as u16;
                                        let pages = out.pages.len() as u16;
                                        let device_type = out.device_type;
                                        let uid = out.uid.clone();
                                        let atqa = out.atqa;
                                        let sak = out.sak;
                                        drop(slot);
                                        drop(custom_keys);

                                        let _ = embassy_time::with_timeout(
                                            Duration::from_millis(50),
                                            APP_EVENTS.send(AppEvent::NfcTag {
                                                device_type,
                                                uid,
                                                atqa,
                                                sak,
                                                blocks,
                                                pages,
                                            }),
                                        )
                                        .await;
                                        flash_nfc_led_and_restore(
                                            Rgb {
                                                r: 0,
                                                g: 220,
                                                b: 48,
                                            },
                                            &mut pending_cmd,
                                        )
                                        .await;
                                        mode = NfcMode::Idle;
                                    }
                                    NfcMode::Emv => {
                                        let (uid, atqa, sak) = {
                                            let mut slot = NFC_SAVE_STAGING.lock().await;
                                            let out = slot.reset_in_place(
                                                NfcDeviceType::EmvIsoDep,
                                                Vec::new(),
                                                [0, 0],
                                                0,
                                            );
                                            let _ = pn532.read_emv_into(&tag, out).await;
                                            (out.uid.clone(), out.atqa, out.sak)
                                        };
                                        drop(custom_keys);
                                        let _ = embassy_time::with_timeout(
                                            Duration::from_millis(50),
                                            APP_EVENTS.send(AppEvent::NfcTag {
                                                device_type: NfcDeviceType::EmvIsoDep,
                                                uid,
                                                atqa,
                                                sak,
                                                blocks: 0,
                                                pages: 0,
                                            }),
                                        )
                                        .await;
                                        flash_nfc_led_and_restore(
                                            Rgb {
                                                r: 0,
                                                g: 220,
                                                b: 48,
                                            },
                                            &mut pending_cmd,
                                        )
                                        .await;
                                        mode = NfcMode::Idle;
                                    }
                                    NfcMode::Write => {
                                        let slot = NFC_SAVE_STAGING.lock().await;
                                        let written = if let Some(dump_ref) = slot.as_ref() {
                                            if dump_ref.device_type == NfcDeviceType::Srix4k {
                                                if pn532.srix_initiate_and_select().await.is_some()
                                                {
                                                    let (w, _s) =
                                                        pn532.write_srix_dump(dump_ref).await;
                                                    w
                                                } else {
                                                    0
                                                }
                                            } else {
                                                let (w, _s) = pn532
                                                    .write_dump(&tag, dump_ref, &custom_keys)
                                                    .await;
                                                w
                                            }
                                        } else {
                                            0
                                        };
                                        drop(slot);
                                        drop(custom_keys);
                                        let _ = APP_EVENTS.try_send(AppEvent::SavedFile(
                                            if written > 0 {
                                                "NFC WRITTEN"
                                            } else {
                                                "WRITE FAIL"
                                            },
                                        ));
                                        flash_nfc_led_and_restore(
                                            if written > 0 {
                                                Rgb {
                                                    r: 0,
                                                    g: 220,
                                                    b: 48,
                                                }
                                            } else {
                                                Rgb { r: 220, g: 0, b: 0 }
                                            },
                                            &mut pending_cmd,
                                        )
                                        .await;
                                        mode = NfcMode::Idle;
                                    }
                                    NfcMode::WriteNdef => {
                                        drop(custom_keys);
                                        let payload = { NFC_NDEF_TX_STAGING.lock().await.clone() };
                                        let cc_size = if tag.sak == 0x00 {
                                            pn532
                                                .mifare_read_block(tag.target_num, 0)
                                                .await
                                                .ok()
                                                .map(|hdr| hdr[14])
                                        } else {
                                            None
                                        };
                                        let exact_type =
                                            classify_iso14443a(tag.atqa, tag.sak, cc_size);
                                        let is_ntag = matches!(
                                            exact_type,
                                            NfcDeviceType::Ntag213
                                                | NfcDeviceType::Ntag215
                                                | NfcDeviceType::Ntag216
                                                | NfcDeviceType::Ultralight
                                        );
                                        let mut status_msg = "NDEF WRITE ERR";
                                        let mut ok = false;
                                        if !is_ntag {
                                            status_msg = "NOT NTAG TAG";
                                        } else if payload.is_empty() || !payload.len().is_multiple_of(4)
                                        {
                                            status_msg = "NDEF EMPTY";
                                        } else {
                                            let pages_needed = payload.len() / 4;
                                            let fits = (0..pages_needed).all(|i| {
                                                is_writable_ntag_page(exact_type, 4 + i as u8)
                                            });
                                            if !fits {
                                                status_msg = "NDEF TOO BIG";
                                            } else {
                                                let mut all_ok = true;
                                                let mut cancelled = false;
                                                for (i, chunk) in payload.chunks_exact(4).enumerate()
                                                {
                                                    if let Ok(cmd) = NFC_COMMANDS.try_receive() {
                                                        pending_cmd = Some(cmd);
                                                        cancelled = true;
                                                        break;
                                                    }
                                                    let page = 4 + i as u8;
                                                    let pg4 =
                                                        [chunk[0], chunk[1], chunk[2], chunk[3]];
                                                    if pn532
                                                        .ntag_write_page(
                                                            tag.target_num,
                                                            page,
                                                            &pg4,
                                                        )
                                                        .await
                                                        .is_err()
                                                    {
                                                        all_ok = false;
                                                        break;
                                                    }
                                                }
                                                if cancelled {
                                                    mode = NfcMode::Idle;
                                                    continue;
                                                }
                                                if all_ok {
                                                    ok = true;
                                                    status_msg = "NDEF WRITTEN";
                                                }
                                            }
                                        }
                                        let _ =
                                            APP_EVENTS.try_send(AppEvent::SavedFile(status_msg));
                                        flash_nfc_led_and_restore(
                                            if ok {
                                                Rgb {
                                                    r: 0,
                                                    g: 220,
                                                    b: 48,
                                                }
                                            } else {
                                                Rgb { r: 220, g: 0, b: 0 }
                                            },
                                            &mut pending_cmd,
                                        )
                                        .await;
                                        mode = NfcMode::Idle;
                                    }
                                    _ => {}
                                }
                            } else {
                                Timer::after(Duration::from_millis(20)).await;
                                armed = pn532.start_passive_target_detection().await.is_ok();
                                idle_ticks = 0;
                            }
                        } else {
                            idle_ticks = idle_ticks.saturating_add(1);
                            if idle_ticks >= 25 {
                                idle_ticks = 0;
                                armed = pn532.start_passive_target_detection().await.is_ok();
                            }
                        }
                    }
                }
            }
        }
    }
}
