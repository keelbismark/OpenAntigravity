use std::fs;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

#[cfg(test)]
use super::binary_inspect::{contains_subslice, inspect_file_stream};
pub use super::binary_inspect::{binary_targets, inspect_file, inspect_install, FileState, InstallState};

// Two edits are made to the native binaries, both same-length renames of a
// string literal. Same length means offsets, relocations and the PE layout are
// untouched, and the revert is byte-exact.
//
// 1. The protobuf field name `ineligible` (and `ineligible_tiers`) becomes a
//    same-length nonsense word. Both the descriptor and the matching Go struct
//    tag are rewritten, so they stay consistent; the JSON the client receives no
//    longer carries the field it gates on. This one is the patch - without it
//    nothing works, so a build where it does not match is a failure.
//
// 2. The environment variable the language server reads its proxy from is
//    renamed to a private name (`PROXY_VAR_*` below). This one is additive: a
//    build where it does not match still unlocks, it just has no local-proxy
//    route, so it is counted and reported, never fatal.
//
// The literals live inside obfstr! blocks so they don't show up as plain
// strings in this binary.

fn replace_all(data: &mut [u8], from: &[u8], to: &[u8]) -> usize {
    debug_assert_eq!(from.len(), to.len());
    if data.len() < from.len() || from.is_empty() {
        return 0;
    }
    let mut count = 0;
    let mut i = 0;
    let finder = memchr::memmem::Finder::new(from);
    while i < data.len() {
        match finder.find(&data[i..]) {
            Some(pos) => {
                let match_idx = i + pos;
                data[match_idx..match_idx + to.len()].copy_from_slice(to);
                count += 1;
                i = match_idx + from.len();
            }
            None => break,
        }
    }
    count
}

fn count_occurrences(data: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || data.len() < needle.len() {
        return 0;
    }
    memchr::memmem::Finder::new(needle).find_iter(data).count()
}

/// Writes the binary back atomically via a unique synced staged file and
/// optional macOS ad-hoc signing, killing the owning process only if busy.
fn write_binary_signed(bin_path: &Path, data: &[u8], sign: bool) -> Result<(), String> {
    let attempt = || -> Result<(), String> {
        let staged = crate::patcher::atomic::write_staged(bin_path, "bin", data)?;
        if sign {
            if let Err(err) = crate::patcher::resign::sign_staged(&staged) {
                let _ = fs::remove_file(&staged);
                return Err(err);
            }
        }
        crate::patcher::atomic::install(&staged, bin_path)
    };
    if attempt().is_ok() {
        return Ok(());
    }
    kill_holder(bin_path);
    thread::sleep(Duration::from_millis(500));
    attempt()
}

/// Kills whatever process holds `bin_path` open so the write can be retried.
/// Windows locks a running image; Linux does not (a rename-over succeeds while
/// the old inode keeps running), so this is a belt-and-braces retry helper there.
#[cfg(target_os = "windows")]
pub fn kill_holder(bin_path: &Path) {
    let file_name = bin_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let mut cmd = Command::new("taskkill");
    cmd.args(["/F", "/IM", &file_name])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::utils::no_window(&mut cmd).output().ok();
}

