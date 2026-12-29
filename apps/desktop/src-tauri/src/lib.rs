//! Tauri 2 桌面壳入口（阶段 2 由集成 Agent 注册 `app-service` 管理的 command handlers、托盘与单实例逻辑）。

use serde_json::{json, Value};

/// 返回后端构建与契约信息（供阶段 2“关于”页与自检展示复用）。
pub fn backend_contract_info() -> Value {
    let data_dir = app_service::default_app_data_dir();
    json!({
        "appVersion": env!("CARGO_PKG_VERSION"),
        "irVersion": core_types::IR_VERSION,
        "schemaVersion": core_types::CONFIG_SCHEMA_VERSION,
        "dataDir": data_dir.to_string_lossy(),
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing::info!("starting MacroBridge desktop shell");
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .run(tauri::generate_context!())
        .expect("error while running MacroBridge Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_info_shape() {
        let info = backend_contract_info();
        assert_eq!(info["irVersion"], 1);
        assert_eq!(info["schemaVersion"], 1);
    }
}
