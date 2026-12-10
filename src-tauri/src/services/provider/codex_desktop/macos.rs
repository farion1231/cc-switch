use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::NSString;

use super::{DesktopClient, DesktopEdition, DesktopProcess, ProviderDesktop, RestartOutcome};

const BUNDLE_ID: &str = "com.openai.codex";

struct Instance {
    process: DesktopProcess,
    app: Retained<NSRunningApplication>,
    bundle: PathBuf,
}

fn instances() -> Vec<Instance> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(BUNDLE_ID))
        .to_vec()
        .into_iter()
        .filter_map(|app| {
            if app.isTerminated() {
                return None;
            }
            let pid = app.processIdentifier();
            let started = app.launchDate()?.timeIntervalSince1970();
            let bundle = app.bundleURL()?.path()?.to_string();
            if pid <= 0 || !started.is_finite() || started <= 0.0 {
                return None;
            }
            Some(Instance {
                process: DesktopProcess {
                    client: DesktopClient {
                        id: format!("{pid}:{}", started.to_bits()),
                        edition: DesktopEdition::Stable,
                    },
                    started_ms: (started * 1000.0) as u64,
                },
                app,
                bundle: PathBuf::from(bundle),
            })
        })
        .collect()
}

pub(super) fn processes() -> Vec<DesktopProcess> {
    autoreleasepool(|_| instances().into_iter().map(|entry| entry.process).collect())
}

pub(super) fn restart(id: &str) -> Result<RestartOutcome, String> {
    autoreleasepool(|_| {
        let Some(instance) = instances()
            .into_iter()
            .find(|entry| entry.process.client.id == id)
        else {
            return Ok(RestartOutcome::NotRunning);
        };
        if !signed_bundle(&instance.bundle, BUNDLE_ID, "2DC432GLL2") {
            return Err("The selected desktop app could not be verified.".into());
        }
        if !quit_and_reopen(&instance.app, &instance.bundle)? {
            return Ok(RestartOutcome::NotRunning);
        }
        wait_for_reopen(|| {
            instances()
                .iter()
                .any(|entry| entry.bundle == instance.bundle && entry.process.client.id != id)
        })
    })
}

fn quit_and_reopen(app: &NSRunningApplication, bundle: &Path) -> Result<bool, String> {
    if !app.terminate() {
        return if app.isTerminated() {
            Ok(false)
        } else {
            Err("macOS did not accept the quit request for the selected desktop app.".into())
        };
    }
    if !wait_until(|| app.isTerminated()) {
        return Err(
            "The desktop app did not exit. Quit it from its own menu and reopen it.".into(),
        );
    }
    let launched = Command::new("/usr/bin/open")
        .arg("-n")
        .arg(bundle)
        .status()
        .map_err(|error| error.to_string())?;
    if !launched.success() {
        return Err("macOS could not reopen the selected desktop app.".into());
    }
    Ok(true)
}

fn wait_for_reopen(reopened: impl FnMut() -> bool) -> Result<RestartOutcome, String> {
    if wait_until(reopened) {
        Ok(RestartOutcome::Restarted)
    } else {
        Err("macOS accepted the launch request, but the desktop app has not appeared yet.".into())
    }
}

pub(super) fn restart_provider(app: ProviderDesktop) -> Result<RestartOutcome, String> {
    let (bundle_id, team_id) = match app {
        ProviderDesktop::Claude => ("com.anthropic.claudefordesktop", "Q6L2SF6YDW"),
        ProviderDesktop::Antigravity => ("com.google.antigravity", "EQHXZ8M8AV"),
    };
    autoreleasepool(|_| {
        let identifier = NSString::from_str(bundle_id);
        let Some((running, bundle)) =
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&identifier)
                .to_vec()
                .into_iter()
                .find_map(|app| {
                    let bundle = PathBuf::from(app.bundleURL()?.path()?.to_string());
                    (!app.isTerminated() && signed_bundle(&bundle, bundle_id, team_id))
                        .then_some((app, bundle))
                })
        else {
            return Ok(RestartOutcome::NotRunning);
        };
        if !quit_and_reopen(&running, &bundle)? {
            return Ok(RestartOutcome::NotRunning);
        }
        wait_for_reopen(|| {
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&identifier)
                .to_vec()
                .into_iter()
                .any(|app| {
                    !app.isTerminated()
                        && app
                            .bundleURL()
                            .and_then(|url| url.path())
                            .is_some_and(|path| PathBuf::from(path.to_string()) == bundle)
                })
        })
    })
}

fn signed_bundle(bundle: &Path, bundle_id: &str, team_id: &str) -> bool {
    let requirement = format!(
        "-R=identifier \"{bundle_id}\" and anchor apple generic and certificate leaf[subject.OU] = \"{team_id}\""
    );
    Command::new("/usr/bin/codesign")
        .arg("--verify")
        .arg(requirement)
        .arg(bundle)
        .output()
        .is_ok_and(|output| output.status.success())
}

fn wait_until(mut reached: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if reached() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}
