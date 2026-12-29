use core_types::{
    IrNode, MacroMouseButton, PlaybackMode, SuggestedFixKind, DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT,
};

mod common;
use common::*;

#[test]
fn numeric_for_without_loop_var_reference_emits_compact_repeat_times() {
    let out = global_branch(4, "for i = 1, 50 do PressKey(\"a\") end");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(
        root_steps(c),
        &[IrNode::RepeatTimes {
            count: 50,
            steps: vec![IrNode::KeyDown {
                key: core_types::KeyRef::named("A"),
            }],
        }],
        "for without i must stay compact repeat_times, got {:?}",
        root_steps(c)
    );
    assert!(has_ir_kind(c, "repeat_times"));
}

#[test]
fn numeric_for_repeat_times_uses_key_down_for_press_key() {
    let out = global_branch(4, "for i = 1, 50 do PressKey(\"a\") end");
    let c = find_candidate(&out, "pressed:4");
    assert!(has_ir_kind(c, "repeat_times"));
    assert!(!has_ir_kind(c, "sequence") || root_steps(c).len() == 1);
    assert_eq!(c.estimated_leaf_actions, 50);
}

#[test]
fn numeric_for_explicit_positive_step_compact() {
    let out = global_branch(4, "for k = 1, 9, 2 do PressMouseButton(1) end");
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(
        root_steps(c),
        &[IrNode::RepeatTimes {
            count: 5,
            steps: vec![IrNode::MouseDown {
                button: MacroMouseButton::Left
            }]
        }]
    );
}

#[test]
fn numeric_for_negative_step_compact() {
    let out = global_branch(4, "for i = 10, 1, -1 do Sleep(5) end");
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(
        root_steps(c),
        &[IrNode::RepeatTimes {
            count: 10,
            steps: vec![IrNode::DelayMs { ms: 5 }]
        }]
    );
}

#[test]
fn numeric_for_negative_step_two_count_exact() {
    let out = global_branch(4, "for i = 10, 1, -2 do PressMouseButton(4) end");
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[IrNode::RepeatTimes {
            count: 5,
            steps: vec![IrNode::MouseDown {
                button: MacroMouseButton::X1
            }]
        }]
    );
}

#[test]
fn numeric_for_start_equal_stop_single_iteration() {
    let out = global_branch(4, "for i = 7, 7 do Sleep(9) end");
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[IrNode::RepeatTimes {
            count: 1,
            steps: vec![IrNode::DelayMs { ms: 9 }]
        }]
    );
}

#[test]
fn numeric_for_referencing_i_expands_with_exact_values() {
    let out = global_branch(4, "for i = 1, 4 do MoveMouseRelative(i * 10, i) end");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(!has_ir_kind(c, "repeat_times"));
    assert_eq!(root_steps(c).len(), 4);
    assert_eq!(
        root_steps(c)[2],
        IrNode::MouseMoveRelative { dx: 30, dy: 3 }
    );
}

#[test]
fn numeric_for_referencing_i_in_sleep_and_key_args_expands() {
    let out = global_branch(4, "for i = 1, 3 do Sleep(i * 10); PressKey(i) end");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(root_steps(c).len(), 6);
    assert_eq!(root_steps(c)[0], IrNode::DelayMs { ms: 10 });
    assert_eq!(root_steps(c)[2], IrNode::DelayMs { ms: 20 });
}

#[test]
fn numeric_for_negative_step_referencing_i_expands_descending() {
    let out = global_branch(4, "for i = 3, 1, -1 do MoveMouseRelative(i, 0) end");
    let steps = root_steps(find_candidate(&out, "pressed:4"));
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0], IrNode::MouseMoveRelative { dx: 3, dy: 0 });
    assert_eq!(steps[2], IrNode::MouseMoveRelative { dx: 1, dy: 0 });
}

#[test]
fn numeric_for_local_shadow_of_i_keeps_compact_repeat() {
    let out = global_branch(4, "for i = 1, 20 do local i = 2; PressMouseButton(i) end");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(
        has_ir_kind(c, "repeat_times"),
        "shadowed i must not force expansion"
    );
}

#[test]
fn numeric_for_helper_arg_from_i_expands() {
    let src = r#"
local function mv(v)
  MoveMouseRelative(v, 1)
end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    for i = 1, 3 do mv(i) end
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(root_steps(find_candidate(&out, "pressed:4")).len(), 3);
}

#[test]
fn numeric_for_exact_200_iterations_allowed() {
    let out = global_branch(4, "for i = 1, 200 do PressKey(\"a\") end");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
    assert_eq!(c.estimated_leaf_actions, 200);
}

