//! V1.2 外部程序启动（`launch_app` / XMBC `{RUN*}`）集成测试。
//!
//! 全部注入 `MockLauncher`：自动测试绝不真实启动任何外部进程，只验证授权模型、
//! 配置包剥离授权、保存防护与运行时 fail-closed 路径。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_service::{AppService, AppServiceOptions, NoopEventSink, NoopShellHooks};
use core_types::error_codes as codes;
use core_types::ipc::ALL_COMMAND_NAMES;
use core_types::{
    ApiError, AppSettings, Binding, HookEvent, ImportResolutionDto, InputAction, LaunchStyle,
    ParseOptions, PhysicalMouseButton, PlaybackMode, SaveCandidateItem, SaveCandidateRequest,
    SourceInput, TriggerSpec,
};
use engine::test_support::MockInputSink;
use win_platform::launcher::ExternalLauncher;

#[derive(Default)]
struct MockLauncher {
    calls: Mutex<Vec<(String, LaunchStyle)>>,
}

impl MockLauncher {
    fn calls(&self) -> Vec<(String, LaunchStyle)> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl ExternalLauncher for MockLauncher {
    fn launch(&self, path: &str, style: LaunchStyle) -> Result<(), ApiError> {
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((path.to_string(), style));
        Ok(())
    }
}

struct Harness {
    service: Arc<AppService>,
    sink: MockInputSink,
    launcher: Arc<MockLauncher>,
    dir: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.service.shutdown();
    }
}

fn harness_with_file(config_json: Option<&str>) -> Harness {
    let sink = MockInputSink::new();
    let launcher = Arc::new(MockLauncher::default());
    let dir = tempfile::tempdir().expect("tempdir");
    if let Some(text) = config_json {
        std::fs::write(dir.path().join("config.json"), text).expect("write config.json");
    }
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
        external_launcher: Some(launcher.clone()),
    })
    .expect("start app-service");
    Harness {
        service,
        sink,
        launcher,
        dir,
    }
}

fn new_harness() -> Harness {
    harness_with_file(None)
}

fn wait_until<F: Fn() -> bool>(label: &str, timeout_ms: u64, cond: F) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(timeout_ms) {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cond(), "等待超时：{label}（{timeout_ms} ms 内未满足）");
}

fn source_input(text: &str) -> SourceInput {
    SourceInput {
        text: text.to_string(),
        file_name: None,
        declared_source_app: None,
        declared_source_version: None,
    }
}

fn make_temp_exe(dir: &std::path::Path, name: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, b"MZ").expect("write temp exe");
    // 展开 %TEMP% 中可能的 8.3 短路径名（如 RUNNER~1），与 resolve_existing_exe_path 的 canonicalize 校验一致。
    let canonical = std::fs::canonicalize(&p).expect("canonicalize temp exe");
    let canonical_text = canonical.to_string_lossy().into_owned();
    canonical_text
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
}

fn save_text(service: &AppService, text: &str, name: &str) -> Result<String, ApiError> {
    service
        .save_macro_candidate(SaveCandidateRequest {
            input: source_input(text),
            adapter_id: source_xmbc::ADAPTER_ID.to_string(),
            options: ParseOptions::default(),
            item: SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: Some(name.to_string()),
            },
        })
        .map(|d| d.id)
}

fn log_has(service: &AppService, code: &str) -> bool {
    service
        .get_recent_logs(500)
        .unwrap_or_default()
        .iter()
        .any(|l| l.code.as_deref() == Some(code))
}

#[test]
fn contract_lists_60_commands_including_external_launch() {
    assert_eq!(ALL_COMMAND_NAMES.len(), 60);
    for name in [
        "prepare_external_launch_authorization",
        "authorize_external_launch",
        "revoke_external_launch",
        "set_external_launch_enabled",
    ] {
        assert!(ALL_COMMAND_NAMES.contains(&name), "missing {name}");
    }
}

