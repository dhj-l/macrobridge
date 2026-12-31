//! 阶段 0 沙箱运行时集成测试：真实 G102_Standard_113.lua 导入 → 保存 → 绑定 X1/X2 → 虚拟时钟驱动
//! 执行 → 计数/时长/日志/无卡键；松开停止、急停、总开关关闭、切方案、脚本错误全部释放账本。
//!
//! 全部使用 `MockInputSink` 与 `enable_os_hooks=false`，绝不触碰真实 OS 键鼠。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_service::{
    AppEvent, AppService, AppServiceOptions, EventSink, NoopShellHooks, RuntimeTestOptions,
};
use core_types::{
    Binding, ExecutionMode, HookEvent, InputAction, MacroMouseButton, ParseOptions,
    PhysicalMouseButton, PlaybackMode, RecordingPhaseDto, SaveCandidateItem, SaveCandidatesRequest,
    SourceInput, TriggerSpec,
};
use engine::test_support::{MockClock, MockInputSink};

const G102_SOURCE: &str = include_str!("../../../fixtures/ghub-lua/runtime/G102_Standard_113.lua");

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

fn start_harness_with(
    runtime_test_options: RuntimeTestOptions,
) -> (Harness, Arc<Mutex<Option<Arc<AppService>>>>) {
    let sink = MockInputSink::new();
    let events = Arc::new(RecordingEventSink::default());
    let service_slot: Arc<Mutex<Option<Arc<AppService>>>> = Arc::new(Mutex::new(None));
    let dir = tempfile::tempdir().expect("tempdir");
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: None,
        event_sink: events.clone(),
        shell_hooks: Arc::new(NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: None,
        runtime_test_options: Some(runtime_test_options),
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .expect("start app-service");
    *service_slot.lock().unwrap() = Some(service.clone());
    (
        Harness {
            service,
            sink,
            _dir: dir,
        },
        service_slot,
    )
}

fn virtual_harness() -> Harness {
    let (h, _slot) = start_harness_with(RuntimeTestOptions {
        virtual_time: true,
        on_virtual_sleep: None,
    });
    h
}

fn wait_until<F: Fn() -> bool>(label: &str, timeout_ms: u64, cond: F) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(timeout_ms) {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cond(), "等待超时：{label}（{timeout_ms} ms 内未满足）");
}

fn left_down_count(actions: &[InputAction]) -> usize {
    actions
        .iter()
        .filter(|a| {
            matches!(
                a,
                InputAction::MouseDown {
                    button: MacroMouseButton::Left
                }
            )
        })
        .count()
}

fn source_input(text: &str, file_name: Option<&str>) -> SourceInput {
    SourceInput {
        text: text.to_string(),
        file_name: file_name.map(str::to_string),
        declared_source_app: None,
        declared_source_version: None,
    }
}

fn import_runtime_macro(
    service: &AppService,
    text: &str,
    file_name: Option<&str>,
    name: &str,
) -> String {
    let input = source_input(text, file_name);
    let adapter_id = source_ghub_lua::ADAPTER_ID.to_string();
    let options = ParseOptions::default();
    let outcome = service
        .parse_source(input.clone(), Some(adapter_id.clone()), options.clone())
        .expect("parse_source");
    assert!(
        !outcome.has_global_errors(),
        "runtime candidate must have no blocking errors: {:?}",
        outcome.diagnostics
    );
    assert_eq!(outcome.candidates.len(), 1);
    let cand = &outcome.candidates[0];
    assert!(!cand.has_errors(), "{:?}", cand.diagnostics);
    assert_eq!(cand.execution_mode, ExecutionMode::LuaRuntime);
    assert_eq!(cand.candidate_key, "runtime:main");

    let saved = service
        .save_macro_candidates(SaveCandidatesRequest {
            input,
            adapter_id,
            options,
            items: vec![SaveCandidateItem {
                candidate_key: "runtime:main".to_string(),
                name: Some(name.to_string()),
            }],
        })
        .expect("save runtime macro");
    assert_eq!(saved.len(), 1);
    let detail = &saved[0];
    assert_eq!(detail.execution_mode, ExecutionMode::LuaRuntime);
    assert_eq!(detail.source_text.as_deref(), Some(text));
    assert_eq!(detail.program, core_types::IrProgram::sequence(vec![]));
    detail.id.clone()
}

fn bind_button(
    service: &AppService,
    profile_id: &str,
    button: PhysicalMouseButton,
    macro_id: &str,
) {
    let mut b = Binding::new(
        format!("bind-{}-{}", button.index(), profile_store::new_entity_id()),
        TriggerSpec::mouse(button),
        PlaybackMode::OnPress,
    );
    b.macro_id = Some(macro_id.to_string());
    b.block_original = true;
    service
        .upsert_binding(profile_id.to_string(), b)
        .expect("upsert binding");
}

fn inject_mouse(service: &AppService, button: PhysicalMouseButton, down: bool) {
    service.inject_physical_event(HookEvent::mouse_button(button, down, false, false, 0));
}

