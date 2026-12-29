#![allow(unsafe_code)]

use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
};

pub(crate) fn register_hot_key(id: i32, modifiers: u32, vk: u32) -> Result<(), u32> {
    // SAFETY: hwnd 传 None 注册线程级热键；id/modifiers/vk 为纯整数参数，调用期间本线程已创建消息队列。
    let res = unsafe { RegisterHotKey(None, id, HOT_KEY_MODIFIERS(modifiers), vk) };
    match res {
        Ok(()) => Ok(()),
        Err(e) => {
            // SAFETY: 紧跟失败调用读取当前线程 LastError（例如 1409 ERROR_HOTKEY_ALREADY_REGISTERED）。
            let le = unsafe { GetLastError().0 };
            Err(if le != 0 { le } else { e.code().0 as u32 })
        }
    }
}

pub(crate) fn unregister_hot_key(id: i32) {
    // SAFETY: hwnd 传 None 注销本线程注册的指定 id 热键；未注册时返回 false 已忽略，不访问任何指针。
    unsafe {
        let _ = UnregisterHotKey(None, id);
    }
}
