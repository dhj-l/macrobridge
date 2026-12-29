use core_types::{IrNode, MacroMouseButton};

mod common;
use common::*;

#[test]
fn local_constant_arithmetic_plus_minus_mul_div_mod() {
    let out = global_branch(
        4,
        "local a = 2 + 3 * 4\n    local b = (10 - 4) / 3\n    local c = 10 % 4\n    Sleep(a - b - c)",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(root_steps(c), &[IrNode::DelayMs { ms: 10 }]);
}

#[test]
fn unary_minus_and_hex_literals_supported() {
    let out = global_branch(
        4,
        "local d = -(-20) + 0x10\n    MoveMouseRelative(d - 32, -d)",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[IrNode::MouseMoveRelative { dx: 4, dy: -36 }]
    );
}

#[test]
fn constant_string_concat_supported_for_key_names() {
    let out = global_branch(4, "local prefix = \"l\"\n    PressKey(prefix .. \"ctrl\")");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4"))[0],
        IrNode::KeyDown {
            key: core_types::KeyRef::named("LCTRL")
        }
    );
}

#[test]
fn boolean_and_nil_constants_in_conditions() {
    let src = r#"
function OnEvent(event, arg)
  local yes = true
  local no = false
  local nothing = nil
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    if yes and not no and nothing == nil and no == false then
      PressKey("a")
    end
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
}

#[test]
fn inner_block_local_shadowing_outer_constant_allowed() {
    let out = global_branch(
        4,
        "local b = 1\n    do local b = 2; PressMouseButton(b) end\n    PressMouseButton(b)",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[
            IrNode::MouseDown {
                button: MacroMouseButton::Middle
            },
            IrNode::MouseDown {
                button: MacroMouseButton::Left
            }
        ]
    );
}

#[test]
fn if_branch_local_does_not_leak_to_outer_scope() {
    let out = global_branch(
        4,
        "if arg == 4 then local inner = 1 end\n    PressKey(inner)",
    );
    assert!(!out.has_global_errors());
    let c = find_candidate(&out, "pressed:4");
    assert!(candidate_error_codes(c).contains(&"LUA_DYNAMIC_VARIABLE".to_string()));
}

#[test]
fn duplicate_local_in_same_scope_rejected_mutable_local() {
    global_branch_error(
        4,
        "local x = 1; local x = 2; PressKey(\"a\")",
        "LUA_MUTABLE_LOCAL_UNSUPPORTED",
    );
}

#[test]
fn non_local_reassignment_to_local_rejected() {
    global_branch_error(
        4,
        "local x = 1\n    x = x + 1\n    PressKey(\"a\")",
        "LUA_MUTABLE_LOCAL_UNSUPPORTED",
    );
}

#[test]
fn non_local_reassignment_of_arg_rejected() {
    global_branch_error(
        4,
        "arg = 5\n    PressKey(\"a\")",
        "LUA_MUTABLE_LOCAL_UNSUPPORTED",
    );
}

#[test]
fn undeclared_global_assignment_inside_branch_rejected() {
    global_branch_error(
        4,
        "global_counter = 1\n    PressKey(\"a\")",
        "LUA_DYNAMIC_VARIABLE",
    );
}

#[test]
fn undefined_variable_read_reports_dynamic_variable() {
    global_branch_error(4, "PressKey(missing_key_name)", "LUA_DYNAMIC_VARIABLE");
}

#[test]
fn cross_branch_local_does_not_leak_into_other_candidate() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    local only4 = "a"
    PressKey(only4)
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey(only4)
  end
end
"#;
    assert_candidate_error(src, "pressed:5", "LUA_DYNAMIC_VARIABLE");
    let out = parse(src);
    assert!(!find_candidate(&out, "pressed:4").has_errors());
}

#[test]
fn table_index_read_in_branch_reports_unsupported_table() {
    global_branch_error(4, "PressKey(t[\"a\"])", "LUA_UNSUPPORTED_TABLE");
}

#[test]
fn top_level_constants_inherited_by_all_matching_candidates() {
    let src = r#"
local BTN = 4
local KEY = "b"
local DELAY = 25 * 2
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == BTN then
    PressKey(KEY)
    Sleep(DELAY)
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[
            IrNode::KeyDown {
                key: core_types::KeyRef::named("B")
            },
            IrNode::DelayMs { ms: 50 }
        ]
    );
}

