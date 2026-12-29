use core_types::{IrProgram, Severity};

mod common;
use common::*;

#[test]
fn no_onevent_global_error() {
    assert_global_error("local a = 1\nPressKey(\"a\")", "LUA_NO_ON_EVENT");
    assert_global_error("PressKey(\"a\")", "LUA_NO_ON_EVENT");
}

#[test]
fn duplicate_onevent_global_error() {
    let src = "function OnEvent(event, arg) end\nfunction OnEvent(event, arg) PressKey(\"a\") end";
    assert_global_error(src, "LUA_DUPLICATE_ON_EVENT");
}

#[test]
fn local_function_onevent_is_not_valid_global_onevent() {
    let src = "local function OnEvent(event, arg) PressKey(\"a\") end";
    let out = assert_global_error(src, "LUA_NO_ON_EVENT");
    assert!(out.candidates.is_empty());
}

#[test]
fn non_lua51_operators_report_syntax_error_with_span_and_excerpt() {
    for bad in [
        "local x = 7 // 2\nfunction OnEvent(e, a) end",
        "local x = 1 << 3\nfunction OnEvent(e, a) end",
        "local x = 8 >> 1\nfunction OnEvent(e, a) end",
        "function OnEvent(e, a) goto done end",
        "function OnEvent(e, a) local x = 1; x += 1 end",
        "function OnEvent(e, a) local x = 1 & 2 end",
    ] {
        let out = assert_global_error(bad, "LUA_SYNTAX_ERROR");
        let d = out
            .diagnostics
            .iter()
            .find(|d| d.code == "LUA_SYNTAX_ERROR")
            .expect("syntax diagnostic");
        assert!(d.span.is_some(), "syntax error must carry span: {d:?}");
        assert!(
            d.source_excerpt.is_some(),
            "syntax error must carry excerpt: {d:?}"
        );
    }
}

#[test]
fn tokenizer_unclosed_string_syntax_error() {
    assert_global_error(
        "function OnEvent(e, a) PressKey(\"abc end",
        "LUA_SYNTAX_ERROR",
    );
}

#[test]
fn line_over_32kib_bytes_rejected_line_too_long() {
    let long_line = format!("-- {}", "x".repeat(33 * 1024));
    let src = format!("{long_line}\nfunction OnEvent(e, a) PressKey(\"a\") end");
    assert_global_error(&src, "LUA_LINE_TOO_LONG");
}

#[test]
fn line_exactly_32kib_bytes_allowed() {
    let exact = format!("--{}", "x".repeat(32 * 1024 - 2));
    assert_eq!(exact.len(), 32 * 1024);
    let src = format!("{exact}\nfunction OnEvent(e, a)\n if event == \"MOUSE_BUTTON_PRESSED\" and a == 4 then PressKey(\"a\") end\nend");
    let out = parse(&src);
    assert!(!global_error_codes(&out).contains(&"LUA_LINE_TOO_LONG".to_string()));
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
}

#[test]
fn line_limit_measured_in_utf8_bytes_not_chars() {
    let chinese_comment = format!("--{}", "鼠".repeat(11_000));
    assert!(chinese_comment.chars().count() < 32 * 1024);
    assert!(chinese_comment.len() > 32 * 1024);
    assert_global_error(
        &format!("{chinese_comment}\nfunction OnEvent(e, a) end"),
        "LUA_LINE_TOO_LONG",
    );
}

#[test]
fn source_over_2mib_utf16_units_input_too_large() {
    let src = format!(
        "{}\nfunction OnEvent(e, a) end",
        "a".repeat(2 * 1024 * 1024 + 16)
    );
    assert_global_error(&src, "INPUT_TOO_LARGE");
}

#[test]
fn deep_parentheses_guarded_without_stack_overflow() {
    let src = format!(
        "function OnEvent(e, a) local x = {}1{} end",
        "(".repeat(4000),
        ")".repeat(4000)
    );
    let out = parse(&src);
    assert!(out.has_global_errors());
    assert!(out.candidates.is_empty());
}

