use std::{fs, thread, time::Duration};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn route(codex: bool) -> Option<(String, String, String)> {
    let path = crate::config::get_app_config_dir().join("live-state.json");
    let state: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let app = state
        .get("apps")?
        .get(if codex { "codex" } else { "claude-desktop" })?;
    Some((
        app.get("mode")?.as_str()?.to_owned(),
        app["proxy_route"].as_str().unwrap_or_default().to_owned(),
        if codex {
            crate::settings::get_settings().current_provider_codex
        } else {
            crate::settings::get_settings().current_provider_claude_desktop
        }
        .unwrap_or_default(),
    ))
}

fn primary(codex: bool) -> Option<(Pid, u64)> {
    let mut s = System::new();
    s.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let ids: Vec<_> = s
        .processes()
        .iter()
        .filter(|(_, p)| {
            if codex {
                p.name().eq_ignore_ascii_case("Codex.exe")
                    || p.name().eq_ignore_ascii_case("ChatGPT.exe")
            } else {
                p.name().eq_ignore_ascii_case("Claude.exe")
            }
        })
        .map(|(id, _)| *id)
        .collect();
    if ids.is_empty() {
        return None;
    }
    s.refresh_processes_specifics(
        ProcessesToUpdate::Some(&ids),
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    let session = s.process(sysinfo::get_current_pid().ok()?)?.session_id()?;
    let mut matches = ids.iter().filter_map(|id| {
        let p = s.process(*id)?;
        let path = p.exe()?.to_string_lossy().to_ascii_lowercase();
        let is_target = if codex {
            path.contains(r"\windowsapps\openai.codex_")
                && (path.ends_with(r"__2p2nqsd0c76g0\app\codex.exe")
                    || path.ends_with(r"__2p2nqsd0c76g0\app\chatgpt.exe"))
        } else {
            path.contains(r"\windowsapps\claude_")
                && path.ends_with(r"__pzs8sxrjxfjjc\app\claude.exe")
        };
        if !is_target
            || p.session_id() != Some(session)
            || p.cmd().is_empty()
            || p.cmd().iter().any(|x| {
                let arg = x.to_string_lossy().to_ascii_lowercase();
                arg.starts_with("--type") || arg.starts_with("--user-data-dir")
            })
        {
            return None;
        }
        Some((*id, p.start_time()))
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn dialog(text: &str, flags: u32) -> i32 {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide("CC Switch").as_ptr(),
            flags | MB_SETFOREGROUND | MB_TOPMOST,
        )
    }
}

fn restart(codex: bool, target: (Pid, u64)) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE | 0x00100000, 0, target.0.as_u32());
        if handle.is_null() {
            return false;
        }
        let stopped = primary(codex) == Some(target)
            && TerminateProcess(handle, 0) != 0
            && WaitForSingleObject(handle, 8000) == 0;
        CloseHandle(handle);
        if !stopped {
            return false;
        }
    }
    thread::sleep(Duration::from_millis(1500));
    if primary(codex).is_none() {
        let Ok(root) = std::env::var("WINDIR") else {
            return false;
        };
        if std::process::Command::new(std::path::Path::new(&root).join("explorer.exe"))
            .arg(if codex {
                r"shell:AppsFolder\OpenAI.Codex_2p2nqsd0c76g0!App"
            } else {
                r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude"
            })
            .spawn()
            .is_err()
        {
            return false;
        }
    }
    (0..12).any(|_| {
        thread::sleep(Duration::from_secs(1));
        primary(codex).is_some()
    })
}

fn enabled(codex: bool) -> bool {
    let s = crate::settings::get_settings();
    if codex {
        s.ask_restart_codex_desktop
    } else {
        s.ask_restart_claude_desktop
    }
}
pub fn watch() {
    thread::spawn(|| {
        let mut last = [None, None];
        loop {
            for (i, previous) in last.iter_mut().enumerate() {
                let codex = i == 1;
                if !enabled(codex) {
                    *previous = None;
                    continue;
                }
                let Some(now) = route(codex) else { continue };
                if previous.as_ref() == Some(&now) {
                    continue;
                }
                thread::sleep(Duration::from_millis(900));
                if route(codex).as_ref() != Some(&now) {
                    continue;
                }
                if previous.replace(now.clone()).is_none() {
                    continue;
                }
                let Some(target) = primary(codex) else {
                    continue;
                };
                let app = if codex {
                    "Codex (ChatGPT)"
                } else {
                    "Claude Desktop"
                };
                let spanish = crate::settings::get_settings().language.as_deref() == Some("es");
                let prompt = if spanish {
                    format!("Cambió la ruta o el proveedor de {app}.\n\n¿Forzar el cierre y reiniciar ahora? Se interrumpirán las tareas activas de la aplicación principal. Los perfiles clonados seguirán abiertos.")
                } else {
                    format!("The route or provider for {app} changed.\n\nForce quit and restart the main app now? This interrupts active tasks. Cloned profiles stay open.")
                };
                if dialog(&prompt, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
                    continue;
                }
                if route(codex).as_ref() != Some(&now) || !enabled(codex) {
                    continue;
                }
                if !restart(codex, target) {
                    dialog(
                        if spanish {
                            "No se pudo confirmar el reinicio."
                        } else {
                            "Could not confirm restart."
                        },
                        MB_OK | MB_ICONWARNING,
                    );
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
}
