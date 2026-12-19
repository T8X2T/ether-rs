//! Pure, zero-heap NFC Forum Type 2 Tag (NTAG21x / Ultralight) NDEF TLV parser and encoder.

use heapless::String;

/// Maximum encoded NDEF TLV byte length writable to an NTAG213 (36 user pages × 4 B = 144 B).
pub const MAX_NDEF_WRITE_BYTES: usize = 144;

/// NFC Forum URI Record Type Definition (RTD-URI) identifier prefix table (`0x00..=0x23`).
pub const NDEF_URI_PREFIXES: [&str; 36] = [
    "",
    "http://www.",
    "https://www.",
    "http://",
    "https://",
    "tel:",
    "mailto:",
    "ftp://anonymous:anonymous@",
    "ftp://ftp.",
    "ftps://",
    "sftp://",
    "smb://",
    "nfs://",
    "ftp://",
    "dav://",
    "news:",
    "telnet://",
    "imap:",
    "rtsp://",
    "urn:",
    "pop:",
    "sip:",
    "sips:",
    "tftp:",
    "btspp://",
    "btl2cap://",
    "btgoep://",
    "tcpobex://",
    "irdaobex://",
    "file://",
    "urn:epc:id:",
    "urn:epc:tag:",
    "urn:epc:pat:",
    "urn:epc:raw:",
    "urn:epc:",
    "urn:nfc:",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NdefError {
    Empty,
    NoNdefTlv,
    Truncated,
    Malformed,
    BufferTooSmall,
    UnsupportedRecord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NdefRecordKind {
    Uri,
    Text,
    Mime,
    SmartPoster,
}

impl NdefRecordKind {
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Uri => "URL",
            Self::Text => "TXT",
            Self::Mime => "MIME",
            Self::SmartPoster => "SP",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NdefSummary {
    pub kind: NdefRecordKind,
    pub payload: String<128>,
    pub lang: String<8>,
}

fn push_sanitized(src: &str, dst: &mut String<128>) {
    for ch in src.chars() {
        let out_ch = if (ch as u32) < 0x20 || ch == '\x7F' {
            ' '
        } else {
            ch
        };
        if dst.push(out_ch).is_err() {
            break;
        }
    }
}

/// Scans NFC Forum Type 2 Tag TLVs in `user_mem` (starting at page 4) and returns
/// the inner NDEF message slice from the first `0x03` NDEF Message TLV.
pub fn parse_ndef_tlv(user_mem: &[u8]) -> Result<&[u8], NdefError> {
    if user_mem.is_empty() {
        return Err(NdefError::Empty);
    }
    let mut pos = 0usize;
    while pos < user_mem.len() {
        let tag = user_mem[pos];
        pos += 1;
        match tag {
            0x00 => {
                // NULL TLV (padding)
                continue;
            }
            0xFE => {
                // Terminator TLV
                break;
            }
            _ => {
                if pos >= user_mem.len() {
                    return Err(NdefError::Truncated);
                }
                let len = if user_mem[pos] == 0xFF {
                    if pos + 3 > user_mem.len() {
                        return Err(NdefError::Truncated);
                    }
                    let l = u16::from_be_bytes([user_mem[pos + 1], user_mem[pos + 2]]) as usize;
                    pos += 3;
                    l
                } else {
                    let l = user_mem[pos] as usize;
                    pos += 1;
                    l
                };
                let end = pos.checked_add(len).ok_or(NdefError::Truncated)?;
                if end > user_mem.len() {
                    return Err(NdefError::Truncated);
                }
                if tag == 0x03 {
                    if len == 0 {
                        return Err(NdefError::Empty);
                    }
                    return Ok(&user_mem[pos..end]);
                }
                pos = end;
            }
        }
    }
    Err(NdefError::NoNdefTlv)
}

/// Parses the first NDEF record from an NDEF message byte slice.
pub fn parse_ndef_record(msg: &[u8]) -> Result<NdefSummary, NdefError> {
    if msg.len() < 3 {
        return Err(NdefError::Truncated);
    }
    let flags = msg[0];
    let sr = (flags & 0x10) != 0;
    let il = (flags & 0x08) != 0;
    let tnf = flags & 0x07;
    let type_len = msg[1] as usize;

    let mut pos = 2usize;
    let payload_len = if sr {
        if pos >= msg.len() {
            return Err(NdefError::Truncated);
        }
        let l = msg[pos] as usize;
        pos += 1;
        l
    } else {
        if pos + 4 > msg.len() {
            return Err(NdefError::Truncated);
        }
        let l = u32::from_be_bytes([msg[pos], msg[pos + 1], msg[pos + 2], msg[pos + 3]]) as usize;
        pos += 4;
        l
    };

    let id_len = if il {
        if pos >= msg.len() {
            return Err(NdefError::Truncated);
        }
        let l = msg[pos] as usize;
        pos += 1;
        l
    } else {
        0
    };

    let type_end = pos.checked_add(type_len).ok_or(NdefError::Truncated)?;
    let id_end = type_end.checked_add(id_len).ok_or(NdefError::Truncated)?;
    let payload_end = id_end.checked_add(payload_len).ok_or(NdefError::Truncated)?;
    if payload_end > msg.len() {
        return Err(NdefError::Truncated);
    }

    let rec_type = &msg[pos..type_end];
    let rec_payload = &msg[id_end..payload_end];

    let mut payload: String<128> = String::new();
    let mut lang: String<8> = String::new();

    match tnf {
        0x01 => {
            // NFC Forum Well-Known Type
            if rec_type == b"U" {
                if rec_payload.is_empty() {
                    return Err(NdefError::Malformed);
                }
                let prefix_idx = rec_payload[0] as usize;
                let prefix = NDEF_URI_PREFIXES.get(prefix_idx).copied().unwrap_or("");
                let rest = core::str::from_utf8(&rec_payload[1..])
                    .map_err(|_| NdefError::Malformed)?;
                push_sanitized(prefix, &mut payload);
                push_sanitized(rest, &mut payload);
                Ok(NdefSummary {
                    kind: NdefRecordKind::Uri,
                    payload,
                    lang,
                })
            } else if rec_type == b"T" {
                if rec_payload.is_empty() {
                    return Err(NdefError::Malformed);
                }
                let status = rec_payload[0];
                let lang_len = (status & 0x3F) as usize;
                if 1 + lang_len > rec_payload.len() {
                    return Err(NdefError::Malformed);
                }
                if let Ok(lang_str) = core::str::from_utf8(&rec_payload[1..1 + lang_len]) {
                    for ch in lang_str.chars().take(8) {
                        let _ = lang.push(ch);
                    }
                }
                let text = core::str::from_utf8(&rec_payload[1 + lang_len..])
                    .map_err(|_| NdefError::Malformed)?;
                push_sanitized(text, &mut payload);
                Ok(NdefSummary {
                    kind: NdefRecordKind::Text,
                    payload,
                    lang,
                })
            } else if rec_type == b"Sp" {
                // Smart Poster: decode nested URI/Text if available, otherwise label as SmartPoster.
                if let Ok(inner) = parse_ndef_record(rec_payload) {
                    Ok(NdefSummary {
                        kind: NdefRecordKind::SmartPoster,
                        payload: inner.payload,
                        lang: inner.lang,
                    })
                } else {
                    let _ = payload.push_str("SmartPoster");
                    Ok(NdefSummary {
                        kind: NdefRecordKind::SmartPoster,
                        payload,
                        lang,
                    })
                }
            } else {
                Err(NdefError::UnsupportedRecord)
            }
        }
        0x02 => {
            // Media-type (RFC 2046 MIME, e.g. application/vnd.wfa.wsc)
            let mime = core::str::from_utf8(rec_type).map_err(|_| NdefError::Malformed)?;
            push_sanitized(mime, &mut payload);
            Ok(NdefSummary {
                kind: NdefRecordKind::Mime,
                payload,
                lang,
            })
        }
        _ => Err(NdefError::UnsupportedRecord),
    }
}

/// Extracts and parses the first NDEF record from NTAG21x/Ultralight pages (`pages[4..]`).
pub fn parse_ndef_from_ntag_pages(pages: &[[u8; 4]]) -> Result<NdefSummary, NdefError> {
    if pages.len() <= 4 {
        return Err(NdefError::Empty);
    }
    let user_pages = &pages[4..];
    let max_pages = user_pages.len().min(128);
    let mut buf = [0u8; 512];
    let mut len = 0usize;
    for pg in &user_pages[..max_pages] {
        buf[len..len + 4].copy_from_slice(pg);
        len += 4;
    }
    let msg = parse_ndef_tlv(&buf[..len])?;
    parse_ndef_record(msg)
}

fn wrap_type2_tlv(ndef_msg: &[u8], out: &mut [u8]) -> Result<usize, NdefError> {
    let msg_len = ndef_msg.len();
    let tlv_hdr_len = if msg_len < 0xFF { 2 } else { 4 };
    let raw_total = tlv_hdr_len + msg_len + 1; // +1 for 0xFE Terminator TLV
    let padded_total = (raw_total + 3) & !3; // 4-byte NTAG page boundary
    if padded_total > out.len() {
        return Err(NdefError::BufferTooSmall);
    }
    let mut pos = 0usize;
    out[pos] = 0x03;
    pos += 1;
    if msg_len < 0xFF {
        out[pos] = msg_len as u8;
        pos += 1;
    } else {
        out[pos] = 0xFF;
        let be = (msg_len as u16).to_be_bytes();
        out[pos + 1] = be[0];
        out[pos + 2] = be[1];
        pos += 3;
    }
    out[pos..pos + msg_len].copy_from_slice(ndef_msg);
    pos += msg_len;
    out[pos] = 0xFE;
    pos += 1;
    while pos < padded_total {
        out[pos] = 0x00;
        pos += 1;
    }
    Ok(padded_total)
}

/// Selects the longest matching NFC Forum URI prefix code (`0x01..=0x23`, or `0x00` if none).
fn best_uri_prefix(url: &str) -> (u8, &str) {
    let mut best_code: u8 = 0;
    let mut best_len: usize = 0;
    for (idx, &prefix) in NDEF_URI_PREFIXES.iter().enumerate().skip(1) {
        if url.starts_with(prefix) && prefix.len() > best_len {
            best_code = idx as u8;
            best_len = prefix.len();
        }
    }
    (best_code, &url[best_len..])
}

/// Encodes `url` as an NFC Forum Well-Known `U` (URI) NDEF record wrapped in a
/// 4-byte-aligned Type 2 Tag TLV (`0x03 <len> <record> 0xFE [pad]`).
pub fn encode_ndef_uri(url: &str, out: &mut [u8]) -> Result<usize, NdefError> {
    let (prefix_code, suffix) = best_uri_prefix(url);
    let suffix_bytes = suffix.as_bytes();
    let payload_len = 1 + suffix_bytes.len();
    if payload_len > u8::MAX as usize {
        return Err(NdefError::BufferTooSmall);
    }
    let mut msg = [0u8; 260];
    let msg_len = 4 + payload_len;
    if msg_len > msg.len() {
        return Err(NdefError::BufferTooSmall);
    }
    msg[0] = 0xD1; // MB=1, ME=1, CF=0, SR=1, IL=0, TNF=1 (Well-Known)
    msg[1] = 0x01; // TYPE_LENGTH = 1
    msg[2] = payload_len as u8;
    msg[3] = b'U';
    msg[4] = prefix_code;
    msg[5..5 + suffix_bytes.len()].copy_from_slice(suffix_bytes);
    wrap_type2_tlv(&msg[..msg_len], out)
}

/// Encodes `text` as an NFC Forum Well-Known `T` (UTF-8 Text, `"en"` language code)
/// NDEF record wrapped in a 4-byte-aligned Type 2 Tag TLV (`0x03 <len> <record> 0xFE [pad]`).
pub fn encode_ndef_text(text: &str, out: &mut [u8]) -> Result<usize, NdefError> {
    let text_bytes = text.as_bytes();
    let payload_len = 3 + text_bytes.len(); // status(1) + "en"(2) + text
    if payload_len > u8::MAX as usize {
        return Err(NdefError::BufferTooSmall);
    }
    let mut msg = [0u8; 260];
    let msg_len = 4 + payload_len;
    if msg_len > msg.len() {
        return Err(NdefError::BufferTooSmall);
    }
    msg[0] = 0xD1; // MB=1, ME=1, CF=0, SR=1, IL=0, TNF=1 (Well-Known)
    msg[1] = 0x01; // TYPE_LENGTH = 1
    msg[2] = payload_len as u8;
    msg[3] = b'T';
    msg[4] = 0x02; // UTF-8 (bit7=0), lang_len=2
    msg[5] = b'e';
    msg[6] = b'n';
    msg[7..7 + text_bytes.len()].copy_from_slice(text_bytes);
    wrap_type2_tlv(&msg[..msg_len], out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ndef_uri_prefix_compression_and_roundtrip() {
        let mut buf = [0u8; MAX_NDEF_WRITE_BYTES];

        // https://example.com -> prefix 0x04 ("https://")
        let n = encode_ndef_uri("https://example.com", &mut buf).unwrap();
        assert_eq!(n % 4, 0);
        assert_eq!(buf[0], 0x03);
        assert_eq!(buf[6], 0x04); // prefix code for https://
        let msg = parse_ndef_tlv(&buf[..n]).unwrap();
        let rec = parse_ndef_record(msg).unwrap();
        assert_eq!(rec.kind, NdefRecordKind::Uri);
        assert_eq!(rec.payload.as_str(), "https://example.com");

        // https://www.rust-lang.org -> prefers longest prefix 0x02 ("https://www.")
        let n2 = encode_ndef_uri("https://www.rust-lang.org", &mut buf).unwrap();
        assert_eq!(buf[6], 0x02);
        let rec2 = parse_ndef_record(parse_ndef_tlv(&buf[..n2]).unwrap()).unwrap();
        assert_eq!(rec2.payload.as_str(), "https://www.rust-lang.org");

        // http://, mailto:, and raw custom scheme
        for url in [
            "http://192.168.4.1",
            "mailto:test@ether.rs",
            "custom://device/42",
        ] {
            let len = encode_ndef_uri(url, &mut buf).unwrap();
            assert_eq!(len % 4, 0);
            let parsed = parse_ndef_record(parse_ndef_tlv(&buf[..len]).unwrap()).unwrap();
            assert_eq!(parsed.kind, NdefRecordKind::Uri);
            assert_eq!(parsed.payload.as_str(), url);
        }
    }

    #[test]
    fn ndef_text_roundtrip_empty_and_bounds() {
        let mut buf = [0u8; MAX_NDEF_WRITE_BYTES];

        let n = encode_ndef_text("Hello ether-rs!", &mut buf).unwrap();
        assert_eq!(n % 4, 0);
        let parsed = parse_ndef_record(parse_ndef_tlv(&buf[..n]).unwrap()).unwrap();
        assert_eq!(parsed.kind, NdefRecordKind::Text);
        assert_eq!(parsed.lang.as_str(), "en");
        assert_eq!(parsed.payload.as_str(), "Hello ether-rs!");

        // Empty text string round-trips cleanly
        let n_empty = encode_ndef_text("", &mut buf).unwrap();
        let parsed_empty = parse_ndef_record(parse_ndef_tlv(&buf[..n_empty]).unwrap()).unwrap();
        assert_eq!(parsed_empty.kind, NdefRecordKind::Text);
        assert_eq!(parsed_empty.payload.as_str(), "");

        // Buffer too small returns Err cleanly
        let mut tiny = [0u8; 4];
        assert_eq!(
            encode_ndef_text("Too long for 4 bytes", &mut tiny),
            Err(NdefError::BufferTooSmall)
        );
    }

    #[test]
    fn ndef_tlv_null_skip_unknown_tlv_mime_and_malformed_errors() {
        // Leading NULL TLVs (0x00), Lock Control TLV (0x01, len=3), then NDEF MIME record
        let mime = b"application/vnd.wfa.wsc";
        let mut raw = [0u8; 64];
        raw[0] = 0x00;
        raw[1] = 0x00;
        raw[2] = 0x01; // Lock Control TLV
        raw[3] = 0x03;
        raw[4] = 0xA0;
        raw[5] = 0x10;
        raw[6] = 0x44;
        // NDEF Message TLV at offset 7
        let msg_len = 3 + mime.len() + 2;
        raw[7] = 0x03;
        raw[8] = msg_len as u8;
        raw[9] = 0xD2; // MB=1, ME=1, SR=1, TNF=2 (MIME)
        raw[10] = mime.len() as u8;
        raw[11] = 0x02; // payload len = 2
        raw[12..12 + mime.len()].copy_from_slice(mime);
        raw[12 + mime.len()] = 0x10;
        raw[13 + mime.len()] = 0x0E;
        raw[14 + mime.len()] = 0xFE;

        let parsed = parse_ndef_record(parse_ndef_tlv(&raw).unwrap()).unwrap();
        assert_eq!(parsed.kind, NdefRecordKind::Mime);
        assert_eq!(parsed.payload.as_str(), "application/vnd.wfa.wsc");

        // NTAG pages wrapper (pages 0..4 header + pages 4.. user memory)
        let mut pages = [[0u8; 4]; 12];
        let mut tlv = [0u8; 32];
        let n = encode_ndef_uri("https://ether.rs", &mut tlv).unwrap();
        for (i, chunk) in tlv[..n].chunks_exact(4).enumerate() {
            pages[4 + i].copy_from_slice(chunk);
        }
        let from_pages = parse_ndef_from_ntag_pages(&pages).unwrap();
        assert_eq!(from_pages.kind, NdefRecordKind::Uri);
        assert_eq!(from_pages.payload.as_str(), "https://ether.rs");

        // Malformed / truncated inputs never panic
        assert_eq!(parse_ndef_tlv(&[]), Err(NdefError::Empty));
        assert_eq!(parse_ndef_tlv(&[0x00, 0xFE]), Err(NdefError::NoNdefTlv));
        assert_eq!(parse_ndef_tlv(&[0x03, 0x10, 0xD1]), Err(NdefError::Truncated));
        assert_eq!(parse_ndef_tlv(&[0x03, 0xFF, 0x00]), Err(NdefError::Truncated));
        assert_eq!(parse_ndef_record(&[0xD1, 0x01]), Err(NdefError::Truncated));
        assert_eq!(
            parse_ndef_record(&[0xD1, 0x01, 0x00, b'U']),
            Err(NdefError::Malformed)
        );
        assert_eq!(
            parse_ndef_record(&[0xD1, 0x01, 0x02, b'T', 0x05, b'a']),
            Err(NdefError::Malformed)
        );
    }
}
