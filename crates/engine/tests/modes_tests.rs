mod common;

use core_types::{
    AppSettings, EngineControlCommand, InputAction, IrNode, MacroMouseButton, PhysicalMouseButton,
    PlaybackMode, RunOutcome,
};

use common::*;

#[test]
fn hold_repeat_cancels_2000ms_sleep_and_releases_immediately() {
    let b = mouse_binding(
        "b1",
        PhysicalMouseButton::X1,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        delay(2000),
        md(MacroMouseButton::Right),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.advance_ms(1000);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert!(h.engine.held_inputs().mouse_buttons.is_empty());
    assert_eq!(h.outcomes(), vec![RunOutcome::CancelledByRelease]);
    h.advance_ms(5000);
    assert!(!h.actions().iter().any(|a| matches!(
        a,
        InputAction::MouseDown {
            button: MacroMouseButton::Right
        }
    )));
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn hold_repeat_session_ledger_persists_across_rounds_and_dedups() {
    let mut b = mouse_binding(
        "b1",
        PhysicalMouseButton::X1,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    b.repeat_interval_ms = 10;
    b.interval_includes_body_delay = true;
    let prog = seq(vec![kd("LCTRL")]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.advance_ms(10);
    h.advance_ms(10);
    // 已跑 3 轮：账本跨轮保持不释放，且同键不重复加项
    let lctrl_downs = h
        .actions()
        .iter()
        .filter(|a| matches!(a, InputAction::KeyDown { key } if key == &named("LCTRL")))
        .count();
    assert_eq!(lctrl_downs, 3);
    let lctrl_ups_before = h
        .actions()
        .iter()
        .filter(|a| matches!(a, InputAction::KeyUp { key } if key == &named("LCTRL")))
        .count();
    assert_eq!(lctrl_ups_before, 0);
    assert_eq!(h.held_key_names(), vec!["LCTRL"]);
    assert_eq!(h.engine.running_tasks()[0].round_count, 3);

    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    let lctrl_ups_after = h
        .actions()
        .iter()
        .filter(|a| matches!(a, InputAction::KeyUp { key } if key == &named("LCTRL")))
        .count();
    assert_eq!(lctrl_ups_after, 1, "会话账本逆序释放同键只发一次 key_up");
    h.sink.assert_no_stuck_inputs();
}

fn count_left_downs(h: &Harness) -> usize {
    h.actions()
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

#[test]
fn hold_repeat_interval_includes_body_delay_true_chains_immediately() {
    let mut b = mouse_binding(
        "b1",
        PhysicalMouseButton::X1,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    b.repeat_interval_ms = 20;
    b.interval_includes_body_delay = true;
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        delay(30),
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(count_left_downs(&h), 1);
    // 正文 30ms > 间隔 20ms：t=30ms 完成第 1 轮后下一唤醒截止 = 30ms（立即到期，仅让出一次 tick）
    h.advance_ms(30);
    assert_eq!(h.engine.next_deadline_micros(), Some(h.clock.now_micros()));
    h.tick();
    assert_eq!(
        count_left_downs(&h),
        2,
        "正文超间隔时立即衔接第 2 轮而不额外等 20ms"
    );
    h.mouse(PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn hold_repeat_interval_excludes_body_delay_waits_interval_after_end() {
    let mut b = mouse_binding(
        "b1",
        PhysicalMouseButton::X1,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    b.repeat_interval_ms = 20;
    b.interval_includes_body_delay = false;
    let prog = seq(vec![
        md(MacroMouseButton::Left),
        delay(30),
        mu(MacroMouseButton::Left),
    ]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.advance_ms(30);
    assert_eq!(count_left_downs(&h), 1, "正文结束后需再等 20ms");
    assert_eq!(
        h.engine.next_deadline_micros(),
        Some(h.clock.now_micros() + 20_000)
    );
    h.tick();
    assert_eq!(count_left_downs(&h), 1);
    h.advance_ms(19);
    assert_eq!(count_left_downs(&h), 1);
    h.advance_ms(1);
    assert_eq!(count_left_downs(&h), 2);
    h.mouse(PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn hold_repeat_keyboard_auto_repeat_does_not_create_duplicate_sessions() {
    let b = key_binding(
        "bk",
        "F8",
        false,
        false,
        false,
        false,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    let prog = seq(vec![kd("A"), delay(100)]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    let f8 = vk_of("F8");
    h.key(f8, true);
    h.key(f8, true);
    h.key(f8, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.key(f8, false);
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn toggle_ignores_auto_repeat_and_first_release_stops_on_second_press() {
    let b = key_binding(
        "bt",
        "F6",
        false,
        false,
        false,
        false,
        PlaybackMode::Toggle,
        "m1",
    );
    let prog = seq(vec![kd("LALT"), delay(40)]);
    let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
    let f6 = vk_of("F6");
    h.key(f6, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    // 按住期间系统自动重复 KeyDown：忽略，不停止
    h.key(f6, true);
    h.key(f6, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    // 第一次物理松开：不停止
    h.key(f6, false);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.advance_ms(40);
    assert_eq!(
        h.held_key_names(),
        vec!["LALT"],
        "轮间跨轮账本保持 ALT 按住"
    );
    // 第二次独立按下沿：停止并释放账本
    h.key(f6, true);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert!(h.engine.held_inputs().keys.is_empty());
    assert_eq!(h.outcomes(), vec![RunOutcome::StoppedByUser]);
    h.key(f6, false);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn toggle_stops_and_releases_on_profile_switch_master_off_emergency() {
    for cmd in [
        EngineControlCommand::SetMasterEnabled { enabled: false },
        EngineControlCommand::EmergencyStop,
    ] {
        let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::Toggle, "m1");
        let prog = seq(vec![kd("LCTRL"), delay(500)]);
        let mut h = Harness::simple(vec![("m1", prog)], vec![b]);
        h.mouse(PhysicalMouseButton::X1, true);
        h.mouse(PhysicalMouseButton::X1, false);
        assert_eq!(h.engine.running_tasks().len(), 1);
        h.control(cmd);
        assert_eq!(h.engine.running_tasks().len(), 0);
        h.sink.assert_no_stuck_inputs();
    }

    // 切方案停 toggle
    let b1 = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::Toggle, "m1");
    let b2 = mouse_binding("b2", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m2");
    let p1 = profile("p1", vec![b1]);
    let p2 = profile("p2", vec![b2]);
    let mut h = Harness::new(
        vec![
            ("m1", seq(vec![kd("LCTRL"), delay(500)])),
            ("m2", seq(vec![mu(MacroMouseButton::Left)])),
        ],
        vec![p1.clone(), p2.clone()],
        "p1",
        AppSettings::default(),
        true,
        1,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.running_tasks().len(), 1);
    let routing2 = h.build_routing(&p2, 2);
    h.control(EngineControlCommand::ApplyProfileSwitch {
        routing: routing2,
        source: core_types::ProfileSwitchSource::Ui,
    });
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn pair_transfers_press_ledger_and_release_macro_explicitly_releases() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, Some("mp"), Some("mr"));
    let mp = seq(vec![kd("LCTRL")]);
    let mr = seq(vec![kd("C"), delay(10), ku("C"), ku("LCTRL")]);
    let mut h = Harness::simple(vec![("mp", mp), ("mr", mr)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    // 按下宏自然结束不自动释放账本
    assert_eq!(h.held_key_names(), vec!["LCTRL"]);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.advance_ms(200);
    assert_eq!(
        h.held_key_names(),
        vec!["LCTRL"],
        "按下结束后跨时间保持按住"
    );

    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.held_key_names(), vec!["C", "LCTRL"]);
    h.advance_ms(10);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    let lctrl_up_count = h
        .actions()
        .iter()
        .filter(|a| matches!(a, InputAction::KeyUp { key } if key == &named("LCTRL")))
        .count();
    assert_eq!(lctrl_up_count, 1, "松开宏已显式松开 LCTRL，兜底不重复发送");
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn pair_fallback_releases_when_release_macro_forgets_release() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, Some("mp"), Some("mr"));
    let mp = seq(vec![kd("LCTRL"), kd("LSHIFT")]);
    let mr = seq(vec![
        md(MacroMouseButton::Right),
        delay(5),
        mu(MacroMouseButton::Right),
    ]);
    let mut h = Harness::simple(vec![("mp", mp), ("mr", mr)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(
        h.engine.running_tasks().len(),
        1,
        "松开宏有 5ms 保持，会话仍计 1"
    );
    assert_eq!(h.held_key_names(), vec!["LCTRL", "LSHIFT"]);
    h.advance_ms(5);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn pair_release_during_press_sleep_cancels_press_remaining_steps() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, Some("mp"), Some("mr"));
    let mp = seq(vec![kd("LCTRL"), delay(2000), kd("A")]);
    let mr = seq(vec![kd("D"), delay(10), ku("D")]);
    let mut h = Harness::simple(vec![("mp", mp), ("mr", mr)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.advance_ms(100);
    assert_eq!(h.held_key_names(), vec!["LCTRL"]);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.held_key_names(), vec!["D", "LCTRL"]);
    h.advance_ms(10);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    h.advance_ms(3000);
    assert!(!h
        .actions()
        .iter()
        .any(|a| matches!(a, InputAction::KeyDown { key } if key == &named("A"))));
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn pair_with_no_release_program_releases_ledger_on_physical_release() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, Some("mp"), None);
    let mp = seq(vec![kd("F8"), delay(500), ku("F8")]);
    let mut h = Harness::simple(vec![("mp", mp)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.held_key_names(), vec!["F8"]);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn toggle_ignores_duplicate_mouse_down_while_physically_held() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::Toggle, "m1");
    let mut h = Harness::simple(vec![("m1", seq(vec![kd("A"), delay(100)]))], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.running_tasks().len(), 1, "toggle 忽略鼠标首次松开");
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn pair_idle_waiting_release_has_no_deadline_and_keeps_session_count() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, None, Some("mr"));
    let mr = seq(vec![mu(MacroMouseButton::Left)]);
    let mut h = Harness::simple(vec![("mr", mr)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.engine.runtime_stats().active_task_count, 1);
    assert_eq!(
        h.engine.next_deadline_micros(),
        None,
        "空闲等待物理松开的 Pair 不应有定时器空唤醒"
    );
    h.advance_ms(10_000);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.running_tasks().len(), 0);
}

#[test]
fn pair_new_press_cancels_previous_unfinished_pair_session() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, Some("mp"), Some("mr"));
    let mp = seq(vec![kd("LCTRL")]);
    let mr = seq(vec![delay(1000)]);
    let mut h = Harness::simple(vec![("mp", mp), ("mr", mr)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.mouse(PhysicalMouseButton::X1, true);
    // 旧的 Releasing 会话被取消释放，再启动新会话
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.held_key_names(), vec!["LCTRL"]);
    h.control(EngineControlCommand::EmergencyStop);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn pair_release_macro_failure_or_cancel_still_releases_session_ledger() {
    let b = pair_binding("bp", PhysicalMouseButton::X1, Some("mp"), Some("mr"));
    let mp = seq(vec![kd("LCTRL")]);
    let mr = seq(vec![kd("D"), delay(500), ku("D")]);
    let mut h = Harness::simple(vec![("mp", mp), ("mr", mr)], vec![b]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.held_key_names(), vec!["D", "LCTRL"]);
    h.control(EngineControlCommand::SetMasterEnabled { enabled: false });
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(h.held_key_names(), Vec::<String>::new());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn fairness_512_step_slice_lets_small_task_finish_amid_50000_loop() {
    let big_b = mouse_binding("big", PhysicalMouseButton::X1, PlaybackMode::OnPress, "big");
    let small_b = mouse_binding(
        "small",
        PhysicalMouseButton::X2,
        PlaybackMode::OnPress,
        "small",
    );
    let big = IrNode::RepeatTimes {
        count: 50_000,
        steps: vec![IrNode::MouseMoveRelative { dx: 1, dy: 1 }],
    };
    let small = seq(vec![
        delay(5),
        IrNode::MouseClick {
            button: MacroMouseButton::Left,
            hold_ms: Some(2),
        },
    ]);
    let settings = AppSettings {
        max_input_events_per_second: 100_000,
        ..Default::default()
    };
    let mut h = Harness::new(
        vec![("big", big), ("small", small)],
        vec![profile("p1", vec![big_b, small_b])],
        "p1",
        settings,
        true,
        7,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    // 单次 tick 时间片预算 512 条基础指令后必须让出
    let first_moves = h
        .actions()
        .iter()
        .filter(|a| matches!(a, InputAction::MouseMoveRelative { .. }))
        .count();
    assert_eq!(first_moves, 512, "首次唤醒时间片必须恰好执行 512 条后让出");

    h.mouse(PhysicalMouseButton::X2, true);
    // 分步推进到 7ms：让大循环多次让出调度，小任务在 5ms Delay + 2ms hold 后正常完成
    for _ in 0..7 {
        h.advance_ms(1);
    }
    let small_up_done = h.actions().iter().any(|a| {
        matches!(
            a,
            InputAction::MouseUp {
                button: MacroMouseButton::Left
            }
        )
    });
    assert!(small_up_done, "50,000 步大循环不得饿死小延迟任务");
    assert_eq!(
        h.engine.running_tasks().len(),
        1,
        "大循环尚未跑完但小任务已完成"
    );
    assert_eq!(h.engine.running_tasks()[0].task_id, "big");
}
