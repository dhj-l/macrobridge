//! 管理员权限检测、系统 ANSI 代码页编码与 UAC 提权启动封装（PRD 11.5 / 契约 7.5）。

use std::path::Path;

use core_types::error_codes as codes;
use core_types::ApiError;

use crate::win32;
use crate::win_str::path_to_wide_null;

/// ShellExecute 返回码 / Win32 错误码 `ERROR_CANCELLED`。
pub const SHELL_ERROR_CANCELLED: u32 = 1223;

/// 检测当前进程令牌是否已提升为管理员。任何 Win32 失败均安全返回 `false`（不 panic）。
pub fn is_elevated() -> bool {
    win32::sysinfo::is_process_elevated()
}

/// 检测当前进程令牌是否真正持有 Windows `UIAccess` 特权（`GetTokenInformation(TokenUIAccess=26)`）。
/// 只有清单 `uiAccess="true"` + 受信任根链签名 + 位于安全目录（如 `%ProgramFiles%`）同时满足时才返回 `true`；
/// 任何 Win32 失败均安全返回 `false`（不 panic）。
pub fn has_ui_access() -> bool {
    win32::sysinfo::has_ui_access()
}

/// 查询系统 ANSI 代码页（`GetACP()`）并映射为 `encoding_rs` 编码；未知代码页返回 `None`。
pub fn system_ansi_encoding() -> Option<&'static encoding_rs::Encoding> {
    let cp = win32::sysinfo::system_ansi_codepage();
    codepage_to_encoding(cp)
}

/// 纯函数：将 Windows 代码页号映射到 `encoding_rs` 静态编码（常用代码页显式映射，其余按 `windows-{codepage}` 标签回退）。
pub fn codepage_to_encoding(codepage: u32) -> Option<&'static encoding_rs::Encoding> {
    use encoding_rs::{
        Encoding, BIG5, EUC_KR, GBK, SHIFT_JIS, UTF_8, WINDOWS_1250, WINDOWS_1251, WINDOWS_1252,
        WINDOWS_1253, WINDOWS_1254, WINDOWS_1255, WINDOWS_1256, WINDOWS_1257, WINDOWS_1258,
    };

    match codepage {
        936 => Some(GBK),
        950 => Some(BIG5),
        932 => Some(SHIFT_JIS),
        949 => Some(EUC_KR),
        1250 => Some(WINDOWS_1250),
        1251 => Some(WINDOWS_1251),
        1252 => Some(WINDOWS_1252),
        1253 => Some(WINDOWS_1253),
        1254 => Some(WINDOWS_1254),
        1255 => Some(WINDOWS_1255),
        1256 => Some(WINDOWS_1256),
        1257 => Some(WINDOWS_1257),
        1258 => Some(WINDOWS_1258),
        65001 => Some(UTF_8),
        0 => None,
        other => Encoding::for_label(format!("windows-{other}").as_bytes()),
    }
}

/// 纯函数：将 ShellExecute 失败码 / GetLastError 映射为契约错误（`1223` → `UAC_CANCELLED`，其余 → `ELEVATION_FAILED`）。
pub fn map_shell_execute_error(code: u32) -> ApiError {
    if code == SHELL_ERROR_CANCELLED {
        ApiError::new(
            codes::UAC_CANCELLED,
            "用户取消了管理员权限请求（UAC），当前实例将继续保持运行",
        )
    } else {
        ApiError::new(
            codes::ELEVATION_FAILED,
            format!(
                "以管理员身份启动新实例失败（错误码 {code}），当前实例将继续保持运行，可稍后重试"
            ),
        )
    }
}

