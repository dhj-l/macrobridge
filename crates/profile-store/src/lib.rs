//! 配置持久化、原子写入、备份恢复、Schema 迁移与配置包导入导出（阶段 1 由 Agent E 实现）。
//!
//! 阶段 0 冻结文件名常量、高版本 Schema 拒绝覆盖预检（纯 JSON 值级检查，无需先反序列化）、
//! UUIDv7 ID 生成与统一序列化辅助；依赖仅限 `core-types`、`serde`、`serde_json`、`uuid`。
//! Windows 原子替换说明：`std::fs::rename` 在 Windows 内部调用 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`，
//! 配合写入后 `File::sync_all()`（`FlushFileBuffers`）即可在无 `windows` crate 依赖下完成原子替换。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use core_types::ApiError;

mod bundle;
mod preview_cache;
mod store;

pub use bundle::{
    build_import_preview, export_bundle, merge_bundle, reference_count,
    remove_macro_with_references, ImportMergeSummary,
};
pub use preview_cache::ImportPreviewCache;
pub use store::{
    app_data_dir, corrupt_backup_path, load_from_dir, migrate, save_to_dir, ConfigStore,
    LoadOutcome, CONFIG_DEFAULT_CREATED_CODE, CONFIG_RECOVERED_FROM_BACKUP_CODE,
};

#[cfg(test)]
mod tests_extra;

pub const CONFIG_FILE_NAME: &str = "config.json";
pub const BACKUP_FILE_NAME: &str = "config.json.bak";
pub const TEMP_FILE_NAME: &str = "config.json.tmp";
pub const CURRENT_SCHEMA_VERSION: u32 = core_types::CONFIG_SCHEMA_VERSION;

/// 在反序列化/写入覆盖前检查 JSON 的 `schemaVersion`（PRD 13.2 高版本只读/拒绝覆盖保护）。
pub fn ensure_supported_schema_version(value: &serde_json::Value) -> Result<(), ApiError> {
    let ver = value
        .get("schemaVersion")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| {
            ApiError::new(
                core_types::error_codes::CONFIG_SCHEMA_INVALID,
                "配置文件缺少合法的整数 schemaVersion 字段",
            )
        })?;
    if ver > u64::from(CURRENT_SCHEMA_VERSION) {
        return Err(ApiError::new(
            core_types::error_codes::CONFIG_VERSION_TOO_NEW,
            format!(
                "配置 schemaVersion={ver} 高于当前软件支持的 {CURRENT_SCHEMA_VERSION}，拒绝写入覆盖"
            ),
        ));
    }
    Ok(())
}

/// 生成 UUIDv7 字符串 ID（时间有序，适合作宏/方案/绑定 ID）。
pub fn new_entity_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

pub fn serialize_pretty<T: serde::Serialize>(value: &T) -> Result<String, ApiError> {
    serde_json::to_string_pretty(value)
        .map(|mut s| {
            s.push('\n');
            s
        })
        .map_err(|e| {
            ApiError::new(
                core_types::error_codes::CONFIG_SCHEMA_INVALID,
                format!("配置序列化失败：{e}"),
            )
        })
}

/// 生成 `config.corrupt.<timestamp>.json` 文件名（将 ISO 时间中的 `:`、`.` 替换为 `-` 保证 Windows 合法）。
pub fn corrupt_backup_file_name(timestamp_iso: &str) -> String {
    let safe: String = timestamp_iso
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("config.corrupt.{safe}.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn schema_version_precheck_blocks_future_versions() {
        let future = serde_json::json!({ "schemaVersion": 99 });
        let err = ensure_supported_schema_version(&future).unwrap_err();
        assert_eq!(err.code, core_types::error_codes::CONFIG_VERSION_TOO_NEW);

        let ok = serde_json::json!({ "schemaVersion": 1 });
        assert!(ensure_supported_schema_version(&ok).is_ok());
        assert_eq!(
            ensure_supported_schema_version(&serde_json::json!({}))
                .unwrap_err()
                .code,
            core_types::error_codes::CONFIG_SCHEMA_INVALID
        );
    }

    #[test]
    fn corrupt_filename_is_windows_safe_and_uuid_unique() {
        let name = corrupt_backup_file_name("2026-12-29T16:05:01.123Z");
        assert_eq!(name, "config.corrupt.2026-12-29T16-05-01-123Z.json");
        assert!(!name.contains(':'));
        assert_ne!(new_entity_id(), new_entity_id());
    }

    #[test]
    fn tempdir_and_serialization_work() {
        use core_types::AppConfig;
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
        let text = serialize_pretty(&cfg).unwrap();
        let p = dir.path().join(CONFIG_FILE_NAME);
        fs::write(&p, text).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
        assert!(ensure_supported_schema_version(&parsed).is_ok());
    }
}
