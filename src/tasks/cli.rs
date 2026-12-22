#![cfg(all(target_arch = "xtensa", has_board_feature))]

use crate::{
    hal::input::InputEvent,
    modules::cli::{CLI_HELP_TEXT, CliCommand, ConsoleRingBuf, LineBuffer, parse_cli_line},
    storage::fat32_clean::{RawSectorIo, clear_fat32_dirty_bit},
    sys::{
        bus::{
            APP_CORE_RUNNING, INPUT_EVENTS, MAIN_MENU_SD_KHZ, RF_COMMANDS, RfCommand,
            TELEMETRY_SNAPSHOT, WIFI_COMMANDS, WifiCommand, msc_sd_read_sector,
            msc_sd_write_sector,
        },
        bus_logic::{active_core_count, format_soc_temp_c},
    },
};
use core::{fmt::Write as _, sync::atomic::Ordering};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::{Duration, Timer};
use embedded_io_async::{ErrorType, Write};
use esp_hal::usb_serial_jtag::UsbSerialJtag;
use heapless::String;

/// Bounded 1 KiB ring buffer of recent CLI output lines exposed to WebUI `/api/console`.
pub static CONSOLE_RING: Mutex<CriticalSectionRawMutex, ConsoleRingBuf<1024>> =
    Mutex::new(ConsoleRingBuf::new());

struct WebConsoleWriter;

impl ErrorType for WebConsoleWriter {
    type Error = core::convert::Infallible;
}

impl Write for WebConsoleWriter {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        let mut ring = CONSOLE_RING.lock().await;
        ring.push_bytes(buf);
        Ok(buf.len())
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Executes a CLI command submitted from the WebUI Web Console and appends its output to `CONSOLE_RING`.
#[inline(never)]
pub async fn run_web_cli_command(line: &str) {
    {
        let mut ring = CONSOLE_RING.lock().await;
        ring.push_bytes(b"> ");
        ring.push_bytes(line.as_bytes());
        ring.push_bytes(b"\r\n");
    }
    if let Some(cmd) = parse_cli_line(line) {
        let mut w = WebConsoleWriter;
        dispatch_cli_command(cmd, &mut w).await;
    }
}

/// Copies the current Web Console ring buffer snapshot into `out`, returning byte count.
#[inline(never)]
pub async fn read_console_snapshot(out: &mut [u8]) -> usize {
    let ring = CONSOLE_RING.lock().await;
    ring.copy_out(out)
}

/// Lightweight async writer that routes CLI replies to `UART0` via `esp_println::print!`
/// (used when commands arrive over `UART0`, e.g. in QEMU `-nographic` interactive tests).
struct Uart0CliWriter;

impl ErrorType for Uart0CliWriter {
    type Error = core::convert::Infallible;
}

impl Write for Uart0CliWriter {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        if let Ok(s) = core::str::from_utf8(buf) {
            esp_println::print!("{}", s);
        }
        Ok(buf.len())
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Non-blocking drain of one byte from ESP32-S3 `UART0` RX FIFO without touching GPIO43/GPIO44
/// pin muxing (idle/empty on physical T-Embed hardware; fed by host stdin in QEMU `-nographic`).
#[inline]
fn try_read_uart0_byte() -> Option<u8> {
    let regs = esp_hal::peripherals::UART0::regs();
    if regs.status().read().rxfifo_cnt().bits() > 0 {
        Some(regs.fifo().read().rxfifo_rd_byte().bits())
    } else {
        None
    }
}

struct StorageRpcSectorIo;

impl RawSectorIo for StorageRpcSectorIo {
    async fn read_sector(&mut self, lba: u32, out: &mut [u8; 512]) -> bool {
        msc_sd_read_sector(lba, out).await
    }

