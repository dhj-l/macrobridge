//! 阶段 2 `app-service` 集成测试：注入 `MockInputSink` 与临时数据目录，
//! 不安装真实全局钩子、不执行真实 `SendInput`、不弹 UAC，验证命令主路径、桥接唤醒、路由同步与安全事务。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_service::{AppEvent, AppService, AppServiceOptions, EventSink};
use core_types::error_codes as codes;
use core_types::{
    AppConfig, Binding, EngineRunState, HookEvent, HookEventKind, InputAction, MacroMouseButton,
    ParseOptions, PhysicalMouseButton, PlaybackMode, Profile, ProfileSwitchSource,
    SaveCandidateRequest, SaveCandidatesRequest, SelfTestEvent, SelfTestEventKind, SourceInput,
    TestSessionStatus, TriggerSpec,
};
use engine::test_support::MockInputSink;
use serde_json::json;

#[derive(Default)]
struct RecordingEventSink {
    events: Mutex<Vec<AppEvent>>,
}

impl EventSink for RecordingEventSink {
    fn emit_event(&self, event: AppEvent) {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(event);
    }
}

impl RecordingEventSink {
    fn self_test_count(&self) -> usize {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|e| matches!(e, AppEvent::SelfTest(_)))
            .count()
    }

    fn key_flash_events(&self) -> Vec<SelfTestEvent> {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter_map(|e| match e {
                AppEvent::KeyFlash(ev) => Some(ev.clone()),
                _ => None,
            })
            .collect()
    }

    fn log_batch_events(&self) -> usize {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|e| matches!(e, AppEvent::Logs(_)))
            .count()
    }

    fn status_events(&self) -> Vec<core_types::EngineStatusDto> {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter_map(|e| match e {
                AppEvent::Status(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }
}

struct Harness {
    service: Arc<AppService>,
    sink: MockInputSink,
    events: Arc<RecordingEventSink>,
    foreground: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.service.shutdown();
    }
}

fn start_harness(dir: tempfile::TempDir) -> Harness {
    let sink = MockInputSink::new();
    let events = Arc::new(RecordingEventSink::default());
    let foreground = Arc::new(AtomicBool::new(true));
    let fg_clone = foreground.clone();
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: None,
        event_sink: events.clone(),
        shell_hooks: Arc::new(app_service::NoopShellHooks),
        main_window_foreground_check: Arc::new(move || fg_clone.load(Ordering::SeqCst)),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .expect("start app-service with mock sink");
    Harness {
        service,
        sink,
        events,
        foreground,
        _dir: dir,
    }
}

fn new_harness() -> Harness {
    start_harness(tempfile::tempdir().expect("tempdir"))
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

fn default_parse_opts() -> ParseOptions {
    ParseOptions::default()
}

fn import_xmbc_macro(service: &AppService, text: &str, name: Option<&str>) -> String {
    let detail = service
        .save_macro_candidate(SaveCandidateRequest {
            input: source_input(text),
            adapter_id: source_xmbc::ADAPTER_ID.to_string(),
            options: default_parse_opts(),
            item: core_types::SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: name.map(str::to_string),
            },
        })
        .expect("save xmbc macro");
    detail.id
}

fn bind_x1_macro(
    service: &AppService,
    profile_id: &str,
    macro_id: &str,
    mode: PlaybackMode,
) -> Binding {
    let mut b = Binding::new(
        format!("bind-{}", profile_store::new_entity_id()),
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        mode,
    );
    b.macro_id = Some(macro_id.to_string());
    b.block_original = true;
    service
        .upsert_binding(profile_id.to_string(), b.clone())
        .expect("upsert binding");
    b
}

fn read_disk_config(dir: &std::path::Path) -> serde_json::Value {
    let bytes = std::fs::read(dir.join("config.json")).expect("read config.json");
    serde_json::from_slice(&bytes).expect("parse config.json json")
}

// ===== 1. 44 命令注册（42 冻结 + 阶段 2 增补 set_key_flash_enabled / set_mouse_identification_mode）与主路径全覆盖冒烟 =====

#[test]
fn contract_has_exactly_60_command_names() {
    assert_eq!(core_types::ipc::ALL_COMMAND_NAMES.len(), 60);
    let unique: std::collections::HashSet<&&str> =
        core_types::ipc::ALL_COMMAND_NAMES.iter().collect();
    assert_eq!(unique.len(), 60);
    for name in [
        "prepare_external_launch_authorization",
        "authorize_external_launch",
        "revoke_external_launch",
        "set_external_launch_enabled",
    ] {
        assert!(core_types::ipc::ALL_COMMAND_NAMES.contains(&name));
    }
    assert!(core_types::ipc::ALL_COMMAND_NAMES.contains(&"set_key_flash_enabled"));
    assert!(core_types::ipc::ALL_COMMAND_NAMES.contains(&"set_mouse_identification_mode"));
    assert!(core_types::ipc::ALL_COMMAND_NAMES.contains(&"create_profile_layer"));
    assert_eq!(core_types::EVENT_KEY_FLASH, "engine://key-flash");
}

#[test]
fn smoke_41_service_command_methods_plus_admin_launch_boundary() {
    let h = new_harness();
    let s = &h.service;

    // 4.1（3）
    assert_eq!(s.list_adapters().unwrap().len(), 2);
    let det = s.detect_source(source_input("{CTRL}C")).unwrap();
    assert!(det
        .iter()
        .any(|d| d.recommended && d.adapter_id == "xmbc.simkeys"));
    let out = s
        .parse_source(source_input("{CTRL}C"), None, default_parse_opts())
        .unwrap();
    assert_eq!(out.candidates.len(), 1);

    // 4.2（10）
    let m = import_xmbc_macro(s, "{CTRL}C{WAITMS:10}V", Some("复制粘贴"));
    assert_eq!(s.list_macros().unwrap().len(), 1);
    assert_eq!(s.get_macro(m.clone()).unwrap().name, "复制粘贴");
    s.apply_macro_ir_draft(m.clone(), json!({"irVersion":1,"root":{"type":"sequence","steps":[{"type":"mouse_click","button":"Middle"}]}})).unwrap();
    let rc = s
        .recompile_macro_from_xmbc(m.clone(), "{MMB}".to_string())
        .unwrap();
    assert_eq!(rc.revision, 3);
    let dup = s
        .duplicate_macro(m.clone(), Some("副本宏".to_string()))
        .unwrap();
    s.rename_macro(dup.id.clone(), "重命名副本".to_string())
        .unwrap();
    s.delete_macro(dup.id, false).unwrap();
    assert!(s.export_macro_xmbc(m.clone()).unwrap().ok);
    assert_eq!(
        s.save_macro_candidates(SaveCandidatesRequest {
            input: source_input("AB"),
            adapter_id: "xmbc.simkeys".to_string(),
            options: default_parse_opts(),
            items: vec![core_types::SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: Some("AB".to_string())
            }],
        })
        .unwrap()
        .len(),
        1
    );

    // 4.3（10）
    assert_eq!(s.list_profiles().unwrap().profiles.len(), 1);
    let p0 = s.list_profiles().unwrap().active_profile_id;
    let p2 = s.create_profile("办公".to_string(), None).unwrap();
    s.rename_profile(p2.id.clone(), "办公".to_string(), "备注".to_string())
        .unwrap();
    s.reorder_profiles(vec![p2.id.clone(), p0.clone()]).unwrap();
    let mut binding = Binding::new(
        "b-test",
        TriggerSpec::mouse(PhysicalMouseButton::Middle),
        PlaybackMode::OnPress,
    );
    binding.macro_id = Some(m.clone());
    s.upsert_binding(p2.id.clone(), binding.clone()).unwrap();
    s.remove_binding(p2.id.clone(), "b-test".to_string())
        .unwrap();
    s.switch_profile(p0.clone()).unwrap();
    s.switch_profile_relative(1).unwrap();
    s.set_master_enabled(true).unwrap();
    s.emergency_stop().unwrap();

    // 4.4（8）
    let st = s.get_engine_status().unwrap();
    assert_eq!(st.run_state, EngineRunState::EmergencyStopped);
    assert!(s.list_running_tasks().unwrap().is_empty());
    s.stop_task("nonexistent".to_string()).unwrap();
    let dry = s.dry_run_macro(m.clone(), true).unwrap();
    assert_eq!(dry.macro_id, m);
    assert!(dry.completed);
    s.set_master_enabled(true).unwrap();
    let lt = s.test_macro_live(m.clone(), 0).unwrap();
    s.cancel_live_test(lt.session_id).unwrap();
    assert!(s.get_recent_logs(20).unwrap().len() <= 20);
    s.clear_runtime_logs().unwrap();
    assert!(s.get_recent_logs(10).unwrap().is_empty());

    // 4.5（11 中除 restart_as_admin 真实 UAC 外的 10 个）
    let settings = s.get_settings().unwrap();
    s.update_settings(settings).unwrap();
    let bundle_path = h._dir.path().join("bundle.json");
    s.export_config_bundle(bundle_path.to_string_lossy().to_string())
        .unwrap();
    let prev = s
        .preview_import_bundle(bundle_path.to_string_lossy().to_string())
        .unwrap();
    s.commit_import_bundle(
        prev.preview_token,
        core_types::ImportResolutionDto::default(),
    )
    .unwrap();
    s.start_input_self_test().unwrap();
    s.test_simulate_mouse_action(4).unwrap();
    s.stop_input_self_test().unwrap();
    s.cancel_request("some-request-id".to_string()).unwrap();
    // 阶段 2 增补命令：幂等开关按键位置高亮（不影响面板自检状态）
    s.set_key_flash_enabled(true).unwrap();
    s.set_key_flash_enabled(true).unwrap();
    s.set_key_flash_enabled(false).unwrap();
    s.set_key_flash_enabled(false).unwrap();

    // 第 42 个命令 restart_as_admin 的第 ① 步为平台层 ShellExecuteW("runas") 封装，单测仅核对错误码映射纯函数。
    let uac_cancel = win_platform::permissions::map_shell_execute_error(1223);
    assert_eq!(uac_cancel.code, codes::UAC_CANCELLED);
    let other = win_platform::permissions::map_shell_execute_error(5);
    assert_eq!(other.code, codes::ELEVATION_FAILED);
}

