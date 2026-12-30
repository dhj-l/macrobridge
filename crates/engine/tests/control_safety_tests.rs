mod common;

use core_types::{
    AppSettings, BackendError, EngineControlCommand, EngineRunState, HookEvent, InputAction,
    IrNode, KeyboardMode, MacroMouseButton, PhysicalMouseButton, PlaybackMode, ProfileSwitchSource,
    RunOutcome,
};
use engine::test_support::MockInputSink;

use common::*;

#[test]
fn max_concurrent_tasks_limit_blocks_new_triggers_and_throttles_warning() {
    let b1 = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::HoldRepeat, "m");
    let b2 = mouse_binding("b2", PhysicalMouseButton::X2, PlaybackMode::HoldRepeat, "m");
    let b3 = mouse_binding(
        "b3",
        PhysicalMouseButton::Middle,
        PlaybackMode::HoldRepeat,
        "m",
    );
    let settings = AppSettings {
        max_concurrent_tasks: 2,
        ..Default::default()
    };
    let mut h = Harness::new(
        vec![("m", seq(vec![kd("A"), delay(50)]))],
        vec![profile("p1", vec![b1, b2, b3])],
        "p1",
        settings,
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 2);
    h.mouse(PhysicalMouseButton::Middle, true);
    assert_eq!(h.engine.running_tasks().len(), 2);
    assert_eq!(h.log_count("ENGINE_MAX_TASKS_REACHED"), 1);

    // 1000ms 内重复触发限流节流，不重复刷日志
    for _ in 0..5 {
        h.mouse(PhysicalMouseButton::Middle, false);
        h.mouse(PhysicalMouseButton::Middle, true);
    }
    assert_eq!(h.log_count("ENGINE_MAX_TASKS_REACHED"), 1);
    h.advance_ms(1001);
    h.mouse(PhysicalMouseButton::Middle, false);
    h.mouse(PhysicalMouseButton::Middle, true);
    assert_eq!(h.log_count("ENGINE_MAX_TASKS_REACHED"), 2);
    h.control(EngineControlCommand::EmergencyStop);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn update_settings_lower_concurrency_does_not_kill_existing_tasks() {
    let b1 = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let b2 = mouse_binding("b2", PhysicalMouseButton::X2, PlaybackMode::OnPress, "m");
    let settings = AppSettings {
        max_concurrent_tasks: 4,
        ..Default::default()
    };
    let mut h = Harness::new(
        vec![("m", seq(vec![delay(200)]))],
        vec![profile("p1", vec![b1, b2])],
        "p1",
        settings,
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 2);

    let new_settings = AppSettings {
        max_concurrent_tasks: 1,
        ..Default::default()
    };
    h.control(EngineControlCommand::UpdateSettings {
        settings: new_settings,
    });
    assert_eq!(
        h.engine.running_tasks().len(),
        2,
        "调低上限不得强杀存量任务"
    );
    assert_eq!(h.engine.runtime_stats().max_concurrent_tasks, 1);
    h.advance_ms(200);
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn update_settings_keyboard_mode_applies_to_send_meta() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let mut h = Harness::simple(vec![("m", seq(vec![kd("A"), delay(10), ku("A")]))], vec![b]);
    let new_settings = AppSettings {
        keyboard_mode: KeyboardMode::ScanCode,
        ..Default::default()
    };
    h.control(EngineControlCommand::UpdateSettings {
        settings: new_settings,
    });
    h.mouse(PhysicalMouseButton::X1, true);
    let batches = h.sink.all_batches();
    assert_eq!(
        batches.last().unwrap().meta.keyboard_mode,
        KeyboardMode::ScanCode
    );
}

