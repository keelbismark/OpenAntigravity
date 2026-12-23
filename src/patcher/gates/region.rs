//! Semantic CLI eligibility gate analysis for Go binaries.
//!
//! Resolves `handleAuthResult.func1`, `checkConsumerPlanEligibility`, and
//! `backend.IneligibilityFromResult` through `.gopclntab` and verifies the
//! control flow on x86-64 and ARM64 independently of register allocation.

use crate::patcher::gopclntab::{self, Arch, FuncRange};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub offset: usize,
    pub bytes: Vec<u8>,
    pub label: &'static str,
}

#[derive(Debug, Default)]
pub struct Analysis {
    pub stock: Vec<Finding>,
    pub patched: Vec<usize>,
    pub blocked: bool,
}

enum Outcome {
    Stock(Finding),
    Patched(usize),
    Missing,
    Ambiguous,
}

const INELIGIBLE: &[&str] = &["backend.IneligibilityFromResult"];
const GATE_FUNCTIONS: &[&str] = &[
    "backend.(*ServerBackend).handleAuthResult.func1",
    "backend.(*ServerBackend).checkConsumerPlanEligibility",
];
const CALL_WINDOW: usize = 64;

pub fn analyze(data: &[u8]) -> Analysis {
    let handlers = gopclntab::find_functions(data, GATE_FUNCTIONS);
    let callees = gopclntab::find_functions(data, INELIGIBLE);
    let mut analysis = Analysis::default();
    if handlers.is_empty() {
        return analysis;
    }
    let mut slices: Vec<(usize, Arch)> = Vec::new();
    for func in &handlers {
        let key = (func.slice, func.arch);
        if !slices.contains(&key) {
            slices.push(key);
        }
    }
    for (slice, arch) in slices {
        let group: Vec<&FuncRange> = handlers
            .iter()
            .filter(|func| func.slice == slice && func.arch == arch)
            .collect();
        let Some(callee) = callees
            .iter()
            .find(|func| func.slice == slice && func.arch == arch)
        else {
            continue;
        };
        for func in &group {
            let outcome = match arch {
                Arch::X64 => analyze_x64(data, func, callee.start),
                Arch::Arm64 => analyze_arm64(data, func, callee.start),
                Arch::Unknown => Outcome::Missing,
            };
            match outcome {
                Outcome::Ambiguous => {
                    analysis.blocked = true;
                    return analysis;
                }
                Outcome::Missing => {}
                Outcome::Stock(finding) => analysis.stock.push(finding),
                Outcome::Patched(offset) => analysis.patched.push(offset),
            }
        }
    }
    analysis
}

fn gate_label(func: &FuncRange, arch: Arch) -> &'static str {
    let consumer = func.name.ends_with("checkConsumerPlanEligibility");
    match (arch, consumer) {
        (Arch::X64, false) => "x86_64-region",
        (Arch::X64, true) => "x86_64-consumer-plan",
        (Arch::Arm64, false) => "arm64-region",
        (Arch::Arm64, true) => "arm64-consumer-plan",
        (Arch::Unknown, _) => "region",
    }
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = data.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn add_signed(base: usize, delta: isize) -> Option<usize> {
    let base = isize::try_from(base).ok()?;
    usize::try_from(base.checked_add(delta)?).ok()
}

fn sign_extend(value: u32, bits: u32) -> isize {
    let shift = 32 - bits;
    ((value << shift) as i32 >> shift) as isize
}

fn x64_test_reg(data: &[u8], pos: usize) -> Option<(usize, u8)> {
    let rex = *data.get(pos)?;
    if (rex & 0xF8) != 0x48 || *data.get(pos + 1)? != 0x85 {
        return None;
    }
    let modrm = *data.get(pos + 2)?;
    if (modrm & 0xC0) != 0xC0 {
        return None;
    }
    let reg = ((modrm >> 3) & 7) | ((rex & 4) << 1);
    let rm = (modrm & 7) | ((rex & 1) << 3);
    (reg == rm).then_some((3, reg))
}

fn x64_je(data: &[u8], pos: usize) -> Option<(usize, usize)> {
    if data.get(pos..pos.checked_add(2)?)? != [0x0F, 0x84] {
        return None;
    }
    let rel = u32_at(data, pos + 2)? as i32 as isize;
    Some((6, add_signed(pos + 6, rel)?))
}

