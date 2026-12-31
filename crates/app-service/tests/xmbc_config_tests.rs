//! 阶段 2 V1.1-1：真实 XMBCSettings.xml（2.20.5）导入预览与事务性提交集成测试。

use std::sync::Arc;

use app_service::{AppService, AppServiceOptions, NoopEventSink, NoopShellHooks};
use core_types::{error_codes as codes, PhysicalMouseButton, PlaybackMode, Severity};
use engine::test_support::MockInputSink;

struct Harness {
    service: Arc<AppService>,
    sink: MockInputSink,
    _dir: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.service.shutdown();
    }
}

fn start_harness() -> Harness {
    let sink = MockInputSink::new();
    let dir = tempfile::tempdir().expect("tempdir");
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: None,
        event_sink: Arc::new(NoopEventSink),
        shell_hooks: Arc::new(NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
    })
    .expect("start app-service");
    Harness {
        service,
        sink,
        _dir: dir,
    }
}

fn fixture_path() -> String {
    let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/xmbc/xml/xmbcsettings-2.20.5-sample.xml");
    p.to_string_lossy().to_string()
}

fn write_temp_xml(name: &str, content: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(name);
    std::fs::write(&path, content).expect("write xml");
    (dir, path.to_string_lossy().to_string())
}

#[test]
fn real_xmbc_settings_preview_matches_known_structure_and_counts() {
    let h = start_harness();
    let preview = h
        .service
        .preview_xmbc_config_file(fixture_path())
        .expect("preview real sample");
    assert_eq!(preview.xmbc_version, "2.20.5");
    assert_eq!(preview.file_name, "xmbcsettings-2.20.5-sample.xml");
    assert_eq!(preview.summary.profiles, 3);
    assert_eq!(preview.summary.bindings, 3);
    assert_eq!(preview.summary.macros, 3);
    assert_eq!(preview.summary.blocked, 0);
    // 扫描层数 = Layers Number(2)：Default 9 按钮 + 原神 layer0 9 + layer1 9 = 27 按钮
    // 不支持条目：mts 27 + Tilt/Wheel 12 + 原生动作码 action=74 非 Tilt/Wheel 4 = 43
    assert_eq!(preview.summary.unsupported, 43);
    assert_eq!(
        preview
            .unsupported
            .iter()
            .filter(|u| u.category == "mts")
            .count(),
        27
    );
    assert_eq!(
        preview
            .unsupported
            .iter()
            .filter(|u| u.category == "tiltWheel")
            .count(),
        12
    );
    assert_eq!(
        preview
            .unsupported
            .iter()
            .filter(|u| u.category == "nativeAction")
            .count(),
        4
    );
    assert!(preview
        .unsupported
        .iter()
        .all(|u| !u.profile_name.is_empty()));
    assert!(preview.unsupported.iter().any(|u| u.category == "tiltWheel"
        && u.button == "TiltLeft"
        && u.profile_name == "原神（XMBC）"));

    let names: Vec<&str> = preview.profiles.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["默认方案（XMBC）", "原神（XMBC）", "原神 · 第 2 层（XMBC）"]
    );

    let default_p = &preview.profiles[0];
    assert_eq!(default_p.source_layer, 0);
    assert!(default_p.source_application.is_none());
    assert!(default_p.bindings.is_empty());
    assert!(!default_p.importable);
    assert!(default_p
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_DEFAULT_EMPTY"));

    let app_p = &preview.profiles[1];
    assert_eq!(app_p.source_layer, 0);
    assert_eq!(app_p.source_application.as_deref(), Some("yuanshen.exe"));
    assert_eq!(app_p.process_rule, vec!["yuanshen.exe"]);
    assert_eq!(app_p.macro_count, 2);
    assert!(app_p.importable);
    assert_eq!(app_p.bindings.len(), 2);
    let xleft = &app_p.bindings[0];
    assert_eq!(xleft.button, "XLeft");
    assert_eq!(xleft.action_code, 28);
    assert_eq!(xleft.desc, "冰神");
    assert_eq!(xleft.macro_name, "冰神");
    assert_eq!(xleft.trigger, Some(PhysicalMouseButton::X1));
    assert_eq!(xleft.playback_mode, PlaybackMode::OnPress);
    assert!(xleft.block_original);
    assert!(xleft.importable);
    assert!(xleft.disabled_in_xmbc, "真实样本 active=false 需明确标记");
    assert!(!xleft.keys_source.is_empty());
    assert!(xleft
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_BUTTON_DISABLED" && d.severity == Severity::Info));
    let xright = &app_p.bindings[1];
    assert_eq!(xright.button, "XRight");
    assert_eq!(xright.macro_name, "火神");
    assert_eq!(xright.trigger, Some(PhysicalMouseButton::X2));
    assert!(xright.block_original);
    assert!(xright.disabled_in_xmbc);

    let layer1 = &preview.profiles[2];
    assert_eq!(layer1.source_layer, 1);
    assert_eq!(layer1.source_application.as_deref(), Some("yuanshen.exe"));
    assert_eq!(layer1.bindings.len(), 1);
    assert_eq!(layer1.bindings[0].button, "XLeft_Layer1");
    assert_eq!(layer1.bindings[0].macro_name, "火神 (2)");
    assert_eq!(layer1.bindings[0].trigger, Some(PhysicalMouseButton::X1));
    assert!(layer1.bindings[0].block_original);
    assert!(layer1.importable);

    // 应用无法映射的设置出现在兼容报告
    for setting in [
        "MatchType",
        "WindowArea",
        "Script",
        "EnableScript",
        "RegExMatching",
    ] {
        assert!(
            preview
                .diagnostics
                .iter()
                .any(|d| d.code == "XMBC_SETTING_UNMAPPED" && d.message.contains(setting)),
            "缺少 {setting} 的兼容报告"
        );
    }
    assert!(preview
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_LAYER_SETTINGS_UNMAPPED"));
    assert!(preview
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_IMPORT_SAFETY"));
    // 预览不修改任何配置/运行状态
    assert!(h.service.list_macros().unwrap().is_empty());
    assert_eq!(h.service.list_profiles().unwrap().profiles.len(), 1);
    assert!(h.sink.all_actions().is_empty());
}

#[test]
fn commit_real_xmbc_import_is_atomic_safe_and_reimport_appends_without_conflict() {
    let h = start_harness();
    h.service.set_master_enabled(true).unwrap();
    let active_before = h.service.get_engine_status().unwrap().active_profile_id;

    let preview = h.service.preview_xmbc_config_file(fixture_path()).unwrap();
    let token = preview.preview_token.clone();
    let result = h
        .service
        .commit_xmbc_config_import(token.clone(), None)
        .expect("commit all");
    assert_eq!(result.imported_profile_ids.len(), 3);
    assert_eq!(result.imported_macro_ids.len(), 3);
    assert_eq!(result.imported_binding_count, 3);
    assert!(result.skipped_bindings.is_empty());

    // 同一 token 只能消费一次
    let err = h
        .service
        .commit_xmbc_config_import(token, None)
        .unwrap_err();
    assert_eq!(err.code, codes::IMPORT_PREVIEW_NOT_FOUND);

    let profiles = h.service.list_profiles().unwrap();
    assert_eq!(
        profiles.active_profile_id, active_before,
        "导入不得自动切换方案"
    );
    let names: Vec<&str> = profiles.profiles.iter().map(|p| p.name.as_str()).collect();
    assert!(names.contains(&"默认方案（XMBC）"));
    assert!(names.contains(&"原神（XMBC）"));
    assert!(names.contains(&"原神 · 第 2 层（XMBC）"));
    let app_profile = profiles
        .profiles
        .iter()
        .find(|p| p.name == "原神（XMBC）")
        .unwrap();
    assert_eq!(
        app_profile.auto_switch_rule.process_names,
        vec!["yuanshen.exe"]
    );
    assert!(app_profile.notes.contains("yuanshen.exe"));
    assert_eq!(app_profile.bindings.len(), 2);
    let b_x1 = app_profile
        .bindings
        .iter()
        .find(|b| {
            matches!(
                b.trigger,
                core_types::TriggerSpec::MouseButton {
                    button: PhysicalMouseButton::X1,
                    ..
                }
            )
        })
        .unwrap();
    assert!(b_x1.block_original);
    assert_eq!(b_x1.mode, PlaybackMode::OnPress);
    let macro_id = b_x1.macro_id.clone().unwrap();
    let detail = h.service.get_macro(macro_id.clone()).unwrap();
    assert_eq!(detail.name, "冰神");
    assert_eq!(detail.origin.adapter_id, "xmbc.config");
    assert_eq!(detail.origin.adapter_version, "2.20.5");
    assert_eq!(detail.origin.source_kind, core_types::MacroSourceKind::Xmbc);
    assert_eq!(detail.origin.source_app.as_deref(), Some("XMBC"));
    assert_eq!(detail.origin.source_app_version.as_deref(), Some("2.20.5"));
    assert!(!detail.origin.source_hash.is_empty());
    assert!(!detail
        .source_text
        .as_deref()
        .unwrap_or("")
        .trim()
        .is_empty());
    // 导入的宏仍可导出 XMBC 且可 DryRun
    let export = h.service.export_macro_xmbc(macro_id.clone()).unwrap();
    assert!(export.ok, "{:?}", export.diagnostics);
    assert!(!export.text.unwrap_or_default().trim().is_empty());
    let dry = h.service.dry_run_macro(macro_id, true).unwrap();
    assert!(dry.completed);
    assert!(dry.action_count > 0);

    // 导入不自动运行/不改变总开关与急停状态
    assert!(h.sink.all_actions().is_empty());
    assert!(h.service.list_running_tasks().unwrap().is_empty());
    let status = h.service.get_engine_status().unwrap();
    assert!(status.master_enabled);
    assert!(!status.emergency_stopped);

    // 配置已持久化到磁盘且校验通过
    let disk = std::fs::read_to_string(h._dir.path().join("config.json")).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&disk).unwrap();
    assert!(parsed["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "原神（XMBC）"));

    // 再次预览 + 只勾选一个绑定：追加新批次，名称自动去重不冲突
    let preview2 = h.service.preview_xmbc_config_file(fixture_path()).unwrap();
    let only_key = preview2.profiles[1].bindings[0].key.clone();
    let result2 = h
        .service
        .commit_xmbc_config_import(preview2.preview_token.clone(), Some(vec![only_key]))
        .unwrap();
    assert_eq!(result2.imported_profile_ids.len(), 1);
    assert_eq!(result2.imported_macro_ids.len(), 1);
    assert_eq!(result2.imported_binding_count, 1);
    assert_eq!(result2.skipped_bindings.len(), 2);
    let profiles2 = h.service.list_profiles().unwrap();
    let names2: Vec<&str> = profiles2.profiles.iter().map(|p| p.name.as_str()).collect();
    assert!(names2.contains(&"原神（XMBC） (2)"), "names={names2:?}");
    let new_macro = h
        .service
        .get_macro(result2.imported_macro_ids[0].clone())
        .unwrap();
    assert_eq!(new_macro.name, "冰神 (2)");
    // 所有方案名/宏名唯一
    let mut seen = std::collections::HashSet::new();
    for p in &profiles2.profiles {
        assert!(seen.insert(p.name.clone()), "方案名重复：{}", p.name);
    }
    let macros = h.service.list_macros().unwrap();
    let mut seen_m = std::collections::HashSet::new();
    for m in &macros {
        assert!(seen_m.insert(m.name.clone()), "宏名重复：{}", m.name);
    }
}

#[test]
fn commit_rejects_unknown_or_blocked_selection_and_bad_files_are_reported_clearly() {
    let h = start_harness();

    // 未知选择键：报错且 token 已消费
    let preview = h.service.preview_xmbc_config_file(fixture_path()).unwrap();
    let err = h
        .service
        .commit_xmbc_config_import(
            preview.preview_token.clone(),
            Some(vec!["no-such-key".to_string()]),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
    let err = h
        .service
        .commit_xmbc_config_import(preview.preview_token, None)
        .unwrap_err();
    assert_eq!(err.code, codes::IMPORT_PREVIEW_NOT_FOUND);

    // 含阻塞候选的 XML：默认导入仅导入可导入项，明确勾选阻塞项被拒绝
    let xml = r#"<root>
      <version major="2" minor="20" revision="5" build="0" />
      <Layers Number="1" />
      <Default />
      <Applications>
        <Application Name="a.exe" Description="坏脚本应用" Enabled="true">
          <XLeft action="28" keys="{FOO}" active="true" blockmouse="true" desc="坏" />
          <XRight action="28" keys="{LMB}" active="true" blockmouse="true" desc="好" />
        </Application>
      </Applications>
    </root>"#;
    let (_dir, path) = write_temp_xml("blocked.xml", xml);
    let p2 = h.service.preview_xmbc_config_file(path.clone()).unwrap();
    assert_eq!(p2.summary.blocked, 1);
    assert_eq!(p2.summary.macros, 1);
    let blocked_key = p2.profiles[1].bindings[0].key.clone();
    assert!(!p2.profiles[1].bindings[0].importable);
    assert!(p2.profiles[1].bindings[0]
        .diagnostics
        .iter()
        .any(|d| d.is_error()));
    let err = h
        .service
        .commit_xmbc_config_import(p2.preview_token.clone(), Some(vec![blocked_key.clone()]))
        .unwrap_err();
    assert_eq!(err.code, codes::CANDIDATE_BLOCKED);

    // 默认导入（selections=None）仅导入可导入项，阻塞项进入 skippedBindings
    let p2b = h.service.preview_xmbc_config_file(path.clone()).unwrap();
    let res = h
        .service
        .commit_xmbc_config_import(p2b.preview_token.clone(), None)
        .expect("commit importable only");
    assert_eq!(res.imported_binding_count, 1);
    assert_eq!(res.skipped_bindings.len(), 1);
    assert!(res.skipped_bindings[0].ends_with(":XLeft"));

    // DTD 与不支持版本给出明确 ApiError
    let (_d1, dtd_path) = write_temp_xml(
        "dtd.xml",
        r#"<?xml version="1.0"?><!DOCTYPE root [<!ENTITY xxe SYSTEM "file:///c:/windows/win.ini">]><root><version major="2" minor="20" revision="5" build="0"/></root>"#,
    );
    let err = h.service.preview_xmbc_config_file(dtd_path).unwrap_err();
    assert_eq!(err.code, codes::XMBC_CONFIG_XML_INVALID);
    assert!(err.message.contains("DTD"));

    let (_d2, v3_path) = write_temp_xml(
        "v3.xml",
        r#"<root><version major="3" minor="0" revision="0" build="0"/><Layers Number="1"/><Default/></root>"#,
    );
    let err = h.service.preview_xmbc_config_file(v3_path).unwrap_err();
    assert_eq!(err.code, codes::XMBC_CONFIG_VERSION_UNSUPPORTED);
    assert!(err.message.contains("3.0.0"));

    let err = h
        .service
        .preview_xmbc_config_file("Z:\\definitely-missing\\XMBCSettings.xml".to_string())
        .unwrap_err();
    assert_eq!(err.code, codes::XMBC_CONFIG_XML_INVALID);
}
