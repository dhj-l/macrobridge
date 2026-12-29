#![allow(unsafe_code)]

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub(crate) fn query_frequency_hz() -> Option<i64> {
    let mut freq = 0_i64;
    // SAFETY: `freq` 是栈上有效的 i64 可写变量，QueryPerformanceFrequency 只会写入这一个 i64。
    let ok = unsafe { QueryPerformanceFrequency(&mut freq).is_ok() };
    if ok && freq > 0 {
        Some(freq)
    } else {
        None
    }
}

pub(crate) fn query_counter() -> Option<i64> {
    let mut counter = 0_i64;
    // SAFETY: `counter` 是栈上有效的 i64 可写变量，QueryPerformanceCounter 只会写入这一个 i64。
    let ok = unsafe { QueryPerformanceCounter(&mut counter).is_ok() };
    if ok {
        Some(counter)
    } else {
        None
    }
}
