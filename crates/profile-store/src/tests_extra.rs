use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use core_types::error_codes as codes;
use core_types::{
    AppConfig, Binding, ConfigBundle, ImportResolutionDto, IrNode, IrProgram, KeyRef,
    MacroDefaults, MacroDefinition, MacroSourceKind, OriginMetadata, PhysicalMouseButton,
    PlaybackMode, Profile, Severity, TriggerSpec, MAX_MACROS,
};
use serde_json::json;

use crate::*;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/config")
}

fn read_fixture_bytes(name: &str) -> Vec<u8> {
    fs::read(fixture_dir().join(name)).unwrap()
}

fn read_fixture_str(name: &str) -> String {
    String::from_utf8(read_fixture_bytes(name)).unwrap()
}

fn fixture_config(name: &str) -> AppConfig {
    serde_json::from_str(&read_fixture_str(name)).unwrap()
}

fn test_macro(id: &str, name: &str) -> MacroDefinition {
    MacroDefinition {
        id: id.to_string(),
        name: name.to_string(),
        notes: format!("备注-{name}"),
        revision: 1,
        ir_version: 1,
        origin: OriginMetadata {
            adapter_id: "xmbc.simkeys".to_string(),
            adapter_version: "1.0.0".to_string(),
            source_kind: MacroSourceKind::Xmbc,
            source_app: None,
            source_app_version: None,
            source_hash: "a".repeat(64),
            imported_at: "2026-12-29T08:00:00Z".to_string(),
            downgrade_notes: Vec::new(),
            ghub_action_map: None,
        },
        trigger_hint: None,
        defaults: MacroDefaults::default(),
        program: IrProgram::sequence(vec![IrNode::KeyTap {
            key: KeyRef::named("C"),
            hold_ms: Some(10),
        }]),
        source_text: None,
        execution_mode: core_types::ExecutionMode::StaticIr,
        recording: None,
    }
}

fn on_press_binding(id: &str, button: PhysicalMouseButton, macro_id: &str) -> Binding {
    let mut b = Binding::new(id, TriggerSpec::mouse(button), PlaybackMode::OnPress);
    b.macro_id = Some(macro_id.to_string());
    b
}

fn pair_binding(
    id: &str,
    button: PhysicalMouseButton,
    press: Option<&str>,
    release: Option<&str>,
) -> Binding {
    let mut b = Binding::new(
        id,
        TriggerSpec::mouse(button),
        PlaybackMode::PressReleasePair,
    );
    b.on_press_macro_id = press.map(str::to_string);
    b.on_release_macro_id = release.map(str::to_string);
    b
}

fn sample_profile(id: &str, name: &str, order: i32, bindings: Vec<Binding>) -> Profile {
    Profile {
        id: id.to_string(),
        name: name.to_string(),
        notes: "方案备注".to_string(),
        order,
        bindings,
        created_at: "2026-12-29T08:00:00Z".to_string(),
        updated_at: "2026-12-29T08:00:00Z".to_string(),
        auto_switch_rule: core_types::ProfileAutoSwitchRule::default(),
        layers: Vec::new(),
    }
}

fn corrupt_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .map(|s| {
                    let s = s.to_string_lossy();
                    s.starts_with("config.corrupt.") && s.ends_with(".json")
                })
                .unwrap_or(false)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn first_load_creates_default_config_and_second_load_keeps_user_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let first = load_from_dir(dir).unwrap();
    assert!(!first.read_only);
    assert!(!first.recovered_from_backup);
    assert!(first
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Info && d.message.contains("首次启动已创建默认配置")));
    let config_path = dir.join(CONFIG_FILE_NAME);
    assert!(config_path.exists());
    assert!(!dir.join(BACKUP_FILE_NAME).exists());
    assert!(!dir.join(TEMP_FILE_NAME).exists());

    assert_eq!(first.config.schema_version, 1);
    assert_eq!(first.config.profiles.len(), 1);
    assert_eq!(first.config.profiles[0].name, "默认方案");
    assert_eq!(first.config.active_profile_id, first.config.profiles[0].id);
    assert!(first.config.master_enabled);
    assert!(first.config.validate(true).is_empty());

    let disk_bytes_1 = fs::read(&config_path).unwrap();
    assert!(!disk_bytes_1.starts_with(&[0xEF, 0xBB, 0xBF]));
    let on_disk: AppConfig = serde_json::from_slice(&disk_bytes_1).unwrap();
    assert_eq!(on_disk, first.config);

    // 用户改动后再次 load 不得覆盖用户改动，也不得重写磁盘文件
    let mut modified = first.config.clone();
    modified.master_enabled = false;
    modified
        .macros
        .insert("m-user".to_string(), test_macro("m-user", "用户自己的宏"));
    save_to_dir(dir, &modified).unwrap();
    let bytes_after_save = fs::read(&config_path).unwrap();

    let second = load_from_dir(dir).unwrap();
    assert!(!second.recovered_from_backup);
    assert_eq!(second.config, modified);
    assert!(!second.config.master_enabled);
    assert_eq!(fs::read(&config_path).unwrap(), bytes_after_save);
}

#[test]
fn save_creates_nested_dir_and_writes_utf8_pretty_with_trailing_newline() {
    let tmp = tempfile::tempdir().unwrap();
    let nested = tmp.path().join("sub").join("nested-config");
    let cfg = fixture_config("v1-zh-nonascii.json");
    save_to_dir(&nested, &cfg).unwrap();
    let bytes = fs::read(nested.join(CONFIG_FILE_NAME)).unwrap();
    assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert_eq!(bytes.last().copied(), Some(b'\n'));
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("中文复制宏 🚀"));
    let loaded = load_from_dir(&nested).unwrap();
    assert_eq!(loaded.config, cfg);
}

#[test]
fn roundtrip_preserves_non_ascii_and_pair_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut cfg = fixture_config("v1-zh-nonascii.json");
    let mut pair = pair_binding(
        "b-pair-zh",
        PhysicalMouseButton::X2,
        Some("m-copy"),
        Some("m-copy"),
    );
    pair.block_original = false;
    cfg.profiles[1].bindings.push(pair);
    save_to_dir(dir, &cfg).unwrap();
    let back = load_from_dir(dir).unwrap();
    assert_eq!(back.config, cfg);
    assert_eq!(back.config.profiles[1].bindings.len(), 2);
}