fn x64_jne(data: &[u8], pos: usize) -> Option<(usize, usize)> {
    if data.get(pos..pos.checked_add(2)?)? != [0x0F, 0x85] {
        return None;
    }
    let rel = u32_at(data, pos + 2)? as i32 as isize;
    Some((6, add_signed(pos + 6, rel)?))
}

fn x64_cmp_flag(data: &[u8], pos: usize) -> Option<(usize, u8)> {
    let mut at = pos;
    let mut extension = 0u8;
    if data.get(at) == Some(&0x41) {
        extension = 8;
        at += 1;
    }
    if data.get(at) != Some(&0x80) {
        return None;
    }
    let modrm = *data.get(at + 1)?;
    if (modrm & 0xF8) != 0x78 {
        return None;
    }
    let rm = modrm & 7;
    if rm == 4 {
        return None;
    }
    if data.get(at + 2) != Some(&0x08) || data.get(at + 3) != Some(&0x00) {
        return None;
    }
    Some((at + 4 - pos, rm | extension))
}

fn x64_calls_callee(data: &[u8], pos: usize, limit: usize, callee_va: u64) -> bool {
    let end = pos.saturating_add(limit).min(data.len().saturating_sub(4));
    let mut at = pos;
    while at < end {
        if data.get(at) == Some(&0xE8) {
            if let (Some(at_va), Some(rel)) = (
                gopclntab::offset_to_va(data, at),
                u32_at(data, at + 1).map(|v| i64::from(v as i32)),
            ) {
                let target_va = at_va.wrapping_add(5).wrapping_add(rel as u64);
                if target_va == callee_va {
                    return true;
                }
            }
        }
        at += 1;
    }
    false
}

fn analyze_x64(data: &[u8], func: &FuncRange, callee_offset: usize) -> Outcome {
    let start = func.start;
    let end = func.end.min(data.len());
    if start >= end {
        return Outcome::Missing;
    }
    let callee_va = gopclntab::offset_to_va(data, callee_offset).unwrap_or(callee_offset as u64);
    let mut hits: Vec<Outcome> = Vec::new();
    let mut pos = start;
    while pos + 3 <= end {
        let Some((test_len, reg)) = x64_test_reg(data, pos) else {
            pos += 1;
            continue;
        };
        let je_pos = pos + test_len;
        let Some((_, eligible)) = x64_je(data, je_pos) else {
            pos += 1;
            continue;
        };
        let flag_pos = je_pos + 6;
        if flag_pos >= end {
            pos += 1;
            continue;
        }
        if let Some((cmp_len, cmp_reg)) = x64_cmp_flag(data, flag_pos) {
            if cmp_reg != reg {
                pos += 1;
                continue;
            }
            let jne_pos = flag_pos + cmp_len;
            if let Some((_, other)) = x64_jne(data, jne_pos) {
                let calls = if gopclntab::offset_to_va(data, jne_pos + 6).is_some() {
                    x64_calls_callee(data, jne_pos + 6, CALL_WINDOW, callee_va)
                } else {
                    x64_calls_callee_raw(data, jne_pos + 6, CALL_WINDOW, callee_offset)
                };
                if other == eligible && calls {
                    hits.push(Outcome::Stock(Finding {
                        offset: flag_pos,
                        bytes: vec![0x90; cmp_len],
                        label: gate_label(func, Arch::X64),
                    }));
                }
            }
            pos += 1;
            continue;
        }
        let nop_len = if data.get(flag_pos..flag_pos + 4) == Some(&[0x90, 0x90, 0x90, 0x90])
            && data.get(flag_pos + 4..flag_pos + 6) == Some(&[0x0F, 0x85])
        {
            4
        } else if data.get(flag_pos..flag_pos + 5) == Some(&[0x90, 0x90, 0x90, 0x90, 0x90])
            && data.get(flag_pos + 5..flag_pos + 7) == Some(&[0x0F, 0x85])
        {
            5
        } else {
            0
        };
        if nop_len > 0 {
            let jne_pos = flag_pos + nop_len;
            if let Some((_, other)) = x64_jne(data, jne_pos) {
                let calls = if gopclntab::offset_to_va(data, jne_pos + 6).is_some() {
                    x64_calls_callee(data, jne_pos + 6, CALL_WINDOW, callee_va)
                } else {
                    x64_calls_callee_raw(data, jne_pos + 6, CALL_WINDOW, callee_offset)
                };
                if other == eligible && calls {
                    hits.push(Outcome::Patched(flag_pos));
                }
            }
        }
        pos += 1;
    }
    finish(hits)
}

