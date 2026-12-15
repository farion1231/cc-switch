use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::Packaging::Appx::{
    GetApplicationUserModelId, GetPackageFamilyName,
};
use windows_sys::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmShutdown, RmStartSession, CCH_RM_SESSION_KEY,
    RM_PROCESS_INFO, RM_UNIQUE_PROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindow, GetWindowThreadProcessId, GW_OWNER, SW_SHOWNORMAL,
};

use super::{DesktopClient, DesktopEdition, DesktopProcess, ProviderDesktop, RestartOutcome};
use crate::services::provider::codex_client_catalog::filetime_to_unix_ms;

const STABLE_FAMILY: &str = "OpenAI.Codex_2p2nqsd0c76g0";
const BETA_FAMILY: &str = "OpenAI.CodexBeta_2p2nqsd0c76g0";

struct ProcessHandle(HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        // SAFETY: This wrapper exclusively owns a non-null handle from OpenProcess.
        unsafe { CloseHandle(self.0) };
    }
}

struct Instance {
    process: DesktopProcess,
    live: WindowProcess,
    aumid: String,
}

struct WindowProcess {
    handle: ProcessHandle,
    identity: RM_UNIQUE_PROCESS,
    image: PathBuf,
}

fn desktop_pids() -> BTreeSet<u32> {
    unsafe extern "system" fn collect(window: HWND, data: LPARAM) -> i32 {
        if !desktop_window(window) {
            return 1;
        }
        let mut pid = 0;
        // SAFETY: EnumWindows provides the HWND; pid is a valid output pointer.
        if unsafe { GetWindowThreadProcessId(window, &mut pid) } != 0 {
            // SAFETY: EnumWindows calls this synchronously with the set pointer below.
            let pids = unsafe { &mut *(data as *mut BTreeSet<u32>) };
            pids.insert(pid);
        }
        1
    }

    let mut pids = BTreeSet::new();
    // SAFETY: collect uses the set only during this synchronous call.
    unsafe { EnumWindows(Some(collect), (&mut pids as *mut BTreeSet<u32>) as LPARAM) };
    pids
}

fn desktop_window(window: HWND) -> bool {
    let mut class_name = [0u16; 64];
    // SAFETY: These Win32 calls query a window without changing it.
    let count = unsafe {
        if !GetWindow(window, GW_OWNER).is_null() {
            return false;
        }
        GetClassNameW(window, class_name.as_mut_ptr(), class_name.len() as i32)
    };
    // The tray host belongs to Electron's main process even after its last window closes.
    count > 0
        && matches!(
            String::from_utf16_lossy(&class_name[..count as usize]).as_ref(),
            "Chrome_WidgetWin_1" | "Electron_NotifyIconHostWindow"
        )
}

fn inspect_window_process(pid: u32) -> Option<WindowProcess> {
    // SAFETY: Request only query and wait permissions; wrap a returned handle immediately.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return None;
    }
    let handle = ProcessHandle(handle);
    let mut image_path = [0u16; 32_768];
    let mut path_len = image_path.len() as u32;
    // SAFETY: The handle is open and both output pointers are valid.
    if unsafe { QueryFullProcessImageNameW(handle.0, 0, image_path.as_mut_ptr(), &mut path_len) }
        == 0
    {
        return None;
    }
    let empty = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (empty, empty, empty, empty);
    // SAFETY: The handle is open and the four FILETIME pointers are distinct.
    let live = unsafe {
        WaitForSingleObject(handle.0, 0) == WAIT_TIMEOUT
            && GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) != 0
    };
    if !live {
        return None;
    }
    use std::os::windows::ffi::OsStringExt;
    Some(WindowProcess {
        handle,
        identity: RM_UNIQUE_PROCESS {
            dwProcessId: pid,
            ProcessStartTime: created,
        },
        image: OsString::from_wide(&image_path[..path_len as usize]).into(),
    })
}

fn packaged_identity(live: &WindowProcess) -> Option<(String, String)> {
    let family = read_identity(|size, buffer| {
        // SAFETY: read_identity supplies a writable buffer and capacity.
        unsafe { GetPackageFamilyName(live.handle.0, size, buffer) }
    })?;
    let aumid = read_identity(|size, buffer| {
        // SAFETY: read_identity supplies a writable buffer and capacity.
        unsafe { GetApplicationUserModelId(live.handle.0, size, buffer) }
    })?;
    Some((family, aumid))
}

