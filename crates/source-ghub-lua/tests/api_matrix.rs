use core_types::{CoordSpace, IrNode, MacroMouseButton, ParseOptions, Severity, SuggestedFixKind};
use serde_json::json;

mod common;
use common::*;

fn key_name_of(node: &IrNode) -> String {
    serde_json::to_value(node).unwrap()["key"]["name"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn action_button_mapping_default_order_1_to_5() {
    let out = global_branch(
        4,
        "PressMouseButton(1); PressMouseButton(2); PressMouseButton(3); PressMouseButton(4); PressMouseButton(5)",
    );
    let buttons: Vec<MacroMouseButton> = root_steps(find_candidate(&out, "pressed:4"))
        .iter()
        .map(|n| match n {
            IrNode::MouseDown { button } => *button,
            _ => panic!("expected MouseDown"),
        })
        .collect();
    assert_eq!(
        buttons,
        vec![
            MacroMouseButton::Left,
            MacroMouseButton::Middle,
            MacroMouseButton::Right,
            MacroMouseButton::X1,
            MacroMouseButton::X2
        ]
    );
}

#[test]
fn action_button_map_override_respected() {
    let opts = ParseOptions {
        ghub_action_button_map: Some(vec![
            MacroMouseButton::X2,
            MacroMouseButton::X1,
            MacroMouseButton::Left,
            MacroMouseButton::Right,
            MacroMouseButton::Middle,
        ]),
        ..ParseOptions::default()
    };
    let out = parse_with(
        &press_branch(4, "PressMouseButton(1); ReleaseMouseButton(2)"),
        opts,
    );
    assert!(!out.has_global_errors());
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
    assert_eq!(
        root_steps(c),
        &[
            IrNode::MouseDown {
                button: MacroMouseButton::X2
            },
            IrNode::MouseUp {
                button: MacroMouseButton::X1
            }
        ]
    );
}

#[test]
fn press_mouse_button_out_of_range_and_wrong_arity() {
    global_branch_error(4, "PressMouseButton(0)", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressMouseButton(6)", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressMouseButton()", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressMouseButton(1, 2)", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressMouseButton(true)", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressMouseButton(\"2\")", "LUA_BAD_API_ARG");
}

#[test]
fn press_mouse_button_float_non_integer_bad_api_arg() {
    global_branch_error(4, "PressMouseButton(1.5)", "LUA_BAD_API_ARG");
}

#[test]
fn press_and_release_mouse_button_rejects_second_param() {
    global_branch_error(4, "PressAndReleaseMouseButton(1, 50)", "LUA_BAD_API_ARG");
}

#[test]
fn press_and_release_mouse_button_valid_single_param_click() {
    let out = global_branch(4, "PressAndReleaseMouseButton(3)");
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[IrNode::MouseClick {
            button: MacroMouseButton::Right,
            hold_ms: Some(10)
        }]
    );
}

#[test]
fn press_key_name_case_and_alias_normalization() {
    let out = global_branch(
        4,
        "PressKey(\"LShift\"); PressKey(\"ctrl\"); ReleaseKey(\"ESC\")",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let steps = root_steps(find_candidate(&out, "pressed:4"));
    assert_eq!(key_name_of(&steps[0]), "LSHIFT");
    assert_eq!(key_name_of(&steps[1]), "LCTRL");
    assert_eq!(key_name_of(&steps[2]), "ESCAPE");
}

#[test]
fn press_key_extended_scancode_hex() {
    let out = global_branch(4, "PressKey(0x11D)");
    assert!(!out.has_global_errors());
    assert_eq!(
        key_name_of(&root_steps(find_candidate(&out, "pressed:4"))[0]),
        "RCTRL"
    );
}

#[test]
fn press_key_unknown_scan_code_error_preserved() {
    global_branch_error(4, "PressKey(0)", "LUA_UNKNOWN_SCANCODE");
    global_branch_error(4, "PressKey(999)", "LUA_UNKNOWN_SCANCODE");
}

#[test]
fn press_key_unknown_name_and_wrong_type() {
    global_branch_error(
        4,
        "PressKey(\"not_a_real_key_zzz\")",
        "LUA_UNKNOWN_KEY_NAME",
    );
    global_branch_error(4, "PressKey(true)", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressKey(nil)", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressKey(30.5)", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressKey(\"a\", \"b\")", "LUA_BAD_API_ARG");
}

#[test]
fn release_key_and_press_and_release_key_extra_arg_rejected() {
    global_branch_error(4, "ReleaseKey()", "LUA_BAD_API_ARG");
    global_branch_error(4, "PressAndReleaseKey(\"a\", 20)", "LUA_BAD_API_ARG");
}

#[test]
fn string_call_syntax_press_key_without_parens_supported() {
    let out = global_branch(4, "PressKey \"k\"");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        key_name_of(&root_steps(find_candidate(&out, "pressed:4"))[0]),
        "K"
    );
}

#[test]
fn sleep_boundaries_zero_and_600000_accepted() {
    let out = global_branch(4, "Sleep(0); Sleep(600000)");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[IrNode::DelayMs { ms: 0 }, IrNode::DelayMs { ms: 600_000 }]
    );
}

#[test]
fn sleep_invalid_values_rejected() {
    for expr in ["-1", "600001", "10.5", "\"50\"", "true", "nil"] {
        global_branch_error(4, &format!("Sleep({expr})"), "LUA_BAD_API_ARG");
    }
}

#[test]
fn sleep_wrong_arity_rejected() {
    global_branch_error(4, "Sleep()", "LUA_BAD_API_ARG");
    global_branch_error(4, "Sleep(10, 20)", "LUA_BAD_API_ARG");
}

#[test]
fn sleep_math_random_valid_bounds_and_equal() {
    let out = global_branch(
        4,
        "Sleep(math.random(10, 50)); Sleep(math.random(30, 30)); Sleep(math.random(0, 600000))",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[
            IrNode::RandomDelayMs {
                min_ms: 10,
                max_ms: 50
            },
            IrNode::RandomDelayMs {
                min_ms: 30,
                max_ms: 30
            },
            IrNode::RandomDelayMs {
                min_ms: 0,
                max_ms: 600_000
            },
        ]
    );
}

#[test]
fn sleep_math_random_invalid_bounds_rejected() {
    for args in ["50, 10", "-1, 10", "10, 600001", "1", "1, 2, 3", "1.5, 5"] {
        global_branch_error(4, &format!("Sleep(math.random({args}))"), "LUA_BAD_API_ARG");
    }
}

#[test]
fn math_random_outside_sleep_rejected() {
    global_branch_error(
        4,
        "local r = math.random(1, 5); Sleep(r)",
        "LUA_BAD_API_ARG",
    );
    global_branch_error(4, "math.random(1, 5)", "LUA_BAD_API_ARG");
}

#[test]
fn sleep_nested_runtime_api_bad_arg_or_unsupported_api() {
    let out = global_branch(4, "Sleep(GetRunningTime())");
    let c = find_candidate(&out, "pressed:4");
    assert!(c.has_errors());
    assert_eq!(c.program, core_types::IrProgram::sequence(vec![]));
}

#[test]
fn move_mouse_relative_limits_and_split_hint() {
    let ok = global_branch(4, "MoveMouseRelative(1000000, -1000000)");
    assert!(!ok.has_global_errors());
    let out = global_branch(4, "MoveMouseRelative(1000001, 0)");
    let c = find_candidate(&out, "pressed:4");
    assert!(candidate_error_codes(c).contains(&"LUA_BAD_API_ARG".to_string()));
    assert!(c.diagnostics.iter().any(|d| d.message.contains("拆分")));
    global_branch_error(4, "MoveMouseRelative(1)", "LUA_BAD_API_ARG");
}

#[test]
fn move_mouse_to_normalized_space_and_range() {
    let ok = global_branch(4, "MoveMouseTo(0, 65535); MoveMouseTo(12.5, 34.5)");
    assert!(!ok.has_global_errors(), "{:?}", ok.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&ok, "pressed:4"))[1],
        IrNode::MouseMoveAbsolute {
            x: 12.5,
            y: 34.5,
            space: CoordSpace::GHubNormalized65535
        }
    );
    global_branch_error(4, "MoveMouseTo(-1, 10)", "LUA_BAD_API_ARG");
    global_branch_error(4, "MoveMouseTo(10, 65536)", "LUA_BAD_API_ARG");
}

