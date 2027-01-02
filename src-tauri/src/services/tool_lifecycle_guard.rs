//! Windows 安装脚本可能在 CC Switch 退出后继续运行。按工具保留一个会话内
//! 的命名对象，直到应用和直接执行命令的子进程都放开它。无需 PID 或过期时间。

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::{Child, Command};
use windows_sys::Win32::Foundation::{DuplicateHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};

pub(crate) struct ToolGuards(Vec<OwnedHandle>);

impl ToolGuards {
    pub(crate) fn acquire(tools: &[&str]) -> Result<Self, String> {
        let mut handles = Vec::with_capacity(tools.len());
        for tool in tools {
            // 只使用已规范化的工具 ID。以对象是否存在判重，不让某个线程持有互斥量。
            let name: Vec<u16> = format!("Local\\com.ccswitch.desktop.lifecycle.{tool}\0")
                .encode_utf16()
                .collect();
            // SAFETY: name is NUL-terminated; a successful call returns one owned handle.
            let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            let error = unsafe { GetLastError() };
            if raw.is_null() {
                return Err(io::Error::from_raw_os_error(error as i32).to_string());
            }
            handles.push(unsafe { OwnedHandle::from_raw_handle(raw) });
            if error == ERROR_ALREADY_EXISTS {
                return Err("TOOL_ACTION_IN_PROGRESS".into());
            }
        }
        Ok(Self(handles))
    }

    pub(crate) fn spawn(&self, command: &mut Command) -> io::Result<Child> {
        let mut child = command.spawn()?;
        for handle in &self.0 {
            let mut remote = std::ptr::null_mut();
            // SAFETY: both handles are live. The duplicate belongs to the child, not us.
            // It needs no access rights and must not propagate to background services.
            let ok = unsafe {
                DuplicateHandle(
                    GetCurrentProcess(),
                    handle.as_raw_handle(),
                    child.as_raw_handle(),
                    &mut remote,
                    0,
                    0,
                    0,
                )
            };
            if ok == 0 {
                // A short command may already have exited. Never abandon a running child:
                // the parent still holds its own guards while draining output and waiting.
                let error = io::Error::last_os_error();
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                log::warn!("[tool-lifecycle] Cannot retain guard in child: {error}");
            }
        }
        Ok(child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    #[test]
    fn child_keeps_tools_busy_after_parent_drops_its_handles() {
        let id = std::process::id();
        let tools: [&str; 2] = [&format!("test-{id}-a"), &format!("test-{id}-b")];
        let guards = ToolGuards::acquire(&tools).unwrap();
        // Keep cmd alive on a pipe instead of guessing how long the command will take.
        let mut command = Command::new("cmd.exe");
        command
            .args(["/D", "/C", "set /p done="])
            .stdin(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = guards.spawn(&mut command).unwrap();
        drop(guards);

        let other = format!("test-{id}-other");
        for tool in tools {
            let retry = ToolGuards::acquire(&[&other, tool]);
            assert_eq!(retry.err().as_deref(), Some("TOOL_ACTION_IN_PROGRESS"));
            // A partially overlapping batch must also release its non-conflicting tools.
            ToolGuards::acquire(&[&other]).unwrap();
        }
        assert!(child.try_wait().unwrap().is_none());
        child.wait().unwrap(); // Closes stdin, allowing cmd to exit.
        ToolGuards::acquire(&tools).unwrap();
    }

    #[test]
    fn failed_spawn_does_not_leave_a_tool_busy() {
        let id = format!("test-{}-missing", std::process::id());
        let dir = tempfile::tempdir().unwrap();
        let mut command = Command::new(dir.path().join("does-not-exist.exe"));
        let guards = ToolGuards::acquire(&[&id]).unwrap();
        assert!(guards.spawn(&mut command).is_err());
        drop(guards);
        ToolGuards::acquire(&[&id]).unwrap();
    }
}
