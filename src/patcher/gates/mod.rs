//! Semantic and signature-based Go eligibility gate analyzers for `agy` and
//! `language_server`.

mod freetier;
mod region;
pub mod unified;
pub mod unified_cli;

use crate::patcher::gopclntab::{self, Arch};

const ARM64_STOCK: &[u8] = &[0x02, 0x20, 0x40, 0x39];
const ARM64_REG0: [u8; 8] = [0x01, 0x21, 0x41, 0x61, 0x81, 0xA1, 0xC1, 0xE1];
const ARM64_REG4: [u8; 8] = [0x00, 0x20, 0x40, 0x60, 0x80, 0xA0, 0xC0, 0xE0];

const REGION_FUNCTIONS: &[&str] = &[
    "checkFreeTierEligibility",
    "ValidateAndOnboardAccount",
    "checkConsumerPlanEligibility",
];

/// Patch classification for Go eligibility gates in one binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    Stock,
    Partial,
    Patched,
    Unsupported,
}

/// An adaptive or semantic branch rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchPatch {
    pub offset: usize,
    pub len: u8,
    pub bytes: [u8; 6],
    pub label: &'static str,
}

/// One concrete binary edit derived by the gate analyzers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Arm64(usize),
    X64Long(usize),
    X64Backend(usize),
    Adaptive(BranchPatch),
    UnifiedLogin { offset: usize, arch: Arch },
}

impl Gate {
    pub fn offset(self) -> usize {
        match self {
            Gate::Arm64(offset)
            | Gate::X64Long(offset)
            | Gate::X64Backend(offset)
            | Gate::UnifiedLogin { offset, .. } => offset,
            Gate::Adaptive(patch) => patch.offset,
        }
    }

    pub fn patched(self) -> ([u8; 8], usize) {
        match self {
            Gate::Arm64(_) => ([0x22, 0x00, 0x80, 0x52, 0, 0, 0, 0], 4),
            Gate::X64Long(_) | Gate::X64Backend(_) => ([0x90, 0x90, 0x90, 0x90, 0, 0, 0, 0], 4),
            Gate::Adaptive(patch) => {
                let mut bytes = [0u8; 8];
                let len = usize::from(patch.len).min(6);
                bytes[..len].copy_from_slice(&patch.bytes[..len]);
                (bytes, len)
            }
            Gate::UnifiedLogin { arch, .. } => {
                let source = unified::patch_bytes(arch).unwrap_or(&[]);
                let mut bytes = [0u8; 8];
                let len = source.len().min(8);
                bytes[..len].copy_from_slice(&source[..len]);
                (bytes, len)
            }
        }
    }

    pub fn name(self, data: &[u8]) -> &'static str {
        match self {
            Gate::Arm64(_) => "arm64",
            Gate::X64Long(_) => "x86_64",
            Gate::X64Backend(offset) => {
                if data.get(offset + 10..offset + 13) == Some(&[0x48, 0x89, 0xC8]) {
                    "x86_64-backend"
                } else {
                    "x86_64-plan"
                }
            }
            Gate::Adaptive(patch) => patch.label,
            Gate::UnifiedLogin { arch, .. } => match arch {
                Arch::X64 => "x86_64-unified-login",
                Arch::Arm64 => "arm64-unified-login",
                Arch::Unknown => "unified-login",
            },
        }
    }
}

/// Aggregated result of running every gate analyzer on a binary.
#[derive(Debug, Default)]
pub struct GateSet {
    pub stock: Vec<Gate>,
    pub patched: bool,
    pub blocked: bool,
    pub error: Option<String>,
}

