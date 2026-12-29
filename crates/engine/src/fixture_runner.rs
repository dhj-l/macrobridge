use std::collections::HashMap;
use std::sync::Arc;

use core_types::fixtures::{
    EngineScenario, EngineScenarioStep, EngineStepAssert, ScenarioControlCommand,
    ScenarioHookEvent, ScenarioHookKind,
};
use core_types::keys::{is_extended_vk, key_info_by_vk};
use core_types::{
    AppSettings, Clock, CompiledProgram, EngineControlCommand, EngineNotification, HookEvent,
    HookEventKind, MacroEngine, PhysicalMouseButton, PhysicalTriggerKey, ProfileSwitchSource,
    RuntimeRoutingTable,
};

use crate::engine::EngineCore;
use crate::test_support::{MockClock, MockInputSink};

const ADVANCE_STEP_CAP_MICROS: u64 = 1_000; // 契约步进上限 1000 微秒（1ms）

fn compile_macro(
    scenario_id: &str,
    context: &str,
    id: &str,
    ir: core_types::IrProgram,
) -> Result<Arc<CompiledProgram>, String> {
    CompiledProgram::compile(ir).map_err(|diags| {
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        format!("scenario `{scenario_id}` {context}: 宏 `{id}` 编译失败，诊断码 {codes:?}")
    })
}

fn build_routing(
    scenario_id: &str,
    profiles: &[core_types::Profile],
    active_profile_id: &str,
    compiled: &HashMap<String, Arc<CompiledProgram>>,
    names: &HashMap<String, String>,
    generation: u64,
    triggers_enabled: bool,
    ignore_third_party: bool,
) -> Result<RuntimeRoutingTable, String> {
    let profile = profiles
        .iter()
        .find(|p| p.id == active_profile_id)
        .ok_or_else(|| format!("scenario `{scenario_id}`: 找不到方案 `{active_profile_id}`"))?;
    let (routing, _warnings) = RuntimeRoutingTable::from_profile(
        profile,
        compiled,
        names,
        generation,
        triggers_enabled,
        ignore_third_party,
    );
    Ok(routing)
}

fn scenario_hook_event(ev: &ScenarioHookEvent, timestamp_micros: u64) -> Result<HookEvent, String> {
    match ev.kind {
        ScenarioHookKind::MouseDown | ScenarioHookKind::MouseUp => {
            let button = ev
                .mouse_button
                .ok_or_else(|| "鼠标场景事件缺少 mouseButton 字段".to_string())?;
            Ok(HookEvent {
                timestamp_micros,
                code: button.to_vk(),
                scan_code: 0,
                kind: if ev.kind == ScenarioHookKind::MouseDown {
                    HookEventKind::MouseDown
                } else {
                    HookEventKind::MouseUp
                },
                flags: hook_flags(ev.is_injected, ev.is_self_injected, false),
                extra_data: 0,
            })
        }
        ScenarioHookKind::KeyDown | ScenarioHookKind::KeyUp => {
            let vk = ev
                .vk
                .ok_or_else(|| "键盘场景事件缺少 vk 字段".to_string())?;
            let info = key_info_by_vk(vk);
            let scan_code = info.map(|k| k.scan_code).unwrap_or(0);
            let extended = info
                .map(|k| k.extended)
                .unwrap_or_else(|| is_extended_vk(vk));
            Ok(HookEvent::keyboard(
                vk,
                scan_code,
                ev.kind == ScenarioHookKind::KeyDown,
                extended,
                ev.is_injected,
                ev.is_self_injected,
                timestamp_micros,
            ))
        }
    }
}

fn hook_flags(injected: bool, self_injected: bool, extended: bool) -> u8 {
    (if injected {
        core_types::HOOK_FLAG_INJECTED
    } else {
        0
    }) | (if self_injected {
        core_types::HOOK_FLAG_SELF_INJECTED
    } else {
        0
    }) | (if extended {
        core_types::HOOK_FLAG_EXTENDED
    } else {
        0
    })
}

fn advance_ms(
    engine: &mut EngineCore,
    clock: &MockClock,
    ms: u64,
    notes: &mut Vec<EngineNotification>,
) {
    let target = clock.now_micros().saturating_add(ms.saturating_mul(1_000));
    let mut guard = 0usize;
    loop {
        engine.tick(notes);
        let now = clock.now_micros();
        if now >= target {
            break;
        }
        let remaining = target - now;
        let step = match engine.next_deadline_micros() {
            Some(d) if d <= now => remaining.clamp(1, ADVANCE_STEP_CAP_MICROS),
            Some(d) => (d - now).min(remaining).clamp(1, ADVANCE_STEP_CAP_MICROS),
            None => remaining.clamp(1, ADVANCE_STEP_CAP_MICROS),
        };
        clock.advance_micros(step);
        guard += 1;
        if guard > 20_000_000 {
            // 防御性安全阀：毫秒级预算 * 1000µs 步长本身有界，此处仅在时钟异常不前进时兜底退出。
            break;
        }
    }
    engine.tick(notes);
}