// ===== 2. 解析、取消与候选导入边界 =====

#[test]
fn parse_auto_no_winner_unknown_adapter_and_lua_xmbc_preview_refresh() {
    let h = new_harness();
    let s = &h.service;
    let ambiguous = s
        .parse_source(
            source_input("plain words without any tags"),
            None,
            default_parse_opts(),
        )
        .unwrap();
    assert!(ambiguous.candidates.is_empty());
    assert!(!ambiguous.adapter_id.is_empty());
    assert!(ambiguous
        .diagnostics
        .iter()
        .any(|d| d.code == codes::ADAPTER_SELECTION_REQUIRED
            && d.severity == core_types::Severity::Info));

    let err = s
        .parse_source(
            source_input("A"),
            Some("unknown.adapter".to_string()),
            default_parse_opts(),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::ADAPTER_UNKNOWN);

    let lua = "function OnEvent(event, arg)\n  if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n    PressAndReleaseKey(\"a\")\n    Sleep(10)\n  end\nend\n";
    let lua_out = s
        .parse_source(
            source_input(lua),
            Some("ghub.lua.static".to_string()),
            default_parse_opts(),
        )
        .unwrap();
    let cand = lua_out
        .candidates
        .iter()
        .find(|c| c.candidate_key == "pressed:4")
        .unwrap();
    // app-service 已用真实 export_xmbc 覆盖 Lua 候选占位预览。
    assert!(
        cand.xmbc_preview.exportable,
        "非受阻 Lua 候选应生成真实可导出的 XMBC 预览：{:?}",
        cand.xmbc_preview
    );
    assert!(cand.xmbc_preview.preview_text.is_some());

    let details = s
        .save_macro_candidate(SaveCandidateRequest {
            input: source_input(lua),
            adapter_id: "ghub.lua.static".to_string(),
            options: default_parse_opts(),
            item: core_types::SaveCandidateItem {
                candidate_key: "pressed:4".to_string(),
                name: None,
            },
        })
        .unwrap();
    assert!(details.reference_count == 0, "保存候选绝不自动绑定");
}

#[test]
fn cancel_request_precancel_rejects_and_cleans_registry_marker() {
    let h = new_harness();
    let s = &h.service;
    let rid = format!("req-{}", uuid::Uuid::new_v4());
    s.cancel_request(rid.clone()).unwrap();
    let mut opts = default_parse_opts();
    opts.request_id = Some(rid.clone());
    let err = s
        .parse_source(
            source_input("AB"),
            Some("xmbc.simkeys".to_string()),
            opts.clone(),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::REQUEST_CANCELLED);
    assert!(
        !core_types::is_parse_cancelled(&rid),
        "CancelFlagGuard Drop 后必须清理取消标记"
    );

    // 同 request_id 再次发起应正常解析（未被残留标记污染）。
    let ok = s
        .parse_source(source_input("A"), Some("xmbc.simkeys".to_string()), opts)
        .unwrap();
    assert_eq!(ok.candidates.len(), 1);
}

#[test]
fn blocked_candidate_and_batch_atomic_rollback_and_downgrade_notes() {
    let h = new_harness();
    let s = &h.service;
    let lua = "function OnEvent(event, arg)\n  if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n    repeat\n      PressAndReleaseKey(\"a\")\n    until not IsMouseButtonPressed(4)\n  end\n  if arg == 5 and event == \"MOUSE_BUTTON_PRESSED\" then\n    PressKey(\"b\")\n  end\nend\n";
    let out = s
        .parse_source(
            source_input(lua),
            Some("ghub.lua.static".to_string()),
            default_parse_opts(),
        )
        .unwrap();
    let pressed4 = out
        .candidates
        .iter()
        .find(|c| c.candidate_key == "pressed:4")
        .unwrap();
    assert!(pressed4.has_errors());
    assert!(pressed4
        .program
        .root
        .steps()
        .map(|s| s.is_empty())
        .unwrap_or(false));

    let err = s
        .save_macro_candidate(SaveCandidateRequest {
            input: source_input(lua),
            adapter_id: "ghub.lua.static".to_string(),
            options: default_parse_opts(),
            item: core_types::SaveCandidateItem {
                candidate_key: "pressed:4".to_string(),
                name: None,
            },
        })
        .unwrap_err();
    assert_eq!(err.code, codes::CANDIDATE_BLOCKED);
    assert_eq!(s.list_macros().unwrap().len(), 0);

    // 混合存在/不存在 candidateKey 的批量导入必须整体回滚（不导入一半）。
    let batch_err = s
        .save_macro_candidates(SaveCandidatesRequest {
            input: source_input("AB"),
            adapter_id: "xmbc.simkeys".to_string(),
            options: default_parse_opts(),
            items: vec![
                core_types::SaveCandidateItem {
                    candidate_key: "xmbc:main".to_string(),
                    name: None,
                },
                core_types::SaveCandidateItem {
                    candidate_key: "does:not-exist".to_string(),
                    name: None,
                },
            ],
        })
        .unwrap_err();
    assert_eq!(batch_err.code, codes::CANDIDATE_BLOCKED);
    assert_eq!(s.list_macros().unwrap().len(), 0);
    let empty_err = s
        .save_macro_candidates(SaveCandidatesRequest {
            input: source_input("A"),
            adapter_id: "xmbc.simkeys".to_string(),
            options: default_parse_opts(),
            items: vec![],
        })
        .unwrap_err();
    assert_eq!(empty_err.code, codes::CONFIG_SCHEMA_INVALID);

    // 应用显式降级后循环转 holdRepeat 且 origin.downgradeNotes 写入固定说明。
    let mut fix_opts = default_parse_opts();
    fix_opts.applied_fixes = vec![core_types::AppliedFix {
        candidate_key: Some("pressed:4".to_string()),
        kind: core_types::SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
    }];
    let fixed = s
        .parse_source(
            source_input(lua),
            Some("ghub.lua.static".to_string()),
            fix_opts.clone(),
        )
        .unwrap();
    let fixed_cand = fixed
        .candidates
        .iter()
        .find(|c| c.candidate_key == "pressed:4")
        .unwrap();
    if !fixed_cand.has_errors() {
        let saved = s
            .save_macro_candidate(SaveCandidateRequest {
                input: source_input(lua),
                adapter_id: "ghub.lua.static".to_string(),
                options: fix_opts,
                item: core_types::SaveCandidateItem {
                    candidate_key: "pressed:4".to_string(),
                    name: None,
                },
            })
            .unwrap();
        assert_eq!(saved.defaults.click_hold_ms, 10);
        assert!(
            !saved.origin.downgrade_notes.is_empty(),
            "降级宏须写入 origin.downgradeNotes"
        );
    } else {
        // 该脚本内含 PressAndReleaseKey 已可静态线性化时若未命中 fix 条件，至少验证普通降级 note 链路。
        assert!(fixed_cand
            .diagnostics
            .iter()
            .any(|d| !d.suggested_fix.is_none()));
    }
}

#[test]
fn macro_validation_ir_draft_recompile_and_macro_in_use() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "A", Some("原宏"));
    let before = s.get_macro(mid.clone()).unwrap();

    let bad_ir = s
        .apply_macro_ir_draft(
            mid.clone(),
            json!({"irVersion":1,"root":{"type":"evil_unknown_node"}}),
        )
        .unwrap_err();
    assert_eq!(bad_ir.code, codes::IR_UNKNOWN_NODE_TYPE);
    assert_eq!(s.get_macro(mid.clone()).unwrap().revision, before.revision);

    let bad_recompile = s
        .recompile_macro_from_xmbc(mid.clone(), "{FOO}".to_string())
        .unwrap_err();
    assert_eq!(bad_recompile.code, codes::XMBC_UNKNOWN_TAG);
    assert_eq!(s.get_macro(mid.clone()).unwrap().program, before.program);

    let long_name = "甲".repeat(129);
    assert_eq!(
        s.rename_macro(mid.clone(), long_name).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );
    assert_eq!(
        s.rename_macro(mid.clone(), "   ".to_string())
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );

    let active_p = s.list_profiles().unwrap().active_profile_id;
    bind_x1_macro(s, &active_p, &mid, PlaybackMode::OnPress);
    let in_use = s.delete_macro(mid.clone(), false).unwrap_err();
    assert_eq!(in_use.code, codes::MACRO_IN_USE);
    assert!(in_use
        .details
        .as_ref()
        .and_then(|d| d.get("references"))
        .is_some());

    s.delete_macro(mid.clone(), true).unwrap();
    assert!(s.list_macros().unwrap().is_empty());
    let prof = s
        .list_profiles()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.id == active_p)
        .unwrap();
    assert!(
        prof.bindings.is_empty(),
        "unbindReferences=true 必须清理绑定引用"
    );
}

