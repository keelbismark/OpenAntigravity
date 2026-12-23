//! ARM64 scanner for inlined CLI `env.IsOnOrDefault("AGY_UNIFIED_LOGIN", true)` sites.

use crate::patcher::gopclntab::{self, FuncRange};

use super::{inside, Match, State};

const ARM64_MOV_X2_XZR: u32 = 0xAA1F_03E2;
const ARM64_MOV_W0_0: u32 = 0x5280_0000;
const ARM64_CLI_DEFAULT_TRUE: [u32; 4] = [0xB240_03E2, 0x3200_03E2, 0xD280_0022, 0x5280_0022];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SiteKind {
    Call,
    Ret0,
}

pub(super) fn analyze(
    data: &[u8],
    env: &FuncRange,
    literal_vas: &[u64],
    unified_bounds: Option<(usize, usize)>,
) -> Result<Vec<Match>, String> {
    let Some(env_va) = gopclntab::offset_to_va(data, env.start) else {
        return Err("не удалось отобразить адрес env.IsOnOrDefault".to_owned());
    };
    let needles = [
        (0xD280_0001u32 | (17 << 5)).to_le_bytes(),
        (0x5280_0001u32 | (17 << 5)).to_le_bytes(),
    ];
    let mut matches = Vec::new();
    let mut seen_sites = Vec::new();
    for (start, end) in gopclntab::executable_ranges(data) {
        let mut candidates = Vec::new();
        for needle in needles {
            for relative in memchr::memmem::find_iter(&data[start..end], &needle) {
                let idx = start + relative;
                if (idx - start) % 4 == 0 {
                    candidates.push(idx);
                }
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        for idx in candidates {
            if inside(unified_bounds, idx) {
                continue;
            }
            let Some((kind, site_end)) = site_start(data, idx, end, env_va) else {
                continue;
            };
            if seen_sites.contains(&site_end) {
                continue;
            }
            let block_start = block_start(data, idx, start);
            if !literal_loaded(data, block_start, site_end, literal_vas) {
                continue;
            }
            let (def_pos, def_ins, read_after) = default_load(data, site_end, start);
            match (kind, def_pos, def_ins) {
                (SiteKind::Call, Some(def_pos), Some(def_ins))
                    if ARM64_CLI_DEFAULT_TRUE.contains(&def_ins) =>
                {
                    seen_sites.push(site_end);
                    if read_after {
                        matches.push(Match {
                            state: State::Stock,
                            offset: site_end,
                            bytes: ARM64_MOV_W0_0.to_le_bytes().to_vec(),
                            label: "arm64-cli-unified-env-call",
                        });
                    } else {
                        matches.push(Match {
                            state: State::Stock,
                            offset: def_pos,
                            bytes: ARM64_MOV_X2_XZR.to_le_bytes().to_vec(),
                            label: "arm64-cli-unified-env",
                        });
                    }
                }
                (SiteKind::Call, Some(def_pos), Some(def_ins))
                    if def_ins == ARM64_MOV_X2_XZR && !read_after =>
                {
                    seen_sites.push(site_end);
                    matches.push(Match {
                        state: State::Patched,
                        offset: def_pos,
                        bytes: Vec::new(),
                        label: "arm64-cli-unified-env",
                    });
                }
                (SiteKind::Call, _, _) => {
                    return Err(
                        "несоответствие кодирования defaultVal в CLI AGY_UNIFIED_LOGIN (arm64)"
                            .to_owned(),
                    );
                }
                (SiteKind::Ret0, Some(_), Some(def_ins))
                    if ARM64_CLI_DEFAULT_TRUE.contains(&def_ins) && read_after =>
                {
                    seen_sites.push(site_end);
                    matches.push(Match {
                        state: State::Patched,
                        offset: site_end,
                        bytes: Vec::new(),
                        label: "arm64-cli-unified-env-call",
                    });
                }
                (SiteKind::Ret0, _, _) => {}
            }
        }
    }
    Ok(matches)
}

fn u32_at(data: &[u8], pos: usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    let bytes: [u8; 4] = data.get(pos..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn sign_extend(value: u32, bits: u32) -> i64 {
    let shift = 32 - bits;
    i64::from((value << shift) as i32) >> shift
}

fn control_flow(ins: u32) -> bool {
    (ins & 0x7C00_0000) == 0x1400_0000
        || (ins & 0xFF00_0010) == 0x5400_0000
        || matches!(ins & 0x7E00_0000, 0x3400_0000 | 0x3600_0000)
        || (ins & 0xFE1F_0000) == 0xD61F_0000
}

fn r2_effect(ins: u32) -> (bool, bool) {
    if ins == 0xD503_201F {
        return (false, false);
    }
    if (ins & 0x1F00_0000) == 0x1000_0000 {
        return (false, (ins & 31) == 2);
    }
    if (ins & 0x1F80_0000) == 0x1280_0000 {
        let is_movk = (ins & 0x6000_0000) == 0x6000_0000;
        return (is_movk && (ins & 31) == 2, (ins & 31) == 2);
    }
    if (ins & 0x1F00_0000) == 0x1100_0000 || (ins & 0x1F80_0000) == 0x1200_0000 {
        return (((ins >> 5) & 31) == 2, (ins & 31) == 2);
    }
    if matches!(ins & 0x3B00_0000, 0x3800_0000 | 0x3900_0000) {
        let is_store = (ins & 0x00C0_0000) == 0;
        let wb = (ins & 0x0100_0000) == 0 && matches!((ins >> 10) & 3, 1 | 3);
        let rt = ins & 31;
        let rn = (ins >> 5) & 31;
        if is_store {
            return (rt == 2 || rn == 2, wb && rn == 2);
        }
        return (rn == 2, rt == 2 || (wb && rn == 2));
    }
    if (ins & 0x3A00_0000) == 0x2800_0000 {
        let is_load = (ins & 0x0040_0000) != 0;
        let wb = matches!((ins >> 23) & 3, 1 | 3);
        let rt = ins & 31;
        let rt2 = (ins >> 10) & 31;
        let rn = (ins >> 5) & 31;
        if is_load {
            return (rn == 2, rt == 2 || rt2 == 2 || (wb && rn == 2));
        }
        return (rt == 2 || rt2 == 2 || rn == 2, wb && rn == 2);
    }
    (
        ((ins >> 5) & 31) == 2 || ((ins >> 16) & 31) == 2,
        (ins & 31) == 2,
    )
}

fn adrp_page(ins: u32, va: u64) -> Option<u64> {
    if (ins & 0x9F00_0000) != 0x9000_0000 {
        return None;
    }
    let imm = (((ins >> 5) & 0x7FFFF) << 2) | ((ins >> 29) & 3);
    let signed = sign_extend(imm, 21) as u64;
    Some((va & !0xFFF).wrapping_add(signed << 12))
}

fn literal_loaded(data: &[u8], start: usize, end: usize, literal_vas: &[u64]) -> bool {
    let mut pages = [0u64; 32];
    let mut known = [false; 32];
    let mut pos = start;
    while pos < end {
        let Some(ins) = u32_at(data, pos) else {
            break;
        };
        let rd = (ins & 31) as usize;
        if (ins & 0x9F00_0000) == 0x9000_0000 {
            if let Some(va) = gopclntab::offset_to_va(data, pos) {
                if let Some(page) = adrp_page(ins, va) {
                    pages[rd] = page;
                    known[rd] = true;
                }
            }
        } else if (ins & 0xFFC0_001F) == 0x9100_0000 {
            let rn = ((ins >> 5) & 31) as usize;
            let destination = pages[rn].wrapping_add(u64::from((ins >> 10) & 0xFFF));
            if known[rn] && literal_vas.contains(&destination) {
                return true;
            }
        }
        pos += 4;
    }
    false
}

fn call_target(data: &[u8], ins: u32, pos: usize, env_va: u64) -> bool {
    if (ins & 0xFC00_0000) != 0x9400_0000 {
        return false;
    }
    let Some(pos_va) = gopclntab::offset_to_va(data, pos) else {
        return false;
    };
    let relative = sign_extend(ins & 0x03FF_FFFF, 26) * 4;
    pos_va.wrapping_add(relative as u64) == env_va
}

fn site_start(data: &[u8], idx: usize, end: usize, env_va: u64) -> Option<(SiteKind, usize)> {
    let mut ret0s = Vec::new();
    let limit = end.saturating_sub(3).min(idx.saturating_add(28));
    let mut pos = idx + 4;
    while pos < limit {
        let ins = u32_at(data, pos)?;
        if call_target(data, ins, pos, env_va) {
            return Some((SiteKind::Call, pos));
        }
        if ins == ARM64_MOV_W0_0 {
            ret0s.push(pos);
        }
        if control_flow(ins) {
            break;
        }
        pos += 4;
    }
    if ret0s.len() == 1 {
        Some((SiteKind::Ret0, ret0s[0]))
    } else {
        None
    }
}

fn block_start(data: &[u8], idx: usize, start: usize) -> usize {
    let limit = start.max(idx.saturating_sub(24));
    let mut block_start = idx;
    let mut cursor = idx;
    while cursor >= limit.saturating_add(4) {
        cursor -= 4;
        if u32_at(data, cursor).is_some_and(control_flow) {
            break;
        }
        block_start = cursor;
    }
    block_start
}

fn default_load(data: &[u8], end_pos: usize, start: usize) -> (Option<usize>, Option<u32>, bool) {
    let limit = start.max(end_pos.saturating_sub(96));
    let mut cursor = end_pos;
    let mut read_after = false;
    while cursor >= limit.saturating_add(4) {
        cursor -= 4;
        let Some(ins) = u32_at(data, cursor) else {
            break;
        };
        if control_flow(ins) {
            break;
        }
        let (reads, writes) = r2_effect(ins);
        if writes {
            return (Some(cursor), Some(ins), read_after);
        }
        if reads {
            read_after = true;
        }
    }
    (None, None, read_after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm64_helpers_decode_adrp_r2_effects_and_default_load() {
        // adrp x0, +0x1000 from 0x401020 => 0x402000
        assert_eq!(adrp_page(0xB000_0000, 0x401020), Some(0x402000));
        assert_eq!(adrp_page(0xD503_201F, 0x401020), None);
        assert_eq!(r2_effect(0xD503_201F), (false, false)); // nop
        assert_eq!(r2_effect(0xD280_0022), (false, true)); // mov x2, #1
        assert!(control_flow(0x1400_0001)); // b +4
        assert!(!control_flow(0xD503_201F));

        let mut buf = vec![0u8; 16];
        buf[4..8].copy_from_slice(&0xD280_0022u32.to_le_bytes()); // mov x2, #1
        buf[8..12].copy_from_slice(&0xD503_201Fu32.to_le_bytes()); // nop
        let (pos, ins, read_after) = default_load(&buf, 12, 0);
        assert_eq!((pos, ins, read_after), (Some(4), Some(0xD280_0022), false));
    }
}