/// Collects every unpatched gate plus whether any gate is already patched.
pub fn collect_gates(data: &[u8]) -> GateSet {
    let mut stock = fixed_stock_gates(data);
    let fixed_patched = !patched_gates(data).is_empty();
    let free = freetier::analyze(data);
    let semantic = region::analyze(data);
    if !free.blocked {
        for finding in free.stock {
            stock.push(adaptive_gate(finding.offset, &finding.bytes, finding.label));
        }
    }
    if !semantic.blocked {
        for finding in semantic.stock {
            stock.push(adaptive_gate(finding.offset, &finding.bytes, finding.label));
        }
    }
    let unified_res = unified::detect(data);
    let unified_patched = matches!(
        &unified_res,
        Ok(finding) if finding.state == unified::State::Patched
    );
    if let Ok(finding) = &unified_res {
        if finding.state == unified::State::Stock {
            stock.push(Gate::UnifiedLogin {
                offset: finding.offset,
                arch: finding.arch,
            });
        }
    }
    let cli_env = unified_cli::analyze(data);
    let error = unified_res
        .as_ref()
        .err()
        .cloned()
        .or_else(|| cli_env.as_ref().err().cloned());
    let cli_patched = cli_env
        .as_ref()
        .is_ok_and(|analysis| !analysis.patched.is_empty());
    if let Ok(analysis) = &cli_env {
        for site in &analysis.stock {
            stock.push(adaptive_gate(site.offset, &site.bytes, site.label));
        }
    }
    stock.sort_by_key(|gate| gate.offset());
    stock.dedup_by_key(|gate| gate.offset());
    let patched = fixed_patched
        || unified_patched
        || cli_patched
        || (!free.blocked && !free.patched.is_empty())
        || (!semantic.blocked && !semantic.patched.is_empty());
    GateSet {
        stock,
        patched,
        blocked: free.blocked || semantic.blocked || unified_res.is_err() || cli_env.is_err(),
        error,
    }
}

/// Classifies the combined Go gate state of `data`.
pub fn classify_state(data: &[u8]) -> GateState {
    let set = collect_gates(data);
    if set.error.is_some() {
        return GateState::Unsupported;
    }
    if !set.stock.is_empty() && set.patched {
        GateState::Partial
    } else if !set.stock.is_empty() {
        GateState::Stock
    } else if set.patched {
        GateState::Patched
    } else {
        GateState::Unsupported
    }
}

/// Applies every gate patch in place to `buf`.
pub fn apply_gates(buf: &mut [u8], gates: &[Gate]) -> Result<usize, String> {
    for gate in gates {
        let offset = gate.offset();
        let (bytes, len) = gate.patched();
        let Some(slot) = offset
            .checked_add(len)
            .and_then(|end| buf.get_mut(offset..end))
        else {
            return Err("смещение сигнатуры выходит за границы файла".to_owned());
        };
        slot.copy_from_slice(&bytes[..len]);
    }
    Ok(gates.len())
}

fn adaptive_gate(offset: usize, bytes_in: &[u8], label: &'static str) -> Gate {
    let mut bytes = [0u8; 6];
    let len = bytes_in.len().min(bytes.len());
    bytes[..len].copy_from_slice(&bytes_in[..len]);
    Gate::Adaptive(BranchPatch {
        offset,
        len: len as u8,
        bytes,
        label,
    })
}

fn fixed_stock_gates(data: &[u8]) -> Vec<Gate> {
    let gates = stock_gates_range(data, 0, data.len());
    if !gates.is_empty() {
        return gates;
    }
    let mut scoped = Vec::new();
    for function in gopclntab::find_functions(data, REGION_FUNCTIONS) {
        let mut found = stock_gates_range(data, function.start, function.end);
        scoped.append(&mut found);
    }
    scoped.sort_by_key(|gate| gate.offset());
    scoped.dedup_by_key(|gate| gate.offset());
    scoped
}

fn find_all_range(data: &[u8], needle: &[u8], from: usize, to: usize) -> Vec<usize> {
    if needle.is_empty() || from >= to || to > data.len() {
        return Vec::new();
    }
    memchr::memmem::find_iter(&data[from..to], needle)
        .map(|pos| from + pos)
        .collect()
}

