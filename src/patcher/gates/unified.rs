//! Unified sign-in gate in Antigravity 2.40+ and CLI 1.6+.
//!
//! Locates `authclient.unifiedLoginEnabled` via `.gopclntab`, verifies its
//! prologue, stack check, `os.Getenv` -> `strings.TrimSpace` -> `strings.ToLower`
//! call chain (using virtual addresses, not raw file offsets), and
//! `AGY_UNIFIED_LOGIN` literal reference, then forces it to return false.

use crate::patcher::gopclntab::{self, Arch, FuncRange};

const SYMBOL: &str = "authclient.unifiedLoginEnabled";
const GETENV: &str = "os.Getenv";
const TRIM: &str = "strings.TrimSpace";
const LOWER: &str = "strings.ToLower";
const ENV_LITERAL: &[u8] = b"AGY_UNIFIED_LOGIN";

const X64_STOCK: [u8; 4] = [0x49, 0x3b, 0x66, 0x10];
const X64_PATCH: [u8; 4] = [0x31, 0xc0, 0xc3, 0x90];
const ARM64_STOCK: [u8; 8] = [0x90, 0x0b, 0x40, 0xf9, 0xff, 0x63, 0x30, 0xeb];
const ARM64_PATCH: [u8; 8] = [0x00, 0x00, 0x80, 0x52, 0xc0, 0x03, 0x5f, 0xd6];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Absent,
    Stock,
    Patched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finding {
    pub state: State,
    pub offset: usize,
    pub arch: Arch,
}

pub fn patch_bytes(arch: Arch) -> Option<&'static [u8]> {
    match arch {
        Arch::X64 => Some(&X64_PATCH),
        Arch::Arm64 => Some(&ARM64_PATCH),
        Arch::Unknown => None,
    }
}

pub fn stock_bytes(arch: Arch) -> Option<&'static [u8]> {
    match arch {
        Arch::X64 => Some(&X64_STOCK),
        Arch::Arm64 => Some(&ARM64_STOCK),
        Arch::Unknown => None,
    }
}

pub fn detect(data: &[u8]) -> Result<Finding, String> {
    let funcs = gopclntab::find_functions(data, &[SYMBOL, GETENV, TRIM, LOWER]);
    let targets: Vec<&FuncRange> = funcs
        .iter()
        .filter(|func| name_matches(&func.name, SYMBOL))
        .collect();
    if targets.is_empty() {
        return Ok(Finding {
            state: State::Absent,
            offset: 0,
            arch: Arch::Unknown,
        });
    }
    if targets.len() > 1 {
        return Err("authclient.unifiedLoginEnabled не уникален в таблице символов Go".to_owned());
    }
    let target = targets[0];
    let helper = |name: &str| -> Result<&FuncRange, String> {
        let found: Vec<&FuncRange> = funcs
            .iter()
            .filter(|func| {
                func.slice == target.slice
                    && func.arch == target.arch
                    && name_matches(&func.name, name)
            })
            .collect();
        if found.len() == 1 {
            Ok(found[0])
        } else {
            Err(format!(
                "вспомогательная функция {name} для unifiedLoginEnabled не найдена однозначно"
            ))
        }
    };
    let getenv = helper(GETENV)?;
    let trim = helper(TRIM)?;
    let lower = helper(LOWER)?;
    let code = data
        .get(target.start..target.end)
        .ok_or_else(|| "authclient.unifiedLoginEnabled вне границ бинарника".to_owned())?;
    let (stock, patch) = match target.arch {
        Arch::X64 => (&X64_STOCK[..], &X64_PATCH[..]),
        Arch::Arm64 => (&ARM64_STOCK[..], &ARM64_PATCH[..]),
        Arch::Unknown => {
            return Err("неизвестная архитектура authclient.unifiedLoginEnabled".to_owned());
        }
    };
    if code.len() < if target.arch == Arch::X64 { 24 } else { 32 } {
        return Err("функция authclient.unifiedLoginEnabled слишком мала".to_owned());
    }
    let state = if code.starts_with(patch) {
        State::Patched
    } else if code.starts_with(stock) {
        State::Stock
    } else {
        return Err("пролог authclient.unifiedLoginEnabled не совпадает".to_owned());
    };
    let body = match target.arch {
        Arch::X64 => x64_stack_check(code)?,
        Arch::Arm64 => arm64_stack_check(code)?,
        Arch::Unknown => {
            return Err("неизвестная архитектура authclient.unifiedLoginEnabled".to_owned());
        }
    };
    let target_va = gopclntab::offset_to_va(data, target.start)
        .ok_or_else(|| "не удалось отобразить адрес unifiedLoginEnabled".to_owned())?;
    let getenv_va = gopclntab::offset_to_va(data, getenv.start)
        .ok_or_else(|| "не удалось отобразить адрес os.Getenv".to_owned())?;
    let trim_va = gopclntab::offset_to_va(data, trim.start)
        .ok_or_else(|| "не удалось отобразить адрес strings.TrimSpace".to_owned())?;
    let lower_va = gopclntab::offset_to_va(data, lower.start)
        .ok_or_else(|| "не удалось отобразить адрес strings.ToLower".to_owned())?;
    let calls = match target.arch {
        Arch::X64 => x64_call_chain(code, body, target_va, getenv_va, trim_va, lower_va)?,
        Arch::Arm64 => arm64_call_chain(code, body, target_va, getenv_va, trim_va, lower_va)?,
        Arch::Unknown => {
            return Err("неизвестная архитектура authclient.unifiedLoginEnabled".to_owned());
        }
    };
    if !has_env_literal(data, target.arch, target_va, code, calls) {
        return Err("authclient.unifiedLoginEnabled не загружает AGY_UNIFIED_LOGIN".to_owned());
    }
    Ok(Finding {
        state,
        offset: target.start,
        arch: target.arch,
    })
}

