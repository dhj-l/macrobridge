#![allow(unsafe_code)]

use core::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::Globalization::GetACP;
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenUIAccess, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcessToken, ReleaseMutex,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_SHOWNORMAL,
};

pub(crate) struct MutexHandleInfo {
    pub handle: usize,
    pub already_exists: bool,
}

struct OwnedKernelHandle(HANDLE);

impl Drop for OwnedKernelHandle {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: OwnedKernelHandle 独占持有该有效内核句柄，Drop 时只关闭一次且不再使用。
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn set_dpi_per_monitor_v2() -> Result<(), u32> {
    // SAFETY: DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 是 Win32 预定义常量句柄，不引用进程内存。
    match unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        Ok(()) => Ok(()),
        Err(e) => {
            // SAFETY: GetLastError 仅读取当前线程错误码，不访问指针；紧跟失败调用读取有效。
            let le = unsafe { GetLastError().0 };
            Err(if le != 0 { le } else { e.code().0 as u32 })
        }
    }
}

pub(crate) fn virtual_screen_metrics() -> (i32, i32, i32, i32) {
    // SAFETY: GetSystemMetrics 为纯查询函数，SM_X/Y/CX/CYVIRTUALSCREEN 均为合法系统度量索引，无指针参数。
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// 当前进程内存快照（WorkingSetSize, PagefileUsage）。仅用于性能基准/诊断，失败返回 None。
pub(crate) fn current_process_memory() -> Option<(u64, u64)> {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};

    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: GetCurrentProcess 返回当前进程伪句柄（无需关闭）；counters 指向栈上有效结构体，
    // 且 cb 已按结构体大小初始化，GetProcessMemoryInfo 成功时填充该结构体。
    let ok =
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb).is_ok() };
    if ok {
        Some((
            counters.WorkingSetSize as u64,
            counters.PagefileUsage as u64,
        ))
    } else {
        None
    }
}

pub(crate) fn is_process_elevated() -> bool {
    // SAFETY: GetCurrentProcess 返回当前进程的伪句柄常量，调用本身无副作用且无需关闭。
    let process = unsafe { GetCurrentProcess() };
    let mut token = HANDLE::default();
    // SAFETY: process 为有效伪句柄，&mut token 指向栈上有效 HANDLE 变量，OpenProcessToken 成功时返回有效令牌句柄。
    let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok() };
    if !opened || token.0.is_null() {
        return false;
    }
    let guard = OwnedKernelHandle(token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut return_len = 0_u32;
    // SAFETY: guard.0 为未关闭的有效访问令牌句柄；elevation 指向大小为 TOKEN_ELEVATION 的可写内存，长度参数匹配。
    let ok = unsafe {
        GetTokenInformation(
            guard.0,
            TokenElevation,
            Some(std::ptr::from_mut(&mut elevation).cast::<c_void>()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_len,
        )
        .is_ok()
    };
    ok && elevation.TokenIsElevated != 0
}

/// 查询当前进程令牌的 `TokenUIAccess`（信息类 26）：返回非 0 DWORD 表示真正持有 UIAccess 特权。
/// 任何 Win32 调用失败均安全返回 `false`（绝不 panic）。
pub(crate) fn has_ui_access() -> bool {
    // SAFETY: GetCurrentProcess 返回当前进程的伪句柄常量，调用本身无副作用且无需关闭。
    let process = unsafe { GetCurrentProcess() };
    let mut token = HANDLE::default();
    // SAFETY: process 为有效伪句柄，&mut token 指向栈上有效 HANDLE 变量，OpenProcessToken 成功时返回有效令牌句柄。
    let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok() };
    if !opened || token.0.is_null() {
        return false;
    }
    let guard = OwnedKernelHandle(token);
    let mut ui_access = 0_u32;
    let mut return_len = 0_u32;
    // SAFETY: guard.0 为未关闭的有效访问令牌句柄；ui_access 指向大小为 u32 的可写内存，长度参数匹配。
    let ok = unsafe {
        GetTokenInformation(
            guard.0,
            TokenUIAccess,
            Some(std::ptr::from_mut(&mut ui_access).cast::<c_void>()),
            std::mem::size_of::<u32>() as u32,
            &mut return_len,
        )
        .is_ok()
    };
    ok && ui_access != 0
}

pub(crate) fn system_ansi_codepage() -> u32 {
    // SAFETY: GetACP 无参数，仅查询系统当前 ANSI 代码页，不访问进程指针。
    unsafe { GetACP() }
}

pub(crate) fn shell_execute_runas(file_wide: &[u16]) -> (usize, u32) {
    let op_wide: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: op_wide 与 file_wide 均以 NUL 结尾且生命周期覆盖整个同步调用；ShellExecuteW 不修改输入字符串。
    // 调用返回后立即读取同线程 GetLastError，保证错误码未被后续函数调用覆盖。
    unsafe {
        let ret = ShellExecuteW(
            None,
            PCWSTR(op_wide.as_ptr()),
            PCWSTR(file_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        let le = GetLastError().0;
        (ret.0 as usize, le)
    }
}

pub(crate) fn create_named_mutex(wide: &[u16]) -> Result<MutexHandleInfo, u32> {
    // SAFETY: wide 以 NUL 结尾且生命周期覆盖整个同步调用；默认安全属性 None 合法。
    let res = unsafe { CreateMutexW(None, true, PCWSTR(wide.as_ptr())) };
    match res {
        Ok(h) => {
            // SAFETY: CreateMutexW 返回 Ok 分支未执行其他 Win32 调用，GetLastError 仅读取当前线程错误码。
            let le = unsafe { GetLastError().0 };
            Ok(MutexHandleInfo {
                handle: h.0 as usize,
                already_exists: le == ERROR_ALREADY_EXISTS.0,
            })
        }
        Err(e) => {
            // SAFETY: 紧跟失败调用读取当前线程错误码，仅访问线程局部存储。
            let le = unsafe { GetLastError().0 };
            Err(if le != 0 { le } else { e.code().0 as u32 })
        }
    }
}

pub(crate) fn release_mutex_handle(handle: usize) {
    // SAFETY: handle 为 Mutex 句柄数值，ReleaseMutex 失败也不会破坏指针内存；调用方保证仅在持有线程调用。
    unsafe {
        let _ = ReleaseMutex(HANDLE(handle as *mut c_void));
    }
}

pub(crate) fn close_kernel_handle(handle: usize) {
    if handle == 0 {
        return;
    }
    // SAFETY: 调用方保证句柄来自 Create*/Open* 系列成功返回且尚未被关闭；CloseHandle 仅关闭一次内核对象引用。
    unsafe {
        let _ = CloseHandle(HANDLE(handle as *mut c_void));
    }
}