fn recent_log_text(service: &AppService) -> String {
    service
        .get_recent_logs(500)
        .unwrap_or_default()
        .into_iter()
        .map(|l| l.message)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn g102_import_export_dryrun_guards_and_binding_routing() {
    let h = virtual_harness();
    let macro_id = import_runtime_macro(
        &h.service,
        G102_SOURCE,
        Some("G102_Standard_113.lua"),
        "G102 女皇113",
    );
    let profiles = h.service.list_profiles().unwrap();
    let profile_id = profiles.active_profile_id.clone();
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);

    // 运行时宏禁止静态步骤编辑 / XMBC 导出 / 静态真实测试；DryRun 明确提示不可用。
    let err = h
        .service
        .apply_macro_ir_draft(
            macro_id.clone(),
            serde_json::json!({"irVersion":1,"root":{"type":"sequence","steps":[]}}),
        )
        .unwrap_err();
    assert_eq!(err.code, core_types::error_codes::CONFIG_SCHEMA_INVALID);
    let export = h.service.export_macro_xmbc(macro_id.clone()).unwrap();
    assert!(!export.ok);
    assert!(export.text.is_none());
    assert!(export
        .diagnostics
        .iter()
        .any(|d| d.code == core_types::error_codes::XMBC_EXPORT_UNSUPPORTED));
    assert!(export.message.unwrap_or_default().contains("沙箱运行时"));
    let dry = h.service.dry_run_macro(macro_id.clone(), true).unwrap();
    assert!(!dry.completed);
    assert!(dry.actions.is_empty());
    assert!(dry.notes.iter().any(|n| n.contains("无法静态 DryRun")));
    let live_err = h.service.test_macro_live(macro_id.clone(), 0).unwrap_err();
    assert_eq!(
        live_err.code,
        core_types::error_codes::CONFIG_SCHEMA_INVALID
    );

    // 绑定后同脚本 X1/X2 共用 1 个运行时实例。
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });
    let logs = recent_log_text(&h.service);
    assert!(logs.contains("已启动沙箱运行时脚本"), "logs={logs}");
    assert!(
        logs.contains("[女皇 113] 5 = e3aq, 4 = eq, hold"),
        "PROFILE_ACTIVATED 日志缺失：{logs}"
    );
}