#[test]
fn consecutive_saves_rotate_valid_previous_copy_into_bak_without_tmp() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut cfg1 = AppConfig::new_default("2026-12-29T00:00:00Z", "p-1");
    cfg1.master_enabled = false;
    save_to_dir(dir, &cfg1).unwrap();
    assert!(dir.join(CONFIG_FILE_NAME).exists());
    assert!(!dir.join(BACKUP_FILE_NAME).exists());

    let mut cfg2 = cfg1.clone();
    cfg2.master_enabled = true;
    cfg2.settings.click_hold_ms = 25;
    cfg2.macros
        .insert("m2".into(), test_macro("m2", "第二次保存"));
    save_to_dir(dir, &cfg2).unwrap();

    let mut cfg3 = cfg2.clone();
    cfg3.settings.click_hold_ms = 40;
    save_to_dir(dir, &cfg3).unwrap();

    assert!(!dir.join(TEMP_FILE_NAME).exists());
    let main: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(CONFIG_FILE_NAME)).unwrap()).unwrap();
    let bak: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(BACKUP_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(main, cfg3);
    assert_eq!(bak, cfg2);
    assert_eq!(main.settings.click_hold_ms, 40);
    assert_eq!(bak.settings.click_hold_ms, 25);
}

#[test]
fn corrupt_main_never_pollutes_good_bak_on_save_or_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    // 场景 A：旧主文件被手动写坏后直接 save_to_dir，不覆盖现有好 .bak
    let mut good_v1 = AppConfig::new_default("2026-12-29T00:00:00Z", "p-good");
    good_v1
        .macros
        .insert("m-g".into(), test_macro("m-g", "好备份宏"));
    let mut good_v2 = good_v1.clone();
    good_v2.settings.click_hold_ms = 42;
    save_to_dir(dir, &good_v1).unwrap();
    save_to_dir(dir, &good_v2).unwrap();
    let good_bak_bytes = fs::read(dir.join(BACKUP_FILE_NAME)).unwrap();

    fs::write(dir.join(CONFIG_FILE_NAME), b"{ broken manually!!!").unwrap();
    let mut good_v3 = good_v2.clone();
    good_v3.settings.click_hold_ms = 77;
    save_to_dir(dir, &good_v3).unwrap();
    assert_eq!(
        fs::read(dir.join(BACKUP_FILE_NAME)).unwrap(),
        good_bak_bytes,
        "损坏旧主文件绝不能覆盖好 .bak"
    );

    // 场景 B：把主文件写坏后走 load_from_dir 的 .bak 恢复（.bak 仍是未被污染的好备份 good_v1），
    // 恢复写回 config.json 时也不污染好 .bak
    fs::write(dir.join(CONFIG_FILE_NAME), b"totally broken {{{").unwrap();
    let recovered = load_from_dir(dir).unwrap();
    assert!(recovered.recovered_from_backup);
    assert_eq!(recovered.config, good_v1);
    assert_eq!(
        fs::read(dir.join(BACKUP_FILE_NAME)).unwrap(),
        good_bak_bytes,
        "备份恢复写回主文件时不得用好 .bak 以外的损坏内容覆盖 .bak"
    );
}

#[test]
fn truncated_fixture_main_recovers_from_backup_with_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let good = fixture_config("v1-valid.json");
    save_to_dir(dir, &good).unwrap();
    let mut other = good.clone();
    other.settings.click_hold_ms = 33;
    save_to_dir(dir, &other).unwrap();
    // 此时 .bak 是 good
    let bak_check: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(BACKUP_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(bak_check, good);

    let corrupt_raw = read_fixture_bytes("corrupt-truncated.json");
    fs::write(dir.join(CONFIG_FILE_NAME), &corrupt_raw).unwrap();

    let outcome = load_from_dir(dir).unwrap();
    assert!(outcome.recovered_from_backup);
    assert!(!outcome.read_only);
    assert_eq!(outcome.config, good);
    assert!(outcome
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Warning && d.message.contains("已从备份恢复")));

    let evidence = corrupt_files_in(dir);
    assert_eq!(evidence.len(), 1);
    assert_eq!(fs::read(&evidence[0]).unwrap(), corrupt_raw);

    let restored_main: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(CONFIG_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(restored_main, good);
    assert!(!dir.join(TEMP_FILE_NAME).exists());
}

#[test]
fn both_primary_and_backup_corrupt_return_default_memory_without_overwriting_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bad_main = b"{\"schemaVersion\":1,\"activeProfileId\":\"p1\",\"broken";
    let bad_bak = b"not valid json at all";
    fs::write(dir.join(CONFIG_FILE_NAME), bad_main).unwrap();
    fs::write(dir.join(BACKUP_FILE_NAME), bad_bak).unwrap();

    let outcome = load_from_dir(dir).unwrap();
    assert!(!outcome.recovered_from_backup);
    assert!(outcome.read_only);
    assert!(outcome
        .diagnostics
        .iter()
        .any(|d| d.is_error() && d.code == codes::CONFIG_SCHEMA_INVALID));
    assert_eq!(outcome.config.profiles.len(), 1);
    assert_eq!(outcome.config.profiles[0].name, "默认方案");
    assert!(outcome.config.master_enabled);
    assert!(outcome.config.validate(true).is_empty());

    // 磁盘原损坏文件与 .bak 均保持完全不变
    assert_eq!(fs::read(dir.join(CONFIG_FILE_NAME)).unwrap(), bad_main);
    assert_eq!(fs::read(dir.join(BACKUP_FILE_NAME)).unwrap(), bad_bak);

    let evidence = corrupt_files_in(dir);
    assert_eq!(evidence.len(), 1);
    assert_eq!(fs::read(&evidence[0]).unwrap(), bad_main);

    // 模拟用户确认修复后由上层显式写回
    save_to_dir(dir, &outcome.config).unwrap();
    let after = load_from_dir(dir).unwrap();
    assert!(!after.read_only);
    assert!(!after.recovered_from_backup);
    assert_eq!(after.config, outcome.config);
}

