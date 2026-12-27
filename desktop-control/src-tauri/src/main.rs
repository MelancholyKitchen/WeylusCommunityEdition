#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Silent CLI mode used by the Desktop shortcut to stop the server without any console popup.
    if std::env::args().any(|arg| arg == "--stop-server") {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut cmd = std::process::Command::new("taskkill.exe");
            cmd.args(["/F", "/IM", "weylus.exe"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(0x08000000);
            let _ = cmd.status();
        }
        return;
    }
    weylus_control_lib::run();
}