#[test]
fn g102_x2_e3aq_runs_70_actions_31_left_clicks_no_stuck_inputs() {
    let h = virtual_harness();
    let macro_id = import_runtime_macro(
        &h.service,
        G102_SOURCE,
        Some("G102_Standard_113.lua"),
        "G102 女皇113",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    inject_mouse(&h.service, PhysicalMouseButton::X2, true);
    wait_until(
        "e3aq 122 InputActions (52 taps*2 + 18 press/release)",
        5_000,
        || h.sink.all_actions().len() >= 122,
    );
    let actions = h.sink.all_actions();
    assert_eq!(actions.len(), 122, "actions={actions:?}");
    assert_eq!(left_down_count(&actions), 31);
    h.sink.assert_no_stuck_inputs();
    // 首部：E 按下 → E 松开 → 三次左键（每次 down+up）→ Q down/up
    assert_eq!(
        actions[0],
        InputAction::KeyDown {
            key: core_types::KeyRef::named("E")
        }
    );
    assert_eq!(
        actions[1],
        InputAction::KeyUp {
            key: core_types::KeyRef::named("E")
        }
    );
    assert!(matches!(
        actions[2],
        InputAction::MouseDown {
            button: MacroMouseButton::Left
        }
    ));
    let logs = recent_log_text(&h.service);
    assert!(logs.contains("[113-1200 e3aq] 侧键 5 启动"), "logs={logs}");
    assert!(logs.contains("[113-1200 e3aq] 完成"), "logs={logs}");

    inject_mouse(&h.service, PhysicalMouseButton::X2, false);
    wait_until("physical release clears physical mouse mask", 1_000, || {
        (h.service.runtime_physical_mouse_mask() & (1 << PhysicalMouseButton::X2.index())) == 0
    });
}

#[test]
fn g102_x1_eq_runs_67_actions_28_left_clicks_no_stuck_inputs() {
    let h = virtual_harness();
    let macro_id = import_runtime_macro(
        &h.service,
        G102_SOURCE,
        Some("G102_Standard_113.lua"),
        "G102 女皇113",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    inject_mouse(&h.service, PhysicalMouseButton::X1, true);
    // eq: 57 taps*2 + 10 press/release = 124 InputActions
    wait_until("eq 116 InputActions", 5_000, || {
        h.sink.all_actions().len() >= 116
    });
    let actions = h.sink.all_actions();
    assert_eq!(actions.len(), 116, "actions={actions:?}");
    assert_eq!(left_down_count(&actions), 28);
    h.sink.assert_no_stuck_inputs();
    let logs = recent_log_text(&h.service);
    assert!(logs.contains("[113-1200 eq] 侧键 4 启动"), "logs={logs}");
    assert!(logs.contains("[113-1200 eq] 完成"), "logs={logs}");
}

#[test]
fn g102_hold_release_stops_mid_sequence_and_can_restart() {
    let slot: Arc<Mutex<Option<Arc<AppService>>>> = Arc::new(Mutex::new(None));
    let slot_for_cb = slot.clone();
    let armed = Arc::new(AtomicBool::new(true));
    let armed_for_cb = armed.clone();
    let (h, _slot_returned) = start_harness_with(RuntimeTestOptions {
        virtual_time: true,
        on_virtual_sleep: Some(Arc::new(move |now| {
            if now >= 100 && armed_for_cb.swap(false, Ordering::SeqCst) {
                if let Some(svc) = slot_for_cb.lock().unwrap().clone() {
                    inject_mouse(&svc, PhysicalMouseButton::X2, false);
                    // 等待引擎宿主线程处理物理松开并更新位掩码，确保虚拟时钟下脚本能观察到松开
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_millis(500)
                        && (svc.runtime_physical_mouse_mask() & (1 << 4)) != 0
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
        })),
    });
    *slot.lock().unwrap() = Some(h.service.clone());

    let macro_id = import_runtime_macro(
        &h.service,
        G102_SOURCE,
        Some("G102_Standard_113.lua"),
        "G102 女皇113",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    inject_mouse(&h.service, PhysicalMouseButton::X2, true);
    wait_until("released E after stop", 3_000, || {
        h.sink.all_actions().len() >= 2
    });
    std::thread::sleep(Duration::from_millis(120));
    let actions = h.sink.all_actions();
    assert_eq!(
        actions,
        vec![
            InputAction::KeyDown {
                key: core_types::KeyRef::named("E")
            },
            InputAction::KeyUp {
                key: core_types::KeyRef::named("E")
            },
        ],
        "松键停止后不得继续动作"
    );
    h.sink.assert_no_stuck_inputs();
    assert_eq!(h.service.runtime_active_session_count(), 1);
    let logs = recent_log_text(&h.service);
    assert!(logs.contains("步停止"), "logs={logs}");

    // 再次按下可重新启动并完整跑完（这次不中途松开）
    h.sink.clear_recorded();
    inject_mouse(&h.service, PhysicalMouseButton::X2, true);
    wait_until("restart full e3aq 122 InputActions", 5_000, || {
        h.sink.all_actions().len() >= 122
    });
    assert_eq!(left_down_count(&h.sink.all_actions()), 31);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn emergency_stop_during_runtime_stops_and_releases_all_inputs() {
    let slot: Arc<Mutex<Option<Arc<AppService>>>> = Arc::new(Mutex::new(None));
    let slot_for_cb = slot.clone();
    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_cb = fired.clone();
    let (h, _slot_returned) = start_harness_with(RuntimeTestOptions {
        virtual_time: true,
        on_virtual_sleep: Some(Arc::new(move |now| {
            if now >= 100 && !fired_for_cb.swap(true, Ordering::SeqCst) {
                if let Some(svc) = slot_for_cb.lock().unwrap().clone() {
                    let _ = svc.emergency_stop();
                }
            }
        })),
    });
    *slot.lock().unwrap() = Some(h.service.clone());

    let macro_id = import_runtime_macro(
        &h.service,
        G102_SOURCE,
        Some("G102_Standard_113.lua"),
        "G102 女皇113",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    inject_mouse(&h.service, PhysicalMouseButton::X2, true);
    wait_until("emergency stop processed", 3_000, || {
        h.service.get_engine_status().unwrap().emergency_stopped
            && h.service.runtime_active_session_count() == 0
    });
    std::thread::sleep(Duration::from_millis(120));
    let status = h.service.get_engine_status().unwrap();
    assert!(status.emergency_stopped);
    assert!(!status.master_enabled);
    let actions = h.sink.all_actions();
    assert!(
        actions.len() < 122,
        "急停后不得继续完整执行：{}",
        actions.len()
    );
    if actions.iter().any(
        |a| matches!(a, InputAction::KeyDown { key } if *key == core_types::KeyRef::named("E")),
    ) {
        assert!(
            actions.contains(&InputAction::KeyUp {
                key: core_types::KeyRef::named("E")
            }),
            "急停必须释放已按住的 E：{actions:?}"
        );
    }
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn master_disable_and_profile_switch_stop_runtime_and_release_inputs() {
    // 场景 A：关闭总开关
    {
        let slot: Arc<Mutex<Option<Arc<AppService>>>> = Arc::new(Mutex::new(None));
        let slot_for_cb = slot.clone();
        let fired = Arc::new(AtomicBool::new(false));
        let fired_for_cb = fired.clone();
        let (h, _slot_returned) = start_harness_with(RuntimeTestOptions {
            virtual_time: true,
            on_virtual_sleep: Some(Arc::new(move |now| {
                if now >= 100 && !fired_for_cb.swap(true, Ordering::SeqCst) {
                    if let Some(svc) = slot_for_cb.lock().unwrap().clone() {
                        let _ = svc.set_master_enabled(false);
                    }
                }
            })),
        });
        *slot.lock().unwrap() = Some(h.service.clone());

        let macro_id = import_runtime_macro(
            &h.service,
            G102_SOURCE,
            Some("G102_Standard_113.lua"),
            "G102 女皇113",
        );
        let profile_id = h.service.list_profiles().unwrap().active_profile_id;
        bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);
        h.service.set_master_enabled(true).unwrap();
        wait_until("session started", 2_000, || {
            h.service.runtime_active_session_count() == 1
        });
        inject_mouse(&h.service, PhysicalMouseButton::X2, true);
        wait_until("master off processed", 3_000, || {
            !h.service.get_engine_status().unwrap().master_enabled
                && h.service.runtime_active_session_count() == 0
        });
        std::thread::sleep(Duration::from_millis(120));
        let actions = h.sink.all_actions();
        assert!(actions.len() < 122);
        if actions.iter().any(
            |a| matches!(a, InputAction::KeyDown { key } if *key == core_types::KeyRef::named("E")),
        ) {
            assert!(actions.contains(&InputAction::KeyUp {
                key: core_types::KeyRef::named("E")
            }));
        }
        h.sink.assert_no_stuck_inputs();
    }

    // 场景 B：切换方案
    {
        let slot: Arc<Mutex<Option<Arc<AppService>>>> = Arc::new(Mutex::new(None));
        let slot_for_cb = slot.clone();
        let fired = Arc::new(AtomicBool::new(false));
        let fired_for_cb = fired.clone();
        let target_id_slot: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let target_for_cb = target_id_slot.clone();
        let (h, _slot_returned) = start_harness_with(RuntimeTestOptions {
            virtual_time: true,
            on_virtual_sleep: Some(Arc::new(move |now| {
                if now >= 100 && !fired_for_cb.swap(true, Ordering::SeqCst) {
                    let target = target_for_cb.lock().unwrap().clone();
                    if let Some(svc) = slot_for_cb.lock().unwrap().clone() {
                        let _ = svc.switch_profile(target);
                    }
                }
            })),
        });
        *slot.lock().unwrap() = Some(h.service.clone());

        let macro_id = import_runtime_macro(
            &h.service,
            G102_SOURCE,
            Some("G102_Standard_113.lua"),
            "G102 女皇113",
        );
        let profile_id = h.service.list_profiles().unwrap().active_profile_id;
        bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);
        let other = h
            .service
            .create_profile("其他方案".to_string(), None)
            .unwrap();
        *target_id_slot.lock().unwrap() = other.id.clone();
        h.service.set_master_enabled(true).unwrap();
        wait_until("session started", 2_000, || {
            h.service.runtime_active_session_count() == 1
        });
        inject_mouse(&h.service, PhysicalMouseButton::X2, true);
        wait_until("profile switched", 5_000, || {
            h.service.get_engine_status().unwrap().active_profile_id == other.id
                && h.service.runtime_active_session_count() == 0
        });
        std::thread::sleep(Duration::from_millis(120));
        let actions = h.sink.all_actions();
        assert!(
            actions.len() < 122,
            "切方案后不得继续完整执行：{}",
            actions.len()
        );
        if actions.iter().any(
            |a| matches!(a, InputAction::KeyDown { key } if *key == core_types::KeyRef::named("E")),
        ) {
            assert!(actions.contains(&InputAction::KeyUp {
                key: core_types::KeyRef::named("E")
            }));
        }
        h.sink.assert_no_stuck_inputs();
        // 切方案不自动解除急停/不改变总开关状态
        let status = h.service.get_engine_status().unwrap();
        assert!(status.master_enabled);
        assert!(!status.emergency_stopped);
    }
}

#[test]
fn unsupported_api_inside_runtime_script_stops_and_releases_ledger() {
    let src = r#"
local dummy = { 1, 2 }
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("e")
    PlayMacro("x")
  end
end
"#;
    let h = virtual_harness();
    let macro_id = import_runtime_macro(&h.service, src, Some("bad_runtime.lua"), "坏脚本");
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });
    inject_mouse(&h.service, PhysicalMouseButton::X1, true);
    wait_until("script error stops session", 3_000, || {
        h.service.runtime_active_session_count() == 0
    });
    wait_until("ledger released", 2_000, || {
        h.sink.all_actions().iter().any(|a| {
            matches!(
                a,
                InputAction::KeyUp { key } if *key == core_types::KeyRef::named("E")
            )
        })
    });
    let actions = h.sink.all_actions();
    assert_eq!(
        actions,
        vec![
            InputAction::KeyDown {
                key: core_types::KeyRef::named("E")
            },
            InputAction::KeyUp {
                key: core_types::KeyRef::named("E")
            },
        ],
        "不支持的 API 报错后宿主兜底释放账本：{actions:?}"
    );
    h.sink.assert_no_stuck_inputs();
    let logs = recent_log_text(&h.service);
    assert!(logs.contains("PlayMacro"), "logs={logs}");
    assert!(
        logs.contains("LUA_RUNTIME") || logs.contains("不支持的 G HUB API"),
        "logs={logs}"
    );
}

#[test]
fn old_static_lua_and_xmbc_still_work_alongside_runtime_mode() {
    let h = virtual_harness();
    // 旧静态 Lua 仍走静态 IR
    let simple = "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then PressKey(\"a\") end\nend";
    let outcome = h
        .service
        .parse_source(
            source_input(simple, Some("simple.lua")),
            Some(source_ghub_lua::ADAPTER_ID.to_string()),
            ParseOptions::default(),
        )
        .unwrap();
    assert!(!outcome.has_global_errors());
    assert_eq!(outcome.candidates.len(), 1);
    assert_eq!(
        outcome.candidates[0].execution_mode,
        ExecutionMode::StaticIr
    );
    assert_eq!(outcome.candidates[0].candidate_key, "pressed:4");

    // XMBC 仍走静态 IR
    let xmbc = h
        .service
        .parse_source(
            source_input("{CTRL}C", None),
            Some(source_xmbc::ADAPTER_ID.to_string()),
            ParseOptions::default(),
        )
        .unwrap();
    assert!(!xmbc.has_global_errors());
    assert_eq!(xmbc.candidates.len(), 1);
    assert_eq!(xmbc.candidates[0].execution_mode, ExecutionMode::StaticIr);
}

// ===== 阶段 0 验收修复（P0-1 1.3 / 1.4 / 1.1）：真实并发取消、硬取消、总开关恢复、顶层死循环 =====

fn real_harness() -> Harness {
    let (h, _slot) = start_harness_with(RuntimeTestOptions {
        virtual_time: false,
        on_virtual_sleep: None,
    });
    h
}

/// 可注入 MockClock 的真实运行时会话宿主（录制器倒计时/时间戳可控，运行时脚本真实线程执行）。
fn recording_runtime_harness() -> (Harness, MockClock) {
    let sink = MockInputSink::new();
    let events = Arc::new(RecordingEventSink::default());
    let clock = MockClock::from_millis(10_000);
    let dir = tempfile::tempdir().expect("tempdir");
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: Some(clock.as_clock_arc()),
        event_sink: events.clone(),
        shell_hooks: Arc::new(NoopShellHooks),
        // 非自身窗口在前台：普通键鼠事件正常录入（不被 self_window 忽略）。
        main_window_foreground_check: Arc::new(|| false),
        ui_access_override: None,
        runtime_test_options: Some(RuntimeTestOptions {
            virtual_time: false,
            on_virtual_sleep: None,
        }),
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .expect("start app-service with mock clock");
    (
        Harness {
            service,
            sink,
            _dir: dir,
        },
        clock,
    )
}

fn inject_mouse_at(service: &AppService, button: PhysicalMouseButton, down: bool, ts_ms: u64) {
    service.inject_physical_event(HookEvent::mouse_button(
        button,
        down,
        false,
        false,
        ts_ms.saturating_mul(1_000),
    ));
}

fn import_static_xmbc_macro(service: &AppService, text: &str, name: &str) -> String {
    let input = source_input(text, None);
    let adapter_id = source_xmbc::ADAPTER_ID.to_string();
    let options = ParseOptions::default();
    let saved = service
        .save_macro_candidates(SaveCandidatesRequest {
            input,
            adapter_id,
            options,
            items: vec![SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: Some(name.to_string()),
            }],
        })
        .expect("save static xmbc macro");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].execution_mode, ExecutionMode::StaticIr);
    saved[0].id.clone()
}

fn wait_mask_clear(service: &AppService, button: PhysicalMouseButton) {
    wait_until("physical mouse mask cleared", 1_000, || {
        (service.runtime_physical_mouse_mask() & (1 << button.index())) == 0
    });
}

#[test]
fn master_reenable_after_disable_and_emergency_stop_restores_runtime_macro() {
    let h = virtual_harness();
    let macro_id = import_runtime_macro(
        &h.service,
        G102_SOURCE,
        Some("G102_Standard_113.lua"),
        "G102 女皇113",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X2, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    // 开总开关运行正常
    inject_mouse(&h.service, PhysicalMouseButton::X2, true);
    wait_until("首次运行 122 动作", 5_000, || {
        h.sink.all_actions().len() >= 122
    });
    assert_eq!(left_down_count(&h.sink.all_actions()), 31);
    inject_mouse(&h.service, PhysicalMouseButton::X2, false);
    wait_mask_clear(&h.service, PhysicalMouseButton::X2);
    h.sink.assert_no_stuck_inputs();

    // 关总开关：会话停止、无卡键
    h.service.set_master_enabled(false).unwrap();
    wait_until("关闭总开关后会话停止", 2_000, || {
        h.service.runtime_active_session_count() == 0
            && h.service.runtime_deactivating_session_count() == 0
    });
    assert!(!h.service.get_engine_status().unwrap().master_enabled);
    h.sink.assert_no_stuck_inputs();

    // 再开总开关：运行时宏重新可用并再次完整运行
    h.service.set_master_enabled(true).unwrap();
    wait_until("重新开启总开关后会话重建", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });
    h.sink.clear_recorded();
    inject_mouse(&h.service, PhysicalMouseButton::X2, true);
    wait_until("重新开启后再次运行 122 动作", 5_000, || {
        h.sink.all_actions().len() >= 122
    });
    assert_eq!(left_down_count(&h.sink.all_actions()), 31);
    inject_mouse(&h.service, PhysicalMouseButton::X2, false);
    wait_mask_clear(&h.service, PhysicalMouseButton::X2);
    h.sink.assert_no_stuck_inputs();

    // 急停后手动再开总开关同样恢复
    h.service.emergency_stop().unwrap();
    wait_until("急停停止会话", 2_000, || {
        h.service.get_engine_status().unwrap().emergency_stopped
            && h.service.runtime_active_session_count() == 0
            && h.service.runtime_deactivating_session_count() == 0
    });
    h.service.set_master_enabled(true).unwrap();
    wait_until("急停后手动开启总开关重建会话", 2_000, || {
        let st = h.service.get_engine_status().unwrap();
        st.master_enabled && !st.emergency_stopped && h.service.runtime_active_session_count() == 1
    });
    h.sink.clear_recorded();
    inject_mouse(&h.service, PhysicalMouseButton::X2, true);
    wait_until("急停恢复后再次运行 122 动作", 5_000, || {
        h.sink.all_actions().len() >= 122
    });
    assert_eq!(left_down_count(&h.sink.all_actions()), 31);
    inject_mouse(&h.service, PhysicalMouseButton::X2, false);
    wait_mask_clear(&h.service, PhysicalMouseButton::X2);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn real_sleep_is_interrupted_by_master_disable_and_emergency_stop() {
    let sleep_script = r#"
local cfg = { delay = 600000 }
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    Sleep(cfg.delay)
  end
end
"#;
    let h = real_harness();
    let macro_id = import_runtime_macro(&h.service, sleep_script, Some("sleep.lua"), "长睡眠脚本");
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    // 普通关闭总开关：真实 Sleep(600000) 必须被立即打断并回收线程（不依赖虚拟时钟）。
    inject_mouse(&h.service, PhysicalMouseButton::X1, true);
    std::thread::sleep(Duration::from_millis(80));
    let started = Instant::now();
    h.service.set_master_enabled(false).unwrap();
    wait_until(
        "真实 Sleep 被总开关关闭打断并回收",
        1_000,
        || {
            h.service.runtime_active_session_count() == 0
                && h.service.runtime_deactivating_session_count() == 0
        },
    );
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "关闭总开关打断 Sleep 耗时过长：{:?}",
        started.elapsed()
    );
    inject_mouse(&h.service, PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();

    // 急停：同样立即打断 Sleep 并回收线程。
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session restarted", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });
    inject_mouse(&h.service, PhysicalMouseButton::X1, true);
    std::thread::sleep(Duration::from_millis(80));
    let started = Instant::now();
    h.service.emergency_stop().unwrap();
    wait_until("急停打断真实 Sleep 并回收", 1_000, || {
        h.service.runtime_active_session_count() == 0
            && h.service.runtime_deactivating_session_count() == 0
    });
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "急停打断 Sleep 耗时过长：{:?}",
        started.elapsed()
    );
    inject_mouse(&h.service, PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn emergency_stop_during_profile_deactivated_reclaims_thread_quickly() {
    let deactivate_sleep_script = r#"
local cfg = { delay = 600000 }
function OnEvent(event, arg)
  if event == "PROFILE_DEACTIVATED" then
    Sleep(cfg.delay)
  end
end
"#;
    let h = real_harness();
    let macro_id = import_runtime_macro(
        &h.service,
        deactivate_sleep_script,
        Some("deactivate_sleep.lua"),
        "停用睡眠脚本",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    // 关闭总开关触发普通停止：脚本进入 PROFILE_DEACTIVATED 并 Sleep(600000)（有 500ms 独立时限）。
    h.service.set_master_enabled(false).unwrap();
    wait_until("会话进入 PROFILE_DEACTIVATED 停用中", 500, || {
        h.service.runtime_active_session_count() == 0
            && h.service.runtime_deactivating_session_count() == 1
    });
    let started = Instant::now();
    h.service.emergency_stop().unwrap();
    wait_until(
        "急停硬取消打断 PROFILE_DEACTIVATED 并回收线程",
        400,
        || h.service.runtime_deactivating_session_count() == 0,
    );
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "急停应跳过/打断 PROFILE_DEACTIVATED 而非等待 500ms 时限：{:?}",
        started.elapsed()
    );
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn top_level_infinite_loop_script_cancel_ends_session_without_hang() {
    let top_loop_script = r#"
local cfg = { x = 1 }
while true do end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    Sleep(1)
  end
end
"#;
    let h = real_harness();
    let macro_id = import_runtime_macro(
        &h.service,
        top_loop_script,
        Some("top_loop.lua"),
        "顶层死循环脚本",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session registered", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });
    let cancel_log = "沙箱运行时脚本「顶层死循环脚本」在加载阶段被取消，会话已结束";
    // 顶层死循环已被 hook 看管：取消后必须立即结束会话并回收线程，绝不能挂住进程。
    std::thread::sleep(Duration::from_millis(80));
    let started = Instant::now();
    h.service.emergency_stop().unwrap();
    // 急停会同步把会话移出 active map，但「加载阶段被取消」日志由脚本线程退出加载时写出；
    // 因此必须等待线程真实结束（deactivating 计数归零由线程收尾移除）且取消日志已落定后再断言。
    wait_until(
        "顶层死循环会话被取消、线程退出且取消日志已落定",
        800,
        || {
            h.service.runtime_active_session_count() == 0
                && h.service.runtime_deactivating_session_count() == 0
                && recent_log_text(&h.service).contains(cancel_log)
        },
    );
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "顶层死循环取消耗时过长：{:?}",
        started.elapsed()
    );
    let logs = recent_log_text(&h.service);
    // 精确断言顶层加载被取消的专用日志，避免被任意 LUA_RUNTIME 日志误判通过；
    // 同时排除「加载失败/顶层超时」等其它路径日志。
    assert!(logs.contains(cancel_log), "logs={logs}");
    assert!(!logs.contains("LUA_RUNTIME_LOAD_FAILED"), "logs={logs}");
    assert!(!logs.contains("LUA_RUNTIME_TIME_LIMIT"), "logs={logs}");
    assert!(!logs.contains("顶层代码执行超过时长上限"), "logs={logs}");
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn recording_pauses_runtime_release_trigger_and_resumes_after_stop() {
    let (h, clock) = recording_runtime_harness();
    let script = r#"
local cfg = { x = 1 }
function OnEvent(event, arg)
  if arg == 4 and (event == "MOUSE_BUTTON_PRESSED" or event == "MOUSE_BUTTON_RELEASED") then
    PressKey("a")
    ReleaseKey("a")
  end
end
"#;
    let macro_id = import_runtime_macro(
        &h.service,
        script,
        Some("record_gate_runtime.lua"),
        "录制门控脚本",
    );
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    // 录制前：X1 按下/抬起触发运行时脚本（每次事件 2 个动作，共 4 个）。
    let t0 = clock.now_ms();
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, true, t0 + 10);
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, false, t0 + 50);
    wait_until("baseline runtime actions", 2_000, || {
        h.sink.all_actions().len() >= 4
    });
    assert_eq!(h.sink.all_actions().len(), 4, "{:?}", h.sink.all_actions());
    h.sink.clear_recorded();

    // 开始录制：倒计时阶段门控也为 true。
    let st = h.service.start_recording(None).unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::CountingDown);
    assert!(!st.recording);
    let t1 = clock.now_ms();
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, true, t1 + 100);
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, false, t1 + 140);
    std::thread::sleep(Duration::from_millis(180));
    assert!(
        h.sink.all_actions().is_empty(),
        "倒计时期间运行时 Release 不得触发脚本动作：{:?}",
        h.sink.all_actions()
    );
    assert_eq!(h.service.get_recording_state().unwrap().action_count, 0);

    // 进入录制阶段：按下/抬起 X1 时运行时脚本仍不得产生动作，但录制器正常记录该鼠标动作。
    clock.advance_ms(3_000);
    let state = h.service.get_recording_state().unwrap();
    assert_eq!(state.phase, RecordingPhaseDto::Recording);
    assert!(state.recording);
    let t2 = clock.now_ms();
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, true, t2 + 100);
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, false, t2 + 140);
    wait_until("X1 recorded during recording", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 1
    });
    std::thread::sleep(Duration::from_millis(220));
    assert!(
        h.sink.all_actions().is_empty(),
        "录制期间运行时脚本不得产生任何动作：{:?}",
        h.sink.all_actions()
    );
    assert_eq!(h.service.runtime_active_session_count(), 1);
    let summary = h.service.stop_recording().unwrap();
    assert_eq!(
        summary.action_count, 1,
        "录制本身必须正常记录 X1：{summary:?}"
    );

    // 停止录制后：再次按下/抬起 X1，运行时宏恢复产生动作。
    h.sink.clear_recorded();
    let t3 = clock.now_ms();
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, true, t3 + 200);
    inject_mouse_at(&h.service, PhysicalMouseButton::X1, false, t3 + 240);
    wait_until("runtime macro resumes after stop", 2_000, || {
        h.sink.all_actions().len() >= 4
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        h.sink.all_actions().len(),
        4,
        "停止录制后运行时脚本应恢复：{:?}",
        h.sink.all_actions()
    );
    h.sink.assert_no_stuck_inputs();

    // 清理：关闭总开关并等待会话回收。
    h.service.set_master_enabled(false).unwrap();
    wait_until("runtime session stopped on cleanup", 2_000, || {
        h.service.runtime_active_session_count() == 0
    });
}

