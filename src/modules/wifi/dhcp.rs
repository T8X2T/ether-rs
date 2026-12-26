//! Minimal zero-heap DHCPv4 server for SoftAP (`192.168.4.1/24`) over `embassy_net`.
//!
//! Listens on UDP port 67 and assigns leases from `192.168.4.2..=192.168.4.10`
//! supporting `DISCOVER -> OFFER` and `REQUEST -> ACK`.

#[cfg(target_arch = "xtensa")]
use super::net::AP_IP;
use core::{
    net::Ipv4Addr,
    sync::atomic::{AtomicU8, Ordering},
};
#[cfg(target_arch = "xtensa")]
use embassy_net::{
    IpEndpoint, Stack,
    udp::{PacketMetadata, UdpSocket},
};
#[cfg(target_arch = "xtensa")]
use embassy_time::Instant;
#[cfg(target_arch = "xtensa")]
use esp_println::println;

#[cfg(not(target_arch = "xtensa"))]
const AP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);

#[cfg(target_arch = "xtensa")]
const DHCP_SERVER_PORT: u16 = 67;
#[cfg(target_arch = "xtensa")]
const DHCP_CLIENT_PORT: u16 = 68;
const DHCP_MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];

const DHCP_MSG_DISCOVER: u8 = 1;
const DHCP_MSG_OFFER: u8 = 2;
const DHCP_MSG_REQUEST: u8 = 3;
const DHCP_MSG_ACK: u8 = 5;
const DHCP_MSG_NAK: u8 = 6;

const OPT_SUBNET_MASK: u8 = 1;
const OPT_ROUTER: u8 = 3;
const OPT_DNS: u8 = 6;
const OPT_REQUESTED_IP: u8 = 50;
const OPT_LEASE_TIME: u8 = 51;
const OPT_MSG_TYPE: u8 = 53;
const OPT_SERVER_ID: u8 = 54;
const OPT_END: u8 = 255;

const LEASE_POOL_START: u8 = 2;
const LEASE_POOL_COUNT: usize = 9; // 192.168.4.2 ..= 192.168.4.10
const LEASE_TIME_SECS: u32 = 3600;
const DHCP_BUF_LEN: usize = 576;

pub static ACTIVE_DHCP_LEASES: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Copy)]
struct LeaseEntry {
    mac: [u8; 6],
    expires_at_secs: Option<u64>,
}

struct LeasePool {
    entries: [LeaseEntry; LEASE_POOL_COUNT],
}

impl LeasePool {
    const fn new() -> Self {
        Self {
            entries: [LeaseEntry {
                mac: [0u8; 6],
                expires_at_secs: None,
            }; LEASE_POOL_COUNT],
        }
    }

    fn expire_stale(&mut self, now_secs: u64) {
        let mut changed = false;
        for e in self.entries.iter_mut() {
            if let Some(exp) = e.expires_at_secs
                && now_secs >= exp
            {
                e.expires_at_secs = None;
                changed = true;
            }
        }
        if changed {
            self.publish_count();
        }
    }

    fn slot_for_ip(ip: Ipv4Addr) -> Option<usize> {
        let ap = AP_IP.octets();
        let oct = ip.octets();
        if oct[0] == ap[0] && oct[1] == ap[1] && oct[2] == ap[2] && oct[3] >= LEASE_POOL_START {
            let slot = (oct[3] - LEASE_POOL_START) as usize;
            if slot < LEASE_POOL_COUNT {
                return Some(slot);
            }
        }
        None
    }

