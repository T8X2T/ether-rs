#![cfg(all(target_arch = "xtensa", has_board_feature))]

use crate::{
    modules::cli::{CLI_HELP_TEXT, CliCommand, LineBuffer, parse_cli_line},
    sys::bus::{RF_COMMANDS, RfCommand, WIFI_COMMANDS, WifiCommand},
};
use embedded_io_async::{Read, Write};
use esp_hal::usb_serial_jtag::UsbSerialJtag;

#[embassy_executor::task]
pub async fn cli_task(usb: esp_hal::peripherals::USB_DEVICE<'static>) {
    let (mut rx, mut tx) = UsbSerialJtag::new(usb).into_async().split();
    let mut line_buf = LineBuffer::new();
    let mut rx_buf = [0u8; 32];

    let _ = tx.write_all(b"\r\nether> ").await;
    let _ = tx.flush().await;

    loop {
        let n = match rx.read(&mut rx_buf).await {
            Ok(0) | Err(_) => continue,
            Ok(n) => n,
        };

        for &b in &rx_buf[..n] {
            let Some(line) = line_buf.push_byte(b) else {
                continue;
            };
            let Some(cmd) = parse_cli_line(line) else {
                continue;
            };

            match cmd {
                CliCommand::Help => {
                    let _ = tx.write_all(CLI_HELP_TEXT.as_bytes()).await;
                }
                CliCommand::Status => {
                    let _ = tx.write_all(b"ether-rs OK\r\n").await;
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
    }
}