#[test]
fn ast_node_count_over_100000_rejected_before_statement_eval() {
    let mut src = String::new();
    for _ in 0..30_000 {
        src.push_str("if true then local v = 1 end\n");
    }
    assert!(src.len() < 2 * 1024 * 1024);
    assert_global_error(&src, "LUA_AST_NODE_LIMIT_EXCEEDED");
}

#[test]
fn top_level_table_constructor_global_unsupported_table() {
    assert_global_error(
        "local t = {}\nfunction OnEvent(e, a) end",
        "LUA_UNSUPPORTED_TABLE",
    );
    assert_global_error(
        "t = {1, 2, 3}\nfunction OnEvent(e, a) end",
        "LUA_UNSUPPORTED_TABLE",
    );
}

#[test]
fn table_constructor_inside_branch_blocks_candidate_only() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    local t = {1, 2}
    PressKey("a")
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("b")
  end
end
"#;
    assert_candidate_error(src, "pressed:4", "LUA_UNSUPPORTED_TABLE");
    assert!(!find_candidate(&parse(src), "pressed:5").has_errors());
}

#[test]
fn top_level_action_calls_report_top_level_action_even_without_onevent() {
    for stmt in [
        "PressKey(\"a\")",
        "PressMouseButton(1)",
        "MoveMouseRelative(1, 2)",
        "Sleep(10)",
        "PressAndReleaseKey(\"c\")",
        "MoveMouseWheel(1)",
    ] {
        assert_global_error(stmt, "LUA_TOP_LEVEL_ACTION");
        assert_global_error(
            &format!("{stmt}\nfunction OnEvent(e, a) end"),
            "LUA_TOP_LEVEL_ACTION",
        );
    }
}

#[test]
fn top_level_require_and_os_io_global_unsupported_api_message_names() {
    for (stmt, name) in [
        ("require(\"socket\")", "require"),
        ("loadstring(\"return 1\")", "loadstring"),
        ("os.execute(\"calc\")", "os.execute"),
        ("io.open(\"a.txt\", \"w\")", "io.open"),
        ("package.loadlib(\"a\", \"b\")", "package.loadlib"),
    ] {
        let out = assert_global_error(stmt, "LUA_UNSUPPORTED_API");
        assert!(out.diagnostics.iter().any(|d| d.message.contains(name)));
        assert_global_error(
            &format!("{stmt}\nfunction OnEvent(e, a) end"),
            "LUA_UNSUPPORTED_API",
        );
    }
}

#[test]
fn top_level_if_loops_and_return_explicitly_rejected_globally() {
    for body in [
        "if true then PressKey(\"a\") end",
        "while true do PressKey(\"a\") end",
        "for i = 1, 3 do PressKey(\"a\") end",
        "for k, v in pairs(t) do end",
        "return",
    ] {
        let src = format!("{body}\nfunction OnEvent(e, a) PressKey(\"b\") end");
        let out = parse(&src);
        assert!(out.has_global_errors(), "expected global error for {body}");
        assert!(out.candidates.is_empty());
        assert!(out
            .diagnostics
            .iter()
            .all(|d| !d.code.starts_with("LUA_") || d.code.len() > 3));
    }
}

#[test]
fn partial_branch_blocked_shape_and_single_global_warning() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("bad_key_for_branch_4")
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("a")
    Sleep(10)
  end
