mod common;

use common::*;
use core_types::{
    AppSettings, EngineControlCommand, InputAction, PhysicalMouseButton, PlaybackMode,
    ProfileSwitchSource,
};

fn press_release_program() -> core_types::IrNode {
    // 对应 XMBC `{PRESS}e{WAITMS:310}{RELEASE}e`
    seq(vec![kd("E"), delay(310), ku("E")])
}

#[test]
fn press_release_key_down_wait_key_up_executes_in_order_without_stuck_key() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let mut h = Harness::simple(vec![("m", press_release_program())], vec![b]);

    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.actions(), vec![InputAction::KeyDown { key: named("E") }]);
    assert_eq!(h.held_key_names(), vec!["E"]);

    h.advance_ms(309);
    assert_eq!(h.actions().len(), 1, "310ms 未到前不得提前松开 E");
    assert_eq!(h.held_key_names(), vec!["E"]);

    h.advance_ms(1);
    assert_eq!(
        h.actions(),
        vec![
            InputAction::KeyDown { key: named("E") },
            InputAction::KeyUp { key: named("E") },
        ]
    );
    assert!(h.held_key_names().is_empty());
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.advance_ms(500);
    assert_eq!(h.actions().len(), 2, "结束后不得有重复或残留动作");
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn emergency_stop_during_press_release_hold_releases_held_key() {
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let mut h = Harness::simple(vec![("m", press_release_program())], vec![b]);

    h.mouse(PhysicalMouseButton::X1, true);
    h.advance_ms(50);
    assert_eq!(h.held_key_names(), vec!["E"]);
    assert_eq!(h.actions(), vec![InputAction::KeyDown { key: named("E") }]);

    h.control(EngineControlCommand::EmergencyStop);
    assert!(h.held_key_names().is_empty(), "急停必须释放按住中的 E");
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert_eq!(
        h.actions().last(),
        Some(&InputAction::KeyUp { key: named("E") })
    );
    h.advance_ms(1000);
    assert_eq!(h.actions().len(), 2, "急停后不得继续原宏剩余步骤");
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn stop_task_and_profile_switch_during_press_release_hold_release_held_key() {
    // StopTask 停止任务
    let b = mouse_binding("b1", PhysicalMouseButton::X1, PlaybackMode::OnPress, "m");
    let mut h = Harness::simple(vec![("m", press_release_program())], vec![b.clone()]);
    h.mouse(PhysicalMouseButton::X1, true);
    h.advance_ms(50);
    assert_eq!(h.held_key_names(), vec!["E"]);
    h.control(EngineControlCommand::StopTask {
        task_id: "b1".to_string(),
    });
    assert!(h.held_key_names().is_empty(), "停止任务必须释放按住中的 E");
    assert_eq!(
        h.actions().last(),
        Some(&InputAction::KeyUp { key: named("E") })
    );
    assert_eq!(h.engine.running_tasks().len(), 0);
    h.sink.assert_no_stuck_inputs();

    // 切方案释放旧世代账本
    let p1 = profile("p1", vec![b]);
    let p2 = profile("p2", vec![]);
    let mut h2 = Harness::new(
        vec![("m", press_release_program())],
        vec![p1],
        "p1",
        AppSettings::default(),
        true,
        1,
    );
    h2.mouse(PhysicalMouseButton::X1, true);
    h2.advance_ms(50);
    assert_eq!(h2.held_key_names(), vec!["E"]);
    let routing2 = h2.build_routing(&p2, 2);
    h2.control(EngineControlCommand::ApplyProfileSwitch {
        routing: routing2,
        source: ProfileSwitchSource::Ui,
    });
    assert!(h2.held_key_names().is_empty(), "切方案必须释放按住中的 E");
    assert_eq!(
        h2.actions().last(),
        Some(&InputAction::KeyUp { key: named("E") })
    );
    assert_eq!(h2.engine.running_tasks().len(), 0);
    h2.sink.assert_no_stuck_inputs();
}