fn inspect(pid: u32) -> Option<Instance> {
    let live = inspect_window_process(pid)?;
    let (family, aumid) = packaged_identity(&live)?;
    let edition = desktop_edition(&family, &aumid, &live.image.to_string_lossy())?;
    let timestamp = filetime_value(live.identity.ProcessStartTime);
    Some(Instance {
        process: DesktopProcess {
            client: DesktopClient {
                id: format!("{pid}:{timestamp}"),
                edition,
            },
            started_ms: filetime_to_unix_ms(timestamp)?,
        },
        live,
        aumid,
    })
}

fn filetime_value(value: FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

fn read_identity(read: impl FnOnce(&mut u32, *mut u16) -> u32) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut size = buffer.len() as u32;
    (read(&mut size, buffer.as_mut_ptr()) == 0).then(|| {
        String::from_utf16_lossy(&buffer)
            .trim_end_matches('\0')
            .to_string()
    })
}

fn desktop_edition(family: &str, aumid: &str, image_path: &str) -> Option<DesktopEdition> {
    let path = image_path.to_ascii_lowercase();
    let (expected, image, edition) = if family.eq_ignore_ascii_case(STABLE_FAMILY) {
        (STABLE_FAMILY, r"\app\chatgpt.exe", DesktopEdition::Stable)
    } else if family.eq_ignore_ascii_case(BETA_FAMILY) {
        (
            BETA_FAMILY,
            r"\app\chatgpt (beta).exe",
            DesktopEdition::Beta,
        )
    } else {
        return None;
    };
    (aumid.eq_ignore_ascii_case(&format!("{expected}!App")) && path.ends_with(image))
        .then_some(edition)
}

pub(super) fn processes() -> Vec<DesktopProcess> {
    desktop_pids()
        .into_iter()
        .filter_map(inspect)
        .map(|instance| instance.process)
        .collect()
}

pub(super) fn restart(id: &str) -> Result<RestartOutcome, String> {
    let Some(pid) = id
        .split_once(':')
        .and_then(|(pid, _)| pid.parse::<u32>().ok())
    else {
        return Ok(RestartOutcome::NotRunning);
    };
    let Some(instance) = inspect(pid).filter(|instance| instance.process.client.id == id) else {
        return Ok(RestartOutcome::NotRunning);
    };
    let entry = format!("shell:AppsFolder\\{}", instance.aumid);
    if !quit_and_reopen(&instance.live, OsStr::new(&entry))? {
        return Ok(RestartOutcome::NotRunning);
    }
    wait_for_reopen(|| {
        processes().iter().any(|entry| {
            entry.client.edition == instance.process.client.edition && entry.client.id != id
        })
    })
}

fn quit_and_reopen(instance: &WindowProcess, entry: &OsStr) -> Result<bool, String> {
    if !request_exit(&instance.identity)? {
        return Ok(false);
    }
    // SAFETY: The still-open handle identifies the exact chosen instance, even after exit.
    let exited = unsafe { WaitForSingleObject(instance.handle.0, 10_000) == WAIT_OBJECT_0 };
    if !exited {
        return Err(
            "The desktop app did not exit. Quit it from its own menu and reopen it.".into(),
        );
    }
    let entry: Vec<u16> = entry.encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: entry is a NUL-terminated verified app entry with no arguments.
    let launched = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            null(),
            entry.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if launched as isize <= 32 {
        return Err("Windows could not reopen the selected desktop app.".into());
    }

    Ok(true)
}

fn wait_for_reopen(mut reopened: impl FnMut() -> bool) -> Result<RestartOutcome, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if reopened() {
            return Ok(RestartOutcome::Restarted);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("Windows accepted the launch request, but the desktop app has not appeared yet.".into())
}

fn provider_entry(
    app: ProviderDesktop,
    process: &WindowProcess,
    antigravity: Option<&Path>,
) -> Option<OsString> {
    match app {
        ProviderDesktop::Claude => {
            let (family, aumid) = packaged_identity(process)?;
            let image = process.image.file_name()?.to_str()?;
            (family.eq_ignore_ascii_case("Claude_pzs8sxrjxfjjc")
                && aumid.eq_ignore_ascii_case("Claude_pzs8sxrjxfjjc!Claude")
                && image.eq_ignore_ascii_case("claude.exe"))
            .then(|| format!("shell:AppsFolder\\{aumid}").into())
        }
        ProviderDesktop::Antigravity => {
            let trusted = antigravity?;
            let image = process.image.to_str()?;
            image
                .eq_ignore_ascii_case(trusted.to_str()?)
                .then(|| trusted.as_os_str().to_owned())
        }
    }
}

