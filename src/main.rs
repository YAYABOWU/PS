//! 无敌 v3.0 入口：无参数时启动图形界面，带参数时进入命令行模式。
//!
//! 发布版使用 Windows 图形子系统（不弹出额外的黑色控制台窗口）；
//! 命令行模式会附加到父进程控制台，因此从 cmd / PowerShell 调用仍能看到输出。

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use wudi::{cli, gui};

#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console() {
    // ATTACH_PARENT_PROCESS = (DWORD)-1
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn attach_parent_console() {}

#[cfg(windows)]
fn show_fatal_message(title: &str, text: &str) {
    let wide = |s: &str| -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    };
    let t = wide(text);
    let c = wide(title);
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            std::ptr::null_mut(),
            t.as_ptr(),
            c.as_ptr(),
            windows_sys::Win32::UI::WindowsAndMessaging::MB_OK
                | windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_fatal_message(_title: &str, _text: &str) {}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        attach_parent_console();
        let code = cli::run_cli(&args);
        std::process::exit(code);
    }

    if let Err(e) = gui::run_gui() {
        eprintln!("启动图形界面失败: {}", e);
        show_fatal_message(
            "无敌 v3.0",
            &format!(
                "无法启动图形界面：{}\n\n请确认显卡驱动支持 OpenGL，或改用命令行模式（wudi --help）。",
                e
            ),
        );
        std::process::exit(1);
    }
}