#[test]
fn top_level_global_assignment_constant_allowed() {
    let src = "BTN = 5\nfunction OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == BTN then PressKey(2) end\nend";
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:5"]);
}

#[test]
fn top_level_constant_reassignment_is_global_error() {
    let src = "local X = 1\nX = 2\nfunction OnEvent(event, arg) PressKey(\"a\") end";
    let out = parse(src);
    assert!(out.has_global_errors());
    assert!(global_error_codes(&out).contains(&"LUA_MUTABLE_LOCAL_UNSUPPORTED".to_string()));
    assert!(out.candidates.is_empty());
}

#[test]
fn top_level_constant_undefined_reference_is_global_dynamic_variable() {
    let src = "local X = UNDEFINED_GLOBAL\nfunction OnEvent(event, arg) PressKey(\"a\") end";
    assert_global_error(src, "LUA_DYNAMIC_VARIABLE");
}

#[test]
fn top_level_constant_overriding_api_name_rejected() {
    let src = "local PressKey = 4\nfunction OnEvent(event, arg) PressMouseButton(PressKey) end";
    assert_global_error(src, "LUA_UNSUPPORTED_API");
}

#[test]
fn helper_function_basic_inline_and_top_level_order_after_onevent() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    do_click()
  end
end
function do_click()
  PressMouseButton(1)
  Sleep(30)
  ReleaseMouseButton(1)
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(root_steps(find_candidate(&out, "pressed:4")).len(), 3);
}

#[test]
fn local_helper_function_inline_supported() {
    let src = r#"
local function tap(a_key)
  PressAndReleaseKey(a_key)
end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    tap("c")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:5"))[0].kind_str(),
        "key_tap"
    );
}

#[test]
fn helper_multiple_params_value_substitution() {
    let src = r#"
local function seq(k, ms, b)
  PressKey(k)
  Sleep(ms)
  ReleaseKey(k)
  PressMouseButton(b)
end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    local k = "d"
    seq(k, 15 + 5, 2)
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let steps = root_steps(find_candidate(&out, "pressed:4"));
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[1], IrNode::DelayMs { ms: 20 });
    assert_eq!(
        steps[3],
        IrNode::MouseDown {
            button: MacroMouseButton::Middle
        }
    );
}

#[test]
fn helper_missing_args_filled_with_nil() {
    let src = r#"
local function check(k, extra)
  if extra == nil then
    PressKey(k)
  else
    PressKey("x")
  end
end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    check("q")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        serde_json::to_value(&root_steps(find_candidate(&out, "pressed:4"))[0]).unwrap()["key"]
            ["name"],
        "Q"
    );
}

#[test]
fn helper_more_args_than_formals_bad_api_arg() {
    let src = format!(
        "local function h(a) PressKey(a) end\n{}",
        press_branch(4, "h(\"a\", \"b\")")
    );
    assert_candidate_error(&src, "pressed:4", "LUA_BAD_API_ARG");
}

#[test]
fn helper_bare_return_ends_only_inline_call_not_branch() {
    let src = r#"
local function maybe(k)
  if k == "skip" then return end
  PressKey(k)
end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    maybe("skip")
    maybe("z")
    PressKey("q")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(root_steps(find_candidate(&out, "pressed:4")).len(), 2);
}

#[test]
fn branch_bare_return_stops_rest_of_branch() {
    let out = global_branch(
        4,
        "PressKey(\"a\"); if true then return end; PressKey(\"b\")",
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(root_steps(find_candidate(&out, "pressed:4")).len(), 1);
}

#[test]
fn helper_single_return_value_usable_in_expression() {
    let src = r#"
local function double(n) return n * 2 end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressMouseButton(double(1))
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4")),
        &[IrNode::MouseDown {
            button: MacroMouseButton::Middle
        }]
    );
}

#[test]
fn helper_multi_return_values_rejected_bad_api_arg() {
    let src = format!(
        "local function two() return 1, 2 end\n{}",
        press_branch(4, "local a = two(); PressKey(\"a\")")
    );
    assert_candidate_error(&src, "pressed:4", "LUA_BAD_API_ARG");
}

#[test]
fn helper_local_variables_isolated_between_calls() {
    let src = r#"
local function once()
  local tmp = "m"
  PressKey(tmp)
end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    once()
    once()
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(root_steps(find_candidate(&out, "pressed:4")).len(), 2);
}

