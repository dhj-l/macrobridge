#![allow(unsafe_code)]

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: OwnedHandle 独占持有 OpenProcess 返回的有效句柄，Drop 时只关闭一次且之后不再使用。
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// 当前前台窗口是否属于本进程：`GetForegroundWindow` → `GetWindowThreadProcessId` 与 `GetCurrentProcessId` 比对。
/// 无前台窗口或查询失败一律返回 false（调用方据此显示后台浮层提示）。
pub(crate) fn foreground_window_belongs_to_current_process() -> bool {
    // SAFETY: GetForegroundWindow 无参数只读查询；空句柄表示当前无前台窗口。
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return false;
    }
    let mut pid = 0_u32;
    // SAFETY: hwnd 为 GetForegroundWindow 返回的有效窗口句柄（已判空）；pid 为栈上可写 u32。
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread_id == 0 || pid == 0 {
        return false;
    }
    // SAFETY: GetCurrentProcessId 无参数且仅返回当前进程 ID，不访问内存指针。
    let current_pid = unsafe { GetCurrentProcessId() };
    pid == current_pid
}

/// 取当前前台窗口所属进程的完整 exe 路径；桌面/无权限/系统进程/任何失败返回 `None`（绝不 panic）。
pub(crate) fn foreground_process_path() -> Option<String> {
    // SAFETY: GetForegroundWindow 无参数只读查询；返回空句柄表示无前台窗口。
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0_u32;
    // SAFETY: hwnd 为 GetForegroundWindow 返回的有效窗口句柄（已判空）；pid 为栈上可写 u32。
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread_id == 0 || pid == 0 {
        return None;
    }
    // SAFETY: pid 来自有效前台窗口；只请求 PROCESS_QUERY_LIMITED_INFORMATION 查询权限，不修改目标进程。
    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) if !h.0.is_null() => h,
        _ => return None,
    };
    let _guard = OwnedHandle(process);
    let mut buf = [0_u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buf 为栈上 1024 个 UTF-16 单元缓冲区，len 初始化为容量；成功时写入不超过 len 个字符并回写实际长度。
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    if ok.is_err() || len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    if path.trim().is_empty() {
        None
    } else {
        Some(path)
    }
}
