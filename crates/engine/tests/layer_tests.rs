mod common;

use core_types::{
    AppSettings, Binding, EngineControlCommand, InputAction, IrNode, PhysicalMouseButton,
    PhysicalTriggerKey, PlaybackMode, Profile, ProfileLayer, ProfileSwitchSource, RunOutcome,
    TriggerSpec,
};

use common::*;

fn layer(id: &str, name: &str, hold: PhysicalMouseButton, bindings: Vec<Binding>) -> ProfileLayer {
    ProfileLayer {
        id: id.to_string(),
        name: name.to_string(),
        hold_trigger: TriggerSpec::mouse(hold),
        bindings,
        created_at: "2026-12-30T00:00:00Z".to_string(),
        updated_at: "2026-12-30T00:00:00Z".to_string(),
    }
}

fn profile_with_layers(id: &str, bindings: Vec<Binding>, layers: Vec<ProfileLayer>) -> Profile {
    let mut p = profile(id, bindings);
    p.layers = layers;
    p
}

fn key_down_count(h: &Harness, key_name: &str) -> usize {
    let target = named(key_name);
    h.actions()
        .iter()
        .filter(|a| matches!(a, InputAction::KeyDown { key } if *key == target))
        .count()
}

fn tap(name: &str) -> IrNode {
    seq(vec![kd(name), ku(name)])
}