#[test]
fn move_mouse_to_virtual_pixels_and_range() {
    let ok = global_branch(4, "MoveMouseToVirtual(-1920, 300)");
    assert!(!ok.has_global_errors(), "{:?}", ok.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&ok, "pressed:4")),
        &[IrNode::MouseMoveAbsolute {
            x: -1920.0,
            y: 300.0,
            space: CoordSpace::VirtualDesktopPixels
        }]
    );
    global_branch_error(4, "MoveMouseToVirtual(3000000000, 0)", "LUA_BAD_API_ARG");
}

#[test]
fn move_mouse_wheel_valid_and_invalid_ranges() {
    let ok = global_branch(4, "MoveMouseWheel(120); MoveMouseWheel(-120)");
    assert!(!ok.has_global_errors());
    assert_eq!(root_steps(find_candidate(&ok, "pressed:4")).len(), 2);
    let out = global_branch(4, "MoveMouseWheel(0)");
    assert!(candidate_error_codes(find_candidate(&out, "pressed:4"))
        .contains(&"LUA_BAD_API_ARG".to_string()));
    let over = global_branch(4, "MoveMouseWheel(121)");
    let c = find_candidate(&over, "pressed:4");
    assert!(candidate_error_codes(c).contains(&"LUA_BAD_API_ARG".to_string()));
    assert!(c.diagnostics.iter().any(|d| d.message.contains("拆分")));
    global_branch_error(4, "MoveMouseWheel(-121)", "LUA_BAD_API_ARG");
}

