//! 开机自启注册表启动项封装（HKCU\Software\Microsoft\Windows\CurrentVersion\Run 值名 `MacroBridge`）。
//!
//! 数据为带双引号的当前可执行文件全路径（`"<exe>"`，不带任何命令行参数）；
//! 写入失败/无权限一律返回 `ApiError`，绝不 panic。自动测试通过 `StartupItemWriter` trait 注入 Mock，
//! 绝不触碰真实注册表；真实注册表往返测试标记 `#[ignore]` 仅供手工运行。

use core_types::error_codes as codes;
use core_types::ApiError;

use crate::win32;

/// Run 启动项注册表子键路径（相对 `HKEY_CURRENT_USER`）。
pub const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Run 启动项值名（固定）。
pub const RUN_VALUE_NAME: &str = "MacroBridge";

/// 纯函数：把可执行文件绝对路径转为 Run 注册表值数据（带双引号的命令行，不带额外参数）。
///
/// 拒绝空路径、含 NUL/双引号的路径（Windows 路径本身不允许双引号）以及非绝对路径
/// （相对路径在开机启动时无确定工作目录，无法可靠解析）。
pub fn format_run_command(exe_path: &str) -> Result<String, ApiError> {
    let trimmed = exe_path.trim();
    if trimmed.is_empty() {
        return Err(ApiError::new(
            codes::CONFIG_SCHEMA_INVALID,
            "开机自启可执行文件路径不能为空",
        ));
    }
    if trimmed.contains('\0') || trimmed.contains('"') {
        return Err(ApiError::new(
            codes::CONFIG_SCHEMA_INVALID,
            "开机自启可执行文件路径包含非法字符（NUL 或双引号）",
        ));
    }
    let bytes = trimmed.as_bytes();
    let is_unc = trimmed.starts_with(r"\\");
    let has_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    if !is_unc && !has_drive {
        return Err(ApiError::new(
            codes::CONFIG_SCHEMA_INVALID,
            format!("开机自启需要可执行文件绝对路径，当前路径无效：{trimmed}"),
        ));
    }
    Ok(format!("\"{trimmed}\""))
}

/// 校验命令行是否为 `format_run_command` 产生的规范形态（带双引号的绝对路径、无参数）。
pub fn validate_run_command(command: &str) -> Result<(), ApiError> {
    let Some(inner) = command
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return Err(ApiError::new(
            codes::CONFIG_SCHEMA_INVALID,
            "开机启动项数据必须为带双引号的可执行文件绝对路径（不带参数）",
        ));
    };
    let normalized = format_run_command(inner)?;
    if normalized != command {
        return Err(ApiError::new(
            codes::CONFIG_SCHEMA_INVALID,
            "开机启动项数据必须为带双引号的可执行文件绝对路径（不带参数）",
        ));
    }
    Ok(())
}

/// 当前进程可执行文件对应的 Run 启动项命令数据（`"<exe>"`）。
pub fn current_exe_command() -> Result<String, ApiError> {
    let exe = std::env::current_exe().map_err(|e| {
        ApiError::new(
            codes::CONFIG_IO_FAILED,
            format!("无法获取当前可执行文件路径：{e}"),
        )
    })?;
    let text = exe.to_str().ok_or_else(|| {
        ApiError::new(
            codes::CONFIG_IO_FAILED,
            "当前可执行文件路径包含非 Unicode 字符，无法写入开机启动项",
        )
    })?;
    format_run_command(text)
}

/// 开机启动项写入器抽象（生产为 [`WinStartupItemWriter`]；测试注入 Mock 验证调用）。
pub trait StartupItemWriter: Send + Sync {
    /// 写入/更新启动项数据（必须为 [`format_run_command`] 产生的带引号绝对路径）。
    fn enable(&self, command: &str) -> Result<(), ApiError>;
    /// 移除启动项（值不存在视为成功）。
    fn disable(&self) -> Result<(), ApiError>;
}

/// 生产实现：写/删 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下值名 `MacroBridge`。
#[derive(Debug, Default, Clone, Copy)]
pub struct WinStartupItemWriter;

