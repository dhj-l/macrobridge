mod common;

use core_types::{
    AppSettings, EngineControlCommand, EngineRunState, InputAction, IrNode, KeyRef, MacroEngine,
    MacroMouseButton, PhysicalMouseButton, PlaybackMode, RetriggerPolicy,
};

use common::*;

#[test]
fn engine_core_is_send_for_dedicated_engine_thread() {
    fn assert_send<T: Send>() {}
    assert_send::<engine::EngineCore>();
}

#[test]
fn initial_state_matches_master_enabled() {
    let h_on = Harness::new(
        vec![],
        vec![profile("p1", vec![])],
        "p1",
        AppSettings::default(),
        true,
        42,
    );
    assert_eq!(
        h_on.engine.runtime_stats().run_state,
        EngineRunState::Running
    );
    assert!(h_on.engine.runtime_stats().master_enabled);
    assert_eq!(h_on.engine.running_tasks().len(), 0);

    let h_off = Harness::new(
        vec![],
        vec![profile("p1", vec![])],
        "p1",
        AppSettings::default(),
        false,
        42,
    );
    assert_eq!(
        h_off.engine.runtime_stats().run_state,
        EngineRunState::Paused
    );
    assert!(!h_off.engine.runtime_stats().master_enabled);
}

#[test]
fn on_press_runs_timeline_and_completes() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        delay(10),
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.actions().len(), 1);
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.engine.runtime_stats().active_task_count, 1);
    h.mouse(PhysicalMouseButton::X1, false);
    h.advance_ms(9);
    assert_eq!(h.actions().len(), 1);
    h.advance_ms(1);
    assert_eq!(h.actions().len(), 2);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.engine.runtime_stats().active_task_count, 0);
    assert_eq!(h.outcomes(), vec![core_types::RunOutcome::Completed]);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn on_press_key_tap_expands_with_default_and_explicit_hold() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        IrNode::KeyTap {
            key: named("a"),
            hold_ms: None,
        },
        IrNode::KeyTap {
            key: named("B"),
            hold_ms: Some(25),
        },
    ]);
    let settings = AppSettings {
        click_hold_ms: 15,
        ..Default::default()
    };
    let mut h = Harness::new(
        vec![("m1", prog)],
        vec![profile("p1", vec![b])],
        "p1",
        settings,
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.actions(),
        vec![InputAction::KeyDown {
            key: KeyRef::named("A")
        }]
    );
    h.advance_ms(14);
    assert_eq!(h.actions().len(), 1);
    h.advance_ms(1);
    assert_eq!(
        &h.actions()[1..],
        &[
            InputAction::KeyUp {
                key: KeyRef::named("A")
            },
            InputAction::KeyDown {
                key: KeyRef::named("B")
            },
        ]
    );
    h.advance_ms(25);
    assert_eq!(h.actions().len(), 4);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn on_press_mouse_click_expands_with_hold() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = IrNode::MouseClick {
        button: MacroMouseButton::Right,
        hold_ms: Some(30),
    };
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.actions(),
        vec![InputAction::MouseDown {
            button: MacroMouseButton::Right
        }]
    );
    h.advance_ms(29);
    assert_eq!(h.actions().len(), 1);
    h.advance_ms(1);
    assert_eq!(h.actions().len(), 2);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn on_press_end_auto_releases_unclosed_inputs_and_warns() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        kd("LCTRL"),
        kd("A"),
        md(MacroMouseButton::Left),
        mu(MacroMouseButton::Left),
        delay(5),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.held_key_names(), vec!["A", "LCTRL"]);
    h.advance_ms(5);
    assert!(h.engine.held_inputs().keys.is_empty());
    assert_eq!(h.engine.running_tasks().len(), 0);
    let actions = h.actions();
    let last_two = &actions[actions.len() - 2..];
    assert_eq!(
        last_two,
        &[
            InputAction::KeyUp { key: named("A") },
            InputAction::KeyUp {
                key: named("LCTRL")
            },
        ]
    );
    assert!(h
        .warning_messages()
        .iter()
        .any(|m| m.contains("宏结束时存在未松开输入，已自动兜底释放")));
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn on_press_ignore_if_running_ignores_second_press() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        delay(50),
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X1, false);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.actions().len(), 1);
    h.advance_ms(50);
    assert_eq!(h.actions().len(), 2);
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn on_press_restart_cancels_and_releases_old_then_starts_new() {
    let mut b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    b.retrigger_policy = RetriggerPolicy::Restart;
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        delay(50),
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.actions().len(), 1);
    h.mouse(PhysicalMouseButton::X1, false);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        &h.actions()[1..],
        &[
            InputAction::MouseUp {
                button: MacroMouseButton::Left
            },
            InputAction::MouseDown {
                button: MacroMouseButton::Left
            },
        ]
    );
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.advance_ms(50);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn on_press_scan_code_key_ref_passed_through_unchanged() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let sc = KeyRef::scan_code(222, false);
    let prog = seq(vec![
        IrNode::KeyDown { key: sc.clone() },
        delay(10),
        IrNode::KeyUp { key: sc.clone() },
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.actions()[0],
        InputAction::KeyDown {
            key: KeyRef::scan_code(222, false)
        }
    );
    assert_eq!(h.held_key_names(), vec!["SC(222)"]);
    h.advance_ms(10);
    assert_eq!(
        h.actions()[1],
        InputAction::KeyUp {
            key: KeyRef::scan_code(222, false)
        }
    );
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn type_text_splits_unicode_chars_and_never_logs_plaintext() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let secret = "机密Token123🙂";
    let prog = IrNode::TypeText {
        text: secret.to_string(),
    };
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    let chars: Vec<char> = h
        .actions()
        .iter()
        .filter_map(|a| match a {
            InputAction::TypeChar { ch } => Some(*ch),
            _ => None,
        })
        .collect();
    assert_eq!(chars, secret.chars().collect::<Vec<_>>());
    assert_eq!(h.actions().len(), secret.chars().count());
    for n in &h.notes {
        let dbg = format!("{n:?}");
        assert!(!dbg.contains("机密Token"));
        assert!(!dbg.contains(secret));
    }
}

