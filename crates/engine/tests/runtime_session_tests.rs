//! 阶段 0 沙箱运行时引擎侧测试：运行时路由事件转发（不生成静态 IR 任务）、
//! 运行时会话账本/限流/急停/切方案/总开关释放、EndRuntimeSession 释放剩余输入。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use core_types::{
    AppSettings, Binding, EngineControlCommand, EngineNotification, EngineRunState, HookEvent,
    InputAction, KeyRef, MacroEngine, MacroMouseButton, PhysicalMouseButton, PlaybackMode, Profile,
    ProfileSwitchSource, RunOutcome, RuntimeRoutingTable, TriggerSpec,
};
use engine::test_support::{MockClock, MockInputSink};
use engine::EngineCore;

fn profile_with_runtime_binding(button: PhysicalMouseButton, macro_id: &str) -> Profile {
    let mut b = Binding::new("b-rt", TriggerSpec::mouse(button), PlaybackMode::OnPress);
    b.macro_id = Some(macro_id.to_string());
    b.block_original = true;
    Profile {
        id: "p-rt".to_string(),
        name: "运行时方案".to_string(),
        notes: String::new(),
        order: 0,
        bindings: vec![b],
        created_at: "2026-12-30T00:00:00Z".to_string(),
        updated_at: "2026-12-30T00:00:00Z".to_string(),
        auto_switch_rule: core_types::ProfileAutoSwitchRule::default(),
        layers: Vec::new(),
    }
}

