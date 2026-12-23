//! PE32/PE32+ checksum and Authenticode fixup after patching a Windows binary.
//!
//! Modifying bytes inside a signed PE invalidates its Authenticode certificate
//! table and optional-header checksum. Clearing the stale security directory,
//! dropping `FORCE_INTEGRITY`, truncating a trailing detached certificate table
//! (only when it sits strictly past all sections), and recomputing the standard
//! PE checksum leaves a clean image that Windows loaders accept.

const FORCE_INTEGRITY: u16 = 0x0080;

/// Returns true when `buf` starts with a PE image header (`MZ` + `PE\0\0`).
pub fn is_pe(buf: &[u8]) -> bool {
    if buf.len() < 0x40 || buf[0] != b'M' || buf[1] != b'Z' {
        return false;
    }
    let Some(pe_offset) = read_u32(buf, 0x3c).map(|value| value as usize) else {
        return false;
    };
    pe_offset.checked_add(4).is_some_and(|end| end <= buf.len())
        && buf.get(pe_offset..pe_offset + 4) == Some(b"PE\0\0")
}

/// Clears stale Authenticode metadata, drops `FORCE_INTEGRITY`, truncates a
/// trailing certificate table, and recomputes the optional-header checksum.
pub fn fixup_if_pe(buf: &mut Vec<u8>) {
    if buf.len() < 0x40 || buf[0] != b'M' || buf[1] != b'Z' {
        return;
    }
    let Some(pe_offset) = read_u32(buf, 0x3c).map(|value| value as usize) else {
        return;
    };
    if pe_offset.checked_add(24).is_none_or(|end| end > buf.len())
        || buf.get(pe_offset..pe_offset + 4) != Some(b"PE\0\0")
    {
        return;
    }
    let Some(section_count) = read_u16(buf, pe_offset + 6).map(usize::from) else {
        return;
    };
    let Some(optional_size) = read_u16(buf, pe_offset + 20).map(usize::from) else {
        return;
    };
    let optional = pe_offset + 24;
    if optional.checked_add(72).is_none_or(|end| end > buf.len()) {
        return;
    }
    let magic = read_u16(buf, optional).unwrap_or(0);
    let security = match magic {
        0x10b => optional + 128,
        0x20b => optional + 144,
        _ => return,
    };
    let checksum_offset = optional + 64;
    let dll_chars_offset = optional + 70;
    if checksum_offset + 4 > buf.len() || dll_chars_offset + 2 > buf.len() {
        return;
    }

    let mut certificate = None;
    let mut strip_at = None;
    if security.checked_add(8).is_some_and(|end| end <= buf.len()) {
        let offset = read_u32(buf, security).unwrap_or(0) as usize;
        let size = read_u32(buf, security + 4).unwrap_or(0) as usize;
        if offset > 0 && size > 0 && offset <= buf.len() {
            certificate = Some((offset, size.min(buf.len() - offset)));
            let end_of_sections = sections_end(buf, pe_offset, section_count, optional_size);
            if offset >= end_of_sections && offset.checked_add(size) == Some(buf.len()) {
                strip_at = Some(offset);
            }
        }
        buf[security..security + 8].fill(0);
    }
    if let Some(offset) = strip_at {
        buf.truncate(offset);
        certificate = None;
    }
    let dll_chars = read_u16(buf, dll_chars_offset).unwrap_or(0);
    if dll_chars & FORCE_INTEGRITY != 0 {
        write_u16(buf, dll_chars_offset, dll_chars & !FORCE_INTEGRITY);
    }

    write_u32(buf, checksum_offset, 0);
    let checksum = pe_checksum(buf, certificate, checksum_offset);
    write_u32(buf, checksum_offset, checksum);
}

fn sections_end(buf: &[u8], pe_offset: usize, count: usize, optional_size: usize) -> usize {
    let table = pe_offset.saturating_add(24).saturating_add(optional_size);
    let mut end = table.saturating_add(count.saturating_mul(40));
    for index in 0..count.min(96) {
        let header = table.saturating_add(index * 40);
        let Some(raw_size) = read_u32(buf, header + 16).map(|value| value as usize) else {
            break;
        };
        let Some(raw_offset) = read_u32(buf, header + 20).map(|value| value as usize) else {
            break;
        };
        if raw_size > 0 {
            end = end.max(raw_offset.saturating_add(raw_size));
        }
    }
    end
}