impl StartupItemWriter for WinStartupItemWriter {
    fn enable(&self, command: &str) -> Result<(), ApiError> {
        validate_run_command(command)?;
        win32::registry::set_run_value(RUN_VALUE_NAME, command).map_err(|code| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!(
                    "写入开机启动项失败（HKCU\\{RUN_KEY_PATH}\\{RUN_VALUE_NAME}）：系统错误码 {code}（0x{code:08X}）"
                ),
            )
        })
    }

    fn disable(&self) -> Result<(), ApiError> {
        win32::registry::delete_run_value(RUN_VALUE_NAME)
            .map(|_| ())
            .map_err(|code| {
                ApiError::new(
                    codes::CONFIG_IO_FAILED,
                    format!(
                        "移除开机启动项失败（HKCU\\{RUN_KEY_PATH}\\{RUN_VALUE_NAME}）：系统错误码 {code}（0x{code:08X}）"
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_run_command_quotes_absolute_paths() {
        assert_eq!(
            format_run_command(r"C:\Program Files\MacroBridge\MacroBridge.exe").unwrap(),
            "\"C:\\Program Files\\MacroBridge\\MacroBridge.exe\""
        );
        assert_eq!(
            format_run_command("  D:\\工具\\MacroBridge.exe  ").unwrap(),
            "\"D:\\工具\\MacroBridge.exe\""
        );
        assert_eq!(
            format_run_command(r"\\server\share\MacroBridge.exe").unwrap(),
            "\"\\\\server\\share\\MacroBridge.exe\""
        );
    }

    #[test]
    fn format_run_command_rejects_invalid_paths() {
        for bad in ["", "   ", "MacroBridge.exe", r"relative\MacroBridge.exe"] {
            let err = format_run_command(bad).unwrap_err();
            assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
        }
        for bad in [
            "C:\\Bad\"Path\\MacroBridge.exe",
            "C:\\Bad\0Path\\MacroBridge.exe",
        ] {
            let err = format_run_command(bad).unwrap_err();
            assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
        }
    }

    #[test]
    fn validate_run_command_requires_exact_quoted_no_args_form() {
        assert!(validate_run_command("\"C:\\MacroBridge\\MacroBridge.exe\"").is_ok());
        for bad in [
            "C:\\MacroBridge\\MacroBridge.exe",
            "\"C:\\MacroBridge\\MacroBridge.exe\" --minimized",
            "\"C:\\MacroBridge\\MacroBridge.exe\" extra",
            "\"C:\\MacroBridge\\MacroBridge.exe",
            "\"relative.exe\"",
        ] {
            let err = validate_run_command(bad).unwrap_err();
            assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID, "{bad}");
        }
    }

    #[test]
    fn win_writer_validates_before_touching_registry() {
        // 非法命令在调用注册表前即被拒绝（因此本测试绝不触碰真实注册表）。
        let writer = WinStartupItemWriter;
        let err = writer
            .enable("C:\\MacroBridge\\MacroBridge.exe")
            .unwrap_err();
        assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
        let err = writer
            .enable("\"C:\\MacroBridge\\MacroBridge.exe\" --silent")
            .unwrap_err();
        assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
    }

    #[test]
    fn current_exe_command_is_quoted_absolute_path() {
        let cmd = current_exe_command().unwrap();
        assert!(cmd.starts_with('"') && cmd.ends_with('"'));
        validate_run_command(&cmd).unwrap();
    }

    #[test]
    #[ignore = "触碰真实 HKCU Run 注册表，仅手工运行（使用临时值名并清理）"]
    fn real_registry_roundtrip_with_temp_value_name() {
        let name = format!("MacroBridge.UnitTest.{}", std::process::id());
        let cmd = "\"C:\\Program Files\\MacroBridge\\MacroBridge.exe\"";
        win32::registry::set_run_value(&name, cmd).unwrap();
        let got = win32::registry::query_run_value(&name).unwrap();
        assert_eq!(got.as_deref(), Some(cmd));
        assert!(win32::registry::delete_run_value(&name).unwrap());
        assert_eq!(win32::registry::query_run_value(&name).unwrap(), None);
        assert!(!win32::registry::delete_run_value(&name).unwrap());
    }
}
