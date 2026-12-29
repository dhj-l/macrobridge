use core_types::fixtures::EngineScenario;
use core_types::{
    display_key, CoordSpace, DryRunTraceDto, InputAction, IrNode, IrProgram, KeyRef,
    MacroMouseButton, MAX_DRY_RUN_TRACE_ITEMS,
};
use engine::{dry_run, dry_run as engine_dry_run, run_fixture_scenario};

fn seq(steps: Vec<IrNode>) -> IrNode {
    IrNode::Sequence { steps }
}

#[test]
fn dry_run_skip_delays_false_times_equal_virtual_and_durations_match() {
    let prog = IrProgram::new(seq(vec![
        IrNode::KeyDown {
            key: KeyRef::named("LCTRL"),
        },
        IrNode::KeyTap {
            key: KeyRef::named("C"),
            hold_ms: None,
        },
        IrNode::DelayMs { ms: 100 },
        IrNode::KeyUp {
            key: KeyRef::named("LCTRL"),
        },
        IrNode::DelayMs { ms: 20 },
    ]));
    let trace: DryRunTraceDto = engine_dry_run(&prog, false, 12);
    assert!(trace.completed);
    assert!(!trace.truncated);
    assert_eq!(trace.macro_id, "");
    assert!(!trace.skip_delays);
    assert_eq!(trace.action_count, 4);
    assert_eq!(trace.actions.len(), 4);
    assert_eq!(trace.virtual_duration_ms, 12 + 100 + 20);
    assert_eq!(trace.display_duration_ms, trace.virtual_duration_ms);
    let expected_virt = [0, 0, 12, 112];
    for (i, a) in trace.actions.iter().enumerate() {
        assert_eq!(a.sequence, i as u32);
        assert_eq!(a.time_ms, a.virtual_time_ms);
        assert_eq!(a.virtual_time_ms, expected_virt[i]);
    }
    assert_eq!(
        trace.actions[1].action,
        InputAction::KeyDown {
            key: KeyRef::named("C")
        }
    );
    assert!(trace.notes.iter().any(|n| n.contains("skipDelays=false")));
}

#[test]
fn dry_run_skip_delays_true_compresses_display_and_preserves_virtual() {
    let prog = IrProgram::new(seq(vec![
        IrNode::DelayMs { ms: 500 },
        IrNode::MouseClick {
            button: MacroMouseButton::Left,
            hold_ms: Some(30),
        },
        IrNode::DelayMs { ms: 200 },
        IrNode::MouseMoveRelative { dx: 5, dy: -3 },
    ]));
    let trace = engine_dry_run(&prog, true, 10);
    assert!(trace.completed);
    assert_eq!(trace.action_count, 3);
    assert_eq!(trace.virtual_duration_ms, 500 + 30 + 200);
    assert_eq!(trace.display_duration_ms, 0);
    assert_eq!(trace.actions[0].time_ms, 0);
    assert_eq!(trace.actions[0].virtual_time_ms, 500);
    assert_eq!(trace.actions[1].time_ms, 0);
    assert_eq!(trace.actions[1].virtual_time_ms, 530);
    assert_eq!(trace.actions[2].time_ms, 0);
    assert_eq!(trace.actions[2].virtual_time_ms, 730);
    assert_eq!(
        trace.display_duration_ms,
        trace.actions.last().unwrap().time_ms
    );
    assert!(trace.notes.iter().any(|n| n.contains("skipDelays=true")));
}

#[test]
fn dry_run_truncates_actions_at_10000_and_counts_real_total() {
    let prog = IrProgram::new(IrNode::RepeatTimes {
        count: 20_000,
        steps: vec![IrNode::MouseMoveRelative { dx: 1, dy: 1 }],
    });
    let trace = engine_dry_run(&prog, true, 10);
    assert!(trace.completed);
    assert!(trace.truncated);
    assert_eq!(trace.actions.len(), MAX_DRY_RUN_TRACE_ITEMS);
    assert_eq!(trace.action_count, 20_000);
    assert_eq!(trace.actions[0].sequence, 0);
    assert_eq!(trace.actions[9999].sequence, 9999);
}