fn pe_checksum(buf: &[u8], certificate: Option<(usize, usize)>, checksum_offset: usize) -> u32 {
    let mut sum: u64 = 0;
    let mut index = 0usize;
    while index < buf.len() {
        if index + 1 >= buf.len() {
            sum += u64::from(buf[index]);
            break;
        }
        let in_checksum = index == checksum_offset || index + 1 == checksum_offset;
        let in_certificate = certificate
            .is_some_and(|(start, size)| index >= start && index < start.saturating_add(size));
        if !in_checksum && !in_certificate {
            let word = u16::from_le_bytes([buf[index], buf[index + 1]]);
            sum += u64::from(word);
            sum = (sum & 0xffff) + (sum >> 16);
        }
        index += 2;
    }
    sum = (sum & 0xffff) + (sum >> 16);
    (sum as u32).wrapping_add(buf.len() as u32)
}

fn read_u16(buf: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let bytes: [u8; 2] = buf.get(offset..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32(buf: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = buf.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn write_u16(buf: &mut [u8], offset: usize, value: u16) {
    if let Some(end) = offset.checked_add(2) {
        if let Some(slot) = buf.get_mut(offset..end) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
    }
}

fn write_u32(buf: &mut [u8], offset: usize, value: u32) {
    if let Some(end) = offset.checked_add(4) {
        if let Some(slot) = buf.get_mut(offset..end) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_pe32_plus() -> Vec<u8> {
        let mut data = vec![0u8; 0x300];
        data[0..2].copy_from_slice(b"MZ");
        data[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        data[0x40..0x44].copy_from_slice(b"PE\0\0");
        data[0x54..0x56].copy_from_slice(&0xf0u16.to_le_bytes());
        let optional = 0x40 + 24;
        data[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        data[optional + 70..optional + 72].copy_from_slice(&FORCE_INTEGRITY.to_le_bytes());
        let security = optional + 144;
        data[security..security + 4].copy_from_slice(&0x200u32.to_le_bytes());
        data[security + 4..security + 8].copy_from_slice(&0x100u32.to_le_bytes());
        data
    }

    #[test]
    fn patched_pe_gets_checksum_and_clears_force_integrity() {
        let mut data = fake_pe32_plus();
        assert!(is_pe(&data));
        fixup_if_pe(&mut data);
        let optional = 0x40 + 24;
        assert_ne!(read_u32(&data, optional + 64).unwrap_or(0), 0);
        assert_eq!(read_u16(&data, optional + 70).unwrap_or(0x80) & FORCE_INTEGRITY, 0);
        let security = optional + 144;
        assert_eq!(&data[security..security + 8], &[0u8; 8]);
        assert_eq!(data.len(), 0x200);
    }

    #[test]
    fn trailing_certificate_is_stripped_after_all_sections() {
        let mut data = fake_pe32_plus();
        let optional = 0x40 + 24;
        data[0x46..0x48].copy_from_slice(&1u16.to_le_bytes());
        let section = optional + 0xf0;
        data[section + 16..section + 20].copy_from_slice(&0x40u32.to_le_bytes());
        data[section + 20..section + 24].copy_from_slice(&0x180u32.to_le_bytes());
        fixup_if_pe(&mut data);
        assert_eq!(data.len(), 0x200);
        assert_ne!(read_u32(&data, optional + 64).unwrap_or(0), 0);
    }

    #[test]
    fn certificate_overlapping_section_data_is_not_stripped() {
        let mut data = fake_pe32_plus();
        let optional = 0x40 + 24;
        data[0x46..0x48].copy_from_slice(&1u16.to_le_bytes());
        let section = optional + 0xf0;
        data[section + 16..section + 20].copy_from_slice(&0x150u32.to_le_bytes());
        data[section + 20..section + 24].copy_from_slice(&0x180u32.to_le_bytes());
        fixup_if_pe(&mut data);
        assert_eq!(data.len(), 0x300);
        let security = optional + 144;
        assert_eq!(&data[security..security + 8], &[0u8; 8]);
    }

    #[test]
    fn non_pe_buffer_is_left_alone() {
        let mut data = b"not a pe file".to_vec();
        let original = data.clone();
        assert!(!is_pe(&data));
        fixup_if_pe(&mut data);
        assert_eq!(data, original);
    }
}