#[test]
fn helper_can_read_global_event_and_arg_bindings() {
    let src = r#"
local function check_arg()
  if event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("p")
  end
end
function OnEvent(event, arg)
  check_arg()
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:5"]);
}

#[test]
fn inline_depth_exactly_16_allowed() {
    let mut src = String::new();
    for i in 1..=16 {
        if i < 16 {
            src.push_str(&format!("function f{i}() f{}() end\n", i + 1));
        } else {
            src.push_str("function f16() PressKey(\"a\") end\n");
        }
    }
    src.push_str("function OnEvent(event, arg) if arg == 4 and event == \"MOUSE_BUTTON_PRESSED\" then f1() end end");
    let out = parse(&src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
}

#[test]
fn inline_depth_17_exceeds_budget() {
    let mut src = String::new();
    for i in 1..=17 {
        if i < 17 {
            src.push_str(&format!("function f{i}() f{}() end\n", i + 1));
        } else {
            src.push_str("function f17() PressKey(\"a\") end\n");
        }
    }
    src.push_str("function OnEvent(event, arg) if arg == 4 and event == \"MOUSE_BUTTON_PRESSED\" then f1() end end");
    assert_candidate_error(&src, "pressed:4", "LUA_STATIC_BUDGET_EXCEEDED");
}

#[test]
fn inline_total_calls_over_1000_exceeds_budget() {
    let src = r#"
local function h() Sleep(1) end
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    for i = 1, 40 do
      for j = 1, 30 do
        MoveMouseRelative(i, j)
        h()
      end
    end
  end
end
"#;
    assert_candidate_error(src, "pressed:4", "LUA_STATIC_BUDGET_EXCEEDED");
}

#[test]
fn direct_recursion_detected_in_call_graph_even_if_uncalled() {
    let src = r#"
function loop_forever()
  loop_forever()
end
function OnEvent(event, arg)
  if arg == 4 and event == "MOUSE_BUTTON_PRESSED" then PressKey("a") end
end
"#;
    assert_global_error(src, "LUA_RECURSION_UNSUPPORTED");
}

#[test]
fn indirect_recursion_cycle_detected_in_call_graph_even_if_uncalled() {
    let src = r#"
local function a() b() end
local function b() c() end
local function c() a() end
function OnEvent(event, arg)
  if arg == 4 and event == "MOUSE_BUTTON_PRESSED" then PressKey("a") end
end
"#;
    assert_global_error(src, "LUA_RECURSION_UNSUPPORTED");
}

#[test]
fn self_recursion_called_in_branch_is_global_recursion_error() {
    let src = r#"
local function r() r() end
function OnEvent(event, arg)
  if arg == 4 and event == "MOUSE_BUTTON_PRESSED" then r() end
end
"#;
    assert_global_error(src, "LUA_RECURSION_UNSUPPORTED");
}

#[test]
fn duplicate_helper_function_names_global_error() {
    let src = "local function f() PressKey(\"a\") end\nfunction f() PressKey(\"b\") end\nfunction OnEvent(event, arg) end";
    let out = parse(src);
    assert!(out.has_global_errors());
    assert!(out.candidates.is_empty());
}

#[test]
fn helper_name_overwriting_builtin_api_rejected_global() {
    let src = "function PressMouseButton(n) end\nfunction OnEvent(event, arg) end";
    assert_global_error(src, "LUA_UNSUPPORTED_API");
}

#[test]
fn helper_variadic_parameters_rejected_global() {
    let src = "local function f(...) PressKey(\"a\") end\nfunction OnEvent(event, arg) end";
    let out = parse(src);
    assert!(out.has_global_errors());
    assert!(out.candidates.is_empty());
}

#[test]
fn helper_declared_inside_onevent_rejected_in_candidate() {
    let out = global_branch(
        4,
        "local function inner() PressKey(\"a\") end\n    PressKey(\"a\")",
    );
    let c = find_candidate(&out, "pressed:4");
    assert!(c.has_errors());
    assert_eq!(c.program, core_types::IrProgram::sequence(Vec::new()));
}

#[test]
fn dead_branch_helper_errors_do_not_block_unmatched_candidates() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("a")
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey(99999)
  end
end
"#;
    let out = parse(src);
    assert_eq!(candidate_keys(&out), vec!["pressed:4", "pressed:5"]);
    assert!(!find_candidate(&out, "pressed:4").has_errors());
    assert!(find_candidate(&out, "pressed:5").has_errors());
}