fn x64_calls_callee_raw(data: &[u8], pos: usize, limit: usize, callee: usize) -> bool {
    let end = pos.saturating_add(limit).min(data.len().saturating_sub(4));
    let mut at = pos;
    while at < end {
        if data.get(at) == Some(&0xE8) {
            if let Some(rel) = u32_at(data, at + 1).map(|v| v as i32 as isize) {
                if add_signed(at + 5, rel) == Some(callee) {
                    return true;
                }
            }
        }
        at += 1;
    }
    false
}

fn arm64_cbz(word: u32, pos: usize) -> Option<(usize, u8)> {
    if (word & 0xFF00_0000) != 0xB400_0000 {
        return None;
    }
    let imm = sign_extend((word >> 5) & 0x7_ffff, 19);
    Some((add_signed(pos, imm * 4)?, (word & 0x1f) as u8))
}

fn arm64_ldrb_flag(word: u32) -> Option<(u8, u8)> {
    if (word & 0xFFFF_FC00) != 0x3940_2000 {
        return None;
    }
    Some(((word & 0x1f) as u8, ((word >> 5) & 0x1f) as u8))
}

fn arm64_tbnz_bit0(word: u32, pos: usize) -> Option<(usize, u8)> {
    if (word & 0xFF00_0000) != 0x3700_0000 {
        return None;
    }
    let bit = ((word >> 19) & 0x1f) | (((word >> 31) & 1) << 5);
    if bit != 0 {
        return None;
    }
    let imm = sign_extend((word >> 5) & 0x3fff, 14);
    Some((add_signed(pos, imm * 4)?, (word & 0x1f) as u8))
}

fn arm64_mov_flag_one(word: u32) -> Option<u8> {
    if (word & 0xFFFF_FFE0) != 0x5280_0020 {
        return None;
    }
    let reg = (word & 0x1f) as u8;
    (reg != 31).then_some(reg)
}

fn arm64_calls_callee(data: &[u8], pos: usize, callee_offset: usize) -> bool {
    let end = pos.saturating_add(CALL_WINDOW).min(data.len());
    let callee_va = gopclntab::offset_to_va(data, callee_offset);
    let mut at = pos;
    while at.saturating_add(4) <= end {
        if let Some(word) = u32_at(data, at) {
            if (word & 0xFC00_0000) == 0x9400_0000 {
                let imm = sign_extend(word & 0x03ff_ffff, 26);
                let matched = match (gopclntab::offset_to_va(data, at), callee_va) {
                    (Some(at_va), Some(target_va)) => {
                        at_va.wrapping_add((imm * 4) as i64 as u64) == target_va
                    }
                    _ => add_signed(at, imm * 4) == Some(callee_offset),
                };
                if matched {
                    return true;
                }
            }
        }
        at = at.saturating_add(4);
    }
    false
}

fn analyze_arm64(data: &[u8], func: &FuncRange, callee: usize) -> Outcome {
    let start = func.start;
    let end = func.end.min(data.len());
    if start + 8 > end {
        return Outcome::Missing;
    }
    let mut hits: Vec<Outcome> = Vec::new();
    let mut pos = start + 4;
    while pos + 8 <= end {
        let Some(word) = u32_at(data, pos) else {
            break;
        };
        if let Some((flag_reg, base_reg)) = arm64_ldrb_flag(word) {
            let Some((eligible, cbz_reg)) =
                u32_at(data, pos - 4).and_then(|prev| arm64_cbz(prev, pos - 4))
            else {
                pos += 4;
                continue;
            };
            let Some((tbnz_target, tbnz_reg)) =
                u32_at(data, pos + 4).and_then(|next| arm64_tbnz_bit0(next, pos + 4))
            else {
                pos += 4;
                continue;
            };
            if cbz_reg == base_reg
                && tbnz_reg == flag_reg
                && tbnz_target == eligible
                && arm64_calls_callee(data, pos + 8, callee)
            {
                let patched = 0x5280_0020 | u32::from(flag_reg);
                hits.push(Outcome::Stock(Finding {
                    offset: pos,
                    bytes: patched.to_le_bytes().to_vec(),
                    label: gate_label(func, Arch::Arm64),
                }));
            }
            pos += 4;
            continue;
        }
        if let Some(flag_reg) = arm64_mov_flag_one(word) {
            let Some((eligible, _)) =
                u32_at(data, pos - 4).and_then(|prev| arm64_cbz(prev, pos - 4))
            else {
                pos += 4;
                continue;
            };
            let Some((tbnz_target, tbnz_reg)) =
                u32_at(data, pos + 4).and_then(|next| arm64_tbnz_bit0(next, pos + 4))
            else {
                pos += 4;
                continue;
            };
            if tbnz_reg == flag_reg
                && tbnz_target == eligible
                && arm64_calls_callee(data, pos + 8, callee)
            {
                hits.push(Outcome::Patched(pos));
            }
        }
        pos += 4;
    }
    finish(hits)
}