fn run_until_idle(
    scenario_id: &str,
    step_idx: usize,
    engine: &mut EngineCore,
    clock: &MockClock,
    max_virtual_ms: u64,
    notes: &mut Vec<EngineNotification>,
) -> Result<(), String> {
    let start = clock.now_micros();
    let limit_micros = max_virtual_ms.saturating_mul(1_000);
    let mut guard = 0usize;
    loop {
        engine.tick(notes);
        if engine.running_tasks().is_empty() && engine.next_deadline_micros().is_none() {
            return Ok(());
        }
        let now = clock.now_micros();
        let elapsed = now.saturating_sub(start);
        if elapsed > limit_micros {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: runUntilIdle 超过 maxVirtualMs={max_virtual_ms} 仍未空闲（活动任务 {}）",
                engine.running_tasks().len()
            ));
        }
        let remaining = limit_micros.saturating_sub(elapsed).max(1);
        let step = match engine.next_deadline_micros() {
            Some(d) if d <= now => 1u64,
            Some(d) => (d - now).min(remaining).clamp(1, ADVANCE_STEP_CAP_MICROS),
            None => remaining.clamp(1, ADVANCE_STEP_CAP_MICROS),
        };
        clock.advance_micros(step);
        guard += 1;
        if guard > 20_000_000 {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: runUntilIdle 迭代次数异常超限"
            ));
        }
    }
}

fn check_assert(
    scenario_id: &str,
    step_idx: usize,
    expect: &EngineStepAssert,
    engine: &EngineCore,
    sink: &MockInputSink,
    cursor: &mut usize,
) -> Result<(), String> {
    let actions = sink.take_new_actions_since(cursor);
    let stats = engine.runtime_stats();

    if let Some(expected) = &expect.actions_since_last_assert {
        if &actions != expected {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: actionsSinceLastAssert 不匹配\n  期望: {expected:?}\n  实际: {actions:?}"
            ));
        }
    }
    if let Some(expected) = expect.active_task_count {
        let actual = stats.active_task_count;
        if actual != expected || actual as usize != engine.running_tasks().len() {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: activeTaskCount 期望 {expected}，实际 {actual}（running_tasks.len={}）",
                engine.running_tasks().len()
            ));
        }
    }
    if let Some(expected) = &expect.held_keys {
        let mut actual: Vec<String> = engine
            .held_inputs()
            .keys
            .iter()
            .map(core_types::display_key)
            .collect();
        actual.sort();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        if actual != expected_sorted {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: heldKeys 不匹配，期望 {expected_sorted:?}，实际 {actual:?}"
            ));
        }
    }
    if let Some(expected) = &expect.held_mouse_buttons {
        let mut actual = engine.held_inputs().mouse_buttons;
        actual.sort();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        if actual != expected_sorted {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: heldMouseButtons 不匹配，期望 {expected_sorted:?}，实际 {actual:?}"
            ));
        }
    }
    if let Some(expected) = expect.master_enabled {
        if stats.master_enabled != expected {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: masterEnabled 期望 {expected}，实际 {}",
                stats.master_enabled
            ));
        }
    }
    if let Some(expected) = expect.emergency_stopped {
        if stats.emergency_stopped != expected {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: emergencyStopped 期望 {expected}，实际 {}",
                stats.emergency_stopped
            ));
        }
    }
    if let Some(expected) = &expect.active_profile_id {
        if &stats.active_profile_id != expected {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: activeProfileId 期望 `{expected}`，实际 `{}`",
                stats.active_profile_id
            ));
        }
    }
    if let Some(expected) = &expect.release_barrier_mouse {
        let mut actual: Vec<PhysicalMouseButton> = engine
            .release_barrier()
            .into_iter()
            .filter_map(|k| match k {
                PhysicalTriggerKey::Mouse { button } => Some(button),
                PhysicalTriggerKey::Key { .. } => None,
            })
            .collect();
        actual.sort();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        if actual != expected_sorted {
            return Err(format!(
                "scenario `{scenario_id}` step {step_idx}: releaseBarrierMouse 不匹配，期望 {expected_sorted:?}，实际 {actual:?}"
            ));
        }
    }
    Ok(())
}