fn name_matches(name: &str, symbol: &str) -> bool {
    name == symbol
        || name
            .strip_suffix(symbol)
            .is_some_and(|prefix| prefix.ends_with('/'))
}

fn x64_stack_check(code: &[u8]) -> Result<usize, String> {
    let opcode = *code
        .get(4)
        .ok_or_else(|| "отсутствует stack check x64 в unifiedLoginEnabled".to_owned())?;
    let (length, target) = if opcode == 0x76 {
        let rel = i64::from(*code.get(5).ok_or_else(|| {
            "усечённый короткий stack check x64 в unifiedLoginEnabled".to_owned()
        })? as i8);
        (2i64, 6 + rel)
    } else if opcode == 0x0f && code.get(5) == Some(&0x86) {
        let bytes: [u8; 4] = code
            .get(6..10)
            .ok_or_else(|| "усечённый stack check x64 в unifiedLoginEnabled".to_owned())?
            .try_into()
            .map_err(|_| "усечённый stack check x64 в unifiedLoginEnabled".to_owned())?;
        (6i64, 10 + i64::from(i32::from_le_bytes(bytes)))
    } else {
        return Err("ветвление stack check x64 в unifiedLoginEnabled не совпадает".to_owned());
    };
    let target = usize::try_from(target)
        .map_err(|_| "цель stack check x64 вне диапазона".to_owned())?;
    if target <= 4 + usize::try_from(length).unwrap_or(0) || target >= code.len() {
        return Err("цель stack check x64 вне диапазона".to_owned());
    }
    usize::try_from(4 + length).map_err(|_| "смещение stack check x64 вне диапазона".to_owned())
}