fn finish(mut hits: Vec<Outcome>) -> Outcome {
    match hits.len() {
        0 => Outcome::Missing,
        1 => hits.remove(0),
        _ => Outcome::Ambiguous,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x64_semantic_gate_detects_stock_and_patched() {
        let mut buf = vec![0u8; 0x100];
        let callee = 0x80usize;
        // test rbx, rbx
        buf[0x10..0x13].copy_from_slice(&[0x48, 0x85, 0xDB]);
        // je +0x30 (target = 0x19 + 0x30 = 0x49)
        buf[0x13..0x19].copy_from_slice(&[0x0F, 0x84, 0x30, 0x00, 0x00, 0x00]);
        // cmp byte ptr [rbx+8], 0
        buf[0x19..0x1D].copy_from_slice(&[0x80, 0x7B, 0x08, 0x00]);
        // jne +0x26 (target = 0x23 + 0x26 = 0x49)
        buf[0x1D..0x23].copy_from_slice(&[0x0F, 0x85, 0x26, 0x00, 0x00, 0x00]);
        // call callee (0x28 + rel = 0x80 => rel = 0x58)
        buf[0x23..0x28].copy_from_slice(&[0xE8, 0x58, 0x00, 0x00, 0x00]);

        let func = FuncRange {
            name: "backend.(*ServerBackend).checkConsumerPlanEligibility".to_owned(),
            start: 0x10,
            end: 0x60,
            arch: Arch::X64,
            slice: 0,
        };
        let Outcome::Stock(finding) = analyze_x64(&buf, &func, callee) else {
            panic!("expected stock finding");
        };
        assert_eq!(finding.offset, 0x19);
        assert_eq!(finding.bytes, vec![0x90; 4]);
        assert_eq!(finding.label, "x86_64-consumer-plan");

        buf[finding.offset..finding.offset + finding.bytes.len()].copy_from_slice(&finding.bytes);
        assert!(matches!(analyze_x64(&buf, &func, callee), Outcome::Patched(0x19)));
    }

    #[test]
    fn arm64_semantic_gate_detects_stock_and_patched() {
        let mut buf = vec![0u8; 0x100];
        let callee = 0x80usize;
        // cbz x0, +0x10 (0x10 -> 0x20)
        buf[0x10..0x14].copy_from_slice(&0xB400_0080u32.to_le_bytes());
        // ldrb w2, [x0, #8]
        buf[0x14..0x18].copy_from_slice(&0x3940_2002u32.to_le_bytes());
        // tbnz w2, #0, +0x08 (0x18 -> 0x20)
        buf[0x18..0x1C].copy_from_slice(&0x3700_0042u32.to_le_bytes());
        // bl 0x80 (0x1C + 25*4 = 0x80)
        buf[0x1C..0x20].copy_from_slice(&0x9400_0019u32.to_le_bytes());

        let func = FuncRange {
            name: "backend.(*ServerBackend).handleAuthResult.func1".to_owned(),
            start: 0x10,
            end: 0x60,
            arch: Arch::Arm64,
            slice: 0,
        };
        let Outcome::Stock(finding) = analyze_arm64(&buf, &func, callee) else {
            panic!("expected stock arm64 finding");
        };
        assert_eq!(finding.offset, 0x14);
        assert_eq!(finding.bytes, 0x5280_0022u32.to_le_bytes());
        assert_eq!(finding.label, "arm64-region");

        buf[finding.offset..finding.offset + 4].copy_from_slice(&finding.bytes);
        assert!(matches!(analyze_arm64(&buf, &func, callee), Outcome::Patched(0x14)));
    }
}
