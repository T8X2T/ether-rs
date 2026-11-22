use heapless::Vec;

pub const DEFAULT_MIFARE_KEYS: [[u8; 6]; 6] = [
    [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5],
    [0xD3, 0xF7, 0xD3, 0xF7, 0xD3, 0xF7],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xB0, 0xB1, 0xB2, 0xB3, 0xB4, 0xB5],
    [0x4D, 0x3A, 0x99, 0xC3, 0x51, 0xDD],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NfcDeviceType {
    MifareClassic1K,
    MifareClassic4K,
    Ntag213,
    Ntag215,
    Ntag216,
    Ultralight,
    Iso14443a,
}

impl NfcDeviceType {
    pub const fn flipper_name(self) -> &'static str {
        match self {
            Self::MifareClassic1K => "Mifare Classic 1K",
            Self::MifareClassic4K => "Mifare Classic 4K",
            Self::Ntag213 => "NTAG213",
            Self::Ntag215 => "NTAG215",
            Self::Ntag216 => "NTAG216",
            Self::Ultralight => "Mifare Ultralight",
            Self::Iso14443a => "ISO14443-3A",
        }
    }

    pub fn from_flipper_name(s: &str) -> Self {
        match s.trim() {
            "Mifare Classic 1K" | "Mifare Classic" => Self::MifareClassic1K,
            "Mifare Classic 4K" => Self::MifareClassic4K,
            "NTAG213" => Self::Ntag213,
            "NTAG215" => Self::Ntag215,
            "NTAG216" => Self::Ntag216,
            "Mifare Ultralight" | "NTAG/Ultralight" => Self::Ultralight,
            _ => Self::Iso14443a,
        }
    }

    pub const fn ntag_page_count(self) -> u8 {
        match self {
            Self::Ntag213 => 45,
            Self::Ntag215 => 135,
            Self::Ntag216 => 231,
            Self::Ultralight => 16,
            _ => 0,
        }
    }
}

pub fn classify_iso14443a(atqa: [u8; 2], sak: u8, cc_size_byte: Option<u8>) -> NfcDeviceType {
    match sak {
        0x08 | 0x88 => NfcDeviceType::MifareClassic1K,
        0x18 => NfcDeviceType::MifareClassic4K,
        0x00 if atqa == [0x00, 0x44] => match cc_size_byte {
            Some(0x12) => NfcDeviceType::Ntag213,
            Some(0x3E) => NfcDeviceType::Ntag215,
            Some(0x6D) => NfcDeviceType::Ntag216,
            _ => NfcDeviceType::Ultralight,
        },
        _ => NfcDeviceType::Iso14443a,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NfcDump {
    pub device_type: NfcDeviceType,
    pub uid: Vec<u8, 10>,
    pub atqa: [u8; 2],
    pub sak: u8,
    pub blocks: Vec<[u8; 16], 64>,
    pub pages: Vec<[u8; 4], 45>,
}

impl NfcDump {
    pub fn new(device_type: NfcDeviceType, uid: Vec<u8, 10>, atqa: [u8; 2], sak: u8) -> Self {
        Self {
            device_type,
            uid,
            atqa,
            sak,
            blocks: Vec::new(),
            pages: Vec::new(),
        }
    }
}
