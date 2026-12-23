//! x86-64 control-flow analysis for free-tier and selected-tier gates.

use crate::patcher::gopclntab::FuncRange;

use super::Outcome;

const FREE_TIE: &[u8] = b"free-tie";
const LABEL_FREE: &str = "x86_64-free-tier";
const LABEL_SELECTED: &str = "x86_64-selected-tier";

fn byte(buf: &[u8], offset: usize) -> Option<u8> {
    buf.get(offset).copied()
}

fn u32_at(buf: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = buf.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn add_signed(base: usize, delta: isize) -> Option<usize> {
    let base = isize::try_from(base).ok()?;
    usize::try_from(base.checked_add(delta)?).ok()
}

fn rel32(buf: &[u8], offset: usize) -> Option<isize> {
    u32_at(buf, offset).map(|value| value as i32 as isize)
}

struct Branch {
    length: usize,
    patched: bool,
    target: usize,
    bytes: Vec<u8>,
}

fn decode_jne_or_jmp(buf: &[u8], off: usize, fn_end: usize) -> Option<Branch> {
    if off.checked_add(2)? > fn_end {
        return None;
    }
    let first = byte(buf, off)?;
    let second = byte(buf, off + 1)?;
    if first == 0x0f && second == 0x85 && off + 6 <= fn_end {
        let delta = rel32(buf, off + 2)?;
        let mut bytes = vec![0x90, 0xe9];
        bytes.extend_from_slice(buf.get(off + 2..off + 6)?);
        return Some(Branch {
            length: 6,
            patched: false,
            target: add_signed(off + 6, delta)?,
            bytes,
        });
    }
    if first == 0x90 && second == 0xe9 && off + 6 <= fn_end {
        let delta = rel32(buf, off + 2)?;
        return Some(Branch {
            length: 6,
            patched: true,
            target: add_signed(off + 6, delta)?,
            bytes: buf.get(off..off + 6)?.to_vec(),
        });
    }
    if first == 0xe9 && off + 6 <= fn_end && byte(buf, off + 5) == Some(0x90) {
        let delta = rel32(buf, off + 1)?;
        return Some(Branch {
            length: 6,
            patched: true,
            target: add_signed(off + 5, delta)?,
            bytes: buf.get(off..off + 6)?.to_vec(),
        });
    }
    if first == 0x75 {
        let delta = isize::from(second as i8);
        return Some(Branch {
            length: 2,
            patched: false,
            target: add_signed(off + 2, delta)?,
            bytes: vec![0xeb, second],
        });
    }
    if first == 0xeb {
        let delta = isize::from(second as i8);
        return Some(Branch {
            length: 2,
            patched: true,
            target: add_signed(off + 2, delta)?,
            bytes: buf.get(off..off + 2)?.to_vec(),
        });
    }
    None
}

fn modrm_len(buf: &[u8], off: usize, end: usize) -> Option<usize> {
    if off >= end {
        return None;
    }
    let modrm = byte(buf, off)?;
    let mode = (modrm >> 6) & 3;
    let rm = modrm & 7;
    if mode == 3 {
        return Some(1);
    }
    let mut length = 1usize;
    let mut base = rm;
    if rm == 4 {
        if off + 1 >= end {
            return None;
        }
        base = byte(buf, off + 1)? & 7;
        length += 1;
    }
    match mode {
        0 => {
            if base == 5 {
                length += 4;
            }
        }
        1 => length += 1,
        2 => length += 4,
        _ => {}
    }
    if off + length > end {
        return None;
    }
    Some(length)
}

fn is_early_return_nil(buf: &[u8], pos: usize, fn_end: usize) -> bool {
    if pos >= fn_end {
        return false;
    }
    let mut cur = pos;
    let mut has_zero_eax = false;
    let mut jumps = 0usize;
    for _ in 0..16 {
        if cur >= fn_end {
            break;
        }
        let mut ptr = cur;
        if byte(buf, ptr) == Some(0x66) && ptr + 1 < fn_end {
            ptr += 1;
        }
        let mut rex = 0u8;
        if let Some(prefix) = byte(buf, ptr) {
            if (0x40..=0x4f).contains(&prefix) {
                rex = prefix;
                ptr += 1;
                if ptr >= fn_end {
                    return false;
                }
            }
        }
        let Some(op) = byte(buf, ptr) else {
            return false;
        };
        if op == 0xc3 && rex == 0 {
            return has_zero_eax;
        }
        if op == 0x90 || op == 0xc9 || (0x58..=0x5f).contains(&op) {
            cur = ptr + 1;
            continue;
        }
        if op == 0x0f && byte(buf, ptr + 1) == Some(0x1f) {
            let Some(length) = modrm_len(buf, ptr + 2, fn_end) else {
                return false;
            };
            cur = ptr + 2 + length;
            continue;
        }
        if op == 0xe8 {
            return false;
        }
        if op == 0xeb && rex == 0 && ptr + 2 <= fn_end && jumps < 2 {
            let Some(delta) = byte(buf, ptr + 1).map(|v| isize::from(v as i8)) else {
                return false;
            };
            let Some(target) = add_signed(ptr + 2, delta) else {
                return false;
            };
            if target >= fn_end {
                return false;
            }
            jumps += 1;
            cur = target;
            continue;
        }
        if op == 0xe9 && rex == 0 && ptr + 5 <= fn_end && jumps < 2 {
            let Some(delta) = rel32(buf, ptr + 1) else {
                return false;
            };
            let Some(target) = add_signed(ptr + 5, delta) else {
                return false;
            };
            if target >= fn_end {
                return false;
            }
            jumps += 1;
            cur = target;
            continue;
        }
        if (op == 0x31 || op == 0x33) && ptr + 1 < fn_end {
            let Some(modrm) = byte(buf, ptr + 1) else {
                return false;
            };
            let Some(length) = modrm_len(buf, ptr + 1, fn_end) else {
                return false;
            };
            if ((modrm >> 6) & 3) == 3 {
                let mut reg = (modrm >> 3) & 7;
                if rex & 4 != 0 {
                    reg |= 8;
                }
                let mut rm = modrm & 7;
                if rex & 1 != 0 {
                    rm |= 8;
                }
                if reg == 0 && rm == 0 {
                    has_zero_eax = true;
                }
            }
            cur = ptr + 1 + length;
            continue;
        }
        if (0xb8..=0xbf).contains(&op) {
            let immediate = if rex & 8 != 0 { 8 } else { 4 };
            if ptr + 1 + immediate > fn_end {
                return false;
            }
            let Some(imm) = buf.get(ptr + 1..ptr + 1 + immediate) else {
                return false;
            };
            let mut reg = op - 0xb8;
            if rex & 1 != 0 {
                reg |= 8;
            }
            if reg == 0 {
                has_zero_eax = imm.iter().all(|v| *v == 0);
            }
            cur = ptr + 1 + immediate;
            continue;
        }
        if op == 0xc7 && byte(buf, ptr + 1).is_some_and(|m| (m & 0x38) == 0) {
            let Some(modrm) = byte(buf, ptr + 1) else {
                return false;
            };
            let Some(length) = modrm_len(buf, ptr + 1, fn_end) else {
                return false;
            };
            if ptr + 1 + length + 4 > fn_end {
                return false;
            }
            let mut rm = modrm & 7;
            if rex & 1 != 0 {
                rm |= 8;
            }
            if ((modrm >> 6) & 3) == 3 && rm == 0 {
                has_zero_eax = u32_at(buf, ptr + 1 + length) == Some(0);
            }
            cur = ptr + 1 + length + 4;
            continue;
        }
        if op == 0x83 {
            let Some(length) = modrm_len(buf, ptr + 1, fn_end) else {
                return false;
            };
            if ptr + 1 + length + 1 > fn_end {
                return false;
            }
            cur = ptr + 1 + length + 1;
            continue;
        }
        if op == 0x81 {
            let Some(length) = modrm_len(buf, ptr + 1, fn_end) else {
                return false;
            };
            if ptr + 1 + length + 4 > fn_end {
                return false;
            }
            cur = ptr + 1 + length + 4;
            continue;
        }
        if op == 0x89 || op == 0x8b || op == 0x8d {
            let Some(length) = modrm_len(buf, ptr + 1, fn_end) else {
                return false;
            };
            cur = ptr + 1 + length;
            continue;
        }
        return false;
    }
    false
}

fn skip_nops(buf: &[u8], off: usize, limit: usize) -> usize {
    let mut cur = off;
    while cur < limit {
        if byte(buf, cur) == Some(0x90) {
            cur += 1;
            continue;
        }
        if byte(buf, cur) == Some(0x66) && byte(buf, cur + 1) == Some(0x90) {
            cur += 2;
            continue;
        }
        let mut ptr = cur;
        if byte(buf, ptr) == Some(0x66) && ptr + 1 < limit {
            ptr += 1;
        }
        if byte(buf, ptr) == Some(0x0f) && byte(buf, ptr + 1) == Some(0x1f) {
            if let Some(length) = modrm_len(buf, ptr + 2, limit) {
                if length > 0 {
                    cur = ptr + 2 + length;
                    continue;
                }
            }
        }
        break;
    }
    cur
}

fn mismatch_trampoline_end(
    buf: &[u8],
    start: usize,
    expected_loop_top: usize,
    fn_end: usize,
) -> Option<usize> {
    let limit = start.saturating_add(0x20).min(fn_end);
    let mut cur = start;
    for _ in 0..8 {
        if cur < start || cur >= limit {
            break;
        }
        let mut ptr = cur;
        if byte(buf, ptr) == Some(0x66) && ptr + 1 < limit {
            ptr += 1;
        }
        let mut rex = 0u8;
        if let Some(prefix) = byte(buf, ptr) {
            if (0x40..=0x4f).contains(&prefix) {
                rex = prefix;
                ptr += 1;
                if ptr >= limit {
                    return None;
                }
            }
        }
        let op = byte(buf, ptr)?;
        if op == 0x90 {
            cur = ptr + 1;
            continue;
        }
        if op == 0x0f && byte(buf, ptr + 1) == Some(0x1f) {
            let length = modrm_len(buf, ptr + 2, limit)?;
            cur = ptr + 2 + length;
            continue;
        }
        if op == 0xeb && rex == 0 && ptr + 2 <= fn_end {
            let dst = add_signed(ptr + 2, isize::from(byte(buf, ptr + 1)? as i8))?;
            return (dst == expected_loop_top).then_some(ptr + 2);
        }
        if op == 0xe9 && rex == 0 && ptr + 5 <= fn_end {
            let dst = add_signed(ptr + 5, rel32(buf, ptr + 1)?)?;
            return (dst == expected_loop_top).then_some(ptr + 5);
        }
        if matches!(op, 0x89 | 0x8b | 0x8d | 0x31 | 0x33) {
            let length = modrm_len(buf, ptr + 1, limit)?;
            cur = ptr + 1 + length;
            continue;
        }
        if (0xb8..=0xbf).contains(&op) {
            let immediate = if rex & 8 != 0 { 8 } else { 4 };
            if ptr + 1 + immediate > limit {
                return None;
            }
            cur = ptr + 1 + immediate;
            continue;
        }
        if op == 0xc7 && byte(buf, ptr + 1).is_some_and(|m| (m & 0x38) == 0) {
            let length = modrm_len(buf, ptr + 1, limit)?;
            if ptr + 1 + length + 4 > limit {
                return None;
            }
            cur = ptr + 1 + length + 4;
            continue;
        }
        return None;
    }
    None
}

struct Candidate {
    j_off: usize,
    patched: bool,
    bytes: Vec<u8>,
    has_match_body: bool,
    is_allowed_exit: bool,
}

fn finalize(candidates: Vec<Candidate>, label: &'static str) -> Outcome {
    let mut ineligible = Vec::new();
    let mut allowed = Vec::new();
    for candidate in candidates {
        if candidate.has_match_body {
            ineligible.push(candidate);
        } else if candidate.is_allowed_exit {
            allowed.push(candidate);
        }
    }
    if ineligible.is_empty() {
        return Outcome::Missing;
    }
    if ineligible.len() > 1 {
        return Outcome::Ambiguous;
    }
    if allowed.iter().any(|item| item.patched) {
        return Outcome::Corrupted;
    }
    let Some(hit) = ineligible.into_iter().next() else {
        return Outcome::Missing;
    };
    if hit.patched {
        Outcome::Patched { offset: hit.j_off }
    } else {
        Outcome::Stock {
            offset: hit.j_off,
            patch: hit.bytes,
            label,
        }
    }
}

fn decode_tail_branch(buf: &[u8], br_q: usize, fn_end: usize) -> Option<(usize, usize, bool)> {
    let first = byte(buf, br_q)?;
    let second = byte(buf, br_q + 1)?;
    if first == 0x0f && second == 0x85 && br_q + 6 <= fn_end {
        let target = add_signed(br_q + 6, rel32(buf, br_q + 2)?)?;
        return Some((target, br_q + 6, false));
    }
    if first == 0x75 {
        let target = add_signed(br_q + 2, isize::from(second as i8))?;
        return Some((target, br_q + 2, false));
    }
    if first == 0x0f && second == 0x84 && br_q + 6 <= fn_end {
        let target = add_signed(br_q + 6, rel32(buf, br_q + 2)?)?;
        return Some((target, br_q + 6, true));
    }
    if first == 0x74 {
        let target = add_signed(br_q + 2, isize::from(second as i8))?;
        return Some((target, br_q + 2, true));
    }
    None
}

fn branch_dest(buf: &[u8], at: usize, fn_end: usize) -> Option<usize> {
    let first = byte(buf, at)?;
    let second = byte(buf, at + 1)?;
    if first == 0x0f && (0x80..=0x8f).contains(&second) && at + 6 <= fn_end {
        return add_signed(at + 6, rel32(buf, at + 2)?);
    }
    if (0x70..=0x7f).contains(&first) {
        return add_signed(at + 2, isize::from(second as i8));
    }
    None
}

#[allow(clippy::excessive_nesting)]
pub(super) fn analyze_free_tier(buf: &[u8], func: &FuncRange) -> Outcome {
    let fn_start = func.start;
    let fn_end = func.end.min(buf.len());
    if fn_start >= fn_end || fn_end.saturating_sub(fn_start) < 25 {
        return Outcome::Missing;
    }
    let mut candidates = Vec::new();
    let mut seen: Vec<usize> = Vec::new();
    let mut p = fn_start;
    while p.saturating_add(24) < fn_end {
        let cmp_len = if matches!(byte(buf, p), Some(0x48) | Some(0x49))
            && byte(buf, p + 1) == Some(0x83)
            && byte(buf, p + 2).is_some_and(|v| (v & 0xf8) == 0xf8)
            && byte(buf, p + 3) == Some(0x09)
        {
            4
        } else if byte(buf, p) == Some(0x83)
            && byte(buf, p + 1).is_some_and(|v| (v & 0xf8) == 0xf8)
            && byte(buf, p + 2) == Some(0x09)
            && !(p > fn_start && matches!(byte(buf, p - 1), Some(0x48) | Some(0x49)))
        {
            3
        } else {
            p += 1;
            continue;
        };
        let j_off = p + cmp_len;
        if seen.contains(&j_off) {
            p += 1;
            continue;
        }
        let Some(branch) = decode_jne_or_jmp(buf, j_off, fn_end) else {
            p += 1;
            continue;
        };
        let after_branch = j_off + branch.length;
        let search_end = after_branch.saturating_add(24).min(fn_end);
        let Some(rel_free) = memchr::memmem::find(
            buf.get(after_branch..search_end).unwrap_or_default(),
            FREE_TIE,
        ) else {
            p += 1;
            continue;
        };
        if rel_free > 16 {
            p += 1;
            continue;
        }
        let free_idx = after_branch + rel_free;
        let mut tail_end: Option<usize> = None;
        let mut loop_top: Option<usize> = None;
        let mut tail_is_je = false;
        let mut tail_cmp_pos: Option<usize> = None;
        let tail_scan_end = free_idx.saturating_add(0x30).min(fn_end.saturating_sub(6));
        let mut q = free_idx + 8;
        while q < tail_scan_end {
            let next_q = if byte(buf, q) == Some(0x80)
                && byte(buf, q + 1).is_some_and(|v| (v & 0xf8) == 0x78)
                && byte(buf, q + 2) == Some(0x08)
                && byte(buf, q + 3) == Some(0x72)
            {
                Some(q + 4)
            } else if byte(buf, q) == Some(0x80)
                && byte(buf, q + 1) == Some(0x7c)
                && byte(buf, q + 3) == Some(0x08)
                && byte(buf, q + 4) == Some(0x72)
            {
                Some(q + 5)
            } else {
                None
            };
            let Some(next_q) = next_q else {
                q += 1;
                continue;
            };
            if next_q + 2 > fn_end {
                q += 1;
                continue;
            }
            let limit = next_q.saturating_add(16).min(fn_end);
            let br_q = skip_nops(buf, next_q, limit);
            if br_q + 2 > fn_end {
                q += 1;
                continue;
            }
            if let Some((target, end, is_je)) = decode_tail_branch(buf, br_q, fn_end) {
                if target >= fn_start && target < p {
                    loop_top = Some(target);
                    tail_end = Some(end);
                    tail_is_je = is_je;
                    tail_cmp_pos = Some(q);
                    break;
                }
            }
            q += 1;
        }
        let (Some(tail_end), Some(loop_top)) = (tail_end, loop_top) else {
            p += 1;
            continue;
        };
        let mut is_allowed_exit = false;
        let mut has_match_body = false;
        if tail_is_je {
            let tramp_lim = tail_end.saturating_add(0x20).min(fn_end);
            if branch.target < tail_end || branch.target >= tramp_lim {
                p += 1;
                continue;
            }
            let cmp_pos = tail_cmp_pos.unwrap_or(free_idx);
            let mut has_inter_jne = false;
            for m in free_idx + 8..cmp_pos {
                if byte(buf, m) == Some(0x75)
                    && m + 2 <= cmp_pos
                    && byte(buf, m + 1).and_then(|v| add_signed(m + 2, isize::from(v as i8)))
                        == Some(branch.target)
                {
                    has_inter_jne = true;
                    break;
                }
                if byte(buf, m) == Some(0x0f)
                    && byte(buf, m + 1) == Some(0x85)
                    && m + 6 <= cmp_pos
                    && rel32(buf, m + 2).and_then(|delta| add_signed(m + 6, delta))
                        == Some(branch.target)
                {
                    has_inter_jne = true;
                    break;
                }
            }
            if !has_inter_jne {
                p += 1;
                continue;
            }
            let Some(trampoline_end) =
                mismatch_trampoline_end(buf, branch.target, loop_top, fn_end)
            else {
                p += 1;
                continue;
            };
            let loop_scan_end = loop_top.saturating_add(0x48).min(p);
            let mut has_exit = false;
            let mut r = loop_top;
            while r + 2 < loop_scan_end {
                if let Some(dest) = branch_dest(buf, r, fn_end) {
                    if dest >= trampoline_end && dest < fn_end {
                        has_exit = true;
                        break;
                    }
                }
                r += 1;
            }
            if !has_exit || is_early_return_nil(buf, branch.target, fn_end) {
                p += 1;
                continue;
            }
            has_match_body = true;
        } else {
            let loop_scan_end = loop_top.saturating_add(0x48).min(p);
            let mut exit_dests = Vec::new();
            let mut r = loop_top;
            while r + 2 < loop_scan_end {
                if let Some(dest) = branch_dest(buf, r, fn_end) {
                    if dest >= tail_end && dest < fn_end {
                        exit_dests.push(dest);
                    }
                }
                r += 1;
            }
            if exit_dests.is_empty() {
                p += 1;
                continue;
            }
            let imm_break = if tail_end + 2 <= fn_end && byte(buf, tail_end) == Some(0xeb) {
                byte(buf, tail_end + 1).and_then(|v| add_signed(tail_end + 2, isize::from(v as i8)))
            } else if tail_end + 5 <= fn_end && byte(buf, tail_end) == Some(0xe9) {
                rel32(buf, tail_end + 1).and_then(|delta| add_signed(tail_end + 5, delta))
            } else {
                None
            };
            let is_break_only = imm_break.is_some_and(|target| exit_dests.contains(&target));
            let check_pos = imm_break.unwrap_or(tail_end);
            let is_early_ret = !is_break_only && is_early_return_nil(buf, check_pos, fn_end);
            is_allowed_exit = is_break_only || is_early_ret;
            if !is_allowed_exit && branch.target == loop_top {
                for dest in exit_dests {
                    if dest > tail_end + 0x10 {
                        has_match_body = true;
                        break;
                    }
                }
            }
        }
        seen.push(j_off);
        candidates.push(Candidate {
            j_off,
            patched: branch.patched,
            bytes: branch.bytes,
            has_match_body,
            is_allowed_exit,
        });
        p += 1;
    }
    finalize(candidates, LABEL_FREE)
}

struct SelectedHit {
    offset: usize,
    patched: bool,
    bytes: Vec<u8>,
}

pub(super) fn analyze_selected_tier(buf: &[u8], func: &FuncRange) -> Outcome {
    let fn_start = func.start;
    let fn_end = func.end.min(buf.len());
    if fn_start >= fn_end || fn_end.saturating_sub(fn_start) < 6 {
        return Outcome::Missing;
    }
    let mut hits: Vec<SelectedHit> = Vec::new();
    let mut p = fn_start;
    while p + 6 <= fn_end {
        let Some(bytes) = buf.get(p..p + 6) else {
            break;
        };
        let (target, patched, patch) = if bytes[0] == 0x0f && bytes[1] == 0x84 {
            let delta = rel32(buf, p + 2).unwrap_or(0);
            let patch = vec![0x90, 0xe9, bytes[2], bytes[3], bytes[4], bytes[5]];
            (add_signed(p + 6, delta), false, patch)
        } else if bytes[0] == 0x90 && bytes[1] == 0xe9 {
            let delta = rel32(buf, p + 2).unwrap_or(0);
            (add_signed(p + 6, delta), true, bytes.to_vec())
        } else if bytes[0] == 0xe9 && bytes[5] == 0x90 {
            let delta = rel32(buf, p + 1).unwrap_or(0);
            (add_signed(p + 5, delta), true, bytes.to_vec())
        } else {
            p += 1;
            continue;
        };
        let Some(target) = target else {
            p += 1;
            continue;
        };
        if target > p + 6 && target < fn_end && is_early_return_nil(buf, target, fn_end) {
            hits.push(SelectedHit {
                offset: p,
                patched,
                bytes: patch,
            });
            p += 6;
            continue;
        }
        p += 1;
    }
    if hits.is_empty() {
        return Outcome::Missing;
    }
    if hits.len() > 1 {
        return Outcome::Ambiguous;
    }
    let Some(hit) = hits.pop() else {
        return Outcome::Missing;
    };
    if hit.patched {
        Outcome::Patched { offset: hit.offset }
    } else {
        Outcome::Stock {
            offset: hit.offset,
            patch: hit.bytes,
            label: LABEL_SELECTED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patcher::gopclntab::Arch;

    #[test]
    fn selected_tier_x64_detects_stock_and_patched() {
        let mut buf = vec![0u8; 0x30];
        // je +0x0A (0x06 + 0x0A = 0x10)
        buf[0x00..0x06].copy_from_slice(&[0x0F, 0x84, 0x0A, 0x00, 0x00, 0x00]);
        // xor eax, eax; ret
        buf[0x10..0x13].copy_from_slice(&[0x31, 0xC0, 0xC3]);

        let func = FuncRange {
            name: "checkFreeTierEligibility".to_owned(),
            start: 0,
            end: buf.len(),
            arch: Arch::X64,
            slice: 0,
        };
        let Outcome::Stock { offset, patch, .. } = analyze_selected_tier(&buf, &func) else {
            panic!("expected x64 selected-tier stock");
        };
        assert_eq!(offset, 0);
        assert_eq!(patch, vec![0x90, 0xE9, 0x0A, 0x00, 0x00, 0x00]);
        buf[0..6].copy_from_slice(&patch);
        assert!(matches!(analyze_selected_tier(&buf, &func), Outcome::Patched { offset: 0 }));
    }
}