fn stock_gates_range(data: &[u8], from: usize, to: usize) -> Vec<Gate> {
    let to = to.min(data.len());
    let mut gates = Vec::new();
    if from >= to {
        return gates;
    }
    let p12 = [0x02, 0x22, 0x42, 0x62, 0x82, 0xA2, 0xC2, 0xE2];
    for position in find_all_range(data, ARM64_STOCK, from, to) {
        if position < from + 8 || position + 12 > to {
            continue;
        }
        let start = position - 8;
        let valid = ARM64_REG0.contains(&data[start])
            && data[start + 3] == 0xB5
            && ARM64_REG4.contains(&data[start + 4])
            && data[start + 7] == 0xB4
            && p12.contains(&data[position + 4])
            && data[position + 6] < 8
            && data[position + 7] == 0x37
            && (0x94..=0x97).contains(&data[position + 11]);
        if valid {
            gates.push(Gate::Arm64(position));
        }
    }
    for position in find_all_range(data, &[0x48, 0x85, 0xC0, 0x0F, 0x84], from, to) {
        let start = position + 9;
        if start + 6 <= to
            && data.get(start..start + 4) == Some(&[0x80, 0x78, 0x08, 0x00])
            && data.get(start + 4..start + 6) == Some(&[0x0F, 0x85])
        {
            gates.push(Gate::X64Long(start));
        }
    }
    for position in find_all_range(data, &[0x48, 0x85, 0xC0, 0x0F, 0x85], from, to) {
        let start = position + 18;
        if start + 6 <= to
            && data.get(start..start + 4) == Some(&[0x80, 0x79, 0x08, 0x00])
            && data.get(start + 4..start + 6) == Some(&[0x0F, 0x85])
        {
            gates.push(Gate::X64Backend(start));
        }
    }
    gates.sort_by_key(|gate| gate.offset());
    gates.dedup_by_key(|gate| gate.offset());
    gates
}

fn patched_gates(data: &[u8]) -> Vec<Gate> {
    let mut gates = Vec::new();
    for position in memchr::memmem::find_iter(data, &[0x22, 0x00, 0x80, 0x52]) {
        if position >= 8
            && ARM64_REG0.contains(&data[position - 8])
            && data[position - 5] == 0xB5
            && ARM64_REG4.contains(&data[position - 4])
            && data[position - 1] == 0xB4
        {
            gates.push(Gate::Arm64(position));
        }
    }
    for position in memchr::memmem::find_iter(data, &[0x90, 0x90, 0x90, 0x90, 0x0F, 0x85]) {
        if position < 9 {
            continue;
        }
        let prefix = &data[position - 9..position - 4];
        if prefix == [0x48, 0x85, 0xC0, 0x0F, 0x84] {
            gates.push(Gate::X64Long(position));
        } else if prefix == [0x48, 0x85, 0xC9, 0x0F, 0x84] {
            gates.push(Gate::X64Backend(position));
        }
    }
    gates.sort_by_key(|gate| gate.offset());
    gates.dedup_by_key(|gate| gate.offset());
    gates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_x64_and_arm64_gates_patch_and_reclassify() {
        let mut x64 = vec![0u8; 32];
        x64[0..5].copy_from_slice(&[0x48, 0x85, 0xC0, 0x0F, 0x84]);
        x64[9..15].copy_from_slice(&[0x80, 0x78, 0x08, 0x00, 0x0F, 0x85]);
        let set = collect_gates(&x64);
        assert_eq!(set.stock.len(), 1);
        assert_eq!(classify_state(&x64), GateState::Stock);
        apply_gates(&mut x64, &set.stock).expect("apply x64");
        assert_eq!(&x64[9..13], &[0x90, 0x90, 0x90, 0x90]);
        assert_eq!(classify_state(&x64), GateState::Patched);

        let mut arm = vec![0u8; 24];
        arm[0] = 0x01;
        arm[3] = 0xB5;
        arm[4] = 0x00;
        arm[7] = 0xB4;
        arm[8..12].copy_from_slice(ARM64_STOCK);
        arm[12] = 0x02;
        arm[14] = 0x01;
        arm[15] = 0x37;
        arm[19] = 0x94;
        let arm_set = collect_gates(&arm);
        assert_eq!(arm_set.stock.len(), 1);
        apply_gates(&mut arm, &arm_set.stock).expect("apply arm64");
        assert_eq!(&arm[8..12], &[0x22, 0x00, 0x80, 0x52]);
        assert_eq!(classify_state(&arm), GateState::Patched);
    }
}