fn arm64_stack_check(code: &[u8]) -> Result<usize, String> {
    let bytes: [u8; 4] = code
        .get(8..12)
        .ok_or_else(|| "отсутствует stack check arm64 в unifiedLoginEnabled".to_owned())?
        .try_into()
        .map_err(|_| "отсутствует stack check arm64 в unifiedLoginEnabled".to_owned())?;
    let instruction = u32::from_le_bytes(bytes);
    if (instruction & 0xFF00_001F) != 0x5400_0009 {
        return Err("ветвление stack check arm64 в unifiedLoginEnabled не совпадает".to_owned());
    }
    let relative = sign_extend(u64::from((instruction >> 5) & 0x7FFFF), 19) * 4;
    let target = usize::try_from(8 + relative)
        .map_err(|_| "цель stack check arm64 вне диапазона".to_owned())?;
    if target < 12 || target >= code.len() {
        return Err("цель stack check arm64 вне диапазона".to_owned());
    }
    Ok(12)
}

fn x64_call_chain(
    code: &[u8],
    body: usize,
    target_va: u64,
    getenv_va: u64,
    trim_va: u64,
    lower_va: u64,
) -> Result<usize, String> {
    let mut getenv_pos = None;
    let mut trim_pos = None;
    let mut lower_pos = None;
    for pos in body..code.len().saturating_sub(4) {
        if code[pos] != 0xE8 {
            continue;
        }
        let Some(slice) = code.get(pos + 1..pos + 5) else {
            continue;
        };
        let Ok(bytes) = <[u8; 4]>::try_from(slice) else {
            continue;
        };
        let next_va = target_va.wrapping_add(u64::try_from(pos + 5).unwrap_or(0));
        let destination = next_va.wrapping_add(i64::from(i32::from_le_bytes(bytes)) as u64);
        if destination == getenv_va && getenv_pos.is_none() {
            getenv_pos = Some(pos);
        } else if destination == trim_va && getenv_pos.is_some() && trim_pos.is_none() {
            trim_pos = Some(pos);
        } else if destination == lower_va && trim_pos.is_some() && lower_pos.is_none() {
            lower_pos = Some(pos);
        }
    }
    match (getenv_pos, trim_pos, lower_pos) {
        (Some(pos), Some(_), Some(_)) => Ok(pos),
        _ => Err("цепочка вызовов x64 в unifiedLoginEnabled не совпадает".to_owned()),
    }
}

fn arm64_call_chain(
    code: &[u8],
    body: usize,
    target_va: u64,
    getenv_va: u64,
    trim_va: u64,
    lower_va: u64,
) -> Result<usize, String> {
    let mut getenv_pos = None;
    let mut trim_pos = None;
    let mut lower_pos = None;
    let mut pos = body;
    while pos + 4 <= code.len() {
        let Some(slice) = code.get(pos..pos + 4) else {
            break;
        };
        let Ok(bytes) = <[u8; 4]>::try_from(slice) else {
            break;
        };
        let instruction = u32::from_le_bytes(bytes);
        if (instruction & 0xFC00_0000) == 0x9400_0000 {
            let relative = sign_extend(u64::from(instruction & 0x03FF_FFFF), 26) * 4;
            let destination = target_va
                .wrapping_add(u64::try_from(pos).unwrap_or(0))
                .wrapping_add(relative as u64);
            if destination == getenv_va && getenv_pos.is_none() {
                getenv_pos = Some(pos);
            } else if destination == trim_va && getenv_pos.is_some() && trim_pos.is_none() {
                trim_pos = Some(pos);
            } else if destination == lower_va && trim_pos.is_some() && lower_pos.is_none() {
                lower_pos = Some(pos);
            }
        }
        pos += 4;
    }
    match (getenv_pos, trim_pos, lower_pos) {
        (Some(pos), Some(_), Some(_)) => Ok(pos),
        _ => Err("цепочка вызовов arm64 в unifiedLoginEnabled не совпадает".to_owned()),
    }
}

