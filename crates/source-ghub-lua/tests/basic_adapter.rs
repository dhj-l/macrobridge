use core_types::{
    choose_auto_adapter_id, DetectionResult, MacroSourceAdapter, ParseOptions, PlaybackMode,
    Severity, TriggerEventKind, DEFAULT_CLICK_HOLD_MS,
};
use source_ghub_lua::{GhubLuaAdapter, ADAPTER_ID, ADAPTER_VERSION, DISPLAY_NAME};

mod common;
use common::*;

#[test]
#[allow(clippy::default_constructed_unit_structs)]
fn adapter_public_metadata_and_default() {
    let a = GhubLuaAdapter::new();
    let b = GhubLuaAdapter;
    let c = GhubLuaAdapter::default();
    for ad in [a, b, c] {
        assert_eq!(ad.id(), ADAPTER_ID);
        assert_eq!(ad.id(), "ghub.lua.static");
        assert_eq!(ad.version(), ADAPTER_VERSION);
        assert_eq!(ad.version(), "1.0.0");
        assert_eq!(ad.display_name(), DISPLAY_NAME);
        assert_eq!(ad.display_name(), "罗技 G HUB Lua（静态子集）");
    }
}

#[test]
fn detect_strong_lua_script_high_score_chinese_evidence() {
    let ad = GhubLuaAdapter::new();
    let d = ad.detect(&input(
        "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then PressKey(\"a\") end\nend",
    ));
    assert_eq!(d.adapter_id, ADAPTER_ID);
    assert!(d.confidence >= 85, "confidence {}", d.confidence);
    assert!(!d.evidence.is_empty());
    assert!(d
        .evidence
        .iter()
        .any(|e| e.chars().any(|ch| ch >= '\u{4e00}')));
}

#[test]
fn detect_press_mouse_feature_without_full_ast_high_score() {
    let ad = GhubLuaAdapter::new();
    let d = ad.detect(&input(
        "function OnEvent(event, arg)\nPressMouseButton(4)\nend",
    ));
    assert!(d.confidence >= 85);
}

#[test]
fn detect_pure_xmbc_text_low_score() {
    let ad = GhubLuaAdapter::new();
    let d = ad.detect(&input("{CTRL}C{WAITMS:50}{LMBD}{LMBU}"));
    assert!(d.confidence < 30, "confidence {}", d.confidence);
}

#[test]
fn detect_plain_text_low_score_and_choose_auto_none() {
    let ad = GhubLuaAdapter::new();
    let d = ad.detect(&input("hello world plain note"));
    assert!(d.confidence < 30);
    assert!(choose_auto_adapter_id(&[d]).is_none());
}

#[test]
fn detect_lua_vs_xmbc_auto_selection_picks_lua() {
    let ad = GhubLuaAdapter::new();
    let lua = ad.detect(&input(
        "function OnEvent(e, a) if a == 5 then PressMouseButton(1) end end",
    ));
    let other = DetectionResult {
        adapter_id: "xmbc.simkeys".to_string(),
        confidence: 20,
        evidence: vec![],
    };
    assert_eq!(
        choose_auto_adapter_id(&[lua, other]),
        Some(ADAPTER_ID.to_string())
    );
}

#[test]
fn detect_does_not_run_ast_or_panic_on_malformed_lua() {
    let ad = GhubLuaAdapter::new();
    let d = ad.detect(&input("function OnEvent((( PressKey("));
    assert!(d.confidence >= 50);
}

#[test]
fn single_press_key_branch_produces_expected_candidate() {
    let out = global_branch(4, "PressKey(\"a\")");
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:4".to_string()]);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors());
    assert!(!c.suggested_name.is_empty());
    assert_eq!(c.preview_steps.len(), 1);
    assert_eq!(c.estimated_leaf_actions, 1);
}

#[test]
fn trigger_hint_and_default_binding_mode_consistent() {
    let out = global_branch(4, "PressKey(\"a\")");
    let c = find_candidate(&out, "pressed:4");
    let hint = c.trigger_hint.as_ref().expect("trigger hint");
    assert_eq!(hint.mouse_button, Some(core_types::PhysicalMouseButton::X1));
    assert_eq!(hint.event, Some(TriggerEventKind::Pressed));
    assert_eq!(hint.playback_mode, Some(PlaybackMode::OnPress));
    assert_eq!(
        c.default_binding_suggestion.mode,
        hint.playback_mode.unwrap()
    );
    assert!(c.default_binding_suggestion.block_original);
}