    async fn write_sector(&mut self, lba: u32, data: &[u8; 512]) -> bool {
        msc_sd_write_sector(lba, data).await
    }
}

pub async fn dispatch_cli_command<W: Write>(cmd: CliCommand, tx: &mut W) {
    match cmd {
        CliCommand::Help => {
            let _ = tx.write_all(CLI_HELP_TEXT.as_bytes()).await;
        }
        CliCommand::Status => {
            let snap = *TELEMETRY_SNAPSHOT.lock().await;
            let temp_str = format_soc_temp_c(snap.soc_temp_c_x10, "n/a");
            let cores = active_core_count(APP_CORE_RUNNING.load(Ordering::Acquire));
            let sd_khz = MAIN_MENU_SD_KHZ.load(Ordering::Acquire);
            let mut msg: String<64> = String::new();
            let _ = writeln!(
                msg,
                "ether-rs OK cores={} soc_temp={} sd_khz={}\r",
                cores, temp_str, sd_khz
            );
            let _ = tx.write_all(msg.as_bytes()).await;
        }
        CliCommand::WifiScan => {
            WIFI_COMMANDS
                .send(WifiCommand::StartScan { hop_all: true })
                .await;
            let _ = tx.write_all(b"OK\r\n").await;
        }
        CliCommand::WifiPortal => {
            WIFI_COMMANDS.send(WifiCommand::StartEvilPortal).await;
            let _ = tx.write_all(b"OK\r\n").await;
        }
        CliCommand::WifiStop => {
            WIFI_COMMANDS.send(WifiCommand::Stop).await;
            let _ = tx.write_all(b"OK\r\n").await;
        }
        CliCommand::RfScan => {
            RF_COMMANDS.send(RfCommand::StartRx).await;
            let _ = tx.write_all(b"OK\r\n").await;
        }
        CliCommand::RfStop => {
            RF_COMMANDS.send(RfCommand::StopRx).await;
            let _ = tx.write_all(b"OK\r\n").await;
        }
        CliCommand::SdClearDirty => {
            let mut io = StorageRpcSectorIo;
            let mut msg: String<128> = String::new();
            match clear_fat32_dirty_bit(&mut io).await {
                Ok(rep) => {
                    let status = if rep.modified {
                        "cleaned"
                    } else {
                        "already clean"
                    };
                    let _ = writeln!(
                        msg,
                        "[sd] FAT32 part_lba={} fat1={} fat[1]=0x{:08X} -> 0x{:08X} ({})\r",
                        rep.part_lba, rep.fat1_lba, rep.old_fat1, rep.new_fat1, status
                    );
                }
                Err(e) => {
                    let _ = writeln!(msg, "[sd] clear-dirty failed: {:?}\r", e);
                }
            }
            let _ = tx.write_all(msg.as_bytes()).await;
        }
        CliCommand::Sleep => {
            let _ = tx.write_all(b"Entering Deep Sleep...\r\n").await;
            let _ = tx.flush().await;
            let _ = INPUT_EVENTS.try_send(InputEvent::DeepSleepRequested);
        }
        CliCommand::PowerOff => {
            let _ = tx.write_all(b"Powering off...\r\n").await;
            let _ = tx.flush().await;
            let _ = INPUT_EVENTS.try_send(InputEvent::PowerOffRequested);
        }
        CliCommand::Reboot => {
            let _ = tx.write_all(b"Rebooting...\r\n").await;
            let _ = tx.flush().await;
            esp_hal::system::software_reset();
        }
        CliCommand::Unknown => {
            let _ = tx.write_all(b"Unknown command. Type 'help'\r\n").await;
        }
    }
    let _ = tx.write_all(b"ether> ").await;
    let _ = tx.flush().await;
}

#[embassy_executor::task]
pub async fn cli_task(usb: esp_hal::peripherals::USB_DEVICE<'static>) {
    let (mut rx, mut tx) = UsbSerialJtag::new(usb).into_async().split();
    let mut usb_line_buf = LineBuffer::new();
    let mut uart0_line_buf = LineBuffer::new();
    let mut uart0_tx = Uart0CliWriter;
    let mut rx_buf = [0u8; 32];

    let _ = tx.write_all(b"\r\nether> ").await;
    let _ = tx.flush().await;
    esp_println::println!("ether> ");

    loop {
        let mut active = false;
        let n = rx.drain_rx_fifo(&mut rx_buf);
        if n > 0 {
            active = true;
            for &b in &rx_buf[..n] {
                let Some(line) = usb_line_buf.push_byte(b) else {
                    continue;
                };
                let Some(cmd) = parse_cli_line(line) else {
                    continue;
                };
                dispatch_cli_command(cmd, &mut tx).await;
            }
        }
        while let Some(b) = try_read_uart0_byte() {
            active = true;
            let Some(line) = uart0_line_buf.push_byte(b) else {
                continue;
            };
            let Some(cmd) = parse_cli_line(line) else {
                continue;
            };
            dispatch_cli_command(cmd, &mut uart0_tx).await;
        }
        if !active {
            Timer::after(Duration::from_millis(15)).await;
        }
    }
}
