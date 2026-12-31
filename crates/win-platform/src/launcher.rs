//! V1.2 受控外部程序启动平台层窄封装（默认不启用；仅由 `app-service` 在授权复核通过后调用）。
//!
//! 安全约束（ADR 0010）：
//! - 始终把**完整绝对路径**作为 `CreateProcessW` 的 `lpApplicationName`，命令行参数恒为空
//!   （`lpCommandLine = NULL`），绝不拼参数、不经 `cmd.exe`/PowerShell/shell、不做 PATH 查找；
//! - 窗口样式通过 `STARTUPINFOW.dwShowWindow` 精确映射（`hidden` 额外带 `CREATE_NO_WINDOW`）；
//! - 启动成功后立即关闭进程/线程句柄，不等待进程退出；
//! - 真实启动进程的测试标记 `#[ignore]`，自动测试只覆盖纯路径校验。
//!
//! unsafe 仅存在于 `win32/launcher.rs`；本文件保持纯 Rust。

use core_types::error_codes as codes;
use core_types::external_launch::{external_launch_path_eq, normalize_external_launch_path};
use core_types::{ApiError, LaunchStyle};

use crate::win32;

/// Windows 文件属性 `FILE_ATTRIBUTE_REPARSE_POINT`（符号链接/挂载点/云占位符等重解析点）。
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// 外部程序启动器抽象（生产为 [`WinExternalLauncher`]；测试注入 Mock 断言调用与否）。
pub trait ExternalLauncher: Send + Sync {
    /// 启动 `path`（必须为通过 [`resolve_existing_exe_path`] 校验的规范化绝对 `.exe` 路径）。
    fn launch(&self, path: &str, style: LaunchStyle) -> Result<(), ApiError>;
}

/// 仅按语法规则校验并规范化路径（不做磁盘访问）；失败码 `EXTERNAL_LAUNCH_INVALID_PATH`。
pub fn validate_launch_path_shape(raw: &str) -> Result<String, ApiError> {
    normalize_external_launch_path(raw).map_err(|reason| {
        ApiError::new(
            codes::EXTERNAL_LAUNCH_INVALID_PATH,
            format!("外部程序启动路径非法：{reason}"),
        )
    })
}

/// 授权/运行时使用的严格存在性校验：语法合法 + 文件存在且为普通 `.exe` 文件 + 非重解析点
/// + `canonicalize` 后路径与规范化路径一致（大小写不敏感，拒绝符号链接/路径重定向）。
///
/// 返回通过校验的规范化绝对路径（反斜杠形式）；任何不满足返回 `EXTERNAL_LAUNCH_INVALID_PATH`。
pub fn resolve_existing_exe_path(raw: &str) -> Result<String, ApiError> {
    let normalized = validate_launch_path_shape(raw)?;
    let meta = std::fs::symlink_metadata(&normalized).map_err(|e| {
        ApiError::new(
            codes::EXTERNAL_LAUNCH_INVALID_PATH,
            format!("外部程序文件不存在或无法访问（{normalized}）：{e}"),
        )
    })?;
    if meta.file_type().is_symlink() {
        return Err(ApiError::new(
            codes::EXTERNAL_LAUNCH_INVALID_PATH,
            format!("外部程序路径是符号链接/重解析点，拒绝授权：{normalized}"),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ApiError::new(
                codes::EXTERNAL_LAUNCH_INVALID_PATH,
                format!("外部程序路径是重解析点（符号链接/挂载点等），拒绝授权：{normalized}"),
            ));
        }
    }
    if !meta.is_file() {
        return Err(ApiError::new(
            codes::EXTERNAL_LAUNCH_INVALID_PATH,
            format!("外部程序路径不是普通文件：{normalized}"),
        ));
    }
    let canonical = std::fs::canonicalize(&normalized).map_err(|e| {
        ApiError::new(
            codes::EXTERNAL_LAUNCH_INVALID_PATH,
            format!("无法规范化外部程序路径（{normalized}）：{e}"),
        )
    })?;
    let canonical_text = canonical
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .trim_start_matches(r"\??\")
        .to_string();
    let canonical_norm = normalize_external_launch_path(&canonical_text).map_err(|reason| {
        ApiError::new(
            codes::EXTERNAL_LAUNCH_INVALID_PATH,
            format!("规范化后的外部程序路径非法（{canonical_text}）：{reason}"),
        )
    })?;
    if !external_launch_path_eq(&canonical_norm, &normalized) {
        return Err(ApiError::new(
            codes::EXTERNAL_LAUNCH_INVALID_PATH,
            format!(
                "外部程序路径经系统规范化后不一致（提交 `{normalized}`，实际 `{canonical_norm}`），疑似重定向/链接，拒绝授权"
            ),
        ));
    }
    Ok(normalized)
}

/// 生产实现：校验路径形态后经 `CreateProcessW` 启动（不等待退出、不拼参数、不经 shell）。
#[derive(Debug, Default, Clone, Copy)]
pub struct WinExternalLauncher;

impl ExternalLauncher for WinExternalLauncher {
    fn launch(&self, path: &str, style: LaunchStyle) -> Result<(), ApiError> {
        // 即使宿主已校验，这里仍只接受符合路径形态的规范化绝对 .exe（绝不接受相对路径/参数）。
        let normalized = validate_launch_path_shape(path)?;
        win32::launcher::launch_process(&normalized, style).map_err(|code| {
            ApiError::new(
                codes::EXTERNAL_LAUNCH_FAILED,
                format!("启动外部程序失败（{normalized}）：系统错误码 {code}（0x{code:08X}）"),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_rejects_invalid_shape_before_calling_win32() {
        let launcher = WinExternalLauncher;
        for bad in [
            "",
            "notepad.exe",
            r"relative\app.exe",
            r"C:\Tools\app.bat",
            r"C:\Tools\app.exe /c",
        ] {
            let err = launcher.launch(bad, LaunchStyle::Normal).unwrap_err();
            assert_eq!(err.code, codes::EXTERNAL_LAUNCH_INVALID_PATH, "{bad}");
        }
    }

    #[test]
    fn existing_exe_resolution_rejects_missing_dirs_and_non_exe() {
        let missing = r"C:\MacroBridge-Definitely-Missing\app.exe";
        assert_eq!(
            resolve_existing_exe_path(missing).unwrap_err().code,
            codes::EXTERNAL_LAUNCH_INVALID_PATH
        );
        let dir = std::env::temp_dir();
        let dir_text = dir.to_string_lossy().replace('/', r"\");
        assert!(resolve_existing_exe_path(&dir_text).is_err());
        let exe = std::env::current_exe().unwrap();
        let exe_text = exe.to_string_lossy().replace('/', r"\");
        assert_eq!(
            resolve_existing_exe_path(&exe_text).unwrap().to_lowercase(),
            exe_text.to_lowercase()
        );
    }

    #[test]
    #[ignore = "真实启动外部进程，仅手工运行（启动系统自带 whoami.exe 并立即返回）"]
    fn real_launch_process_hidden_smoke() {
        let exe = r"C:\Windows\System32\whoami.exe";
        let launcher = WinExternalLauncher;
        launcher.launch(exe, LaunchStyle::Hidden).unwrap();
    }
}