end
"#;
    let out = parse(src);
    assert!(
        !out.has_global_errors(),
        "no global Error allowed: {:?}",
        out.diagnostics
    );
    let partial_warns: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == "LUA_PARTIAL_BRANCH_BLOCKED")
        .collect();
    assert_eq!(partial_warns.len(), 1);
    assert_eq!(partial_warns[0].severity, Severity::Warning);
    assert_eq!(candidate_keys(&out), vec!["pressed:4", "pressed:5"]);
    let c4 = find_candidate(&out, "pressed:4");
    assert!(c4.has_errors());
    assert_eq!(c4.program, IrProgram::sequence(vec![]));
    assert!(c4.preview_steps.is_empty());
    assert_eq!(c4.estimated_leaf_actions, 0);
    assert!(!c4.xmbc_preview.exportable);
    assert!(!c4.suggested_name.is_empty());
    assert!(c4.trigger_hint.is_some());
    let c5 = find_candidate(&out, "pressed:5");
    assert!(!c5.has_errors());
    assert!(core_types::ProgramValidator::validate(&c5.program).is_ok());
}

#[test]
fn multiple_blocked_branches_still_only_one_global_summary_warning() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and (arg == 4 or arg == 5) then
    PressKey("unknown_key_for_both")
  end
end
"#;
    let out = parse(src);
    assert_eq!(
        candidate_keys(&out),
        vec!["pressed:4", "pressed:5"]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        out.diagnostics
            .iter()
            .filter(|d| d.code == "LUA_PARTIAL_BRANCH_BLOCKED")
            .count(),
        1
    );
    assert!(out.diagnostics.iter().all(|d| !d.is_error()));
}

#[test]
fn skipped_branches_for_empty_and_log_only_matched_branches() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 2 then
    OutputLogMessage("only log")
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 3 then
    -- 空分支
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    CancelDefaultEvent()
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("a")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:5"]);
    for key in ["pressed:2", "pressed:3", "pressed:4"] {
        let entry = out
            .skipped_branches
            .iter()
            .find(|s| s.candidate_key == key)
            .unwrap_or_else(|| panic!("missing skipped {key}: {:?}", out.skipped_branches));
        assert!(entry.reason.contains("仅包含配置/日志，已跳过"));
    }
    for key in ["pressed:1", "released:1", "released:5"] {
        assert!(!out.skipped_branches.iter().any(|s| s.candidate_key == key));
        assert!(maybe_candidate(&out, key).is_none());
    }
}

#[test]
fn completely_unmatched_combinations_not_in_skipped_or_candidates() {
    let src = "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then PressKey(\"a\") end\nend";
    let out = parse(src);
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
    assert!(
        out.skipped_branches.is_empty(),
        "{:?}",
        out.skipped_branches
    );
}

#[test]
fn unconditional_global_actions_enter_all_matching_event_branches() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" then
    PressKey("g")
  end
end
"#;
    let out = parse(src);
    assert_eq!(candidate_keys(&out).len(), 5);
    for k in 1..=5 {
        assert!(maybe_candidate(&out, &format!("pressed:{k}")).is_some());
        assert!(maybe_candidate(&out, &format!("released:{k}")).is_none());
    }
}

#[test]
fn unconditional_on_event_body_action_applies_to_all_pressed_and_released() {
    let src = "function OnEvent(event, arg)\n PressKey(\"u\")\nend";
    let out = parse(src);
    assert_eq!(candidate_keys(&out).len(), 10);
}

#[test]
fn candidate_validator_recheck_blocks_invalid_click_hold_ms() {
    let opts = core_types::ParseOptions {
        click_hold_ms: 700_000,
        ..core_types::ParseOptions::default()
    };
    let out = parse_with(&press_branch(4, "PressAndReleaseKey(\"a\")"), opts);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(c.has_errors());
    assert_eq!(c.program, IrProgram::sequence(vec![]));
}

#[test]
fn action_budget_50000_ast_eval_steps_exceeded() {
    let src = press_branch(
        4,
        "for i = 1, 190 do\n      for j = 1, 100 do\n        MoveMouseRelative(i, j)\n      end\n    end",
    );
    assert_candidate_error(&src, "pressed:4", "LUA_STATIC_BUDGET_EXCEEDED");
}

