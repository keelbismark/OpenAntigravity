//! Minimal Go `.gopclntab` reader for semantic binary patching.
//!
//! Supports ELF64, PE32+, and Mach-O (including fat/universal binaries) across
//! Go 1.20 through Go 1.28+ (including zero `pcHeader.textStart` resolved from
//! `runtime.firstmoduledata`, `.go.module`/`__go_module`, and ELF `.rela.dyn`
//! relative relocations).

mod meta;

pub use meta::{executable_ranges, offset_to_va, va_to_offset};

/// CPU architecture of a binary slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X64,
    Arm64,
    Unknown,
}

/// A named Go function and its byte range within the container file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncRange {
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub arch: Arch,
    pub slice: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Section {
    pub(super) name: String,
    pub(super) file_offset: usize,
    pub(super) size: usize,
    pub(super) va: u64,
}

/// Finds every function whose symbol name ends with one of `suffixes`.
pub fn find_functions(data: &[u8], suffixes: &[&str]) -> Vec<FuncRange> {
    let mut found = Vec::new();
    for (base, slice) in slices(data) {
        let sections = parse_sections(slice, base);
        if sections.is_empty() {
            continue;
        }
        let Some(pcln) = meta::find_pclntab(slice, base, &sections) else {
            continue;
        };
        let relative = pcln.file_offset.saturating_sub(base);
        let end = relative.saturating_add(pcln.size).min(slice.len());
        if relative >= slice.len() || end <= relative {
            continue;
        }
        let mut funcs = parse_pclntab(
            data,
            &slice[relative..end],
            pcln.va,
            &sections,
            suffixes,
            |va| map_va(&sections, va),
        );
        let arch = meta::arch_of(slice);
        for func in &mut funcs {
            func.arch = arch;
            func.slice = base;
        }
        found.append(&mut funcs);
    }
    found.sort_by_key(|func| func.start);
    found.dedup_by_key(|func| func.start);
    found
}