pub(super) fn restart_provider(app: ProviderDesktop) -> Result<RestartOutcome, String> {
    let antigravity = match app {
        ProviderDesktop::Claude => None,
        ProviderDesktop::Antigravity => crate::agy_config::desktop_launch_target(),
    };
    let Some((running, entry)) = desktop_pids().into_iter().find_map(|pid| {
        let running = inspect_window_process(pid)?;
        let entry = provider_entry(app, &running, antigravity.as_deref())?;
        Some((running, entry))
    }) else {
        return Ok(RestartOutcome::NotRunning);
    };
    if !quit_and_reopen(&running, &entry)? {
        return Ok(RestartOutcome::NotRunning);
    }
    let previous_start = filetime_value(running.identity.ProcessStartTime);
    wait_for_reopen(|| {
        desktop_pids()
            .into_iter()
            .filter_map(inspect_window_process)
            .any(|process| {
                filetime_value(process.identity.ProcessStartTime) > previous_start
                    && provider_entry(app, &process, antigravity.as_deref()).as_ref()
                        == Some(&entry)
            })
    })
}

struct RestartSession(u32);

impl Drop for RestartSession {
    fn drop(&mut self) {
        // SAFETY: Owns a session handle returned by RmStartSession.
        unsafe { RmEndSession(self.0) };
    }
}

fn request_exit(target: &RM_UNIQUE_PROCESS) -> Result<bool, String> {
    let mut handle = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: Both output pointers reference the buffers required by Restart Manager.
    let status = unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) };
    if status != 0 {
        return Err(format!(
            "Windows could not start a desktop restart session ({status})."
        ));
    }
    let session = RestartSession(handle);
    // SAFETY: Register one exact process identity; no file or service resources are registered.
    let status = unsafe { RmRegisterResources(session.0, 0, null(), 1, target, 0, null()) };
    if status != 0 {
        return Err(format!(
            "Windows could not register the selected desktop app ({status})."
        ));
    }
    let (mut needed, mut count, mut reboot_reasons) = (0, 1, 0);
    let mut affected = RM_PROCESS_INFO::default();
    // SAFETY: The process buffer has room for the single entry advertised by count.
    let status = unsafe {
        RmGetList(
            session.0,
            &mut needed,
            &mut count,
            &mut affected,
            &mut reboot_reasons,
        )
    };
    if status == 0 && count == 0 {
        return Ok(false);
    }
    if status != 0
        || count != 1
        || reboot_reasons != 0
        || affected.Process.dwProcessId != target.dwProcessId
        || filetime_value(affected.Process.ProcessStartTime)
            != filetime_value(target.ProcessStartTime)
    {
        return Err("Windows could not isolate the selected desktop instance for restart.".into());
    }
    // Closing the last window leaves the Windows desktop app running. Restart Manager
    // requests an orderly application shutdown so it can save its session first.
    // SAFETY: This session describes only the verified target. Zero flags disallow a forced shutdown.
    let status = unsafe { RmShutdown(session.0, 0, None) };
    if status != 0 {
        return Err(format!(
            "Windows could not quit the selected desktop app ({status})."
        ));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_manifest_desktop_entry_matches() {
        let stable = format!("{STABLE_FAMILY}!App");
        let beta = format!("{BETA_FAMILY}!App");
        assert_eq!(
            desktop_edition(
                STABLE_FAMILY,
                &stable,
                r"C:\WindowsApps\Codex\app\ChatGPT.exe"
            ),
            Some(DesktopEdition::Stable),
        );
        assert_eq!(
            desktop_edition(
                BETA_FAMILY,
                &beta,
                r"C:\WindowsApps\CodexBeta\app\ChatGPT (Beta).exe"
            ),
            Some(DesktopEdition::Beta),
        );
        for path in [
            r"C:\WindowsApps\Codex\app\resources\codex.exe",
            r"C:\WindowsApps\Codex\app\resources\codex-command-runner.exe",
            r"C:\Users\me\AppData\Local\OpenAI\Codex\bin\codex.exe",
        ] {
            assert_eq!(desktop_edition(STABLE_FAMILY, &stable, path), None);
        }
        assert_eq!(
            desktop_edition(
                STABLE_FAMILY,
                &format!("{STABLE_FAMILY}!CodexChromeNativeHost"),
                r"C:\WindowsApps\Codex\app\ChatGPT.exe"
            ),
            None,
        );
    }

    #[test]
    fn restart_does_not_open_an_app_for_a_missing_instance() {
        assert_eq!(restart("0:0"), Ok(RestartOutcome::NotRunning));
    }
}
