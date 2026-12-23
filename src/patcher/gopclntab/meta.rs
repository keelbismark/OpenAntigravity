//! Container metadata and Go 1.26+/1.28 `runtime.firstmoduledata` resolution.

use std::collections::BTreeMap;

use super::{map_va, parse_sections, read_u16, read_u32, read_u64, slices, Arch, Section};

const PRIMARY: &[&str] = &[".go.module", ".go_module", "__go_module", ".data", "__data"];
const FALLBACK: &[&str] = &[
    ".noptrdata",
    "__noptrdata",
    ".data.rel.ro",
    "__const",
    ".rdata",
];

pub(super) fn arch_of(data: &[u8]) -> Arch {
    if data.len() >= 64 && data.starts_with(b"\x7fELF") {
        return match read_u16(data, 0x12) {
            Some(0x3e) => Arch::X64,
            Some(0xb7) => Arch::Arm64,
            _ => Arch::Unknown,
        };
    }
    if data.len() >= 64 && data[0] == b'M' && data[1] == b'Z' {
        let Some(pe_offset) = read_u32(data, 0x3c).map(|value| value as usize) else {
            return Arch::Unknown;
        };
        return match read_u16(data, pe_offset.saturating_add(4)) {
            Some(0x8664) => Arch::X64,
            Some(0xaa64) => Arch::Arm64,
            _ => Arch::Unknown,
        };
    }
    if data.len() >= 32 && data[0..4] == [0xcf, 0xfa, 0xed, 0xfe] {
        return match read_u32(data, 4) {
            Some(0x0100_0007) => Arch::X64,
            Some(0x0100_000c) => Arch::Arm64,
            _ => Arch::Unknown,
        };
    }
    Arch::Unknown
}

pub(super) fn find_pclntab(slice: &[u8], base: usize, sections: &[Section]) -> Option<Section> {
    if let Some(section) = sections
        .iter()
        .find(|section| section.name.to_ascii_lowercase().contains("gopclntab"))
    {
        return Some(section.clone());
    }
    let tail_finder = memchr::memmem::Finder::new(&[0xff, 0xff, 0xff, 0x00, 0x00]);
    for section in sections {
        if section.file_offset < base {
            continue;
        }
        let start = section.file_offset - base;
        let end = start.saturating_add(section.size).min(slice.len());
        let Some(area) = slice.get(start..end) else {
            continue;
        };
        for tail_pos in tail_finder.find_iter(area) {
            if tail_pos == 0 {
                continue;
            }
            let position = tail_pos - 1;
            if matches!(area[position], 0xf0 | 0xf1) && is_pc_header(area, position) {
                return Some(Section {
                    name: section.name.clone(),
                    file_offset: base + start + position,
                    size: area.len() - position,
                    va: section.va.wrapping_add(position as u64),
                });
            }
        }
    }
    None
}

fn is_pc_header(area: &[u8], position: usize) -> bool {
    if position.checked_add(72).is_none_or(|end| end > area.len()) {
        return false;
    }
    let Some(magic) = read_u32(area, position) else {
        return false;
    };
    if magic != 0xffff_fff1 && magic != 0xffff_fff0 {
        return false;
    }
    let Some(min_lc) = area.get(position + 6).copied() else {
        return false;
    };
    let Some(pointer) = area.get(position + 7).copied() else {
        return false;
    };
    if !matches!(min_lc, 1 | 2 | 4) || !matches!(pointer, 4 | 8) {
        return false;
    }
    let word = |offset: usize| -> Option<u64> {
        let at = position.checked_add(offset)?;
        if pointer == 8 {
            read_u64(area, at)
        } else {
            read_u32(area, at).map(u64::from)
        }
    };
    let Some(nfunc) = word(8) else {
        return false;
    };
    let Some(funcname) = word(8 + usize::from(pointer) * 3) else {
        return false;
    };
    let Some(pcln) = word(8 + usize::from(pointer) * 7) else {
        return false;
    };
    let remaining = area.len() - position;
    (1..=5_000_000).contains(&nfunc)
        && funcname >= 1
        && pcln >= 1
        && funcname < remaining as u64
        && pcln < remaining as u64
}

pub(super) fn resolve_text_start(
    data: &[u8],
    sections: &[Section],
    pc_header_va: u64,
    funcname_offset: u64,
    pcln_offset: u64,
) -> Option<u64> {
    if pc_header_va == 0 {
        return None;
    }
    for names in [PRIMARY, FALLBACK] {
        for section in sections {
            if !names.contains(&section.name.as_str()) {
                continue;
            }
            if let Some(text) = scan_section(
                data,
                sections,
                section,
                pc_header_va,
                funcname_offset,
                pcln_offset,
            ) {
                return Some(text);
            }
        }
    }
    None
}