#[test]
fn dynamic_condition_apis_report_dynamic_condition_per_matching_branch() {
    for api_expr in [
        "IsMouseButtonPressed(4)",
        "IsModifierPressed(\"lshift\")",
        "IsKeyLockOn(\"capslock\")",
        "GetMKeyState(\"MOUSE\")",
        "GetRunningTime() > 0",
        "GetDate() ~= nil",
        "GetMousePosition() ~= nil",
    ] {
        let src = format!(
            "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n  if {api_expr} then PressKey(\"a\") end\n elseif event == \"MOUSE_BUTTON_PRESSED\" and arg == 5 then\n  PressKey(\"b\")\n end\nend"
        );
        let out = parse(&src);
        assert!(
            !out.has_global_errors(),
            "{api_expr}: {:?}",
            out.diagnostics
        );
        let c4 = find_candidate(&out, "pressed:4");
        assert!(
            candidate_error_codes(c4).contains(&"LUA_DYNAMIC_CONDITION".to_string()),
            "{api_expr}: {:?}",
            c4.diagnostics
        );
        assert_eq!(c4.program, core_types::IrProgram::sequence(vec![]));
        assert!(!find_candidate(&out, "pressed:5").has_errors());
    }
}

#[test]
fn runtime_api_inside_arithmetic_in_condition_is_dynamic_condition() {
    let src = press_branch(
        4,
        "if GetRunningTime() - 100 < 500 then PressKey(\"a\") end",
    );
    assert_candidate_error(&src, "pressed:4", "LUA_DYNAMIC_CONDITION");
}