#[test]
fn corrupt_primary_without_bak_keeps_evidence_and_original_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let corrupt_raw = read_fixture_bytes("corrupt-truncated.json");
    fs::write(dir.join(CONFIG_FILE_NAME), &corrupt_raw).unwrap();

    let outcome = load_from_dir(dir).unwrap();
    assert!(!outcome.recovered_from_backup);
    assert!(outcome.read_only);
    assert!(outcome
        .diagnostics
        .iter()
        .any(|d| d.is_error() && d.code == codes::CONFIG_SCHEMA_INVALID));
    assert_eq!(fs::read(dir.join(CONFIG_FILE_NAME)).unwrap(), corrupt_raw);
    assert!(!dir.join(BACKUP_FILE_NAME).exists());
    let evidence = corrupt_files_in(dir);
    assert_eq!(evidence.len(), 1);
    assert_eq!(fs::read(&evidence[0]).unwrap(), corrupt_raw);
}

#[test]
fn missing_main_with_good_bak_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let good = fixture_config("v1-valid.json");
    save_to_dir(dir, &good).unwrap();
    fs::copy(dir.join(CONFIG_FILE_NAME), dir.join(BACKUP_FILE_NAME)).unwrap();
    fs::remove_file(dir.join(CONFIG_FILE_NAME)).unwrap();

    let outcome = load_from_dir(dir).unwrap();
    assert!(outcome.recovered_from_backup);
    assert!(!outcome.read_only);
    assert_eq!(outcome.config, good);
    assert!(dir.join(CONFIG_FILE_NAME).exists());
    let restored: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(CONFIG_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(restored, good);
}

#[test]
fn future_schema_fixture_loads_read_only_and_save_to_dir_refuses_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let future_raw = read_fixture_bytes("future-schema.json");
    fs::write(dir.join(CONFIG_FILE_NAME), &future_raw).unwrap();

    let outcome = load_from_dir(dir).unwrap();
    assert!(outcome.read_only);
    assert!(!outcome.recovered_from_backup);
    assert!(outcome
        .diagnostics
        .iter()
        .any(|d| d.code == codes::CONFIG_VERSION_TOO_NEW));

    let err = save_to_dir(dir, &outcome.config).unwrap_err();
    assert_eq!(err.code, codes::CONFIG_VERSION_TOO_NEW);

    assert_eq!(fs::read(dir.join(CONFIG_FILE_NAME)).unwrap(), future_raw);
    assert!(!dir.join(BACKUP_FILE_NAME).exists());
    assert!(!dir.join(TEMP_FILE_NAME).exists());
    assert!(corrupt_files_in(dir).is_empty());
}

#[test]
fn save_precheck_rejects_future_schema_even_when_other_fields_broken() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // schemaVersion 是合法高版本整数 99，但其他字段完全损坏无法反序列化为 AppConfig
    let raw = b"{ \"schemaVersion\": 99, \"macros\": 12345, \"profiles\": \"broken\" }";
    fs::write(dir.join(CONFIG_FILE_NAME), raw).unwrap();

    let cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    let err = save_to_dir(dir, &cfg).unwrap_err();
    assert_eq!(err.code, codes::CONFIG_VERSION_TOO_NEW);
    assert_eq!(fs::read(dir.join(CONFIG_FILE_NAME)).unwrap(), raw);

    let simple_future = b"{ \"schemaVersion\": 99 }";
    fs::write(dir.join(CONFIG_FILE_NAME), simple_future).unwrap();
    let err2 = save_to_dir(dir, &cfg).unwrap_err();
    assert_eq!(err2.code, codes::CONFIG_VERSION_TOO_NEW);
    assert_eq!(fs::read(dir.join(CONFIG_FILE_NAME)).unwrap(), simple_future);
}

#[test]
fn save_rejects_invalid_config_before_touching_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut bad = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    bad.active_profile_id = "not-exist".to_string();
    let err = save_to_dir(dir, &bad).unwrap_err();
    assert_eq!(err.code, codes::PROFILE_NOT_FOUND);
    assert!(!dir.join(CONFIG_FILE_NAME).exists());
    assert!(!dir.join(TEMP_FILE_NAME).exists());
}

#[test]
fn migrate_pure_function_handles_v1_future_and_invalid_versions() {
    let v1 = json!({ "schemaVersion": 1, "profiles": [] });
    assert_eq!(migrate(v1.clone()).unwrap(), v1);

    let future_err = migrate(json!({ "schemaVersion": 99 })).unwrap_err();
    assert_eq!(future_err.code, codes::CONFIG_VERSION_TOO_NEW);

    for bad in [
        json!({ "schemaVersion": 0 }),
        json!({ "schemaVersion": -1 }),
        json!({ "schemaVersion": "1" }),
        json!({ "schemaVersion": null }),
        json!({ "profiles": [] }),
        json!([1, 2, 3]),
    ] {
        let err = migrate(bad).unwrap_err();
        assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
    }
}

#[test]
fn load_cleans_dangling_references_with_warnings_and_persists_clean_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let raw = read_fixture_bytes("v1-dangling-macro.json");
    fs::write(dir.join(CONFIG_FILE_NAME), &raw).unwrap();

    let outcome = load_from_dir(dir).unwrap();
    assert!(!outcome.read_only);
    assert!(!outcome.recovered_from_backup);

    let warnings: Vec<_> = outcome
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.code == codes::MACRO_NOT_FOUND)
        .collect();
    assert_eq!(
        warnings.len(),
        3,
        "3 个受悬空引用影响的绑定各产生一条 Warning"
    );

    let p = outcome.config.profile("p-default").unwrap();
    assert_eq!(p.bindings.len(), 2);
    assert!(p.bindings.iter().all(|b| b.id != "b-nonpair-dangling"));
    assert!(p.bindings.iter().all(|b| b.id != "b-pair-both-dangling"));
    assert!(p.bindings.iter().any(|b| b.id == "b-valid-keep"));
    let pair = p
        .bindings
        .iter()
        .find(|b| b.id == "b-pair-one-dangling")
        .unwrap();
    assert!(pair.on_press_macro_id.is_none());
    assert_eq!(pair.on_release_macro_id.as_deref(), Some("m-ok"));

    assert!(outcome.config.dangling_references().is_empty());
    assert!(outcome.config.validate(true).is_empty());

    // 干净副本已原子写回磁盘，且保留清理前文件备份
    let on_disk: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(CONFIG_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(on_disk, outcome.config);
    assert!(on_disk.dangling_references().is_empty());
    assert!(dir.join(BACKUP_FILE_NAME).exists());
}