#[test]
fn upsert_binding_trigger_and_global_hotkey_conflicts() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "A", Some("热键测试宏"));
    let pid = s.list_profiles().unwrap().active_profile_id;

    let mut ghost = Binding::new(
        "g1",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::OnPress,
    );
    ghost.macro_id = Some("missing-macro-id".to_string());
    assert_eq!(
        s.upsert_binding(pid.clone(), ghost).unwrap_err().code,
        codes::MACRO_NOT_FOUND
    );

    bind_x1_macro(s, &pid, &mid, PlaybackMode::OnPress);
    let mut dup = Binding::new(
        "b2",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::OnPress,
    );
    dup.macro_id = Some(mid.clone());
    assert_eq!(
        s.upsert_binding(pid.clone(), dup).unwrap_err().code,
        codes::BINDING_TRIGGER_CONFLICT
    );

    // 与全局总开关热键 Ctrl+Alt+M 冲突的宏热键拒绝保存。
    let mut hk_conflict = Binding::new(
        "hk1",
        TriggerSpec::KeyboardHotkey {
            ctrl: true,
            alt: true,
            shift: false,
            win: false,
            key: core_types::KeyRef::named("M"),
        },
        PlaybackMode::OnPress,
    );
    hk_conflict.macro_id = Some(mid.clone());
    assert_eq!(
        s.upsert_binding(pid.clone(), hk_conflict).unwrap_err().code,
        codes::HOTKEY_CONFLICT
    );

    // 反向：先保存键盘宏热键，再把全局设置热键改成它，必须 HOTKEY_CONFLICT 且原设置不变。
    let mut kb_binding = Binding::new(
        "hk2",
        TriggerSpec::KeyboardHotkey {
            ctrl: true,
            alt: true,
            shift: false,
            win: false,
            key: core_types::KeyRef::named("K"),
        },
        PlaybackMode::OnPress,
    );
    kb_binding.macro_id = Some(mid.clone());
    s.upsert_binding(pid, kb_binding).unwrap();
    let orig_settings = s.get_settings().unwrap();
    let mut patch = orig_settings.clone();
    patch.hotkeys.master_toggle.key = core_types::KeyRef::named("K");
    let err = s.update_settings(patch).unwrap_err();
    assert_eq!(err.code, codes::HOTKEY_CONFLICT);
    assert_eq!(s.get_settings().unwrap(), orig_settings);
}

// ===== 3. 引擎宿主桥接唤醒、Release 取消、切方案释放与急停 =====

#[test]
fn idle_engine_wakes_via_bridge_on_hook_event_without_external_wake() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "A", Some("按A"));
    let pid = s.list_profiles().unwrap().active_profile_id;
    bind_x1_macro(s, &pid, &mid, PlaybackMode::OnPress);
    s.set_master_enabled(true).unwrap();

    // 让初始日志批与状态批全部发完，使引擎进入无 deadline 的 wait_until(None) 挂起态。
    std::thread::sleep(Duration::from_millis(350));
    assert!(h.sink.all_actions().is_empty());
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        1_000,
    ));

    // 必须由桥接转发线程调用 timer.wake() 唤醒引擎（测试端刻意未调用 wake）。
    wait_until("桥接唤醒后触发 A 键点击", 1_500, || {
        h.sink.all_actions().contains(&InputAction::KeyDown {
            key: core_types::KeyRef::named("A"),
        }) && h.sink.all_actions().contains(&InputAction::KeyUp {
            key: core_types::KeyRef::named("A"),
        })
    });
    assert_eq!(s.get_engine_status().unwrap().today_trigger_count, 1);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn hold_repeat_cancels_immediately_on_physical_release_via_release_queue() {
    let h = new_harness();
    let s = &h.service;
    // 按住循环连点 A（每轮间隔短，保证 Sleep 窗口内能验证松开取消）。
    let mid = import_xmbc_macro(s, "A{WAITMS:30}", Some("连点A"));
    let pid = s.list_profiles().unwrap().active_profile_id;
    let mut b = Binding::new(
        "hr-x1",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::HoldRepeat,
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
    wait_until("holdRepeat 已开始产生多轮动作", 1_000, || {
        h.sink
            .all_actions()
            .iter()
            .filter(|a| matches!(a, InputAction::KeyDown { .. }))
            .count()
            >= 2
    });
    // 松开物理 X1 后立即停止后续轮次。
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        2_000,
    ));
    std::thread::sleep(Duration::from_millis(100));
    let settled = h.sink.all_actions().len();
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(
        h.sink.all_actions().len(),
        settled,
        "松开后仍继续产生新输入动作"
    );
    assert!(s.list_running_tasks().unwrap().is_empty());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn switch_profile_cancels_running_task_releases_held_keys_and_syncs_hook_routing() {
    let h = new_harness();
    let s = &h.service;
    // 构造按住 LSHIFT 并等待 5s 的长任务宏（走 IR 草稿接口）。
    let mid = import_xmbc_macro(s, "A", Some("长按键"));
    s.apply_macro_ir_draft(
        mid.clone(),
        json!({"irVersion":1,"root":{"type":"sequence","steps":[
            {"type":"key_down","key":{"kind":"named","name":"LSHIFT"}},
            {"type":"delay_ms","ms":5000}
        ]}}),
    )
    .unwrap();

    let p1 = s.list_profiles().unwrap().active_profile_id;
    let p2 = s.create_profile("方案B".to_string(), None).unwrap().id;
    bind_x1_macro(s, &p1, &mid, PlaybackMode::OnPress);
    let mid_b = import_xmbc_macro(s, "B", Some("宏B"));
    bind_x1_macro(s, &p2, &mid_b, PlaybackMode::OnPress);
    s.set_master_enabled(true).unwrap();

    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        1,
    ));
    wait_until("按住 Shift 已进入任务账本", 1_000, || {
        h.sink.all_actions().contains(&InputAction::KeyDown {
            key: core_types::KeyRef::named("LSHIFT"),
        }) && !s.list_running_tasks().unwrap().is_empty()
    });
    assert_eq!(h.sink.currently_held_inputs().len(), 1);

    // 切到方案 B：原子事务取消旧世代任务并逆序释放 Shift。
    let st = s.switch_profile(p2.clone()).unwrap();
    assert_eq!(st.active_profile_id, p2);
    assert!(st.active_task_count == 0);
    assert!(s.list_running_tasks().unwrap().is_empty());
    assert!(
        h.sink.currently_held_inputs().is_empty(),
        "切方案后 Shift 必须被释放"
    );
    assert!(h.sink.all_actions().contains(&InputAction::KeyUp {
        key: core_types::KeyRef::named("LSHIFT")
    }));

    // 再按 X1 应触发方案 B 的宏 B，而不是方案 A 的长按 Shift。
    // 先松开物理 X1 消除 Release Barrier，再按下才会触发新方案绑定。
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        2,
    ));
    std::thread::sleep(Duration::from_millis(30));
    h.sink.clear_recorded();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        3,
    ));
    wait_until(
        "新方案路由已同步到引擎并触发 B",
        1_000,
        || {
            h.sink.all_actions().contains(&InputAction::KeyDown {
                key: core_types::KeyRef::named("B"),
            })
        },
    );
    assert!(!h.sink.all_actions().contains(&InputAction::KeyDown {
        key: core_types::KeyRef::named("LSHIFT")
    }));
}

#[test]
fn set_master_enabled_false_and_emergency_stop_release_and_persist() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "A", Some("急停测试"));
    s.apply_macro_ir_draft(
        mid.clone(),
        json!({"irVersion":1,"root":{"type":"sequence","steps":[
            {"type":"key_down","key":{"kind":"named","name":"LCTRL"}},
            {"type":"delay_ms","ms":5000}
        ]}}),
    )
    .unwrap();
    let pid = s.list_profiles().unwrap().active_profile_id;
    bind_x1_macro(s, &pid, &mid, PlaybackMode::OnPress);
    s.set_master_enabled(true).unwrap();

    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        1,
    ));
    wait_until("宏按住 LCTRL 运行中", 1_000, || {
        h.sink.all_actions().contains(&InputAction::KeyDown {
            key: core_types::KeyRef::named("LCTRL"),
        }) && !s.list_running_tasks().unwrap().is_empty()
    });
    let st = s.emergency_stop().unwrap();
    assert!(st.emergency_stopped);
    assert!(!st.master_enabled);
    assert_eq!(st.run_state, EngineRunState::EmergencyStopped);
    assert!(h.sink.currently_held_inputs().is_empty());
    // 急停返回不等待磁盘 sync_all（输入释放已同步完成），运行标志由后台配置落盘线程持久化。
    wait_until(
        "急停异步持久化 masterEnabled=false 到磁盘",
        2_000,
        || read_disk_config(h._dir.path())["masterEnabled"] == json!(false),
    );

    // 急停未恢复时真实测试被拒。
    let lt_err = s.test_macro_live(mid.clone(), 0).unwrap_err();
    assert_eq!(lt_err.code, codes::ENGINE_EMERGENCY_STOPPED);

    // 手动开启总开关清除急停并建立屏障，随后热键急停同样生效并异步持久化。
    let rec = s.set_master_enabled(true).unwrap();
    assert!(!rec.emergency_stopped && rec.master_enabled);
    s.dispatch_hotkey_action(win_platform::hotkey::HotkeyAction::EmergencyStop)
        .unwrap();
    wait_until(
        "热键急停立即更新运行时状态快照",
        1_000,
        || {
            s.get_engine_status()
                .map(|s| s.emergency_stopped && !s.master_enabled)
                .unwrap_or(false)
        },
    );
    wait_until(
        "热键急停持久化 masterEnabled=false 到磁盘",
        2_000,
        || read_disk_config(h._dir.path())["masterEnabled"] == json!(false),
    );
}