    fn find_mac(&self, mac: [u8; 6]) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.expires_at_secs.is_some() && e.mac == mac)
    }

    /// Soft-offers an IP on DISCOVER without committing a lease or evicting live clients.
    fn offer_for(
        &mut self,
        mac: [u8; 6],
        req_ip: Option<Ipv4Addr>,
        now_secs: u64,
    ) -> Option<Ipv4Addr> {
        self.expire_stale(now_secs);
        if let Some(slot) = self.find_mac(mac) {
            return Some(Self::ip_for_slot(slot));
        }
        if let Some(ip) = req_ip
            && let Some(slot) = Self::slot_for_ip(ip)
            && self.entries[slot].expires_at_secs.is_none()
        {
            return Some(ip);
        }
        self.entries
            .iter()
            .position(|e| e.expires_at_secs.is_none())
            .map(Self::ip_for_slot)
    }

    /// Commits or renews a lease on REQUEST; returns `None` (for DHCPNAK) if unavailable/conflicting.
    fn commit_request(
        &mut self,
        mac: [u8; 6],
        req_ip: Option<Ipv4Addr>,
        now_secs: u64,
    ) -> Option<Ipv4Addr> {
        self.expire_stale(now_secs);
        let exp = now_secs.saturating_add(LEASE_TIME_SECS as u64);
        if let Some(owned) = self.find_mac(mac) {
            if let Some(ip) = req_ip {
                let slot = Self::slot_for_ip(ip)?;
                if slot != owned {
                    if self.entries[slot].expires_at_secs.is_some() {
                        return None;
                    }
                    self.entries[owned].expires_at_secs = None;
                    self.entries[slot] = LeaseEntry {
                        mac,
                        expires_at_secs: Some(exp),
                    };
                    self.publish_count();
                    return Some(ip);
                }
            }
            self.entries[owned].expires_at_secs = Some(exp);
            self.publish_count();
            return Some(Self::ip_for_slot(owned));
        }

        let slot = if let Some(ip) = req_ip {
            let s = Self::slot_for_ip(ip)?;
            if self.entries[s].expires_at_secs.is_some() {
                return None;
            }
            s
        } else {
            self.entries
                .iter()
                .position(|e| e.expires_at_secs.is_none())?
        };

        self.entries[slot] = LeaseEntry {
            mac,
            expires_at_secs: Some(exp),
        };
        self.publish_count();
        Some(Self::ip_for_slot(slot))
    }

    fn publish_count(&self) {
        let count = self
            .entries
            .iter()
            .filter(|e| e.expires_at_secs.is_some())
            .count() as u8;
        ACTIVE_DHCP_LEASES.store(count, Ordering::Relaxed);
    }

    const fn ip_for_slot(slot: usize) -> Ipv4Addr {
        let oct = AP_IP.octets();
        Ipv4Addr::new(oct[0], oct[1], oct[2], LEASE_POOL_START + slot as u8)
    }
}

fn parse_dhcp_request(pkt: &[u8]) -> Option<(u8, Option<Ipv4Addr>)> {
    if pkt.len() < 240 || pkt[0] != 1 || pkt[236..240] != DHCP_MAGIC_COOKIE {
        return None;
    }
    let ciaddr = Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]);
    let ciaddr_opt = (!ciaddr.is_unspecified()).then_some(ciaddr);
    let mut msg_type = None;
    let mut opt50 = None;
    let mut i = 240;
    while i < pkt.len() {
        let opt = pkt[i];
        if opt == 0 {
            i += 1;
            continue;
        }
        if opt == OPT_END {
            break;
        }
        if i + 1 >= pkt.len() {
            break;
        }
        let len = pkt[i + 1] as usize;
        let data_start = i + 2;
        if data_start + len > pkt.len() {
            break;
        }
        if opt == OPT_MSG_TYPE && len == 1 {
            msg_type = Some(pkt[data_start]);
        } else if opt == OPT_REQUESTED_IP && len == 4 {
            opt50 = Some(Ipv4Addr::new(
                pkt[data_start],
                pkt[data_start + 1],
                pkt[data_start + 2],
                pkt[data_start + 3],
            ));
        }
        i = data_start + len;
    }
    msg_type.map(|t| (t, opt50.or(ciaddr_opt)))
}