#[cfg(not(target_os = "windows"))]
pub fn kill_holder(bin_path: &Path) {
    let name = bin_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    if !name.is_empty() {
        Command::new("pkill")
            .args(["-f", &name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok();
    }
}

/// Where a patched copy of `target` is written before it is renamed over it.
#[cfg(test)]
pub(crate) fn temp_path(target: &Path) -> PathBuf {
    let mut tmp = target.as_os_str().to_os_string();
    tmp.push(format!(".{}{}", std::process::id(), TEMP_SUFFIX));
    PathBuf::from(tmp)
}

/// The tail every patch temp carries, so a directory scan can tell one from the
/// file it is a copy of.
pub(crate) const TEMP_SUFFIX: &str = ".agtmp";

/// Removes the patch temps a writer killed mid-write left beside `target` -
/// `<target>.<pid>.agtmp`, and the single `<target>.agtmp` builds before D27
/// used. A shared name was overwritten by the next write; one per process is
/// not, and the relay is `taskkill`ed on every upgrade, possibly mid-patch.
///
/// Only temps older than any write takes: a younger one may be another
/// patcher's, being written this second.
pub(crate) fn sweep_stale_temps(target: &Path) {
    const STALE: Duration = Duration::from_secs(10 * 60);
    let (Some(dir), Some(name)) = (target.parent(), target.file_name().and_then(|n| n.to_str()))
    else {
        return;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{}.", name);
    for entry in entries.flatten() {
        let file = entry.file_name();
        let Some(file) = file.to_str() else { continue };
        if !(file.starts_with(&prefix) && file.ends_with(TEMP_SUFFIX)) {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE);
        if stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Temp-on-same-dir + rename. The temp sits beside the target so the rename is a
/// same-volume move (atomic), not a cross-volume copy.
///
/// The temp is named per process. Up to three patchers can meet on one file -
/// the relay's watchdog thread, the standalone watchdog task and the window's
/// auto-patch (D27) - and with one shared name a second writer truncating the
/// temp while the first renamed it over the target could leave a torn 150 MB
/// binary in place. Separate temps make every rename a whole file.
fn write_atomic(bin_path: &Path, data: &[u8]) -> std::io::Result<()> {
    sweep_stale_temps(bin_path);
    crate::patcher::atomic::write_atomic(bin_path, data).map_err(std::io::Error::other)
}

/// The field name rewrites stored in obfuscated literals.
#[cfg(test)]
pub(crate) fn field_signatures() -> ([u8; 10], [u8; 10]) {
    obfstr::obfstr! {
        let from = "ineligible";
        let to = "inexigible";
    }
    let mut f = [0u8; 10];
    let mut t = [0u8; 10];
    f.copy_from_slice(from.as_bytes());
    t.copy_from_slice(to.as_bytes());
    (f, t)
}

/// The original proxy variable name stored in an obfuscated literal.
pub(crate) fn proxy_var_original() -> [u8; 11] {
    obfstr::obfstr! {
        let proxy_from = "https_proxy";
    }
    let mut p = [0u8; 11];
    p.copy_from_slice(proxy_from.as_bytes());
    p
}

type RenamePair = (Vec<u8>, Vec<u8>);

/// All same-length eligibility/plan literal rename pairs stored via `obfstr!`.
pub(crate) fn rename_pairs() -> Vec<RenamePair> {
    obfstr::obfstr! {
        let ineligible_from = "ineligible";
        let ineligible_to = "inexigible";
        let lic_snake_from = "license_required";
        let lic_snake_to = "licenxe_required";
        let lic_camel_from = "licenseRequired";
        let lic_camel_to = "licenxeRequired";
    }
    vec![
        (
            ineligible_from.as_bytes().to_vec(),
            ineligible_to.as_bytes().to_vec(),
        ),
        (
            lic_snake_from.as_bytes().to_vec(),
            lic_snake_to.as_bytes().to_vec(),
        ),
        (
            lic_camel_from.as_bytes().to_vec(),
            lic_camel_to.as_bytes().to_vec(),
        ),
    ]
}

fn replace_pairs(data: &mut [u8], pairs: &[RenamePair], reverse: bool) -> usize {
    let mut total = 0;
    for (from, to) in pairs {
        if reverse {
            total += replace_all(data, to, from);
        } else {
            total += replace_all(data, from, to);
        }
    }
    total
}

fn count_pairs(data: &[u8], pairs: &[RenamePair], patched_side: bool) -> usize {
    pairs
        .iter()
        .map(|(from, to)| count_occurrences(data, if patched_side { to } else { from }))
        .sum()
}

fn rewrite(bin_path: &Path, from: &[u8], to: &[u8]) -> Result<usize, String> {
    let _lock = crate::patcher::atomic::Lock::acquire(bin_path)?;
    let data = fs::read(bin_path).map_err(|e| e.to_string())?;
    let mut patched = data.clone();
    let replaced = replace_all(&mut patched, from, to);
    if replaced == 0 {
        return if count_occurrences(&data, to) > 0 {
            Ok(0)
        } else {
            Err("Сигнатура не найдена".to_string())
        };
    }
    let is_native = crate::patcher::vendor::is_native_container(&data);
    if is_native {
        crate::patcher::resign::preflight(bin_path)?;
        crate::patcher::atomic::verify_unchanged(bin_path, &data)?;
        crate::patcher::pe::fixup_if_pe(&mut patched);
    }
    write_binary_signed(bin_path, &patched, is_native)?;
    if is_native {
        crate::patcher::resign::after_patch(bin_path, &data)?;
    }
    Ok(replaced)
}

fn apply_binary_patch(
    bin_path: &Path,
    data: &[u8],
    pairs: &[RenamePair],
    extra_proxy: bool,
) -> Result<(usize, usize, bool), String> {
    let gate_set = crate::patcher::gates::collect_gates(data);
    if let Some(error) = gate_set.error {
        return Err(error);
    }
    let stock_renames = count_pairs(data, pairs, false);
    let already_renames = count_pairs(data, pairs, true);
    let already_patched = already_renames > 0 || gate_set.patched;
    let is_native = crate::patcher::vendor::is_native_container(data);

    let mut proxy_count = 0usize;
    let mut patched = data.to_vec();
    let renamed = replace_pairs(&mut patched, pairs, false);
    if extra_proxy {
        let proxy_from = proxy_var_original();
        proxy_count = replace_all(&mut patched, PREV_PROXY_VAR.as_bytes(), PROXY_VAR_NEW.as_bytes())
            + replace_all(&mut patched, &proxy_from, PROXY_VAR_NEW.as_bytes());
    }
    let gates_applied = if gate_set.stock.is_empty() {
        0
    } else {
        crate::patcher::gates::apply_gates(&mut patched, &gate_set.stock)?
    };
    let total = renamed + gates_applied;

    if stock_renames == 0 && gate_set.stock.is_empty() {
        if already_patched {
            if proxy_count > 0 {
                let _ = write_atomic(bin_path, &patched);
            }
            return Ok((0, proxy_count, true));
        }
        if gate_set.blocked {
            return Err(
                "Обнаружена неоднозначная форма шлюза; файл оставлен без изменений".to_owned(),
            );
        }
        return Err("Сигнатура не найдена".to_string());
    }

    if is_native && !already_patched {
        crate::patcher::vendor::verify(bin_path, data)?;
    }
    if is_native {
        crate::patcher::resign::preflight(bin_path)?;
        crate::patcher::atomic::verify_unchanged(bin_path, data)?;
        if !already_patched {
            crate::patcher::binary_backup::remember(bin_path, data)?;
        }
        crate::patcher::pe::fixup_if_pe(&mut patched);
    }
    write_binary_signed(bin_path, &patched, is_native)?;
    if is_native {
        crate::patcher::resign::after_patch(bin_path, data)?;
        let verify_state = inspect_file(bin_path);
        let verify_gates = fs::read(bin_path)
            .ok()
            .map(|after| crate::patcher::gates::collect_gates(&after));
        let ok_literals =
            stock_renames == 0 || matches!(verify_state, FileState::Patched);
        let ok_gates = gate_set.stock.is_empty()
            || verify_gates
                .as_ref()
                .is_some_and(|g| g.stock.is_empty() && g.error.is_none());
        if !ok_literals || !ok_gates {
            let rolled_back = write_binary_signed(bin_path, data, is_native).is_ok();
            if rolled_back {
                crate::patcher::resign::after_restore(bin_path);
            }
            return Err(format!(
                "Проверка после патча не прошла{}",
                if rolled_back {
                    "; оригинал восстановлен"
                } else {
                    "; откат не удался"
                }
            ));
        }
    }
    Ok((total, proxy_count, already_patched))
}

pub fn patch_binary(_inst: &Path, bin_path: &Path) -> Result<usize, String> {
    let _lock = crate::patcher::atomic::Lock::acquire(bin_path)?;
    let data = fs::read(bin_path).map_err(|e| e.to_string())?;
    let pairs = rename_pairs();
    let (total, _, _) = apply_binary_patch(bin_path, &data, &pairs, false)?;
    Ok(total)
}

pub fn unpatch_binary(bin_path: &Path) -> Result<usize, String> {
    let _lock = crate::patcher::atomic::Lock::acquire(bin_path)?;
    let mut data = fs::read(bin_path).map_err(|e| e.to_string())?;
    let pairs = rename_pairs();
    let already_renames = count_pairs(&data, &pairs, true);
    let unified = crate::patcher::gates::unified::detect(&data).ok();
    let unified_patched = unified
        .as_ref()
        .is_some_and(|f| f.state == crate::patcher::gates::unified::State::Patched);
    if let Ok(true) = crate::patcher::binary_backup::restore_verified(bin_path, write_binary_signed)
    {
        return Ok(already_renames + usize::from(unified_patched));
    }
    let mut reverted = replace_pairs(&mut data, &pairs, true);
    if let Some(finding) =
        unified.filter(|f| f.state == crate::patcher::gates::unified::State::Patched)
    {
        if let Some(stock) = crate::patcher::gates::unified::stock_bytes(finding.arch) {
            let slot = finding
                .offset
                .checked_add(stock.len())
                .and_then(|end| data.get_mut(finding.offset..end));
            if let Some(slot) = slot {
                slot.copy_from_slice(stock);
                reverted += 1;
            }
        }
    }
    if reverted == 0 {
        return if count_pairs(&data, &pairs, false) > 0 {
            Ok(0)
        } else {
            Err("Сигнатура не найдена".to_string())
        };
    }
    let is_native = crate::patcher::vendor::is_native_container(&data);
    if is_native {
        crate::patcher::pe::fixup_if_pe(&mut data);
    }
    write_binary_signed(bin_path, &data, is_native)?;
    if is_native {
        crate::patcher::resign::after_restore(bin_path);
    }
    Ok(reverted)
}

/// The name the patched language server reads its proxy URL from, in place of
/// the standard lower-case `https_proxy`.
///
/// **Why this exists.** The local gate proxy is only useful if the language
/// server points at it, and the only channel a Go program offers is a proxy
/// variable in its environment. Nothing spawns the server for us - the IDE and
/// the Desktop shell do - so up to `2.11.0_4` the tool wrote `HTTPS_PROXY` into
/// the *user* environment, and every program on the machine that honours it
/// went through `127.0.0.1:53129` as well: shells, git, npm, package managers.
/// That breadth is what D14 accepted as a cost and what the owner rejected on
/// 2026-09-07 ("мешает в системе"). It is also what made a dead listener a
/// machine-wide outage (G20, G31) rather than an Antigravity one.
///
/// **Why a rename is the whole fix.** `golang.org/x/net/http/httpproxy` reads
/// `getEnvAny("HTTPS_PROXY", "https_proxy")` - two literals, both present in the
/// binary, and the language server carries a second copy of the pair in its own
/// code. Renaming the **lower-case** one hands this tool a channel that nothing
/// else on the machine reads. Windows environment lookups are case-insensitive
/// (`GetEnvironmentVariable`), so the upper-case literal still answers for either
/// spelling and a user's own `HTTPS_PROXY` keeps working untouched.
///
/// **Measured, not assumed** (`tools/proxyvar_probe.py`, 2026-09-07, LS 1.11.0).
/// The server logs the proxy it dialled per request, so all five runs are read
/// off `cloudcode-pa.googleapis.com` itself rather than off whichever telemetry
/// client happened to fire first:
///
/// | binary  | variables set              | gate host went via |
/// |---------|----------------------------|--------------------|
/// | stock   | `HTTPS_PROXY`              | that proxy         |
/// | stock   | `OAG_GATEWAY`              | direct - inert     |
/// | patched | `OAG_GATEWAY`              | **ours**           |
/// | patched | `HTTPS_PROXY`              | theirs - unbroken  |
/// | patched | both                       | **ours**           |
///
/// The last row corrects the reasoning this was built on. The order in
/// `getEnvAny` suggested `HTTPS_PROXY` would win when both are set; it does not,
/// because the copy that actually resolves the gate client's proxy consults the
/// lower-case name first. So the rename does not merely add a channel, it takes
/// **precedence** over a proxy the user set. That makes `foreign_proxy` load
/// bearing rather than cosmetic: `reconcile_gate_proxy` and `ensure_proxy_env`
/// must remove ours whenever one of theirs appears, and both do.
///
/// On Linux, where the environment is case-sensitive, a user who sets *only* the
/// lower-case `https_proxy` loses it inside the language server. That is the one
/// accepted regression.
///
/// Same length as the name it replaces, so this is the same class of edit as the
/// eligibility rename: no relocation moves, no size change, byte-exact revert.
pub const PROXY_VAR_NEW: &str = "OAG_GATEWAY";

/// The name the previous generation renamed the literal to, and what a machine
/// upgrading from it still carries inside its patched language server. Same
/// length by design, so moving it onto [`PROXY_VAR_NEW`] is the same byte-exact
/// edit in place - see `patch_proxy_var`, which does exactly that before it
/// looks for the original name at all.
pub const PREV_PROXY_VAR: &str = crate::platform::legacy::LS_GATEWAY_VAR;

/// Points the language server's proxy lookup at [`PROXY_VAR_NEW`].
///
/// Additive, so unlike `patch_binary` a miss is not fatal - `Ok(0)` when the
/// binary is already renamed, `Err` only when none of the three names is
/// present, which callers report rather than treat as a failed patch.
///
/// The first rewrite is the one that matters on upgrade: a binary the previous
/// generation patched holds *its* name, not the original, so without this the
/// tool would write a variable no process reads and the local-proxy route would
/// stop working with nothing on screen to say why.
pub fn patch_proxy_var(bin_path: &Path) -> Result<usize, String> {
    let mut written = rewrite(bin_path, PREV_PROXY_VAR.as_bytes(), PROXY_VAR_NEW.as_bytes())
        .unwrap_or(0);
    let old_bytes = proxy_var_original();
    written += rewrite(bin_path, &old_bytes, PROXY_VAR_NEW.as_bytes())?;
    Ok(written)
}

/// Puts the standard name back.
///
/// The previous generation's name is mapped back too, so a revert is complete
/// on a machine that upgraded without ever running this build's patcher.
pub fn unpatch_proxy_var(bin_path: &Path) -> Result<usize, String> {
    let old_bytes = proxy_var_original();
    let mut written = rewrite(bin_path, PROXY_VAR_NEW.as_bytes(), &old_bytes).unwrap_or(0);
    written += rewrite(bin_path, PREV_PROXY_VAR.as_bytes(), &old_bytes).unwrap_or(0);
    Ok(written)
}

/// What re-patching one binary found. The background watchdog needs to tell
/// these four apart where menu 1 only needs success/failure:
///
/// - `SignatureMissing` is deliberately distinct from `Failed`. A signature
///   that is simply gone means a new or broken build this patcher does not
///   understand, and the right thing is to **leave it alone** so Antigravity
///   launches and shows its own error - that is the user's cue to fetch a newer
///   patcher. A `Failed` is transient (the file was locked mid-update) and is
///   worth retrying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepatchOutcome {
    /// Already patched; nothing was done.
    AlreadyPatched,
    /// Was reverted (typically by an app auto-update) and is now patched again.
    Repatched(usize),
    /// The signature is absent - do not touch it, let the app show its error.
    SignatureMissing,
    /// A transient failure, usually a file locked mid-update. Retry later.
    Failed(String),
}

/// Re-applies the rename to a binary that may have been reverted by an update.
///
/// Unlike `patch_binary`, this never conflates "nothing to patch because the
/// signature is gone" with "already patched": that distinction is the whole
/// point of the watchdog. `write_binary` still kills a process holding the file
/// open and retries, so a running-but-unpatched Language Server is replaced in
/// the same step - which is what enforces "no unpatched server keeps running"
/// without ever touching the editor shell.
pub fn repatch_if_needed(bin_path: &Path) -> RepatchOutcome {
    let _lock = match crate::patcher::atomic::Lock::acquire(bin_path) {
        Ok(lock) => lock,
        Err(e) => return RepatchOutcome::Failed(e),
    };
    let data = match fs::read(bin_path) {
        Ok(d) => d,
        Err(e) => return RepatchOutcome::Failed(e.to_string()),
    };
    let pairs = rename_pairs();
    match apply_binary_patch(bin_path, &data, &pairs, true) {
        Ok((0, _, true)) => RepatchOutcome::AlreadyPatched,
        Ok((n, _, _)) => RepatchOutcome::Repatched(n),
        Err(e) if e.contains("Сигнатура") => RepatchOutcome::SignatureMissing,
        Err(e) => RepatchOutcome::Failed(e),
    }
}

/// Native binaries that carry the eligibility check, for a given install root.
/// Closes Antigravity before a patch run.
///
/// Silent: the only caller left is the window's worker thread, which has no
/// console to print to and reports the step in the log pane itself. The one
/// second afterwards is functional, not cosmetic — `taskkill` returns before the
/// image handle is actually released.
pub fn kill_affected_processes() {
    kill_platform_processes();
    thread::sleep(Duration::from_millis(1000));
}

/// Only the processes that carry the patched proxy variable. The editor shell
/// is deliberately absent: unsaved work lives there, and killing it loses it.
pub fn language_server_images() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["language_server.exe", "language_server_windows_x64.exe"]
    }
    #[cfg(not(target_os = "windows"))]
    {
        &[
            "language_server",
            "language_server_linux_x64",
            "language_server_darwin_arm64",
        ]
    }
}

/// Restarts the Language Server so it inherits a newly written `OAG_GATEWAY`.
/// The IDE respawns a crashed language server by itself; this only closes that
/// child, never the editor. Returns the number of processes it asked to stop.
pub fn restart_language_servers() -> usize {
    let mut stopped = 0;
    for name in language_server_images() {
        #[cfg(target_os = "windows")]
        let stopped_one = {
            let mut cmd = Command::new("taskkill");
            cmd.args(["/F", "/IM", name])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            crate::utils::no_window(&mut cmd).status().is_ok_and(|s| s.success())
        };
        #[cfg(not(target_os = "windows"))]
        let stopped_one = Command::new("pkill")
            .args(["-f", name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if stopped_one {
            stopped += 1;
        }
    }
    stopped
}

/// Stops the language server / CLI so their files can be replaced. Never the
/// editor shell itself - that would lose the user's unsaved work (D9).
#[cfg(target_os = "windows")]
pub fn kill_platform_processes() {
    let processes = [
        "Antigravity CLI.exe",
        "agy.exe",
        "language_server.exe",
        "language_server_windows_x64.exe",
    ];
    for p in processes.iter() {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/F", "/IM", p])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::utils::no_window(&mut cmd).output().ok();
    }
}

/// The Linux/macOS side. The language server is the process holding the file
/// open; it is matched by the binary's basename via `pkill -f` so whatever the
/// platform suffix is (`language_server_linux_x64`), it is caught. The `agy` CLI
/// and the two language-server basenames are killed; the editor shell is left
/// running, same rule as Windows.
#[cfg(not(target_os = "windows"))]
pub fn kill_platform_processes() {
    // -f matches against the whole command line, so a full install path still
    // matches; the patterns are the binary basenames the patcher targets.
    let patterns = ["language_server", "/agy"];
    for pat in patterns.iter() {
        Command::new("pkill")
            .args(["-f", pat])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok();
    }
}

/// Outcome of patching the native binaries of one install.
pub struct BinarySummary {
    /// Binaries that are now in the patched state (freshly patched or already so).
    pub ok: usize,
    /// Binaries where the signature could not be found or written.
    pub failed: usize,
    /// The last failure, so the caller can name it without this module printing.
    pub last_error: Option<String>,
    /// Binaries that now read the private proxy variable ([`PROXY_VAR_NEW`]).
    ///
    /// Tracked separately because it is the precondition for writing that
    /// variable at all: a build whose proxy literal this patcher does not
    /// recognise would otherwise get a variable no process ever reads, and the
    /// local-proxy route would be silently dead rather than reported.
    pub proxy_var: usize,
    /// True when a proxy-var rename failed for a reason that is **not** "the
    /// literal is not in this build".
    ///
    /// The two need telling apart because they need opposite advice. A missing
    /// literal means a new Antigravity this patcher does not understand: the
    /// user needs a newer version. A locked file - antivirus holding
    /// `language_server.exe`, a denied write - means "close Antigravity and run
    /// it again". Reporting the second as the first sends the user looking for
    /// an update that does not exist.
    pub proxy_var_retryable: bool,
}

impl BinarySummary {
    pub fn total(&self) -> usize {
        self.ok + self.failed
    }
}

pub fn patch_all_binaries(inst: &Path) -> BinarySummary {
    let mut summary = BinarySummary {
        ok: 0,
        failed: 0,
        last_error: None,
        proxy_var: 0,
        proxy_var_retryable: false,
    };
    let pairs = rename_pairs();
    for bin in binary_targets(inst) {
        let label = bin
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // Single atomic pass: eligibility literals, Go gates, and proxy-var rename
        // all ride in one read, PE fixup, write, resign, and read-back verification.
        let lock = match crate::patcher::atomic::Lock::acquire(&bin) {
            Ok(l) => l,
            Err(e) => {
                summary.failed += 1;
                summary.proxy_var_retryable = true;
                summary.last_error = Some(format!("{}: {}", label, e));
                continue;
            }
        };
        let data = match fs::read(&bin) {
            Ok(d) => d,
            Err(e) => {
                summary.failed += 1;
                summary.proxy_var_retryable = true;
                summary.last_error = Some(format!("{}: {}", label, e));
                continue;
            }
        };
        match apply_binary_patch(&bin, &data, &pairs, true) {
            Ok((_, proxy_rewrites, _)) => {
                summary.ok += 1;
                if proxy_rewrites > 0 || memchr::memmem::find(&data, PROXY_VAR_NEW.as_bytes()).is_some()
                {
                    summary.proxy_var += 1;
                }
            }
            Err(e) => {
                summary.failed += 1;
                summary.last_error = Some(format!("{}: {}", label, e));
                drop(lock);
                match patch_proxy_var(&bin) {
                    Ok(_) => summary.proxy_var += 1,
                    Err(pe) if !pe.contains("Сигнатура") => summary.proxy_var_retryable = true,
                    Err(_) => {}
                }
            }
        }
    }
    summary
}

/// Reverses the binary patch so an install can be returned to stock without
/// reinstalling.
/// Reverts every native binary of one install and reports each outcome.
///
/// Returns results rather than a count, and prints nothing: a count cannot say
/// that one file failed, and the caller used to read "reverted 1 of 2" as a
/// clean revert. The window has no console for the difference to appear on
/// either.
pub type UnpatchBinaryOutcome = (String, Result<usize, String>);

pub fn unpatch_all_binaries(inst: &Path) -> Vec<UnpatchBinaryOutcome> {
    let mut results = Vec::new();
    for bin in binary_targets(inst) {
        let label = bin
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // The proxy rename first: it is the one that stops the binary reading
        // our variable, and a revert that failed halfway should at least leave
        // the language server on the stock proxy channel. Silent - a build that
        // never carried it is not an error to report.
        unpatch_proxy_var(&bin).ok();
        results.push((label, unpatch_binary(&bin)));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Restarting the in-process route must never close the editor itself.
    #[test]
    fn language_server_restart_never_targets_the_editor() {
        let images = language_server_images();
        assert!(!images.is_empty());
        for name in images {
            let low = name.to_ascii_lowercase();
            assert!(low.contains("language_server"), "{name}");
            assert!(!low.contains("antigravity"), "{name}");
            assert!(!low.contains("code"), "{name}");
        }
    }

    /// What this machine's installs look like right now, read-only.
    ///
    /// The one question a new Antigravity release asks: are both renames still
    /// there to make? `SignatureMissing` on a fresh install means the proto
    /// field moved and the patcher needs a new signature before the version is
    /// shipped (kb/patch.md); `Unpatched` means it is simply not applied yet.
    /// Reads and prints, asserts nothing about the answer - all four states are
    /// legitimate depending on what the user has done.
    ///
    ///     cargo test inspects_the_installs_on_this_machine -- --ignored --nocapture
    #[test]
    #[ignore = "reads the real installs on this machine; run with --ignored"]
    fn inspects_the_installs_on_this_machine() {
        let installs = crate::discover_installs_fast();
        println!("установок найдено: {}", installs.len());
        for install in &installs {
            println!(
                "\n{} — {}",
                crate::install_label(install),
                install.display()
            );
            for (path, state) in inspect_install(install).files {
                // The second rename is not part of `FileState` (it is not what
                // decides eligibility), and it is the half a new build is just
                // as free to move. Read straight off the bytes.
                let bytes = fs::read(&path).unwrap_or_default();
                let proxy = if contains_subslice(&bytes, PROXY_VAR_NEW.as_bytes()) {
                    "OAG_GATEWAY"
                } else if contains_subslice(&bytes, &proxy_var_original()) {
                    "не переименован"
                } else {
                    "ЛИТЕРАЛА НЕТ"
                };
                println!(
                    "  {:?}  прокси-переменная: {}  — {}",
                    state,
                    proxy,
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
            }
        }
    }

    #[test]
    fn replaces_every_occurrence() {
        let mut data = b"xxineligibleyyineligible".to_vec();
        assert_eq!(replace_all(&mut data, b"ineligible", b"inexigible"), 2);
        assert_eq!(&data, b"xxinexigibleyyinexigible");
    }

    #[test]
    fn matches_at_the_very_end_of_the_buffer() {
        // The previous implementation used `0..len - needle.len()`, which
        // silently skipped a match sitting at the last possible offset.
        let mut data = b"padineligible".to_vec();
        assert_eq!(replace_all(&mut data, b"ineligible", b"inexigible"), 1);
        assert_eq!(&data, b"padinexigible");
    }

    #[test]
    fn contains_subslice_handles_empty_short_and_boundary_matches() {
        assert!(contains_subslice(b"", b""));
        assert!(contains_subslice(b"abc", b""));
        assert!(!contains_subslice(b"ab", b"abc"));
        assert!(contains_subslice(b"xxineligible", b"ineligible"));
        assert!(!contains_subslice(b"xxineligibl", b"ineligible"));
    }

    #[test]
    fn inspect_file_stream_finds_signatures_across_chunk_boundary() {
        let dir = std::env::temp_dir().join(format!("oag_bin_stream_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let (unpatched, patched) = field_signatures();

        let mut bytes_unpatched = vec![0xAA; 12];
        bytes_unpatched.extend_from_slice(&unpatched);
        bytes_unpatched.extend_from_slice(&[0xBB; 12]);
        let path_u = dir.join("unpatched.bin");
        fs::write(&path_u, &bytes_unpatched).expect("write unpatched");
        assert_eq!(inspect_file_stream(&path_u, 16), FileState::Unpatched);

        let mut bytes_patched = vec![0xAA; 13];
        bytes_patched.extend_from_slice(&patched);
        bytes_patched.extend_from_slice(&[0xBB; 12]);
        let path_p = dir.join("patched.bin");
        fs::write(&path_p, &bytes_patched).expect("write patched");
        assert_eq!(inspect_file_stream(&path_p, 16), FileState::Patched);

        let path_m = dir.join("missing.bin");
        fs::write(&path_m, vec![0xCC; 40]).expect("write missing");
        assert_eq!(inspect_file_stream(&path_m, 16), FileState::SignatureMissing);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shorter_than_needle_is_not_a_panic() {
        let mut data = b"abc".to_vec();
        assert_eq!(replace_all(&mut data, b"ineligible", b"inexigible"), 0);
        assert_eq!(count_occurrences(&data, b"ineligible"), 0);
    }

    /// The watchdog's four outcomes, on real files. The signature strings are
    /// obfuscated in the binary but plain here in the test fixtures - the point
    /// is the classification, not the literals.
    #[test]
    fn repatch_classifies_each_case() {
        let dir = std::env::temp_dir().join("oag_repatch_test");
        fs::create_dir_all(&dir).expect("temp dir");

        // Reverted by an update: contains the original field name → re-patched.
        let reverted = dir.join("reverted.bin");
        fs::write(&reverted, b"..ineligible..ineligible..").unwrap();
        assert_eq!(repatch_if_needed(&reverted), RepatchOutcome::Repatched(2));
        // And now it reads back as patched, so a second pass is a no-op.
        assert_eq!(repatch_if_needed(&reverted), RepatchOutcome::AlreadyPatched);

        // A build whose signature is gone entirely: left untouched on purpose.
        let unknown = dir.join("unknown.bin");
        fs::write(&unknown, b"a totally different binary layout").unwrap();
        assert_eq!(
            repatch_if_needed(&unknown),
            RepatchOutcome::SignatureMissing
        );
        // Crucially it was NOT modified - the app must run and show its error.
        assert_eq!(
            fs::read(&unknown).unwrap(),
            b"a totally different binary layout"
        );

        // A path that does not exist is a failure, not a missing signature:
        // "retry", never "give up and hide the error".
        match repatch_if_needed(&dir.join("nope.bin")) {
            RepatchOutcome::Failed(_) => {}
            other => panic!("expected Failed, got {:?}", other),
        }

        fs::remove_dir_all(&dir).ok();
    }

    /// End-to-end check against the installed Language Server: patch a copy,
    /// confirm the signature is found, the file size is untouched and the
    /// revert is byte-exact. Heavy (copies ~140 MB), so run it explicitly:
    ///   cargo test --bin open_antigravity -- --ignored
    ///
    /// The copy is reverted to stock first. Any machine that has actually run
    /// this tool has an already-patched Language Server, and without that step
    /// the test only ever passed on a pristine install - which is the machine
    /// least likely to be running it.
    #[test]
    #[ignore]
    fn patches_and_reverts_the_installed_language_server() {
        let Ok(local) = std::env::var("LOCALAPPDATA") else {
            return;
        };
        let src = Path::new(&local)
            .join("Programs")
            .join("Antigravity")
            .join("resources")
            .join("bin")
            .join("language_server.exe");
        if !src.exists() {
            return;
        }

        let tmp = std::env::temp_dir().join("open_antigravity_ls_patch_test.exe");
        fs::copy(&src, &tmp).expect("copy language server");
        unpatch_proxy_var(&tmp).ok();
        unpatch_binary(&tmp).ok();
        let original = fs::read(&tmp).expect("read stock copy");
        assert!(
            count_occurrences(&original, b"ineligible") > 0,
            "could not get the copy back to stock"
        );

        let patched = patch_binary(Path::new(""), &tmp).expect("signature found");
        assert!(patched > 0, "no occurrences replaced");
        let after = fs::read(&tmp).expect("read patched");
        assert_eq!(after.len(), original.len(), "patch changed the file size");
        assert_eq!(count_occurrences(&after, b"ineligible"), 0);
        assert_eq!(count_occurrences(&after, b"inexigible"), patched);

        // The proxy channel, on the real Go binary: the lower-case literal that
        // `httpproxy.getEnvAny` reads second is renamed, the upper-case one it
        // reads first is left for the user, and nothing else moves.
        let proxied = patch_proxy_var(&tmp).expect("proxy literal found");
        assert!(proxied > 0, "no proxy literal replaced");
        let after = fs::read(&tmp).expect("read patched");
        assert_eq!(after.len(), original.len(), "proxy rename changed the size");
        assert_eq!(count_occurrences(&after, b"https_proxy"), 0);
        assert_eq!(
            count_occurrences(&after, b"HTTPS_PROXY"),
            count_occurrences(&original, b"HTTPS_PROXY"),
            "the user's own variable name must be untouched"
        );

        // Re-running must be a no-op, not an error.
        assert_eq!(patch_binary(Path::new(""), &tmp).expect("idempotent"), 0);
        assert_eq!(patch_proxy_var(&tmp).expect("idempotent"), 0);

        assert_eq!(unpatch_proxy_var(&tmp).expect("revert proxy"), proxied);
        assert_eq!(unpatch_binary(&tmp).expect("revert"), patched);
        assert_eq!(fs::read(&tmp).expect("read reverted"), original);

        let _ = fs::remove_file(&tmp);
    }

    /// The whole edit rests on the two names being the same length: a byte
    /// longer and every offset after it in a 150 MB PE moves. Cheap to assert,
    /// impossible to notice by eye when someone renames the variable.
    #[test]
    fn the_private_proxy_name_is_the_same_length_as_the_one_it_replaces() {
        assert_eq!(PROXY_VAR_NEW.len(), "https_proxy".len());
        // Upper-case `HTTPS_PROXY` stays untouched on purpose: it is looked up
        // first, so a proxy the user set themselves still wins (I54). The name
        // the tool writes is this same constant by definition
        // (`endpoint::PROXY_ENV_VAR`), so the two cannot drift apart.
        assert_ne!(PROXY_VAR_NEW, "HTTPS_PROXY");
        assert_ne!(PROXY_VAR_NEW, crate::endpoint::LEGACY_PROXY_ENV_VAR);
    }

    /// Both renames on one buffer, and back. The proxy rename must not disturb
    /// the eligibility one, and the revert must be byte-exact - the file is a
    /// signed-by-nobody 150 MB executable and a stray byte is unlaunchable.
    #[test]
    fn the_proxy_rename_round_trips_beside_the_eligibility_one() {
        let dir = std::env::temp_dir().join("oag_proxyvar_test");
        fs::create_dir_all(&dir).expect("temp dir");
        let bin = dir.join("both.bin");
        let original = b"..ineligible..https_proxy..HTTPS_PROXY..https_proxy..".to_vec();
        fs::write(&bin, &original).unwrap();

        assert_eq!(patch_binary(Path::new(""), &bin).expect("gate"), 1);
        assert_eq!(patch_proxy_var(&bin).expect("proxy var"), 2);
        let after = fs::read(&bin).unwrap();
        assert_eq!(after.len(), original.len(), "size changed");
        assert_eq!(count_occurrences(&after, b"https_proxy"), 0);
        assert_eq!(
            count_occurrences(&after, b"HTTPS_PROXY"),
            1,
            "the user's own variable name must survive"
        );
        // Re-running either one is a no-op, not an error.
        assert_eq!(patch_proxy_var(&bin).expect("idempotent"), 0);

        assert_eq!(unpatch_proxy_var(&bin).expect("revert proxy"), 2);
        assert_eq!(unpatch_binary(&bin).expect("revert gate"), 1);
        assert_eq!(fs::read(&bin).unwrap(), original);

        fs::remove_dir_all(&dir).ok();
    }

    /// A build whose proxy literal is missing is not a failed patch: the unlock
    /// still applies, only the local-proxy route is unavailable, and the caller
    /// has to be able to tell those apart to avoid writing a dead variable.
    #[test]
    fn a_missing_proxy_literal_is_an_error_not_a_silent_success() {
        let dir = std::env::temp_dir().join("oag_proxyvar_missing_test");
        fs::create_dir_all(&dir).expect("temp dir");
        let bin = dir.join("gate_only.bin");
        fs::write(&bin, b"..ineligible..").unwrap();

        assert!(patch_binary(Path::new(""), &bin).is_ok());
        assert!(patch_proxy_var(&bin).is_err());

        fs::remove_dir_all(&dir).ok();
    }

    /// The watchdog's job after an update that restored both names, and after an
    /// upgrade from a build that only knew the eligibility one.
    #[test]
    fn repatch_restores_the_proxy_name_too() {
        let dir = std::env::temp_dir().join("oag_repatch_proxy_test");
        fs::create_dir_all(&dir).expect("temp dir");

        // An update put the stock binary back: both names are stock again.
        let updated = dir.join("updated.bin");
        fs::write(&updated, b"..ineligible..https_proxy..").unwrap();
        assert_eq!(repatch_if_needed(&updated), RepatchOutcome::Repatched(1));
        assert_eq!(
            count_occurrences(&fs::read(&updated).unwrap(), b"https_proxy"),
            0
        );

        // Patched by <= 2.11.0_4: unlocked, but on the stock proxy channel. The
        // unlock is unchanged, so the outcome stays `AlreadyPatched`, and the
        // proxy name is fixed up in the same pass.
        let legacy = dir.join("legacy.bin");
        fs::write(&legacy, b"..inexigible..https_proxy..").unwrap();
        assert_eq!(repatch_if_needed(&legacy), RepatchOutcome::AlreadyPatched);
        let after = fs::read(&legacy).unwrap();
        assert_eq!(count_occurrences(&after, b"https_proxy"), 0);
        assert_eq!(count_occurrences(&after, PROXY_VAR_NEW.as_bytes()), 1);
        // And a second pass writes nothing more.
        assert_eq!(repatch_if_needed(&legacy), RepatchOutcome::AlreadyPatched);
        assert_eq!(fs::read(&legacy).unwrap(), after);

        fs::remove_dir_all(&dir).ok();
    }

    /// A temp a killed writer left behind goes on the next write; one young
    /// enough to be another patcher's, and anything that is not a temp of this
    /// file, stay.
    #[test]
    fn a_stale_temp_is_swept_and_a_fresh_one_is_not() {
        let dir = std::env::temp_dir().join("oag_sweep_temps");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("language_server.exe");
        fs::write(&target, b"x").unwrap();
        let stale = dir.join("language_server.exe.1234.agtmp");
        let fresh = dir.join("language_server.exe.5678.agtmp");
        let other = dir.join("webm_encoder.exe.1234.agtmp");
        for f in [&stale, &fresh, &other] {
            fs::write(f, b"partial").unwrap();
        }
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        for f in [&stale, &other] {
            fs::File::options()
                .write(true)
                .open(f)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        sweep_stale_temps(&target);
        assert!(!stale.exists(), "an hour-old temp of this file is swept");
        assert!(fresh.exists(), "a young one may be another writer's");
        assert!(other.exists(), "another file's temp is not ours to judge");
        assert!(target.exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_trip_restores_the_original_bytes() {
        let original = b"a ineligible b ineligible_tiers c".to_vec();
        let mut data = original.clone();
        replace_all(&mut data, b"ineligible", b"inexigible");
        assert_ne!(data, original);
        replace_all(&mut data, b"inexigible", b"ineligible");
        assert_eq!(data, original);
    }

    #[test]
    fn inspect_matches_across_buffer_boundary() {
        let dir = std::env::temp_dir().join("oag_inspect_boundary_test");
        fs::create_dir_all(&dir).expect("temp dir");

        let chunk_size = 1024 * 1024;
        let file_len = chunk_size + 100;
        let mut data = vec![b'x'; file_len];

        let offset = chunk_size - 5;
        data[offset..offset + 10].copy_from_slice(b"inexigible");

        let bin = dir.join("boundary_patched.bin");
        fs::write(&bin, &data).expect("write file");
        assert_eq!(inspect_file(&bin), FileState::Patched);

        data[offset..offset + 10].copy_from_slice(b"ineligible");
        let bin_unpatched = dir.join("boundary_unpatched.bin");
        fs::write(&bin_unpatched, &data).expect("write file");
        assert_eq!(inspect_file(&bin_unpatched), FileState::Unpatched);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn inspect_missing_signature_when_neither_present() {
        let dir = std::env::temp_dir().join("oag_inspect_missing_test");
        fs::create_dir_all(&dir).expect("temp dir");
        let bin = dir.join("neither.bin");
        fs::write(&bin, b"some content without any known signatures").expect("write");

        assert_eq!(inspect_file(&bin), FileState::SignatureMissing);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn inspect_unreadable_on_nonexistent_path() {
        let missing = PathBuf::from("this_file_definitely_does_not_exist_xyz_12345.exe");
        match inspect_file(&missing) {
            FileState::Unreadable(reason) => {
                assert!(!reason.is_empty(), "reason should not be empty");
            }
            other => panic!("expected FileState::Unreadable, got {:?}", other),
        }
    }

    #[test]
    fn partial_and_license_literal_renames_round_trip() {
        let dir = std::env::temp_dir().join(format!("oag_partial_lic_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let bin = dir.join("mixed.bin");
        let original = b"..ineligible..license_required..licenseRequired..".to_vec();
        fs::write(&bin, &original).expect("write stock");
        assert_eq!(inspect_file(&bin), FileState::Unpatched);

        let patched = patch_binary(Path::new(""), &bin).expect("patch all 3 pairs");
        assert_eq!(patched, 3);
        assert_eq!(inspect_file(&bin), FileState::Patched);
        assert_eq!(patch_binary(Path::new(""), &bin).expect("idempotent"), 0);

        let partial = dir.join("partial.bin");
        fs::write(&partial, b"..inexigible..license_required..").expect("write partial");
        assert_eq!(inspect_file(&partial), FileState::Partial);
        let state = InstallState {
            files: vec![(partial.clone(), FileState::Partial)],
        };
        assert!(!state.fully_patched());
        assert!(state.partially_patched());
        assert_eq!(patch_binary(Path::new(""), &partial).expect("finish partial"), 1);
        assert_eq!(inspect_file(&partial), FileState::Patched);

        assert_eq!(unpatch_binary(&bin).expect("revert all 3 pairs"), 3);
        assert_eq!(fs::read(&bin).expect("read reverted"), original);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_state_evaluates_fully_and_partially_patched() {
        // Empty
        let empty = InstallState { files: vec![] };
        assert!(empty.is_empty());
        assert!(!empty.fully_patched());
        assert!(!empty.partially_patched());

        // All patched
        let all_patched = InstallState {
            files: vec![
                (PathBuf::from("a.exe"), FileState::Patched),
                (PathBuf::from("b.exe"), FileState::Patched),
            ],
        };
        assert!(!all_patched.is_empty());
        assert!(all_patched.fully_patched());
        assert!(!all_patched.partially_patched());

        // None patched (all unpatched)
        let all_unpatched = InstallState {
            files: vec![
                (PathBuf::from("a.exe"), FileState::Unpatched),
                (PathBuf::from("b.exe"), FileState::Unpatched),
            ],
        };
        assert!(!all_unpatched.fully_patched());
        assert!(!all_unpatched.partially_patched());

        // Some patched, some unpatched
        let mixed = InstallState {
            files: vec![
                (PathBuf::from("a.exe"), FileState::Patched),
                (PathBuf::from("b.exe"), FileState::Unpatched),
            ],
        };
        assert!(!mixed.fully_patched());
        assert!(mixed.partially_patched());

        // Some patched, some signature missing
        let mixed_missing = InstallState {
            files: vec![
                (PathBuf::from("a.exe"), FileState::Patched),
                (PathBuf::from("b.exe"), FileState::SignatureMissing),
            ],
        };
        assert!(!mixed_missing.fully_patched());
        assert!(mixed_missing.partially_patched());

        // Some patched, some unreadable
        let mixed_unreadable = InstallState {
            files: vec![
                (PathBuf::from("a.exe"), FileState::Patched),
                (
                    PathBuf::from("b.exe"),
                    FileState::Unreadable("locked".to_string()),
                ),
            ],
        };
        assert!(!mixed_unreadable.fully_patched());
        assert!(mixed_unreadable.partially_patched());
    }
}