#[test]
fn default_settings_disable_external_launch_and_authorization_commands_persist() {
    let h = new_harness();
    let s = &h.service;
    let settings = s.get_settings().unwrap();
    assert!(!settings.external_launch_enabled);
    assert!(settings.external_launch_allowed_paths.is_empty());

    let exe = make_temp_exe(h.dir.path(), "Allowed App.exe");
    // prepare 不落盘
    let preview = s
        .prepare_external_launch_authorization(exe.clone())
        .unwrap();
    assert_eq!(preview.normalized_path, exe);
    assert_eq!(preview.file_name, "Allowed App.exe");
    assert!(preview.warning.contains("高风险"));
    let after_preview = s.get_settings().unwrap();
    assert!(after_preview.external_launch_allowed_paths.is_empty());

    // 非法/不存在路径拒绝
    for bad in [
        "notepad.exe".to_string(),
        r"C:\Definitely-Missing-MacroBridge\app.exe".to_string(),
        h.dir.path().display().to_string(),
    ] {
        let err = s.prepare_external_launch_authorization(bad).unwrap_err();
        assert_eq!(err.code, codes::EXTERNAL_LAUNCH_INVALID_PATH);
        assert_eq!(
            s.authorize_external_launch("notepad.exe".into())
                .unwrap_err()
                .code,
            codes::EXTERNAL_LAUNCH_INVALID_PATH
        );
    }

    // 授权只加入列表，不自动开启总开关
    let updated = s.authorize_external_launch(exe.clone()).unwrap();
    assert!(!updated.external_launch_enabled);
    assert_eq!(updated.external_launch_allowed_paths, vec![exe.clone()]);
    // 重复授权（大小写不敏感）不产生重复项
    let upper = exe.to_uppercase();
    let updated = s.authorize_external_launch(upper).unwrap();
    assert_eq!(updated.external_launch_allowed_paths.len(), 1);

    // 开关独立持久化
    let enabled = s.set_external_launch_enabled(true).unwrap();
    assert!(enabled.external_launch_enabled);
    let disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(h.dir.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(disk["settings"]["externalLaunchEnabled"], true);
    assert_eq!(
        disk["settings"]["externalLaunchAllowedPaths"][0],
        serde_json::Value::String(exe.clone())
    );

    // 撤销（大小写不敏感）后列表为空
    let revoked = s.revoke_external_launch(exe.to_lowercase()).unwrap();
    assert!(revoked.external_launch_allowed_paths.is_empty());
    assert!(revoked.external_launch_enabled);
    // 撤销不存在的路径是幂等无操作
    let again = s.revoke_external_launch(exe.clone()).unwrap();
    assert!(again.external_launch_allowed_paths.is_empty());
}

#[test]
fn update_settings_cannot_bypass_authorization_commands() {
    let h = new_harness();
    let s = &h.service;
    let mut patch: AppSettings = s.get_settings().unwrap();
    patch.external_launch_enabled = true;
    let err = s.update_settings(patch.clone()).unwrap_err();
    assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);

    let mut patch2: AppSettings = s.get_settings().unwrap();
    patch2.external_launch_allowed_paths = vec![r"C:\Tools\App.exe".to_string()];
    let err2 = s.update_settings(patch2).unwrap_err();
    assert_eq!(err2.code, codes::CONFIG_SCHEMA_INVALID);
    // 未改授权字段的普通设置仍可保存
    let mut ok_patch: AppSettings = s.get_settings().unwrap();
    ok_patch.click_hold_ms = 25;
    assert_eq!(s.update_settings(ok_patch).unwrap().click_hold_ms, 25);
}

#[test]
fn read_only_config_rejects_external_launch_authorization_commands() {
    let fixture = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/config/future-schema.json"
    ))
    .unwrap();
    let h = harness_with_file(Some(&fixture));
    let s = &h.service;
    assert!(s.is_read_only());
    let exe = make_temp_exe(h.dir.path(), "ReadOnly.exe");
    assert_eq!(
        s.authorize_external_launch(exe.clone()).unwrap_err().code,
        codes::CONFIG_READ_ONLY
    );
    assert_eq!(
        s.set_external_launch_enabled(true).unwrap_err().code,
        codes::CONFIG_READ_ONLY
    );
    assert_eq!(
        s.revoke_external_launch(exe).unwrap_err().code,
        codes::CONFIG_READ_ONLY
    );
}

