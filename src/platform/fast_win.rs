//! Fast Win32 registry and process helpers for Windows.
//! Bypasses slow PowerShell, tasklist, and schtasks processes for routine queries.

#![cfg(target_os = "windows")]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        hKey: isize,
        lpSubKey: *const u16,
        ulOptions: u32,
        samDesired: u32,
        phkResult: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        hKey: isize,
        lpValueName: *const u16,
        lpReserved: *mut u32,
        lpType: *mut u32,
        lpData: *mut u8,
        lpcbData: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        hKey: isize,
        lpValueName: *const u16,
        Reserved: u32,
        dwType: u32,
        lpData: *const u8,
        cbData: u32,
    ) -> i32;
    fn RegDeleteValueW(hKey: isize, lpValueName: *const u16) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn RegCreateKeyExW(
        hKey: isize,
        lpSubKey: *const u16,
        Reserved: u32,
        lpClass: *const u16,
        dwOptions: u32,
        samDesired: u32,
        lpSecurityAttributes: *mut std::ffi::c_void,
        phkResult: *mut isize,
        lpdwDisposition: *mut u32,
    ) -> i32;
    fn RegEnumKeyExW(
        hKey: isize,
        dwIndex: u32,
        lpName: *mut u16,
        lpcchName: *mut u32,
        lpReserved: *mut u32,
        lpClass: *mut u16,
        lpcchClass: *mut u32,
        lpftLastWriteTime: *mut u64,
    ) -> i32;
    fn RegCloseKey(hKey: isize) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn SendMessageTimeoutW(
        hWnd: isize,
        Msg: u32,
        wParam: usize,
        lParam: *const u16,
        fuFlags: u32,
        uTimeout: u32,
        lpdwResult: *mut usize,
    ) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut std::ffi::c_void;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    fn GetExitCodeProcess(handle: *mut std::ffi::c_void, exit_code: *mut u32) -> i32;
    fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> *mut std::ffi::c_void;
    fn Process32FirstW(hSnapshot: *mut std::ffi::c_void, lppe: *mut PROCESSENTRY32W) -> i32;
    fn Process32NextW(hSnapshot: *mut std::ffi::c_void, lppe: *mut PROCESSENTRY32W) -> i32;
}

const HKEY_CURRENT_USER: isize = -2147483647; // 0x80000001
const HKEY_LOCAL_MACHINE: isize = -2147483646; // 0x80000002
const KEY_QUERY_VALUE: u32 = 0x0001;
const KEY_READ: u32 = 0x20019;
const KEY_WRITE: u32 = 0x20006;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const TASK_CACHE_TREE_PREFIX: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\TaskCache\Tree";

struct RegKey(isize);