#[test]
fn load_repairs_invalid_active_profile_and_recovers_from_bak_on_invalid_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    // 1) activeProfileId 指向不存在方案但结构可反序列化 -> 自动修正到首个方案并写回
    let mut cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p-real");
    cfg.active_profile_id = "ghost-profile".to_string();
    fs::write(
        dir.join(CONFIG_FILE_NAME),
        serde_json::to_string_pretty(&cfg).unwrap(),
    )
    .unwrap();
    let fixed = load_from_dir(dir).unwrap();
    assert_eq!(fixed.config.active_profile_id, "p-real");
    assert!(fixed
        .diagnostics
        .iter()
        .any(|d| d.code == codes::PROFILE_NOT_FOUND && d.severity == Severity::Warning));
    assert!(fixed.config.validate(true).is_empty());

    // 2) 结构可反序列化但 clickHoldMs 超限导致 validate 失败 -> 走 .bak 恢复
    // 先写 click_hold_ms=40 的配置，再写 click_hold_ms=50 的配置，此时 .bak 恰为 40 的那份。
    let mut v40 = fixed.config.clone();
    v40.settings.click_hold_ms = 40;
    save_to_dir(dir, &v40).unwrap();
    let mut good_main_cfg = v40.clone();
    good_main_cfg.settings.click_hold_ms = 50;
    save_to_dir(dir, &good_main_cfg).unwrap();
    let bak_cfg: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(BACKUP_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(bak_cfg, v40);

    let mut bad_main = good_main_cfg.clone();
    bad_main.settings.click_hold_ms = 999_999_999;
    fs::write(
        dir.join(CONFIG_FILE_NAME),
        serde_json::to_string_pretty(&bad_main).unwrap(),
    )
    .unwrap();
    let recovered = load_from_dir(dir).unwrap();
    assert!(recovered.recovered_from_backup);
    assert_eq!(recovered.config, v40);
    assert_eq!(recovered.config.settings.click_hold_ms, 40);
}

#[test]
fn export_bundle_full_and_filtered_selection_are_closed() {
    let mut cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    cfg.macros.insert("m1".into(), test_macro("m1", "宏1"));
    cfg.macros.insert("m2".into(), test_macro("m2", "孤立宏2"));
    cfg.profiles[0]
        .bindings
        .push(on_press_binding("b1", PhysicalMouseButton::X1, "m1"));
    cfg.profiles
        .push(sample_profile("p2", "第二方案", 1, Vec::new()));

    let all = export_bundle(&cfg, None).unwrap();
    assert_eq!(all.export_format, "macrobridge.bundle");
    assert_eq!(all.export_version, 1);
    assert!(!all.exported_at.is_empty());
    assert_eq!(all.macros.len(), 2);
    assert_eq!(all.profiles.len(), 2);
    assert!(all.validate_header().is_ok());

    let ids = vec!["p1".to_string()];
    let filtered = export_bundle(&cfg, Some(&ids)).unwrap();
    assert_eq!(filtered.profiles.len(), 1);
    assert_eq!(filtered.profiles[0].id, "p1");
    assert_eq!(filtered.macros.len(), 1);
    assert!(filtered.macros.contains_key("m1"));
}

#[test]
fn import_preview_reports_counts_duplicates_and_external_refs() {
    let mut existing = AppConfig::new_default("2026-12-29T00:00:00Z", "p-local");
    existing
        .macros
        .insert("local_ext".into(), test_macro("local_ext", "本机外部宏"));
    existing
        .macros
        .insert("dup_id".into(), test_macro("dup_id", "本机同名ID宏"));

    let mut bundle = ConfigBundle::new(
        [
            ("m_new".to_string(), test_macro("m_new", "包内新宏")),
            ("dup_id".to_string(), test_macro("dup_id", "包内同ID宏")),
        ]
        .into_iter()
        .collect(),
        vec![sample_profile(
            "bp1",
            "导入预览方案",
            0,
            vec![
                on_press_binding("eb1", PhysicalMouseButton::X1, "m_new"),
                on_press_binding("eb2", PhysicalMouseButton::X2, "local_ext"),
                on_press_binding("eb3", PhysicalMouseButton::Middle, "missing_x"),
                on_press_binding("eb4", PhysicalMouseButton::Left, "missing_x"),
            ],
        )],
        "2026-12-29T10:00:00Z",
    );

    let preview = build_import_preview(&bundle, &existing, "token-xyz".to_string()).unwrap();
    assert_eq!(preview.preview_token, "token-xyz");
    assert_eq!(preview.exported_at, "2026-12-29T10:00:00Z");
    assert_eq!(preview.macro_count, 2);
    assert_eq!(preview.profile_count, 1);
    assert_eq!(preview.binding_count, 4);
    assert_eq!(preview.duplicate_macro_count, 1);
    assert_eq!(preview.profiles.len(), 1);
    assert_eq!(preview.profiles[0].name, "导入预览方案");
    assert_eq!(preview.profiles[0].binding_count, 4);
    assert_eq!(preview.macro_names.len(), 2);
    assert_eq!(preview.missing_macro_refs, vec!["missing_x".to_string()]);
    assert_eq!(
        preview.resolvable_external_macro_refs,
        vec!["local_ext".to_string()]
    );
    assert!(!preview.has_errors());
    assert!(preview
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Warning && d.code == codes::MACRO_NOT_FOUND));

    // header 非法时预览直接 Err
    bundle.export_format = "bad.format".to_string();
    let err = build_import_preview(&bundle, &existing, "t".into()).unwrap_err();
    assert_eq!(err.code, codes::BUNDLE_FORMAT_INVALID);
}

fn complex_import_bundle() -> ConfigBundle {
    ConfigBundle::new(
        [
            ("bm-a".to_string(), test_macro("bm-a", "导入宏A")),
            ("bm-b".to_string(), test_macro("bm-b", "导入宏B")),
        ]
        .into_iter()
        .collect(),
        vec![sample_profile(
            "bp-1",
            "共享方案",
            0,
            vec![
                on_press_binding("bb1", PhysicalMouseButton::X1, "bm-a"),
                pair_binding("bb2", PhysicalMouseButton::X2, Some("bm-a"), Some("bm-b")),
            ],
        )],
        "2026-12-29T11:00:00Z",
    )
}