fn runtime_routing(profile: &Profile, runtime_ids: &[&str]) -> RuntimeRoutingTable {
    let compiled = HashMap::new();
    let names: HashMap<String, String> = runtime_ids
        .iter()
        .map(|id| ((*id).to_string(), "运行时脚本".to_string()))
        .collect();
    let ids: HashSet<String> = runtime_ids.iter().map(|s| (*s).to_string()).collect();
    let (table, warnings) = RuntimeRoutingTable::from_profile_with_runtime(
        profile, &compiled, &names, &ids, 1, true, false,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    table
}

fn new_engine(
    routing: RuntimeRoutingTable,
    sink: &MockInputSink,
    master_enabled: bool,
) -> EngineCore {
    EngineCore::new(
        Arc::new(MockClock::new()),
        Box::new(sink.clone()),
        Arc::new(routing),
        AppSettings::default(),
        master_enabled,
        7,
    )
}

fn runtime_event_of(notes: &[EngineNotification]) -> Option<(String, String, i64)> {
    notes.iter().find_map(|n| match n {
        EngineNotification::RuntimeEvent {
            macro_id,
            event,
            arg,
        } => Some((macro_id.clone(), event.clone(), *arg)),
        _ => None,
    })
}

#[test]
fn runtime_binding_forwards_mouse_events_and_never_spawns_static_task() {
    let profile = profile_with_runtime_binding(PhysicalMouseButton::X1, "rt-1");
    let routing = runtime_routing(&profile, &["rt-1"]);
    assert_eq!(
        routing
            .lookup_mouse(PhysicalMouseButton::X1)
            .unwrap()
            .runtime_macro_id
            .as_deref(),
        Some("rt-1")
    );
    assert!(routing
        .lookup_mouse(PhysicalMouseButton::X1)
        .unwrap()
        .program
        .is_none());
    let sink = MockInputSink::new();
    let mut engine = new_engine(routing, &sink, true);

    let mut notes = Vec::new();
    let down = HookEvent::mouse_button(PhysicalMouseButton::X1, true, false, false, 1_000);
    engine.handle_hook_event(&down, &mut notes);
    assert_eq!(
        runtime_event_of(&notes),
        Some(("rt-1".to_string(), "MOUSE_BUTTON_PRESSED".to_string(), 4))
    );
    assert!(
        engine.running_tasks().is_empty(),
        "运行时宏不得生成静态 IR 任务"
    );
    assert!(sink.all_actions().is_empty());

    notes.clear();
    let up = HookEvent::mouse_button(PhysicalMouseButton::X1, false, false, false, 2_000);
    engine.handle_hook_event(&up, &mut notes);
    assert_eq!(
        runtime_event_of(&notes),
        Some(("rt-1".to_string(), "MOUSE_BUTTON_RELEASED".to_string(), 4))
    );
    assert!(engine.running_tasks().is_empty());
}

#[test]
fn runtime_x2_event_arg_is_five_and_self_injected_never_triggers() {
    let profile = profile_with_runtime_binding(PhysicalMouseButton::X2, "rt-2");
    let routing = runtime_routing(&profile, &["rt-2"]);
    let sink = MockInputSink::new();
    let mut engine = new_engine(routing, &sink, true);

    let mut notes = Vec::new();
    let self_injected = HookEvent::mouse_button(PhysicalMouseButton::X2, true, true, true, 100);
    engine.handle_hook_event(&self_injected, &mut notes);
    assert!(runtime_event_of(&notes).is_none());
    assert!(notes.is_empty());

    let down = HookEvent::mouse_button(PhysicalMouseButton::X2, true, false, false, 200);
    engine.handle_hook_event(&down, &mut notes);
    assert_eq!(
        runtime_event_of(&notes),
        Some(("rt-2".to_string(), "MOUSE_BUTTON_PRESSED".to_string(), 5))
    );
}

#[test]
fn runtime_session_ledger_actions_and_emergency_stop_releases_all_inputs() {
    let profile = profile_with_runtime_binding(PhysicalMouseButton::X1, "rt-1");
    let routing = runtime_routing(&profile, &["rt-1"]);
    let sink = MockInputSink::new();
    let mut engine = new_engine(routing, &sink, true);
    let mut notes = Vec::new();

    engine.handle_control(
        EngineControlCommand::StartRuntimeSession {
            session_id: "sess-1".to_string(),
            macro_id: "rt-1".to_string(),
            macro_name: "运行时脚本".to_string(),
        },
        &mut notes,
    );
    assert_eq!(engine.running_tasks().len(), 1);
    assert_eq!(engine.running_tasks()[0].task_id, "sess-1");

    engine.handle_control(
        EngineControlCommand::RuntimeSessionActions {
            session_id: "sess-1".to_string(),
            actions: vec![
                InputAction::KeyDown {
                    key: KeyRef::named("E"),
                },
                InputAction::MouseDown {
                    button: MacroMouseButton::Left,
                },
            ],
        },
        &mut notes,
    );
    let held = engine.held_inputs();
    assert_eq!(held.keys, vec![KeyRef::named("E")]);
    assert_eq!(held.mouse_buttons, vec![MacroMouseButton::Left]);
    assert_eq!(sink.all_actions().len(), 2);
    assert!(!sink.currently_held_inputs().is_empty());

    notes.clear();
    engine.handle_control(EngineControlCommand::EmergencyStop, &mut notes);
    assert!(engine.running_tasks().is_empty());
    assert!(engine.held_inputs().keys.is_empty());
    sink.assert_no_stuck_inputs();
    // 逆序释放：先松开最后按下的鼠标左键，再松开 E
    let actions = sink.all_actions();
    assert_eq!(actions.len(), 4);
    assert_eq!(
        actions[2],
        InputAction::MouseUp {
            button: MacroMouseButton::Left
        }
    );
    assert_eq!(
        actions[3],
        InputAction::KeyUp {
            key: KeyRef::named("E")
        }
    );
    assert!(notes.iter().any(|n| matches!(
        n,
        EngineNotification::MacroRunFinished { summary }
            if summary.outcome == RunOutcome::EmergencyStopped
    )));
    let stats = engine.runtime_stats();
    assert!(!stats.master_enabled);
    assert!(stats.emergency_stopped);
}

#[test]
fn runtime_session_end_releases_remaining_ledger_and_profile_switch_cancels() {
    let profile = profile_with_runtime_binding(PhysicalMouseButton::X1, "rt-1");
    let routing = runtime_routing(&profile, &["rt-1"]);
    let sink = MockInputSink::new();
    let mut engine = new_engine(routing.clone(), &sink, true);
    let mut notes = Vec::new();

    engine.handle_control(
        EngineControlCommand::StartRuntimeSession {
            session_id: "sess-a".to_string(),
            macro_id: "rt-1".to_string(),
            macro_name: "运行时脚本".to_string(),
        },
        &mut notes,
    );
    engine.handle_control(
        EngineControlCommand::RuntimeSessionActions {
            session_id: "sess-a".to_string(),
            actions: vec![InputAction::KeyDown {
                key: KeyRef::named("W"),
            }],
        },
        &mut notes,
    );
    engine.handle_control(
        EngineControlCommand::EndRuntimeSession {
            session_id: "sess-a".to_string(),
            outcome: RunOutcome::Completed,
        },
        &mut notes,
    );
    assert!(engine.running_tasks().is_empty());
    sink.assert_no_stuck_inputs();

    // 再次启动并在按方案切换时取消释放
    engine.handle_control(
        EngineControlCommand::StartRuntimeSession {
            session_id: "sess-b".to_string(),
            macro_id: "rt-1".to_string(),
            macro_name: "运行时脚本".to_string(),
        },
        &mut notes,
    );
    engine.handle_control(
        EngineControlCommand::RuntimeSessionActions {
            session_id: "sess-b".to_string(),
            actions: vec![InputAction::MouseDown {
                button: MacroMouseButton::Right,
            }],
        },
        &mut notes,
    );
    assert!(!sink.currently_held_inputs().is_empty());
    notes.clear();
    engine.handle_control(
        EngineControlCommand::ApplyProfileSwitch {
            routing: Arc::new(routing),
            source: ProfileSwitchSource::Ui,
        },
        &mut notes,
    );
    assert!(engine.running_tasks().is_empty());
    sink.assert_no_stuck_inputs();
    assert!(notes.iter().any(|n| matches!(
        n,
        EngineNotification::MacroRunFinished { summary }
            if summary.outcome == RunOutcome::CancelledByProfileSwitch
    )));
    assert!(notes
        .iter()
        .any(|n| matches!(n, EngineNotification::ProfileChanged { .. })));
}

#[test]
fn runtime_session_rate_limit_trips_and_releases_ledger() {
    let profile = profile_with_runtime_binding(PhysicalMouseButton::X1, "rt-1");
    let routing = runtime_routing(&profile, &["rt-1"]);
    let sink = MockInputSink::new();
    let mut engine = new_engine(routing, &sink, true);
    let mut notes = Vec::new();

    engine.handle_control(
        EngineControlCommand::StartRuntimeSession {
            session_id: "sess-rate".to_string(),
            macro_id: "rt-1".to_string(),
            macro_name: "运行时脚本".to_string(),
        },
        &mut notes,
    );
    // 先按下一个键，再提交远超令牌桶容量的动作批次触发熔断。
    engine.handle_control(
        EngineControlCommand::RuntimeSessionActions {
            session_id: "sess-rate".to_string(),
            actions: vec![InputAction::KeyDown {
                key: KeyRef::named("Q"),
            }],
        },
        &mut notes,
    );
    let huge: Vec<InputAction> = (0..5_000)
        .map(|_| InputAction::MouseMoveRelative { dx: 1, dy: 1 })
        .collect();
    engine.handle_control(
        EngineControlCommand::RuntimeSessionActions {
            session_id: "sess-rate".to_string(),
            actions: huge,
        },
        &mut notes,
    );
    let stats = engine.runtime_stats();
    assert_eq!(stats.run_state, EngineRunState::RateLimited);
    assert!(!stats.master_enabled);
    assert!(engine.running_tasks().is_empty());
    sink.assert_no_stuck_inputs();
}

// ===== 阶段 0 验收修复（P0-1 附带 P2）：并发拒绝、迟到动作告警、混用绑定保留静态侧 =====

fn compiled_key_tap(name: &str) -> Arc<core_types::CompiledProgram> {
    core_types::CompiledProgram::compile(core_types::IrProgram::sequence(vec![
        core_types::IrNode::KeyTap {
            key: KeyRef::named(name),
            hold_ms: Some(10),
        },
    ]))
    .expect("compile key tap")
}

#[test]
fn concurrency_full_rejects_runtime_session_with_warning_and_late_actions_are_not_silent() {
    let profile = profile_with_runtime_binding(PhysicalMouseButton::X1, "rt-1");
    let routing = runtime_routing(&profile, &["rt-1"]);
    let sink = MockInputSink::new();
    let settings = AppSettings {
        max_concurrent_tasks: 1,
        ..AppSettings::default()
    };
    let clock = MockClock::from_millis(0);
    let mut engine = EngineCore::new(
        clock.as_clock_arc(),
        Box::new(sink.clone()),
        Arc::new(routing),
        settings,
        true,
        7,
    );
    let mut notes = Vec::new();
    engine.handle_control(
        EngineControlCommand::StartRuntimeSession {
            session_id: "sess-1".to_string(),
            macro_id: "rt-1".to_string(),
            macro_name: "运行时脚本".to_string(),
        },
        &mut notes,
    );
    assert_eq!(engine.running_tasks().len(), 1);

    // 并发已满：拒绝第二个会话并明确通知宿主（不是静默返回）。
    notes.clear();
    engine.handle_control(
        EngineControlCommand::StartRuntimeSession {
            session_id: "sess-2".to_string(),
            macro_id: "rt-1".to_string(),
            macro_name: "第二个脚本".to_string(),
        },
        &mut notes,
    );
    assert_eq!(engine.running_tasks().len(), 1);
    assert!(notes.iter().any(|n| matches!(
        n,
        EngineNotification::Log {
            level: core_types::LogLevel::Warning,
            code: Some(code),
            ..
        } if code == "LUA_RUNTIME_CONCURRENCY_FULL"
    )));
    assert!(notes.iter().any(|n| matches!(
        n,
        EngineNotification::RuntimeSessionRejected { session_id, .. } if session_id == "sess-2"
    )));

    // 被拒绝会话的迟到动作必须产生 Warning 日志，不静默丢弃。
    notes.clear();
    engine.handle_control(
        EngineControlCommand::RuntimeSessionActions {
            session_id: "sess-2".to_string(),
            actions: vec![InputAction::KeyDown {
                key: KeyRef::named("E"),
            }],
        },
        &mut notes,
    );
    assert!(sink.all_actions().is_empty());
    assert!(notes.iter().any(|n| matches!(
        n,
        EngineNotification::Log {
            level: core_types::LogLevel::Warning,
            code: Some(code),
            ..
        } if code == "LUA_RUNTIME_SESSION_MISSING"
    )));
}

#[test]
fn mixed_pair_binding_runtime_press_keeps_static_release_program() {
    let mut b = Binding::new(
        "b-mix",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::PressReleasePair,
    );
    b.on_press_macro_id = Some("rt-1".to_string());
    b.on_release_macro_id = Some("st-rel".to_string());
    b.block_original = true;
    let profile = Profile {
        id: "p-mix".to_string(),
        name: "混用方案".to_string(),
        notes: String::new(),
        order: 0,
        bindings: vec![b],
        created_at: "2026-12-30T00:00:00Z".to_string(),
        updated_at: "2026-12-30T00:00:00Z".to_string(),
        auto_switch_rule: core_types::ProfileAutoSwitchRule::default(),
        layers: Vec::new(),
    };
    let mut compiled = HashMap::new();
    compiled.insert("st-rel".to_string(), compiled_key_tap("F1"));
    let names: HashMap<String, String> = [("rt-1", "运行时脚本"), ("st-rel", "松开静态宏")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let ids: HashSet<String> = ["rt-1".to_string()].into_iter().collect();
    let (routing, warnings) = RuntimeRoutingTable::from_profile_with_runtime(
        &profile, &compiled, &names, &ids, 1, true, false,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let route = routing.lookup_mouse(PhysicalMouseButton::X1).unwrap();
    assert_eq!(route.runtime_macro_id.as_deref(), Some("rt-1"));
    assert!(route.on_press_program.is_none());
    assert!(
        route.on_release_program.is_some(),
        "混用绑定的静态 onRelease program 不得被静默吞掉"
    );

    let clock = MockClock::from_millis(0);
    let sink = MockInputSink::new();
    let mut engine = EngineCore::new(
        clock.as_clock_arc(),
        Box::new(sink.clone()),
        Arc::new(routing),
        AppSettings::default(),
        true,
        7,
    );
    let mut notes = Vec::new();
    engine.handle_hook_event(
        &HookEvent::mouse_button(PhysicalMouseButton::X1, true, false, false, 1_000),
        &mut notes,
    );
    assert_eq!(
        runtime_event_of(&notes),
        Some(("rt-1".to_string(), "MOUSE_BUTTON_PRESSED".to_string(), 4))
    );
    assert_eq!(
        engine.running_tasks().len(),
        1,
        "静态松开侧需要成对任务等待物理松开"
    );
    engine.tick(&mut notes);
    assert!(sink.all_actions().is_empty(), "按下由运行时脚本处理");

    notes.clear();
    engine.handle_hook_event(
        &HookEvent::mouse_button(PhysicalMouseButton::X1, false, false, false, 2_000),
        &mut notes,
    );
    assert_eq!(
        runtime_event_of(&notes),
        Some(("rt-1".to_string(), "MOUSE_BUTTON_RELEASED".to_string(), 4))
    );
    engine.tick(&mut notes);
    clock.advance_ms(20);
    engine.tick(&mut notes);
    let actions = sink.all_actions();
    assert!(
        actions.contains(&InputAction::KeyDown {
            key: KeyRef::named("F1")
        }),
        "静态松开宏必须执行：{actions:?}"
    );
    assert!(
        actions.contains(&InputAction::KeyUp {
            key: KeyRef::named("F1")
        }),
        "静态松开宏必须释放按键：{actions:?}"
    );
    sink.assert_no_stuck_inputs();
}

#[test]
fn mixed_pair_binding_static_press_is_kept_when_release_is_runtime() {
    let mut b = Binding::new(
        "b-mix2",
        TriggerSpec::mouse(PhysicalMouseButton::X2),
        PlaybackMode::PressReleasePair,
    );
    b.on_press_macro_id = Some("st-press".to_string());
    b.on_release_macro_id = Some("rt-1".to_string());
    b.block_original = true;
    let profile = Profile {
        id: "p-mix2".to_string(),
        name: "混用方案 2".to_string(),
        notes: String::new(),
        order: 0,
        bindings: vec![b],
        created_at: "2026-12-30T00:00:00Z".to_string(),
        updated_at: "2026-12-30T00:00:00Z".to_string(),
        auto_switch_rule: core_types::ProfileAutoSwitchRule::default(),
        layers: Vec::new(),
    };
    let mut compiled = HashMap::new();
    compiled.insert("st-press".to_string(), compiled_key_tap("F2"));
    let names: HashMap<String, String> = [("rt-1", "运行时脚本"), ("st-press", "按下静态宏")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let ids: HashSet<String> = ["rt-1".to_string()].into_iter().collect();
    let (routing, warnings) = RuntimeRoutingTable::from_profile_with_runtime(
        &profile, &compiled, &names, &ids, 1, true, false,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let route = routing.lookup_mouse(PhysicalMouseButton::X2).unwrap();
    assert_eq!(route.runtime_macro_id.as_deref(), Some("rt-1"));
    assert!(
        route.on_press_program.is_some(),
        "混用绑定的静态 onPress program 不得被静默吞掉"
    );
    assert!(route.on_release_program.is_none());

    let clock = MockClock::from_millis(0);
    let sink = MockInputSink::new();
    let mut engine = EngineCore::new(
        clock.as_clock_arc(),
        Box::new(sink.clone()),
        Arc::new(routing),
        AppSettings::default(),
        true,
        7,
    );
    let mut notes = Vec::new();
    engine.handle_hook_event(
        &HookEvent::mouse_button(PhysicalMouseButton::X2, true, false, false, 1_000),
        &mut notes,
    );
    assert_eq!(
        runtime_event_of(&notes),
        Some(("rt-1".to_string(), "MOUSE_BUTTON_PRESSED".to_string(), 5))
    );
    engine.tick(&mut notes);
    clock.advance_ms(20);
    engine.tick(&mut notes);
    let actions = sink.all_actions();
    assert!(
        actions.contains(&InputAction::KeyDown {
            key: KeyRef::named("F2")
        }),
        "静态按下宏必须执行：{actions:?}"
    );
    assert!(actions.contains(&InputAction::KeyUp {
        key: KeyRef::named("F2")
    }));
    sink.assert_no_stuck_inputs();

    notes.clear();
    engine.handle_hook_event(
        &HookEvent::mouse_button(PhysicalMouseButton::X2, false, false, false, 2_000),
        &mut notes,
    );
    assert_eq!(
        runtime_event_of(&notes),
        Some(("rt-1".to_string(), "MOUSE_BUTTON_RELEASED".to_string(), 5))
    );
    engine.tick(&mut notes);
    assert!(engine.running_tasks().is_empty());
    sink.assert_no_stuck_inputs();
}