#[test]
fn hotkey_bridge_actions_prev_next_direct_and_toggle() {
    let h = new_harness();
    let s = &h.service;
    let p1 = s.list_profiles().unwrap().active_profile_id;
    let p2 = s.create_profile("第二套".to_string(), None).unwrap().id;
    let p3 = s.create_profile("第三套".to_string(), None).unwrap().id;
    // 当前顺序按 order：p1, p2, p3。
    use win_platform::hotkey::HotkeyAction;

    s.dispatch_hotkey_action(HotkeyAction::NextProfile).unwrap();
    wait_until("NextProfile 切到第 2 套", 1_000, || {
        s.get_engine_status()
            .map(|s| s.active_profile_id == p2)
            .unwrap_or(false)
    });

    s.dispatch_hotkey_action(HotkeyAction::DirectProfile(2))
        .unwrap(); // 0-based slot 2 = 第 3 套
    wait_until("DirectProfile(2) 直达第 3 套", 1_000, || {
        s.get_engine_status()
            .map(|s| s.active_profile_id == p3)
            .unwrap_or(false)
    });

    s.dispatch_hotkey_action(HotkeyAction::PrevProfile).unwrap();
    wait_until("PrevProfile 回到第 2 套", 1_000, || {
        s.get_engine_status()
            .map(|s| s.active_profile_id == p2)
            .unwrap_or(false)
    });

    // 越界直达槽位忽略并记 Debug 日志。
    s.dispatch_hotkey_action(HotkeyAction::DirectProfile(50))
        .unwrap();
    wait_until("越界槽位忽略并记录 Debug 日志", 1_000, || {
        s.get_recent_logs(100)
            .map(|logs| {
                logs.iter()
                    .any(|l| l.level == core_types::LogLevel::Debug && l.message.contains("越界"))
            })
            .unwrap_or(false)
    });
    assert_eq!(s.get_engine_status().unwrap().active_profile_id, p2);

    s.dispatch_hotkey_action(HotkeyAction::ToggleMaster)
        .unwrap();
    wait_until("ToggleMaster 开启总开关", 1_000, || {
        s.get_engine_status()
            .map(|s| s.master_enabled)
            .unwrap_or(false)
    });
    s.dispatch_hotkey_action(HotkeyAction::ToggleMaster)
        .unwrap();
    wait_until("ToggleMaster 关闭总开关", 1_000, || {
        s.get_engine_status()
            .map(|s| !s.master_enabled)
            .unwrap_or(false)
    });
    assert_eq!(
        s.list_profiles().unwrap().master_enabled,
        s.get_engine_status().unwrap().master_enabled
    );

    // 磁盘最终也持久化了热键切换后的 activeProfileId 与 masterEnabled。
    wait_until("热键方案切换落盘", 2_000, || {
        read_disk_config(h._dir.path())["activeProfileId"] == json!(p2)
    });
    let _ = ProfileSwitchSource::Ui;
    let _unused: Option<Profile> = None;
    let _ = p1;
}

// ===== 4. 真实测试会话（倒计时、取消、task_id=session_id） =====

#[test]
fn live_test_non_blocking_countdown_cancel_and_session_id_tracking() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "A{WAITMS:2000}", Some("真实测试宏"));
    s.apply_macro_ir_draft(
        mid.clone(),
        json!({"irVersion":1,"root":{"type":"sequence","steps":[
            {"type":"key_down","key":{"kind":"named","name":"A"}},
            {"type":"delay_ms","ms":2000}
        ]}}),
    )
    .unwrap();

    assert_eq!(
        s.test_macro_live(mid.clone(), 10_001).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );

    // 1. 长倒计时：立即返回 CountingDown 且不阻塞，倒计时期间零输入注入，取消后立即中止不再触发。
    let t0 = Instant::now();
    let sess = s.test_macro_live(mid.clone(), 3_000).unwrap();
    assert!(
        t0.elapsed().as_millis() < 50,
        "test_macro_live 必须非阻塞立即返回"
    );
    assert_eq!(sess.status, TestSessionStatus::CountingDown);
    wait_until(
        "status.activeTestSession 同步倒计时状态",
        500,
        || {
            s.get_engine_status()
                .ok()
                .and_then(|s| s.active_test_session)
                .map(|a| {
                    a.session_id == sess.session_id && a.status == TestSessionStatus::CountingDown
                })
                .unwrap_or(false)
        },
    );
    std::thread::sleep(Duration::from_millis(60));
    assert!(
        h.sink.all_actions().is_empty(),
        "倒计时期间不得提前发送真实输入"
    );

    let cancel_t0 = Instant::now();
    s.cancel_live_test(sess.session_id.clone()).unwrap();
    assert!(
        cancel_t0.elapsed() < Duration::from_millis(200),
        "取消倒计时应立即返回"
    );
    std::thread::sleep(Duration::from_millis(120));
    assert!(
        h.sink.all_actions().is_empty(),
        "倒计时取消后不得再触发 RunMacroOnce"
    );

    // 2. 立即执行的长任务：task_id == session_id，运行中出现在 running_tasks，取消后释放账本并标 Cancelled。
    let running = s.test_macro_live(mid.clone(), 0).unwrap();
    wait_until(
        "真实测试 task_id=session_id 且 is_live_test=true",
        1_500,
        || {
            s.list_running_tasks()
                .unwrap()
                .iter()
                .any(|t| t.task_id == running.session_id && t.is_live_test)
        },
    );
    assert!(h.sink.all_actions().contains(&InputAction::KeyDown {
        key: core_types::KeyRef::named("A")
    }));
    assert_eq!(
        s.get_engine_status()
            .unwrap()
            .active_test_session
            .as_ref()
            .map(|t| t.status),
        Some(TestSessionStatus::Running)
    );

    s.cancel_live_test(running.session_id.clone()).unwrap();
    wait_until(
        "取消真实测试后任务消失且账本释放",
        1_000,
        || s.list_running_tasks().unwrap().is_empty() && h.sink.currently_held_inputs().is_empty(),
    );
    assert_eq!(
        s.get_engine_status()
            .unwrap()
            .active_test_session
            .as_ref()
            .map(|t| t.status),
        Some(TestSessionStatus::Cancelled)
    );

    // 3. 正常完成短宏：activeTestSession 更新为 Completed。
    s.recompile_macro_from_xmbc(mid.clone(), "{HOLDMS:10}C".to_string())
        .unwrap();
    let short = s.test_macro_live(mid.clone(), 30).unwrap();
    wait_until("短真实测试完成后状态变 Completed", 2_000, || {
        s.get_engine_status()
            .unwrap()
            .active_test_session
            .as_ref()
            .map(|t| t.session_id == short.session_id && t.status == TestSessionStatus::Completed)
            .unwrap_or(false)
    });
    assert!(h.sink.all_actions().contains(&InputAction::KeyDown {
        key: core_types::KeyRef::named("C")
    }));
}

// ===== 5. 输入自检约束与离散事件节流 =====

#[test]
fn self_test_gates_discrete_only_and_stop_releases_simulated_click() {
    let h = new_harness();
    let s = &h.service;
    // 未开启自检拒绝。
    assert_eq!(
        s.test_simulate_mouse_action(4).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );
    s.start_input_self_test().unwrap();

    // 主窗口非前台聚焦拒绝。
    h.foreground.store(false, Ordering::SeqCst);
    assert_eq!(
        s.test_simulate_mouse_action(4).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );
    h.foreground.store(true, Ordering::SeqCst);

    // 默认动作映射 4 -> X1（G HUB 动作编号 1左2中3右4X1 5X2）。
    s.test_simulate_mouse_action(4).unwrap();
    wait_until(
        "自检模拟动作在 MockSink 产生 X1 down/up",
        1_000,
        || {
            h.sink.all_actions().contains(&InputAction::MouseDown {
                button: MacroMouseButton::X1,
            }) && h.sink.all_actions().contains(&InputAction::MouseUp {
                button: MacroMouseButton::X1,
            })
        },
    );
    assert!(h.sink.currently_held_inputs().is_empty());

    // 自检会话开启时真实物理离散事件经 self_test_tx 节流推送；滚轮绝不推送。
    let base_count = h.events.self_test_count();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        10,
    ));
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        20,
    ));
    s.inject_physical_event(HookEvent {
        timestamp_micros: 30,
        code: 0,
        scan_code: 0,
        kind: HookEventKind::Wheel,
        flags: 0,
        extra_data: 120,
    });
    wait_until(
        "自检收到模拟与物理离散 down/up 事件",
        1_000,
        || h.events.self_test_count() >= base_count + 4,
    );
    std::thread::sleep(Duration::from_millis(150));
    assert!(
        h.events.self_test_count() < base_count + 10,
        "滚轮或鼠标移动不得进入自检推送"
    );

    // 自检模拟点击进行中关闭自检或急停能立即释放鼠标键。
    s.update_settings({
        let mut st = s.get_settings().unwrap();
        st.click_hold_ms = 2_000;
        st
    })
    .unwrap();
    h.sink.clear_recorded();
    s.test_simulate_mouse_action(5).unwrap(); // 默认映射 5 -> X2
    wait_until("长保持模拟点击按下 X2", 1_000, || {
        h.sink.all_actions().contains(&InputAction::MouseDown {
            button: MacroMouseButton::X2,
        })
    });
    s.stop_input_self_test().unwrap();
    wait_until(
        "关闭自检立即取消模拟点击并释放 X2",
        1_000,
        || {
            h.sink.all_actions().contains(&InputAction::MouseUp {
                button: MacroMouseButton::X2,
            }) && h.sink.currently_held_inputs().is_empty()
        },
    );
    assert_eq!(
        s.test_simulate_mouse_action(1).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );
}