#[test]
fn toggle_master_hotkey_async_sync_restores_runtime_macro() {
    use win_platform::hotkey::HotkeyAction;

    let h = virtual_harness();
    let script = r#"
local cfg = { x = 1 }
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("a")
    ReleaseKey("a")
  end
end
"#;
    let macro_id =
        import_runtime_macro(&h.service, script, Some("hotkey_sync.lua"), "热键同步脚本");
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_button(&h.service, &profile_id, PhysicalMouseButton::X1, &macro_id);

    // 热键开启总开关：经异步同步工作线程重建运行时会话（P2.3 引擎线程不阻塞等待 sync_lock）。
    h.service
        .dispatch_hotkey_action(HotkeyAction::ToggleMaster)
        .unwrap();
    wait_until(
        "hotkey toggle master on restores runtime session",
        2_000,
        || {
            h.service.get_engine_status().unwrap().master_enabled
                && h.service.runtime_active_session_count() == 1
        },
    );
    inject_mouse(&h.service, PhysicalMouseButton::X1, true);
    wait_until(
        "runtime macro triggers after hotkey toggle on",
        2_000,
        || h.sink.all_actions().len() >= 2,
    );
    inject_mouse(&h.service, PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();

    // 热键关闭再开启：会话异步重建并可再次触发（验证 stop_missing 不误杀异步启动的会话）。
    h.service
        .dispatch_hotkey_action(HotkeyAction::ToggleMaster)
        .unwrap();
    wait_until(
        "hotkey toggle master off stops runtime session",
        2_000,
        || {
            !h.service.get_engine_status().unwrap().master_enabled
                && h.service.runtime_active_session_count() == 0
        },
    );
    h.service
        .dispatch_hotkey_action(HotkeyAction::ToggleMaster)
        .unwrap();
    wait_until(
        "hotkey toggle master on again restores runtime session",
        2_000,
        || {
            h.service.get_engine_status().unwrap().master_enabled
                && h.service.runtime_active_session_count() == 1
        },
    );
    h.sink.clear_recorded();
    inject_mouse(&h.service, PhysicalMouseButton::X1, true);
    wait_until(
        "runtime macro triggers after hotkey re-enable",
        2_000,
        || h.sink.all_actions().len() >= 2,
    );
    inject_mouse(&h.service, PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();
    h.service.set_master_enabled(false).unwrap();
}

#[test]
fn mixed_pair_binding_task_macro_id_belongs_to_static_release_side() {
    let h = virtual_harness();
    let runtime_src = r#"
local cfg = { x = 1 }
function OnEvent(event, arg)
  if event == "KEY_PRESSED" and arg == 999 then
    Sleep(1)
  end
end
"#;
    let runtime_id = import_runtime_macro(
        &h.service,
        runtime_src,
        Some("mixed_pair_runtime.lua"),
        "运行时按下脚本",
    );
    let release_id =
        import_static_xmbc_macro(&h.service, "{PRESS}f{RELEASE}f{WAITMS:300}", "静态松开宏");
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    let mut b = Binding::new(
        "bind-mixed-pair-x1",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::PressReleasePair,
    );
    b.on_press_macro_id = Some(runtime_id.clone());
    b.on_release_macro_id = Some(release_id.clone());
    b.block_original = true;
    h.service.upsert_binding(profile_id, b).unwrap();
    h.service.set_master_enabled(true).unwrap();
    wait_until("runtime session started", 2_000, || {
        h.service.runtime_active_session_count() == 1
    });

    inject_mouse(&h.service, PhysicalMouseButton::X1, true);
    wait_until("mixed pair static task spawned", 2_000, || {
        h.service
            .list_running_tasks()
            .unwrap()
            .iter()
            .any(|t| t.mode == PlaybackMode::PressReleasePair)
    });
    let tasks = h.service.list_running_tasks().unwrap();
    let pair_task = tasks
        .iter()
        .find(|t| t.mode == PlaybackMode::PressReleasePair)
        .expect("成对绑定静态侧任务");
    assert_eq!(
        pair_task.macro_id.as_deref(),
        Some(release_id.as_str()),
        "运行时 onPress + 静态 onRelease 混用时，静态侧任务摘要必须归属静态 onRelease 宏"
    );
    assert_ne!(
        pair_task.macro_id.as_deref(),
        Some(runtime_id.as_str()),
        "不得取运行时 onPress 宏 ID"
    );
    assert!(
        !pair_task.macro_name.contains("运行时按下脚本"),
        "任务显示名不得取自运行时宏：{}",
        pair_task.macro_name
    );

    // 静态 onRelease 侧仍必须正常执行（修复不得破坏既有功能）。
    let started = Instant::now();
    inject_mouse(&h.service, PhysicalMouseButton::X1, false);
    wait_until("static onRelease program executes", 2_000, || {
        !h.sink.all_actions().is_empty()
    });
    wait_until(
        "mixed pair run finished with static macro id",
        2_500,
        || {
            h.service
                .recent_runs_snapshot()
                .iter()
                .any(|s| s.macro_id.as_deref() == Some(release_id.as_str()))
        },
    );
    assert!(
        started.elapsed() < Duration::from_millis(2_000),
        "静态松开宏不应长时间挂起：{:?}",
        started.elapsed()
    );
    h.sink.assert_no_stuck_inputs();
    h.service.set_master_enabled(false).unwrap();
}