#[test]
fn merge_bundle_regenerates_ids_repeatedly_and_remaps_all_reference_fields() {
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p-existing");
    config.profiles[0].name = "共享方案".to_string();
    config
        .macros
        .insert("bm-a".to_string(), test_macro("bm-a", "本机原有同名ID宏"));
    let original_macro = config.macros.get("bm-a").unwrap().clone();

    let bundle = complex_import_bundle();
    let res = ImportResolutionDto::default();
    assert!(res.regenerate_ids);

    let s1 = merge_bundle(&mut config, &bundle, &res).unwrap();
    let s2 = merge_bundle(&mut config, &bundle, &res).unwrap();

    assert_eq!(s1.imported_macro_ids.len(), 2);
    assert_eq!(s1.imported_profile_ids.len(), 1);
    assert_eq!(s1.imported_binding_count, 2);
    assert_eq!(s1.remapped_macro_count, 2);
    assert_eq!(s2.imported_macro_ids.len(), 2);
    assert_eq!(s2.remapped_macro_count, 2);

    // 两次导入的宏 ID、方案 ID 完全不重叠
    assert!(s1
        .imported_macro_ids
        .iter()
        .all(|id| !s2.imported_macro_ids.contains(id)));
    assert_ne!(s1.imported_profile_ids[0], s2.imported_profile_ids[0]);

    // 原有同 ID 宏本体未被覆盖
    assert_eq!(config.macros.get("bm-a").unwrap(), &original_macro);
    assert_eq!(config.macros.len(), 1 + 4);
    assert_eq!(config.profiles.len(), 3);

    // 名称追加序号不覆盖现有同名方案
    let p1 = config.profile(&s1.imported_profile_ids[0]).unwrap();
    let p2 = config.profile(&s2.imported_profile_ids[0]).unwrap();
    assert_eq!(p1.name, "共享方案 (2)");
    assert_eq!(p2.name, "共享方案 (3)");
    assert_eq!(p1.order, 1);
    assert_eq!(p2.order, 2);
    assert_eq!(
        config
            .profiles
            .iter()
            .find(|p| p.id == "p-existing")
            .unwrap()
            .order,
        0
    );

    // 绑定 ID 全新，所有引用字段（macroId/onPressMacroId/onReleaseMacroId）重映射到本次新宏
    let mut all_binding_ids = std::collections::HashSet::new();
    for p in &config.profiles {
        for b in &p.bindings {
            assert!(all_binding_ids.insert(b.id.clone()), "绑定 UUID 不得重复");
            for mid in b.required_macro_ids() {
                assert_ne!(mid, "bm-a");
            }
        }
    }
    for b in &p1.bindings {
        for mid in b.required_macro_ids() {
            assert!(s1.imported_macro_ids.iter().any(|id| id == mid));
            assert!(config.macros.contains_key(mid));
        }
    }
    let pair_b = p1
        .bindings
        .iter()
        .find(|b| b.mode == PlaybackMode::PressReleasePair)
        .unwrap();
    assert!(s1
        .imported_macro_ids
        .contains(pair_b.on_press_macro_id.as_ref().unwrap()));
    assert!(s1
        .imported_macro_ids
        .contains(pair_b.on_release_macro_id.as_ref().unwrap()));
    assert_ne!(pair_b.on_press_macro_id, pair_b.on_release_macro_id);

    assert!(config.dangling_references().is_empty());
    assert!(config.validate(true).is_empty());
}

#[test]
fn merge_bundle_keeps_active_and_master_by_default_and_switches_when_requested() {
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p-orig");
    config.master_enabled = false;
    let bundle = complex_import_bundle();

    let default_s = merge_bundle(&mut config, &bundle, &ImportResolutionDto::default()).unwrap();
    assert_eq!(config.active_profile_id, "p-orig");
    assert!(!config.master_enabled);

    let switch_res = ImportResolutionDto {
        switch_to_imported_profile: true,
        ..ImportResolutionDto::default()
    };
    let switch_s = merge_bundle(&mut config, &bundle, &switch_res).unwrap();
    assert_eq!(config.active_profile_id, switch_s.imported_profile_ids[0]);
    assert_ne!(config.active_profile_id, default_s.imported_profile_ids[0]);
    assert!(!config.master_enabled, "导入绝不改变总开关状态");

    // 空方案包且 switch=true 时不切换
    let empty_bundle = ConfigBundle::new(Default::default(), Vec::new(), "2026-12-29T00:00:00Z");
    let before_active = config.active_profile_id.clone();
    let es = merge_bundle(&mut config, &empty_bundle, &switch_res).unwrap();
    assert!(es.imported_profile_ids.is_empty());
    assert_eq!(config.active_profile_id, before_active);
}

#[test]
fn merge_bundle_handles_external_missing_and_local_resolvable_refs() {
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    config.macros.insert(
        "local-shared".to_string(),
        test_macro("local-shared", "本机共享宏"),
    );

    let bundle = ConfigBundle::new(
        Default::default(),
        vec![sample_profile(
            "ext-p",
            "含外部引用方案",
            0,
            vec![
                on_press_binding("x1", PhysicalMouseButton::X1, "local-shared"),
                on_press_binding("x2", PhysicalMouseButton::X2, "ghost-ext"),
                pair_binding(
                    "x3",
                    PhysicalMouseButton::Middle,
                    Some("ghost-ext-p"),
                    Some("local-shared"),
                ),
                pair_binding(
                    "x4",
                    PhysicalMouseButton::Left,
                    Some("ghost-1"),
                    Some("ghost-2"),
                ),
            ],
        )],
        "2026-12-29T11:30:00Z",
    );

    let preview = build_import_preview(&bundle, &config, "pt".into()).unwrap();
    assert_eq!(
        preview.missing_macro_refs,
        vec![
            "ghost-1".to_string(),
            "ghost-2".to_string(),
            "ghost-ext".to_string(),
            "ghost-ext-p".to_string(),
        ]
    );
    assert_eq!(preview.resolvable_external_macro_refs, vec!["local-shared"]);

    let summary = merge_bundle(&mut config, &bundle, &ImportResolutionDto::default()).unwrap();
    assert_eq!(summary.imported_binding_count, 2);
    assert_eq!(summary.imported_macro_ids.len(), 0);
    let warnings = summary
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.code == codes::MACRO_NOT_FOUND)
        .count();
    assert_eq!(warnings, 3, "3 个受外部缺失引用影响的绑定各给一条 Warning");

    let new_p = config.profile(&summary.imported_profile_ids[0]).unwrap();
    assert_eq!(new_p.bindings.len(), 2);
    let kept_onpress = new_p
        .bindings
        .iter()
        .find(|b| b.mode == PlaybackMode::OnPress)
        .unwrap();
    assert_eq!(kept_onpress.macro_id.as_deref(), Some("local-shared"));
    let kept_pair = new_p
        .bindings
        .iter()
        .find(|b| b.mode == PlaybackMode::PressReleasePair)
        .unwrap();
    assert!(kept_pair.on_press_macro_id.is_none());
    assert_eq!(
        kept_pair.on_release_macro_id.as_deref(),
        Some("local-shared")
    );

    assert!(config.dangling_references().is_empty());
    assert!(config.validate(true).is_empty());
}