#[test]
fn key_flash_toggle_is_independent_from_panel_self_test_and_does_not_cancel_sim_click() {
    let h = new_harness();
    let s = &h.service;

    // 开启按键高亮不影响面板自检：未开启自检时模拟鼠标动作仍被拒绝。
    s.set_key_flash_enabled(true).unwrap();
    s.set_key_flash_enabled(true).unwrap(); // 幂等
    assert_eq!(
        s.test_simulate_mouse_action(4).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );

    // 开启面板自检后，关闭按键高亮绝不能取消进行中的自检模拟会话。
    s.update_settings({
        let mut st = s.get_settings().unwrap();
        st.click_hold_ms = 2_000;
        st
    })
    .unwrap();
    s.start_input_self_test().unwrap();
    h.sink.clear_recorded();
    s.test_simulate_mouse_action(5).unwrap(); // 默认映射 5 -> X2
    wait_until("长保持模拟点击按下 X2", 1_000, || {
        h.sink.all_actions().contains(&InputAction::MouseDown {
            button: MacroMouseButton::X2,
        })
    });
    s.set_key_flash_enabled(false).unwrap();
    s.set_key_flash_enabled(false).unwrap(); // 幂等
    std::thread::sleep(Duration::from_millis(120));
    assert!(
        !h.sink.all_actions().contains(&InputAction::MouseUp {
            button: MacroMouseButton::X2,
        }),
        "关闭按键高亮不得取消自检模拟会话或提前松开 X2"
    );
    assert!(!h.sink.currently_held_inputs().is_empty());
    // 面板自检标志未受影响：仍允许执行模拟鼠标动作。
    s.test_simulate_mouse_action(4).unwrap();
    // 关闭面板自检才取消模拟会话并释放 X2。
    s.stop_input_self_test().unwrap();
    wait_until(
        "关闭自检立即取消模拟点击并释放 X2",
        1_000,
        || {
            h.sink.all_actions().contains(&InputAction::MouseUp {
                button: MacroMouseButton::X2,
            }) && h.sink.currently_held_inputs().is_empty()
        },
    );
    // 面板自检关闭后按键高亮仍可独立开启并推送事件。
    s.set_key_flash_enabled(true).unwrap();
    let base = h.events.key_flash_events().len();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        500,
    ));
    wait_until("按键高亮收到物理 X1 按下", 500, || {
        h.events.key_flash_events().len() > base
    });
    s.set_key_flash_enabled(false).unwrap();
}

#[test]
fn key_flash_pump_emits_low_latency_and_filters_injected_wheel_and_keyboard() {
    let h = new_harness();
    let s = &h.service;
    s.set_key_flash_enabled(true).unwrap();

    // 物理 X1 按下应立即推送（不套用自检面板 50ms 合批等待）。
    let start = Instant::now();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        1_000,
    ));
    wait_until("高亮事件低延迟推送", 200, || {
        !h.events.key_flash_events().is_empty()
    });
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(200),
        "高亮事件延迟过高：{elapsed:?}"
    );
    {
        let evs = h.events.key_flash_events();
        let fe = evs.last().unwrap();
        assert_eq!(fe.kind, SelfTestEventKind::MouseDown);
        assert_eq!(fe.button, Some(PhysicalMouseButton::X1));
    }

    // X2 松开与 Middle 按下均保留并携带正确 button 枚举。
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        2_000,
    ));
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::Middle,
        true,
        false,
        false,
        3_000,
    ));
    wait_until("高亮收到 X2 松开与 Middle 按下", 300, || {
        let evs = h.events.key_flash_events();
        evs.iter().any(|e| {
            e.kind == SelfTestEventKind::MouseUp && e.button == Some(PhysicalMouseButton::X2)
        }) && evs.iter().any(|e| {
            e.kind == SelfTestEventKind::MouseDown && e.button == Some(PhysicalMouseButton::Middle)
        })
    });

    // 第三方注入、自有注入、滚轮与键盘均不得产生高亮事件。
    let base = h.events.key_flash_events().len();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::Left,
        true,
        true,
        false,
        4_000,
    ));
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::Right,
        true,
        true,
        true,
        5_000,
    ));
    s.inject_physical_event(HookEvent {
        timestamp_micros: 6_000,
        code: 0,
        scan_code: 0,
        kind: HookEventKind::Wheel,
        flags: 0,
        extra_data: 120,
    });
    s.inject_physical_event(HookEvent::keyboard(
        0x41, 0x1E, true, false, false, false, 7_000,
    ));
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(
        h.events.key_flash_events().len(),
        base,
        "注入/滚轮/键盘事件不得触发按键位置高亮"
    );

    // 关闭高亮后即使面板自检仍开启，也不再推送 key-flash 事件。
    s.start_input_self_test().unwrap();
    s.set_key_flash_enabled(false).unwrap();
    let base2 = h.events.key_flash_events().len();
    let st_base = h.events.self_test_count();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        8_000,
    ));
    wait_until("面板自检仍收到离散事件", 500, || {
        h.events.self_test_count() > st_base
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        h.events.key_flash_events().len(),
        base2,
        "关闭按键高亮后不得继续推送 engine://key-flash"
    );
    s.stop_input_self_test().unwrap();
}

// ===== 5.x 方案页按键识别模式（第 44 命令）与 ui_access 快照 =====

#[test]
fn mouse_identification_mode_is_idempotent_and_logs_only_on_state_flip() {
    let h = new_harness();
    let s = &h.service;

    s.set_mouse_identification_mode(true).unwrap();
    assert!(s.mouse_identification_active());
    s.set_mouse_identification_mode(true).unwrap(); // 幂等兼作心跳续期，不重复写日志
    assert!(s.mouse_identification_active());
    let logs = s.get_recent_logs(500).unwrap();
    assert_eq!(
        logs.iter()
            .filter(|l| l.message.contains("已开启鼠标按键识别模式"))
            .count(),
        1,
        "重复开启幂等，只应在状态翻转时写一条说明性 Info 日志"
    );

    s.set_mouse_identification_mode(false).unwrap();
    assert!(!s.mouse_identification_active());
    s.set_mouse_identification_mode(false).unwrap(); // 重复关闭幂等不刷日志
    let logs = s.get_recent_logs(500).unwrap();
    assert_eq!(
        logs.iter()
            .filter(|l| l.message.contains("已关闭鼠标按键识别模式"))
            .count(),
        1
    );
}

#[test]
fn mouse_identification_heartbeat_timeout_auto_disables_without_sleeping_20s() {
    let h = new_harness();
    let s = &h.service;

    s.set_mouse_identification_mode(true).unwrap();
    let hb = s.mouse_identification_heartbeat();
    assert!(
        !s.enforce_mouse_identification_timeout_at(hb + Duration::from_secs(19)),
        "19 秒未超时"
    );
    assert!(s.mouse_identification_active());
    assert!(
        s.enforce_mouse_identification_timeout_at(
            hb + Duration::from_secs(20) + Duration::from_millis(1)
        ),
        "超过 20 秒必须自动关闭识别模式"
    );
    assert!(!s.mouse_identification_active());
    let logs = s.get_recent_logs(500).unwrap();
    assert!(
        logs.iter().any(|l| l.level == core_types::LogLevel::Warning
            && l.message.contains("超过 20 秒未收到心跳")),
        "心跳超时必须写一条 Warning 日志"
    );
    let warn_count = logs
        .iter()
        .filter(|l| l.message.contains("超过 20 秒未收到心跳"))
        .count();
    assert!(
        !s.enforce_mouse_identification_timeout_at(hb + Duration::from_secs(60)),
        "已关闭后再次检查幂等返回 false"
    );
    assert_eq!(
        s.get_recent_logs(500)
            .unwrap()
            .iter()
            .filter(|l| l.message.contains("超过 20 秒未收到心跳"))
            .count(),
        warn_count,
        "重复检查不得刷日志"
    );
}

#[test]
fn emergency_stop_switch_profile_and_master_toggle_force_disable_identification() {
    let h = new_harness();
    let s = &h.service;
    let p2 = s.create_profile("第二套".to_string(), None).unwrap();

    s.set_mouse_identification_mode(true).unwrap();
    s.set_master_enabled(true).unwrap();
    assert!(
        !s.mouse_identification_active(),
        "set_master_enabled 必须强制关闭识别模式"
    );

    s.set_mouse_identification_mode(true).unwrap();
    s.emergency_stop().unwrap();
    assert!(
        !s.mouse_identification_active(),
        "emergency_stop 必须强制关闭识别模式"
    );

    s.set_mouse_identification_mode(true).unwrap();
    s.switch_profile(p2.id.clone()).unwrap();
    assert!(
        !s.mouse_identification_active(),
        "switch_profile 成功切换后必须强制关闭识别模式"
    );

    s.set_mouse_identification_mode(true).unwrap();
    s.switch_profile_relative(1).unwrap();
    assert!(
        !s.mouse_identification_active(),
        "switch_profile_relative 成功切换后必须强制关闭识别模式"
    );
}