fn is_module_section(name: &str) -> bool {
    matches!(name, ".go.module" | ".go_module" | "__go_module")
}

fn module_relocations(data: &[u8], sections: &[Section], section: &Section) -> BTreeMap<u64, u64> {
    let mut map = BTreeMap::new();
    if !data.starts_with(b"\x7fELF") {
        return map;
    }
    let Some(machine) = read_u16(data, 0x12) else {
        return map;
    };
    let relative = match machine {
        0x3e => 8u64,
        0xb7 => 1027u64,
        _ => return map,
    };
    let start_va = section.va;
    let Some(end_va) = start_va.checked_add(section.size as u64) else {
        return map;
    };
    for table in sections {
        if table.name != ".rela.dyn" && table.name != ".rela" {
            continue;
        }
        let mut offset = table.file_offset;
        let end = table.file_offset.saturating_add(table.size).min(data.len());
        while offset.saturating_add(24) <= end {
            let slot = read_u64(data, offset).unwrap_or(0);
            let info = read_u64(data, offset + 8).unwrap_or(0);
            let addend = read_u64(data, offset + 16).unwrap_or(0) as i64;
            if slot >= start_va && slot < end_va && (info & 0xffff_ffff) == relative && addend > 0 {
                map.insert(slot, addend as u64);
            }
            offset = offset.saturating_add(24);
        }
    }
    map
}

fn slot_pointer(data: &[u8], relocs: &BTreeMap<u64, u64>, offset: usize, slot_va: u64) -> u64 {
    if let Some(&relocated) = relocs.get(&slot_va) {
        return relocated;
    }
    read_u64(data, offset).unwrap_or(0)
}

fn scan_section(
    data: &[u8],
    sections: &[Section],
    section: &Section,
    pc_header_va: u64,
    funcname_offset: u64,
    pcln_offset: u64,
) -> Option<u64> {
    let end = section
        .file_offset
        .saturating_add(section.size)
        .min(data.len());
    let funcname = pc_header_va.saturating_add(funcname_offset);
    let pcln = pc_header_va.saturating_add(pcln_offset);
    let relocs = if is_module_section(&section.name) {
        module_relocations(data, sections, section)
    } else {
        BTreeMap::new()
    };
    let mut offset = section.file_offset;
    while offset.saturating_add(192) <= end {
        let slot_va = section
            .va
            .wrapping_add((offset - section.file_offset) as u64);
        if slot_pointer(data, &relocs, offset, slot_va) == pc_header_va {
            let name_ptr = slot_pointer(data, &relocs, offset + 8, slot_va.wrapping_add(8));
            let pcln_ptr = slot_pointer(data, &relocs, offset + 104, slot_va.wrapping_add(104));
            let ftab_ptr = slot_pointer(data, &relocs, offset + 128, slot_va.wrapping_add(128));
            if name_ptr == funcname || pcln_ptr == pcln || ftab_ptr == pcln {
                let text = slot_pointer(data, &relocs, offset + 176, slot_va.wrapping_add(176));
                let etext = slot_pointer(data, &relocs, offset + 184, slot_va.wrapping_add(184));
                if text != 0 && etext > text {
                    return Some(text);
                }
            }
        }
        offset = offset.saturating_add(8);
    }
    None
}

/// Returns file-offset ranges of executable `.text` / `__text` sections.
pub fn executable_ranges(data: &[u8]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    for (base, slice) in slices(data) {
        for section in parse_sections(slice, base) {
            if !matches!(section.name.as_str(), ".text" | "__text") {
                continue;
            }
            let start = section.file_offset;
            let end = start.saturating_add(section.size).min(data.len());
            if start < end {
                ranges.push((start, end));
            }
        }
    }
    ranges
}

/// Maps a file offset inside a mapped section to its virtual address.
pub fn offset_to_va(data: &[u8], offset: usize) -> Option<u64> {
    for (base, slice) in slices(data) {
        for section in parse_sections(slice, base) {
            let end = section.file_offset.saturating_add(section.size);
            if offset >= section.file_offset && offset < end {
                return Some(
                    section
                        .va
                        .wrapping_add((offset - section.file_offset) as u64),
                );
            }
        }
    }
    None
}

/// Maps a virtual address inside a mapped section to its file offset.
pub fn va_to_offset(data: &[u8], va: u64) -> Option<usize> {
    for (base, slice) in slices(data) {
        let sections = parse_sections(slice, base);
        if let Some(offset) = map_va(&sections, va) {
            if offset < data.len() {
                return Some(offset);
            }
        }
    }
    None
}

pub(super) fn text_section_va(sections: &[Section]) -> Option<u64> {
    sections
        .iter()
        .find(|section| matches!(section.name.as_str(), ".text" | "__text"))
        .map(|section| section.va)
        .filter(|va| *va != 0)
}
