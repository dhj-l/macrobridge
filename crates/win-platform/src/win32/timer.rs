#![allow(unsafe_code)]

use core::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, HANDLE};
use windows::Win32::System::Threading::{
    CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer, WaitForMultipleObjects,
    WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CREATE_WAITABLE_TIMER_MANUAL_RESET,
    TIMER_ALL_ACCESS,
};

pub(crate) fn create_timer(high_resolution: bool) -> Option<usize> {
    let flags = CREATE_WAITABLE_TIMER_MANUAL_RESET
        | if high_resolution {
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION
        } else {
            0
        };
    // SAFETY: None 安全属性与 null 名称合法，flags 为文档允许的组合，TIMER_ALL_ACCESS.0 为合法访问权限常量。
    let res = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), flags, TIMER_ALL_ACCESS.0) };
    match res {
        Ok(h) if !h.0.is_null() => Some(h.0 as usize),
        _ => None,
    }
}

pub(crate) fn create_wake_event() -> Option<usize> {
    // SAFETY: None 安全属性与 null 名称合法，bManualReset=false 创建自动重置事件，bInitialState=false 初始无信号。
    let res = unsafe { CreateEventW(None, false, false, PCWSTR::null()) };
    match res {
        Ok(h) if !h.0.is_null() => Some(h.0 as usize),
        _ => None,
    }
}

pub(crate) fn arm_timer_relative(timer: usize, due_time_hns: i64) -> Result<(), u32> {
    // SAFETY: timer 为 HighResWaitTimer 持有且未关闭的定时器句柄；&due_time_hns 指向栈上有效 i64；
    // 周期 lperiod=0 表示单次触发，回调例程与参数均为 None。
    let res = unsafe {
        SetWaitableTimer(
            HANDLE(timer as *mut c_void),
            &due_time_hns,
            0,
            None,
            None,
            false,
        )
    };
    match res {
        Ok(()) => Ok(()),
        Err(e) => {
            // SAFETY: 紧跟失败调用读取当前线程错误码，不访问任何指针。
            let le = unsafe { GetLastError().0 };
            Err(if le != 0 { le } else { e.code().0 as u32 })
        }
    }
}

pub(crate) fn wait_multiple_2(a: usize, b: usize, timeout_ms: u32) -> u32 {
    let handles = [HANDLE(a as *mut c_void), HANDLE(b as *mut c_void)];
    // SAFETY: handles 数组含 2 个有效句柄值且生命周期覆盖整个同步等待调用；bWaitAll=false 表示任一触发即返回。
    unsafe { WaitForMultipleObjects(&handles, false, timeout_ms).0 }
}

pub(crate) fn wait_single(h: usize, timeout_ms: u32) -> u32 {
    // SAFETY: h 为有效 Event 句柄，同步阻塞调用期间句柄由 HighResWaitTimer 保持打开，不访问指针缓冲区。
    unsafe { WaitForSingleObject(HANDLE(h as *mut c_void), timeout_ms).0 }
}

pub(crate) fn set_event_signal(h: usize) -> bool {
    // SAFETY: h 为 HighResWaitTimer 保持打开的有效 Event 句柄，SetEvent 可跨线程安全调用且不访问内存指针。
    unsafe { SetEvent(HANDLE(h as *mut c_void)).is_ok() }
}
