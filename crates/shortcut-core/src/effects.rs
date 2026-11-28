use std::io::Write;
use std::process::{Command, Stdio};

/// Side effects delegated by `LauncherSession` to the host UI / operating system shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostSideEffect {
    OpenUrl(String),
    OpenPath(String),
    CopyToClipboard(String),
    CopyImageToClipboard(String),
    ShowHud(String),
    ShowWarning(String),
    OpenSettings(Option<String>),
    HideWindow,
}

/// Default OS-level executor for `OpenUrl`, `OpenPath`, and `CopyToClipboard`.
///
/// The UI shell handles `ShowHud`, `OpenSettings`, and `HideWindow` directly (and can also
/// handle `CopyToClipboard` through GPUI's clipboard API, falling back here if desired).
pub fn execute_os_effect(effect: &HostSideEffect) -> Result<(), String> {
    match effect {
        HostSideEffect::OpenUrl(url) => open_target(url),
        HostSideEffect::OpenPath(path) => open_target(path),
        HostSideEffect::CopyToClipboard(text) => copy_to_clipboard(text),
        HostSideEffect::CopyImageToClipboard(_)
        | HostSideEffect::ShowHud(_)
        | HostSideEffect::ShowWarning(_)
        | HostSideEffect::OpenSettings(_)
        | HostSideEffect::HideWindow => Ok(()),
    }
}

fn open_target(target: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(target);
        c
    };

    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };

    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", target]);
        c
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("failed to open `{target}`: {err}"))?;
    Ok(())
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("pbcopy");

    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = Command::new("wl-copy");
        c
    };

    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("clip");

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("failed to access clipboard: {err}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|err| format!("failed to write clipboard: {err}"))?;
    }

    let _ = child.wait();
    Ok(())
}