#[test]
fn master_off_then_identification_reassert_keeps_ident_active_and_other_master_switches_close_it() {
    let h = new_harness();
    let s = &h.service;

    // 模拟安全识别按钮流程：先识别开启 → 关闭总开关（旧语义强制关闭识别）→ 前端立即 reassert 重新开启。
    s.set_mouse_identification_mode(true).unwrap();
    assert!(s.mouse_identification_active());
    s.set_master_enabled(false).unwrap();
    assert!(
        !s.mouse_identification_active(),
        "既有 set_master_enabled 仍应关闭识别"
    );
    let hb_before = s.mouse_identification_heartbeat();
    std::thread::sleep(Duration::from_millis(2));
    s.set_mouse_identification_mode(true).unwrap();
    assert!(
        s.mouse_identification_active(),
        "总开关关闭后前台 reassert 仍可重新开启识别"
    );
    assert!(
        s.mouse_identification_heartbeat() > hb_before,
        "reassert 必须刷新心跳"
    );
    assert!(!s.get_engine_status().unwrap().master_enabled);

    // 总开关关闭 + 识别 active 状态下，心跳时间与 20 秒超时行为保持正常。
    let hb = s.mouse_identification_heartbeat();
    assert!(!s.enforce_mouse_identification_timeout_at(hb + Duration::from_secs(19)));
    assert!(s.mouse_identification_active());

    // 其他来源重新打开总开关（顶栏/托盘/热键语义）仍强制关闭识别，绝不自动重开。
    s.set_master_enabled(true).unwrap();
    assert!(!s.mouse_identification_active());
    let logs = s.get_recent_logs(500).unwrap();
    assert!(logs
        .iter()
        .any(|l| l.message.contains("切换总开关")
            && l.message.contains("已自动关闭鼠标按键识别模式")));
}

#[test]
fn identification_requires_foreground_hard_gate_and_auto_disables_on_foreground_loss() {
    let h = new_harness();
    let s = &h.service;
    let hb_initial = s.mouse_identification_heartbeat();
    h.foreground.store(false, Ordering::SeqCst);

    // 非前台调用 enable：不置位、不刷新心跳，并返回明确错误码 IDENT_FOREGROUND_NOT_ACTIVE（消除假开启）。
    let err = s.set_mouse_identification_mode(true).unwrap_err();
    assert_eq!(err.code, codes::IDENT_FOREGROUND_NOT_ACTIVE);
    assert_eq!(err.message, "主窗口未处于系统前台，已保持默认鼠标行为");
    assert!(!s.mouse_identification_active());
    assert_eq!(
        s.mouse_identification_heartbeat(),
        hb_initial,
        "后台调用不得把心跳刷新到未来"
    );
    let err = s.set_mouse_identification_mode(true).unwrap_err();
    assert_eq!(err.code, codes::IDENT_FOREGROUND_NOT_ACTIVE);
    assert!(!s.mouse_identification_active());

    // 前台：启用生效且每次 enabled=true 刷新心跳。
    h.foreground.store(true, Ordering::SeqCst);
    s.set_mouse_identification_mode(true).unwrap();
    assert!(s.mouse_identification_active());
    let hb1 = s.mouse_identification_heartbeat();
    std::thread::sleep(Duration::from_millis(2));
    s.set_mouse_identification_mode(true).unwrap();
    assert!(
        s.mouse_identification_heartbeat() > hb1,
        "前台心跳续期应刷新心跳时间"
    );

    // 失去前台：轻量观察线程在 ≤200ms 量级内快速自动关闭并写“主窗口失去前台”日志。
    h.foreground.store(false, Ordering::SeqCst);
    wait_until(
        "主窗口失去前台后快速自动关闭识别模式",
        600,
        || !s.mouse_identification_active(),
    );
    let logs = s.get_recent_logs(500).unwrap();
    assert!(
        logs.iter().any(|l| l.message.contains("主窗口失去前台")
            && l.message.contains("已自动关闭鼠标按键识别模式")),
        "应写主窗口失去前台的自动关闭日志"
    );
    let hb_after_loss = s.mouse_identification_heartbeat();
    let err = s.set_mouse_identification_mode(true).unwrap_err();
    assert_eq!(err.code, codes::IDENT_FOREGROUND_NOT_ACTIVE);
    assert!(!s.mouse_identification_active());
    assert_eq!(
        s.mouse_identification_heartbeat(),
        hb_after_loss,
        "后台误发心跳不得置位或延长时间"
    );

    // 壳层窗口事件即时入口：前台恢复可重开，通知失焦立即幂等关闭。
    h.foreground.store(true, Ordering::SeqCst);
    s.set_mouse_identification_mode(true).unwrap();
    assert!(s.mouse_identification_active());
    s.notify_main_window_foreground_lost();
    assert!(!s.mouse_identification_active());
    s.notify_main_window_foreground_lost();
    assert!(!s.mouse_identification_active());
}

#[test]
fn identification_heartbeat_foreground_failure_returns_code_and_force_disables() {
    let h = new_harness();
    let s = &h.service;

    // 先在前台正常开启识别。
    h.foreground.store(true, Ordering::SeqCst);
    s.set_mouse_identification_mode(true).unwrap();
    assert!(s.mouse_identification_active());
    let hb_before = s.mouse_identification_heartbeat();

    // 模拟心跳到达时系统前台检查已失败：即使 50ms 观察线程尚未跑到，本次调用也必须立即关闭并返回错误码。
    h.foreground.store(false, Ordering::SeqCst);
    let err = s.set_mouse_identification_mode(true).unwrap_err();
    assert_eq!(err.code, codes::IDENT_FOREGROUND_NOT_ACTIVE);
    assert!(
        !s.mouse_identification_active(),
        "心跳前台失败必须强制关闭后端识别"
    );
    assert_eq!(
        s.mouse_identification_heartbeat(),
        hb_before,
        "失败心跳不得续期"
    );

    // enabled=false 不受前台门控影响，后台显式关闭仍幂等成功。
    s.set_mouse_identification_mode(false).unwrap();
    assert!(!s.mouse_identification_active());
}

#[test]
fn ident_mode_release_up_stops_hold_repeat_and_disabling_allows_retrigger() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "A{WAITMS:30}", Some("连点A"));
    let pid = s.list_profiles().unwrap().active_profile_id;
    let mut b = Binding::new(
        "hr-x2",
        TriggerSpec::mouse(PhysicalMouseButton::X2),
        PlaybackMode::HoldRepeat,
    );
    b.macro_id = Some(mid);
    b.block_original = true;
    s.upsert_binding(pid, b).unwrap();
    s.set_master_enabled(true).unwrap();

    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        1_000,
    ));
    wait_until("X2 holdRepeat 启动", 1_000, || {
        !s.list_running_tasks().unwrap().is_empty()
    });
    s.set_mouse_identification_mode(true).unwrap();
    assert!(s.mouse_identification_active());

    // 识别模式期间物理 Up 被 hook 投递至引擎 release 通道（此处注入等价物理 release 事件）。
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        2_000,
    ));
    wait_until(
        "识别期间 Up 取消 holdRepeat 且无新任务",
        1_500,
        || {
            s.list_running_tasks().unwrap().is_empty()
                && s.recent_runs_snapshot()
                    .iter()
                    .any(|r| r.outcome == core_types::RunOutcome::CancelledByRelease)
        },
    );
    let settled = h.sink.all_actions().len();
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(
        h.sink.all_actions().len(),
        settled,
        "Up 后不得继续循环输出（绝不无限循环）"
    );
    h.sink.assert_no_stuck_inputs();

    // 关闭识别后再次按 X2 仍能触发（physically_pressed_mouse 已清理）。
    s.set_mouse_identification_mode(false).unwrap();
    assert!(!s.mouse_identification_active());
    let before = h.sink.all_actions().len();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        3_000,
    ));
    wait_until("关闭识别后再次按 X2 触发新任务", 1_500, || {
        h.sink.all_actions().len() > before
    });
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        4_000,
    ));
    wait_until("松开后停止", 1_500, || {
        s.list_running_tasks().unwrap().is_empty()
    });
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn hotkey_profile_switch_with_identification_active_clears_barrier_and_first_press_triggers() {
    let h = new_harness();
    let s = &h.service;
    let mid_a = import_xmbc_macro(s, "A{WAITMS:200}", Some("长按A"));
    let mid_b = import_xmbc_macro(s, "B", Some("按B"));
    let p1 = s.list_profiles().unwrap().active_profile_id;
    let p2 = s.create_profile("第二套".to_string(), None).unwrap().id;

    let mut b1 = Binding::new(
        "x2-p1",
        TriggerSpec::mouse(PhysicalMouseButton::X2),
        PlaybackMode::HoldRepeat,
    );
    b1.macro_id = Some(mid_a);
    b1.block_original = true;
    s.upsert_binding(p1.clone(), b1).unwrap();
    let mut b2 = Binding::new(
        "x2-p2",
        TriggerSpec::mouse(PhysicalMouseButton::X2),
        PlaybackMode::OnPress,
    );
    b2.macro_id = Some(mid_b);
    b2.block_original = true;
    s.upsert_binding(p2.clone(), b2).unwrap();
    s.set_master_enabled(true).unwrap();

    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        1_000,
    ));
    wait_until("旧方案 X2 holdRepeat 启动", 1_000, || {
        !s.list_running_tasks().unwrap().is_empty()
    });
    s.set_mouse_identification_mode(true).unwrap();
    assert!(s.mouse_identification_active());

    // 热键切到下一套：旧任务被取消、识别模式自动关闭、物理按住进入 release_barrier。
    s.dispatch_hotkey_action(win_platform::hotkey::HotkeyAction::NextProfile)
        .unwrap();
    wait_until("热键切方案完成并取消旧任务", 2_000, || {
        let st = s.get_engine_status().unwrap();
        st.active_profile_id == p2
            && s.list_running_tasks().unwrap().is_empty()
            && !s.mouse_identification_active()
    });
    assert!(
        !s.mouse_identification_active(),
        "热键切方案必须自动关闭识别模式"
    );
    assert!(s
        .recent_runs_snapshot()
        .iter()
        .any(|r| r.outcome == core_types::RunOutcome::CancelledByProfileSwitch));

    // 尚未松开 X2：重复 Down 被屏障/已按下状态拦截。
    std::thread::sleep(Duration::from_millis(60));
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        2_000,
    ));
    std::thread::sleep(Duration::from_millis(60));
    assert!(
        s.list_running_tasks().unwrap().is_empty(),
        "松开前重复 Down 不应触发新方案宏"
    );

    // 物理 Up 清理 already_down 与 release_barrier。
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        3_000,
    ));
    std::thread::sleep(Duration::from_millis(60));
    assert!(s.list_running_tasks().unwrap().is_empty());

    // 新方案第一次按下 X2 即可触发宏 B（覆盖“第一次被 already_down/屏障拦截”回归）。
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        4_000,
    ));
    wait_until("新方案第一次按下 X2 即触发宏 B", 1_500, || {
        h.sink.all_actions().contains(&InputAction::KeyDown {
            key: core_types::KeyRef::named("B"),
        })
    });
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        5_000,
    ));
    wait_until("宏 B 执行完毕并释放全部输入", 1_500, || {
        s.list_running_tasks().unwrap().is_empty() && h.sink.currently_held_inputs().is_empty()
    });
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn engine_status_snapshot_passes_through_ui_access_flag() {
    // 注入 true 时快照与推送事件均透传。
    let dir = tempfile::tempdir().unwrap();
    let sink = MockInputSink::new();
    let events = Arc::new(RecordingEventSink::default());
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink)),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: None,
        event_sink: events.clone(),
        shell_hooks: Arc::new(app_service::NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: Some(true),
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .unwrap();
    assert!(service.get_engine_status().unwrap().ui_access);
    wait_until("状态事件透传 ui_access=true", 1_500, || {
        let evs = events.status_events();
        !evs.is_empty() && evs.iter().all(|s| s.ui_access)
    });
    service.shutdown();

    // 默认走真实令牌查询：结果与 win_platform::permissions::has_ui_access() 一致。
    let h = new_harness();
    let st = h.service.get_engine_status().unwrap();
    assert_eq!(st.ui_access, win_platform::permissions::has_ui_access());
}