#[test]
fn release_modifiers_releases_only_held_modifiers() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        kd("LCTRL"),
        kd("A"),
        kd("LSHIFT"),
        IrNode::ReleaseModifiers,
        delay(50),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.held_key_names(), vec!["A"]);
    assert!(h.actions().contains(&InputAction::KeyUp {
        key: named("LCTRL")
    }));
    assert!(h.actions().contains(&InputAction::KeyUp {
        key: named("LSHIFT")
    }));
    h.control(EngineControlCommand::EmergencyStop);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn delay_zero_yields_cooperatively_without_spinning() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        delay(0),
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.actions().len(), 1);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.tick();
    assert_eq!(h.actions().len(), 2);
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn repeat_times_nested_counter_frames_execute_exact_count() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = IrNode::RepeatTimes {
        count: 100,
        steps: vec![IrNode::RepeatTimes {
            count: 100,
            steps: vec![IrNode::MouseMoveRelative { dx: 1, dy: 2 }],
        }],
    };
    let compiled = compile(prog.clone());
    assert!(compiled.node_count < 10, "repeat_times 不得展开为巨型 AST");
    let settings = AppSettings {
        max_input_events_per_second: 100_000,
        ..Default::default()
    };
    let mut h = Harness::new(
        vec![("m1", prog)],
        vec![profile("p1", vec![b])],
        "p1",
        settings,
        true,
        42,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    for _ in 0..100 {
        h.tick();
    }
    let moves = h
        .actions()
        .iter()
        .filter(|a| matches!(a, InputAction::MouseMoveRelative { .. }))
        .count();
    assert_eq!(moves, 10_000);
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn repeat_times_of_empty_steps_does_not_spin_forever() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = IrNode::RepeatTimes {
        count: 100_000,
        steps: vec![IrNode::Sequence { steps: vec![] }],
    };
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    for _ in 0..100 {
        h.tick();
        if h.engine.running_tasks().is_empty() {
            break;
        }
    }
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn deep_sequence_nesting_runs_without_recursion() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let mut node = md(MacroMouseButton::Middle);
    for _ in 0..60 {
        node = IrNode::Sequence { steps: vec![node] };
    }
    let mut h = Harness::simple(vec![("m1", node)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.actions(),
        vec![
            InputAction::MouseDown {
                button: MacroMouseButton::Middle
            },
            InputAction::MouseUp {
                button: MacroMouseButton::Middle
            },
        ]
    );
    assert_eq!(h.engine.running_tasks().len(), 0);
}

fn random_waits(seed: u64, rounds: usize, max_ms: u32) -> Vec<u64> {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        IrNode::RandomDelayMs { min_ms: 10, max_ms },
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::new(
        vec![("m1", prog)],
        vec![profile("p1", vec![b])],
        "p1",
        AppSettings::default(),
        true,
        seed,
    );
    let mut waits = Vec::new();
    for _ in 0..rounds {
        h.mouse(PhysicalMouseButton::X1, true);
        let mut waited = 0u64;
        while !h.engine.running_tasks().is_empty() && waited <= u64::from(max_ms) + 10 {
            h.advance_ms(1);
            waited += 1;
        }
        assert!(
            waited >= 10 && waited <= u64::from(max_ms) + 1,
            "等待 {waited} 不在范围内"
        );
        waits.push(waited);
        h.mouse(PhysicalMouseButton::X1, false);
    }
    waits
}

#[test]
fn random_delay_same_seed_deterministic_and_in_range() {
    assert_eq!(random_waits(1234, 10, 200), random_waits(1234, 10, 200));
}

#[test]
fn random_delay_different_seeds_differ_over_sequence() {
    assert_ne!(random_waits(1, 8, 1000), random_waits(999_999, 8, 1000));
}

#[test]
fn empty_sequence_on_press_completes_immediately_cleanly() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let mut h = Harness::simple(vec![("m1", seq(vec![]))], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.actions().len(), 0);
    assert_eq!(h.outcomes(), vec![core_types::RunOutcome::Completed]);
}

