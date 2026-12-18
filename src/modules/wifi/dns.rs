//! Minimal zero-heap DNS hijack module.
//! Responds to all A-record queries with a configurable redirect IP.
//! Fixed-size buffers only, no `alloc`.

/// Build a DNS response for an A-record query.
///
/// Validates the incoming DNS header (12 bytes) and Question section (at least 1 question, QR=0).
/// Preserves the Transaction ID; builds response header with QR=1, AA=1, RA=0, RCODE=0, ANCOUNT=1.
/// Copies the full Question section (QNAME + QTYPE + QCLASS), then appends a name pointer `0xC0 0x0C`,
/// TYPE=A (1), CLASS=IN (1), TTL=60, RDLENGTH=4, and `ip`.
/// Returns `None` on malformed packets or output buffer overflow.
pub fn build_dns_response(req: &[u8], ip: [u8; 4], out: &mut [u8]) -> Option<usize> {
    const DNS_HEADER_SIZE: usize = 12;

    if req.len() < DNS_HEADER_SIZE {
        return None;
    }

    // Validate QR=0 (incoming query)
    if (req[2] & 0x80) != 0 {
        return None;
    }

    // Check QDCOUNT >= 1
    if u16::from_be_bytes([req[4], req[5]]) == 0 {
        return None;
    }

    // Parse QNAME starting at offset 12 (after the 12-byte header)
    let mut qname_end = DNS_HEADER_SIZE;
    while qname_end < req.len() {
        let label_len = req[qname_end];
        if label_len == 0 {
            // Null terminator end of QNAME
            qname_end += 1;
            break;
        }
        if (label_len & 0xC0) == 0xC0 {
            // Compressed name pointer
            qname_end += 2;
            break;
        }
        // Regular label: 1 byte length + label data
        if qname_end + 1 + label_len as usize > req.len() {
            return None; // Truncated QNAME
        }
        qname_end += 1 + label_len as usize;
    }

    // Must have parsed at least the QNAME null terminator
    if qname_end == DNS_HEADER_SIZE {
        return None;
    }

    // After QNAME we need at least QTYPE (2) + QCLASS (2) = 4 bytes
    if qname_end + 4 > req.len() {
        return None;
    }

    // Calculate required output size:
    // 12 (header) + (qname_end - 12 + 4) (full question section: QNAME + QTYPE + QCLASS)
    // + 2 (name pointer 0xC0 0x0C) + 2 (TYPE=A) + 2 (CLASS=IN)
    // + 4 (TTL=60) + 2 (RDLENGTH=4) + 4 (IP)
    let question_section_len = qname_end - DNS_HEADER_SIZE + 4;
    let response_size = 12 + question_section_len + 2 + 2 + 2 + 4 + 2 + 4;

    if out.len() < response_size {
        return None;
    }

    // Copy Transaction ID
    out[0..2].copy_from_slice(&req[0..2]);

    // Build response header flags: QR=1, AA=1, RA=0, RCODE=0
    // 0x8400 = binary 1000 0100 0000 0000 -> QR=1, AA=1, RCODE=0
    // Byte 2 (high): QR=1, AA=1, RCODE=0
    // Byte 3 (low): 0
    out[2] = 0x84;
    out[3] = 0x00;

    // Copy QDCOUNT from request (offset 4..6)
    out[4..6].copy_from_slice(&req[4..6]);

    // RFC 1035 §4.1.1: ANCOUNT = 1 (bytes 6..8), NSCOUNT = 0 (bytes 8..10), ARCOUNT = 0 (bytes 10..12)
    out[6..8].copy_from_slice(&[0x00, 0x01]);
    out[8..10].copy_from_slice(&[0x00, 0x00]);
    out[10..12].copy_from_slice(&[0x00, 0x00]);

    // Copy full Question section from request (QNAME + QTYPE + QCLASS, starting at offset 12)
    out[12..qname_end + 4].copy_from_slice(&req[12..qname_end + 4]);

    // Append name pointer: 0xC0 0x0C
    let qname_ptr_offset = qname_end + 4;
    out[qname_ptr_offset] = 0xC0;
    out[qname_ptr_offset + 1] = 0x0C;

    // Append TYPE=A (1) and CLASS=IN (1)
    let tc_offset = qname_ptr_offset + 2;
    out[tc_offset..tc_offset + 2].copy_from_slice(&[0x00, 0x01]); // TYPE=A
    out[tc_offset + 2..tc_offset + 4].copy_from_slice(&[0x00, 0x01]); // CLASS=IN

    // Append TTL=60
    let ttl_offset = tc_offset + 4;
    out[ttl_offset..ttl_offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x3C]); // TTL=60

    // Append RDLENGTH=4
    let rdlength_offset = ttl_offset + 4;
    out[rdlength_offset..rdlength_offset + 2].copy_from_slice(&[0x00, 0x04]); // RDLENGTH=4

    // Append IP address
    let ip_offset = rdlength_offset + 2;
    out[ip_offset..ip_offset + 4].copy_from_slice(&ip);

    Some(response_size)
}

