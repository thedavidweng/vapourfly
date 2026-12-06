//! Signed in-app updates for the desktop GUI.

use std::process::Command;

const VERIFYING_KEY: [u8; 32] = *include_bytes!("updater.pub");

pub fn supported() -> bool {
    std::env::var_os("APPIMAGE").is_none()
}

fn target() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos-aarch64"
    } else if cfg!(windows) {
        "windows-x86_64"
    } else {
        "linux-x86_64"
    }
}

fn builder() -> self_update::backends::github::UpdateBuilder {
    let mut b = self_update::backends::github::Update::configure();
    b.repo_owner("thedavidweng")
        .repo_name("vapourfly")
        .target(target())
        .current_version(env!("CARGO_PKG_VERSION"))
        .verifying_keys([VERIFYING_KEY])
        // Vapourfly is pre-1.0 and minor releases may break compatibility;
        // install the newest release the notice announced rather than only a
        // semver-compatible patch release.
        .update_strategy(self_update::update::UpdateStrategy::Latest)
        .no_confirm(true)
        .show_output(false);
    if cfg!(target_os = "macos") {
        b.bin_name("vapourfly-gui")
            .bundle_path_in_archive("vapourfly-macos-aarch64/Vapourfly.app");
    } else if cfg!(windows) {
        b.bin_name("vapourfly-gui")
            .bin_path_in_archive("vapourfly-windows-x86_64/vapourfly-gui.exe");
    } else {
        b.bin_name("vapourfly-gui")
            .bin_path_in_archive("vapourfly-linux-x86_64/vapourfly-gui");
    }
    b
}

/// Check the newest GitHub release once. Returns `Some(version)` only when it
/// is semver-newer than the running GUI.
pub fn latest_available_version() -> Result<Option<String>, String> {
    let update = builder().build().map_err(|e| e.to_string())?;
    let releases = update.get_latest_release().map_err(|e| e.to_string())?;
    let Some(release) = releases.latest() else {
        return Ok(None);
    };
    let version = release.version().trim_start_matches('v');
    if self_update::version::bump_is_greater(env!("CARGO_PKG_VERSION"), version)
        .map_err(|e| e.to_string())?
    {
        Ok(Some(version.to_string()))
    } else {
        Ok(None)
    }
}

/// Download, verify, install, and relaunch the GUI. This function exits the
/// process after a successful install; errors are returned before relaunch.
pub fn install_and_relaunch() -> Result<(), String> {
    // Resolve the launch path before replacing the executable: on Linux,
    // `current_exe()` can gain a `(deleted)` suffix once the old inode is
    // swapped out from under the running process.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let update = builder().build().map_err(|e| e.to_string())?;
    update.update().map_err(|e| e.to_string())?;

    if cfg!(target_os = "macos") {
        let bundle = exe
            .ancestors()
            .nth(3)
            .ok_or_else(|| format!("no .app bundle ancestor for {}", exe.display()))?;
        Command::new("open")
            .arg("-n")
            .arg(bundle)
            .spawn()
            .map_err(|e| e.to_string())?;
    } else {
        Command::new(exe).spawn().map_err(|e| e.to_string())?;
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn supported_is_disabled_inside_appimage() {
        let original = std::env::var_os("APPIMAGE");
        unsafe {
            std::env::set_var("APPIMAGE", "/tmp/Vapourfly.AppImage");
        }
        assert!(!supported());
        unsafe {
            std::env::remove_var("APPIMAGE");
        }
        assert!(supported());
        unsafe {
            match original {
                Some(value) => std::env::set_var("APPIMAGE", value),
                None => std::env::remove_var("APPIMAGE"),
            }
        }
    }

    #[test]
    fn target_matches_platform_archive_names() {
        let expected = if cfg!(target_os = "macos") {
            "macos-aarch64"
        } else if cfg!(windows) {
            "windows-x86_64"
        } else {
            "linux-x86_64"
        };
        assert_eq!(target(), expected);
    }

    #[test]
    fn verifying_key_is_raw_ed25519_public_key() {
        assert_eq!(VERIFYING_KEY.len(), 32);
    }
}