#[test]
fn running_task_dto_reports_fields_and_counts() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![kd("A"), delay(50), ku("A"), delay(50), ku("A")]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.advance_ms(20);
    let tasks = h.engine.running_tasks();
    assert_eq!(tasks.len(), 1);
    let t = &tasks[0];
    assert_eq!(t.task_id, "b1");
    assert_eq!(t.macro_id.as_deref(), Some("m1"));
    assert_eq!(t.profile_id, "p1");
    assert_eq!(t.mode, PlaybackMode::OnPress);
    assert_eq!(t.elapsed_ms, 20);
    assert!(t.step_count >= 2);
    assert!(!t.is_live_test);
    assert_eq!(h.engine.runtime_stats().active_task_count, 1);
}

#[test]
fn launch_app_emits_notification_without_input_or_blocking_and_continues() {
    use core_types::{EngineNotification, LaunchStyle};
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m1");
    let prog = seq(vec![
        IrNode::LaunchApp {
            path: r"C:\Tools\App.exe".to_string(),
            style: LaunchStyle::Maximized,
        },
        delay(5),
        IrNode::KeyTap {
            key: named("A"),
            hold_ms: Some(10),
        },
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    // 引擎绝不生成任何输入动作，只在同一 tick 发出宿主通知并继续调度后续节点（不阻塞、不睡眠）。
    assert!(h.actions().is_empty());
    let launches: Vec<(String, Option<String>, String, LaunchStyle)> = h
        .notes
        .iter()
        .filter_map(|n| match n {
            EngineNotification::LaunchAppRequested {
                task_id,
                macro_id,
                path,
                style,
            } => Some((task_id.clone(), macro_id.clone(), path.clone(), *style)),
            _ => None,
        })
        .collect();
    assert_eq!(
        launches,
        vec![(
            "b1".to_string(),
            Some("m1".to_string()),
            r"C:\Tools\App.exe".to_string(),
            LaunchStyle::Maximized
        )]
    );
    assert_eq!(h.engine.running_tasks().len(), 1);
    // 后续节点照常执行：5ms 延迟到期后继续点击 A 键
    h.advance_ms(4);
    assert!(h.actions().is_empty());
    h.advance_ms(1);
    assert_eq!(
        h.actions(),
        vec![InputAction::KeyDown {
            key: KeyRef::named("A")
        }]
    );
    h.advance_ms(10);
    assert_eq!(
        &h.actions()[1..],
        &[InputAction::KeyUp {
            key: KeyRef::named("A")
        }]
    );
    h.sink.assert_no_stuck_inputs();
}