#[test]
fn anti_confusion_arg2_right_and_action2_middle() {
    let out = global_branch(2, "PressMouseButton(2)");
    let c = find_candidate(&out, "pressed:2");
    assert_eq!(
        c.trigger_hint.as_ref().and_then(|h| h.mouse_button),
        Some(core_types::PhysicalMouseButton::Right)
    );
    assert_eq!(
        root_steps(c),
        &[core_types::IrNode::MouseDown {
            button: core_types::MacroMouseButton::Middle
        }]
    );
    assert!(!c.default_binding_suggestion.block_original);
}

#[test]
fn anti_confusion_arg3_middle_and_action3_right() {
    let out = global_branch(3, "PressMouseButton(3)");
    let c = find_candidate(&out, "pressed:3");
    assert_eq!(
        c.trigger_hint.as_ref().and_then(|h| h.mouse_button),
        Some(core_types::PhysicalMouseButton::Middle)
    );
    assert_eq!(
        root_steps(c),
        &[core_types::IrNode::MouseDown {
            button: core_types::MacroMouseButton::Right
        }]
    );
    assert!(c.default_binding_suggestion.block_original);
}

#[test]
fn physical_mouse_mapping_all_five_args() {
    use core_types::PhysicalMouseButton::*;
    for (arg, expected) in [(1, Left), (2, Right), (3, Middle), (4, X1), (5, X2)] {
        let src = format!(
            "function OnEvent(event, arg) if event == \"MOUSE_BUTTON_PRESSED\" then PressMouseButton({arg}) end end"
        );
        let out = parse(&src);
        let key = format!("pressed:{arg}");
        let c = find_candidate(&out, &key);
        assert_eq!(
            c.trigger_hint.as_ref().and_then(|h| h.mouse_button),
            Some(expected)
        );
    }
}

#[test]
fn released_candidates_have_released_trigger_event() {
    let src = "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_RELEASED\" and arg == 5 then ReleaseKey(\"c\") end\nend";
    let out = parse(src);
    assert_eq!(candidate_keys(&out), vec!["released:5".to_string()]);
    let c = find_candidate(&out, "released:5");
    assert_eq!(
        c.trigger_hint.as_ref().and_then(|h| h.event),
        Some(TriggerEventKind::Released)
    );
    assert_eq!(
        c.trigger_hint.as_ref().and_then(|h| h.mouse_button),
        Some(core_types::PhysicalMouseButton::X2)
    );
}

#[test]
fn xmbc_preview_placeholder_shape() {
    let out = global_branch(4, "PressKey(\"a\")");
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.xmbc_preview.exportable);
    assert!(c.xmbc_preview.preview_text.is_none());
    assert_eq!(
        c.xmbc_preview.message.as_deref(),
        Some("XMBC 预览将在后端汇总时由导出器生成")
    );
    assert!(c.xmbc_preview.diagnostics.is_empty());
}

#[test]
fn multi_if_elseif_else_selects_only_matching_branch() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("a")
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("b")
  elseif event == "MOUSE_BUTTON_RELEASED" and arg == 4 then
    PressKey("c")
  else
    PressKey("d")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        candidate_keys(&out),
        vec![
            "pressed:1",
            "pressed:2",
            "pressed:3",
            "pressed:4",
            "pressed:5",
            "released:1",
            "released:2",
            "released:3",
            "released:4",
            "released:5"
        ]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>()
    );
    assert_eq!(
        root_steps(find_candidate(&out, "pressed:4"))[0].kind_str(),
        "key_down"
    );
    let c5 = find_candidate(&out, "pressed:5");
    assert_eq!(
        serde_json::to_value(&c5.program.root).unwrap()["steps"][0]["key"]["name"],
        "B"
    );
    let c_rel4 = find_candidate(&out, "released:4");
    assert_eq!(
        serde_json::to_value(&c_rel4.program.root).unwrap()["steps"][0]["key"]["name"],
        "C"
    );
    let c_rel5 = find_candidate(&out, "released:5");
    assert_eq!(
        serde_json::to_value(&c_rel5.program.root).unwrap()["steps"][0]["key"]["name"],
        "D"
    );
}

#[test]
fn nested_if_combines_event_and_arg_conditions() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" then
    if arg == 4 then
      PressKey("x")
    end
  end