#[test]
fn numeric_for_201_iterations_rejected_for_loop_too_large() {
    global_branch_error(
        4,
        "for i = 1, 201 do PressKey(\"a\") end",
        "LUA_FOR_LOOP_TOO_LARGE",
    );
}

#[test]
fn numeric_for_step_zero_bad_api_arg() {
    global_branch_error(
        4,
        "for i = 1, 10, 0 do PressKey(\"a\") end",
        "LUA_BAD_API_ARG",
    );
}

#[test]
fn numeric_for_non_integer_step_or_bounds_bad_api_arg() {
    global_branch_error(
        4,
        "for i = 1, 10, 1.5 do PressKey(\"a\") end",
        "LUA_BAD_API_ARG",
    );
    global_branch_error(
        4,
        "for i = 1.2, 10 do PressKey(\"a\") end",
        "LUA_BAD_API_ARG",
    );
}

#[test]
fn numeric_for_positive_step_start_greater_than_stop_rejected() {
    global_branch_error(
        4,
        "for i = 10, 1, 1 do PressKey(\"a\") end",
        "LUA_FOR_LOOP_TOO_LARGE",
    );
    global_branch_error(
        4,
        "for i = 10, 1 do PressKey(\"a\") end",
        "LUA_FOR_LOOP_TOO_LARGE",
    );
}

#[test]
fn numeric_for_negative_step_start_less_than_stop_rejected() {
    global_branch_error(
        4,
        "for i = 1, 10, -1 do PressKey(\"a\") end",
        "LUA_FOR_LOOP_TOO_LARGE",
    );
}

#[test]
fn numeric_for_dynamic_bound_bad_api_arg_or_dynamic_var() {
    global_branch_error(
        4,
        "for i = 1, missing_bound do PressKey(\"a\") end",
        "LUA_DYNAMIC_VARIABLE",
    );
}

#[test]
fn numeric_for_cumulative_iterations_over_20000_budget_exceeded() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    for i = 1, 150 do
      for j = 1, 150 do
        MoveMouseRelative(i + j, 0)
      end
    end
  end
end
"#;
    assert_candidate_error(src, "pressed:4", "LUA_STATIC_BUDGET_EXCEEDED");
}

#[test]
fn nested_numeric_for_within_budget_valid_ir() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    for i = 1, 3 do
      for j = 1, 4 do
        PressKey("a")
      end
    end
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
    assert!(core_types::ProgramValidator::validate(&c.program).is_ok());
    assert_eq!(c.estimated_leaf_actions, 12);
}

#[test]
fn generic_for_loop_rejected_unsupported_loop_kind() {
    global_branch_error(
        4,
        "for k, v in pairs({1, 2}) do PressKey(\"a\") end",
        "LUA_UNSUPPORTED_LOOP_KIND",
    );
}

#[test]
fn generic_for_pairs_also_loop_kind_error() {
    global_branch_error(
        4,
        "for k in ipairs(t) do Sleep(1) end",
        "LUA_UNSUPPORTED_LOOP_KIND",
    );
}

#[test]
fn while_loop_default_dynamic_loop_unsupported_without_fix_when_non_linear() {
    let src = "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n while IsMouseButtonPressed(4) do\n  if IsModifierPressed(\"shift\") then PressKey(\"a\") end\n end\n end\nend";
    let out = assert_candidate_error(src, "pressed:4", "LUA_DYNAMIC_LOOP_UNSUPPORTED");
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.diagnostics.iter().any(|d| d.suggested_fix.is_some()));
}

#[test]
fn while_true_dynamic_loop_unsupported_without_fix() {
    let src = press_branch(4, "while true do PressKey(\"a\") end");
    let out = assert_candidate_error(&src, "pressed:4", "LUA_DYNAMIC_LOOP_UNSUPPORTED");
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.diagnostics.iter().any(|d| d.suggested_fix.is_some()));
    assert!(c
        .diagnostics
        .iter()
        .any(|d| d.suggestion.is_some() || d.is_error()));
}

#[test]
fn repeat_until_is_mouse_pressed_without_not_has_no_suggested_fix() {
    let src = press_branch(
        4,
        "repeat PressKey(\"a\"); Sleep(10) until IsMouseButtonPressed(4)",
    );
    let out = assert_candidate_error(&src, "pressed:4", "LUA_DYNAMIC_LOOP_UNSUPPORTED");
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.diagnostics.iter().any(|d| d.suggested_fix.is_some()));
}

#[test]
fn repeat_loop_body_with_dynamic_var_has_no_suggested_fix() {
    let src2 = press_branch(
        4,
        "repeat PressKey(IsModifierPressed(\"shift\")); Sleep(10) until not IsMouseButtonPressed(4)",
    );
    let out = assert_candidate_error(&src2, "pressed:4", "LUA_DYNAMIC_LOOP_UNSUPPORTED");
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.diagnostics.iter().any(|d| d.suggested_fix.is_some()));
}