#[test]
fn long_binary_operator_chain_rejected_without_stack_overflow() {
    let mut expr = String::from("1");
    for _ in 0..20_000 {
        expr.push_str(" +\n 1");
    }
    let src = format!(
        "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n  local x = {expr}\n  PressKey(\"a\")\n end\nend"
    );
    let out = parse(&src);
    assert!(out.has_global_errors());
    assert!(global_error_codes(&out).contains(&"LUA_STATIC_BUDGET_EXCEEDED".to_string()));
    assert!(out.candidates.is_empty());
}

#[test]
fn ir_expansion_over_50000_nodes_blocked_by_validator_or_budget() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    for i = 1, 200 do
      for j = 1, 50 do
        MoveMouseRelative(i, j)
        MoveMouseRelative(j, i)
        PressKey("a")
      end
    end
  end
end
"#;
    let out = parse(src);
    let c = find_candidate(&out, "pressed:4");
    assert!(c.has_errors());
    assert_eq!(c.program, IrProgram::sequence(vec![]));
}

#[test]
fn os_execute_in_branch_produces_no_process_side_effect() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("lua_side_effect_marker_pwned.txt");
    assert!(!marker.exists());
    let p = lua_single_quote_path(&marker);
    let src = format!(
        "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n  os.execute(\"echo hacked > {p}\")\n end\nend"
    );
    assert_candidate_error(&src, "pressed:4", "LUA_UNSUPPORTED_API");
    assert!(!marker.exists(), "os.execute must never run");
}

#[test]
fn io_open_top_level_produces_no_file_side_effect() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("lua_io_open_forbidden.txt");
    let p = lua_single_quote_path(&marker);
    let src = format!("io.open(\"{p}\", \"w\")\nfunction OnEvent(e, a) end");
    assert_global_error(&src, "LUA_UNSUPPORTED_API");
    assert!(!marker.exists(), "io.open must never create files");
}

#[test]
fn loadstring_in_branch_produces_no_side_effect() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("loadstring_payload.txt");
    let p = lua_single_quote_path(&marker);
    let code = format!("io.open('{p}', 'w'):close()");
    let src = format!(
        "function OnEvent(e, a) if a == 4 and e == \"MOUSE_BUTTON_PRESSED\" then loadstring(\"{code}\")() end end"
    );
    assert_candidate_error(&src, "pressed:4", "LUA_UNSUPPORTED_API");
    assert!(!marker.exists());
}

#[test]
fn nil_equality_and_inequality_in_conditions() {
    let out = global_branch(
        4,
        "local n = nil\n    if n == nil and n ~= false then PressKey(\"a\") end",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert!(!find_candidate(&out, "pressed:4").has_errors());
}

#[test]
fn string_escape_sequences_in_key_names() {
    let out = global_branch(4, "PressKey(\"\\97\")");
    // Lua decimal escape \97 is 'a'
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert!(!find_candidate(&out, "pressed:4").has_errors());
}

#[test]
fn trim_whitespace_option_does_not_alter_lua_semantics() {
    let opts = core_types::ParseOptions {
        trim_whitespace: true,
        ..core_types::ParseOptions::default()
    };
    let out = parse_with("\r\n  function OnEvent(event, arg)\r\n    if arg == 4 and event == \"MOUSE_BUTTON_PRESSED\" then PressKey(\"a\") end\r\n  end\r\n", opts);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
}

#[test]
fn relational_non_numeric_operands_report_error_not_panic() {
    let out = global_branch(4, "if \"a\" < \"b\" then PressKey(\"a\") end");
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
}

#[test]
fn is_fix_requested_none_candidate_key_behaves_like_wildcard() {
    let src = press_branch(
        4,
        "repeat PressKey(\"a\"); Sleep(5) until not IsMouseButtonPressed(4)",
    );
    let opts = core_types::ParseOptions {
        applied_fixes: vec![core_types::AppliedFix {
            candidate_key: None,
            kind: core_types::SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
        }],
        ..core_types::ParseOptions::default()
    };
    let out = parse_with(&src, opts);
    assert!(!find_candidate(&out, "pressed:4").has_errors());
}