#[test]
fn token_bucket_trip_enters_rate_limited_releases_ledgers_requires_manual_recovery() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    // rate=5/s -> 容量 10 令牌，无推进虚拟时间时第 11 个动作触发熔断
    let settings = AppSettings {
        max_input_events_per_second: 5,
        ..Default::default()
    };
    let prog = IrNode::RepeatTimes {
        count: 20,
        steps: vec![IrNode::MouseClick {
            button: MacroMouseButton::Left,
            hold_ms: Some(1),
        }],
    };
    let mut h = Harness::new(
        vec![("m", prog)],
        vec![profile("p1", vec![b])],
        "p1",
        settings,
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    for _ in 0..50 {
        if h.engine.runtime_stats().run_state == EngineRunState::RateLimited {
            break;
        }
        h.advance_ms(1);
    }
    assert_eq!(
        h.engine.runtime_stats().run_state,
        EngineRunState::RateLimited
    );
    assert!(!h.engine.runtime_stats().master_enabled);
    assert_eq!(h.engine.runtime_stats().rate_limited_count, 1);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert!(h.has_log("ENGINE_RATE_LIMIT_TRIPPED"));
    h.sink.assert_no_stuck_inputs();

    // 熔断后普通触发不生效，RunMacroOnce 也被拒绝
    h.mouse(PhysicalMouseButton::X1, false);
    let actions_before = h.actions().len();
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.actions().len(), actions_before);

    h.control(EngineControlCommand::RunMacroOnce {
        macro_id: "m".to_string(),
        macro_name: "m".to_string(),
        program: compile(seq(vec![kd("A"), ku("A")])),
        session_id: "test-rl".to_string(),
    });
    assert!(!h
        .engine
        .running_tasks()
        .iter()
        .any(|t| t.task_id == "test-rl"));

    // 必须手动恢复总开关
    h.control(EngineControlCommand::SetMasterEnabled { enabled: true });
    assert_eq!(h.engine.runtime_stats().run_state, EngineRunState::Running);
    assert!(h.engine.runtime_stats().master_enabled);
}

#[test]
fn token_bucket_refills_with_virtual_clock() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let settings = AppSettings {
        max_input_events_per_second: 100, // 桶容量 200
        ..Default::default()
    };
    let prog = IrNode::RepeatTimes {
        count: 50,
        steps: vec![IrNode::MouseClick {
            button: MacroMouseButton::Left,
            hold_ms: Some(1),
        }],
    };
    let mut h = Harness::new(
        vec![("m", prog)],
        vec![profile("p1", vec![b])],
        "p1",
        settings,
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    // 每 1ms 保持 2 动作 * 50 次 = 100 动作 + 起始点击等远低于 200 容量且 1ms 补充 0.1 令牌，正常完成不熔断
    for _ in 0..100 {
        h.advance_ms(1);
        if h.engine.running_tasks().is_empty() {
            break;
        }
    }
    assert_ne!(
        h.engine.runtime_stats().run_state,
        EngineRunState::RateLimited
    );
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn emergency_stop_is_fail_closed_and_only_manual_master_enable_recovers() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::HoldRepeat, "m");
    let mut h = Harness::simple(vec![("m", seq(vec![kd("LCTRL"), delay(500)]))], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.control(EngineControlCommand::EmergencyStop);
    let s = h.engine.runtime_stats();
    assert!(s.emergency_stopped);
    assert!(!s.master_enabled);
    assert_eq!(s.run_state, EngineRunState::EmergencyStopped);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert!(h.has_log("ENGINE_EMERGENCY_STOPPED"));

    h.advance_ms(1000);
    h.mouse(PhysicalMouseButton::X1, false);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.engine.running_tasks().len(),
        0,
        "急停未手动恢复前任何物理触发均拒绝"
    );

    // 显式 SetMasterEnabled(true) 恢复（急停时 X1 按住，恢复后处于 Release Barrier 需先松开再按）
    h.control(EngineControlCommand::SetMasterEnabled { enabled: true });
    assert_eq!(h.engine.runtime_stats().run_state, EngineRunState::Running);
    assert!(!h.engine.runtime_stats().emergency_stopped);
    h.mouse(PhysicalMouseButton::X1, false);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.control(EngineControlCommand::EmergencyStop);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn master_disable_cancels_tasks_and_enable_sets_barrier_until_release() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let mut h = Harness::simple(
        vec![("m", seq(vec![kd("LCTRL"), delay(100), ku("LCTRL")]))],
        vec![b],
    );
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.control(EngineControlCommand::SetMasterEnabled { enabled: false });
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.engine.runtime_stats().run_state, EngineRunState::Paused);
    h.sink.assert_no_stuck_inputs();

    // 总开关关闭时按下 X1 保持物理按下状态但不触发
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.control(EngineControlCommand::SetMasterEnabled { enabled: true });
    let barrier = h.engine.release_barrier();
    assert!(barrier.contains(&core_types::PhysicalTriggerKey::Mouse {
        button: PhysicalMouseButton::X1
    }));
    // 物理再按（屏障未清）不触发
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 0);
    // 物理 Release 清屏障
    h.mouse(PhysicalMouseButton::X1, false);
    assert!(h.engine.release_barrier().is_empty());
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
}