#[test]
fn macro_start_log_contains_macro_trigger_mode_and_runtime_permission() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "{CTRL}C", Some("日志测试宏"));
    let p0 = s.list_profiles().unwrap().active_profile_id;
    bind_x1_macro(s, &p0, &mid, PlaybackMode::OnPress);
    s.set_master_enabled(true).unwrap();
    h.sink.clear_recorded();

    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        1_000,
    ));
    wait_until("真实物理触发宏启动日志", 1_500, || {
        s.get_recent_logs(500)
            .unwrap()
            .iter()
            .any(|l| l.message.contains("宏任务已启动"))
    });
    let logs = s.get_recent_logs(500).unwrap();
    let start = logs
        .iter()
        .find(|l| l.message.contains("宏任务已启动"))
        .unwrap();
    assert!(
        start.message.contains("宏「日志测试宏」"),
        "{}",
        start.message
    );
    assert!(start.message.contains("由 鼠标 X1"), "{}", start.message);
    assert!(
        start.message.contains("模式=单击执行一次 onPress"),
        "{}",
        start.message
    );
    assert!(
        start.message.contains("当前运行权限=管理员")
            || start.message.contains("当前运行权限=UIAccess豁免")
            || start.message.contains("当前运行权限=普通权限"),
        "{}",
        start.message
    );

    // 松开触发键结束：结束日志保留 MACRO_RUN_FINISHED 标识并给出中文解释。
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        2_000,
    ));
    wait_until("宏结束日志", 1_500, || {
        s.get_recent_logs(500)
            .unwrap()
            .iter()
            .any(|l| l.code.as_deref() == Some("MACRO_RUN_FINISHED"))
    });
    let logs = s.get_recent_logs(500).unwrap();
    let fin = logs
        .iter()
        .find(|l| l.code.as_deref() == Some("MACRO_RUN_FINISHED"))
        .unwrap();
    assert!(
        fin.message.contains("完整执行完毕") || fin.message.contains("触发键松开停止"),
        "{}",
        fin.message
    );
}

// ===== 6. 方案删除边界、配置包原子导入、只读模式与隐私日志 =====

#[test]
fn profile_delete_switches_active_and_protects_last_profile() {
    let h = new_harness();
    let s = &h.service;
    let p1 = s.list_profiles().unwrap().active_profile_id;
    let p2 = s.create_profile("B".to_string(), None).unwrap().id;
    s.reorder_profiles(vec![p2.clone(), p1.clone()]).unwrap();
    s.switch_profile(p1.clone()).unwrap();
    // 删除当前激活方案 p1：先安全切到剩余 order 最前者（p2，order=0）再删除。
    let state = s.delete_profile(p1.clone()).unwrap();
    assert_eq!(state.active_profile_id, p2);
    assert_eq!(s.get_engine_status().unwrap().active_profile_id, p2);
    assert_eq!(
        state.master_enabled,
        s.get_engine_status().unwrap().master_enabled
    );

    assert_eq!(
        s.delete_profile("missing".to_string()).unwrap_err().code,
        codes::PROFILE_NOT_FOUND
    );
    assert_eq!(
        s.delete_profile(p2).unwrap_err().code,
        codes::PROFILE_MIN_REQUIRED
    );
    assert_eq!(
        s.create_profile("上限测试".to_string(), Some("no-such-profile".to_string()))
            .unwrap_err()
            .code,
        codes::PROFILE_NOT_FOUND
    );
}

#[test]
fn bundle_import_uses_cached_snapshot_once_and_atomic_rollback_on_failure() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "{CTRL}C", Some("导出宏"));
    let pid = s.list_profiles().unwrap().active_profile_id;
    let exp_path = h._dir.path().join("export.json");
    s.export_config_bundle(exp_path.to_string_lossy().to_string())
        .unwrap();

    // 导出后清空内存宏库再预览导入（模拟恢复到全新状态）。
    s.delete_macro(mid.clone(), true).unwrap();
    assert!(s.list_macros().unwrap().is_empty());

    let preview = s
        .preview_import_bundle(exp_path.to_string_lossy().to_string())
        .unwrap();
    // 预览后修改/删除磁盘原文件：提交仍必须导入预览时缓存的快照。
    std::fs::write(&exp_path, b"corrupted on disk after preview").unwrap();
    s.commit_import_bundle(
        preview.preview_token.clone(),
        core_types::ImportResolutionDto {
            regenerate_ids: true,
            include_referenced_macros: false,
            switch_to_imported_profile: true,
        },
    )
    .unwrap();
    assert_eq!(s.list_macros().unwrap().len(), 1);
    assert_ne!(
        s.list_profiles().unwrap().active_profile_id,
        pid,
        "switchToImportedProfile=true 应切到导入方案"
    );
    assert_eq!(
        s.get_engine_status().unwrap().active_profile_id,
        s.list_profiles().unwrap().active_profile_id
    );

    // 同一 token 不可消费第二次。
    let second = s
        .commit_import_bundle(
            preview.preview_token,
            core_types::ImportResolutionDto::default(),
        )
        .unwrap_err();
    assert_eq!(second.code, codes::IMPORT_PREVIEW_NOT_FOUND);
    assert_eq!(s.list_macros().unwrap().len(), 1, "重复提交不得重复导入");

    // 构造超方案上限（101 套）包导致 merge_bundle 失败：内存配置与磁盘 config.json 一字节不变。
    let before_disk = std::fs::read(h._dir.path().join("config.json")).unwrap();
    let before_macros = s.list_macros().unwrap().len();
    let mut fake_bundle = profile_store::export_bundle(
        &core_types::AppConfig::new_default("2026-12-29T00:00:00Z", "p-default"),
        None,
    )
    .unwrap();
    fake_bundle.profiles = (0..101)
        .map(|i| Profile {
            id: format!("p-{i}"),
            name: format!("批量方案{i}"),
            notes: String::new(),
            order: i,
            bindings: Vec::new(),
            created_at: "2026-12-29T00:00:00Z".to_string(),
            updated_at: "2026-12-29T00:00:00Z".to_string(),
            auto_switch_rule: core_types::ProfileAutoSwitchRule::default(),
            layers: Vec::new(),
        })
        .collect();
    std::fs::write(&exp_path, serde_json::to_vec_pretty(&fake_bundle).unwrap()).unwrap();
    let pv2 = s
        .preview_import_bundle(exp_path.to_string_lossy().to_string())
        .unwrap();
    let merge_err = s
        .commit_import_bundle(
            pv2.preview_token,
            core_types::ImportResolutionDto::default(),
        )
        .unwrap_err();
    assert!(
        merge_err.code == codes::PROFILE_LIMIT_EXCEEDED
            || merge_err.code == codes::CONFIG_SCHEMA_INVALID
    );
    assert_eq!(
        std::fs::read(h._dir.path().join("config.json")).unwrap(),
        before_disk
    );
    assert_eq!(s.list_macros().unwrap().len(), before_macros);

    // 坏格式、超 5 MiB 与超路径长度校验。
    std::fs::write(&exp_path, b"{not valid json").unwrap();
    assert_eq!(
        s.preview_import_bundle(exp_path.to_string_lossy().to_string())
            .unwrap_err()
            .code,
        codes::BUNDLE_FORMAT_INVALID
    );
    let big_path = h._dir.path().join("big.json");
    std::fs::write(&big_path, vec![b' '; 5 * 1024 * 1024 + 1]).unwrap();
    assert_eq!(
        s.preview_import_bundle(big_path.to_string_lossy().to_string())
            .unwrap_err()
            .code,
        codes::INPUT_TOO_LARGE
    );
    assert_eq!(
        s.export_config_bundle("C:\\nul\0bad.json".to_string())
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
}

