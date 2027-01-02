//! Auto-restart helper for the Codex Desktop application when accounts/providers switch.
//!
//! Only acts when the desktop app is already running: closes it cleanly (falling back to
//! termination if needed) and relaunches it once any remote SSH sync has finished.

use std::path::PathBuf;

/// What to relaunch after closing the running Codex Desktop app.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelaunchTarget {
    /// Microsoft Store package AUMID (launched via `explorer.exe shell:AppsFolder\<aumid>`).
    StoreApp(String),
    /// Standalone executable path (Windows `.exe` or macOS `.app`).
    Exe(PathBuf),
}

/// Extract a Microsoft Store `PackageFamilyName!App` AUMID from an executable path inside
/// `WindowsApps\<Name>_<Version>_<Arch>_<ResourceId>__<PublisherId>\...`.
#[cfg(any(windows, test))]
pub(crate) fn store_aumid_from_path(path: &str) -> Option<String> {
    let normalized = path.replace('/', "\\");
    let marker = "\\windowsapps\\";
    let lower = normalized.to_ascii_lowercase();
    let idx = lower.find(marker)?;
    let after = &normalized[idx + marker.len()..];
    let folder = after.split('\\').next()?;
    if !folder.to_ascii_lowercase().starts_with("openai.codex_") {
        return None;
    }
    let (prefix, publisher) = folder.rsplit_once("__")?;
    let pkg_name = prefix.split('_').next()?;
    if pkg_name.is_empty() || publisher.is_empty() {
        return None;
    }
    Some(format!("{pkg_name}_{publisher}!App"))
}

/// Decide whether a process executable path belongs to the Codex Desktop UI process
/// (excluding CLI workers under `\resources\`, sandboxes, and unrelated apps).
#[cfg(any(windows, test))]
pub(crate) fn is_codex_desktop_exe(path: &str) -> bool {
    let normalized = path.replace('/', "\\");
    let lower = normalized.to_ascii_lowercase();
    if lower.contains("\\resources\\") {
        return false;
    }
    let file_name = lower.rsplit('\\').next().unwrap_or("");
    if store_aumid_from_path(&normalized).is_some() {
        return matches!(file_name, "chatgpt.exe" | "codex.exe");
    }
    file_name == "codex.exe"
}

#[cfg(windows)]
mod platform {
    use super::{is_codex_desktop_exe, store_aumid_from_path, RelaunchTarget};
    use std::collections::HashSet;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;

    struct ProcInfo {
        pid: u32,
        path: String,
    }

    fn query_exe_path(pid: u32) -> Option<String> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
        unsafe { CloseHandle(handle) };
        if ok == 0 || len == 0 {
            return None;
        }
        Some(
            std::ffi::OsString::from_wide(&buf[..len as usize])
                .to_string_lossy()
                .into_owned(),
        )
    }

    fn find_processes() -> Vec<ProcInfo> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
        while ok != 0 {
            let pid = entry.th32ProcessID;
            let name_len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = std::ffi::OsString::from_wide(&entry.szExeFile[..name_len])
                .to_string_lossy()
                .to_ascii_lowercase();
            if matches!(name.as_str(), "chatgpt.exe" | "codex.exe") {
                if let Some(path) = query_exe_path(pid) {
                    if is_codex_desktop_exe(&path) {
                        out.push(ProcInfo { pid, path });
                    }
                }
            }
            ok = unsafe { Process32NextW(snap, &mut entry) };
        }
        unsafe { CloseHandle(snap) };
        out
    }

    struct EnumState {
        pids: HashSet<u32>,
        windows: Vec<HWND>,
    }

    unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam as *mut EnumState);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if state.pids.contains(&pid) {
            state.windows.push(hwnd);
        }
        1
    }

    fn post_wm_close(pids: &HashSet<u32>) {
        let mut state = EnumState {
            pids: pids.clone(),
            windows: Vec::new(),
        };
        unsafe {
            EnumWindows(Some(collect_window), &mut state as *mut EnumState as LPARAM);
        }
        for hwnd in state.windows {
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }

    fn is_pid_alive(pid: u32) -> bool {
        let handle = unsafe { OpenProcess(SYNCHRONIZE_ACCESS, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let wait = unsafe { WaitForSingleObject(handle, 0) };
        unsafe { CloseHandle(handle) };
        wait != 0
    }

    fn terminate_pid(pid: u32) {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE_ACCESS, 0, pid) };
        if handle.is_null() {
            return;
        }
        unsafe {
            TerminateProcess(handle, 0);
            WaitForSingleObject(handle, 1000);
            CloseHandle(handle);
        }
    }

    pub fn close_if_running() -> Option<RelaunchTarget> {
        let procs = find_processes();
        if procs.is_empty() {
            return None;
        }
        let target = procs
            .iter()
            .find_map(|p| store_aumid_from_path(&p.path).map(RelaunchTarget::StoreApp))
            .unwrap_or_else(|| RelaunchTarget::Exe(PathBuf::from(&procs[0].path)));

        let pids: HashSet<u32> = procs.iter().map(|p| p.pid).collect();
        post_wm_close(&pids);

        let deadline = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < deadline {
            if !pids.iter().any(|&pid| is_pid_alive(pid)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }

        // Terminate any remaining processes from the app (e.g. background Electron helpers)
        for proc_info in find_processes() {
            terminate_pid(proc_info.pid);
        }

        Some(target)
    }

    pub fn relaunch(target: &RelaunchTarget) -> Result<(), String> {
        match target {
            RelaunchTarget::StoreApp(aumid) => {
                let root = std::env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
                std::process::Command::new(root.join("explorer.exe"))
                    .arg(format!("shell:AppsFolder\\{aumid}"))
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| format!("Failed to relaunch Codex Desktop: {e}"))
            }
            RelaunchTarget::Exe(path) => std::process::Command::new(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Failed to relaunch Codex Desktop: {e}")),
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::RelaunchTarget;

    pub fn close_if_running() -> Option<RelaunchTarget> {
        None
    }

    pub fn relaunch(_target: &RelaunchTarget) -> Result<(), String> {
        Ok(())
    }
}

/// Closes Codex Desktop if it is currently running and returns the handle needed to reopen it.
pub fn close_if_running() -> Option<RelaunchTarget> {
    platform::close_if_running()
}

/// Reopens Codex Desktop from a target returned by [`close_if_running`].
pub fn relaunch(target: &RelaunchTarget) -> Result<(), String> {
    platform::relaunch(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_store_aumid_from_windows_apps_path() {
        let p = r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0\app\ChatGPT.exe";
        assert_eq!(
            store_aumid_from_path(p).as_deref(),
            Some("OpenAI.Codex_2p2nqsd0c76g0!App")
        );
    }

    #[test]
    fn ignores_non_codex_store_apps() {
        let p = r"C:\Program Files\WindowsApps\Other.App_1.0.0.0_x64__abc123\app\ChatGPT.exe";
        assert_eq!(store_aumid_from_path(p), None);
        assert!(!is_codex_desktop_exe(p));
    }

    #[test]
    fn matches_store_and_standalone_codex_desktop_only() {
        assert!(is_codex_desktop_exe(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0\app\ChatGPT.exe"
        ));
        assert!(is_codex_desktop_exe(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0\app\Codex.exe"
        ));
        assert!(!is_codex_desktop_exe(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0\app\resources\codex.exe"
        ));
        assert!(!is_codex_desktop_exe(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0\app\resources\codex-windows-sandbox-service.exe"
        ));
        assert!(is_codex_desktop_exe(
            r"C:\Users\kaori\AppData\Local\Programs\Codex\Codex.exe"
        ));
    }
}