#[test]
fn save_apply_and_recompile_reject_unauthorized_launch_app() {
    let h = new_harness();
    let s = &h.service;
    let exe = make_temp_exe(h.dir.path(), "Runner.exe");
    let tag = format!("{{RUN:{exe}}}{{WAITMS:5}}A");

    // 默认关闭：保存被拒绝且不落任何宏
    let err = save_text(s, &tag, "启动").unwrap_err();
    assert_eq!(err.code, codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED);
    assert!(s.list_macros().unwrap().is_empty());

    // 仅授权路径但总开关关闭：仍拒绝
    s.authorize_external_launch(exe.clone()).unwrap();
    let err = save_text(s, &tag, "启动").unwrap_err();
    assert_eq!(err.code, codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED);
    assert!(s.list_macros().unwrap().is_empty());

    // 开启总开关后保存成功
    s.set_external_launch_enabled(true).unwrap();
    let macro_id = save_text(s, &tag, "启动").unwrap();

    // apply_macro_ir_draft：含未授权 launch_app 草稿被拒绝
    let settings = s.get_settings().unwrap();
    let exe2 = make_temp_exe(h.dir.path(), "Other.exe");
    let bad_draft = serde_json::json!({
        "irVersion": 1,
        "root": { "type": "sequence", "steps": [
            { "type": "launch_app", "path": exe2, "style": "normal" }
        ]}
    });
    let err = s
        .apply_macro_ir_draft(macro_id.clone(), bad_draft)
        .unwrap_err();
    assert_eq!(err.code, codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED);
    // 合法草稿（已授权路径）通过
    let ok_draft = serde_json::json!({
        "irVersion": 1,
        "root": { "type": "sequence", "steps": [
            { "type": "launch_app", "path": exe, "style": "hidden" }
        ]}
    });
    let detail = s.apply_macro_ir_draft(macro_id.clone(), ok_draft).unwrap();
    assert_eq!(detail.revision, 2);
    assert!(settings.external_launch_enabled);

    // 另一条未授权路径的 XMBC 文本重编译同样被拒绝
    let err = s
        .recompile_macro_from_xmbc(macro_id.clone(), format!("{{RUNHID:{exe2}}}"))
        .unwrap_err();
    assert_eq!(err.code, codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED);
    // 撤销授权后，重编译已授权路径也被拒绝
    s.revoke_external_launch(exe.clone()).unwrap();
    let err = s
        .recompile_macro_from_xmbc(macro_id, format!("{{RUNHID:{exe}}}"))
        .unwrap_err();
    assert_eq!(err.code, codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED);
}