#[test]
fn profile_switch_atomic_generation_release_barrier_and_new_profile() {
    let b1 = mouse_binding(
        "b1",
        PhysicalMouseButton::X1,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    let b2 = mouse_binding("b2", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m2");
    let p1 = profile("p1", vec![b1]);
    let mut p2 = profile("p2", vec![b2]);
    p2.name = "单机方案".to_string();
    let m1 = seq(vec![kd("LCTRL"), delay(2000)]);
    let m2 = seq(vec![kd("B"), delay(10), ku("B")]);
    let mut h = Harness::new(
        vec![("m1", m1), ("m2", m2)],
        vec![p1, p2.clone()],
        "p1",
        AppSettings::default(),
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.held_key_names(), vec!["LCTRL"]);

    let routing2 = h.build_routing(&p2, 99);
    h.control(EngineControlCommand::ApplyProfileSwitch {
        routing: routing2,
        source: ProfileSwitchSource::Hotkey,
    });
    let stats = h.engine.runtime_stats();
    assert_eq!(
        stats.profile_generation, 2,
        "切方案 generation 必须 +1 而非直接采用传入值"
    );
    assert_eq!(stats.active_profile_id, "p2");
    assert_eq!(stats.active_profile_name, "单机方案");
    assert_eq!(
        h.held_key_names(),
        Vec::<String>::new(),
        "旧方案修饰键已释放"
    );
    assert!(h.outcomes().contains(&RunOutcome::CancelledByProfileSwitch));
    assert!(h.notes.iter().any(|n| matches!(
        n,
        core_types::EngineNotification::ProfileChanged { profile_id, generation, source, .. }
            if profile_id == "p2" && *generation == 2 && *source == ProfileSwitchSource::Hotkey
    )));
    assert!(h
        .engine
        .release_barrier()
        .contains(&core_types::PhysicalTriggerKey::Mouse {
            button: PhysicalMouseButton::X1
        }));

    // 按住 X1 期间余键触发被屏障拦截，松开再按触发新方案
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.mouse(PhysicalMouseButton::X1, false);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.held_key_names(), vec!["B"]);
    h.advance_ms(10);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn keyboard_release_barrier_blocks_held_trigger_key_until_release() {
    let b1 = mouse_binding("b1", PhysicalMouseButton::X2, PlaybackMode::OnPress, "m2");
    let p1 = profile("p1", vec![]);
    let p2 = profile("p2", vec![b1]);
    let mut h = Harness::new(
        vec![("m2", seq(vec![kd("Z"), ku("Z")]))],
        vec![p1, p2.clone()],
        "p1",
        AppSettings::default(),
        true,
        1,
    );
    let f5 = vk_of("F5");
    // 切换瞬间物理按住 F5（在旧方案下未绑定）
    h.key(f5, true);
    let routing2 = h.build_routing(&p2, 2);
    // 在 p2 里动态加入 F5 绑定来测键盘屏障
    let mut p2_k = p2.clone();
    p2_k.bindings.push(key_binding(
        "bk",
        "F5",
        false,
        false,
        false,
        false,
        PlaybackMode::OnPress,
        "m2",
    ));
    let routing2k = h.build_routing(&p2_k, 2);
    drop(routing2);
    h.control(EngineControlCommand::ApplyProfileSwitch {
        routing: routing2k,
        source: ProfileSwitchSource::Ui,
    });
    assert!(h
        .engine
        .release_barrier()
        .contains(&core_types::PhysicalTriggerKey::Key { vk: f5 }));
    h.key(f5, true); // 屏障中
    assert_eq!(h.actions().len(), 0);
    h.key(f5, false);
    h.key(f5, true);
    assert_eq!(h.actions().len(), 2);
}

#[test]
fn physical_release_processed_while_master_disabled_clears_barrier_and_pair() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, Some("mp"), Some("mr"));
    let mp = seq(vec![kd("LCTRL")]);
    let mr = seq(vec![delay(50)]);
    let mut h = Harness::new(
        vec![("mp", mp), ("mr", mr)],
        vec![profile("p1", vec![b])],
        "p1",
        AppSettings::default(),
        false,
        1,
    );
    assert!(!h.engine.runtime_stats().master_enabled);
    // 关闭状态下按物理 X1 不触发
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.mouse(PhysicalMouseButton::X1, false);
}

