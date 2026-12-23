//! Adaptive free-tier and selected-tier gate analysis for Go binaries.

use crate::patcher::gopclntab::{self, Arch, FuncRange};

mod arm64;
mod x64;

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

pub(super) enum Outcome {
    Stock {
        offset: usize,
        patch: Vec<u8>,
        label: &'static str,
    },
    Patched {
        offset: usize,
    },
    Missing,
    Ambiguous,
    Corrupted,
}

const FREE_TIER_FUNCTIONS: &[&str] = &["checkFreeTierEligibility", "ValidateAndOnboardAccount"];

pub fn analyze(data: &[u8]) -> Analysis {
    let funcs = gopclntab::find_functions(data, FREE_TIER_FUNCTIONS);
    let mut analysis = Analysis::default();
    if funcs.is_empty() {
        return analysis;
    }
    let mut slices: Vec<(usize, Arch)> = Vec::new();
    for func in &funcs {
        let key = (func.slice, func.arch);
        if !slices.contains(&key) {
            slices.push(key);
        }
    }
    for (slice, arch) in slices {
        let group: Vec<&FuncRange> = funcs
            .iter()
            .filter(|func| func.slice == slice && func.arch == arch)
            .collect();
        analyze_slice(data, arch, &group, &mut analysis);
        if analysis.blocked {
            break;
        }
    }
    analysis
}

fn analyze_slice(data: &[u8], arch: Arch, funcs: &[&FuncRange], analysis: &mut Analysis) {
    let mut hits = Vec::new();
    for func in funcs {
        let outcome = match arch {
            Arch::X64 => x64::analyze_free_tier(data, func),
            Arch::Arm64 => arm64::analyze_free_tier(data, func),
            Arch::Unknown => Outcome::Missing,
        };
        match outcome {
            Outcome::Ambiguous | Outcome::Corrupted => {
                analysis.blocked = true;
                return;
            }
            Outcome::Missing => {}
            hit => hits.push(hit),
        }
    }
    if hits.len() > 1 {
        analysis.blocked = true;
        return;
    }
    if let Some(hit) = hits.pop() {
        record(analysis, hit);
        return;
    }
    let Some(func) = funcs
        .iter()
        .find(|func| func.name.ends_with("checkFreeTierEligibility"))
    else {
        return;
    };
    let outcome = match arch {
        Arch::X64 => x64::analyze_selected_tier(data, func),
        Arch::Arm64 => arm64::analyze_selected_tier(data, func),
        Arch::Unknown => Outcome::Missing,
    };
    match outcome {
        Outcome::Ambiguous | Outcome::Corrupted => analysis.blocked = true,
        Outcome::Missing => {}
        hit => record(analysis, hit),
    }
}

fn record(analysis: &mut Analysis, outcome: Outcome) {
    match outcome {
        Outcome::Stock {
            offset,
            patch,
            label,
        } => analysis.stock.push(Finding {
            offset,
            bytes: patch,
            label,
        }),
        Outcome::Patched { offset } => analysis.patched.push(offset),
        Outcome::Missing | Outcome::Ambiguous | Outcome::Corrupted => {}
    }
}
