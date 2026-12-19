# Project Reconnaissance Brief & Topology
> Updated on 2026-12-19 (synced past `v1.7.3` / `eb199d8`)
> Target: `C:\Portfolio\OpenAntigravity`

## 1. Project Identity & Stack Telemetry
- **Languages**: Rust (+ static HTML/CSS/JS site in `docs/`)
- **Discovered Entrypoints**: `src/main.rs`
- **Design System**: `DESIGN.md` (Precision Signal Gate)
- **Active AI Harnesses**: Codex & AGENTS.md

## 2. Earned Complexity Profile
- **Classified Tier**: **Tier 3 (Core Platform / Multi-tenant)**
- **Total Code Volume**: ~42,458 lines across 80 `src/*.rs` files (39,972 SLOC across 84 files per `qed explore`)
- **Code Density**: ~476 SLOC/file (Max nesting depth: 3)
- **Largest Source Files**: `src/network/proxy/mod.rs` (1,510 lines), `src/network/dns_forwarder/mod.rs` (1,488 lines), `src/core/update/mod.rs` (1,463 lines)
- **Recommended File Churn / Size Ceiling**: <= 1,500 lines

## 3. Pre-Q.E.D. Debt & Architectural Findings
- **Oversized Module Remediation**: Extracted `src/core/update/http.rs`, `src/network/proxy/ports.rs`, `src/network/dns_forwarder/heartbeat.rs`, and `src/gui/main_view/sections/{doctor,logs,overview,proxy}.rs` so primary modules stay below the 1,500-line ceiling.
- **Unwrap Audit**: Production `.unwrap()` calls in `src/patcher/ide.rs:586` and `build.rs:456,485` were removed, and all 54 test-only `QED015/RUST_UNWRAP` warnings were migrated to descriptive `.expect(...)` calls (`qed check`: 100% CLEAN, 0 warnings).

## 4. Anti-Duplication Atlas (Existing Helpers & Utilities)
> [!IMPORTANT]
> **SEARCH BEFORE YOU CREATE**: Reuse existing subsystems before writing new helpers.

- HTTP/TLS allowlisted JSON fetch: `crate::update::fetch_document`
- DNS-AI dynamic endpoint feed: `crate::network::resolvers::endpoints`
- Theme tokens, easing, WCAG contrast test: `src/gui/theme.rs`
- GUI widgets & route strip: `src/gui/widgets.rs`
- Journal filtering/copying: `src/gui/log_view.rs`

## 5. Verification Gate & Mechanical Enforcement
- **Test Runner**: `cargo test` (55 files with tests; 417+ passing)
- **Mechanical Verification Gate**: `qed check` (0 errors)
- **Full Health Check**: `qed doctor`

## 6. Mandatory Agent Flight Protocol (Mode A Invariant)
1. **Turn-0 Ambient Priming**: Always ground yourself in this brief before writing code.
2. **Zero Speculation**: Never assume contracts or APIs. Grep callers and trace runtime schemas.
3. **Reproduction First (Red -> Green)**: Write a failing reproduction test before modifying contracts.
4. **Root Cause Only**: No empty catch blocks, no arbitrary timeouts, no loose `any` casts.
5. **Empirical Gate**: Run `qed check` and `cargo test` in the terminal and provide real stdout as proof.
