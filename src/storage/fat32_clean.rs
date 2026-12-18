//! FAT32 clean-shutdown ("dirty bit") inspection and clearing helper.
//!
//! In FAT32, `FAT[1]` bit 27 (`0x0800_0000`, `ClnShutBitMask`) indicates a clean unmount (`1`) vs
//! dirty volume (`0`). Clearing the dirty bit (setting bit 27 = `1` in FAT1 and mirroring to FAT2)
//! allows macOS FSKit to mount the SD card immediately without running slow `fsck_msdos`.

pub const FAT32_CLEAN_SHUTDOWN_BIT: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fat32Layout {
    pub part_lba: u32,
    pub reserved_sectors: u16,
    pub num_fats: u8,
    pub fat_size_32: u32,
}

impl Fat32Layout {
    pub fn fat1_lba(&self) -> Option<u32> {
        self.part_lba.checked_add(self.reserved_sectors as u32)
    }

    pub fn fat2_lba(&self) -> Option<u32> {
        if self.num_fats >= 2 {
            self.fat1_lba()?.checked_add(self.fat_size_32)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fat32CleanReport {
    pub part_lba: u32,
    pub fat1_lba: u32,
    pub fat2_lba: Option<u32>,
    pub old_fat1: u32,
    pub new_fat1: u32,
    pub modified: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fat32CleanError {
    ReadFailed(u32),
    WriteFailed(u32),
    NotFat32,
    LbaOverflow,
}

#[allow(async_fn_in_trait)]
pub trait RawSectorIo {
    async fn read_sector(&mut self, lba: u32, out: &mut [u8; 512]) -> bool;
    async fn write_sector(&mut self, lba: u32, data: &[u8; 512]) -> bool;
}

pub const fn has_boot_signature(sec: &[u8; 512]) -> bool {
    sec[510] == 0x55 && sec[511] == 0xAA
}

/// Scans an MBR sector (LBA 0) for the active or first FAT32 partition (`0x0B` or `0x0C`).
pub fn find_fat32_partition_lba(mbr: &[u8; 512]) -> Option<u32> {
    if !has_boot_signature(mbr) {
        return None;
    }
    let mut first_fat32: Option<u32> = None;
    for i in 0..4 {
        let off = 446 + i * 16;
        let status = mbr[off];
        let ptype = mbr[off + 4];
        let lba_start = u32::from_le_bytes([
            mbr[off + 8],
            mbr[off + 9],
            mbr[off + 10],
            mbr[off + 11],
        ]);
        let sectors = u32::from_le_bytes([
            mbr[off + 12],
            mbr[off + 13],
            mbr[off + 14],
            mbr[off + 15],
        ]);
        if (ptype == 0x0B || ptype == 0x0C) && lba_start > 0 && sectors > 0 {
            if status == 0x80 {
                return Some(lba_start);
            }
            if first_fat32.is_none() {
                first_fat32 = Some(lba_start);
            }
        }
    }
    first_fat32
}

/// Validates and parses a FAT32 Volume Boot Record (BPB) at `part_lba`.
pub fn parse_fat32_bpb(part_lba: u32, vbr: &[u8; 512]) -> Option<Fat32Layout> {
    if !has_boot_signature(vbr) {
        return None;
    }
    let valid_jump = (vbr[0] == 0xEB && vbr[2] == 0x90) || vbr[0] == 0xE9;
    let fat32_sig = &vbr[82..87] == b"FAT32";
    if !valid_jump && !fat32_sig {
        return None;
    }
    let bytes_per_sector = u16::from_le_bytes([vbr[11], vbr[12]]);
    let sectors_per_cluster = vbr[13];
    let reserved_sectors = u16::from_le_bytes([vbr[14], vbr[15]]);
    let num_fats = vbr[16];
    let root_entry_count = u16::from_le_bytes([vbr[17], vbr[18]]);
    let fat_size_16 = u16::from_le_bytes([vbr[22], vbr[23]]);
    let fat_size_32 = u32::from_le_bytes([vbr[36], vbr[37], vbr[38], vbr[39]]);

    if bytes_per_sector != 512
        || sectors_per_cluster == 0
        || !sectors_per_cluster.is_power_of_two()
        || reserved_sectors == 0
        || num_fats == 0
        || root_entry_count != 0
        || fat_size_16 != 0
        || fat_size_32 == 0
    {
        return None;
    }

    Some(Fat32Layout {
        part_lba,
        reserved_sectors,
        num_fats,
        fat_size_32,
    })
}

/// Inspects `FAT[1]` bit 27 (`0x0800_0000`) on the SD card and sets it to `1` (clean) in FAT1
/// (and mirrors to FAT2 if `num_fats >= 2`) when currently `0` (dirty).
pub async fn clear_fat32_dirty_bit<S: RawSectorIo>(
    io: &mut S,
) -> Result<Fat32CleanReport, Fat32CleanError> {
    let mut sector = [0u8; 512];
    if !io.read_sector(0, &mut sector).await {
        return Err(Fat32CleanError::ReadFailed(0));
    }

    let layout = if let Some(part_lba) = find_fat32_partition_lba(&sector) {
        if !io.read_sector(part_lba, &mut sector).await {
            return Err(Fat32CleanError::ReadFailed(part_lba));
        }
        parse_fat32_bpb(part_lba, &sector).ok_or(Fat32CleanError::NotFat32)?
    } else {
        // Superfloppy fallback: LBA 0 is already a FAT32 VBR
        parse_fat32_bpb(0, &sector).ok_or(Fat32CleanError::NotFat32)?
    };

    let fat1_lba = layout.fat1_lba().ok_or(Fat32CleanError::LbaOverflow)?;
    let fat2_lba = if layout.num_fats >= 2 {
        Some(layout.fat2_lba().ok_or(Fat32CleanError::LbaOverflow)?)
    } else {
        None
    };

    if !io.read_sector(fat1_lba, &mut sector).await {
        return Err(Fat32CleanError::ReadFailed(fat1_lba));
    }

    let old_fat1 = u32::from_le_bytes([sector[4], sector[5], sector[6], sector[7]]);
    if (old_fat1 & FAT32_CLEAN_SHUTDOWN_BIT) != 0 {
        return Ok(Fat32CleanReport {
            part_lba: layout.part_lba,
            fat1_lba,
            fat2_lba,
            old_fat1,
            new_fat1: old_fat1,
            modified: false,
        });
    }

    let new_fat1 = old_fat1 | FAT32_CLEAN_SHUTDOWN_BIT;
    sector[4..8].copy_from_slice(&new_fat1.to_le_bytes());

    if !io.write_sector(fat1_lba, &sector).await {
        return Err(Fat32CleanError::WriteFailed(fat1_lba));
    }
    if let Some(f2) = fat2_lba {
        if !io.write_sector(f2, &sector).await {
            return Err(Fat32CleanError::WriteFailed(f2));
        }
    }

    Ok(Fat32CleanReport {
        part_lba: layout.part_lba,
        fat1_lba,
        fat2_lba,
        old_fat1,
        new_fat1,
        modified: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    use std::vec::Vec;

    fn block_on_host<F: Future>(fut: F) -> F::Output {
        fn no_op(_: *const ()) {}
        fn clone(p: *const ()) -> RawWaker {
            RawWaker::new(p, &VTABLE)
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, no_op, no_op, no_op);
        let waker = unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(fut);
        loop {
            if let Poll::Ready(val) = Pin::as_mut(&mut fut).poll(&mut cx) {
                return val;
            }
        }
    }

    struct MockDisk {
        sectors: BTreeMap<u32, [u8; 512]>,
        writes: Vec<u32>,
    }

    impl MockDisk {
        fn new() -> Self {
            Self {
                sectors: BTreeMap::new(),
                writes: Vec::new(),
            }
        }

        fn set(&mut self, lba: u32, sec: [u8; 512]) {
            self.sectors.insert(lba, sec);
        }

        fn get(&self, lba: u32) -> [u8; 512] {
            self.sectors.get(&lba).copied().unwrap_or([0u8; 512])
        }
    }

    impl RawSectorIo for MockDisk {
        async fn read_sector(&mut self, lba: u32, out: &mut [u8; 512]) -> bool {
            *out = self.get(lba);
            true
        }

        async fn write_sector(&mut self, lba: u32, data: &[u8; 512]) -> bool {
            self.writes.push(lba);
            self.sectors.insert(lba, *data);
            true
        }
    }

    fn build_mbr(part_lba: u32, ptype: u8, active: bool) -> [u8; 512] {
        let mut mbr = [0u8; 512];
        mbr[446] = if active { 0x80 } else { 0x00 };
        mbr[446 + 4] = ptype;
        mbr[446 + 8..446 + 12].copy_from_slice(&part_lba.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&60_000_000u32.to_le_bytes());
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
        mbr
    }

    fn build_fat32_vbr(reserved: u16, num_fats: u8, fat_sz32: u32) -> [u8; 512] {
        let mut vbr = [0u8; 512];
        vbr[0] = 0xEB;
        vbr[1] = 0x58;
        vbr[2] = 0x90;
        vbr[11..13].copy_from_slice(&512u16.to_le_bytes());
        vbr[13] = 64; // 32 KiB clusters
        vbr[14..16].copy_from_slice(&reserved.to_le_bytes());
        vbr[16] = num_fats;
        vbr[36..40].copy_from_slice(&fat_sz32.to_le_bytes());
        vbr[82..90].copy_from_slice(b"FAT32   ");
        vbr[510] = 0x55;
        vbr[511] = 0xAA;
        vbr
    }

    #[test]
    fn mbr_fat32_dirty_bit_flipped_on_fat1_and_fat2() {
        let part_lba = 8192u32;
        let reserved = 32u16;
        let fat_sz32 = 15_000u32;
        let fat1_lba = part_lba + reserved as u32;
        let fat2_lba = fat1_lba + fat_sz32;

        let mut disk = MockDisk::new();
        disk.set(0, build_mbr(part_lba, 0x0C, true));
        disk.set(part_lba, build_fat32_vbr(reserved, 2, fat_sz32));

        let mut fat_sec = [0u8; 512];
        fat_sec[0..4].copy_from_slice(&0x0FFF_FFF8u32.to_le_bytes());
        // Bit 27 = 0 (dirty), bit 26 = 1 (no hard error)
        let dirty_val = 0x07FF_FFFFu32;
        fat_sec[4..8].copy_from_slice(&dirty_val.to_le_bytes());
        disk.set(fat1_lba, fat_sec);
        disk.set(fat2_lba, fat_sec);

        let rep = block_on_host(clear_fat32_dirty_bit(&mut disk)).expect("clean ok");
        assert_eq!(rep.part_lba, part_lba);
        assert_eq!(rep.fat1_lba, fat1_lba);
        assert_eq!(rep.fat2_lba, Some(fat2_lba));
        assert_eq!(rep.old_fat1, dirty_val);
        assert_eq!(rep.new_fat1, 0x0FFF_FFFFu32);
        assert!(rep.modified);
        assert_eq!(disk.writes, vec![fat1_lba, fat2_lba]);

        let updated1 = disk.get(fat1_lba);
        let updated2 = disk.get(fat2_lba);
        assert_eq!(
            u32::from_le_bytes([updated1[4], updated1[5], updated1[6], updated1[7]]),
            0x0FFF_FFFF
        );
        assert_eq!(updated1, updated2);
    }

    #[test]
    fn already_clean_fat32_is_noop() {
        let mut disk = MockDisk::new();
        // Superfloppy (VBR directly at LBA 0) with 2 FATs and bit 27 already 1
        disk.set(0, build_fat32_vbr(32, 2, 1024));
        let mut fat_sec = [0u8; 512];
        fat_sec[4..8].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
        disk.set(32, fat_sec);

        let rep = block_on_host(clear_fat32_dirty_bit(&mut disk)).expect("already clean ok");
        assert_eq!(rep.part_lba, 0);
        assert_eq!(rep.fat1_lba, 32);
        assert_eq!(rep.fat2_lba, Some(1056));
        assert!(!rep.modified);
        assert!(disk.writes.is_empty());
    }

    #[test]
    fn rejects_non_fat32_volumes() {
        let mut disk = MockDisk::new();
        // exFAT / NTFS partition type 0x07
        disk.set(0, build_mbr(2048, 0x07, true));
        assert_eq!(
            block_on_host(clear_fat32_dirty_bit(&mut disk)),
            Err(Fat32CleanError::NotFat32)
        );

        // FAT16 VBR (fat_size_16 != 0, root_entry_count != 0)
        let mut fat16 = build_fat32_vbr(1, 2, 0);
        fat16[17..19].copy_from_slice(&512u16.to_le_bytes());
        fat16[22..24].copy_from_slice(&200u16.to_le_bytes());
        disk.set(0, build_mbr(2048, 0x0C, false));
        disk.set(2048, fat16);
        assert_eq!(
            block_on_host(clear_fat32_dirty_bit(&mut disk)),
            Err(Fat32CleanError::NotFat32)
        );
    }
}