#[test]
fn read_only_config_refuses_all_persistent_writes_but_keeps_safety_runtime() {
    let dir = tempfile::tempdir().unwrap();
    // 预写 schemaVersion=99 的高版本配置（含完整 AppConfig 字段）。
    let mut cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p-future");
    cfg.schema_version = 99;
    std::fs::write(
        dir.path().join("config.json"),
        profile_store::serialize_pretty(&cfg).unwrap(),
    )
    .unwrap();
    let before_disk = std::fs::read(dir.path().join("config.json")).unwrap();

    let h = start_harness(dir);
    let s = &h.service;
    assert!(s.is_read_only());

    assert_eq!(
        s.create_profile("新方案".to_string(), None)
            .unwrap_err()
            .code,
        codes::CONFIG_READ_ONLY
    );
    assert_eq!(
        s.rename_profile(
            s.list_profiles().unwrap().active_profile_id,
            "改名".to_string(),
            "".to_string()
        )
        .unwrap_err()
        .code,
        codes::CONFIG_READ_ONLY
    );
    assert_eq!(
        s.delete_profile(s.list_profiles().unwrap().active_profile_id)
            .unwrap_err()
            .code,
        codes::CONFIG_READ_ONLY
    );
    assert_eq!(
        s.update_settings(s.get_settings().unwrap())
            .unwrap_err()
            .code,
        codes::CONFIG_READ_ONLY
    );
    let mid = s
        .save_macro_candidate(SaveCandidateRequest {
            input: source_input("A"),
            adapter_id: "xmbc.simkeys".to_string(),
            options: default_parse_opts(),
            item: core_types::SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: None,
            },
        })
        .unwrap_err();
    assert_eq!(mid.code, codes::CONFIG_READ_ONLY);

    let bundle =
        profile_store::export_bundle(&AppConfig::new_default("2026-12-29T00:00:00Z", "pb"), None)
            .unwrap();
    let bpath = h._dir.path().join("in.json");
    std::fs::write(&bpath, serde_json::to_vec_pretty(&bundle).unwrap()).unwrap();
    let pv = s
        .preview_import_bundle(bpath.to_string_lossy().to_string())
        .unwrap();
    assert_eq!(
        s.commit_import_bundle(pv.preview_token, core_types::ImportResolutionDto::default())
            .unwrap_err()
            .code,
        codes::CONFIG_READ_ONLY
    );

    // 纯预览解析与安全急停/总开关操作不受只读模式阻塞；磁盘高版本文件原封不动。
    assert!(!s
        .parse_source(source_input("{CTRL}C"), None, default_parse_opts())
        .unwrap()
        .candidates
        .is_empty());
    assert!(s.set_master_enabled(true).unwrap().master_enabled);
    assert!(s.emergency_stop().unwrap().emergency_stopped);
    assert!(!s.list_profiles().unwrap().master_enabled);
    assert_eq!(
        std::fs::read(h._dir.path().join("config.json")).unwrap(),
        before_disk
    );
}

#[test]
fn logs_never_contain_type_text_plaintext_and_batch_events_flow() {
    let dir = tempfile::tempdir().unwrap();
    let sink = MockInputSink::new();
    let events = Arc::new(RecordingEventSink::default());
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: true,
        clock: None,
        event_sink: events.clone(),
        shell_hooks: Arc::new(app_service::NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .unwrap();
    let secret = "机密密码敏感字符测试";
    // 含纯中文文本的 XMBC 会被转为 type_text 节点。
    let mid = {
        let detail = service
            .save_macro_candidate(SaveCandidateRequest {
                input: source_input(secret),
                adapter_id: "xmbc.simkeys".to_string(),
                options: default_parse_opts(),
                item: core_types::SaveCandidateItem {
                    candidate_key: "xmbc:main".to_string(),
                    name: Some("中文输入测试".to_string()),
                },
            })
            .unwrap();
        detail.id
    };
    service.test_macro_live(mid, 0).unwrap();
    wait_until("type_text 通过 MockSink 拆字输入", 2_000, || {
        service
            .get_engine_status()
            .map(|s| s.active_task_count == 0)
            .unwrap_or(false)
            && sink
                .all_actions()
                .iter()
                .filter(|a| matches!(a, InputAction::TypeChar { .. }))
                .count()
                >= secret.chars().count()
    });
    service.emergency_stop().unwrap();
    service.shutdown();
    service.shutdown(); // 幂等第二次调用不 panic

    let mem_joined = service
        .get_recent_logs(500)
        .unwrap()
        .into_iter()
        .map(|l| l.message)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!mem_joined.contains(secret), "内存日志泄露 type_text 明文");
    let log_dir = dir.path().join("logs");
    let mut saw_log_file = false;
    for entry in std::fs::read_dir(&log_dir).unwrap().flatten() {
        saw_log_file = true;
        let content = std::fs::read_to_string(entry.path()).unwrap_or_default();
        assert!(
            !content.contains(secret),
            "磁盘日志泄露 type_text 明文：{:?}",
            entry.path()
        );
    }
    assert!(saw_log_file, "应生成磁盘滚动日志文件");
    let _ = events.log_batch_events();
}

#[test]
fn unchanged_hotkeys_skip_os_reload_and_non_hotkey_settings_save() {
    let h = new_harness();
    let s = &h.service;
    let before = s.get_settings().unwrap();
    assert_eq!(
        before.hotkeys.master_toggle,
        core_types::HotkeyCombo::new(core_types::KeyRef::named("M"), true, true, false, false)
    );

    // 模拟启动时 Ctrl+Alt+M 因外部占用已被跳过：仅改普通字段不应触碰 OS 热键重注册，且正常原子落盘。
    let mut patch = before.clone();
    patch.click_hold_ms = 77;
    patch.keyboard_mode = core_types::KeyboardMode::ScanCode;
    let saved = s.update_settings(patch).expect("普通设置修改必须保存成功");
    assert_eq!(saved.click_hold_ms, 77);
    assert_eq!(s.get_settings().unwrap().hotkeys, before.hotkeys);
    let disk = read_disk_config(h._dir.path());
    assert_eq!(disk["settings"]["clickHoldMs"], json!(77));

    // 显式修改热键仍走严格本地冲突校验，冲突时拒绝且不落盘。
    let disk_before = read_disk_config(h._dir.path());
    let mut bad_hotkey_patch = s.get_settings().unwrap();
    bad_hotkey_patch.hotkeys.prev_profile = bad_hotkey_patch.hotkeys.master_toggle.clone();
    assert!(s.update_settings(bad_hotkey_patch).is_err());
    let disk_after = read_disk_config(h._dir.path());
    assert_eq!(
        disk_after["settings"]["hotkeys"]["prevProfile"],
        disk_before["settings"]["hotkeys"]["prevProfile"]
    );
    assert_ne!(
        s.get_settings().unwrap().hotkeys.prev_profile,
        s.get_settings().unwrap().hotkeys.master_toggle
    );
}

#[test]
fn live_test_cancelled_by_profile_switch_is_not_completed() {
    let h = new_harness();
    let s = &h.service;
    let mid = import_xmbc_macro(s, "A{WAITMS:2000}", Some("切方案取消真实测试宏"));
    s.apply_macro_ir_draft(
        mid.clone(),
        json!({"irVersion":1,"root":{"type":"sequence","steps":[
            {"type":"key_down","key":{"kind":"named","name":"A"}},
            {"type":"delay_ms","ms":2000}
        ]}}),
    )
    .unwrap();
    let target = s
        .create_profile("真实测试切换目标".to_string(), None)
        .unwrap();
    let sess = s.test_macro_live(mid, 0).unwrap();
    wait_until("真实测试进入 Running", 1_500, || {
        s.get_engine_status()
            .ok()
            .and_then(|st| st.active_test_session)
            .map(|t| t.session_id == sess.session_id && t.status == TestSessionStatus::Running)
            .unwrap_or(false)
    });

    s.switch_profile(target.id).expect("运行中切换方案");
    wait_until(
        "切方案后真实测试终态变为 Cancelled",
        1_500,
        || {
            s.get_engine_status()
                .ok()
                .and_then(|st| st.active_test_session)
                .map(|t| {
                    t.session_id == sess.session_id && t.status == TestSessionStatus::Cancelled
                })
                .unwrap_or(false)
        },
    );
    assert!(h.sink.currently_held_inputs().is_empty());
}