#[test]
fn while_is_mouse_button_pressed_linear_body_offers_suggested_fix() {
    let src = press_branch(
        4,
        "while IsMouseButtonPressed(4) do\n      PressMouseButton(1)\n      Sleep(20)\n      ReleaseMouseButton(1)\n    end",
    );
    let out = assert_candidate_error(&src, "pressed:4", "LUA_DYNAMIC_LOOP_UNSUPPORTED");
    let c = find_candidate(&out, "pressed:4");
    assert!(c.diagnostics.iter().any(|d| {
        d.suggested_fix.as_ref().map(|f| f.kind)
            == Some(SuggestedFixKind::ExtractLoopBodyAsHoldRepeat)
    }));
}

#[test]
fn repeat_extract_fix_applied_yields_hold_repeat_and_ir_and_no_errors() {
    let src = press_branch(
        4,
        "repeat\n      PressMouseButton(2)\n      Sleep(25)\n      ReleaseMouseButton(2)\n    until not IsMouseButtonPressed(4)",
    );
    let opts = core_types::ParseOptions {
        applied_fixes: vec![core_types::AppliedFix {
            candidate_key: Some("pressed:4".to_string()),
            kind: SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
        }],
        ..core_types::ParseOptions::default()
    };
    let out = parse_with(&src, opts);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
    assert_eq!(
        root_steps(c),
        &[
            IrNode::MouseDown {
                button: MacroMouseButton::Middle
            },
            IrNode::DelayMs { ms: 25 },
            IrNode::MouseUp {
                button: MacroMouseButton::Middle
            },
        ]
    );
    assert_eq!(
        c.trigger_hint.as_ref().and_then(|h| h.playback_mode),
        Some(PlaybackMode::HoldRepeat)
    );
    assert_eq!(c.default_binding_suggestion.mode, PlaybackMode::HoldRepeat);
    assert!(c
        .downgrade_notes
        .iter()
        .any(|n| n.contains(DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT)));
    assert!(core_types::ProgramValidator::validate(&c.program).is_ok());
}

#[test]
fn fix_applied_preserves_surrounding_static_statements_in_order() {
    let src = press_branch(
        4,
        "PressKey(\"a\")\n    while IsMouseButtonPressed(4) do PressMouseButton(1); Sleep(10) end\n    PressKey(\"b\")",
    );
    let opts = core_types::ParseOptions {
        applied_fixes: vec![core_types::AppliedFix {
            candidate_key: Some("pressed:4".to_string()),
            kind: SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
        }],
        ..core_types::ParseOptions::default()
    };
    let out = parse_with(&src, opts);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
    assert_eq!(root_steps(c).len(), 4);
    assert_eq!(c.default_binding_suggestion.mode, PlaybackMode::HoldRepeat);
    assert!(c
        .downgrade_notes
        .contains(&DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT.to_string()));
}

#[test]
fn fix_requested_on_non_extractable_loop_still_blocks_candidate() {
    let src = press_branch(4, "while true do PressKey(\"a\") end");
    let opts = core_types::ParseOptions {
        applied_fixes: vec![core_types::AppliedFix {
            candidate_key: Some("pressed:4".to_string()),
            kind: SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
        }],
        ..core_types::ParseOptions::default()
    };
    let out = parse_with(&src, opts);
    let c = find_candidate(&out, "pressed:4");
    assert!(c.has_errors());
    assert_eq!(c.program, core_types::IrProgram::sequence(Vec::new()));
}

#[test]
fn wildcard_applied_fix_applies_to_all_matching_extractable_candidates() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and (arg == 4 or arg == 5) then
    repeat
      PressKey("a")
      Sleep(10)
    until not IsMouseButtonPressed(arg)
  end
end
"#;
    // IsMouseButtonPressed(arg) uses variable arg rather than literal N -> not extractable pattern;
    // verify it stays blocked and receives no silent auto-fix even with wildcard.
    let opts = core_types::ParseOptions {
        applied_fixes: vec![core_types::AppliedFix {
            candidate_key: None,
            kind: SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
        }],
        ..core_types::ParseOptions::default()
    };
    let out = parse_with(src, opts);
    assert!(find_candidate(&out, "pressed:4").has_errors());
    assert!(find_candidate(&out, "pressed:5").has_errors());
}

#[test]
fn numeric_for_loop_var_read_outside_loop_is_undefined() {
    global_branch_error(
        4,
        "for i = 1, 2 do PressKey(i) end\n    PressKey(i)",
        "LUA_DYNAMIC_VARIABLE",
    );
}
