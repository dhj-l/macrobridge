#![allow(unsafe_code)]

//! 极窄注册表封装：仅负责 HKCU\Software\Microsoft\Windows\CurrentVersion\Run 下单值读写删。

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

use crate::startup::RUN_KEY_PATH;
use crate::win_str::to_wide_null;

const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn wide_or_invalid(s: &str) -> Result<Vec<u16>, u32> {
    to_wide_null(s).ok_or(ERROR_INVALID_PARAMETER)
}

/// 独占持有的注册表句柄：Drop 时只关闭一次。
struct OwnedKey(HKEY);

impl Drop for OwnedKey {
    fn drop(&mut self) {
        // SAFETY: OwnedKey 独占持有 RegCreateKeyExW / RegOpenKeyExW 成功返回的有效注册表句柄，
        // Drop 时只关闭一次且关闭后不再使用。
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// 写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下指定值名（REG_SZ）。
pub(crate) fn set_run_value(value_name: &str, command: &str) -> Result<(), u32> {
    let subkey = wide_or_invalid(RUN_KEY_PATH)?;
    let value = wide_or_invalid(value_name)?;
    let data_wide = wide_or_invalid(command)?;
    let mut hkey = HKEY::default();
    // SAFETY: subkey 为当前调用期间存活的 NUL 结尾 UTF-16 字符串；lpclass 传空指针、安全属性为 None；
    // hkey 指向栈上有效变量，成功时由系统写入有效句柄。
    let create = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if create.0 != ERROR_SUCCESS {
        return Err(create.0);
    }
    let key = OwnedKey(hkey);
    // REG_SZ 数据为包含结尾 NUL 的 UTF-16LE 字节序列。
    let mut bytes: Vec<u8> = Vec::with_capacity(data_wide.len() * 2);
    for unit in &data_wide {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    // SAFETY: key.0 为刚创建/打开的有效句柄；value 为 NUL 结尾宽字符串；bytes 为包含结尾 NUL 的
    // UTF-16LE 缓冲且在整个调用期间存活，长度由 windows 包装层按切片长度传入。
    let set = unsafe {
        RegSetValueExW(
            key.0,
            PCWSTR(value.as_ptr()),
            None,
            REG_SZ,
            Some(bytes.as_slice()),
        )
    };
    if set.0 != ERROR_SUCCESS {
        return Err(set.0);
    }
    Ok(())
}

/// 删除 Run 下指定值名。返回 `Ok(true)` 表示确实删除了值，`Ok(false)` 表示键或值本就不存在。
pub(crate) fn delete_run_value(value_name: &str) -> Result<bool, u32> {
    let subkey = wide_or_invalid(RUN_KEY_PATH)?;
    let value = wide_or_invalid(value_name)?;
    let mut hkey = HKEY::default();
    // SAFETY: subkey 为存活的 NUL 结尾宽字符串；uloptions 为 None；hkey 指向栈上有效变量，
    // 成功时返回有效句柄。
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open.0 == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if open.0 != ERROR_SUCCESS {
        return Err(open.0);
    }
    let key = OwnedKey(hkey);
    // SAFETY: key.0 为有效句柄；value 为存活的 NUL 结尾宽字符串。
    let del = unsafe { RegDeleteValueW(key.0, PCWSTR(value.as_ptr())) };
    if del.0 == ERROR_SUCCESS {
        Ok(true)
    } else if del.0 == ERROR_FILE_NOT_FOUND {
        Ok(false)
    } else {
        Err(del.0)
    }
}

/// 读取 Run 下指定值（REG_SZ）。仅供 `#[ignore]` 真实注册表测试核对写入/删除结果。
#[cfg(test)]
pub(crate) fn query_run_value(value_name: &str) -> Result<Option<String>, u32> {
    use windows::Win32::System::Registry::{RegQueryValueExW, KEY_QUERY_VALUE, REG_VALUE_TYPE};

    let subkey = wide_or_invalid(RUN_KEY_PATH)?;
    let value = wide_or_invalid(value_name)?;
    let mut hkey = HKEY::default();
    // SAFETY: subkey 为存活的 NUL 结尾宽字符串；hkey 指向栈上有效变量，成功时返回有效句柄。
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if open.0 == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if open.0 != ERROR_SUCCESS {
        return Err(open.0);
    }
    let key = OwnedKey(hkey);
    let mut buf: Vec<u8> = vec![0u8; 8192];
    let mut size = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    let mut value_type = REG_VALUE_TYPE(0);
    // SAFETY: key.0 为有效句柄；value 为存活的 NUL 结尾宽字符串；buf 可写且长度与 size 一致；
    // value_type/size 指向栈上有效变量。
    let query = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
    };
    if query.0 == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if query.0 != ERROR_SUCCESS {
        return Err(query.0);
    }
    if value_type != REG_SZ {
        return Ok(None);
    }
    let byte_len = usize::try_from(size).unwrap_or(0).min(buf.len());
    let mut units: Vec<u16> = Vec::with_capacity(byte_len / 2);
    for pair in buf[..byte_len].as_chunks::<2>().0 {
        units.push(u16::from_le_bytes(*pair));
    }
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16(&units).map(Some).map_err(|_| 13)
}
