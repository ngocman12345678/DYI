//! Per-user (HKCU, zero-Admin) Windows protocol & file association for `magnet:` links
//! from Chrome/Edge/Firefox and double-clicking `.torrent` files in File Explorer.

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::process::{Command, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn run_reg(args: &[&str]) -> Result<String, String> {
    let out = Command::new("reg.exe")
        .args(args)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("reg.exe failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Check if `HKCU\Software\Classes\magnet` is currently linked to this executable.
#[cfg(windows)]
pub fn is_browser_linked() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe_lower = exe.to_string_lossy().to_lowercase();
    match run_reg(&["query", r"HKCU\Software\Classes\magnet\shell\open\command", "/ve"]) {
        Ok(stdout) => stdout.to_lowercase().contains(&exe_lower),
        Err(_) => false,
    }
}

/// Register `magnet:` URL protocol and `.torrent` file association under `HKCU\Software\Classes`
/// (requires ZERO Administrator/UAC elevation!).
#[cfg(windows)]
pub fn register_browser_association() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let exe_str = exe.to_string_lossy();
    let open_cmd = format!(r#""{}" "%1""#, exe_str);
    let icon_val = format!(r#""{}",0"#, exe_str);

    // 1. Register magnet: URL protocol
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\magnet",
        "/ve",
        "/d",
        "URL:Magnet Protocol",
        "/f",
    ])?;
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\magnet",
        "/v",
        "URL Protocol",
        "/d",
        "",
        "/f",
    ])?;
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\magnet\DefaultIcon",
        "/ve",
        "/d",
        &icon_val,
        "/f",
    ])?;
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\magnet\shell\open\command",
        "/ve",
        "/d",
        &open_cmd,
        "/f",
    ])?;

    // 2. Register .torrent file association
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\.torrent",
        "/ve",
        "/d",
        "GlassIsland.Torrent",
        "/f",
    ])?;
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\GlassIsland.Torrent",
        "/ve",
        "/d",
        "BitTorrent File",
        "/f",
    ])?;
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\GlassIsland.Torrent\DefaultIcon",
        "/ve",
        "/d",
        &icon_val,
        "/f",
    ])?;
    run_reg(&[
        "add",
        r"HKCU\Software\Classes\GlassIsland.Torrent\shell\open\command",
        "/ve",
        "/d",
        &open_cmd,
        "/f",
    ])?;

    Ok(())
}

/// Remove our `HKCU\Software\Classes` magnet: and .torrent entries cleanly.
#[cfg(windows)]
pub fn unregister_browser_association() -> Result<(), String> {
    let _ = run_reg(&["delete", r"HKCU\Software\Classes\magnet", "/f"]);
    let _ = run_reg(&["delete", r"HKCU\Software\Classes\GlassIsland.Torrent", "/f"]);
    if let Ok(out) = run_reg(&["query", r"HKCU\Software\Classes\.torrent", "/ve"]) {
        if out.contains("GlassIsland.Torrent") {
            let _ = run_reg(&["delete", r"HKCU\Software\Classes\.torrent", "/f"]);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn is_browser_linked() -> bool {
    false
}

#[cfg(not(windows))]
pub fn register_browser_association() -> Result<(), String> {
    Err("Browser association is Windows-only".to_string())
}

#[cfg(not(windows))]
pub fn unregister_browser_association() -> Result<(), String> {
    Ok(())
}