#[test]
fn dry_run_type_text_summaries_have_no_plaintext() {
    let secret = "秘密口令SuperSecret中🙂";
    let prog = IrProgram::new(IrNode::TypeText {
        text: secret.to_string(),
    });
    let trace = engine_dry_run(&prog, true, 10);
    assert_eq!(trace.action_count as usize, secret.chars().count());
    let chars: Vec<char> = trace
        .actions
        .iter()
        .map(|a| match &a.action {
            InputAction::TypeChar { ch } => *ch,
            other => panic!("expected TypeChar, got {other:?}"),
        })
        .collect();
    assert_eq!(chars, secret.chars().collect::<Vec<_>>());
    for a in &trace.actions {
        assert!(!a.summary.contains("秘密口令"));
        assert!(!a.summary.contains("SuperSecret"));
        assert!(!a.summary.contains('中'));
    }
    for n in &trace.notes {
        assert!(!n.contains("SuperSecret"));
    }
}

#[test]
fn dry_run_random_delay_deterministic() {
    let prog = IrProgram::new(seq(vec![
        IrNode::RandomDelayMs {
            min_ms: 10,
            max_ms: 200,
        },
        IrNode::MouseMoveAbsolute {
            x: 100.0,
            y: 200.0,
            space: CoordSpace::VirtualDesktopPixels,
        },
    ]));
    let a = engine_dry_run(&prog, false, 10);
    let b = engine_dry_run(&prog, false, 10);
    assert_eq!(a.actions, b.actions);
    assert!((10..=200).contains(&a.virtual_duration_ms));
}

#[test]
fn dry_run_release_modifiers_releases_virtual_held_modifiers() {
    let prog = IrProgram::new(seq(vec![
        IrNode::KeyDown {
            key: KeyRef::named("LCTRL"),
        },
        IrNode::KeyDown {
            key: KeyRef::named("A"),
        },
        IrNode::ReleaseModifiers,
    ]));
    let trace = engine_dry_run(&prog, true, 10);
    let keys_up: Vec<String> = trace
        .actions
        .iter()
        .filter_map(|a| match &a.action {
            InputAction::KeyUp { key } => Some(display_key(key)),
            _ => None,
        })
        .collect();
    assert_eq!(keys_up, vec!["LCTRL"]);
}

#[test]
fn dry_run_malicious_unvalidated_loop_hits_hard_limit_without_hanging() {
    // 绕过 ProgramValidator 直接构造超大循环 IrProgram，验证 dry_run 安全硬上限。
    let prog = IrProgram::new(IrNode::RepeatTimes {
        count: 100_000_000,
        steps: vec![IrNode::MouseMoveRelative { dx: 1, dy: 1 }],
    });
    let trace = engine_dry_run(&prog, true, 10);
    assert!(!trace.completed, "超硬上限必须 completed=false");
    assert!(trace.truncated);
    assert_eq!(trace.actions.len(), MAX_DRY_RUN_TRACE_ITEMS);
    assert!(trace.action_count <= 1_100_000);
    assert!(trace.notes.iter().any(|n| n.contains("硬上限")));
}

#[test]
fn fixture_scenarios_json_all_pass() {
    let raw = include_str!("../../../fixtures/engine/scenarios.json");
    let scenarios: Vec<EngineScenario> =
        serde_json::from_str(raw).expect("scenarios.json 必须符合冻结 EngineScenario Schema");
    assert!(
        scenarios.len() >= 20,
        "场景条数必须 >= 20，当前 {}",
        scenarios.len()
    );
    for s in &scenarios {
        if let Err(e) = run_fixture_scenario(s) {
            panic!("场景 `{}` 失败：{}", s.id, e);
        }
    }
}

