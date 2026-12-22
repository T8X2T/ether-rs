pub const CLI_HELP_TEXT: &str = "\
Commands:
  help            Show this help text
  status          Show device status
  wifi scan       Start Wi-Fi scan
  wifi portal     Start Wi-Fi captive portal
  wifi stop       Stop active Wi-Fi task
  rf scan         Start Sub-GHz RF scan
  rf stop         Stop active Sub-GHz RF task
  sd clear-dirty  Clear FAT32 dirty bit on SD card
  sleep           Enter ESP32-S3 Deep Sleep
  poweroff        Full hardware power off (BATFET ship mode)
  reboot          Reboot device
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliCommand {
    Help,
    Status,
    WifiScan,
    WifiPortal,
    WifiStop,
    RfScan,
    RfStop,
    SdClearDirty,
    Sleep,
    PowerOff,
    Reboot,
    Unknown,
}

pub fn parse_cli_line(line: &str) -> Option<CliCommand> {
    let mut parts = line.trim().split_ascii_whitespace();
    let first = parts.next()?;
    let second = parts.next();
    if parts.next().is_some() {
        return Some(CliCommand::Unknown);
    }

    let cmd = match second {
        None => {
            if first.eq_ignore_ascii_case("help") {
                CliCommand::Help
            } else if first.eq_ignore_ascii_case("status") {
                CliCommand::Status
            } else if first.eq_ignore_ascii_case("sleep") {
                CliCommand::Sleep
            } else if first.eq_ignore_ascii_case("poweroff") {
                CliCommand::PowerOff
            } else if first.eq_ignore_ascii_case("reboot") {
                CliCommand::Reboot
            } else {
                CliCommand::Unknown
            }
        }
        Some(sub) => {
            if first.eq_ignore_ascii_case("wifi") {
                if sub.eq_ignore_ascii_case("scan") {
                    CliCommand::WifiScan
                } else if sub.eq_ignore_ascii_case("portal") {
                    CliCommand::WifiPortal
                } else if sub.eq_ignore_ascii_case("stop") {
                    CliCommand::WifiStop
                } else {
                    CliCommand::Unknown
                }
            } else if first.eq_ignore_ascii_case("rf") {
                if sub.eq_ignore_ascii_case("scan") {
                    CliCommand::RfScan
                } else if sub.eq_ignore_ascii_case("stop") {
                    CliCommand::RfStop
                } else {
                    CliCommand::Unknown
                }
            } else if first.eq_ignore_ascii_case("sd") {
                if sub.eq_ignore_ascii_case("clear-dirty") {
                    CliCommand::SdClearDirty
                } else {
                    CliCommand::Unknown
                }
            } else {
                CliCommand::Unknown
            }
        }
    };

    Some(cmd)
}

pub struct LineBuffer {
    buf: [u8; 128],
    len: usize,
}

impl LineBuffer {
    pub const fn new() -> Self {
        Self {
            buf: [0u8; 128],
            len: 0,
        }
    }

    pub fn push_byte(&mut self, b: u8) -> Option<&str> {
        match b {
            b'\r' | b'\n' => {
                let end = self.len;
                self.len = 0;
                core::str::from_utf8(&self.buf[..end]).ok()
            }
            0x08 | 0x7F => {
                self.len = self.len.saturating_sub(1);
                None
            }
            0x20..=0x7E => {
                if self.len < self.buf.len() {
                    self.buf[self.len] = b;
                    self.len += 1;
                }
                None
            }
            _ => None,
        }
    }
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self::new()
    }
}