#[cfg(all(target_arch = "xtensa", has_board_feature, feature = "has-wifi"))]
pub async fn run_dns_server(stack: embassy_net::Stack<'_>, redirect_ip: [u8; 4]) {
    use embassy_net::udp::{PacketMetadata, UdpSocket};

    const DNS_PORT: u16 = 53;
    const DNS_BUF_SIZE: usize = 512;

    let mut scratch = crate::sys::staging::WIFI_DNS_SCRATCH.lock().await;
    let (rx_buf, rest) = scratch.split_at_mut(DNS_BUF_SIZE);
    let (tx_buf, rest) = rest.split_at_mut(DNS_BUF_SIZE);
    let (pkt_buf, reply_buf) = rest.split_at_mut(DNS_BUF_SIZE);

    let mut rx_meta: [PacketMetadata; 1] = [PacketMetadata::EMPTY];
    let mut tx_meta: [PacketMetadata; 1] = [PacketMetadata::EMPTY];

    let mut socket = UdpSocket::new(stack, &mut rx_meta, rx_buf, &mut tx_meta, tx_buf);

    if let Err(e) = socket.bind(DNS_PORT) {
        esp_println::println!("[dns] bind :53 failed: {:?}", e);
        return;
    }

    loop {
        let Ok((n, src)) = socket.recv_from(pkt_buf).await else {
            continue;
        };

        if let Some(reply_len) = build_dns_response(&pkt_buf[..n], redirect_ip, reply_buf) {
            let _ = socket.send_to(&reply_buf[..reply_len], src).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Helper: construct a minimal DNS query for single-label name "a" (A-record)
    // Standard DNS format: 12-byte header + QNAME(3 bytes) + QTYPE(2) + QCLASS(2) = 19 bytes total
    // Header: TXID(2) + Flags(2) + QDCOUNT(2) + NSCOUNT(2) + ARCOUNT(2) + unused(2) = 12 bytes
    // QNAME "a": 0x01 0x61 (len 1 + 'a') + 0x00 (null) = 3 bytes
    // QTYPE: 0x00 0x01 (A), QCLASS: 0x00 0x01 (IN)
    // Total: 19 bytes
    fn make_dns_query_a() -> &'static [u8] {
        &[
            // Header (12 bytes)
            0x00, 0x01,                          // Transaction ID: 0x0001
            0x01, 0x00,                          // Flags: QR=0, OPCODE=0, AA=0, TC=0, RD=0, RCODE=0
            0x00, 0x01,                          // QDCOUNT: 1
            0x00, 0x00,                          // NSCOUNT: 0
            0x00, 0x00,                          // ARCOUNT: 0
            0x00, 0x00,                          // Bytes 10-11: unused
            // Question section (7 bytes: QNAME 3 + QTYPE 2 + QCLASS 2)
            0x01, 0x61,                          // QNAME: label "a" (len 1 + 'a')
            0x00,                                // QNAME: null terminator
            0x00, 0x01,                          // QTYPE: A
            0x00, 0x01,                          // QCLASS: IN
        ]
    }

    #[test]
    fn valid_a_record_query_response() {
        let req = make_dns_query_a();
        let ip: [u8; 4] = [192, 168, 4, 1];
        let mut out = [0u8; 512];

        let result = build_dns_response(req, ip, &mut out);
        assert!(result.is_some(), "build_dns_response should succeed for valid query");

        let reply_len = result.unwrap();
        assert_eq!(reply_len, 35, "Response should be 35 bytes for single-label A-record");

        // Verify response header
        assert_eq!(out[0..2], req[0..2], "Transaction ID should be preserved");
        // QR=1, AA=1, RCODE=0 => 0x84 in first flags byte
        assert_eq!(out[2], 0x84, "Response flags should have QR=1, AA=1, RCODE=0");
        assert_eq!(out[3], 0x00, "Second flags byte should be 0");
        // RFC 1035 §4.1.1: ANCOUNT = 1 (6..8), NSCOUNT = 0 (8..10), ARCOUNT = 0 (10..12)
        assert_eq!(u16::from_be_bytes([out[6], out[7]]), 1, "ANCOUNT should be 1");
        assert_eq!(u16::from_be_bytes([out[8], out[9]]), 0, "NSCOUNT should be 0");
        assert_eq!(u16::from_be_bytes([out[10], out[11]]), 0, "ARCOUNT should be 0");
        // QDCOUNT preserved
        assert_eq!(u16::from_be_bytes([out[4], out[5]]), 1, "QDCOUNT should be preserved");

        // Verify full Question section was copied (QNAME + QTYPE + QCLASS: 7 bytes at offsets 12..19)
        assert_eq!(out[12..19], req[12..19], "Question section should be copied");

        // Name pointer 0xC0 0x0C follows the Question section (at offsets 19..21)
        assert_eq!(out[19], 0xC0, "Name pointer first byte should be 0xC0");
        assert_eq!(out[20], 0x0C, "Name pointer second byte should be 0x0C");

        // TYPE=A (at offsets 21..23)
        assert_eq!(out[21..23], [0x00, 0x01], "TYPE should be A");

        // CLASS=IN (at offsets 23..25)
        assert_eq!(out[23..25], [0x00, 0x01], "CLASS should be IN");

        // TTL=60 (at offsets 25..29)
        assert_eq!(out[25..29], [0x00, 0x00, 0x00, 0x3C], "TTL should be 60");

        // RDLENGTH=4 (at offsets 29..31)
        assert_eq!(out[29..31], [0x00, 0x04], "RDLENGTH should be 4");

        // IP address (at offsets 31..35)
        assert_eq!(out[31..35], ip, "IP address should match");
    }

    #[test]
    fn malformed_truncated_packet_rejection() {
        // Test 1: Packet too short (less than 12 bytes header)
        let req_short = &[0u8; 10];
        let ip: [u8; 4] = [192, 168, 4, 1];
        let mut out = [0u8; 512];
        assert!(build_dns_response(req_short, ip, &mut out).is_none(), "Short packet should be rejected");

        // Test 2: Packet with QR=1 (response, not a query)
        let req_response = &[
            0x00, 0x01,
            0x81, 0x80, // QR=1, response flags
            0x00, 0x01,
            0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // minimal header + padding
        ];
        let mut out = [0u8; 512];
        assert!(build_dns_response(req_response, ip, &mut out).is_none(), "QR=1 packet should be rejected");

        // Test 3: Packet with QDCOUNT=0
        let req_no_q = &[
            0x00, 0x01,
            0x01, 0x00, // QR=0
            0x00, 0x00, // QDCOUNT = 0
            0x00, 0x00, // NSCOUNT
            0x00, 0x00, // ARCOUNT
            0x00, 0x00, // unused
        ];
        let mut out = [0u8; 512];
        assert!(build_dns_response(req_no_q, ip, &mut out).is_none(), "QDCOUNT=0 should be rejected");
    }

    #[test]
    fn undersized_output_buffer_rejection() {
        let req = make_dns_query_a();
        let ip: [u8; 4] = [192, 168, 4, 1];
        // Buffer too small to hold the response (minimum response is 31 bytes)
        let mut out = [0u8; 10];
        assert!(build_dns_response(req, ip, &mut out).is_none(), "Undersized buffer should be rejected");
    }
}