#[test]
fn fixture_seed_first_two_ids_and_expectations_preserved() {
    let raw = include_str!("../../../fixtures/engine/scenarios.json");
    let scenarios: Vec<EngineScenario> = serde_json::from_str(raw).unwrap();
    assert_eq!(scenarios[0].id, "engine-seed-onpress-basic-timeline");
    assert_eq!(
        scenarios[1].id,
        "engine-seed-holdrepeat-cancel-in-long-sleep"
    );
    assert!(run_fixture_scenario(&scenarios[0]).is_ok());
    assert!(run_fixture_scenario(&scenarios[1]).is_ok());
}

#[test]
fn fixture_runner_reports_scenario_id_and_step_on_assert_mismatch() {
    let bad = serde_json::json!({
        "id": "deliberately-failing-assert-id",
        "setup": {
            "profiles": [{
                "id": "p1", "name": "P1", "notes": "", "order": 0, "bindings": [],
                "createdAt": "2026-12-29T00:00:00Z", "updatedAt": "2026-12-29T00:00:00Z"
            }],
            "activeProfileId": "p1",
            "macros": [],
            "masterEnabled": true
        },
        "steps": [
            { "op": "advanceMs", "ms": 5 },
            { "op": "assert", "expect": { "activeTaskCount": 3 } }
        ]
    });
    let sc: EngineScenario = serde_json::from_value(bad).unwrap();
    let err = run_fixture_scenario(&sc).expect_err("错误预期必须返回 Err");
    assert!(err.contains("deliberately-failing-assert-id"), "{err}");
    assert!(err.contains("step 1"), "{err}");
}

#[test]
fn fixture_runner_rejects_invalid_macro_compile_and_missing_vk() {
    let bad_ir = serde_json::json!({
        "id": "compile-fail-scenario",
        "setup": {
            "profiles": [{
                "id": "p1", "name": "P1", "notes": "", "order": 0, "bindings": [],
                "createdAt": "2026-12-29T00:00:00Z", "updatedAt": "2026-12-29T00:00:00Z"
            }],
            "activeProfileId": "p1",
            "macros": [{ "id": "m1", "ir": { "irVersion": 1, "root": { "type": "delay_ms", "ms": 5 } } }],
            "masterEnabled": true
        },
        "steps": [
            { "op": "updateMacro", "id": "m1", "ir": { "irVersion": 1, "root": { "type": "random_delay_ms", "minMs": 50, "maxMs": 10 } } }
        ]
    });
    let sc: EngineScenario = serde_json::from_value(bad_ir).unwrap();
    let err = run_fixture_scenario(&sc).expect_err("非法 minMs > maxMs 编译失败");
    assert!(err.contains("compile-fail-scenario"));

    let missing_vk = serde_json::json!({
        "id": "missing-vk-scenario",
        "setup": {
            "profiles": [{
                "id": "p1", "name": "P1", "notes": "", "order": 0, "bindings": [],
                "createdAt": "2026-12-29T00:00:00Z", "updatedAt": "2026-12-29T00:00:00Z"
            }],
            "activeProfileId": "p1",
            "macros": [],
            "masterEnabled": true
        },
        "steps": [
            { "op": "hook", "event": { "kind": "keyDown" } }
        ]
    });
    let sc2: EngineScenario = serde_json::from_value(missing_vk).unwrap();
    let err2 = run_fixture_scenario(&sc2).expect_err("键盘事件缺 vk 必须报错");
    assert!(err2.contains("missing-vk-scenario"));
}

#[test]
fn fixture_schema_denies_unknown_fields() {
    let bad = serde_json::json!({
        "id": "x",
        "setup": {
            "profiles": [],
            "activeProfileId": "p1",
            "macros": [],
            "unexpectedField": 1
        },
        "steps": []
    });
    assert!(serde_json::from_value::<EngineScenario>(bad).is_err());
}

// 直接引用避免未使用告警（core_types::dry_run 不存在则验证导出来源）。
#[test]
fn engine_crate_exports_dry_run_symbol() {
    let _f: fn(&IrProgram, bool, u32) -> DryRunTraceDto = dry_run;
}