#[test]
fn layer_overlay_overrides_base_and_falls_back_without_stuck_inputs() {
    let base_x2 = mouse_binding(
        "b-base-x2",
        PhysicalMouseButton::X2,
        PlaybackMode::OnPress,
        "m-base",
    );
    let base_mid = mouse_binding(
        "b-base-mid",
        PhysicalMouseButton::Middle,
        PlaybackMode::OnPress,
        "m-mid",
    );
    let layer_x2 = mouse_binding(
        "b-layer-x2",
        PhysicalMouseButton::X2,
        PlaybackMode::OnPress,
        "m-layer",
    );
    let p = profile_with_layers(
        "p1",
        vec![base_x2, base_mid],
        vec![layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_x2],
        )],
    );
    let mut h = Harness::new(
        vec![
            ("m-base", tap("A")),
            ("m-mid", tap("B")),
            ("m-layer", tap("C")),
        ],
        vec![p],
        "p1",
        AppSettings::default(),
        true,
        42,
    );

    // 按住层触发键 X1：激活层，不产生宏任务
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.engine.runtime_stats().active_layer_id.as_deref(),
        Some("l1")
    );
    assert_eq!(
        h.engine.runtime_stats().active_layer_name.as_deref(),
        Some("Fn 层")
    );
    assert!(h.engine.running_tasks().is_empty());

    // 层内覆盖：X2 执行层内宏 C
    h.mouse(PhysicalMouseButton::X2, true);
    h.mouse(PhysicalMouseButton::X2, false);
    assert_eq!(key_down_count(&h, "C"), 1);
    assert_eq!(key_down_count(&h, "A"), 0);

    // 层未覆盖：Middle 回退基础绑定 B
    h.mouse(PhysicalMouseButton::Middle, true);
    h.mouse(PhysicalMouseButton::Middle, false);
    assert_eq!(key_down_count(&h, "B"), 1);

    // 松开层触发键：恢复基础绑定，X2 执行基础宏 A
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.runtime_stats().active_layer_id, None);
    h.mouse(PhysicalMouseButton::X2, true);
    h.mouse(PhysicalMouseButton::X2, false);
    assert_eq!(key_down_count(&h, "A"), 1);
    assert_eq!(key_down_count(&h, "C"), 1);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn layer_hold_repeat_release_cancels_layer_task_and_keeps_base_task() {
    let base_long = mouse_binding(
        "b-base",
        PhysicalMouseButton::Middle,
        PlaybackMode::OnPress,
        "m-base-long",
    );
    let layer_hold = mouse_binding(
        "b-layer-hold",
        PhysicalMouseButton::X2,
        PlaybackMode::HoldRepeat,
        "m-hold",
    );
    let p = profile_with_layers(
        "p1",
        vec![base_long],
        vec![layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_hold],
        )],
    );
    let mut h = Harness::new(
        vec![
            ("m-base-long", seq(vec![kd("Q"), delay(3000), ku("Q")])),
            ("m-hold", seq(vec![kd("W"), delay(5000), ku("W")])),
        ],
        vec![p],
        "p1",
        AppSettings::default(),
        true,
        42,
    );

    // 先启动基础层长任务（持有 Q）
    h.mouse(PhysicalMouseButton::Middle, true);
    h.mouse(PhysicalMouseButton::Middle, false);
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.engine.running_tasks()[0].layer_id, None);

    // 激活层并按住 X2 启动层内 holdRepeat（持有 W）
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X2, true);
    h.advance_ms(50);
    let tasks = h.engine.running_tasks();
    assert_eq!(tasks.len(), 2);
    let layer_task = tasks.iter().find(|t| t.layer_id.as_deref() == Some("l1"));
    assert!(layer_task.is_some(), "层内任务必须记录 layerId");
    assert_eq!(h.held_key_names(), vec!["Q", "W"]);

    // X2 仍按住时松开层触发键：仅取消层内 holdRepeat 并释放 W，基础任务继续持有 Q
    h.mouse(PhysicalMouseButton::X1, false);
    assert_eq!(h.engine.runtime_stats().active_layer_id, None);
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.engine.running_tasks()[0].layer_id, None);
    assert_eq!(h.held_key_names(), vec!["Q"]);
    assert!(h.outcomes().contains(&RunOutcome::CancelledByRelease));

    // 基础任务自然完成后释放 Q
    h.advance_ms(4000);
    assert!(h.engine.running_tasks().is_empty());
    assert!(h.engine.held_inputs().keys.is_empty());
    h.mouse(PhysicalMouseButton::X2, false);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn layer_release_sets_release_barrier_until_held_keys_release() {
    let base_x2 = mouse_binding(
        "b-base-x2",
        PhysicalMouseButton::X2,
        PlaybackMode::OnPress,
        "m-base",
    );
    let layer_x2 = mouse_binding(
        "b-layer-x2",
        PhysicalMouseButton::X2,
        PlaybackMode::OnPress,
        "m-layer",
    );
    let p = profile_with_layers(
        "p1",
        vec![base_x2],
        vec![layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_x2],
        )],
    );
    let mut h = Harness::new(
        vec![("m-base", tap("A")), ("m-layer", tap("C"))],
        vec![p],
        "p1",
        AppSettings::default(),
        true,
        42,
    );

    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(key_down_count(&h, "C"), 1);

    // 松开层触发键时 X2 仍按住：进入释放屏障，X2 在松开前不得触发基础绑定
    h.mouse(PhysicalMouseButton::X1, false);
    assert!(h
        .engine
        .release_barrier()
        .contains(&PhysicalTriggerKey::Mouse {
            button: PhysicalMouseButton::X2
        }));
    h.mouse(PhysicalMouseButton::X2, true); // 重复 Down 不触发
    assert_eq!(key_down_count(&h, "A"), 0);
    h.mouse(PhysicalMouseButton::X2, false);
    assert!(!h
        .engine
        .release_barrier()
        .contains(&PhysicalTriggerKey::Mouse {
            button: PhysicalMouseButton::X2
        }));

    // 物理松开后再次按下才触发基础绑定
    h.mouse(PhysicalMouseButton::X2, true);
    h.mouse(PhysicalMouseButton::X2, false);
    assert_eq!(key_down_count(&h, "A"), 1);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn layer_toggle_stops_on_second_press_and_on_layer_release() {
    let base_mid = mouse_binding(
        "b-base-mid",
        PhysicalMouseButton::Middle,
        PlaybackMode::OnPress,
        "m-base",
    );
    let layer_toggle = mouse_binding(
        "b-layer-toggle",
        PhysicalMouseButton::Middle,
        PlaybackMode::Toggle,
        "m-toggle",
    );
    let p = profile_with_layers(
        "p1",
        vec![base_mid],
        vec![layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_toggle],
        )],
    );
    let mut h = Harness::new(
        vec![
            ("m-base", tap("A")),
            ("m-toggle", seq(vec![kd("T"), ku("T")])),
        ],
        vec![p],
        "p1",
        AppSettings::default(),
        true,
        42,
    );

    h.mouse(PhysicalMouseButton::X1, true);
    // 层内 toggle：按一次启动（不再命中基础 OnPress）
    h.mouse(PhysicalMouseButton::Middle, true);
    h.mouse(PhysicalMouseButton::Middle, false);
    assert_eq!(h.engine.running_tasks().len(), 1);
    assert_eq!(h.engine.running_tasks()[0].layer_id.as_deref(), Some("l1"));
    assert_eq!(key_down_count(&h, "A"), 0);
    h.advance_ms(30);
    // 再按一次关闭层内 toggle
    h.mouse(PhysicalMouseButton::Middle, true);
    h.mouse(PhysicalMouseButton::Middle, false);
    assert!(h.engine.running_tasks().is_empty());

    // 第三次按下重新开启，松开层触发键时被取消并释放账本
    h.mouse(PhysicalMouseButton::Middle, true);
    h.mouse(PhysicalMouseButton::Middle, false);
    assert_eq!(h.engine.running_tasks().len(), 1);
    h.mouse(PhysicalMouseButton::X1, false);
    assert!(h.engine.running_tasks().is_empty());
    assert!(h.engine.held_inputs().keys.is_empty());
    assert!(
        h.outcomes()
            .iter()
            .filter(|o| **o == RunOutcome::CancelledByRelease)
            .count()
            >= 1
    );

    // 松开后 Middle 恢复基础绑定
    h.mouse(PhysicalMouseButton::Middle, true);
    h.mouse(PhysicalMouseButton::Middle, false);
    assert_eq!(key_down_count(&h, "A"), 1);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn layer_state_cleared_by_profile_switch_emergency_and_master_off() {
    let layer_hold = mouse_binding(
        "b-layer-hold",
        PhysicalMouseButton::X2,
        PlaybackMode::HoldRepeat,
        "m-hold",
    );
    let p1 = profile_with_layers(
        "p1",
        vec![mouse_binding(
            "b-base",
            PhysicalMouseButton::Middle,
            PlaybackMode::OnPress,
            "m-base",
        )],
        vec![layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_hold],
        )],
    );
    let p2 = profile("p2", Vec::new());
    let mut h = Harness::new(
        vec![
            ("m-base", tap("A")),
            ("m-hold", seq(vec![kd("W"), delay(5000), ku("W")])),
        ],
        vec![p1.clone(), p2.clone()],
        "p1",
        AppSettings::default(),
        true,
        42,
    );

    // 1) 切方案清空层状态并安全释放层内任务
    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(
        h.engine.runtime_stats().active_layer_id.as_deref(),
        Some("l1")
    );
    assert_eq!(h.engine.running_tasks().len(), 1);
    let gen_before = h.engine.runtime_stats().profile_generation;
    let routing_p2 = h.build_routing(&p2, gen_before + 1);
    h.control(EngineControlCommand::ApplyProfileSwitch {
        routing: routing_p2,
        source: ProfileSwitchSource::Ui,
    });
    let stats = h.engine.runtime_stats();
    assert_eq!(stats.active_profile_id, "p2");
    assert_eq!(stats.active_layer_id, None);
    assert_eq!(stats.active_layer_name, None);
    assert_eq!(stats.profile_generation, gen_before + 1);
    assert!(h.engine.running_tasks().is_empty());
    assert!(h.engine.held_inputs().keys.is_empty());
    h.mouse(PhysicalMouseButton::X1, false);
    h.mouse(PhysicalMouseButton::X2, false);

    // 切回 p1 继续测试总开关与急停
    let gen_p2 = h.engine.runtime_stats().profile_generation;
    let routing_p1 = h.build_routing(&p1, gen_p2 + 1);
    h.control(EngineControlCommand::ApplyProfileSwitch {
        routing: routing_p1,
        source: ProfileSwitchSource::Ui,
    });
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.engine.runtime_stats().active_layer_id.as_deref(),
        Some("l1")
    );

    // 2) 关闭总开关清空层状态
    h.control(EngineControlCommand::SetMasterEnabled { enabled: false });
    assert_eq!(h.engine.runtime_stats().active_layer_id, None);
    assert!(!h.engine.runtime_stats().master_enabled);
    h.mouse(PhysicalMouseButton::X1, false);

    // 恢复总开关后再次激活层，急停清空层状态
    h.control(EngineControlCommand::SetMasterEnabled { enabled: true });
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.engine.runtime_stats().active_layer_id.as_deref(),
        Some("l1")
    );
    h.control(EngineControlCommand::EmergencyStop);
    assert_eq!(h.engine.runtime_stats().active_layer_id, None);
    assert!(h.engine.runtime_stats().emergency_stopped);
    h.mouse(PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn reload_routing_after_layer_deleted_clears_layer_and_cancels_layer_tasks() {
    let layer_hold = mouse_binding(
        "b-layer-hold",
        PhysicalMouseButton::X2,
        PlaybackMode::HoldRepeat,
        "m-hold",
    );
    let p_with_layer = profile_with_layers(
        "p1",
        vec![mouse_binding(
            "b-base",
            PhysicalMouseButton::Middle,
            PlaybackMode::OnPress,
            "m-base",
        )],
        vec![layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_hold],
        )],
    );
    let p_without_layer = profile_with_layers(
        "p1",
        vec![mouse_binding(
            "b-base",
            PhysicalMouseButton::Middle,
            PlaybackMode::OnPress,
            "m-base",
        )],
        Vec::new(),
    );
    let mut h = Harness::new(
        vec![
            ("m-base", tap("A")),
            ("m-hold", seq(vec![kd("W"), delay(5000), ku("W")])),
        ],
        vec![p_with_layer],
        "p1",
        AppSettings::default(),
        true,
        42,
    );

    h.mouse(PhysicalMouseButton::X1, true);
    h.mouse(PhysicalMouseButton::X2, true);
    assert_eq!(
        h.engine.runtime_stats().active_layer_id.as_deref(),
        Some("l1")
    );
    assert_eq!(h.engine.running_tasks().len(), 1);

    // 层被删除（路由热更新不再包含该层）：清空层状态、取消层内任务并释放账本
    let routing = h.build_routing(&p_without_layer, 1);
    h.control(EngineControlCommand::ReloadRouting { routing });
    let stats = h.engine.runtime_stats();
    assert_eq!(stats.active_layer_id, None);
    assert_eq!(stats.profile_generation, 1, "热更新不增加世代号");
    assert!(h.engine.running_tasks().is_empty());
    assert!(h.engine.held_inputs().keys.is_empty());
    assert!(h.outcomes().contains(&RunOutcome::StoppedByUser));

    // 层已不存在：按住 X1 不再激活层，X2 触发基础绑定（若有）或什么都不触发
    h.mouse(PhysicalMouseButton::X2, false);
    h.mouse(PhysicalMouseButton::X1, false);
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(h.engine.runtime_stats().active_layer_id, None);
    h.mouse(PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn update_settings_clears_active_layer_state_to_stay_consistent_with_hook() {
    let base_x2 = mouse_binding(
        "b-base-x2",
        PhysicalMouseButton::X2,
        PlaybackMode::OnPress,
        "m-base",
    );
    let layer_x2 = mouse_binding(
        "b-layer-x2",
        PhysicalMouseButton::X2,
        PlaybackMode::OnPress,
        "m-layer",
    );
    let p = profile_with_layers(
        "p1",
        vec![base_x2],
        vec![layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_x2],
        )],
    );
    let mut h = Harness::new(
        vec![("m-base", tap("A")), ("m-layer", tap("C"))],
        vec![p],
        "p1",
        AppSettings::default(),
        true,
        42,
    );
    h.mouse(PhysicalMouseButton::X1, true);
    assert_eq!(
        h.engine.runtime_stats().active_layer_id.as_deref(),
        Some("l1")
    );

    // 用户按住层触发键时修改设置：service 会清空钩子吞键状态，引擎必须同步清空层状态避免错位。
    let settings = AppSettings {
        click_hold_ms: 20,
        ..AppSettings::default()
    };
    h.control(EngineControlCommand::UpdateSettings { settings });
    let stats = h.engine.runtime_stats();
    assert_eq!(stats.active_layer_id, None);
    assert_eq!(stats.active_layer_name, None);

    // 层状态已清空：X2 立即回退基础绑定 A（不再走层内 C），与钩子侧清空掩码后的路由一致。
    h.mouse(PhysicalMouseButton::X2, true);
    h.mouse(PhysicalMouseButton::X2, false);
    assert_eq!(key_down_count(&h, "A"), 1);
    assert_eq!(key_down_count(&h, "C"), 0);
    h.mouse(PhysicalMouseButton::X1, false);
    h.sink.assert_no_stuck_inputs();
}
