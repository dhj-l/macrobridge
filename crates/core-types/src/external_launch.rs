//! V1.2 受控外部程序启动的路径规范与授权判定（不依赖任何 OS API，前后端/解析器/校验器共用规则）。
//!
//! 安全边界（PRD 22 V1.2）：
//! - 仅允许带盘符的本地绝对路径（`X:\...` 或 `X:/...`，规范化为反斜杠形式）；
//! - 必须以 `.exe` 结尾（大小写不敏感），不支持命令行参数；
//! - 禁止相对路径/裸 exe 名（绝不走 PATH 查找）、UNC/设备路径（`\\server`、`\\.\`、`\\?\`）；
//! - 禁止 `"`、`{`、`}`、控制字符/换行、Windows 非法路径字符（`< > | ? * :`）与 `.`/`..`/空路径段；
//! - 长度上限 1024 字符。

use crate::config::AppSettings;
use crate::ir::IrProgram;

/// 单条外部启动路径长度上限（按 Unicode 标量计）。
pub const MAX_EXTERNAL_LAUNCH_PATH_CHARS: usize = 1024;
/// `externalLaunchAllowedPaths` 最多允许的路径条数。
pub const MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS: usize = 32;

/// 校验并规范化外部启动路径；失败返回中文错误原因（绝不接受相对路径/参数/UNC/非 exe）。
pub fn normalize_external_launch_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("外部程序路径不能为空".to_string());
    }
    if raw.chars().count() > MAX_EXTERNAL_LAUNCH_PATH_CHARS {
        return Err(format!(
            "外部程序路径长度超过上限 {MAX_EXTERNAL_LAUNCH_PATH_CHARS} 字符"
        ));
    }
    if raw.trim() != raw {
        return Err("外部程序路径不能包含首尾空白".to_string());
    }
    for ch in raw.chars() {
        if ch == '"' || ch == '{' || ch == '}' || ch.is_control() {
            return Err(format!(
                "外部程序路径包含非法字符 U+{:04X}（禁止引号、花括号、控制字符/换行）",
                ch as u32
            ));
        }
    }
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return Err("不支持 UNC/设备路径（\\\\server、\\\\.\\、\\\\?\\）".to_string());
    }
    let bytes = raw.as_bytes();
    let has_drive_prefix = bytes.len() >= 4
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    if !has_drive_prefix {
        return Err(
            "必须是带盘符的本地绝对路径（如 C:\\Tools\\App.exe）；禁止相对路径与裸 exe 名（不做 PATH 查找）"
                .to_string(),
        );
    }
    let normalized = raw.replace('/', "\\");
    let rest = &normalized[3..];
    for seg in rest.split('\\') {
        if seg.is_empty() {
            return Err("外部程序路径不能包含空路径段（连续反斜杠）".to_string());
        }
        if seg == "." || seg == ".." {
            return Err("外部程序路径不允许包含 `.` 或 `..` 路径段".to_string());
        }
    }
    for ch in rest.chars() {
        if matches!(ch, '<' | '>' | '|' | '?' | '*' | ':') {
            return Err(format!("外部程序路径包含非法字符 `{ch}`"));
        }
    }
    let last_seg = rest.rsplit('\\').next().unwrap_or("");
    if !last_seg.to_ascii_lowercase().ends_with(".exe") || last_seg.eq_ignore_ascii_case(".exe") {
        return Err("外部程序路径必须以 `.exe` 结尾（不支持命令行参数）".to_string());
    }
    Ok(normalized)
}

/// 规范化后的路径是否已处于规范形态（`validate()` 用于要求存储值本身已规范化）。
pub fn is_normalized_external_launch_path(path: &str) -> bool {
    matches!(normalize_external_launch_path(path), Ok(n) if n == path)
}