#[test]
fn runtime_launch_is_fail_closed_and_authorized_path_calls_launcher_once() {
    let h = new_harness();
    let s = &h.service;
    let exe = make_temp_exe(h.dir.path(), "Run Me.exe");
    let text = format!("{{RUNHID:{exe}}}{{WAITMS:5}}A");
    s.authorize_external_launch(exe.clone()).unwrap();
    s.set_external_launch_enabled(true).unwrap();
    let mid = save_text(s, &text, "启动一次").unwrap();
    let pid = s.list_profiles().unwrap().active_profile_id;
    let mut b = Binding::new(
        "bind-launch".to_string(),
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::OnPress,
    );
    b.macro_id = Some(mid);
    b.block_original = true;
    s.upsert_binding(pid, b).unwrap();
    s.set_master_enabled(true).unwrap();

    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        1_000,
    ));
    wait_until(
        "授权后启动器被调用一次且后续 A 键继续执行",
        2_000,
        || {
            h.launcher.calls().len() == 1
                && h.sink.all_actions().contains(&InputAction::KeyDown {
                    key: core_types::KeyRef::named("A"),
                })
        },
    );
    assert_eq!(h.launcher.calls()[0], (exe.clone(), LaunchStyle::Hidden));
    wait_until("写入 EXTERNAL_LAUNCH_ALLOWED 日志", 1_000, || {
        log_has(s, codes::EXTERNAL_LAUNCH_ALLOWED)
    });

    // 释放触发键
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        2_000,
    ));
    // 关闭总开关（不删除宏/绑定）：再次触发必须拒绝，启动器不再被调用
    s.set_external_launch_enabled(false).unwrap();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        3_000,
    ));
    wait_until(
        "关闭总开关后写入 EXTERNAL_LAUNCH_DENIED 日志",
        1_500,
        || log_has(s, codes::EXTERNAL_LAUNCH_DENIED),
    );
    assert_eq!(h.launcher.calls().len(), 1);

    // 重新开启但撤销授权：再次触发仍拒绝
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        4_000,
    ));
    s.set_external_launch_enabled(true).unwrap();
    s.revoke_external_launch(exe).unwrap();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        5_000,
    ));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(h.launcher.calls().len(), 1);

    // 重新授权但文件被删除：运行时文件校验失败 fail-closed
    let exe2 = make_temp_exe(h.dir.path(), "WillVanish.exe");
    let mid2 = {
        s.authorize_external_launch(exe2.clone()).unwrap();
        save_text(s, &format!("{{RUN:{exe2}}}"), "文件消失").unwrap()
    };
    let pid2 = s.list_profiles().unwrap().active_profile_id;
    // 删除文件（模拟授权后被删除/替换）
    std::fs::remove_file(exe2.replace('\\', "/")).unwrap();
    let mut b2 = Binding::new(
        "bind-launch-missing".to_string(),
        TriggerSpec::mouse(PhysicalMouseButton::X2),
        PlaybackMode::OnPress,
    );
    b2.macro_id = Some(mid2);
    b2.block_original = true;
    s.upsert_binding(pid2, b2).unwrap();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        6_000,
    ));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(h.launcher.calls().len(), 1);
}

#[test]
fn bundle_export_omits_authorization_and_import_resets_it() {
    let h = new_harness();
    let s = &h.service;
    let exe = make_temp_exe(h.dir.path(), "BundleRunner.exe");
    s.authorize_external_launch(exe.clone()).unwrap();
    s.set_external_launch_enabled(true).unwrap();
    let _mid = save_text(s, &format!("{{RUN:{exe}}}{{WAITMS:5}}A"), "受控启动").unwrap();

    let bundle_path = h.dir.path().join("bundle.json");
    s.export_config_bundle(bundle_path.to_string_lossy().to_string())
        .unwrap();
    let raw = std::fs::read_to_string(&bundle_path).unwrap();
    assert!(!raw.contains("externalLaunchEnabled"));
    assert!(!raw.contains("externalLaunchAllowedPaths"));
    assert!(!raw.contains("external_launch"));
    // 导出不影响本机当前授权
    let current = s.get_settings().unwrap();
    assert!(current.external_launch_enabled);
    assert_eq!(current.external_launch_allowed_paths, vec![exe.clone()]);

    // 预览诊断明确说明导入将重置授权
    let preview = s
        .preview_import_bundle(bundle_path.to_string_lossy().to_string())
        .unwrap();
    assert!(preview
        .diagnostics
        .iter()
        .any(|d| d.code == "BUNDLE_EXTERNAL_LAUNCH_RESET"));

    // 提交导入后强制重置 authorization（绝不继承）
    s.commit_import_bundle(preview.preview_token, ImportResolutionDto::default())
        .unwrap();
    let after = s.get_settings().unwrap();
    assert!(!after.external_launch_enabled);
    assert!(after.external_launch_allowed_paths.is_empty());

    // 导入后的未授权宏无法再次保存（导出再导入的宏本身保留 launch_app，但授权已清空）
    let imported = s
        .list_macros()
        .unwrap()
        .into_iter()
        .find(|m| m.name.contains("受控启动"))
        .expect("imported macro exists");
    let detail = s.get_macro(imported.id).unwrap();
    assert_eq!(detail.program.launch_app_paths(), vec![exe.as_str()]);
}