fn build_dhcp_reply(
    req: &[u8],
    reply_type: u8,
    offered_ip: Ipv4Addr,
    out: &mut [u8; DHCP_BUF_LEN],
) -> usize {
    out.fill(0);
    // BOOTP reply header
    out[0] = 2; // BOOTREPLY
    out[1] = 1; // Ethernet
    out[2] = 6; // MAC len
    out[4..8].copy_from_slice(&req[4..8]); // xid
    out[10..12].copy_from_slice(&[0x80, 0x00]); // Broadcast flag
    out[16..20].copy_from_slice(&offered_ip.octets()); // yiaddr
    out[20..24].copy_from_slice(&AP_IP.octets()); // siaddr
    out[28..44].copy_from_slice(&req[28..44]); // chaddr
    out[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);

    let mut pos = 240;
    let mut push_opt = |code: u8, data: &[u8]| {
        if pos + 2 + data.len() < DHCP_BUF_LEN {
            out[pos] = code;
            out[pos + 1] = data.len() as u8;
            out[pos + 2..pos + 2 + data.len()].copy_from_slice(data);
            pos += 2 + data.len();
        }
    };

    push_opt(OPT_MSG_TYPE, &[reply_type]);
    push_opt(OPT_SERVER_ID, &AP_IP.octets());
    if reply_type != DHCP_MSG_NAK {
        push_opt(OPT_LEASE_TIME, &LEASE_TIME_SECS.to_be_bytes());
        push_opt(OPT_SUBNET_MASK, &[255, 255, 255, 0]);
        push_opt(OPT_ROUTER, &AP_IP.octets());
        push_opt(OPT_DNS, &AP_IP.octets());
    }
    out[pos] = OPT_END;
    pos += 1;
    pos.max(300)
}