/// 路径比较（**仅 ASCII 大小写不敏感**；调用方应传入已规范化路径，未规范化的值先规范化后比较）。
///
/// 安全要求：禁止使用 Unicode `to_lowercase()`，否则带 U+212A（开尔文 K）的路径
/// 会与已授权的 ASCII `k` 路径误判相等；非 ASCII 字符必须逐字符精确比较。
pub fn external_launch_path_eq(a: &str, b: &str) -> bool {
    let na = normalize_external_launch_path(a).unwrap_or_else(|_| a.to_string());
    let nb = normalize_external_launch_path(b).unwrap_or_else(|_| b.to_string());
    na.eq_ignore_ascii_case(&nb)
}

/// 路径是否在允许列表中（大小写不敏感）。
pub fn is_external_launch_path_allowed(allowed: &[String], path: &str) -> bool {
    allowed
        .iter()
        .any(|candidate| external_launch_path_eq(candidate, path))
}

/// 运行时/保存前授权判定：总开关必须开启且路径在允许列表内。
pub fn is_external_launch_authorized(settings: &AppSettings, path: &str) -> bool {
    settings.external_launch_enabled
        && is_external_launch_path_allowed(&settings.external_launch_allowed_paths, path)
}

/// 收集 IR 中所有 `launch_app` 节点的路径（按树序，保留重复）。
pub fn collect_launch_app_paths(program: &IrProgram) -> Vec<&str> {
    program.launch_app_paths()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_absolute_exe_paths_are_normalized() {
        assert_eq!(
            normalize_external_launch_path(r"C:\Tools\App.exe").unwrap(),
            r"C:\Tools\App.exe"
        );
        assert_eq!(
            normalize_external_launch_path("D:/Program Files/My App/APP.EXE").unwrap(),
            r"D:\Program Files\My App\APP.EXE"
        );
        assert!(is_normalized_external_launch_path(r"C:\App.exe"));
        assert!(is_normalized_external_launch_path(r"D:\中文目录\工具.exe"));
        assert!(!is_normalized_external_launch_path("D:/App.exe"));
    }

    #[test]
    fn invalid_paths_are_rejected() {
        let bad = [
            "",
            "   ",
            "notepad.exe",
            r"tools\app.exe",
            r".\app.exe",
            r"C:\Tools\..\app.exe",
            r"C:\Tools\.\app.exe",
            r"C:\Tools\\app.exe",
            r"C:\Tools\app.bat",
            r"C:\Tools\app.exe --flag",
            r"C:\Tools\app.exe;calc",
            r"\\server\share\app.exe",
            r"\\.\PhysicalDrive0",
            r"\\?\C:\app.exe",
            r"C:app.exe",
            r"C:\Tools\app",
            r"C:\Tools\.exe",
            "C:\\Bad\"Path\\app.exe",
            r"C:\Bad{Dir}\app.exe",
            "C:\\Bad\nDir\\app.exe",
            r"C:\Bad|Dir\app.exe",
            r"C:\Bad*Dir\app.exe",
            r"C:\Bad?Dir\app.exe",
            " C:\\App.exe",
            "C:\\App.exe ",
        ];
        for raw in bad {
            assert!(
                normalize_external_launch_path(raw).is_err(),
                "expected reject: {raw:?}"
            );
        }
        let too_long = format!("C:\\{}.exe", "a".repeat(MAX_EXTERNAL_LAUNCH_PATH_CHARS));
        assert!(normalize_external_launch_path(&too_long).is_err());
        let max_ok = format!("C:\\{}.exe", "a".repeat(MAX_EXTERNAL_LAUNCH_PATH_CHARS - 7));
        assert_eq!(max_ok.chars().count(), MAX_EXTERNAL_LAUNCH_PATH_CHARS);
        assert!(normalize_external_launch_path(&max_ok).is_ok());
    }

    #[test]
    fn path_comparison_is_ascii_case_insensitive_only() {
        // ASCII 大小写仍视为同一路径
        assert!(external_launch_path_eq(
            r"C:\Tools\APP.EXE",
            r"c:\tools\app.exe"
        ));
        // 非 ASCII 逐字符精确比较：U+212A 开尔文 K 不得命中 ASCII k
        assert!(!external_launch_path_eq(
            "C:\\Tools\\\u{212A}.exe",
            r"C:\Tools\k.exe"
        ));
        assert!(!external_launch_path_eq(
            "C:\\Tools\\\u{212A}.exe",
            "C:\\Tools\\k.exe"
        ));
        // 非 ASCII 大小写不同也不命中（Unicode 简单折叠不得生效）
        assert!(!external_launch_path_eq(
            "C:\\Tools\\\u{00C0}.exe",
            "C:\\Tools\\\u{00E0}.exe"
        ));
        assert!(external_launch_path_eq(
            "C:\\Tools\\\u{00C0}.exe",
            "c:\\tools\\\u{00C0}.EXE"
        ));
        // 在允许列表中同样不得误命中
        let allowed = vec![r"C:\Tools\k.exe".to_string()];
        assert!(!is_external_launch_path_allowed(
            &allowed,
            "C:\\Tools\\\u{212A}.exe"
        ));
        assert!(is_external_launch_path_allowed(&allowed, r"C:\TOOLS\K.EXE"));
    }

    #[test]
    fn path_comparison_is_case_insensitive() {
        assert!(external_launch_path_eq(
            r"C:\Tools\App.exe",
            r"c:\tools\APP.EXE"
        ));
        assert!(external_launch_path_eq(
            r"C:/Tools/App.exe",
            r"C:\Tools\App.exe"
        ));
        assert!(!external_launch_path_eq(
            r"C:\Tools\App.exe",
            r"C:\Tools\Other.exe"
        ));
    }

    #[test]
    fn app_settings_validate_external_launch_fields() {
        let mut s = AppSettings::default();
        assert!(!s.external_launch_enabled);
        assert!(s.external_launch_allowed_paths.is_empty());
        assert!(s.validate().is_empty());

        // 合法列表通过
        s.external_launch_allowed_paths = vec![
            r"C:\Tools\App.exe".to_string(),
            r"D:\Tools\Other.exe".to_string(),
        ];
        assert!(s.validate().is_empty());

        // 非规范化（正斜杠）拒绝
        s.external_launch_allowed_paths = vec!["C:/Tools/App.exe".to_string()];
        let errs = s.validate();
        assert!(errs
            .iter()
            .any(|d| d.code == crate::error_codes::CONFIG_SCHEMA_INVALID
                && d.message.contains("externalLaunchAllowedPaths[0]")));

        // 大小写不敏感重复拒绝
        s.external_launch_allowed_paths = vec![
            r"C:\Tools\App.exe".to_string(),
            r"c:\tools\app.EXE".to_string(),
        ];
        let errs = s.validate();
        assert!(errs
            .iter()
            .any(|d| d.message.contains("externalLaunchAllowedPaths[1]")
                && d.message.contains("重复")));

        // 非绝对 / 非 exe / 带参数 / UNC 拒绝
        for bad in [
            "notepad.exe",
            r"C:\Tools\app.bat",
            r"C:\Tools\app.exe --flag",
            r"\\server\share\app.exe",
            r"C:\Tools\..\app.exe",
        ] {
            s.external_launch_allowed_paths = vec![bad.to_string()];
            assert!(!s.validate().is_empty(), "expected reject for {bad}");
        }

        // 超过 32 条拒绝
        s.external_launch_allowed_paths = (0..MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS + 1)
            .map(|i| format!(r"C:\Tools\App{i}.exe"))
            .collect();
        assert!(s.validate().iter().any(|d| d.message.contains("最多允许")));
        s.external_launch_allowed_paths
            .truncate(MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS);
        // 32 条合法且去重后通过
        assert!(s.validate().is_empty());
    }
}
