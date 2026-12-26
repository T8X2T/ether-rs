//! Infrared RMT transceiver task: raw/decoded RX, TV-B-Gone, and borrowed-CH0 TX.

use crate::{
    hal::led::Rgb,
    modules::ir::{
        protocols::{TVBGONE_CODES, encode_ir},
        rmt_ir::IrTransceiver,
        types::{IrPinMode, MAX_IR_TIMINGS},
        universal::IrUniversalCategory,
    },
    sys::{
        bus::{
            APP_EVENTS, AppEvent, GROVE_PINS_LOCK, IR_ALT_PINS_ACTIVE, IR_COMMANDS, IR_TELEMETRY,
            IrCommand, IrTelemetry, LED_COMMANDS, LedCommand, RMT_TX_BORROW_GATE, acquire_led_ch0,
            release_led_ch0,
        },
        staging::IR_RAW_STAGING,
    },
};
use core::sync::atomic::Ordering;
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer};
use heapless::Vec;

#[derive(Clone, Copy, PartialEq, Eq)]
enum IrMode {
    Idle,
    Rx,
}

async fn transmit_ir_borrowed(ir: &mut IrTransceiver, freq_hz: u32, timings: &[i32]) {
    if timings.is_empty() {
        return;
    }
    crate::sys::power_ctl::peripheral_rail_acquire(crate::sys::rail_logic::RailConsumer::Ir).await;
    let _tx_gate = RMT_TX_BORROW_GATE.lock().await;
    let Some(ch0) = acquire_led_ch0().await else {
        crate::sys::power_ctl::peripheral_rail_release(crate::sys::rail_logic::RailConsumer::Ir);
        return;
    };
    let (_, ch0) = ir.transmit_raw_with_ch0(ch0, freq_hz, timings).await;
    release_led_ch0(ch0).await;
    crate::sys::power_ctl::peripheral_rail_release(crate::sys::rail_logic::RailConsumer::Ir);
}

async fn run_tvbgone(ir: &mut IrTransceiver) -> Option<IrCommand> {
    let total = TVBGONE_CODES.len() as u8;
    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb { r: 0, g: 0, b: 0 }));

    for (idx, frame) in TVBGONE_CODES.iter().enumerate() {
        if let Ok(cmd) = IR_COMMANDS.try_receive() {
            let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
                sent: idx as u8,
                total,
                proto: "Aborted",
                done: true,
            });
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
            return Some(cmd);
        }

        let encoded = encode_ir(frame);
        transmit_ir_borrowed(ir, frame.protocol.carrier_hz(), &encoded).await;

        let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
            sent: (idx + 1) as u8,
            total,
            proto: frame.protocol.flipper_name(),
            done: false,
        });

        match select(
            IR_COMMANDS.receive(),
            Timer::after(Duration::from_millis(65)),
        )
        .await
        {
            Either::First(cmd) => {
                let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
                    sent: (idx + 1) as u8,
                    total,
                    proto: "Aborted",
                    done: true,
                });
                let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                return Some(cmd);
            }
            Either::Second(()) => {}
        }
    }

    let _ = APP_EVENTS.try_send(AppEvent::TvBGoneProgress {
        sent: total,
        total,
        proto: "Complete",
        done: true,
    });
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
    None
}