end
"#;
    let out = parse(src);
    assert_eq!(candidate_keys(&out), vec!["pressed:4".to_string()]);
}

#[test]
fn reversed_equality_comparison_directions() {
    let src = r#"
function OnEvent(event, arg)
  if "MOUSE_BUTTON_PRESSED" == event and 4 == arg then
    PressKey("a")
  end
  if 5 ~= arg and "MOUSE_BUTTON_RELEASED" ~= event then
    if arg == 4 then PressKey("b") end
  end
end
"#;
    let out = parse(src);
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(root_steps(c).len(), 2);
    assert!(maybe_candidate(&out, "pressed:1").is_none());
    assert!(maybe_candidate(&out, "released:4").is_none());
}

#[test]
fn logical_and_or_not_and_lua_truthiness() {
    let src = r#"
function OnEvent(event, arg)
  if (arg == 4 or arg == 5) and not (arg == 2) then
    if event == "MOUSE_BUTTON_PRESSED" then PressKey("a") end
  end
  if 0 and "" then
    if event == "MOUSE_BUTTON_PRESSED" and arg == 5 then PressKey("b") end
  end
end
"#;
    let out = parse(src);
    let c4 = find_candidate(&out, "pressed:4");
    let c5 = find_candidate(&out, "pressed:5");
    assert_eq!(root_steps(c4).len(), 1);
    assert_eq!(root_steps(c5).len(), 2);
    assert!(maybe_candidate(&out, "pressed:2").is_none());
}

#[test]
fn numeric_relational_operators_all_directions() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" then
    if arg < 3 then PressKey("a") end
    if arg <= 3 and arg >= 3 then PressKey("b") end
    if arg > 4 then PressKey("c") end
  end
end
"#;
    let out = parse(src);
    assert_eq!(root_steps(find_candidate(&out, "pressed:1")).len(), 1);
    assert_eq!(root_steps(find_candidate(&out, "pressed:2")).len(), 1);
    assert_eq!(root_steps(find_candidate(&out, "pressed:3")).len(), 1);
    assert!(maybe_candidate(&out, "pressed:4").is_none());
    assert_eq!(root_steps(find_candidate(&out, "pressed:5")).len(), 1);
}

#[test]
fn custom_on_event_parameter_names_bound_from_signature() {
    let src = r#"
function OnEvent(e, a)
  if e == "MOUSE_BUTTON_PRESSED" and a == 5 then
    PressKey("z")
  end
end
"#;
    let out = parse(src);
    assert_eq!(candidate_keys(&out), vec!["pressed:5".to_string()]);
}

#[test]
fn string_one_vs_integer_scancode_two_and_one() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("1")
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey(1)
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c4 = find_candidate(&out, "pressed:4");
    let c5 = find_candidate(&out, "pressed:5");
    assert_eq!(
        serde_json::to_value(&root_steps(c4)[0]).unwrap()["key"]["name"],
        "1"
    );
    assert_eq!(
        serde_json::to_value(&root_steps(c5)[0]).unwrap()["key"]["name"],
        "ESCAPE"
    );
}

#[test]
fn string_thirty_unknown_key_but_integer_thirty_is_a() {
    let bad = parse(&press_branch(4, "PressKey(\"30\")"));
    let c = find_candidate(&bad, "pressed:4");
    assert!(candidate_error_codes(c).contains(&"LUA_UNKNOWN_KEY_NAME".to_string()));

    let good = global_branch(4, "PressKey(30)");
    assert!(!good.has_global_errors());
    let c = find_candidate(&good, "pressed:4");
    assert_eq!(
        serde_json::to_value(&root_steps(c)[0]).unwrap()["key"]["name"],
        "A"
    );
}

#[test]
fn integer_scancode_two_is_top_row_one_not_middle_mouse() {
    let out = global_branch(4, "PressKey(2)");
    let c = find_candidate(&out, "pressed:4");
    let v = serde_json::to_value(&root_steps(c)[0]).unwrap();
    assert_eq!(v["type"], "key_down");
    assert_eq!(v["key"]["name"], "1");
}

