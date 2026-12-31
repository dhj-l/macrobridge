//! 对 Tauri 暴露的应用服务门面（阶段 2 集成实现）。
//!
//! - 编排适配器解析与取消协议、宏库/方案/绑定事务持久化、配置包原子导入导出与预览 Token 缓存；
//! - 独占引擎宿主 OS 线程驱动 `EngineCore`，桥接钩子队列与热键到高精度定时器唤醒；
//! - 同步路由 `ArcSwap` 快照、日志环形缓冲与 200ms/50 条批量事件、事件节流推送（含阶段 2 增补 `engine://key-flash`）与输入自检。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::path::PathBuf;

mod adapter_registry;
mod auto_switch;
mod engine_host;
mod external_launch;
mod live_test;
mod logging;
mod recorder;
mod runtime_manager;
mod service;
mod state;
mod xmbc_config;

pub use auto_switch::{ForegroundProvider, NullForegroundProvider, WinForegroundProvider};
pub use external_launch::LaunchRequest;
pub use runtime_manager::RuntimeTestOptions;
pub use service::{AppService, AppServiceOptions, SINGLE_INSTANCE_MUTEX_NAME};
pub use state::{AppEvent, EventSink, NoopEventSink, NoopShellHooks, ShellHooks};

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
