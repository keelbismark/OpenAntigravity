//! Inlined CLI `env.IsOnOrDefault("AGY_UNIFIED_LOGIN", true)` call-site flipper
//! for Antigravity CLI 1.6+.

use crate::patcher::gopclntab::{self, Arch, FuncRange};

mod arm64;

const ENV_SYMBOL: &str = "env.IsOnOrDefault";
const UNIFIED_SYMBOL: &str = "authclient.unifiedLoginEnabled";
const ENV_LITERAL: &[u8] = b"AGY_UNIFIED_LOGIN";

const X64_NEEDLE: [u8; 5] = [0xBB, 17, 0, 0, 0];
const X64_PATCH: [u8; 5] = [0xB9, 0, 0, 0, 0];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub offset: usize,
    pub bytes: Vec<u8>,
    pub label: &'static str,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Analysis {
    pub stock: Vec<Site>,
    pub patched: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Stock,
    Patched,
}

struct Match {
    state: State,
    offset: usize,
    bytes: Vec<u8>,
    label: &'static str,
}

pub fn analyze(data: &[u8]) -> Result<Analysis, String> {
    let funcs = gopclntab::find_functions(data, &[ENV_SYMBOL, UNIFIED_SYMBOL]);
    let env: Vec<&FuncRange> = funcs
        .iter()
        .filter(|func| name_matches(&func.name, ENV_SYMBOL))
        .collect();
    if env.is_empty() {
        return Ok(Analysis::default());
    }
    if env.len() > 1 {
        return Err("env.IsOnOrDefault не уникален в таблице символов Go".to_owned());
    }
    let env = env[0];
    let unified_bounds = funcs
        .iter()
        .find(|func| {
            func.slice == env.slice
                && func.arch == env.arch
                && name_matches(&func.name, UNIFIED_SYMBOL)
        })
        .map(|func| (func.start, func.end));
    let literal_vas = literal_vas(data, ENV_LITERAL);
    if literal_vas.is_empty() {
        return Ok(Analysis::default());
    }
    let matches = match env.arch {
        Arch::X64 => analyze_x64(data, env, &literal_vas, unified_bounds)?,
        Arch::Arm64 => arm64::analyze(data, env, &literal_vas, unified_bounds)?,
        Arch::Unknown => {
            return Err("неизвестная архитектура env.IsOnOrDefault".to_owned());
        }
    };
    finalize(matches)
}

fn name_matches(name: &str, symbol: &str) -> bool {
    name == symbol
        || name
            .strip_suffix(symbol)
            .is_some_and(|prefix| prefix.ends_with('/'))
}

fn literal_vas(data: &[u8], literal: &[u8]) -> Vec<u64> {
    let mut found = Vec::new();
    for absolute in memchr::memmem::find_iter(data, literal) {
        if let Some(va) = gopclntab::offset_to_va(data, absolute) {
            if !found.contains(&va) {
                found.push(va);
            }
        }
    }
    found
}

fn inside(bounds: Option<(usize, usize)>, offset: usize) -> bool {
    bounds.is_some_and(|(start, end)| offset >= start && offset < end)
}

fn finalize(matches: Vec<Match>) -> Result<Analysis, String> {
    if matches.is_empty() {
        return Ok(Analysis::default());
    }
    let first = matches[0].state;
    if matches.iter().any(|entry| entry.state != first) {
        return Err("смешаны пропатченные и стоковые сайты AGY_UNIFIED_LOGIN".to_owned());
    }
    match first {
        State::Stock => Ok(Analysis {
            stock: matches
                .into_iter()
                .map(|entry| Site {
                    offset: entry.offset,
                    bytes: entry.bytes,
                    label: entry.label,
                })
                .collect(),
            patched: Vec::new(),
        }),
        State::Patched => Ok(Analysis {
            stock: Vec::new(),
            patched: matches.into_iter().map(|entry| entry.offset).collect(),
        }),
    }
}

