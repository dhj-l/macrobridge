#![allow(unsafe_code)]

use windows::Win32::Foundation::{GetLastError, HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, HOOKPROC, KBDLLHOOKSTRUCT,
    MSLLHOOKSTRUCT, WINDOWS_HOOK_ID,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MouseHookRaw {
    pub mouse_data: u32,
    pub flags: u32,
    pub extra_info: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyboardHookRaw {
    pub vk_code: u32,
    pub scan_code: u32,
    pub flags: u32,
    pub extra_info: usize,
}

pub(crate) fn install_ll_hook(id: WINDOWS_HOOK_ID, proc: HOOKPROC) -> Result<usize, u32> {
    // SAFETY: id 为 WH_MOUSE_LL/WH_KEYBOARD_LL 低级钩子类型，proc 为进程内静态 extern "system" 函数指针；
    // dwThreadId=0 安装全局低级钩子，低级钩子回调在本进程安装线程上下文执行，hMod 先按 Win32 规则传 None。
    let first = unsafe { SetWindowsHookExW(id, proc, None, 0) };
    if let Ok(h) = first {
        if !h.0.is_null() {
            return Ok(h.0 as usize);
        }
    }
    // 若系统要求非空模块句柄，回退使用当前可执行模块 HINSTANCE 再试一次。
    // SAFETY: GetModuleHandleW(None) 仅查询当前进程主模块句柄，不接收外部指针参数。
    let module = unsafe { GetModuleHandleW(None) };
    if let Ok(hm) = module {
        if !hm.0.is_null() {
            // SAFETY: hm 为当前进程有效模块句柄，转为 HINSTANCE 供 SetWindowsHookExW 定位；proc 为静态函数地址。
            let second = unsafe { SetWindowsHookExW(id, proc, Some(HINSTANCE(hm.0)), 0) };
            if let Ok(h) = second {
                if !h.0.is_null() {
                    return Ok(h.0 as usize);
                }
            }
        }
    }
    // SAFETY: 两次安装均失败后仅读取当前线程错误码，不访问任何指针。
    let le = unsafe { GetLastError().0 };
    Err(if le != 0 { le } else { 0 })
}

pub(crate) fn unhook(hook: usize) {
    if hook == 0 {
        return;
    }
    // SAFETY: hook 为 SetWindowsHookExW 成功返回且未卸载的 HHOOK 数值；重复卸载已被外层 Option 防护。
    unsafe {
        let _ = UnhookWindowsHookEx(HHOOK(hook as *mut core::ffi::c_void));
    }
}

pub(crate) fn call_next(n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    // SAFETY: 原样转发系统传入钩子的 nCode/wParam/lParam；hhk 传 None（0）对低级钩子合法。
    unsafe { CallNextHookEx(None, n_code, w_param, l_param) }
}

pub(crate) fn read_mouse_raw(l_param: LPARAM) -> Option<MouseHookRaw> {
    if l_param.0 == 0 {
        return None;
    }
    // SAFETY: WH_MOUSE_LL 回调在 nCode == HC_ACTION 时由系统保证 lParam 指向本次调用期间有效的 MSLLHOOKSTRUCT；
    // 立即按值复制其中的 Copy 标量字段，不保留指针引用。
    let ptr = l_param.0 as *const MSLLHOOKSTRUCT;
    let raw = unsafe {
        MouseHookRaw {
            mouse_data: (*ptr).mouseData,
            flags: (*ptr).flags,
            extra_info: (*ptr).dwExtraInfo,
        }
    };
    Some(raw)
}

pub(crate) fn read_keyboard_raw(l_param: LPARAM) -> Option<KeyboardHookRaw> {
    if l_param.0 == 0 {
        return None;
    }
    // SAFETY: WH_KEYBOARD_LL 回调在 nCode == HC_ACTION 时由系统保证 lParam 指向本次调用期间有效的 KBDLLHOOKSTRUCT；
    // 立即按值复制 Copy 标量字段，不跨回调保存引用。
    let ptr = l_param.0 as *const KBDLLHOOKSTRUCT;
    let raw = unsafe {
        KeyboardHookRaw {
            vk_code: (*ptr).vkCode,
            scan_code: (*ptr).scanCode,
            flags: (*ptr).flags.0,
            extra_info: (*ptr).dwExtraInfo,
        }
    };
    Some(raw)
}