pub(super) fn slices(data: &[u8]) -> Vec<(usize, &[u8])> {
    if data.len() >= 8 && data[0..4] == [0xca, 0xfe, 0xba, 0xbe] {
        let count = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
        let mut out = Vec::new();
        for index in 0..count.min(16) {
            let entry = 8 + index * 20;
            let Some(bytes) = data.get(entry..entry + 20) else {
                break;
            };
            let offset = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            let size = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
            if let Some(slice) = data.get(offset..offset.saturating_add(size)) {
                out.push((offset, slice));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    if data.len() >= 8 && data[0..4] == [0xca, 0xfe, 0xba, 0xbf] {
        let count = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
        let mut out = Vec::new();
        for index in 0..count.min(16) {
            let entry = 8 + index * 32;
            let Some(bytes) = data.get(entry..entry + 32) else {
                break;
            };
            let offset = u64::from_be_bytes([
                bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14],
                bytes[15],
            ]) as usize;
            let size = u64::from_be_bytes([
                bytes[16], bytes[17], bytes[18], bytes[19], bytes[20], bytes[21], bytes[22],
                bytes[23],
            ]) as usize;
            if let Some(slice) = data.get(offset..offset.saturating_add(size)) {
                out.push((offset, slice));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    vec![(0, data)]
}

pub(super) fn parse_sections(data: &[u8], base: usize) -> Vec<Section> {
    if data.len() >= 64 && &data[0..4] == b"\x7fELF" {
        parse_elf(data, base)
    } else if data.len() >= 64 && data[0] == b'M' && data[1] == b'Z' {
        parse_pe(data, base)
    } else if data.len() >= 32 && data[0..4] == [0xcf, 0xfa, 0xed, 0xfe] {
        parse_macho(data, base)
    } else {
        Vec::new()
    }
}

pub(super) fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let bytes: [u8; 2] = data.get(offset..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

pub(super) fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = data.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

pub(super) fn read_u64(data: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let bytes: [u8; 8] = data.get(offset..end)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

fn c_string(data: &[u8], offset: usize, max: usize) -> Option<String> {
    let tail = data.get(offset..offset.checked_add(max)?)?;
    let end = memchr::memchr(0, tail)?;
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

fn parse_elf(data: &[u8], base: usize) -> Vec<Section> {
    if data.get(4) != Some(&2) || data.get(5) != Some(&1) {
        return Vec::new();
    }
    let Some(shoff) = read_u64(data, 0x28).and_then(|v| usize::try_from(v).ok()) else {
        return Vec::new();
    };
    let Some(shentsize) = read_u16(data, 0x3a).map(usize::from) else {
        return Vec::new();
    };
    let Some(shnum) = read_u16(data, 0x3c).map(usize::from) else {
        return Vec::new();
    };
    let Some(shstrndx) = read_u16(data, 0x3e).map(usize::from) else {
        return Vec::new();
    };
    if shentsize < 64 || shoff >= data.len() || shstrndx >= shnum {
        return Vec::new();
    }
    let Some(names_header) = shstrndx
        .checked_mul(shentsize)
        .and_then(|delta| shoff.checked_add(delta))
    else {
        return Vec::new();
    };
    let Some(names_offset) = read_u64(data, names_header + 24).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(names_size) = read_u64(data, names_header + 32).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(names) = data.get(names_offset..names_offset.saturating_add(names_size)) else {
        return Vec::new();
    };
    let mut sections = Vec::new();
    for index in 0..shnum {
        let Some(header) = index
            .checked_mul(shentsize)
            .and_then(|delta| shoff.checked_add(delta))
        else {
            break;
        };
        if header.checked_add(64).is_none_or(|end| end > data.len()) {
            break;
        }
        let Some(name_index) = read_u32(data, header).map(|v| v as usize) else {
            continue;
        };
        let name = c_string(names, name_index, 64).unwrap_or_default();
        let Some(va) = read_u64(data, header + 16) else {
            continue;
        };
        let Some(offset) = read_u64(data, header + 24).map(|v| v as usize) else {
            continue;
        };
        let Some(size) = read_u64(data, header + 32).map(|v| v as usize) else {
            continue;
        };
        sections.push(Section {
            name,
            file_offset: base.saturating_add(offset),
            size,
            va,
        });
    }
    sections
}

fn parse_pe(data: &[u8], base: usize) -> Vec<Section> {
    let Some(pe_offset) = read_u32(data, 0x3c).map(|v| v as usize) else {
        return Vec::new();
    };
    if data.get(pe_offset..pe_offset.saturating_add(4)) != Some(b"PE\0\0") {
        return Vec::new();
    }
    let Some(count) = read_u16(data, pe_offset + 6).map(usize::from) else {
        return Vec::new();
    };
    let Some(symbols_offset) = read_u32(data, pe_offset + 12).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(symbols_count) = read_u32(data, pe_offset + 16).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(optional_size) = read_u16(data, pe_offset + 20).map(usize::from) else {
        return Vec::new();
    };
    let optional = pe_offset.saturating_add(24);
    let magic = read_u16(data, optional).unwrap_or(0);
    let image_base = match magic {
        0x10b => read_u32(data, optional + 28).map_or(0, u64::from),
        0x20b => read_u64(data, optional + 24).unwrap_or(0),
        _ => 0,
    };
    let string_table = symbols_offset.saturating_add(symbols_count.saturating_mul(18));
    let mut sections = Vec::new();
    let table = optional.saturating_add(optional_size);
    for index in 0..count {
        let header = table.saturating_add(index.saturating_mul(40));
        if header.checked_add(40).is_none_or(|end| end > data.len()) {
            break;
        }
        let raw_name = &data[header..header + 8];
        let trimmed = raw_name
            .iter()
            .position(|byte| *byte == 0)
            .map_or(raw_name, |end| &raw_name[..end]);
        let mut name = String::from_utf8_lossy(trimmed).into_owned();
        if let Some(rest) = name.strip_prefix('/') {
            if let Ok(offset) = rest.parse::<usize>() {
                if let Some(long) = string_table
                    .checked_add(offset)
                    .and_then(|start| c_string(data, start, 64))
                {
                    name = long;
                }
            }
        }
        let Some(virtual_address) = read_u32(data, header + 12).map(u64::from) else {
            continue;
        };
        let Some(raw_size) = read_u32(data, header + 16).map(|v| v as usize) else {
            continue;
        };
        let Some(raw_offset) = read_u32(data, header + 20).map(|v| v as usize) else {
            continue;
        };
        if raw_size == 0 || raw_offset >= data.len() {
            continue;
        }
        sections.push(Section {
            name,
            file_offset: base.saturating_add(raw_offset),
            size: raw_size.min(data.len() - raw_offset),
            va: image_base.wrapping_add(virtual_address),
        });
    }
    sections
}

fn parse_macho(data: &[u8], base: usize) -> Vec<Section> {
    let Some(ncmds) = read_u32(data, 16).map(|v| v as usize) else {
        return Vec::new();
    };
    let mut cursor = 32usize;
    let mut sections = Vec::new();
    for _ in 0..ncmds {
        let Some(cmd) = read_u32(data, cursor) else {
            break;
        };
        let Some(size) = read_u32(data, cursor + 4).map(|v| v as usize) else {
            break;
        };
        if size < 8 || cursor.checked_add(size).is_none_or(|end| end > data.len()) {
            break;
        }
        if cmd == 0x19 && size >= 72 {
            let Some(nsects) = read_u32(data, cursor + 64).map(|v| v as usize) else {
                cursor += size;
                continue;
            };
            let mut section_cursor = cursor + 72;
            for _ in 0..nsects.min(64) {
                if section_cursor + 80 > cursor + size {
                    break;
                }
                let sect_bytes = &data[section_cursor..section_cursor + 16];
                let end = sect_bytes.iter().position(|byte| *byte == 0).unwrap_or(16);
                let name = String::from_utf8_lossy(&sect_bytes[..end]).into_owned();
                let Some(va) = read_u64(data, section_cursor + 32) else {
                    break;
                };
                let Some(length) = read_u64(data, section_cursor + 40).map(|v| v as usize) else {
                    break;
                };
                let Some(offset) = read_u32(data, section_cursor + 48).map(|v| v as usize) else {
                    break;
                };
                if offset < data.len() {
                    sections.push(Section {
                        name,
                        file_offset: base.saturating_add(offset),
                        size: length.min(data.len() - offset),
                        va,
                    });
                }
                section_cursor += 80;
            }
        }
        cursor += size;
    }
    sections
}

pub(super) fn map_va(sections: &[Section], va: u64) -> Option<usize> {
    for section in sections {
        let Some(end) = section.va.checked_add(section.size as u64) else {
            continue;
        };
        if va >= section.va && va < end {
            return Some(
                section
                    .file_offset
                    .saturating_add((va - section.va) as usize),
            );
        }
    }
    None
}

fn parse_pclntab(
    data: &[u8],
    blob: &[u8],
    pc_header_va: u64,
    sections: &[Section],
    suffixes: &[&str],
    map: impl Fn(u64) -> Option<usize>,
) -> Vec<FuncRange> {
    if blob.len() < 72 {
        return Vec::new();
    }
    let magic = read_u32(blob, 0).unwrap_or(0);
    if magic != 0xffff_fff1 && magic != 0xffff_fff0 {
        return Vec::new();
    }
    let pointer = usize::from(blob.get(7).copied().unwrap_or(0));
    if pointer != 4 && pointer != 8 {
        return Vec::new();
    }
    let word = |offset: usize| -> Option<u64> {
        if pointer == 8 {
            read_u64(blob, offset)
        } else {
            read_u32(blob, offset).map(u64::from)
        }
    };
    let Some(nfunc) = word(8).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(header_text_start) = word(8 + pointer * 2) else {
        return Vec::new();
    };
    let Some(funcname_offset) = word(8 + pointer * 3).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(pcln_offset) = word(8 + pointer * 7).map(|v| v as usize) else {
        return Vec::new();
    };
    if nfunc == 0 || nfunc > 5_000_000 || funcname_offset >= blob.len() || pcln_offset >= blob.len()
    {
        return Vec::new();
    }
    let text_start = if header_text_start != 0 {
        header_text_start
    } else {
        meta::resolve_text_start(
            data,
            sections,
            pc_header_va,
            funcname_offset as u64,
            pcln_offset as u64,
        )
        .or_else(|| meta::text_section_va(sections))
        .unwrap_or(0)
    };
    let entry_size = 8usize;
    if pcln_offset.saturating_add(nfunc.saturating_mul(entry_size)) > blob.len() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for index in 0..nfunc {
        let Some(funcoff) = read_u32(blob, pcln_offset + index * entry_size + 4)
            .and_then(|value| pcln_offset.checked_add(value as usize))
        else {
            continue;
        };
        let Some(end_of_header) = funcoff.checked_add(8) else {
            continue;
        };
        if blob.get(funcoff..end_of_header).is_none() {
            continue;
        }
        let Some(name_off) = read_u32(blob, funcoff + 4).map(|v| v as i32) else {
            continue;
        };
        let Some(name_start) = usize::try_from(name_off)
            .ok()
            .and_then(|off| funcname_offset.checked_add(off))
        else {
            continue;
        };
        let Some(name) = c_string(blob, name_start, 512) else {
            continue;
        };
        if !suffixes.iter().any(|suffix| name.ends_with(suffix)) {
            continue;
        }
        let Some(entry) = read_u32(blob, pcln_offset + index * entry_size).map(u64::from) else {
            continue;
        };
        let Some(start) = map(text_start.wrapping_add(entry)) else {
            continue;
        };
        let end = if index + 1 < nfunc {
            read_u32(blob, pcln_offset + (index + 1) * entry_size)
                .and_then(|next| map(text_start.wrapping_add(u64::from(next))))
                .unwrap_or(start.saturating_add(0x1000))
        } else {
            start.saturating_add(0x1000)
        };
        found.push(FuncRange {
            name,
            start,
            end: end.max(start + 1),
            arch: Arch::Unknown,
            slice: 0,
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pclntab() -> Vec<u8> {
        let mut blob = vec![0u8; 0x400];
        blob[0..4].copy_from_slice(&0xffff_fff1u32.to_le_bytes());
        blob[6] = 1;
        blob[7] = 8;
        let funcname_offset = 0x50usize;
        let pcln_offset = 0x200usize;
        let text_start = 0x1000u64;
        blob[8..16].copy_from_slice(&2u64.to_le_bytes());
        blob[24..32].copy_from_slice(&text_start.to_le_bytes());
        blob[32..40].copy_from_slice(&(funcname_offset as u64).to_le_bytes());
        blob[64..72].copy_from_slice(&(pcln_offset as u64).to_le_bytes());

        let first_name = b"google3/auth/authclient.checkFreeTierEligibility\0";
        let second_name = b"google3/auth/authclient.other\0";
        blob[funcname_offset..funcname_offset + first_name.len()].copy_from_slice(first_name);
        let second_start = funcname_offset + first_name.len();
        blob[second_start..second_start + second_name.len()].copy_from_slice(second_name);

        let func1 = 0x100u32;
        let func2 = 0x120u32;
        blob[pcln_offset + func1 as usize + 4..pcln_offset + func1 as usize + 8]
            .copy_from_slice(&0i32.to_le_bytes());
        blob[pcln_offset + func2 as usize + 4..pcln_offset + func2 as usize + 8]
            .copy_from_slice(&(first_name.len() as i32).to_le_bytes());

        blob[pcln_offset..pcln_offset + 4].copy_from_slice(&0u32.to_le_bytes());
        blob[pcln_offset + 4..pcln_offset + 8].copy_from_slice(&func1.to_le_bytes());
        blob[pcln_offset + 8..pcln_offset + 12].copy_from_slice(&0x40u32.to_le_bytes());
        blob[pcln_offset + 12..pcln_offset + 16].copy_from_slice(&func2.to_le_bytes());
        blob
    }

    fn text_map(va: u64) -> Option<usize> {
        if (0x1000..0x2000).contains(&va) {
            Some(0x4000 + (va - 0x1000) as usize)
        } else {
            None
        }
    }

    #[test]
    fn resolves_function_ranges_and_ignores_corrupt_blobs() {
        let blob = sample_pclntab();
        let funcs = parse_pclntab(
            &blob,
            &blob,
            0,
            &[],
            &["authclient.checkFreeTierEligibility"],
            text_map,
        );
        assert_eq!(funcs.len(), 1);
        assert_eq!(funcs[0].start, 0x4000);
        assert_eq!(funcs[0].end, 0x4040);
        assert!(parse_pclntab(b"bad", b"bad", 0, &[], &["x"], |_| Some(0)).is_empty());
    }

    #[test]
    fn resolves_zero_text_start_from_moduledata_and_relocations() {
        let mut data = sample_pclntab();
        data[24..32].fill(0);
        data.resize(0x900, 0);
        let pc_header_va = 0x5000u64;
        let record = 0x800usize;
        data[record..record + 8].copy_from_slice(&pc_header_va.to_le_bytes());
        data[record + 8..record + 16].copy_from_slice(&(pc_header_va + 0x50).to_le_bytes());
        data[record + 104..record + 112].copy_from_slice(&(pc_header_va + 0x200).to_le_bytes());
        data[record + 176..record + 184].copy_from_slice(&0x1000u64.to_le_bytes());
        data[record + 184..record + 192].copy_from_slice(&0x1010u64.to_le_bytes());
        let sections = vec![Section {
            name: ".data".to_owned(),
            file_offset: record,
            size: 192,
            va: 0x3000,
        }];
        let funcs = parse_pclntab(
            &data,
            &data[..0x400],
            pc_header_va,
            &sections,
            &["authclient.checkFreeTierEligibility"],
            text_map,
        );
        assert_eq!(funcs.len(), 1);
        assert_eq!(funcs[0].start, 0x4000);

        let mut elf = vec![0u8; 0x300];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[0x12..0x14].copy_from_slice(&0xb7u16.to_le_bytes());
        for (delta, value) in [(8usize, 0x48u64), (104, 0x200), (128, 0x200)] {
            elf[0x100 + delta..0x100 + delta + 8].copy_from_slice(&value.to_le_bytes());
        }
        let relocs: [(u64, u64); 6] = [
            (0x5000, 0x6000),
            (0x5008, 0x6048),
            (0x5068, 0x6200),
            (0x5080, 0x6200),
            (0x50b0, 0x7000),
            (0x50b8, 0x7100),
        ];
        for (idx, (slot, addend)) in relocs.iter().enumerate() {
            let off = 0x40 + idx * 24;
            elf[off..off + 8].copy_from_slice(&slot.to_le_bytes());
            elf[off + 8..off + 16].copy_from_slice(&1027u64.to_le_bytes());
            elf[off + 16..off + 24].copy_from_slice(&(*addend as i64).to_le_bytes());
        }
        let rel_sections = vec![
            Section {
                name: ".go.module".to_owned(),
                file_offset: 0x100,
                size: 0x100,
                va: 0x5000,
            },
            Section {
                name: ".rela.dyn".to_owned(),
                file_offset: 0x40,
                size: 24 * 6,
                va: 0x1000,
            },
        ];
        assert_eq!(
            meta::resolve_text_start(&elf, &rel_sections, 0x6000, 0x48, 0x200),
            Some(0x7000)
        );
    }

    #[test]
    fn finds_pclntab_inside_rdata_and_detects_arch() {
        let header = sample_pclntab();
        let mut data = vec![0u8; 0x400];
        data[0x80..0x80 + 72].copy_from_slice(&header[..72]);
        let sections = vec![Section {
            name: ".rdata".to_owned(),
            file_offset: 0x40,
            size: 0x300,
            va: 0x2000,
        }];
        let found = meta::find_pclntab(&data, 0, &sections).expect("pcHeader in .rdata");
        assert_eq!(found.file_offset, 0x80);
        assert_eq!(found.va, 0x2040);

        let mut pe = vec![0u8; 128];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        pe[0x40..0x44].copy_from_slice(b"PE\0\0");
        pe[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
        assert_eq!(meta::arch_of(&pe), Arch::X64);
        pe[0x44..0x46].copy_from_slice(&0xaa64u16.to_le_bytes());
        assert_eq!(meta::arch_of(&pe), Arch::Arm64);
        assert_eq!(meta::arch_of(b"not a binary"), Arch::Unknown);
    }
}