/// 通过 `ShellExecuteW("runas")` 启动一个新的管理员实例（PRD 11.5）。
///
/// **职责边界（契约）**：本函数只负责拉起新提权进程，绝不停止钩子、绝不释放按键账本、绝不退出当前进程。
/// 调用方（阶段 2 `app-service`）必须在确认本函数返回 `Ok(())` 后，再按 PRD 11.5 / 契约 4.5 顺序执行：
/// 停宏与释放按键 → 卸载钩子/注销热键 → 释放单实例 Mutex（或提前 `SingleInstanceGuard::release`）→ 退出旧进程；
/// 用户取消 UAC（`UAC_CANCELLED`）时直接忽略错误并继续运行当前实例即可。
pub fn restart_process_as_admin(exe_path: &Path) -> Result<(), ApiError> {
    let wide = path_to_wide_null(exe_path).ok_or_else(|| {
        ApiError::new(
            codes::ELEVATION_FAILED,
            "目标可执行文件路径包含内嵌 NUL 字符或无效，无法以管理员身份启动",
        )
    })?;
    let (ret_code, last_error) = win32::sysinfo::shell_execute_runas(&wide);
    if ret_code > 32 {
        return Ok(());
    }

    let effective_code =
        if last_error == SHELL_ERROR_CANCELLED || ret_code == SHELL_ERROR_CANCELLED as usize {
            SHELL_ERROR_CANCELLED
        } else {
            ret_code as u32
        };
    Err(map_shell_execute_error(effective_code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codepage_maps_common_cjk_and_western_pages() {
        let cases: [(u32, &'static encoding_rs::Encoding, &str); 6] = [
            (936, encoding_rs::GBK, "GBK"),
            (950, encoding_rs::BIG5, "BIG5"),
            (932, encoding_rs::SHIFT_JIS, "SHIFT_JIS"),
            (949, encoding_rs::EUC_KR, "EUC_KR"),
            (1252, encoding_rs::WINDOWS_1252, "WINDOWS_1252"),
            (65001, encoding_rs::UTF_8, "UTF_8"),
        ];
        for (cp, expected, label) in cases {
            let got = codepage_to_encoding(cp).unwrap_or_else(|| panic!("代码页 {cp} 应有映射"));
            assert!(std::ptr::eq(got, expected), "代码页 {cp} 应映射到 {label}");
        }
    }

    #[test]
    fn codepage_maps_all_windows_125x_pages() {
        let expected = [
            encoding_rs::WINDOWS_1250,
            encoding_rs::WINDOWS_1251,
            encoding_rs::WINDOWS_1252,
            encoding_rs::WINDOWS_1253,
            encoding_rs::WINDOWS_1254,
            encoding_rs::WINDOWS_1255,
            encoding_rs::WINDOWS_1256,
            encoding_rs::WINDOWS_1257,
            encoding_rs::WINDOWS_1258,
        ];
        for (offset, exp) in expected.iter().enumerate() {
            let cp = 1250 + offset as u32;
            let got = codepage_to_encoding(cp).unwrap();
            assert!(std::ptr::eq(got, *exp), "代码页 {cp} 映射不匹配");
        }
    }

    #[test]
    fn codepage_unknown_and_zero_return_none_or_valid_label() {
        assert!(codepage_to_encoding(0).is_none());
        assert!(codepage_to_encoding(999_999).is_none());
        assert!(codepage_to_encoding(123_456_789).is_none());
    }

    #[test]
    fn shell_execute_cancel_maps_to_uac_cancelled() {
        let err = map_shell_execute_error(1223);
        assert_eq!(err.code, codes::UAC_CANCELLED);
        assert!(err.message.contains("继续"));
    }

    #[test]
    fn shell_execute_other_codes_map_to_elevation_failed() {
        for code in [0_u32, 2, 5, 8, 31, 32, 123, 1409] {
            let err = map_shell_execute_error(code);
            assert_eq!(err.code, codes::ELEVATION_FAILED, "错误码 {code} 映射异常");
        }
    }

    #[test]
    fn is_elevated_query_does_not_panic() {
        let _elevated: bool = is_elevated();
    }

    #[test]
    fn has_ui_access_query_returns_bool_without_panicking() {
        // 测试环境未签名/不在 Program Files 时通常为 false；若运行环境已授权返回 true 也接受，不断言死值。
        let _ui_access: bool = has_ui_access();
    }

    #[test]
    fn system_ansi_encoding_query_does_not_panic() {
        if let Some(enc) = system_ansi_encoding() {
            assert!(!enc.name().is_empty());
        }
    }
}