#[test]
fn default_binding_block_original_by_physical_button_type() {
    for (arg, expected_block) in [(1, false), (2, false), (3, true), (4, true), (5, true)] {
        let out = global_branch(arg, "PressKey(\"a\")");
        let c = find_candidate(&out, &format!("pressed:{arg}"));
        assert_eq!(
            c.default_binding_suggestion.block_original, expected_block,
            "arg={arg}"
        );
        assert_eq!(c.default_binding_suggestion.mode, PlaybackMode::OnPress);
        assert!(!c.suggest_block_original);
    }
}

#[test]
fn explicit_hold_ms_uses_options_click_hold_ms() {
    let opts = ParseOptions {
        click_hold_ms: 37,
        ..ParseOptions::default()
    };
    let out = parse_with(
        &press_branch(
            4,
            "PressAndReleaseKey(\"a\"); PressAndReleaseMouseButton(1)",
        ),
        opts,
    );
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let c = find_candidate(&out, "pressed:4");
    assert_eq!(
        root_steps(c),
        &[
            core_types::IrNode::KeyTap {
                key: core_types::KeyRef::named("A"),
                hold_ms: Some(37),
            },
            core_types::IrNode::MouseClick {
                button: core_types::MacroMouseButton::Left,
                hold_ms: Some(37),
            },
        ]
    );
}

#[test]
fn default_click_hold_ms_is_ten_when_unspecified() {
    assert_eq!(DEFAULT_CLICK_HOLD_MS, 10);
    let out = global_branch(4, "PressAndReleaseKey(\"b\")");
    assert_eq!(
        serde_json::to_value(&root_steps(find_candidate(&out, "pressed:4"))[0]).unwrap()["holdMs"],
        10
    );
}

#[test]
fn pair_merge_hint_added_to_matching_released_candidate_only() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("a")
  elseif event == "MOUSE_BUTTON_RELEASED" and arg == 4 then
    ReleaseKey("a")
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("b")
  end
end
"#;
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(
        candidate_keys(&out),
        vec!["pressed:4", "pressed:5", "released:4"]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    );
    let rel = find_candidate(&out, "released:4");
    assert!(rel.diagnostics.iter().any(|d| {
        d.severity == Severity::Info
            && d.code == "LUA_PAIR_MERGE_HINT"
            && d.message.contains("pressReleasePair")
    }));
    assert_eq!(rel.default_binding_suggestion.mode, PlaybackMode::OnPress);
    let p5 = find_candidate(&out, "pressed:5");
    assert!(!candidate_codes(p5).contains(&"LUA_PAIR_MERGE_HINT".to_string()));
}

#[test]
fn pair_merge_hint_not_added_when_no_pressed_match() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_RELEASED" and arg == 4 then
    ReleaseKey("a")
  end
end
"#;
    let out = parse(src);
    let rel = find_candidate(&out, "released:4");
    assert!(!candidate_codes(rel).contains(&"LUA_PAIR_MERGE_HINT".to_string()));
}

#[test]
fn pair_merge_hint_for_mouse_buttons() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressMouseButton(3)
  elseif event == "MOUSE_BUTTON_RELEASED" and arg == 5 then
    ReleaseMouseButton(3)
  end
end
"#;
    let out = parse(src);
    let rel = find_candidate(&out, "released:5");
    assert!(candidate_codes(rel).contains(&"LUA_PAIR_MERGE_HINT".to_string()));
}

#[test]
fn comments_semicolons_and_empty_lines_ignored() {
    let src = "-- header 注释\n\nfunction OnEvent(event, arg) -- inline\n  --[[ block comment PressKey('x') ]]\n  if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then PressKey(\"a\"); end;\nend\n";
    let out = parse(src);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:4".to_string()]);
}

#[test]
fn multiple_valid_branches_sorted_lookup_and_diagnostic_purity() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressMouseButton(4)
    Sleep(15)
    ReleaseMouseButton(4)
  elseif event == "MOUSE_BUTTON_PRESSED" and arg == 5 then
    PressKey("lctrl")
    PressAndReleaseKey("c")
    ReleaseKey("lctrl")
  end
end
"#;
    let out = parse(src);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(candidate_keys(&out), vec!["pressed:4", "pressed:5"]);
    for c in &out.candidates {
        assert!(ProgramValidatorOk::check(c));
    }
}

struct ProgramValidatorOk;
impl ProgramValidatorOk {
    fn check(c: &core_types::ParsedMacroCandidate) -> bool {
        core_types::ProgramValidator::validate(&c.program).is_ok() && !c.has_errors()
    }
}
