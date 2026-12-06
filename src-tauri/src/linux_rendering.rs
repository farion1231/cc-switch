use std::env;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

use webkit2gtk::{HardwareAccelerationPolicy, Settings, SettingsExt, WebViewExt};

const DISABLE_DMABUF: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
const DISABLE_COMPOSITING: &str = "WEBKIT_DISABLE_COMPOSITING_MODE";
const FORCE_SHM: &str = "WEBKIT_DMABUF_RENDERER_FORCE_SHM";

/// WebKitGTK 2.54.4 works around the GL/EGL fence fd leak in NVIDIA 580
/// drivers (WebKit #81392). With older builds the web process runs out of
/// its 1024 fds after hours of accelerated compositing and the window hangs
/// (#10333). Requiring 2.54 also covers the SHM override (2.44) and the
/// Debian/Ubuntu NVIDIA check fixed in Debian #1142771, so no
/// WEBKIT_FORCE_DMABUF_RENDERER workaround is needed.
const MIN_ACCELERATED_VERSION: (u32, u32, u32) = (2, 54, 4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rendering {
    Software,
    Accelerated,
    CompositingDisabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RenderDeviceStatus {
    Unavailable,
    Ready,
    Vmware,
}

fn rendering_mode(
    version: (u32, u32, u32),
    disable_gpu: bool,
    disable_dmabuf: Option<&OsStr>,
    disable_compositing: Option<&OsStr>,
    render_device_status: impl FnOnce() -> RenderDeviceStatus,
) -> Rendering {
    let disabled = |value: Option<&OsStr>| value.is_some_and(|value| value != "0");
    if disable_gpu || disabled(disable_dmabuf) || version < MIN_ACCELERATED_VERSION {
        return Rendering::Software;
    }

    match render_device_status() {
        RenderDeviceStatus::Unavailable => Rendering::Software,
        RenderDeviceStatus::Ready if disabled(disable_compositing) => {
            Rendering::CompositingDisabled
        }
        RenderDeviceStatus::Ready => Rendering::Accelerated,
        RenderDeviceStatus::Vmware => Rendering::CompositingDisabled,
    }
}

pub(crate) fn configure_environment() -> Rendering {
    // SAFETY: These functions report the linked WebKitGTK version without initializing GTK.
    let version = unsafe {
        (
            webkit2gtk::ffi::webkit_get_major_version(),
            webkit2gtk::ffi::webkit_get_minor_version(),
            webkit2gtk::ffi::webkit_get_micro_version(),
        )
    };
    let rendering = rendering_mode(
        version,
        env::var_os("CC_SWITCH_DISABLE_GPU").as_deref() == Some(OsStr::new("1")),
        env::var_os(DISABLE_DMABUF).as_deref(),
        env::var_os(DISABLE_COMPOSITING).as_deref(),
        || render_device_status(Path::new("/dev/dri"), Path::new("/sys/class/drm")),
    );
    if rendering == Rendering::CompositingDisabled {
        // WebKitGTK's VMware issue is limited to accelerated compositing.
        env::set_var(DISABLE_COMPOSITING, "1");
    }
    match rendering {
        Rendering::Software => {
            // Keep the backing store and the per-view policy in agreement.
            env::set_var(DISABLE_DMABUF, "1");
            env::set_var(DISABLE_COMPOSITING, "1");
        }
        Rendering::Accelerated | Rendering::CompositingDisabled => {
            // Keep the shared-memory transport while avoiding GBM export, GTK's
            // DMA-BUF import and the associated NVIDIA/Wayland failures
            // (Tauri #9394, WebKit #324551).
            if env::var_os(FORCE_SHM).is_none() {
                env::set_var(FORCE_SHM, "1");
            }
        }
    }
    rendering
}

impl Rendering {
    pub(crate) fn supports_transparent_windows(self) -> bool {
        if self == Self::Software || env::var_os(FORCE_SHM).is_none_or(|value| value == "0") {
            return false;
        }
        // WebKit checks the shared backing-store transport and GTK GL support
        // before accepting Always. Probe before building a transparent window,
        // including in lightweight mode when there is no main WebView.
        let settings = Settings::new();
        settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
        settings.hardware_acceleration_policy() == HardwareAccelerationPolicy::Always
    }

    pub(crate) fn configure_webview(self, view: &tauri::Webview) {
        let label = view.label().to_owned();
        if let Err(error) = view.with_webview(move |webview| {
            if let Some(settings) = WebViewExt::settings(&webview.inner()) {
                let policy = match self {
                    Self::Software => HardwareAccelerationPolicy::Never,
                    Self::Accelerated | Self::CompositingDisabled => {
                        HardwareAccelerationPolicy::Always
                    }
                };
                settings.set_hardware_acceleration_policy(policy);
                let effective = settings.hardware_acceleration_policy();
                log::info!("Linux: WebKitGTK acceleration policy for {label}: {effective:?} (requested {policy:?})");
            } else {
                log::warn!("Linux: WebKitGTK settings unavailable for {label}");
            }
        }) {
            log::warn!("Linux: failed to configure WebView {}: {error}", view.label());
        }
    }
}

fn render_device_status(dri: &Path, sysfs: &Path) -> RenderDeviceStatus {
    let Ok(entries) = fs::read_dir(dri) else {
        return RenderDeviceStatus::Unavailable;
    };

    let mut found_render_node = false;
    let mut found_vmware = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return RenderDeviceStatus::Unavailable;
        };
        let name = entry.file_name();
        if !name.as_encoded_bytes().starts_with(b"renderD") {
            continue;
        }
        let Ok(device) = OpenOptions::new().read(true).write(true).open(entry.path()) else {
            return RenderDeviceStatus::Unavailable;
        };
        let Ok(driver) = fs::read_link(sysfs.join(&name).join("device/driver")) else {
            return RenderDeviceStatus::Unavailable;
        };
        // WebKitGTK 2.44.2 has broken compositing with VMware 3D acceleration.
        // See WebKit#278777 and Debian#1078769. Disable only that path for vmwgfx.
        if driver.file_name() == Some(OsStr::new("vmwgfx")) {
            found_vmware = true;
        }
        // WebKit can choose either GPU on a hybrid system. Retain the fallback
        // if any candidate fails the same query that broke EGL in #986.
        if driver.file_name() == Some(OsStr::new("amdgpu")) && !amd_acceleration_ready(&device) {
            return RenderDeviceStatus::Unavailable;
        }
        found_render_node = true;
    }
    if !found_render_node {
        RenderDeviceStatus::Unavailable
    } else if found_vmware {
        RenderDeviceStatus::Vmware
    } else {
        RenderDeviceStatus::Ready
    }
}