#[test]
fn merge_bundle_transaction_rolls_back_on_limits_and_invalid_ir() {
    // a) 宏库合并超 MAX_MACROS：原 config 与磁盘均不变
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    for i in 0..MAX_MACROS {
        let id = format!("m-{i}");
        config.macros.insert(id.clone(), test_macro(&id, "填充宏"));
    }
    let tmp = tempfile::tempdir().unwrap();
    save_to_dir(tmp.path(), &config).unwrap();
    let disk_before = fs::read(tmp.path().join(CONFIG_FILE_NAME)).unwrap();

    let snapshot = config.clone();
    let one_macro_bundle = ConfigBundle::new(
        [("extra".to_string(), test_macro("extra", "超限宏"))]
            .into_iter()
            .collect(),
        Vec::new(),
        "2026-12-29T00:00:00Z",
    );
    let err = merge_bundle(
        &mut config,
        &one_macro_bundle,
        &ImportResolutionDto::default(),
    )
    .unwrap_err();
    assert_eq!(err.code, codes::MACRO_LIMIT_EXCEEDED);
    assert_eq!(config, snapshot);
    assert_eq!(
        fs::read(tmp.path().join(CONFIG_FILE_NAME)).unwrap(),
        disk_before
    );

    // b) 方案超 MAX_PROFILES
    let small_cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    let mut snap_small = small_cfg.clone();
    let many_profiles: Vec<Profile> = (0..=core_types::MAX_PROFILES)
        .map(|i| sample_profile(&format!("bp-{i}"), "批量方案", i as i32, Vec::new()))
        .collect();
    let profiles_bundle =
        ConfigBundle::new(Default::default(), many_profiles, "2026-12-29T00:00:00Z");
    let err_p = merge_bundle(
        &mut snap_small,
        &profiles_bundle,
        &ImportResolutionDto::default(),
    )
    .unwrap_err();
    assert_eq!(err_p.code, codes::PROFILE_LIMIT_EXCEEDED);
    assert_eq!(snap_small, small_cfg);

    // c) 包内宏 IR 非法（delay_ms 超过 600000ms）
    let mut bad_ir_macro = test_macro("bad-ir", "非法延迟宏");
    bad_ir_macro.program = IrProgram::sequence(vec![IrNode::DelayMs { ms: 700_000 }]);
    let ir_bundle = ConfigBundle::new(
        [("bad-ir".to_string(), bad_ir_macro)].into_iter().collect(),
        Vec::new(),
        "2026-12-29T00:00:00Z",
    );
    let mut snap_ir = small_cfg.clone();
    let err_ir =
        merge_bundle(&mut snap_ir, &ir_bundle, &ImportResolutionDto::default()).unwrap_err();
    assert!(matches!(
        err_ir.code.as_str(),
        codes::IR_VALIDATION_FAILED | codes::CONFIG_SCHEMA_INVALID
    ));
    assert_eq!(snap_ir, small_cfg);

    // d) 单方案绑定数超 MAX_BINDINGS_PER_PROFILE
    let too_many_b: Vec<Binding> = (0..=core_types::MAX_BINDINGS_PER_PROFILE)
        .map(|i| on_press_binding(&format!("bb{i}"), PhysicalMouseButton::X1, "extra"))
        .collect();
    let bind_bundle = ConfigBundle::new(
        [("extra".to_string(), test_macro("extra", "宏"))]
            .into_iter()
            .collect(),
        vec![sample_profile("bp", "绑定超限方案", 0, too_many_b)],
        "2026-12-29T00:00:00Z",
    );
    let mut snap_bind = small_cfg.clone();
    let err_b = merge_bundle(
        &mut snap_bind,
        &bind_bundle,
        &ImportResolutionDto::default(),
    )
    .unwrap_err();
    assert_eq!(err_b.code, codes::BINDING_LIMIT_EXCEEDED);
    assert_eq!(snap_bind, small_cfg);
}

#[test]
fn merge_bundle_rejects_invalid_headers_without_modifying_config() {
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    let snapshot = config.clone();

    let mut b1 = complex_import_bundle();
    b1.export_format = "wrong.format".to_string();
    let e1 = merge_bundle(&mut config, &b1, &ImportResolutionDto::default()).unwrap_err();
    assert_eq!(e1.code, codes::BUNDLE_FORMAT_INVALID);
    assert_eq!(config, snapshot);

    let mut b2 = complex_import_bundle();
    b2.export_version = 2;
    let e2 = merge_bundle(&mut config, &b2, &ImportResolutionDto::default()).unwrap_err();
    assert_eq!(e2.code, codes::BUNDLE_VERSION_UNSUPPORTED);
    assert_eq!(config, snapshot);

    let mut b0 = complex_import_bundle();
    b0.export_version = 0;
    let e0 = merge_bundle(&mut config, &b0, &ImportResolutionDto::default()).unwrap_err();
    assert_eq!(e0.code, codes::BUNDLE_VERSION_UNSUPPORTED);
    assert_eq!(config, snapshot);
}