#[test]
fn non_whitelisted_apis_statement_position_unsupported_api_with_names() {
    for (stmt, name) in [
        ("IsMouseButtonPressed(4)", "IsMouseButtonPressed"),
        ("local a = IsModifierPressed(\"alt\")", "IsModifierPressed"),
        ("local t = GetDate()", "GetDate"),
        ("local x, y = GetMousePosition()", "GetMousePosition"),
        ("SetMKeyState(\"MOUSE\", 1)", "SetMKeyState"),
        ("PlayMacro(\"m\")", "PlayMacro"),
        ("PressMacro(\"m\")", "PressMacro"),
        ("ReleaseMacro(\"m\")", "ReleaseMacro"),
        ("AbortMacro()", "AbortMacro"),
        ("SetMouseDPITable(\"id\", 800)", "SetMouseDPITable"),
        ("SetMouseDPITableIndex(1)", "SetMouseDPITableIndex"),
    ] {
        let body = format!("{stmt}; PressKey(\"a\")");
        let out = global_branch(4, &body);
        let c = find_candidate(&out, "pressed:4");
        assert!(
            candidate_error_codes(c).contains(&"LUA_UNSUPPORTED_API".to_string()),
            "{stmt}: {:?}",
            c.diagnostics
        );
        assert!(
            c.diagnostics.iter().any(|d| d.message.contains(name)),
            "message must contain {name}: {:?}",
            c.diagnostics
        );
    }
}

#[test]
fn is_mouse_button_pressed_as_log_argument_rejected_unsupported_api() {
    global_branch_error(
        4,
        "OutputLogMessage(\"pressed=%s\", IsMouseButtonPressed(4))",
        "LUA_UNSUPPORTED_API",
    );
}

#[test]
fn unknown_function_and_method_call_rejected_with_name() {
    let out = global_branch(4, "MysteryFunc(1)");
    let c = find_candidate(&out, "pressed:4");
    assert!(c.diagnostics.iter().any(|d| {
        d.is_error() && d.code == "LUA_UNSUPPORTED_API" && d.message.contains("MysteryFunc")
    }));
    let m = global_branch(4, "obj:method(1)");
    let c2 = find_candidate(&m, "pressed:4");
    assert!(c2.has_errors());
}

#[test]
fn require_load_and_os_io_package_in_branch_blocked_candidate_only() {
    for (call, name) in [
        ("require(\"foo\")", "require"),
        ("loadstring(\"return 1\")", "loadstring"),
        ("load(\"return 1\")", "load"),
        ("dofile(\"x.lua\")", "dofile"),
        ("os.execute(\"whoami\")", "os.execute"),
        ("io.open(\"a.txt\", \"w\")", "io.open"),
        ("package.loadfile(\"a.lua\")", "package.loadfile"),
    ] {
        let src = format!(
            "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n  {call}\n elseif event == \"MOUSE_BUTTON_PRESSED\" and arg == 5 then\n  PressKey(\"b\")\n end\nend"
        );
        let out = parse(&src);
        assert!(!out.has_global_errors(), "{call}");
        let c4 = find_candidate(&out, "pressed:4");
        assert!(candidate_error_codes(c4).contains(&"LUA_UNSUPPORTED_API".to_string()));
        assert!(c4.diagnostics.iter().any(|d| d.message.contains(name)));
        assert!(!find_candidate(&out, "pressed:5").has_errors());
    }
}

#[test]
fn cancel_default_event_sets_flags_info_and_no_ir() {
    let out = global_branch(4, "CancelDefaultEvent(); PressKey(\"a\")");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(c.suggest_block_original);
    assert!(c.default_binding_suggestion.block_original);
    assert_eq!(root_steps(c).len(), 1);
    assert!(c.diagnostics.iter().any(|d| {
        d.severity == Severity::Info && d.message.contains("已转为建议拦截配置")
    }));
}

#[test]
fn cancel_default_event_rejects_arguments() {
    global_branch_error(4, "CancelDefaultEvent(true)", "LUA_BAD_API_ARG");
}

#[test]
fn cancel_default_event_preserved_on_blocked_candidate() {
    let src = press_branch(4, "CancelDefaultEvent(); PressKey(\"nonexistent_key_q\")");
    let out = assert_candidate_error(&src, "pressed:4", "LUA_UNKNOWN_KEY_NAME");
    let c = find_candidate(&out, "pressed:4");
    assert!(c.suggest_block_original);
    assert!(c.default_binding_suggestion.block_original);
}

