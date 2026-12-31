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
        external_launcher: None,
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
    // 不支持条目：Tilt/Wheel 12 + 原生动作码 action=74 非 Tilt/Wheel 4 = 16；
    // 27 条空 `<mts keys="" action="0"/>` 占位已过滤（单独汇总诊断，不再作为噪音条目）。
    assert_eq!(preview.summary.unsupported, 16);
    assert_eq!(
        preview
            .unsupported
            .iter()
            .filter(|u| u.category == "mts")
            .count(),
        0
    );
    assert!(preview
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_EMPTY_MTS_IGNORED" && d.message.contains("27")));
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
    assert!(
        !xleft.default_selected,
        "active=false 的绑定默认不勾选（需用户手动勾选）"
    );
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
    assert!(!xright.default_selected);

    let layer1 = &preview.profiles[2];
    assert_eq!(layer1.source_layer, 1);
    assert_eq!(layer1.source_application.as_deref(), Some("yuanshen.exe"));
    assert_eq!(layer1.bindings.len(), 1);
    assert_eq!(layer1.bindings[0].button, "XLeft_Layer1");
    assert_eq!(layer1.bindings[0].macro_name, "火神 (2)");
    assert_eq!(layer1.bindings[0].trigger, Some(PhysicalMouseButton::X1));
    assert!(layer1.bindings[0].block_original);
    assert!(layer1.importable);
    assert!(!layer1.bindings[0].default_selected);

    // 应用白名单之外的全部属性系统化进入兼容报告（不再只报 5 个固定键）
    let unmapped_report = preview
        .diagnostics
        .iter()
        .find(|d| d.code == "XMBC_SETTING_UNMAPPED")
        .expect("XMBC_SETTING_UNMAPPED diagnostic");
    for setting in [
        "MatchType",
        "WindowArea",
        "Script",
        "EnableScript",
        "RegExMatching",
        "SwapButtons",
        "InvertScrolling",
        "ScrollLines",
        "AxisLocking",
        "DisableLayerModifier",
        "WindowMask",
    ] {
        assert!(
            unmapped_report.message.contains(setting),
            "缺少 {setting} 的兼容报告：{}",
            unmapped_report.message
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
    // 真实样本 3 条非空 keys 均为 active="false"：默认（selections=None）不勾选任何绑定，明确拒绝并提示
    let err = h
        .service
        .commit_xmbc_config_import(preview.preview_token.clone(), None)
        .unwrap_err();
    assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
    assert!(
        err.message.contains("active=\"false\"") && err.message.contains("默认不勾选"),
        "err={}",
        err.message
    );
    // 用户手动勾选全部 3 条禁用绑定后导入成功（失败提交已消费旧 token，需重新预览）
    let preview_for_commit = h.service.preview_xmbc_config_file(fixture_path()).unwrap();
    let all_keys: Vec<String> = preview_for_commit
        .profiles
        .iter()
        .flat_map(|p| p.bindings.iter())
        .map(|b| b.key.clone())
        .collect();
    assert_eq!(all_keys.len(), 3);
    let token = preview_for_commit.preview_token.clone();
    let result = h
        .service
        .commit_xmbc_config_import(token.clone(), Some(all_keys))
        .expect("commit manually selected bindings");
    // 显式勾选 3 条绑定：导入 2 个有内容的方案（空占位默认方案仅默认导入时保留）
    assert_eq!(result.imported_profile_ids.len(), 2);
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

// ===== 阶段 2 验收修复（P1/P2）：10 MiB 独立上限、active=false 默认不勾选、fixture SHA 记录 =====

#[test]
fn xmbc_config_uses_independent_10mib_limit_not_2mib_source_limit() {
    let h = start_harness();
    // 构造 > 2 MiB 但 <= 10 MiB 的合法 XMBC 配置（用注释填充），必须能正常预览（不被误报编码错误）。
    let padding = "x".repeat(2 * 1024 * 1024 + 1024 * 1024);
    let xml_2_5mib = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- {padding} -->\n<root>\n<version major=\"2\" minor=\"20\" revision=\"5\" build=\"0\" />\n<Layers Number=\"1\" />\n<Default />\n<Applications><Application Name=\"big.exe\" Description=\"大文件\" Enabled=\"true\"><XLeft action=\"28\" keys=\"{{LMB}}\" active=\"true\" blockmouse=\"true\" desc=\"大文件点击\" /></Application></Applications>\n</root>"
    );
    assert!(xml_2_5mib.len() > 2 * 1024 * 1024 && xml_2_5mib.len() < 10 * 1024 * 1024);
    let (_d1, path) = write_temp_xml("big_2_5mib.xml", &xml_2_5mib);
    let preview = h
        .service
        .preview_xmbc_config_file(path)
        .expect("2~10 MiB 配置应正常预览，不得被 2 MiB 源码上限误拒");
    assert_eq!(preview.summary.bindings, 1);
    assert_eq!(preview.profiles[1].bindings[0].macro_name, "大文件点击");

    // 超过 10 MiB：提前拒绝并给出明确的 10 MiB 上限错误。
    let huge = "x".repeat(10 * 1024 * 1024 + 1024);
    let (_d2, huge_path) = write_temp_xml("huge_10mib_plus.xml", &huge);
    let err = h.service.preview_xmbc_config_file(huge_path).unwrap_err();
    assert_eq!(err.code, codes::XMBC_CONFIG_TOO_LARGE);
    assert!(err.message.contains("10 MiB"), "err={}", err.message);
}

#[test]
fn disabled_bindings_are_not_selected_by_default_but_can_be_manually_imported() {
    let h = start_harness();
    let xml = r#"<root>
      <version major="2" minor="20" revision="5" build="0" />
      <Layers Number="1" />
      <Default />
      <Applications>
        <Application Name="mix.exe" Description="混合应用" Enabled="true">
          <XLeft action="28" keys="{LMB}" active="true" blockmouse="true" desc="启用项" />
          <XRight action="28" keys="{RMB}" active="false" blockmouse="false" desc="禁用项" />
        </Application>
      </Applications>
    </root>"#;
    let (_dir, path) = write_temp_xml("mixed_active.xml", xml);
    let preview = h.service.preview_xmbc_config_file(path.clone()).unwrap();
    let app = preview
        .profiles
        .iter()
        .find(|p| p.source_application.is_some())
        .unwrap();
    let enabled_b = app.bindings.iter().find(|b| b.button == "XLeft").unwrap();
    let disabled_b = app.bindings.iter().find(|b| b.button == "XRight").unwrap();
    assert!(enabled_b.importable && enabled_b.default_selected);
    assert!(disabled_b.importable);
    assert!(disabled_b.disabled_in_xmbc);
    assert!(!disabled_b.default_selected, "active=false 绑定默认不勾选");
    assert!(disabled_b
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_BUTTON_DISABLED" && d.severity == Severity::Info));

    // 默认导入（selections=None）只导入启用项，禁用项进入 skippedBindings
    let result = h
        .service
        .commit_xmbc_config_import(preview.preview_token.clone(), None)
        .expect("commit defaults");
    assert_eq!(result.imported_binding_count, 1);
    assert_eq!(result.skipped_bindings.len(), 1);
    assert!(result.skipped_bindings[0].ends_with(":XRight"));

    // 用户手动勾选禁用项可正常导入
    let preview2 = h.service.preview_xmbc_config_file(path).unwrap();
    let disabled_key = preview2
        .profiles
        .iter()
        .flat_map(|p| p.bindings.iter())
        .find(|b| b.button == "XRight")
        .unwrap()
        .key
        .clone();
    let result2 = h
        .service
        .commit_xmbc_config_import(preview2.preview_token.clone(), Some(vec![disabled_key]))
        .expect("manually import disabled binding");
    assert_eq!(result2.imported_binding_count, 1);
    let macro_id = result2.imported_macro_ids[0].clone();
    let detail = h.service.get_macro(macro_id).unwrap();
    assert!(detail.name.contains("禁用项"));
}

#[test]
fn xmbc_sample_fixture_sha256_is_recorded_and_matches() {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(fixture_path()).expect("read fixture");
    let digest = Sha256::digest(&bytes);
    let sha: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    assert_eq!(
        sha, "74510FF65AC546A7415C1F4583C626311430040AB5A998ED190DFAF89CB22BD3",
        "真实 XMBC 样本 fixture SHA-256 必须与文档记录一致"
    );
    assert_eq!(bytes.len(), 87655);
}

// ===== V1.2 验收修复（P1）：XMBC 配置导入不得绕过外部程序启动授权 =====

fn write_temp_exe_local(dir: &std::path::Path, name: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, b"MZ").expect("write temp exe");
    // CI runner 的 %TEMP% 含 8.3 短路径（RUNNER~1），统一 canonicalize 为长路径以通过 canonical 一致性校验。
    let canonical = std::fs::canonicalize(&p).expect("canonicalize temp exe");
    let canonical_text = canonical.to_string_lossy().into_owned();
    canonical_text
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
}

fn xmbc_xml_with_run(entries: &[(&str, &str)]) -> String {
    // entries: (按钮标签, RUN 标签路径)
    let mut buttons = String::new();
    for (tag, path) in entries {
        buttons.push_str(&format!(
            r#"<{tag} action="28" keys="{{RUN:{path}}}" keyaction="2" keyrepeat="0" active="true" blockmouse="true" desc="外部启动" />"#
        ));
    }
    format!(
        r#"<root>
          <version major="2" minor="20" revision="5" build="0" />
          <Layers Number="1" />
          <Default />
          <Applications>
            <Application Name="runapp.exe" Description="外部启动演示" Enabled="true">
              {buttons}
            </Application>
          </Applications>
        </root>"#
    )
}

#[test]
fn xmbc_run_warning_visible_in_preview_unauthorized_commit_rolls_back_then_succeeds_after_authorization(
) {
    let h = start_harness();
    let exe = write_temp_exe_local(h._dir.path(), "Run Tool.exe");
    let xml = xmbc_xml_with_run(&[("XLeft", &exe)]);
    let (_xml_dir, xml_path) = write_temp_xml("run_single.xml", &xml);

    let preview = h
        .service
        .preview_xmbc_config_file(xml_path.clone())
        .unwrap();
    assert_eq!(preview.summary.bindings, 1);
    assert_eq!(preview.summary.macros, 1);
    assert_eq!(
        preview.summary.blocked, 0,
        "Warning 不得把绑定标记为不可导入"
    );
    let binding = &preview.profiles[1].bindings[0];
    assert!(
        binding.importable,
        "含合法 RUN 路径的绑定应可导入（提交时授权检查）"
    );
    assert!(
        binding
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_RUN_REQUIRES_AUTHORIZATION"
                && d.severity == Severity::Warning
                && d.message.contains(&exe)),
        "预览绑定诊断必须包含 XMBC_RUN_REQUIRES_AUTHORIZATION 且列出路径：{:?}",
        binding.diagnostics
    );
    assert!(!binding.diagnostics.iter().any(|d| d.is_error()));

    let profiles_before = h.service.list_profiles().unwrap().profiles.len();
    let macros_before = h.service.list_macros().unwrap().len();
    let config_before =
        std::fs::read(h._dir.path().join("config.json")).expect("config.json before");

    // 未授权直接提交：必须整笔拒绝且不新增任何方案/宏/绑定、不改配置文件
    let err = h
        .service
        .commit_xmbc_config_import(preview.preview_token.clone(), None)
        .unwrap_err();
    assert_eq!(
        err.code,
        codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED,
        "err={err:?}"
    );
    assert!(
        err.message.contains(&exe) && err.message.contains("总开关"),
        "错误消息需指出具体路径与总开关：{}",
        err.message
    );
    let profiles_after = h.service.list_profiles().unwrap().profiles.len();
    let macros_after = h.service.list_macros().unwrap().len();
    assert_eq!(profiles_after, profiles_before, "未授权提交不得新增方案");
    assert_eq!(macros_after, macros_before, "未授权提交不得新增宏");
    assert_eq!(
        std::fs::read(h._dir.path().join("config.json")).expect("config.json after"),
        config_before,
        "未授权提交不得改写配置文件"
    );
    assert!(h.service.list_running_tasks().unwrap().is_empty());

    // 仅授权路径但未开总开关：仍应拒绝（两步缺一不可）
    h.service.authorize_external_launch(exe.clone()).unwrap();
    let preview2 = h
        .service
        .preview_xmbc_config_file(xml_path.clone())
        .unwrap();
    let err2 = h
        .service
        .commit_xmbc_config_import(preview2.preview_token.clone(), None)
        .unwrap_err();
    assert_eq!(err2.code, codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED);
    assert_eq!(
        h.service.list_macros().unwrap().len(),
        macros_before,
        "总开关关闭时不得入库"
    );

    // 开启总开关后重新预览并提交：成功入库，且不真正启动任何程序（external_launcher: None 使用禁用默认）
    h.service.set_external_launch_enabled(true).unwrap();
    let preview3 = h
        .service
        .preview_xmbc_config_file(xml_path.clone())
        .unwrap();
    let res = h
        .service
        .commit_xmbc_config_import(preview3.preview_token.clone(), None)
        .expect("authorized commit succeeds");
    // 默认导入（selections=None）还会保留 1 个空的 <Default> 占位方案 + 1 个含 RUN 绑定的应用方案
    assert_eq!(res.imported_profile_ids.len(), 2);
    assert_eq!(res.imported_macro_ids.len(), 1);
    assert_eq!(res.imported_binding_count, 1);
    assert_eq!(
        h.service.list_profiles().unwrap().profiles.len(),
        profiles_before + 2
    );
    assert_eq!(h.service.list_macros().unwrap().len(), macros_before + 1);
    let detail = h
        .service
        .get_macro(res.imported_macro_ids[0].clone())
        .unwrap();
    assert_eq!(detail.origin.adapter_id, "xmbc.config");
    assert_eq!(
        core_types::external_launch::collect_launch_app_paths(&detail.program),
        vec![exe.clone()]
    );
    // 导入绝不自动运行宏（不启动外部程序/不产生输入动作）
    assert!(h.sink.all_actions().is_empty());
    assert!(h.service.list_running_tasks().unwrap().is_empty());
}

#[test]
fn xmbc_multi_binding_one_unauthorized_rejects_whole_commit_atomically() {
    let h = start_harness();
    let authorized_exe = write_temp_exe_local(h._dir.path(), "Allowed Tool.exe");
    let other_exe = write_temp_exe_local(h._dir.path(), "Other Tool.exe");
    let xml = xmbc_xml_with_run(&[("XLeft", &authorized_exe), ("XRight", &other_exe)]);
    let (_xml_dir, xml_path) = write_temp_xml("run_multi.xml", &xml);

    // 只授权并开启第一个路径
    h.service
        .authorize_external_launch(authorized_exe.clone())
        .unwrap();
    h.service.set_external_launch_enabled(true).unwrap();

    let preview = h
        .service
        .preview_xmbc_config_file(xml_path.clone())
        .unwrap();
    assert_eq!(preview.summary.bindings, 2);
    assert_eq!(preview.summary.blocked, 0);
    for b in &preview.profiles[1].bindings {
        assert!(b
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_RUN_REQUIRES_AUTHORIZATION"));
    }
    let profiles_before = h.service.list_profiles().unwrap().profiles.len();
    let macros_before = h.service.list_macros().unwrap().len();
    let config_before =
        std::fs::read(h._dir.path().join("config.json")).expect("config.json before");

    let all_keys: Vec<String> = preview
        .profiles
        .iter()
        .flat_map(|p| p.bindings.iter().map(|b| b.key.clone()))
        .collect();
    assert_eq!(all_keys.len(), 2);

    // 其中一个绑定含未授权路径：整笔拒绝，一个都不入库
    let err = h
        .service
        .commit_xmbc_config_import(preview.preview_token.clone(), Some(all_keys))
        .unwrap_err();
    assert_eq!(err.code, codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED);
    assert!(err.message.contains(&other_exe), "err={}", err.message);
    assert!(
        !err.message.contains(&authorized_exe),
        "已授权路径不应列为未授权"
    );
    assert_eq!(
        h.service.list_profiles().unwrap().profiles.len(),
        profiles_before,
        "多绑定部分未授权时不得新增方案"
    );
    assert_eq!(
        h.service.list_macros().unwrap().len(),
        macros_before,
        "多绑定部分未授权时不得新增宏"
    );
    assert_eq!(
        std::fs::read(h._dir.path().join("config.json")).expect("config.json after"),
        config_before,
        "整笔回滚不得改写配置"
    );
}
