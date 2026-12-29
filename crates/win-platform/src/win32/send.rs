#![allow(unsafe_code)]

use core_types::BackendError;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};

pub(crate) fn send_inputs(inputs: &[INPUT]) -> Result<(), BackendError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let expected = u32::try_from(inputs.len()).unwrap_or(u32::MAX);
    // SAFETY: `inputs` 是非空有效切片，生命周期覆盖整个同步 SendInput 调用；cbSize 为 x64 正确的 INPUT 大小 40。
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent < expected {
        // SAFETY: GetLastError 不访问任何指针，在 SendInput 返回不足后立即读取当前线程错误码。
        let os_error = unsafe { GetLastError().0 };
        return Err(BackendError::send_partial(
            expected,
            sent,
            os_error,
            "模拟输入被系统拦截或部分发送失败（目标程序可能以更高权限运行，可能受到 UIPI 权限限制）",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn keyboard_fields(input: &INPUT) -> Option<(u16, u16, u32, usize)> {
    if input.r#type != windows::Win32::UI::Input::KeyboardAndMouse::INPUT_KEYBOARD {
        return None;
    }
    // SAFETY: 已确认 input.r#type == INPUT_KEYBOARD，Anonymous.ki 为有效的 KEYBDINPUT 成员；仅读取 Copy 标量字段。
    let (vk, scan, flags, extra) = unsafe {
        let ki = &input.Anonymous.ki;
        (ki.wVk.0, ki.wScan, ki.dwFlags.0, ki.dwExtraInfo)
    };
    Some((vk, scan, flags, extra))
}

#[cfg(test)]
pub(crate) fn mouse_fields(input: &INPUT) -> Option<(i32, i32, u32, u32, usize)> {
    if input.r#type != windows::Win32::UI::Input::KeyboardAndMouse::INPUT_MOUSE {
        return None;
    }
    // SAFETY: 已确认 input.r#type == INPUT_MOUSE，Anonymous.mi 为有效的 MOUSEINPUT 成员；仅读取 Copy 标量字段。
    let (dx, dy, data, flags, extra) = unsafe {
        let mi = &input.Anonymous.mi;
        (mi.dx, mi.dy, mi.mouseData, mi.dwFlags.0, mi.dwExtraInfo)
    };
    Some((dx, dy, data, flags, extra))
}