#[test]
fn log_calls_in_branch_aggregated_single_warning() {
    let out = global_branch(
        4,
        "OutputLogMessage(\"one %d\", 1); OutputLogMessage(\"two\"); ClearLog(); PressKey(\"a\")",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors());
    let warns: Vec<_> = c
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.code == "LUA_LOG_IGNORED")
        .collect();
    assert_eq!(
        warns.len(),
        1,
        "log warnings must aggregate once: {:?}",
        c.diagnostics
    );
    assert!(
        warns[0].message.contains('3'),
        "message should mention count 3: {}",
        warns[0].message
    );
}

#[test]
fn output_log_message_in_loop_does_not_spam_diagnostics() {
    let out = global_branch(
        4,
        "for i = 1, 50 do OutputLogMessage(\"iter\", i); PressKey(i) end",
    );
    assert!(!out.has_global_errors());
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(
        c.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count(),
        1
    );
}

#[test]
fn top_level_log_and_clear_log_aggregate_global_messages_once() {
    let src = r#"
OutputLogMessage("boot")
OutputLogMessage("again")
ClearLog()
ClearLog()
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then PressKey("a") end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        out.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count(),
        1
    );
    assert_eq!(
        out.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Info)
            .count(),
        1
    );
}

#[test]
fn lcd_and_backlight_default_rejected_with_peripheral_fix() {
    for (call, name) in [
        ("OutputLCDMessage(\"hello\")", "OutputLCDMessage"),
        ("SetBacklightColor(255, 0, 0)", "SetBacklightColor"),
    ] {
        let src = press_branch(4, &format!("{call}\n    PressKey(\"a\")"));
        let out = assert_candidate_error(&src, "pressed:4", "LUA_UNSUPPORTED_API");
        let c = find_candidate(&out, "pressed:4");
        assert!(c.diagnostics.iter().any(|d| d.message.contains(name)));
        assert!(c.diagnostics.iter().any(|d| {
            d.suggested_fix.as_ref().map(|f| f.kind)
                == Some(SuggestedFixKind::IgnorePeripheralEffects)
        }));
    }
}

#[test]
fn lcd_and_backlight_ignored_when_global_option_enabled() {
    let opts = ParseOptions {
        ignore_peripheral_effects: true,
        ..ParseOptions::default()
    };
    let src = press_branch(
        4,
        "SetBacklightColor(255, 128, 0)\n    OutputLCDMessage(\"hi\")\n    PressKey(\"a\")",
    );
    let out = parse_with(&src, opts);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
    assert_eq!(root_steps(c).len(), 1);
    assert!(c
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Warning));
    assert!(c
        .downgrade_notes
        .iter()
        .any(|n| n.contains("灯效") || n.contains("LCD")));
}

#[test]
fn lcd_ignored_via_per_candidate_applied_fix_only_affects_target() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and (arg == 4 or arg == 5) then
    OutputLCDMessage("x")
  end
end
"#;
    let opts = ParseOptions {
        applied_fixes: vec![core_types::AppliedFix {
            candidate_key: Some("pressed:4".to_string()),
            kind: SuggestedFixKind::IgnorePeripheralEffects,
        }],
        ..ParseOptions::default()
    };
    let out = parse_with(src, opts);
    // Only pressed:4 ignores; after ignoring, branch has no action IR -> skipped_branches pressed:4.
    assert!(out.expect_skipped_for("pressed:4"));
    assert!(find_candidate(&out, "pressed:5").has_errors());
}

trait OutcomeSkippedExt {
    fn expect_skipped_for(&self, key: &str) -> bool;
}
impl OutcomeSkippedExt for core_types::ParseOutcome {
    fn expect_skipped_for(&self, key: &str) -> bool {
        self.skipped_branches.iter().any(|s| s.candidate_key == key)
    }
}

#[test]
fn lcd_only_ignored_branch_written_to_skipped_branches_without_candidate() {
    let opts = ParseOptions {
        ignore_peripheral_effects: true,
        ..ParseOptions::default()
    };
    let out = parse_with(&press_branch(4, "OutputLCDMessage(\"only lcd\")"), opts);
    assert!(out
        .skipped_branches
        .iter()
        .any(|s| s.candidate_key == "pressed:4" && s.reason.contains("仅包含配置/日志，已跳过")));
    assert!(maybe_candidate(&out, "pressed:4").is_none());
}

