#![allow(unsafe_code)]

//! 极窄 `CreateProcessW` 封装：仅接受完整绝对路径，命令行恒为空，不等待退出。

use std::mem::size_of;

use core_types::LaunchStyle;
use windows::core::PCWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    CreateProcessW, CREATE_NO_WINDOW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
    STARTF_USESHOWWINDOW, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
};

use crate::win_str::to_wide_null;

fn show_command(style: LaunchStyle) -> (u16, PROCESS_CREATION_FLAGS) {
    match style {
        LaunchStyle::Normal => (SW_SHOWNORMAL.0 as u16, PROCESS_CREATION_FLAGS(0)),
        LaunchStyle::Hidden => (SW_HIDE.0 as u16, CREATE_NO_WINDOW),
        LaunchStyle::Maximized => (SW_SHOWMAXIMIZED.0 as u16, PROCESS_CREATION_FLAGS(0)),
        LaunchStyle::Minimized => (SW_SHOWMINIMIZED.0 as u16, PROCESS_CREATION_FLAGS(0)),
        LaunchStyle::NoActivate => (SW_SHOWNOACTIVATE.0 as u16, PROCESS_CREATION_FLAGS(0)),
    }
}

/// 以完整绝对路径启动进程（`lpApplicationName = path`、`lpCommandLine = NULL`），
/// 成功后立即关闭进程与线程句柄，不等待进程退出。返回 `Err(系统错误码)`。
pub(crate) fn launch_process(path: &str, style: LaunchStyle) -> Result<(), u32> {
    let app = to_wide_null(path).ok_or(87_u32)?;
    let (show, flags) = show_command(style);
    let mut si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: show,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: `app` 是本函数内有效的 NUL 结尾 UTF-16 缓冲区；`lpCommandLine = NULL` 表示不带任何参数，
    // 不经过 shell/PATH 查找；`si`/`pi` 均为栈上有效可写结构体，调用成功时系统写入有效句柄，
    // 随即在下方 CloseHandle 关闭，绝不泄漏。
    let created = unsafe {
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            None,
            None,
            None,
            false,
            flags,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )
    };
    let _ = &mut si;
    if let Err(err) = created {
        return Err(err.code().0 as u32);
    }
    // SAFETY: `pi.hThread`/`pi.hProcess` 为 CreateProcessW 成功返回的有效句柄，各关闭一次且此后不再使用。
    unsafe {
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    Ok(())
}