/// Runs the SoftAP DHCPv4 server forever (cancelled via `select` when SoftAP stops).
#[cfg(target_arch = "xtensa")]
pub async fn run_dhcp_server(stack: Stack<'_>) {
    ACTIVE_DHCP_LEASES.store(0, Ordering::Relaxed);

    let mut scratch = crate::sys::staging::WIFI_DHCP_SCRATCH.lock().await;
    let (rx_buf, rest) = scratch.split_at_mut(DHCP_BUF_LEN);
    let (tx_buf, rest) = rest.split_at_mut(DHCP_BUF_LEN);
    let (pkt_buf, reply_buf) = rest.split_at_mut(DHCP_BUF_LEN);
    let mut rx_meta = [PacketMetadata::EMPTY; 1];
    let mut tx_meta = [PacketMetadata::EMPTY; 1];
    let mut pool = LeasePool::new();

    let mut socket = UdpSocket::new(stack, &mut rx_meta, rx_buf, &mut tx_meta, tx_buf);
    if let Err(e) = socket.bind(DHCP_SERVER_PORT) {
        println!("[dhcp] bind :67 failed: {:?}", e);
        return;
    }

    let bcast = IpEndpoint::new(Ipv4Addr::BROADCAST.into(), DHCP_CLIENT_PORT);

    loop {
        let Ok((n, _src)) = socket.recv_from(pkt_buf).await else {
            continue;
        };
        let Some((msg_type, req_ip)) = parse_dhcp_request(&pkt_buf[..n]) else {
            continue;
        };
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&pkt_buf[28..34]);
        let now_secs = Instant::now().as_secs();
        let (reply_type, ip) = match msg_type {
            DHCP_MSG_DISCOVER => match pool.offer_for(mac, req_ip, now_secs) {
                Some(ip) => (DHCP_MSG_OFFER, ip),
                None => continue,
            },
            DHCP_MSG_REQUEST => match pool.commit_request(mac, req_ip, now_secs) {
                Some(ip) => (DHCP_MSG_ACK, ip),
                None => (DHCP_MSG_NAK, Ipv4Addr::UNSPECIFIED),
            },
            _ => continue,
        };
        let Some(reply_arr) = reply_buf.first_chunk_mut::<DHCP_BUF_LEN>() else {
            continue;
        };
        let reply_len = build_dhcp_reply(&pkt_buf[..n], reply_type, ip, reply_arr);
        let _ = socket.send_to(&reply_arr[..reply_len], bcast).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_client_pkt(
        xid: [u8; 4],
        mac: [u8; 6],
        ciaddr: Ipv4Addr,
        options: &[u8],
    ) -> [u8; 300] {
        let mut pkt = [0u8; 300];
        pkt[0] = 1; // BOOTREQUEST
        pkt[1] = 1; // Ethernet
        pkt[2] = 6; // MAC len
        pkt[4..8].copy_from_slice(&xid);
        pkt[12..16].copy_from_slice(&ciaddr.octets());
        pkt[28..34].copy_from_slice(&mac);
        pkt[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);
        let end = (240 + options.len()).min(pkt.len());
        pkt[240..end].copy_from_slice(&options[..end - 240]);
        pkt
    }

    fn find_option(pkt: &[u8], code: u8) -> Option<&[u8]> {
        let mut i = 240;
        while i < pkt.len() {
            let opt = pkt[i];
            if opt == 0 {
                i += 1;
                continue;
            }
            if opt == OPT_END {
                return None;
            }
            if i + 1 >= pkt.len() {
                return None;
            }
            let len = pkt[i + 1] as usize;
            let start = i + 2;
            if start + len > pkt.len() {
                return None;
            }
            if opt == code {
                return Some(&pkt[start..start + len]);
            }
            i = start + len;
        }
        None
    }

    #[test]
    fn parse_dhcp_discover_and_request_packets() {
        let mac = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01];
        let discover = make_client_pkt(
            [1, 2, 3, 4],
            mac,
            Ipv4Addr::UNSPECIFIED,
            &[OPT_MSG_TYPE, 1, DHCP_MSG_DISCOVER, OPT_END],
        );
        assert_eq!(parse_dhcp_request(&discover), Some((DHCP_MSG_DISCOVER, None)));

        // REQUEST with pad byte + Option 50 requested IP
        let req = make_client_pkt(
            [1, 2, 3, 5],
            mac,
            Ipv4Addr::UNSPECIFIED,
            &[
                0, // pad
                OPT_MSG_TYPE,
                1,
                DHCP_MSG_REQUEST,
                OPT_REQUESTED_IP,
                4,
                192,
                168,
                4,
                7,
                OPT_END,
            ],
        );
        assert_eq!(
            parse_dhcp_request(&req),
            Some((DHCP_MSG_REQUEST, Some(Ipv4Addr::new(192, 168, 4, 7))))
        );

        // REQUEST falling back to ciaddr when Option 50 is absent
        let renew = make_client_pkt(
            [1, 2, 3, 6],
            mac,
            Ipv4Addr::new(192, 168, 4, 5),
            &[OPT_MSG_TYPE, 1, DHCP_MSG_REQUEST, OPT_END],
        );
        assert_eq!(
            parse_dhcp_request(&renew),
            Some((DHCP_MSG_REQUEST, Some(Ipv4Addr::new(192, 168, 4, 5))))
        );
    }

    #[test]
    fn parse_dhcp_rejects_malformed_and_truncated_packets() {
        // Too short (< 240 bytes)
        assert_eq!(parse_dhcp_request(&[1u8; 239]), None);

        // Wrong BOOTP op (2 = BOOTREPLY instead of 1 = BOOTREQUEST)
        let mut bad_op = make_client_pkt(
            [0; 4],
            [0; 6],
            Ipv4Addr::UNSPECIFIED,
            &[OPT_MSG_TYPE, 1, DHCP_MSG_DISCOVER, OPT_END],
        );
        bad_op[0] = 2;
        assert_eq!(parse_dhcp_request(&bad_op), None);

        // Bad magic cookie
        let mut bad_cookie = make_client_pkt(
            [0; 4],
            [0; 6],
            Ipv4Addr::UNSPECIFIED,
            &[OPT_MSG_TYPE, 1, DHCP_MSG_DISCOVER, OPT_END],
        );
        bad_cookie[236] = 0;
        assert_eq!(parse_dhcp_request(&bad_cookie), None);

        // Missing OPT_MSG_TYPE
        let no_type = make_client_pkt(
            [0; 4],
            [0; 6],
            Ipv4Addr::UNSPECIFIED,
            &[OPT_REQUESTED_IP, 4, 192, 168, 4, 2, OPT_END],
        );
        assert_eq!(parse_dhcp_request(&no_type), None);

        // Truncated option length past packet end
        let mut trunc = [0u8; 244];
        trunc[0] = 1;
        trunc[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);
        trunc[240] = OPT_MSG_TYPE;
        trunc[241] = 10; // claims 10 bytes, only 2 remain
        assert_eq!(parse_dhcp_request(&trunc), None);
    }

    #[test]
    fn lease_pool_allocation_renewal_exhaustion_and_expiration() {
        let mut pool = LeasePool::new();
        let now = 100u64;

        // Allocate all 9 pool slots (192.168.4.2 ..= 192.168.4.10)
        for i in 0..LEASE_POOL_COUNT {
            let mac = [0x02, 0x00, 0x00, 0x00, 0x00, i as u8];
            let expected = Ipv4Addr::new(192, 168, 4, LEASE_POOL_START + i as u8);
            // Soft offer does not commit the slot yet
            assert_eq!(pool.offer_for(mac, None, now), Some(expected));
            assert_eq!(pool.commit_request(mac, Some(expected), now), Some(expected));
        }

        // Pool is now exhausted for a 10th MAC
        let tenth_mac = [0x02, 0x00, 0x00, 0x00, 0x00, 0x99];
        assert_eq!(pool.offer_for(tenth_mac, None, now + 10), None);
        assert_eq!(pool.commit_request(tenth_mac, None, now + 10), None);

        // Existing MAC still gets re-offered and renewed with its own IP
        let mac0 = [0x02, 0x00, 0x00, 0x00, 0x00, 0x00];
        let ip0 = Ipv4Addr::new(192, 168, 4, 2);
        assert_eq!(pool.offer_for(mac0, None, now + 500), Some(ip0));
        assert_eq!(pool.commit_request(mac0, Some(ip0), now + 500), Some(ip0));

        // At now + LEASE_TIME_SECS, leases 1..9 expire while mac0 (renewed at now+500) remains active
        let after_exp = now + LEASE_TIME_SECS as u64;
        assert_eq!(
            pool.offer_for(tenth_mac, None, after_exp),
            Some(Ipv4Addr::new(192, 168, 4, 3))
        );
        assert_eq!(
            pool.commit_request(tenth_mac, Some(Ipv4Addr::new(192, 168, 4, 3)), after_exp),
            Some(Ipv4Addr::new(192, 168, 4, 3))
        );
        // mac0 still owns 192.168.4.2
        assert_eq!(pool.find_mac(mac0), Some(0));
    }

    #[test]
    fn lease_pool_conflict_and_out_of_range_rejection() {
        let mut pool = LeasePool::new();
        let mac_a = [0x10, 0x20, 0x30, 0x40, 0x50, 0x01];
        let mac_b = [0x10, 0x20, 0x30, 0x40, 0x50, 0x02];
        let ip2 = Ipv4Addr::new(192, 168, 4, 2);
        let ip5 = Ipv4Addr::new(192, 168, 4, 5);

        assert_eq!(pool.commit_request(mac_a, Some(ip2), 10), Some(ip2));
        // mac_b requesting mac_a's IP -> conflict (None => DHCPNAK)
        assert_eq!(pool.commit_request(mac_b, Some(ip2), 10), None);
        // Out-of-pool IPs (gateway .1, above .10, wrong subnet) -> rejected
        assert_eq!(
            pool.commit_request(mac_b, Some(Ipv4Addr::new(192, 168, 4, 1)), 10),
            None
        );
        assert_eq!(
            pool.commit_request(mac_b, Some(Ipv4Addr::new(192, 168, 4, 11)), 10),
            None
        );
        assert_eq!(
            pool.commit_request(mac_b, Some(Ipv4Addr::new(10, 0, 0, 2)), 10),
            None
        );
        // mac_b requesting a free in-pool IP succeeds
        assert_eq!(pool.commit_request(mac_b, Some(ip5), 10), Some(ip5));
        // mac_a attempting to switch to mac_b's occupied IP fails
        assert_eq!(pool.commit_request(mac_a, Some(ip5), 10), None);
        // mac_a switching to a free IP (.6) succeeds and frees .2
        let ip6 = Ipv4Addr::new(192, 168, 4, 6);
        assert_eq!(pool.commit_request(mac_a, Some(ip6), 10), Some(ip6));
        assert_eq!(pool.offer_for([0x99; 6], Some(ip2), 10), Some(ip2));
    }

    #[test]
    fn build_dhcp_reply_offer_ack_and_nak_wire_layout() {
        let xid = [0xDE, 0xAD, 0xBE, 0xEF];
        let mac = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        let req = make_client_pkt(
            xid,
            mac,
            Ipv4Addr::UNSPECIFIED,
            &[OPT_MSG_TYPE, 1, DHCP_MSG_DISCOVER, OPT_END],
        );

        let mut out = [0u8; DHCP_BUF_LEN];
        let offered = Ipv4Addr::new(192, 168, 4, 4);

        for &reply_type in &[DHCP_MSG_OFFER, DHCP_MSG_ACK] {
            let len = build_dhcp_reply(&req, reply_type, offered, &mut out);
            assert!(len >= 300);
            assert_eq!(out[0], 2); // BOOTREPLY
            assert_eq!(out[1], 1); // Ethernet
            assert_eq!(out[2], 6); // MAC len
            assert_eq!(&out[4..8], &xid);
            assert_eq!(&out[10..12], &[0x80, 0x00]); // Broadcast flag
            assert_eq!(&out[16..20], &offered.octets()); // yiaddr
            assert_eq!(&out[20..24], &AP_IP.octets()); // siaddr
            assert_eq!(&out[28..34], &mac); // chaddr
            assert_eq!(&out[236..240], &DHCP_MAGIC_COOKIE);

            assert_eq!(find_option(&out[..len], OPT_MSG_TYPE), Some(&[reply_type][..]));
            assert_eq!(
                find_option(&out[..len], OPT_SERVER_ID),
                Some(&AP_IP.octets()[..])
            );
            assert_eq!(
                find_option(&out[..len], OPT_LEASE_TIME),
                Some(&LEASE_TIME_SECS.to_be_bytes()[..])
            );
            assert_eq!(
                find_option(&out[..len], OPT_SUBNET_MASK),
                Some(&[255, 255, 255, 0][..])
            );
            assert_eq!(find_option(&out[..len], OPT_ROUTER), Some(&AP_IP.octets()[..]));
            assert_eq!(find_option(&out[..len], OPT_DNS), Some(&AP_IP.octets()[..]));
            assert!(out[240..len].contains(&OPT_END));
        }

        // NAK omits lease time, subnet mask, router, and DNS options
        let nak_len = build_dhcp_reply(&req, DHCP_MSG_NAK, Ipv4Addr::UNSPECIFIED, &mut out);
        assert!(nak_len >= 300);
        assert_eq!(&out[16..20], &[0, 0, 0, 0]);
        assert_eq!(
            find_option(&out[..nak_len], OPT_MSG_TYPE),
            Some(&[DHCP_MSG_NAK][..])
        );
        assert_eq!(
            find_option(&out[..nak_len], OPT_SERVER_ID),
            Some(&AP_IP.octets()[..])
        );
        assert_eq!(find_option(&out[..nak_len], OPT_LEASE_TIME), None);
        assert_eq!(find_option(&out[..nak_len], OPT_SUBNET_MASK), None);
        assert_eq!(find_option(&out[..nak_len], OPT_ROUTER), None);
        assert_eq!(find_option(&out[..nak_len], OPT_DNS), None);
        assert!(out[240..nak_len].contains(&OPT_END));
    }
}