fn has_env_literal(data: &[u8], arch: Arch, func_va: u64, code: &[u8], limit: usize) -> bool {
    match arch {
        Arch::X64 => {
            for pos in 0..limit.min(code.len()).saturating_sub(6) {
                if !matches!(code[pos], 0x48 | 0x4C)
                    || code[pos + 1] != 0x8D
                    || (code[pos + 2] & 0xC7) != 0x05
                {
                    continue;
                }
                let disp = i32::from_le_bytes([
                    code[pos + 3],
                    code[pos + 4],
                    code[pos + 5],
                    code[pos + 6],
                ]);
                let next_va = func_va.wrapping_add(u64::try_from(pos + 7).unwrap_or(0));
                let destination = next_va.wrapping_add(i64::from(disp) as u64);
                if points_to_literal(data, destination) {
                    return true;
                }
            }
            false
        }
        Arch::Arm64 => {
            let mut pages = [0u64; 32];
            let mut known = [false; 32];
            let mut pos = 0usize;
            while pos + 4 <= limit.min(code.len()) {
                let Ok(bytes) = <[u8; 4]>::try_from(&code[pos..pos + 4]) else {
                    break;
                };
                let instruction = u32::from_le_bytes(bytes);
                let rd = (instruction & 0x1F) as usize;
                if (instruction & 0x9F00_0000) == 0x9000_0000 {
                    let imm = u64::from(
                        (((instruction >> 5) & 0x7FFFF) << 2) | ((instruction >> 29) & 0x3),
                    );
                    let page = ((func_va.wrapping_add(u64::try_from(pos).unwrap_or(0))) & !0xFFF)
                        .wrapping_add((sign_extend(imm, 21) as u64) << 12);
                    pages[rd] = page;
                    known[rd] = true;
                } else if (instruction & 0xFFC0_0000) == 0x9100_0000 {
                    let rn = ((instruction >> 5) & 0x1F) as usize;
                    let destination =
                        pages[rn].wrapping_add(u64::from((instruction >> 10) & 0xFFF));
                    if known[rn] && points_to_literal(data, destination) {
                        return true;
                    }
                }
                pos += 4;
            }
            false
        }
        Arch::Unknown => false,
    }
}

fn points_to_literal(data: &[u8], va: u64) -> bool {
    gopclntab::va_to_offset(data, va).is_some_and(|offset| {
        offset
            .checked_add(ENV_LITERAL.len())
            .and_then(|end| data.get(offset..end))
            == Some(ENV_LITERAL)
    })
}

