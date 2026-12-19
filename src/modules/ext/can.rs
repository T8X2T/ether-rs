//! Pure, zero-heap CAN 2.0B / ESP32-S3 TWAI® frame model, RX FIFO decoder,
//! bounded deduplicated frame table, and display formatter.

use core::fmt::Write;
use heapless::String;

/// Default bounded capacity for the live CAN sniffer table.
pub const CAN_TABLE_CAPACITY: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanBitrate {
    Kbps125,
    Kbps250,
    Kbps500,
    Kbps1000,
}

impl CanBitrate {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Kbps125 => "125k",
            Self::Kbps250 => "250k",
            Self::Kbps500 => "500k",
            Self::Kbps1000 => "1M",
        }
    }

    #[allow(dead_code)]
    pub const fn bps(self) -> u32 {
        match self {
            Self::Kbps125 => 125_000,
            Self::Kbps250 => 250_000,
            Self::Kbps500 => 500_000,
            Self::Kbps1000 => 1_000_000,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Kbps125 => Self::Kbps250,
            Self::Kbps250 => Self::Kbps500,
            Self::Kbps500 => Self::Kbps1000,
            Self::Kbps1000 => Self::Kbps125,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanBusMode {
    /// Safe passive bus sniffing (no ACKs or error frames driven on the bus).
    ListenOnly,
    /// Active bus participation allowing frame replay / injection.
    Normal,
}

impl CanBusMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ListenOnly => "LISTEN",
            Self::Normal => "TX",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::ListenOnly => Self::Normal,
            Self::Normal => Self::ListenOnly,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanFrameRecord {
    pub id: u32,
    pub extended: bool,
    pub rtr: bool,
    pub dlc: u8,
    pub data: [u8; 8],
    pub count: u32,
}

impl CanFrameRecord {
    pub const fn empty() -> Self {
        Self {
            id: 0,
            extended: false,
            rtr: false,
            dlc: 0,
            data: [0u8; 8],
            count: 0,
        }
    }
}

/// Decodes a 13-byte ESP32-S3 TWAI hardware RX FIFO buffer (`TWAI_DATA_0..12`, TRM Ch. 31.5.2)
/// into a `CanFrameRecord`.
pub const fn decode_twai_rx_buffer(raw: &[u8; 13]) -> CanFrameRecord {
    let info = raw[0];
    let extended = (info & 0x80) != 0;
    let rtr = (info & 0x40) != 0;
    let raw_dlc = info & 0x0F;
    let dlc = if raw_dlc > 8 { 8 } else { raw_dlc };

    let (id, data_start) = if extended {
        let id = ((raw[1] as u32) << 21)
            | ((raw[2] as u32) << 13)
            | ((raw[3] as u32) << 5)
            | ((raw[4] as u32) >> 3);
        (id, 5usize)
    } else {
        let id = ((raw[1] as u32) << 3) | ((raw[2] as u32) >> 5);
        (id, 3usize)
    };

    let mut data = [0u8; 8];
    if !rtr {
        let mut i = 0usize;
        while i < dlc as usize {
            data[i] = raw[data_start + i];
            i += 1;
        }
    }

    CanFrameRecord {
        id,
        extended,
        rtr,
        dlc,
        data,
        count: 1,
    }
}

/// Bounded, zero-heap CAN frame table deduplicated by `(id, extended)` with live bus counters.
pub struct CanFrameTable<const N: usize> {
    entries: [CanFrameRecord; N],
    len: usize,
    pub total_rx: u32,
    pub rx_errors: u8,
    pub tx_errors: u8,
    pub bus_off: bool,
}

impl<const N: usize> CanFrameTable<N> {
    pub const fn new() -> Self {
        Self {
            entries: [CanFrameRecord::empty(); N],
            len: 0,
            total_rx: 0,
            rx_errors: 0,
            tx_errors: 0,
            bus_off: false,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.total_rx = 0;
        self.rx_errors = 0;
        self.tx_errors = 0;
        self.bus_off = false;
    }

    #[allow(dead_code)]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[allow(dead_code)]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[CanFrameRecord] {
        &self.entries[..self.len]
    }

    /// Upserts a received frame by `(id, extended)`: updates latest DLC/RTR/payload and
    /// increments `count`. If full and the ID is unseen, saturates safely without panicking.
    pub fn upsert(&mut self, frame: CanFrameRecord) -> bool {
        self.total_rx = self.total_rx.saturating_add(1);
        for slot in &mut self.entries[..self.len] {
            if slot.id == frame.id && slot.extended == frame.extended {
                slot.rtr = frame.rtr;
                slot.dlc = frame.dlc.min(8);
                slot.data = frame.data;
                slot.count = slot.count.saturating_add(1);
                return true;
            }
        }
        if self.len >= N {
            return false;
        }
        let mut rec = frame;
        rec.dlc = rec.dlc.min(8);
        rec.count = rec.count.max(1);
        self.entries[self.len] = rec;
        self.len += 1;
        true
    }
}

/// Formats one CAN frame record for compact display:
/// - Standard 11-bit: `7DF [8] 02 01 0C 00 00 00 00 00 x12`
/// - Extended 29-bit: `18DAF110 [8] 03 41 0C 1A F8 00 00 00 x4`
/// - Remote frame:    `123 [4] RTR x2`
pub fn format_can_frame_line(rec: &CanFrameRecord, out: &mut String<64>) {
    out.clear();
    if rec.extended {
        let _ = write!(out, "{:08X} [{}]", rec.id & 0x1FFF_FFFF, rec.dlc.min(8));
    } else {
        let _ = write!(out, "{:03X} [{}]", rec.id & 0x7FF, rec.dlc.min(8));
    }
    if rec.rtr {
        let _ = out.push_str(" RTR");
    } else {
        for &b in &rec.data[..rec.dlc.min(8) as usize] {
            let _ = write!(out, " {:02X}", b);
        }
    }
    let _ = write!(out, " x{}", rec.count);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_bitrate_and_mode_cycle() {
        let b = CanBitrate::Kbps125;
        assert_eq!(b.label(), "125k");
        assert_eq!(b.bps(), 125_000);
        let b = b.next();
        assert_eq!(b, CanBitrate::Kbps250);
        assert_eq!(b.bps(), 250_000);
        let b = b.next();
        assert_eq!(b, CanBitrate::Kbps500);
        assert_eq!(b.label(), "500k");
        let b = b.next();
        assert_eq!(b, CanBitrate::Kbps1000);
        assert_eq!(b.label(), "1M");
        assert_eq!(b.bps(), 1_000_000);
        assert_eq!(b.next(), CanBitrate::Kbps125);

        assert_eq!(CanBusMode::ListenOnly.label(), "LISTEN");
        assert_eq!(CanBusMode::ListenOnly.toggle(), CanBusMode::Normal);
        assert_eq!(CanBusMode::Normal.label(), "TX");
        assert_eq!(CanBusMode::Normal.toggle(), CanBusMode::ListenOnly);
    }

    #[test]
    fn can_table_upsert_deduplicates_and_saturates_safely() {
        let mut tbl: CanFrameTable<2> = CanFrameTable::new();
        assert!(tbl.is_empty());

        let f1 = CanFrameRecord {
            id: 0x7DF,
            extended: false,
            rtr: false,
            dlc: 3,
            data: [0x02, 0x01, 0x0C, 0, 0, 0, 0, 0],
            count: 1,
        };
        let f1_updated = CanFrameRecord {
            id: 0x7DF,
            extended: false,
            rtr: false,
            dlc: 4,
            data: [0x03, 0x41, 0x0C, 0x1A, 0, 0, 0, 0],
            count: 1,
        };
        let f2 = CanFrameRecord {
            id: 0x18DA_F110,
            extended: true,
            rtr: false,
            dlc: 2,
            data: [0xAA, 0x55, 0, 0, 0, 0, 0, 0],
            count: 1,
        };
        let f3 = CanFrameRecord {
            id: 0x100,
            extended: false,
            rtr: false,
            dlc: 1,
            data: [0xFF, 0, 0, 0, 0, 0, 0, 0],
            count: 1,
        };

        assert!(tbl.upsert(f1));
        assert!(tbl.upsert(f1_updated));
        assert_eq!(tbl.len(), 1);
        assert_eq!(tbl.as_slice()[0].count, 2);
        assert_eq!(tbl.as_slice()[0].dlc, 4);
        assert_eq!(tbl.as_slice()[0].data[3], 0x1A);

        assert!(tbl.upsert(f2));
        assert_eq!(tbl.len(), 2);
        // Full table rejects new unseen ID without panic while still counting total_rx
        assert!(!tbl.upsert(f3));
        assert_eq!(tbl.len(), 2);
        assert_eq!(tbl.total_rx, 4);

        tbl.clear();
        assert!(tbl.is_empty());
        assert_eq!(tbl.total_rx, 0);
    }

    #[test]
    fn can_frame_formatting_and_twai_rx_buffer_decoding() {
        // Standard 11-bit ID 0x7DF: raw[1]=0x7DF>>3 = 0xFB, raw[2]=(0x7DF&7)<<5 = 0xE0
        let std_raw = [0x03, 0xFB, 0xE0, 0x02, 0x01, 0x0C, 0, 0, 0, 0, 0, 0, 0];
        let mut std_rec = decode_twai_rx_buffer(&std_raw);
        assert_eq!(std_rec.id, 0x7DF);
        assert!(!std_rec.extended);
        assert!(!std_rec.rtr);
        assert_eq!(std_rec.dlc, 3);
        assert_eq!(&std_rec.data[..3], &[0x02, 0x01, 0x0C]);
        std_rec.count = 12;

        let mut line: String<64> = String::new();
        format_can_frame_line(&std_rec, &mut line);
        assert_eq!(line.as_str(), "7DF [3] 02 01 0C x12");

        // Extended 29-bit ID 0x18DAF110
        let ext_id: u32 = 0x18DA_F110;
        let ext_raw = [
            0x82, // EFF=1, RTR=0, DLC=2
            (ext_id >> 21) as u8,
            (ext_id >> 13) as u8,
            (ext_id >> 5) as u8,
            ((ext_id & 0x1F) << 3) as u8,
            0xDE,
            0xAD,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        let ext_rec = decode_twai_rx_buffer(&ext_raw);
        assert!(ext_rec.extended);
        assert_eq!(ext_rec.id, ext_id);
        assert_eq!(ext_rec.dlc, 2);
        assert_eq!(&ext_rec.data[..2], &[0xDE, 0xAD]);
        format_can_frame_line(&ext_rec, &mut line);
        assert_eq!(line.as_str(), "18DAF110 [2] DE AD x1");

        // Standard RTR frame
        let rtr_rec = CanFrameRecord {
            id: 0x123,
            extended: false,
            rtr: true,
            dlc: 4,
            data: [0; 8],
            count: 2,
        };
        format_can_frame_line(&rtr_rec, &mut line);
        assert_eq!(line.as_str(), "123 [4] RTR x2");
    }
}