fn amd_acceleration_ready(device: &File) -> bool {
    // Linux UAPI: struct drm_amdgpu_info with its unused union zeroed.
    #[repr(C)]
    struct AmdGpuInfo {
        return_pointer: u64,
        return_size: u32,
        query: u32,
        query_data: [u32; 4],
    }

    const DRM_IOCTL_AMDGPU_INFO: libc::Ioctl = libc::_IOW::<AmdGpuInfo>(b'd' as u32, 0x45);
    const AMDGPU_INFO_ACCEL_WORKING: u32 = 0;
    let mut working = 0_u32;
    let info = AmdGpuInfo {
        return_pointer: std::ptr::from_mut(&mut working) as usize as u64,
        return_size: size_of::<u32>() as u32,
        query: AMDGPU_INFO_ACCEL_WORKING,
        query_data: [0; 4],
    };

    loop {
        // SAFETY: The fd stays open and both the ABI request and its output pointer
        // are valid for the duration of this synchronous, read-only driver query.
        let result = unsafe { libc::ioctl(device.as_raw_fd(), DRM_IOCTL_AMDGPU_INFO, &info) };
        if result == 0 {
            return working != 0;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn requires_fence_leak_fix_and_working_render_devices() {
        // 2.50.4 is what Ubuntu 22.04 ships; it predates the NVIDIA fd-leak fix.
        for version in [(2, 42, 0), (2, 50, 4), (2, 54, 3)] {
            assert_eq!(
                rendering_mode(version, false, None, None, || unreachable!()),
                Rendering::Software
            );
        }
        assert_eq!(
            rendering_mode((2, 54, 4), false, None, None, || {
                RenderDeviceStatus::Unavailable
            }),
            Rendering::Software
        );
        assert_eq!(
            rendering_mode((2, 54, 4), false, None, None, || RenderDeviceStatus::Ready),
            Rendering::Accelerated
        );
        assert_eq!(
            rendering_mode((2, 54, 4), false, None, None, || RenderDeviceStatus::Vmware),
            Rendering::CompositingDisabled
        );
    }

    #[test]
    fn rendering_overrides_select_their_requested_mode() {
        let zero = Some(OsStr::new("0"));
        let one = Some(OsStr::new("1"));
        assert_eq!(
            rendering_mode((2, 54, 4), true, zero, zero, || unreachable!()),
            Rendering::Software
        );
        assert_eq!(
            rendering_mode((2, 54, 4), false, one, zero, || unreachable!()),
            Rendering::Software
        );
        assert_eq!(
            rendering_mode((2, 54, 4), false, zero, one, || RenderDeviceStatus::Ready),
            Rendering::CompositingDisabled
        );
        assert_eq!(
            rendering_mode((2, 54, 4), false, zero, zero, || RenderDeviceStatus::Ready),
            Rendering::Accelerated
        );
    }

    #[test]
    fn rejects_an_openable_amd_node_when_the_acceleration_query_fails() {
        let dri = tempfile::tempdir().unwrap();
        let sysfs = tempfile::tempdir().unwrap();
        symlink("/dev/null", dri.path().join("renderD128")).unwrap();
        let amdgpu = sysfs.path().join("renderD128/device");
        fs::create_dir_all(&amdgpu).unwrap();
        symlink("/sys/bus/pci/drivers/amdgpu", amdgpu.join("driver")).unwrap();

        // The device opens successfully, but /dev/null rejects the AMD ioctl.
        assert_eq!(
            render_device_status(dri.path(), sysfs.path()),
            RenderDeviceStatus::Unavailable
        );
    }

    #[test]
    fn detects_vmware_render_nodes_for_compositing_fallback() {
        let dri = tempfile::tempdir().unwrap();
        let sysfs = tempfile::tempdir().unwrap();
        symlink("/dev/null", dri.path().join("renderD128")).unwrap();
        let vmwgfx = sysfs.path().join("renderD128/device");
        fs::create_dir_all(&vmwgfx).unwrap();
        symlink("/sys/bus/pci/drivers/vmwgfx", vmwgfx.join("driver")).unwrap();

        assert_eq!(
            render_device_status(dri.path(), sysfs.path()),
            RenderDeviceStatus::Vmware
        );
    }
}