fn sign_extend(value: u64, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((value << shift) as i64) >> shift
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x64_go_fixture() -> Vec<u8> {
        let mut data = vec![0u8; 0x6000];
        data[..4].copy_from_slice(b"\x7fELF");
        data[4] = 2;
        data[5] = 1;
        data[0x12..0x14].copy_from_slice(&0x3eu16.to_le_bytes());
        data[0x28..0x30].copy_from_slice(&0x4000u64.to_le_bytes());
        data[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        data[0x3c..0x3e].copy_from_slice(&5u16.to_le_bytes());
        data[0x3e..0x40].copy_from_slice(&4u16.to_le_bytes());
        let names = b"\0.text\0.rodata\0.gopclntab\0.shstrtab\0";
        data[0x5000..0x5000 + names.len()].copy_from_slice(names);
        let mut section = |index: usize, name: u32, va: u64, offset: u64, size: u64| {
            let at = 0x4000 + index * 64;
            data[at..at + 4].copy_from_slice(&name.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&1u32.to_le_bytes());
            data[at + 16..at + 24].copy_from_slice(&va.to_le_bytes());
            data[at + 24..at + 32].copy_from_slice(&offset.to_le_bytes());
            data[at + 32..at + 40].copy_from_slice(&size.to_le_bytes());
        };
        section(1, 1, 0x401000, 0x1000, 0x200);
        section(2, 7, 0x402000, 0x2000, 0x100);
        section(3, 15, 0x403000, 0x3000, 0x800);
        section(4, 26, 0, 0x5000, names.len() as u64);
        data[0x2000..0x2000 + ENV_LITERAL.len()].copy_from_slice(ENV_LITERAL);

        let base = 0x1000usize;
        data[base..base + 4].copy_from_slice(&X64_STOCK);
        data[base + 4] = 0x76;
        data[base + 5] = 0x1A;
        data[base + 0x20..base + 0x23].copy_from_slice(&[0x48, 0x8D, 0x15]);
        let disp = 0x402000i64 - 0x401027i64;
        data[base + 0x23..base + 0x27].copy_from_slice(&(disp as i32).to_le_bytes());
        for (pos, destination) in [(0x30usize, 0x401080i64), (0x38, 0x4010A0), (0x40, 0x4010C0)] {
            data[base + pos] = 0xE8;
            let next = 0x401000i64 + pos as i64 + 5;
            data[base + pos + 1..base + pos + 5]
                .copy_from_slice(&((destination - next) as i32).to_le_bytes());
        }
        let blob = 0x3000usize;
        data[blob..blob + 4].copy_from_slice(&0xffff_fff1u32.to_le_bytes());
        data[blob + 6] = 1;
        data[blob + 7] = 8;
        data[blob + 8..blob + 16].copy_from_slice(&4u64.to_le_bytes());
        data[blob + 24..blob + 32].copy_from_slice(&0x401000u64.to_le_bytes());
        let funcname = 0x50usize;
        let pcln = 0x200usize;
        data[blob + 32..blob + 40].copy_from_slice(&(funcname as u64).to_le_bytes());
        data[blob + 64..blob + 72].copy_from_slice(&(pcln as u64).to_le_bytes());
        let sym_names: [&[u8]; 4] = [
            b"google3/auth/authclient.unifiedLoginEnabled\0",
            b"os.Getenv\0",
            b"strings.TrimSpace\0",
            b"strings.ToLower\0",
        ];
        let mut cursor = funcname;
        let mut offsets = Vec::new();
        for name in sym_names {
            offsets.push(cursor);
            data[blob + cursor..blob + cursor + name.len()].copy_from_slice(name);
            cursor += name.len();
        }
        for (index, entry) in [0x00u32, 0x80, 0xA0, 0xC0].iter().enumerate() {
            let func_off = 0x100 + index as u32 * 0x20;
            let at = blob + pcln + index * 8;
            data[at..at + 4].copy_from_slice(&entry.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&func_off.to_le_bytes());
            let name_off = (offsets[index] - funcname) as i32;
            let func_at = blob + pcln + func_off as usize;
            data[func_at + 4..func_at + 8].copy_from_slice(&name_off.to_le_bytes());
        }
        data
    }

    #[test]
    fn locates_patches_and_restores_unified_gate() {
        let mut data = x64_go_fixture();
        let stock = detect(&data).expect("stock gate");
        assert_eq!(stock.state, State::Stock);
        assert_eq!(stock.offset, 0x1000);
        assert_eq!(stock.arch, Arch::X64);

        let patch = patch_bytes(stock.arch).expect("x64 patch");
        data[stock.offset..stock.offset + patch.len()].copy_from_slice(patch);
        assert_eq!(detect(&data).expect("patched").state, State::Patched);

        let restore = stock_bytes(stock.arch).expect("x64 stock");
        data[stock.offset..stock.offset + restore.len()].copy_from_slice(restore);
        assert_eq!(detect(&data).expect("restored").state, State::Stock);
    }

    #[test]
    fn wrong_call_chain_is_refused() {
        let mut data = x64_go_fixture();
        data[0x1039..0x103D].copy_from_slice(&0i32.to_le_bytes());
        assert!(detect(&data).is_err());
    }

    #[test]
    fn locates_patches_and_restores_arm64_unified_gate() {
        let mut data = vec![0u8; 0x6000];
        data[..4].copy_from_slice(b"\x7fELF");
        data[4] = 2;
        data[5] = 1;
        data[0x12..0x14].copy_from_slice(&0xb7u16.to_le_bytes());
        data[0x28..0x30].copy_from_slice(&0x4000u64.to_le_bytes());
        data[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        data[0x3c..0x3e].copy_from_slice(&5u16.to_le_bytes());
        data[0x3e..0x40].copy_from_slice(&4u16.to_le_bytes());
        let names = b"\0.text\0.rodata\0.gopclntab\0.shstrtab\0";
        data[0x5000..0x5000 + names.len()].copy_from_slice(names);
        let mut section = |index: usize, name: u32, va: u64, offset: u64, size: u64| {
            let at = 0x4000 + index * 64;
            data[at..at + 4].copy_from_slice(&name.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&1u32.to_le_bytes());
            data[at + 16..at + 24].copy_from_slice(&va.to_le_bytes());
            data[at + 24..at + 32].copy_from_slice(&offset.to_le_bytes());
            data[at + 32..at + 40].copy_from_slice(&size.to_le_bytes());
        };
        section(1, 1, 0x401000, 0x1000, 0x200);
        section(2, 7, 0x402000, 0x2000, 0x100);
        section(3, 15, 0x403000, 0x3000, 0x800);
        section(4, 26, 0, 0x5000, names.len() as u64);
        data[0x2000..0x2000 + ENV_LITERAL.len()].copy_from_slice(ENV_LITERAL);

        let base = 0x1000usize;
        data[base..base + 8].copy_from_slice(&ARM64_STOCK);
        data[base + 8..base + 12].copy_from_slice(&0x5400_00C9u32.to_le_bytes()); // b.ls +0x18
        data[base + 0x20..base + 0x24].copy_from_slice(&0xB000_0000u32.to_le_bytes()); // adrp x0, +0x1000
        data[base + 0x24..base + 0x28].copy_from_slice(&0x9100_0000u32.to_le_bytes()); // add x0, x0, #0
        data[base + 0x30..base + 0x34].copy_from_slice(&0x9400_0014u32.to_le_bytes()); // bl 0x401080
        data[base + 0x38..base + 0x3C].copy_from_slice(&0x9400_001Au32.to_le_bytes()); // bl 0x4010A0
        data[base + 0x40..base + 0x44].copy_from_slice(&0x9400_0020u32.to_le_bytes()); // bl 0x4010C0

        let blob = 0x3000usize;
        data[blob..blob + 4].copy_from_slice(&0xffff_fff1u32.to_le_bytes());
        data[blob + 6] = 4;
        data[blob + 7] = 8;
        data[blob + 8..blob + 16].copy_from_slice(&4u64.to_le_bytes());
        data[blob + 24..blob + 32].copy_from_slice(&0x401000u64.to_le_bytes());
        let funcname = 0x50usize;
        let pcln = 0x200usize;
        data[blob + 32..blob + 40].copy_from_slice(&(funcname as u64).to_le_bytes());
        data[blob + 64..blob + 72].copy_from_slice(&(pcln as u64).to_le_bytes());
        let sym_names: [&[u8]; 4] = [
            b"google3/auth/authclient.unifiedLoginEnabled\0",
            b"os.Getenv\0",
            b"strings.TrimSpace\0",
            b"strings.ToLower\0",
        ];
        let mut cursor = funcname;
        let mut offsets = Vec::new();
        for name in sym_names {
            offsets.push(cursor);
            data[blob + cursor..blob + cursor + name.len()].copy_from_slice(name);
            cursor += name.len();
        }
        for (index, entry) in [0x00u32, 0x80, 0xA0, 0xC0].iter().enumerate() {
            let func_off = 0x100 + index as u32 * 0x20;
            let at = blob + pcln + index * 8;
            data[at..at + 4].copy_from_slice(&entry.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&func_off.to_le_bytes());
            let name_off = (offsets[index] - funcname) as i32;
            let func_at = blob + pcln + func_off as usize;
            data[func_at + 4..func_at + 8].copy_from_slice(&name_off.to_le_bytes());
        }

        let stock = detect(&data).expect("arm64 stock gate");
        assert_eq!(stock.state, State::Stock);
        assert_eq!(stock.arch, Arch::Arm64);
        assert_eq!(stock.offset, 0x1000);
        let patch = patch_bytes(stock.arch).expect("arm64 patch");
        data[stock.offset..stock.offset + patch.len()].copy_from_slice(patch);
        assert_eq!(detect(&data).expect("arm64 patched").state, State::Patched);
    }
}
