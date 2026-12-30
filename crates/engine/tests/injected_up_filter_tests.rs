mod common;

use common::*;
use core_types::{
    AppSettings, HookEvent, MacroMouseButton, PhysicalMouseButton, PlaybackMode, RunOutcome,
};

fn hold_repeat_mouse_harness(ignore_third_party: bool) -> Harness {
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
    let settings = AppSettings {
        ignore_third_party_injected_triggers: ignore_third_party,
        ..Default::default()
    };
    Harness::new(
        vec![("m1", prog)],
        vec![profile("p1", vec![b])],
        "p1",
        settings,
        true,
        42,
    )
}

fn injected_mouse_up(h: &Harness, button: PhysicalMouseButton) -> HookEvent {
    HookEvent::mouse_button(button, false, true, false, h.clock.now_micros())
}

#[test]
fn ignore_third_party_injected_on_mouse_up_does_not_cancel_physical_hold_repeat() {
    let mut h = hold_repeat_mouse_harness(true);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.advance_ms(100);

    // 第三方注入的假松开：不得打断物理按住的 holdRepeat，也不得提前释放账本。
    h.hook(injected_mouse_up(&h, PhysicalMouseButton::X1));
    assert_eq!(
        h.engine.running_tasks().len(),
        1,
        "第三方注入 Up 不得取消物理 holdRepeat"
    );
    assert!(
        !h.engine.held_inputs().mouse_buttons.is_empty(),
        "不得提前释放账本"
    );
    assert!(h.outcomes().is_empty());

    // 随后真实物理 Up 立即取消并释放。
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert!(h.engine.held_inputs().mouse_buttons.is_empty());
    assert_eq!(h.outcomes(), vec![RunOutcome::CancelledByRelease]);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn ignore_third_party_injected_on_keyboard_up_does_not_cancel_physical_hold_repeat() {
    let b = key_binding(
        "kb1",
        "F8",
        false,
        false,
        false,
        false,
        PlaybackMode::HoldRepeat,
        "m1",
    );
    let prog = seq(vec![kd("LCTRL")]);
    let settings = AppSettings {
        ignore_third_party_injected_triggers: true,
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
    let vk = vk_of("F8");
    h.key(vk, true);
    assert_eq!(h.engine.running_tasks().len(), 1);

    h.key_flags(vk, false, true, false); // 第三方注入 KeyUp
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.held_key_names(), vec!["LCTRL"]);

    h.key(vk, false); // 真实物理 KeyUp
    assert_eq!(h.engine.running_tasks().len(), 0);
    assert!(h.held_key_names().is_empty());
    assert_eq!(h.outcomes(), vec![RunOutcome::CancelledByRelease]);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn ignore_third_party_injected_off_keeps_original_injected_up_cancel_behavior() {
    let mut h = hold_repeat_mouse_harness(false);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.running_tasks().len(), 1);

    h.hook(injected_mouse_up(&h, PhysicalMouseButton::X1));
    assert_eq!(
        h.engine.running_tasks().len(),
        0,
        "选项关闭时保持原行为：第三方注入 Up 照常取消"
    );
    assert!(h.engine.held_inputs().mouse_buttons.is_empty());
    assert_eq!(h.outcomes(), vec![RunOutcome::CancelledByRelease]);
    h.sink.assert_no_stuck_inputs();
}
