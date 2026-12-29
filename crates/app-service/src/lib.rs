//! 对 Tauri 暴露的应用服务门面（阶段 2 由集成 Agent 实现编排逻辑）。
//!
//! 阶段 0 提供数据目录解析等纯辅助函数；所有 Tauri command 仅做参数校验与 DTO 转换后调用本 crate。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::path::PathBuf;

/// 根据 `APPDATA` 环境变量解析 `%APPDATA%\MacroBridge` 路径（纯函数便于单测）。
pub fn app_data_dir_from_env(appdata: Option<&str>) -> PathBuf {
    match appdata {
        Some(dir) if !dir.trim().is_empty() => {
            PathBuf::from(dir).join(core_types::APP_DATA_DIR_NAME)
        }
        _ => PathBuf::from(core_types::APP_DATA_DIR_NAME),
    }
}

pub fn default_app_data_dir() -> PathBuf {
    app_data_dir_from_env(std::env::var("APPDATA").ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_appdata_subfolder() {
        let p = app_data_dir_from_env(Some(r"C:\Users\test\AppData\Roaming"));
        assert_eq!(
            p,
            PathBuf::from(r"C:\Users\test\AppData\Roaming").join("MacroBridge")
        );
        let fallback = app_data_dir_from_env(None);
        assert!(fallback.ends_with("MacroBridge"));
    }
}