impl Drop for RegKey {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

/// Checks whether an HKLM subkey exists using least-privilege `KEY_QUERY_VALUE`.
/// Returns `None` on access-denied or unexpected registry errors so callers can
/// fall back to another authority (e.g. `schtasks /Query`).
pub fn registry_key_exists_hklm(subkey: &str) -> Option<bool> {
    let subkey_w = to_wide(subkey);
    let mut hkey: isize = 0;
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey_w.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if rc == 0 && hkey != 0 {
        let _guard = RegKey(hkey);
        return Some(true);
    }
    if rc == ERROR_FILE_NOT_FOUND {
        return Some(false);
    }
    None
}

/// Fast Task Scheduler existence probe via `TaskCache\Tree`. Returns `None`
/// when the registry cannot definitively answer.
pub fn task_exists_fast(task_name: &str) -> Option<bool> {
    let clean = task_name.trim_start_matches('\\');
    if clean.is_empty() || clean.contains('\0') {
        return Some(false);
    }
    registry_key_exists_hklm(&format!(r"{TASK_CACHE_TREE_PREFIX}\{clean}"))
}
const REG_SZ: u32 = 1;
const HWND_BROADCAST: isize = 0xffff;
const WM_SETTINGCHANGE: u32 = 0x001A;
const SMTO_ABORTIFHUNG: u32 = 0x0002;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const STILL_ACTIVE: u32 = 259;
const TH32CS_SNAPPROCESS: u32 = 0x00000002;

#[repr(C)]
#[allow(non_snake_case, dead_code)]
struct PROCESSENTRY32W {
    dwSize: u32,
    cntUsage: u32,
    th32ProcessID: u32,
    th32DefaultHeapID: usize,
    th32ModuleID: u32,
    cntThreads: u32,
    th32ParentProcessID: u32,
    pcPriClassBase: i32,
    dwFlags: u32,
    szExeFile: [u16; 260],
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------------------
// Environment variables via Registry
// ---------------------------------------------------------------------------

/// Reads a persistent environment variable from the Windows registry.
pub fn get_env(name: &str, scope: &str) -> Option<String> {
    if scope.eq_ignore_ascii_case("machine") {
        get_reg_env(
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            name,
        )
    } else {
        get_reg_env(HKEY_CURRENT_USER, "Environment", name)
    }
}

/// Reads a persistent user environment variable from `HKCU\Environment`.
pub fn get_user_env(name: &str) -> Option<String> {
    get_reg_env(HKEY_CURRENT_USER, "Environment", name)
}

fn get_reg_env(root: isize, subkey: &str, name: &str) -> Option<String> {
    let subkey_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut key: isize = 0;
    unsafe {
        if RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return None;
        }
        let mut buf_size: u32 = 0;
        let mut val_type: u32 = 0;
        if RegQueryValueExW(
            key,
            name_w.as_ptr(),
            std::ptr::null_mut(),
            &mut val_type,
            std::ptr::null_mut(),
            &mut buf_size,
        ) != 0
        {
            RegCloseKey(key);
            return None;
        }
        let mut data = vec![0u8; buf_size as usize];
        if RegQueryValueExW(
            key,
            name_w.as_ptr(),
            std::ptr::null_mut(),
            &mut val_type,
            data.as_mut_ptr(),
            &mut buf_size,
        ) != 0
        {
            RegCloseKey(key);
            return None;
        }
        RegCloseKey(key);

        let u16_slice: &[u16] =
            std::slice::from_raw_parts(data.as_ptr() as *const u16, data.len() / 2);
        let s = String::from_utf16_lossy(u16_slice);
        let trimmed = s.trim_matches('\0').trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }
}

/// Sets or deletes a persistent user environment variable in `HKCU\Environment`
/// and broadcasts `WM_SETTINGCHANGE`.
pub fn set_user_env(name: &str, value: Option<&str>) -> Result<(), String> {
    let subkey_w = to_wide("Environment");
    let name_w = to_wide(name);
    let mut key: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_WRITE, &mut key) != 0 {
            return Err("Не удалось открыть HKCU\\Environment для записи".to_string());
        }
        let res = match value {
            Some(v) => {
                let v_w = to_wide(v);
                RegSetValueExW(
                    key,
                    name_w.as_ptr(),
                    0,
                    REG_SZ,
                    v_w.as_ptr() as *const u8,
                    (v_w.len() * 2) as u32,
                )
            }
            None => RegDeleteValueW(key, name_w.as_ptr()),
        };
        RegCloseKey(key);

        let env_w = to_wide("Environment");
        let mut res_out = 0;
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env_w.as_ptr(),
            SMTO_ABORTIFHUNG,
            100,
            &mut res_out,
        );

        if res == 0 || (value.is_none() && (res == 2 || res == 0)) {
            Ok(())
        } else {
            Err(format!("Ошибка реестра при сохранении переменной: {res}"))
        }
    }
}

// ---------------------------------------------------------------------------
// HKCU Run autostart via Registry
// ---------------------------------------------------------------------------