fn analyze_x64(
    data: &[u8],
    env: &FuncRange,
    literal_vas: &[u64],
    unified_bounds: Option<(usize, usize)>,
) -> Result<Vec<Match>, String> {
    let Some(env_va) = gopclntab::offset_to_va(data, env.start) else {
        return Err("не удалось отобразить адрес env.IsOnOrDefault".to_owned());
    };
    let mut matches = Vec::new();
    for (start, end) in gopclntab::executable_ranges(data) {
        for relative in memchr::memmem::find_iter(&data[start..end], &X64_NEEDLE) {
            let idx = start + relative;
            if idx < start + 7 || data.get(idx - 7..idx - 4) != Some(&[0x48, 0x8D, 0x05]) {
                continue;
            }
            let p0 = idx - 7;
            if inside(unified_bounds, p0) {
                continue;
            }
            let Some(va) = gopclntab::offset_to_va(data, p0) else {
                continue;
            };
            let disp = i32::from_le_bytes([data[p0 + 3], data[p0 + 4], data[p0 + 5], data[p0 + 6]]);
            let target = va.wrapping_add(7).wrapping_add(i64::from(disp) as u64);
            if !literal_vas.contains(&target) {
                continue;
            }
            let snippet = p0 + 12;
            let snip_va = va.wrapping_add(12);
            let snip_end = end.min(data.len()).min(snippet.saturating_add(48));
            let Some(snip) = data.get(snippet..snip_end) else {
                continue;
            };
            if let Some(matched) = x64_site(snip, snippet, snip_va, env_va) {
                matches.push(matched);
                continue;
            }
            if calls_target(snip, snip_va, env_va) {
                return Err("несоответствие кодирования defaultVal в CLI AGY_UNIFIED_LOGIN (x64)".to_owned());
            }
        }
    }
    Ok(matches)
}

fn x64_site(snip: &[u8], offset: usize, snip_va: u64, env_va: u64) -> Option<Match> {
    if snip.len() < 10 || snip[0] != 0xB9 || snip[1] > 1 || snip[2..5] != [0, 0, 0] {
        return None;
    }
    let call = skip_x64_nops(snip, 5);
    if snip.get(call) != Some(&0xE8) || call + 5 > snip.len() {
        return None;
    }
    let disp = i32::from_le_bytes([
        snip[call + 1],
        snip[call + 2],
        snip[call + 3],
        snip[call + 4],
    ]);
    let target_va = snip_va
        .wrapping_add(u64::try_from(call + 5).ok()?)
        .wrapping_add(i64::from(disp) as u64);
    if target_va != env_va {
        return None;
    }
    Some(Match {
        state: if snip[1] == 1 {
            State::Stock
        } else {
            State::Patched
        },
        offset,
        bytes: X64_PATCH.to_vec(),
        label: "x86_64-cli-unified-env",
    })
}

fn calls_target(snip: &[u8], snip_va: u64, env_va: u64) -> bool {
    snip.windows(5).enumerate().any(|(index, window)| {
        if window[0] != 0xE8 {
            return false;
        }
        let disp = i32::from_le_bytes([window[1], window[2], window[3], window[4]]);
        snip_va
            .wrapping_add((index + 5) as u64)
            .wrapping_add(i64::from(disp) as u64)
            == env_va
    })
}

fn skip_x64_nops(data: &[u8], mut pos: usize) -> usize {
    loop {
        if data.get(pos) == Some(&0x90) {
            pos += 1;
        } else if data.get(pos..pos + 2) == Some(&[0x66, 0x90]) {
            pos += 2;
        } else if data.get(pos) == Some(&0x0F) && data.get(pos + 1) == Some(&0x1F) {
            let Some(&modrm) = data.get(pos + 2) else {
                break;
            };
            let mut length = 3;
            let mode = modrm >> 6;
            if mode != 3 && (modrm & 7) == 4 {
                length += 1;
            }
            length += match mode {
                1 => 1,
                2 => 4,
                _ => 0,
            };
            pos += length;
        } else {
            break;
        }
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x64_site_detects_stock_and_patched_and_refuses_mixed() {
        let mut snip = vec![0xB9, 0x01, 0x00, 0x00, 0x00, 0x90, 0xE8, 0x10, 0x00, 0x00, 0x00];
        let snip_va = 0x401000u64;
        let env_va = snip_va + 11 + 0x10;
        let stock = x64_site(&snip, 0x100, snip_va, env_va).expect("stock site");
        assert_eq!(stock.state, State::Stock);
        assert_eq!(stock.offset, 0x100);
        assert_eq!(stock.bytes, X64_PATCH);

        snip[1] = 0x00;
        let patched = x64_site(&snip, 0x100, snip_va, env_va).expect("patched site");
        assert_eq!(patched.state, State::Patched);

        let err = finalize(vec![stock, patched]).expect_err("mixed sites refused");
        assert!(err.contains("смешаны"), "{err}");
    }

    #[test]
    fn calls_target_checks_relative_call_target_va() {
        let snip = [0x90, 0xE8, 0x04, 0x00, 0x00, 0x00, 0x90];
        assert!(calls_target(&snip, 0x1000, 0x100A));
        assert!(!calls_target(&snip, 0x1000, 0x100B));
    }
}