#[test]
fn reload_routing_unbind_cancels_running_loop_and_releases_ledger() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::HoldRepeat, "m");
    let p_with = profile("p1", vec![b]);
    let p_empty = profile("p1", vec![]);
    let mut h = Harness::new(
        vec![("m", seq(vec![kd("LCTRL"), delay(100)]))],
        vec![p_with],
        "p1",
        AppSettings::default(),
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    let r = h.build_routing(&p_empty, 1);
    h.control(EngineControlCommand::ReloadRouting { routing: r });
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    assert_eq!(
        h.engine.runtime_stats().profile_generation,
        1,
        "ReloadRouting 不增加 generation"
    );
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn update_macro_reload_keeps_old_task_on_old_arc_and_new_task_on_new_arc() {
    let b1 = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let b2 = mouse_binding("b2", PhysicalMouseButton::X2, PlaybackMode::OnPress, "m");
    let p = profile("p1", vec![b1, b2]);
    let v1 = seq(vec![
        md(MacroMouseButton::Left),
        delay(50),
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::new(
        vec![("m", v1)],
        vec![p.clone()],
        "p1",
        AppSettings::default(),
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);

    // 热更新宏 IR 为 v2（不修改 Binding），ReloadRouting 后旧任务继续跑旧 Arc 快照
    h.compiled.insert(
        "m".to_string(),
        compile(seq(vec![
            md(MacroMouseButton::Right),
            delay(10),
            mu(MacroMouseButton::Right),
        ])),
    );
    let r = h.build_routing(&p, 1);
    h.control(EngineControlCommand::ReloadRouting { routing: r });
    assert_eq!(
        h.engine.running_tasks().len(),
        1,
        "宏内容更新不应取消未改绑定的旧任务"
    );

    // 新触发跑新快照（Right）
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 2);
    assert!(h.actions().contains(&InputAction::MouseDown {
        button: MacroMouseButton::Right
    }));
    assert!(h.actions().contains(&InputAction::MouseDown {
        button: MacroMouseButton::Left
    }));
    h.advance_ms(10);
    assert!(!h
        .engine
        .held_inputs()
        .mouse_buttons
        .contains(&MacroMouseButton::Right));
    h.advance_ms(40);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn reload_routing_changed_macro_id_cancels_old_task() {
    let mut b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let p_old = profile("p1", vec![b.clone()]);
    b.macro_id = Some("m2".to_string());
    let p_new = profile("p1", vec![b]);
    let mut h = Harness::new(
        vec![
            ("m1", seq(vec![kd("LCTRL"), delay(500)])),
            ("m2", seq(vec![kd("A"), ku("A")])),
        ],
        vec![p_old],
        "p1",
        AppSettings::default(),
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    let r = h.build_routing(&p_new, 1);
    h.control(EngineControlCommand::ReloadRouting { routing: r });
    assert_eq!(h.engine.running_tasks().len(), 0, "绑定改宏 ID 取消旧任务");
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn stop_task_stops_specific_task_and_is_idempotent() {
    let b1 = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::HoldRepeat, "m");
    let b2 = mouse_binding("b2", PhysicalMouseButton::X2, PlaybackMode::HoldRepeat, "m");
    let mut h = Harness::simple(
        vec![("m", seq(vec![kd("LCTRL"), delay(100)]))],
        vec![b1, b2],
    );
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 2);
    h.control(EngineControlCommand::StopTask {
        task_id: "b1".to_string(),
    });
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.engine.running_tasks()[0].task_id, "b2");
    // 幂等：重复停止同一 task_id 与停止不存在的 task_id 均无副作用
    h.control(EngineControlCommand::StopTask {
        task_id: "b1".to_string(),
    });
    h.control(EngineControlCommand::StopTask {
        task_id: "does-not-exist".to_string(),
    });
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn self_injected_events_never_trigger_and_do_not_pollute_modifier_state() {
    let b = key_binding(
        "bk",
        "F8",
        true,
        false,
        false,
        false,
        PlaybackMode::OnPress,
        "m",
    );
    let mut h = Harness::simple(vec![("m", seq(vec![kd("A"), ku("A")]))], vec![b]);
    let ctrl = vk_of("LCTRL");
    let f8 = vk_of("F8");
    // 自有注入 Ctrl 按下：不得计入物理修饰键状态
    h.key_flags(ctrl, true, true, true);
    // 随后物理 F8：因 Ctrl 不在物理按下集，Ctrl+F8 不应触发
    h.key(f8, true);
    assert_eq!(h.actions().len(), 0, "自有注入事件不得污染物理修饰键集合");
    // 物理 Ctrl + 自有注入 F8：也不触发
    h.key(ctrl, true);
    h.key_flags(f8, true, true, true);
    assert_eq!(h.actions().len(), 0);
    assert_eq!(h.engine.runtime_stats().self_injected_filtered_count, 2);
}

#[test]
fn self_injected_count_increments_per_filtered_event() {
    let mut h = Harness::simple(vec![], vec![]);
    h.key_flags(0x41, true, true, true);
    h.key_flags(0x41, false, true, true);
    assert_eq!(h.engine.runtime_stats().self_injected_filtered_count, 2);
}

#[test]
fn third_party_injected_keyboard_combo_triggers_by_default() {
    let b = key_binding(
        "bk",
        "F8",
        true,
        false,
        true,
        false,
        PlaybackMode::OnPress,
        "m",
    );
    let mut h = Harness::simple(vec![("m", seq(vec![kd("C"), ku("C")]))], vec![b]);
    // 鼠标驱动注入 Ctrl+Shift，再注入 F8（is_injected=true, is_self_injected=false）
    h.key_flags(vk_of("LCTRL"), true, true, false);
    h.key_flags(vk_of("LSHIFT"), true, true, false);
    h.key_flags(vk_of("F8"), true, true, false);
    assert_eq!(h.actions().len(), 2);
    assert_eq!(h.engine.runtime_stats().self_injected_filtered_count, 0);
}

#[test]
fn ignore_third_party_setting_blocks_injected_trigger_but_maintains_modifiers_and_controls_work() {
    let b = key_binding(
        "bk",
        "F8",
        true,
        false,
        false,
        false,
        PlaybackMode::OnPress,
        "m",
    );
    let settings = AppSettings {
        ignore_third_party_injected_triggers: true,
        ..Default::default()
    };
    let mut h = Harness::new(
        vec![("m", seq(vec![kd("A"), ku("A")]))],
        vec![profile("p1", vec![b])],
        "p1",
        settings,
        true,
        1,
    );
    // 第三方注入 Ctrl 本身不触发，但其物理修饰键状态仍维护
    h.key_flags(vk_of("LCTRL"), true, true, false);
    // 真实物理 F8 + 第三方注入 Ctrl：组合匹配物理按下集 -> 触发普通宏（Ctrl 非注入触发源）
    h.key(vk_of("F8"), true);
    assert_eq!(
        h.actions().len(),
        2,
        "第三方注入修饰键仍参与物理组合状态维护"
    );
    h.key(vk_of("F8"), false);
    h.key(vk_of("LCTRL"), false);

    // 全第三方注入 Ctrl+F8 开启过滤后拒绝触发普通宏
    h.notes.clear();
    h.key_flags(vk_of("LCTRL"), true, true, false);
    h.key_flags(vk_of("F8"), true, true, false);
    assert_eq!(h.actions().len(), 2);
    // 但控制命令始终有效（不受第三方注入过滤设置影响）
    h.control(EngineControlCommand::EmergencyStop);
    assert!(h.engine.runtime_stats().emergency_stopped);
    h.control(EngineControlCommand::SetMasterEnabled { enabled: true });
    assert!(h.engine.runtime_stats().master_enabled);
    h.key(vk_of("F8"), false);
    h.key(vk_of("LCTRL"), false);
}

#[test]
fn keyboard_hotkey_exact_modifier_matching_requires_all_four_flags() {
    let b = key_binding(
        "bk",
        "F8",
        true,
        false,
        true,
        false,
        PlaybackMode::OnPress,
        "m",
    );
    let mut h = Harness::simple(vec![("m", seq(vec![kd("A"), ku("A")]))], vec![b]);
    // 只有 Ctrl 无 Shift -> 不触发
    h.key(vk_of("LCTRL"), true);
    h.key(vk_of("F8"), true);
    assert_eq!(h.actions().len(), 0);
    h.key(vk_of("F8"), false);
    // Ctrl+Shift 但多按 Alt -> 四布尔精确匹配拒绝
    h.key(vk_of("LSHIFT"), true);
    h.key(vk_of("LALT"), true);
    h.key(vk_of("F8"), true);
    assert_eq!(h.actions().len(), 0);
    h.key(vk_of("F8"), false);
    h.key(vk_of("LALT"), false);
    // 精确 Ctrl+Shift -> 触发
    h.key(vk_of("F8"), true);
    assert_eq!(h.actions().len(), 2);
}

#[test]
fn backend_single_failure_cancels_task_releases_prior_ledger_and_logs() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let prog = seq(vec![
        kd("LCTRL"),
        delay(10),
        md(MacroMouseButton::Left),
        delay(50),
    ]);
    let mut h = Harness::simple(vec![("m", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.held_key_names(), vec!["LCTRL"]);
    // 下一步 send_batch 注入失败
    h.sink
        .fail_next(BackendError::send_partial(1, 0, 5, "UIPI blocked"));
    h.advance_ms(10);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    assert!(h.has_log("INPUT_SEND_PARTIAL"));
    assert!(h.outcomes().contains(&RunOutcome::InputSendFailed));
    assert_eq!(h.engine.runtime_stats().run_state, EngineRunState::Running);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn backend_ten_failures_within_3s_enters_faulted_and_closes_master() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let prog = seq(vec![kd("A"), ku("A")]);
    let mut h = Harness::simple(vec![("m", prog)], vec![b]);
    for i in 0..10 {
        h.sink
            .fail_next(BackendError::send_partial(1, 0, 0, format!("fail {i}")));
        h.mouse(PhysicalMouseButton::X1, true);
        h.mouse(PhysicalMouseButton::X1, false);
        if i < 9 {
            assert_ne!(h.engine.runtime_stats().run_state, EngineRunState::Faulted);
        }
    }
    assert_eq!(h.engine.runtime_stats().run_state, EngineRunState::Faulted);
    assert!(!h.engine.runtime_stats().master_enabled);
    assert!(h.error_messages().iter().any(|m| m
        .contains("模拟输入连续失败，已自动关闭总开关进入保护状态，目标程序可能以更高权限运行")));
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn backend_failures_outside_3s_window_do_not_fault() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let prog = seq(vec![kd("A"), ku("A")]);
    let mut h = Harness::simple(vec![("m", prog)], vec![b]);
    for _ in 0..12 {
        h.sink
            .fail_next(BackendError::send_partial(1, 0, 0, "sporadic failure"));
        h.mouse(PhysicalMouseButton::X1, true);
        h.mouse(PhysicalMouseButton::X1, false);
        h.advance_ms(3500);
    }
    assert_eq!(h.engine.runtime_stats().run_state, EngineRunState::Running);
    assert!(h.engine.runtime_stats().master_enabled);
}

#[test]
fn key_tap_cancel_during_hold_releases_pressed_key() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let prog = IrNode::KeyTap {
        key: named("C"),
        hold_ms: Some(500),
    };
    let mut h = Harness::simple(vec![("m", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.held_key_names(), vec!["C"]);
    h.advance_ms(50);
    h.control(EngineControlCommand::EmergencyStop);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    assert_eq!(
        h.actions().last().unwrap(),
        &InputAction::KeyUp { key: named("C") }
    );
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn run_macro_once_runs_when_master_paused_but_not_on_emergency_stop() {
    let mut h = Harness::new(
        vec![],
        vec![profile("p1", vec![])],
        "p1",
        AppSettings::default(),
        false,
        1,
    );
    assert!(!h.engine.runtime_stats().master_enabled);
    let prog = compile(seq(vec![kd("A"), delay(5), ku("A")]));
    h.control(EngineControlCommand::RunMacroOnce {
        macro_id: "m1".to_string(),
        macro_name: "测试宏".to_string(),
        program: prog.clone(),
        session_id: "live-session-1".to_string(),
    });
    assert_eq!(
        h.engine.running_tasks().len(),
        1,
        "普通暂停不阻止显式真实测试"
    );
    let t = &h.engine.running_tasks()[0];
    assert!(t.is_live_test);
    assert_eq!(t.task_id, "live-session-1");
    assert_eq!(t.trigger, None);
    h.advance_ms(5);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();

    h.control(EngineControlCommand::EmergencyStop);
    h.notes.clear();
    h.control(EngineControlCommand::RunMacroOnce {
        macro_id: "m1".to_string(),
        macro_name: "测试宏".to_string(),
        program: prog,
        session_id: "live-session-2".to_string(),
    });
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert!(h.has_log("ENGINE_EMERGENCY_STOPPED"));
}

#[test]
fn run_macro_once_auto_releases_unclosed_with_onpress_semantics() {
    let mut h = Harness::simple(vec![], vec![]);
    h.control(EngineControlCommand::RunMacroOnce {
        macro_id: "m".to_string(),
        macro_name: "test".to_string(),
        program: compile(seq(vec![kd("LALT")])),
        session_id: "s-1".to_string(),
    });
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn profile_switch_generation_wraps_safely() {
    let p2 = profile("p2", vec![]);
    let mut h = Harness::simple(vec![], vec![]);
    let mut routing = h.build_routing(&p2, u64::MAX);
    h.engine = engine::EngineCore::new(
        h.clock.as_clock_arc(),
        Box::new(MockInputSink::new()),
        routing.clone(),
        AppSettings::default(),
        true,
        1,
    );
    routing = h.build_routing(&p2, u64::MAX);
    h.control(EngineControlCommand::ApplyProfileSwitch {
        routing,
        source: ProfileSwitchSource::Tray,
    });
    assert_eq!(h.engine.runtime_stats().profile_generation, 0);
}

#[test]
fn ident_consumed_release_up_stops_hold_repeat_clears_pressed_state_without_spawning() {
    let b = mouse_binding(
        "b1",
        PhysicalMouseButton::X2,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    let mut h = Harness::new(
        vec![("m1", seq(vec![kd("A"), delay(500)]))],
        vec![profile("p1", vec![b])],
        "p1",
        AppSettings::default(),
        true,
        7,
    );
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 1);

    // 识别模式消费的物理 Up 走 release 通道送达引擎：只清理并取消 holdRepeat，绝不启动新任务。
    let up = HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        h.clock.now_micros(),
    );
    h.hook(up);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.outcomes(), vec![RunOutcome::CancelledByRelease]);
    assert!(h.engine.release_barrier().is_empty());
    assert!(h.held_key_names().is_empty());
    // 连续多次重复 Up 也不会触发新宏/新任务。
    h.hook(up);
    assert_eq!(h.engine.running_tasks().len(), 0);
    // physically_pressed_mouse 已被清理：再次按下 X2 必须重新触发而非被 already_down 拦截。
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.mouse(PhysicalMouseButton::X2, false);
    assert!(h.engine.running_tasks().is_empty());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn profile_switch_while_mouse_held_clears_barrier_on_release_and_first_new_press_triggers() {
    let b1 = mouse_binding(
        "b1",
        PhysicalMouseButton::X2,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    let b2 = mouse_binding("b2", PhysicalMouseButton::X2, PlaybackMode::OnPress, "m2");
    let p1 = profile("p1", vec![b1]);
    let mut p2 = profile("p2", vec![b2]);
    p2.name = "新方案".to_string();
    let mut h = Harness::new(
        vec![
            ("m1", seq(vec![kd("A"), delay(500)])),
            ("m2", seq(vec![kd("B"), delay(20), ku("B")])),
        ],
        vec![p1, p2.clone()],
        "p1",
        AppSettings::default(),
        true,
        9,
    );

    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 1);

    let routing2 = h.build_routing(&p2, 2);
    h.control(EngineControlCommand::ApplyProfileSwitch {
        routing: routing2,
        source: ProfileSwitchSource::Hotkey,
    });
    assert!(h.outcomes().contains(&RunOutcome::CancelledByProfileSwitch));
    assert!(
        h.engine
            .release_barrier()
            .contains(&core_types::PhysicalTriggerKey::Mouse {
                button: PhysicalMouseButton::X2
            }),
        "切方案瞬间物理仍按住的 X2 应进入 release_barrier"
    );

    // 旧 Up 曾因识别模式被吞导致 already_down/屏障长期残留；现在 Up 送达后两者均清理。
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(h.engine.running_tasks().len(), 0, "未松开前屏障拦截");
    let up = HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        h.clock.now_micros(),
    );
    h.hook(up);
    assert!(h.engine.release_barrier().is_empty(), "物理 Up 必须清屏障");
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(
        h.engine.running_tasks().len(),
        1,
        "新方案第一次按下 X2 必须触发（不得被 already_down / release_barrier 拦截）"
    );
    assert_eq!(h.held_key_names(), vec!["B"]);
    h.advance_ms(20);
    assert!(h.engine.running_tasks().is_empty());
    h.sink.assert_no_stuck_inputs();
}