#[test]
fn enable_primary_mouse_button_events_top_level_and_constant_bool() {
    let out_true = parse(
        "EnablePrimaryMouseButtonEvents(true)\nfunction OnEvent(event, arg) if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then PressKey(\"a\") end end",
    );
    assert_eq!(out_true.enable_primary_mouse_button_events, Some(true));
    let out_const = parse(
        "local flag = true\nEnablePrimaryMouseButtonEvents(flag)\nfunction OnEvent(event, arg) if event == \"MOUSE_BUTTON_PRESSED\" and arg == 1 then PressKey(\"a\") end end",
    );
    assert_eq!(out_const.enable_primary_mouse_button_events, Some(true));
    let c1 = find_candidate(&out_const, "pressed:1");
    assert!(!c1
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Warning));
}

#[test]
fn left_button_candidate_warns_unless_primary_events_enabled() {
    let src_unset = "function OnEvent(event, arg) if event == \"MOUSE_BUTTON_PRESSED\" and arg == 1 then PressKey(\"a\") end end";
    let out_unset = parse(src_unset);
    assert!(find_candidate(&out_unset, "pressed:1")
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Warning && d.message.contains("左键")));

    let src_false = "EnablePrimaryMouseButtonEvents(false)\nfunction OnEvent(event, arg) if event == \"MOUSE_BUTTON_PRESSED\" and arg == 1 then PressKey(\"a\") end end";
    let out_false = parse(src_false);
    assert_eq!(out_false.enable_primary_mouse_button_events, Some(false));
    assert!(find_candidate(&out_false, "pressed:1")
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Warning));
}

#[test]
fn enable_primary_mouse_button_events_non_bool_rejected() {
    assert_global_error(
        "EnablePrimaryMouseButtonEvents(1)\nfunction OnEvent(event, arg) end",
        "LUA_BAD_API_ARG",
    );
}

#[test]
fn profile_activated_extracts_primary_mouse_setting_without_candidate() {
    let src = r#"
function OnEvent(event, arg)
  if event == "PROFILE_ACTIVATED" then
    EnablePrimaryMouseButtonEvents(true)
  elseif event == "PROFILE_DEACTIVATED" then
    EnablePrimaryMouseButtonEvents(false)
  end
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("a")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert!(out.enable_primary_mouse_button_events.is_some());
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
}

#[test]
fn profile_activated_actions_warn_globally_and_never_become_candidates() {
    let src = r#"
function OnEvent(event, arg)
  if event == "PROFILE_ACTIVATED" then
    PressKey("f1")
  end
  if event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("a")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:5"]);
    assert!(out.diagnostics.iter().any(|d| {
        d.severity == Severity::Warning && d.message.contains("不会自动生成宏")
    }));
}

#[test]
fn profile_deactivated_errors_downgraded_to_warning_not_blocking_others() {
    let src = r#"
function OnEvent(event, arg)
  if event == "PROFILE_DEACTIVATED" then
    PressKey("totally_unknown_key_name")
  end
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("a")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert!(!out.diagnostics.is_empty());
    assert!(out
        .diagnostics
        .iter()
        .all(|d| d.severity != Severity::Error));
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
    assert!(!find_candidate(&out, "pressed:4").has_errors());
}

#[test]
fn xmbc_preview_and_ir_serialization_shapes_match_fixture_style() {
    let out = global_branch(4, "PressKey(\"lctrl\"); PressAndReleaseKey(\"c\")");
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(
        serde_json::to_value(&c.program).unwrap(),
        json!({
            "irVersion": 1,
            "root": {
                "type": "sequence",
                "steps": [
                    { "type": "key_down", "key": { "kind": "named", "name": "LCTRL" } },
                    { "type": "key_tap", "key": { "kind": "named", "name": "C" }, "holdMs": 10 }
                ]
            }
        })
    );
}