/// 运行单个 `EngineScenario`（MockClock + MockInputSink），全部期望通过返回 `Ok(())`。
pub fn run_fixture_scenario(scenario: &EngineScenario) -> Result<(), String> {
    let settings: AppSettings = scenario.setup.settings.clone().unwrap_or_default();
    let mut compiled: HashMap<String, Arc<CompiledProgram>> = HashMap::new();
    let mut names: HashMap<String, String> = HashMap::new();
    for m in &scenario.setup.macros {
        let c = compile_macro(&scenario.id, "setup", &m.id, m.ir.clone())?;
        compiled.insert(m.id.clone(), c);
        names.insert(m.id.clone(), m.id.clone());
    }

    let profiles = scenario.setup.profiles.clone();
    let mut active_profile_id = scenario.setup.active_profile_id.clone();
    let routing = build_routing(
        &scenario.id,
        &profiles,
        &active_profile_id,
        &compiled,
        &names,
        1,
        scenario.setup.master_enabled,
        settings.ignore_third_party_injected_triggers,
    )?;

    let clock = MockClock::from_millis(scenario.setup.start_time_ms);
    let clock_dyn: Arc<dyn Clock> = clock.as_clock_arc();
    let sink = MockInputSink::new();
    let mut engine = EngineCore::new(
        clock_dyn,
        Box::new(sink.clone()),
        Arc::new(routing),
        settings.clone(),
        scenario.setup.master_enabled,
        scenario.setup.rng_seed,
    );

    let mut notes: Vec<EngineNotification> = Vec::new();
    let mut cursor: usize = 0;

    for (idx, step) in scenario.steps.iter().enumerate() {
        notes.clear();
        match step {
            EngineScenarioStep::Hook { event } => {
                let ev = scenario_hook_event(event, clock.now_micros()).map_err(|e| {
                    format!(
                        "scenario `{}` step {idx}: 构造钩子事件失败：{e}",
                        scenario.id
                    )
                })?;
                engine.handle_hook_event(&ev, &mut notes);
                engine.tick(&mut notes);
            }
            EngineScenarioStep::Control { command } => match command {
                ScenarioControlCommand::SwitchProfile { profile_id } => {
                    if !profiles.iter().any(|p| &p.id == profile_id) {
                        return Err(format!(
                            "scenario `{}` step {idx}: switchProfile 目标方案 `{profile_id}` 不存在",
                            scenario.id
                        ));
                    }
                    let stats = engine.runtime_stats();
                    let routing = build_routing(
                        &scenario.id,
                        &profiles,
                        profile_id,
                        &compiled,
                        &names,
                        stats.profile_generation.wrapping_add(1),
                        stats.master_enabled,
                        settings.ignore_third_party_injected_triggers,
                    )
                    .map_err(|e| format!("scenario `{}` step {idx}: {e}", scenario.id))?;
                    engine.handle_control(
                        EngineControlCommand::ApplyProfileSwitch {
                            routing: Arc::new(routing),
                            source: ProfileSwitchSource::Ui,
                        },
                        &mut notes,
                    );
                    active_profile_id = profile_id.clone();
                    engine.tick(&mut notes);
                }
                ScenarioControlCommand::SetMasterEnabled { enabled } => {
                    engine.handle_control(
                        EngineControlCommand::SetMasterEnabled { enabled: *enabled },
                        &mut notes,
                    );
                    engine.tick(&mut notes);
                }
                ScenarioControlCommand::EmergencyStop => {
                    engine.handle_control(EngineControlCommand::EmergencyStop, &mut notes);
                    engine.tick(&mut notes);
                }
                ScenarioControlCommand::StopTask { task_id } => {
                    engine.handle_control(
                        EngineControlCommand::StopTask {
                            task_id: task_id.clone(),
                        },
                        &mut notes,
                    );
                    engine.tick(&mut notes);
                }
                ScenarioControlCommand::ReloadRouting => {
                    let stats = engine.runtime_stats();
                    let routing = build_routing(
                        &scenario.id,
                        &profiles,
                        &active_profile_id,
                        &compiled,
                        &names,
                        stats.profile_generation,
                        stats.master_enabled,
                        settings.ignore_third_party_injected_triggers,
                    )
                    .map_err(|e| format!("scenario `{}` step {idx}: {e}", scenario.id))?;
                    engine.handle_control(
                        EngineControlCommand::ReloadRouting {
                            routing: Arc::new(routing),
                        },
                        &mut notes,
                    );
                    engine.tick(&mut notes);
                }
            },
            EngineScenarioStep::AdvanceMs { ms } => {
                advance_ms(&mut engine, &clock, *ms, &mut notes);
            }
            EngineScenarioStep::RunUntilIdle { max_virtual_ms } => {
                run_until_idle(
                    &scenario.id,
                    idx,
                    &mut engine,
                    &clock,
                    *max_virtual_ms,
                    &mut notes,
                )?;
            }
            EngineScenarioStep::UpdateMacro { id, ir } => {
                let c = compile_macro(
                    &scenario.id,
                    &format!("step {idx} updateMacro"),
                    id,
                    ir.clone(),
                )?;
                compiled.insert(id.clone(), c);
                names.entry(id.clone()).or_insert_with(|| id.clone());
                let stats = engine.runtime_stats();
                let routing = build_routing(
                    &scenario.id,
                    &profiles,
                    &active_profile_id,
                    &compiled,
                    &names,
                    stats.profile_generation,
                    stats.master_enabled,
                    settings.ignore_third_party_injected_triggers,
                )
                .map_err(|e| format!("scenario `{}` step {idx}: {e}", scenario.id))?;
                engine.handle_control(
                    EngineControlCommand::ReloadRouting {
                        routing: Arc::new(routing),
                    },
                    &mut notes,
                );
                engine.tick(&mut notes);
            }
            EngineScenarioStep::Assert { expect } => {
                check_assert(&scenario.id, idx, expect, &engine, &sink, &mut cursor)?;
            }
        }
    }

    Ok(())
}