#[test]
fn merge_bundle_regenerate_false_resolves_id_conflicts_without_overwriting() {
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    config.macros.insert(
        "shared-id".to_string(),
        test_macro("shared-id", "本机原宏-不可覆盖"),
    );
    let original_shared = config.macros.get("shared-id").unwrap().clone();

    let bundle = ConfigBundle::new(
        [
            (
                "shared-id".to_string(),
                test_macro("shared-id", "包内冲突宏"),
            ),
            ("fresh-id".to_string(), test_macro("fresh-id", "包内全新宏")),
        ]
        .into_iter()
        .collect(),
        vec![sample_profile(
            "bp",
            "冲突测试方案",
            0,
            vec![
                on_press_binding("cb1", PhysicalMouseButton::X1, "shared-id"),
                on_press_binding("cb2", PhysicalMouseButton::X2, "fresh-id"),
            ],
        )],
        "2026-12-29T00:00:00Z",
    );

    let res = ImportResolutionDto {
        regenerate_ids: false,
        ..ImportResolutionDto::default()
    };
    let summary = merge_bundle(&mut config, &bundle, &res).unwrap();

    assert_eq!(config.macros.get("shared-id").unwrap(), &original_shared);
    assert_eq!(summary.imported_macro_ids.len(), 2);
    assert_eq!(summary.remapped_macro_count, 1);
    assert!(summary
        .diagnostics
        .iter()
        .any(|d| d.message.contains("冲突")));

    assert!(config.macros.contains_key("fresh-id"));
    assert_eq!(config.macros.get("fresh-id").unwrap().name, "包内全新宏");

    let new_p = config.profile(&summary.imported_profile_ids[0]).unwrap();
    let b_shared = new_p
        .bindings
        .iter()
        .find(|b| b.trigger == TriggerSpec::mouse(PhysicalMouseButton::X1))
        .unwrap();
    let remapped_id = b_shared.macro_id.as_deref().unwrap();
    assert_ne!(remapped_id, "shared-id");
    assert_eq!(config.macros.get(remapped_id).unwrap().name, "包内冲突宏");

    assert!(config.dangling_references().is_empty());
    assert!(config.validate(true).is_empty());
}

#[test]
fn preview_cache_peek_does_not_consume_and_take_consumes_once() {
    let cache = ImportPreviewCache::default();
    let bundle = complex_import_bundle();
    let token = cache.insert(bundle.clone());
    assert!(!token.is_empty());

    assert_eq!(cache.peek(&token).unwrap(), bundle);
    assert_eq!(cache.peek(&token).unwrap(), bundle);

    assert_eq!(cache.take(&token).unwrap(), bundle);
    let err_take2 = cache.take(&token).unwrap_err();
    assert_eq!(err_take2.code, codes::IMPORT_PREVIEW_NOT_FOUND);
    let err_peek = cache.peek(&token).unwrap_err();
    assert_eq!(err_peek.code, codes::IMPORT_PREVIEW_NOT_FOUND);

    let err_unknown = cache.peek("unknown-token").unwrap_err();
    assert_eq!(err_unknown.code, codes::IMPORT_PREVIEW_NOT_FOUND);
    let err_unknown_take = cache.take("unknown-token").unwrap_err();
    assert_eq!(err_unknown_take.code, codes::IMPORT_PREVIEW_NOT_FOUND);
}

#[test]
fn preview_cache_ttl_expiry_evicts_entries() {
    let cache = ImportPreviewCache::new(5, Duration::from_millis(30));
    let bundle = complex_import_bundle();
    let t1 = cache.insert(bundle.clone());
    assert!(cache.peek(&t1).is_ok());
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        cache.peek(&t1).unwrap_err().code,
        codes::IMPORT_PREVIEW_NOT_FOUND
    );

    let t2 = cache.insert(bundle);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        cache.take(&t2).unwrap_err().code,
        codes::IMPORT_PREVIEW_NOT_FOUND
    );
}

#[test]
fn preview_cache_capacity_evicts_oldest_and_zero_capacity_treated_as_one() {
    let cache = ImportPreviewCache::new(2, Duration::from_secs(60));
    let b = complex_import_bundle();
    let t1 = cache.insert(b.clone());
    let t2 = cache.insert(b.clone());
    let t3 = cache.insert(b);
    assert_eq!(
        cache.peek(&t1).unwrap_err().code,
        codes::IMPORT_PREVIEW_NOT_FOUND
    );
    assert!(cache.peek(&t2).is_ok());
    assert!(cache.peek(&t3).is_ok());

    let zero_cap = ImportPreviewCache::new(0, Duration::from_secs(60));
    let a = zero_cap.insert(complex_import_bundle());
    let b_token = zero_cap.insert(complex_import_bundle());
    assert_eq!(
        zero_cap.peek(&a).unwrap_err().code,
        codes::IMPORT_PREVIEW_NOT_FOUND
    );
    assert!(zero_cap.peek(&b_token).is_ok());
}

#[test]
fn preview_token_consistency_survives_disk_bundle_file_replacement() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let bundle_a = complex_import_bundle();
    let mut bundle_b = bundle_a.clone();
    bundle_b.macros.clear();
    bundle_b.macros.insert(
        "bm-a".to_string(),
        test_macro("bm-a", "伪造替换宏ZZZ-被替换后的内容"),
    );
    bundle_b.profiles[0].name = "方案B-伪造".to_string();

    // 1. 模拟 app-service 读取磁盘导出文件并缓存快照
    let export_file = dir.join("export-bundle.json");
    fs::write(
        &export_file,
        serde_json::to_string_pretty(&bundle_a).unwrap(),
    )
    .unwrap();
    let read_from_disk: ConfigBundle =
        serde_json::from_str(&fs::read_to_string(&export_file).unwrap()).unwrap();
    let cache = ImportPreviewCache::default();
    let token = cache.insert(read_from_disk);

    // 2. 预览后磁盘原文件被篡改替换为 bundle_B
    fs::write(
        &export_file,
        serde_json::to_string_pretty(&bundle_b).unwrap(),
    )
    .unwrap();

    // 3. commit 时只凭 previewToken 取缓存快照（绝不重读 export_file）
    let snapshot = cache.take(&token).unwrap();
    assert_eq!(snapshot, bundle_a);
    assert!(snapshot.macros.values().any(|m| m.name == "导入宏A"));
    assert!(!snapshot
        .macros
        .values()
        .any(|m| m.name.contains("伪造替换宏ZZZ")));

    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p-main");
    let merge_summary =
        merge_bundle(&mut config, &snapshot, &ImportResolutionDto::default()).unwrap();
    save_to_dir(dir, &config).unwrap();

    let persisted: AppConfig =
        serde_json::from_slice(&fs::read(dir.join(CONFIG_FILE_NAME)).unwrap()).unwrap();
    let imported_p = persisted
        .profile(&merge_summary.imported_profile_ids[0])
        .unwrap();
    assert_eq!(imported_p.name, "共享方案");
    let mut imported_names: Vec<&str> = merge_summary
        .imported_macro_ids
        .iter()
        .map(|mid| persisted.macros.get(mid).unwrap().name.as_str())
        .collect();
    imported_names.sort_unstable();
    assert_eq!(imported_names, vec!["导入宏A", "导入宏B"]);
    assert!(persisted
        .macros
        .values()
        .all(|m| !m.name.contains("伪造替换宏ZZZ")));
    assert!(persisted.macros.values().all(|m| !m.name.contains("伪造")));

    // token 已消费不可重放
    assert_eq!(
        cache.take(&token).unwrap_err().code,
        codes::IMPORT_PREVIEW_NOT_FOUND
    );
}