/// Bounded circular byte buffer storing recent CLI/console output for the Web Console.
pub struct ConsoleRingBuf<const CAP: usize> {
    buf: [u8; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> ConsoleRingBuf<CAP> {
    pub const fn new() -> Self {
        Self {
            buf: [0u8; CAP],
            head: 0,
            len: 0,
        }
    }

    pub fn push_bytes(&mut self, data: &[u8]) {
        if CAP == 0 {
            return;
        }
        for &b in data {
            if self.len < CAP {
                let tail = (self.head + self.len) % CAP;
                self.buf[tail] = b;
                self.len += 1;
            } else {
                self.buf[self.head] = b;
                self.head = (self.head + 1) % CAP;
            }
        }
    }

    pub fn copy_out(&self, out: &mut [u8]) -> usize {
        let n = self.len.min(out.len());
        for (i, slot) in out.iter_mut().take(n).enumerate() {
            *slot = self.buf[(self.head + i) % CAP];
        }
        n
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.len
    }
}

impl<const CAP: usize> Default for ConsoleRingBuf<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

/// Extracts a trimmed CLI command line from a `POST /api/cli` request body.
/// Accepts either raw text (`"status"`) or `cmd=<command>` form-encoded payloads.
pub fn parse_web_cli_body(body: &[u8]) -> Option<heapless::String<64>> {
    let text = core::str::from_utf8(body).ok()?.trim();
    if text.is_empty() {
        return None;
    }
    let raw = text.strip_prefix("cmd=").unwrap_or(text).trim();
    if raw.is_empty() {
        return None;
    }
    let mut out: heapless::String<64> = heapless::String::new();
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' {
            break;
        }
        if ch.is_ascii() && out.push(ch).is_err() {
            break;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut final_out: heapless::String<64> = heapless::String::new();
    let _ = final_out.push_str(trimmed);
    Some(final_out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_commands_mixed_case_and_spaces() {
        assert_eq!(parse_cli_line("help"), Some(CliCommand::Help));
        assert_eq!(parse_cli_line("  HeLp  "), Some(CliCommand::Help));
        assert_eq!(parse_cli_line("STATUS"), Some(CliCommand::Status));
        assert_eq!(parse_cli_line("  WiFi   Scan "), Some(CliCommand::WifiScan));
        assert_eq!(parse_cli_line("wifi\tPORTAL"), Some(CliCommand::WifiPortal));
        assert_eq!(parse_cli_line("WIFI stop"), Some(CliCommand::WifiStop));
        assert_eq!(parse_cli_line("  Rf   SCAN  "), Some(CliCommand::RfScan));
        assert_eq!(parse_cli_line("rf stop"), Some(CliCommand::RfStop));
        assert_eq!(
            parse_cli_line("  SD   Clear-Dirty "),
            Some(CliCommand::SdClearDirty)
        );
        assert_eq!(parse_cli_line("sleep"), Some(CliCommand::Sleep));
        assert_eq!(parse_cli_line("  PowerOff "), Some(CliCommand::PowerOff));
        assert_eq!(parse_cli_line("ReBoOt"), Some(CliCommand::Reboot));
        assert!(CLI_HELP_TEXT.contains("wifi scan"));
        assert!(CLI_HELP_TEXT.contains("rf stop"));
        assert!(CLI_HELP_TEXT.contains("sd clear-dirty"));
        assert!(CLI_HELP_TEXT.contains("sleep"));
        assert!(CLI_HELP_TEXT.contains("poweroff"));
    }

    #[test]
    fn parse_empty_and_unknown_commands() {
        assert_eq!(parse_cli_line(""), None);
        assert_eq!(parse_cli_line("   \t\r\n  "), None);
        assert_eq!(parse_cli_line("foobar"), Some(CliCommand::Unknown));
        assert_eq!(parse_cli_line("wifi unknown"), Some(CliCommand::Unknown));
        assert_eq!(parse_cli_line("rf scan extra"), Some(CliCommand::Unknown));
    }

    #[test]
    fn line_buffer_normal_input_and_crlf() {
        let mut lb = LineBuffer::new();
        for &b in b"wifi scan" {
            assert_eq!(lb.push_byte(b), None);
        }
        assert_eq!(lb.push_byte(b'\r'), Some("wifi scan"));
        assert_eq!(lb.push_byte(b'\n'), Some(""));
        assert_eq!(parse_cli_line(""), None);

        for &b in b"status" {
            assert_eq!(lb.push_byte(b), None);
        }
        let line = lb.push_byte(b'\n').expect("line should complete on LF");
        assert_eq!(parse_cli_line(line), Some(CliCommand::Status));
    }

    #[test]
    fn line_buffer_backspace_and_overflow_safety() {
        let mut lb = LineBuffer::new();
        // Backspace on empty buffer is safe
        assert_eq!(lb.push_byte(0x08), None);
        assert_eq!(lb.push_byte(0x7F), None);

        for &b in b"helpx" {
            assert_eq!(lb.push_byte(b), None);
        }
        assert_eq!(lb.push_byte(0x08), None);
        assert_eq!(lb.push_byte(b'y'), None);
        assert_eq!(lb.push_byte(0x7F), None);
        assert_eq!(lb.push_byte(b'\n'), Some("help"));

        // Push 200 printable bytes; should cap cleanly at 128 without panic
        for _ in 0..200 {
            assert_eq!(lb.push_byte(b'a'), None);
        }
        let line = lb.push_byte(b'\r').expect("overflowed line should complete");
        assert_eq!(line.len(), 128);
        assert!(line.bytes().all(|b| b == b'a'));
    }

    #[test]
    fn console_ring_buf_wraparound_and_web_cli_body_parsing() {
        let mut ring: ConsoleRingBuf<8> = ConsoleRingBuf::new();
        ring.push_bytes(b"hello");
        let mut out = [0u8; 8];
        let n = ring.copy_out(&mut out);
        assert_eq!(n, 5);
        assert_eq!(&out[..n], b"hello");

        ring.push_bytes(b"12345");
        let n2 = ring.copy_out(&mut out);
        assert_eq!(ring.len(), 8);
        assert_eq!(n2, 8);
        assert_eq!(&out[..n2], b"llo12345");

        assert_eq!(
            parse_web_cli_body(b"status\r\n").as_deref(),
            Some("status")
        );
        assert_eq!(
            parse_web_cli_body(b"cmd=wifi scan").as_deref(),
            Some("wifi scan")
        );
        assert_eq!(parse_web_cli_body(b"   "), None);
        assert_eq!(parse_web_cli_body(b"cmd="), None);
    }
}