const HKCU_RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Reads an autostart command from `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn get_hkcu_run(name: &str) -> Option<String> {
    get_reg_env(HKEY_CURRENT_USER, HKCU_RUN_SUBKEY, name)
}

/// Sets or deletes an autostart command in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_hkcu_run(name: &str, value: Option<&str>) -> Result<(), String> {
    set_reg_value(HKEY_CURRENT_USER, HKCU_RUN_SUBKEY, name, value)
}

/// Writes or deletes one value under `root\subkey`.
///
/// Writing creates the key when it is missing: an installed copy can be
/// missing the Run key entirely, and tests use a throwaway key of their own
/// rather than a system-managed one.
fn set_reg_value(root: isize, subkey: &str, name: &str, value: Option<&str>) -> Result<(), String> {
    let subkey_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut key: isize = 0;
    unsafe {
        let opened = if value.is_some() {
            RegCreateKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null_mut(),
                &mut key,
                std::ptr::null_mut(),
            )
        } else {
            RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_WRITE, &mut key)
        };
        if opened != 0 {
            // Deleting what does not exist is already done.
            if value.is_none() && opened == 2 {
                return Ok(());
            }
            return Err(format!("Не удалось открыть {subkey} для записи: {opened}"));
        }
        let res = match value {
            Some(v) => {
                let v_w = to_wide(v);
                RegSetValueExW(
                    key,
                    name_w.as_ptr(),
                    0,
                    REG_SZ,
                    v_w.as_ptr() as *const u8,
                    (v_w.len() * 2) as u32,
                )
            }
            None => RegDeleteValueW(key, name_w.as_ptr()),
        };
        RegCloseKey(key);
        if res == 0 || (value.is_none() && res == 2) {
            Ok(())
        } else {
            Err(format!("Ошибка реестра при сохранении значения {subkey}: {res}"))
        }
    }
}

// ---------------------------------------------------------------------------
// Process liveness & snapshotting via Toolhelp32 & OpenProcess
// ---------------------------------------------------------------------------

/// Fast check whether a process with PID is currently alive without running `tasklist`.
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let res = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        res != 0 && code == STILL_ACTIVE
    }
}

/// Checks whether a process with PID is currently alive AND its image name matches `exe_name` (case-insensitive).
pub fn pid_alive_with_name(pid: u32, exe_name: &str) -> bool {
    if !pid_alive(pid) {
        return false;
    }
    find_pids_by_name(exe_name).contains(&pid)
}

/// Finds all running process IDs matching `predicate` using Toolhelp32.
pub fn find_pids_matching<F: Fn(&str) -> bool>(predicate: F) -> Vec<u32> {
    let mut pids = Vec::new();
    let invalid_handle = (-1isize) as *mut std::ffi::c_void;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == invalid_handle {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if predicate(&name) {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    pids
}

/// Finds all running process IDs matching `exe_name` (case-insensitive) using Toolhelp32.
pub fn find_pids_by_name(exe_name: &str) -> Vec<u32> {
    find_pids_matching(|name| name.eq_ignore_ascii_case(exe_name))
}

/// Returns true if any instance of `exe_name` is running other than `my_pid`.
pub fn has_other_instance(exe_name: &str, my_pid: u32) -> bool {
    find_pids_by_name(exe_name).into_iter().any(|p| p != my_pid)
}

// ---------------------------------------------------------------------------
// NRPT rules inspection via Registry
// ---------------------------------------------------------------------------

/// Reads all NRPT namespaces matching the given tags directly from Windows Registry.
/// Returns None if registry cannot be read so caller can fall back to PowerShell.
pub fn get_nrpt_namespaces(tags: &[&str]) -> Option<Vec<String>> {
    let subkey_w = to_wide(r"SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig");
    let mut key: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey_w.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return None;
        }

        let mut index = 0u32;
        let mut namespaces = Vec::new();
        let comment_w = to_wide("Comment");
        let name_w = to_wide("Name");

        loop {
            let mut subkey_name = [0u16; 256];
            let mut name_len = subkey_name.len() as u32;
            if RegEnumKeyExW(
                key,
                index,
                subkey_name.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) != 0
            {
                break;
            }
            index += 1;

            let mut sub_hkey: isize = 0;
            if RegOpenKeyExW(key, subkey_name.as_ptr(), 0, KEY_READ, &mut sub_hkey) == 0 {
                // Read Comment
                let mut val_type = 0u32;
                let mut buf_size = 0u32;
                if RegQueryValueExW(
                    sub_hkey,
                    comment_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut val_type,
                    std::ptr::null_mut(),
                    &mut buf_size,
                ) == 0
                    && buf_size > 0
                {
                    let mut data = vec![0u8; buf_size as usize];
                    if RegQueryValueExW(
                        sub_hkey,
                        comment_w.as_ptr(),
                        std::ptr::null_mut(),
                        &mut val_type,
                        data.as_mut_ptr(),
                        &mut buf_size,
                    ) == 0
                    {
                        let u16_slice: &[u16] = std::slice::from_raw_parts(
                            data.as_ptr() as *const u16,
                            data.len() / 2,
                        );
                        let comment = String::from_utf16_lossy(u16_slice)
                            .trim_matches('\0')
                            .trim()
                            .to_string();

                        if tags.iter().any(|t| t.eq_ignore_ascii_case(&comment)) {
                            // Read Name (REG_MULTI_SZ or REG_SZ)
                            let mut name_type = 0u32;
                            let mut name_size = 0u32;
                            if RegQueryValueExW(
                                sub_hkey,
                                name_w.as_ptr(),
                                std::ptr::null_mut(),
                                &mut name_type,
                                std::ptr::null_mut(),
                                &mut name_size,
                            ) == 0
                                && name_size > 0
                            {
                                let mut name_data = vec![0u8; name_size as usize];
                                if RegQueryValueExW(
                                    sub_hkey,
                                    name_w.as_ptr(),
                                    std::ptr::null_mut(),
                                    &mut name_type,
                                    name_data.as_mut_ptr(),
                                    &mut name_size,
                                ) == 0
                                {
                                    let u16_name: &[u16] = std::slice::from_raw_parts(
                                        name_data.as_ptr() as *const u16,
                                        name_data.len() / 2,
                                    );
                                    let name_str = String::from_utf16_lossy(u16_name);
                                    // Parse null-separated or newline-separated strings
                                    for part in name_str.split('\0') {
                                        let clean = part.trim().trim_end_matches('.').to_lowercase();
                                        if !clean.is_empty() && !namespaces.contains(&clean) {
                                            namespaces.push(clean);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                RegCloseKey(sub_hkey);
            }
        }
        RegCloseKey(key);
        Some(namespaces)
    }
}

/// Checks if any subkey with our tag exists in DnsPolicyConfig.
pub fn has_any_nrpt_rules(tags: &[&str]) -> Option<bool> {
    get_nrpt_namespaces(tags).map(|ns| !ns.is_empty())
}

/// Checks if any conflicting NRPT rule (Comment not matching our tag) exists for our namespaces.
pub fn has_conflicting_rules(namespaces: &[&str], our_tag: &str) -> Option<bool> {
    let subkey_w = to_wide(r"SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig");
    let mut key: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey_w.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return None;
        }
        let mut index = 0u32;
        let mut has_conflict = false;
        let comment_w = to_wide("Comment");
        let name_w = to_wide("Name");

        loop {
            let mut subkey_name = [0u16; 256];
            let mut name_len = subkey_name.len() as u32;
            if RegEnumKeyExW(
                key,
                index,
                subkey_name.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) != 0
            {
                break;
            }
            index += 1;

            let mut sub_hkey: isize = 0;
            if RegOpenKeyExW(key, subkey_name.as_ptr(), 0, KEY_READ, &mut sub_hkey) == 0 {
                let mut val_type = 0u32;
                let mut buf_size = 0u32;
                if RegQueryValueExW(
                    sub_hkey,
                    comment_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut val_type,
                    std::ptr::null_mut(),
                    &mut buf_size,
                ) == 0
                    && buf_size > 0
                {
                    let mut data = vec![0u8; buf_size as usize];
                    if RegQueryValueExW(
                        sub_hkey,
                        comment_w.as_ptr(),
                        std::ptr::null_mut(),
                        &mut val_type,
                        data.as_mut_ptr(),
                        &mut buf_size,
                    ) == 0
                    {
                        let u16_slice: &[u16] = std::slice::from_raw_parts(
                            data.as_ptr() as *const u16,
                            data.len() / 2,
                        );
                        let comment = String::from_utf16_lossy(u16_slice)
                            .trim_matches('\0')
                            .trim()
                            .to_string();

                        if !comment.eq_ignore_ascii_case(our_tag) {
                            let mut name_type = 0u32;
                            let mut name_size = 0u32;
                            if RegQueryValueExW(
                                sub_hkey,
                                name_w.as_ptr(),
                                std::ptr::null_mut(),
                                &mut name_type,
                                std::ptr::null_mut(),
                                &mut name_size,
                            ) == 0
                                && name_size > 0
                            {
                                let mut name_data = vec![0u8; name_size as usize];
                                if RegQueryValueExW(
                                    sub_hkey,
                                    name_w.as_ptr(),
                                    std::ptr::null_mut(),
                                    &mut name_type,
                                    name_data.as_mut_ptr(),
                                    &mut name_size,
                                ) == 0
                                {
                                    let u16_name: &[u16] = std::slice::from_raw_parts(
                                        name_data.as_ptr() as *const u16,
                                        name_data.len() / 2,
                                    );
                                    let name_str = String::from_utf16_lossy(u16_name);
                                    for part in name_str.split('\0') {
                                        let clean = part.trim().trim_end_matches('.').to_lowercase();
                                        if namespaces.iter().any(|ns| ns.eq_ignore_ascii_case(&clean)) {
                                            has_conflict = true;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                RegCloseKey(sub_hkey);
            }
            if has_conflict {
                break;
            }
        }
        RegCloseKey(key);
        Some(has_conflict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registry helpers are tested against a throwaway subkey.
    ///
    /// Writing to the real `HKCU\...\Run` key is denied on managed machines
    /// and on some GitHub runners — the test failed there for environmental
    /// reasons while the production code was fine. A key under
    /// `Software\OpenAntigravity` is always creatable by the current user.
    #[test]
    fn registry_value_read_write_delete() {
        const TEST_SUBKEY: &str = r"Software\OpenAntigravity\RegistryTest";
        const TEST_NAME: &str = "TestEntry";
        const TEST_VAL: &str = "\"C:\\Test\\App.exe\" --arg";

        // Cleanup before the test.
        let _ = set_reg_value(HKEY_CURRENT_USER, TEST_SUBKEY, TEST_NAME, None);
        assert_eq!(get_reg_env(HKEY_CURRENT_USER, TEST_SUBKEY, TEST_NAME), None);

        // Write and read back.
        assert!(
            set_reg_value(HKEY_CURRENT_USER, TEST_SUBKEY, TEST_NAME, Some(TEST_VAL)).is_ok()
        );
        assert_eq!(
            get_reg_env(HKEY_CURRENT_USER, TEST_SUBKEY, TEST_NAME).as_deref(),
            Some(TEST_VAL)
        );

        // The real autostart key must be untouched by this test.
        assert_eq!(get_hkcu_run(TEST_NAME), None);

        // Delete.
        assert!(set_reg_value(HKEY_CURRENT_USER, TEST_SUBKEY, TEST_NAME, None).is_ok());
        assert_eq!(get_reg_env(HKEY_CURRENT_USER, TEST_SUBKEY, TEST_NAME), None);
    }

    #[test]
    fn hklm_key_exists_handles_present_and_missing_keys() {
        assert_eq!(
            registry_key_exists_hklm(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            Some(true)
        );
        assert_eq!(
            registry_key_exists_hklm(r"SOFTWARE\OpenAntigravity\NoSuchKey_7f3c91a2"),
            Some(false)
        );
        assert_eq!(
            task_exists_fast("Open Antigravity no-such-task 7f3c91a2"),
            Some(false)
        );
    }
}