#[test]
fn remove_macro_with_references_enforces_in_use_and_unbinds_safely() {
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    config
        .macros
        .insert("m1".into(), test_macro("m1", "被引用宏"));
    config
        .macros
        .insert("m2".into(), test_macro("m2", "其他宏"));
    config.profiles[0].bindings = vec![
        on_press_binding("r1", PhysicalMouseButton::X1, "m1"),
        pair_binding("r2", PhysicalMouseButton::X2, Some("m1"), None),
        on_press_binding("r3", PhysicalMouseButton::Middle, "m2"),
    ];
    assert_eq!(reference_count(&config, "m1"), 2);
    assert_eq!(reference_count(&config, "m2"), 1);
    assert_eq!(reference_count(&config, "m-unknown"), 0);

    let snapshot = config.clone();
    let err = remove_macro_with_references(&mut config, "m1", false).unwrap_err();
    assert_eq!(err.code, codes::MACRO_IN_USE);
    assert_eq!(config, snapshot, "拒绝删除时原配置完全不变");
    let details = err.details.unwrap();
    assert!(details["references"].is_array());
    assert_eq!(details["references"].as_array().unwrap().len(), 2);

    let removed_refs = remove_macro_with_references(&mut config, "m1", true).unwrap();
    assert_eq!(removed_refs.len(), 2);
    assert!(!config.macros.contains_key("m1"));
    assert!(config.macros.contains_key("m2"));
    assert_eq!(reference_count(&config, "m1"), 0);
    assert_eq!(config.profiles[0].bindings.len(), 1);
    assert_eq!(config.profiles[0].bindings[0].id, "r3");
    assert!(config.dangling_references().is_empty());
    assert!(config.validate(true).is_empty());

    let err_missing = remove_macro_with_references(&mut config, "m-not-there", true).unwrap_err();
    assert_eq!(err_missing.code, codes::MACRO_NOT_FOUND);
}

#[test]
fn config_store_facade_and_path_helpers_work() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("store-subdir");
    let store = ConfigStore::new(&dir);
    assert_eq!(store.dir(), dir.as_path());

    let mut loaded = store.load().unwrap();
    assert!(dir.join(CONFIG_FILE_NAME).exists());
    loaded.config.settings.click_hold_ms = 33;
    store.save(&loaded.config).unwrap();
    store.flush().unwrap();

    let reloaded = store.load().unwrap();
    assert_eq!(reloaded.config.settings.click_hold_ms, 33);

    let default_app_data = app_data_dir();
    assert_eq!(
        default_app_data.file_name().and_then(|s| s.to_str()),
        Some(core_types::APP_DATA_DIR_NAME)
    );

    let cpath = corrupt_backup_path(&dir, "2026-12-29T16:05:01.123Z");
    assert_eq!(cpath.parent().unwrap(), dir.as_path());
    assert_eq!(
        cpath.file_name().unwrap().to_str().unwrap(),
        corrupt_backup_file_name("2026-12-29T16:05:01.123Z")
    );
    assert!(!cpath.to_string_lossy().contains("16:05"));
}

#[test]
fn all_config_fixtures_match_expected_schema_contract() {
    let dir = fixture_dir();
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    for required in [
        "corrupt-truncated.json",
        "future-schema.json",
        "v1-dangling-macro.json",
        "v1-valid.json",
        "v1-zh-nonascii.json",
    ] {
        assert!(
            names.iter().any(|n| n == required),
            "缺少 fixture {required}"
        );
    }

    for name in &names {
        let bytes = fs::read(dir.join(name)).unwrap();
        assert!(
            !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "{name} 不应含 UTF-8 BOM"
        );
    }

    let valid = fixture_config("v1-valid.json");
    assert!(valid.validate(true).is_empty());

    let future: AppConfig =
        serde_json::from_slice(&read_fixture_bytes("future-schema.json")).unwrap();
    assert_eq!(future.schema_version, 99);
    assert!(future
        .validate(true)
        .iter()
        .any(|d| d.code == codes::CONFIG_VERSION_TOO_NEW));
    let fut_val: serde_json::Value =
        serde_json::from_slice(&read_fixture_bytes("future-schema.json")).unwrap();
    assert_eq!(
        ensure_supported_schema_version(&fut_val).unwrap_err().code,
        codes::CONFIG_VERSION_TOO_NEW
    );

    let corrupt_str = read_fixture_str("corrupt-truncated.json");
    assert!(serde_json::from_str::<AppConfig>(&corrupt_str).is_err());

    let zh = fixture_config("v1-zh-nonascii.json");
    assert!(zh.validate(true).is_empty());
    assert!(zh.macros.values().any(|m| m.name.contains("中文")));

    let dangling = fixture_config("v1-dangling-macro.json");
    assert_eq!(dangling.schema_version, 1);
    assert!(!dangling.dangling_references().is_empty());
}

#[test]
fn remove_macro_unbinds_partial_pair_branch_correctly() {
    let mut config = AppConfig::new_default("2026-12-29T00:00:00Z", "p1");
    config
        .macros
        .insert("m-del".into(), test_macro("m-del", "待删"));
    config
        .macros
        .insert("m-keep".into(), test_macro("m-keep", "保留"));
    config.profiles[0].bindings = vec![pair_binding(
        "pb",
        PhysicalMouseButton::X1,
        Some("m-del"),
        Some("m-keep"),
    )];
    remove_macro_with_references(&mut config, "m-del", true).unwrap();
    let b = &config.profiles[0].bindings[0];
    assert!(b.on_press_macro_id.is_none());
    assert_eq!(b.on_release_macro_id.as_deref(), Some("m-keep"));
    assert!(b.validate().is_empty());
}