async fn run_universal_sweep(
    ir: &mut IrTransceiver,
    category: IrUniversalCategory,
) -> Option<IrCommand> {
    let table = category.codes();
    let total = table.len() as u8;
    let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb { r: 0, g: 0, b: 0 }));

    for (idx, entry) in table.iter().enumerate() {
        if let Ok(cmd) = IR_COMMANDS.try_receive() {
            let _ = APP_EVENTS.try_send(AppEvent::IrUniversalProgress {
                sent: idx as u8,
                total,
                brand: "Aborted",
                action: "",
                done: true,
            });
            let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
            return Some(cmd);
        }

        let encoded = encode_ir(&entry.frame);
        transmit_ir_borrowed(ir, entry.frame.protocol.carrier_hz(), &encoded).await;

        let _ = APP_EVENTS.try_send(AppEvent::IrUniversalProgress {
            sent: (idx + 1) as u8,
            total,
            brand: entry.brand,
            action: entry.action,
            done: false,
        });

        match select(
            IR_COMMANDS.receive(),
            Timer::after(Duration::from_millis(65)),
        )
        .await
        {
            Either::First(cmd) => {
                let _ = APP_EVENTS.try_send(AppEvent::IrUniversalProgress {
                    sent: (idx + 1) as u8,
                    total,
                    brand: "Aborted",
                    action: "",
                    done: true,
                });
                let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                return Some(cmd);
            }
            Either::Second(()) => {}
        }
    }

    let _ = APP_EVENTS.try_send(AppEvent::IrUniversalProgress {
        sent: total,
        total,
        brand: "Complete",
        action: "Done",
        done: true,
    });
    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
    None
}

#[embassy_executor::task]
pub async fn ir_task(mut ir: IrTransceiver) {
    let mut mode = IrMode::Idle;
    let mut ir_buf: Vec<i32, MAX_IR_TIMINGS> = Vec::new();
    let mut pending_cmd: Option<IrCommand> = None;

    loop {
        let cmd = if let Some(c) = pending_cmd.take() {
            c
        } else {
            match mode {
                IrMode::Rx => {
                    match select(IR_COMMANDS.receive(), ir.capture_raw(&mut ir_buf)).await {
                        Either::First(c) => {
                            ir.reset_rx();
                            c
                        }
                        Either::Second(count) => {
                            if count > 0 {
                                let frame = IrTransceiver::decode(&ir_buf);
                                {
                                    let mut raw = IR_RAW_STAGING.lock().await;
                                    raw.clear();
                                    let _ = raw.extend_from_slice(&ir_buf);
                                }
                                let _ = IR_TELEMETRY.try_send(IrTelemetry {
                                    frame,
                                    raw_pulses: count as u16,
                                });
                            } else {
                                Timer::after(Duration::from_millis(5)).await;
                            }
                            continue;
                        }
                    }
                }
                IrMode::Idle => IR_COMMANDS.receive().await,
            }
        };

        match cmd {
            IrCommand::StartRx => {
                mode = IrMode::Rx;
                let _ = LED_COMMANDS.try_send(LedCommand::SetOverride(Rgb {
                    r: 160,
                    g: 0,
                    b: 255,
                }));
            }
            IrCommand::StopRx => {
                if mode != IrMode::Idle {
                    mode = IrMode::Idle;
                    let _ = LED_COMMANDS.try_send(LedCommand::RestoreUser);
                }
            }
            IrCommand::StartTvBGone => {
                mode = IrMode::Idle;
                pending_cmd = run_tvbgone(&mut ir).await;
            }
            IrCommand::StartUniversalSweep { category } => {
                mode = IrMode::Idle;
                pending_cmd = run_universal_sweep(&mut ir, category).await;
            }
            IrCommand::SetPinMode(pin_mode) => {
                if let Ok(_grove_lock) = GROVE_PINS_LOCK.try_lock() {
                    let actual = ir.set_pin_mode(pin_mode);
                    IR_ALT_PINS_ACTIVE.store(actual != IrPinMode::Onboard, Ordering::Release);
                } else {
                    let _ = APP_EVENTS.try_send(AppEvent::SavedFile("GROVE PINS BUSY"));
                }
            }
            IrCommand::SendFrame(frame) => {
                let encoded = encode_ir(&frame);
                transmit_ir_borrowed(&mut ir, frame.protocol.carrier_hz(), &encoded).await;
            }
            IrCommand::SendRaw { freq_hz } => {
                let raw = {
                    let guard = IR_RAW_STAGING.lock().await;
                    guard.clone()
                };
                transmit_ir_borrowed(&mut ir, freq_hz, &raw).await;
            }
        }
    }
}
