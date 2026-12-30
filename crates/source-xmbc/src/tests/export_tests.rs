use core_types::{
    CoordSpace, IrNode, IrProgram, KeyRef, MacroMouseButton, Severity, DEFAULT_CLICK_HOLD_MS,
};

use crate::export_xmbc;

use super::tap_named;

fn prog(steps: Vec<IrNode>) -> IrProgram {
    IrProgram::sequence(steps)
}

fn key_down(name: &str) -> IrNode {
    IrNode::KeyDown {
        key: KeyRef::named(name),
    }
}

fn key_up(name: &str) -> IrNode {
    IrNode::KeyUp {
        key: KeyRef::named(name),
    }
}

fn assert_export_unsupported(res: &core_types::ExportResult, expected_path: &str) {
    assert!(!res.ok, "expected export failure, got {res:?}");
    assert!(res.text.is_none(), "failed export must have text=None");
    assert!(
        res.diagnostics.iter().any(|d| {
            d.severity == Severity::Error
                && d.code == core_types::error_codes::XMBC_EXPORT_UNSUPPORTED
                && d.node_path.as_deref() == Some(expected_path)
        }),
        "expected XMBC_EXPORT_UNSUPPORTED at path `{expected_path}`, got {:?}",
        res.diagnostics
    );
}

#[test]
fn key_label_letters_and_digits_bare() {
    assert_eq!(
        crate::export::key_label(&KeyRef::named("A")).as_deref(),
        Some("A")
    );
    assert_eq!(
        crate::export::key_label(&KeyRef::named("z")).as_deref(),
        Some("Z")
    );
    assert_eq!(
        crate::export::key_label(&KeyRef::named("7")).as_deref(),
        Some("7")
    );
}

#[test]
fn key_label_named_tags_exact_mapping_table() {
    let pairs = [
        ("SPACE", "{SPACE}"),
        ("RETURN", "{RETURN}"),
        ("ESCAPE", "{ESCAPE}"),
        ("TAB", "{TAB}"),
        ("BACKSPACE", "{BACKSPACE}"),
        ("DEL", "{DEL}"),
        ("INS", "{INS}"),
        ("PGUP", "{PGUP}"),
        ("PGDN", "{PGDN}"),
        ("HOME", "{HOME}"),
        ("END", "{END}"),
        ("UP", "{UP}"),
        ("DOWN", "{DOWN}"),
        ("LEFT", "{LEFT}"),
        ("RIGHT", "{RIGHT}"),
        ("CAPSLOCK", "{CAPSLOCK}"),
        ("NUMLOCK", "{NUMLOCK}"),
        ("SCROLLLOCK", "{SCROLLLOCK}"),
        ("BREAK", "{BREAK}"),
        ("CTRLBREAK", "{CTRLBREAK}"),
        ("PRTSCN", "{PRTSCN}"),
        ("PAUSE", "{PAUSE}"),
        ("APPS", "{APPS}"),
        ("NUMADD", "{NUM+}"),
        ("NUMSUB", "{NUM-}"),
        ("NUMMUL", "{NUM*}"),
        ("NUMDEC", "{NUM.}"),
        ("NUMDIV", "{NUM/}"),
        ("NUMENTER", "{NUMENTER}"),
        ("NUM5", "{NUM5}"),
        ("F24", "{F24}"),
    ];
    for (name, tag) in pairs {
        assert_eq!(
            crate::export::key_label(&KeyRef::named(name)).as_deref(),
            Some(tag),
            "key {name}"
        );
    }
}

#[test]
fn key_label_modifiers_never_return_bare_modifier_tag() {
    let cases = [
        ("LCTRL", "{VKC:162}"),
        ("RCTRL", "{VKC:163}"),
        ("LALT", "{VKC:164}"),
        ("RALT", "{VKC:165}"),
        ("LSHIFT", "{VKC:160}"),
        ("RSHIFT", "{VKC:161}"),
        ("LWIN", "{VKC:91}"),
        ("RWIN", "{VKC:92}"),
    ];
    for (name, expected_vkc) in cases {
        let label = crate::export::key_label(&KeyRef::named(name)).unwrap();
        assert_eq!(label, expected_vkc, "modifier {name}");
        assert!(
            label.starts_with("{VKC:"),
            "never bare modifier tag: {label}"
        );
    }
}

#[test]
fn key_label_punctuation_uses_vkc_fallback() {
    assert_eq!(
        crate::export::key_label(&KeyRef::named("MINUS")).as_deref(),
        Some("{VKC:189}")
    );
    assert_eq!(
        crate::export::key_label(&KeyRef::named("COMMA")).as_deref(),
        Some("{VKC:188}")
    );
}

#[test]
fn key_label_virtual_key_and_scan_code() {
    assert_eq!(
        crate::export::key_label(&KeyRef::virtual_key(65)).as_deref(),
        Some("{VKC:65}")
    );
    assert_eq!(
        crate::export::key_label(&KeyRef::scan_code(30, false)).as_deref(),
        Some("{SC:30}")
    );
    assert_eq!(
        crate::export::key_label(&KeyRef::scan_code(29, true)).as_deref(),
        Some("{SCE:29}")
    );
}

#[test]
fn key_label_invalid_keys_return_none() {
    assert!(crate::export::key_label(&KeyRef::virtual_key(0)).is_none());
    assert!(crate::export::key_label(&KeyRef::virtual_key(255)).is_none());
    assert!(crate::export::key_label(&KeyRef::scan_code(0, false)).is_none());
    assert!(crate::export::key_label(&KeyRef::scan_code(256, true)).is_none());
    assert!(crate::export::key_label(&KeyRef::named("NO_SUCH_KEY_XYZ")).is_none());
}

#[test]
fn peephole_ctrl_c_exports_exact_holdms_tag_and_letter() {
    let ir = prog(vec![key_down("LCTRL"), tap_named("C", 10), key_up("LCTRL")]);
    let res = export_xmbc(&ir);
    assert!(res.ok);
    assert_eq!(res.text.as_deref(), Some("{CTRL}{HOLDMS:10}C"));
}

#[test]
fn peephole_holdms_never_omitted_even_for_none_or_zero() {
    let none_hold = prog(vec![
        key_down("LCTRL"),
        IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: None,
        },
        key_up("LCTRL"),
    ]);
    assert_eq!(
        export_xmbc(&none_hold).text.as_deref(),
        Some("{CTRL}{HOLDMS:10}A")
    );
    assert_eq!(DEFAULT_CLICK_HOLD_MS, 10);

    let zero_hold = prog(vec![key_down("LCTRL"), tap_named("A", 0), key_up("LCTRL")]);
    assert_eq!(
        export_xmbc(&zero_hold).text.as_deref(),
        Some("{CTRL}{HOLDMS:0}A")
    );
}

#[test]
fn peephole_all_8_modifier_tag_labels_never_lprefixed_names() {
    let pairs = [
        ("LCTRL", "{CTRL}"),
        ("RCTRL", "{RCTRL}"),
        ("LALT", "{ALT}"),
        ("RALT", "{RALT}"),
        ("LSHIFT", "{SHIFT}"),
        ("RSHIFT", "{RSHIFT}"),
        ("LWIN", "{LWIN}"),
        ("RWIN", "{RWIN}"),
    ];
    for (m, tag) in pairs {
        let ir = prog(vec![key_down(m), tap_named("F5", 17), key_up(m)]);
        let res = export_xmbc(&ir);
        assert!(res.ok);
        assert_eq!(
            res.text.as_deref(),
            Some(format!("{tag}{{HOLDMS:17}}{{F5}}").as_str()),
            "modifier {m}"
        );
        assert!(!res.text.as_deref().unwrap_or("").contains("{LCTRL}"));
        assert!(!res.text.as_deref().unwrap_or("").contains("{LALT}"));
        assert!(!res.text.as_deref().unwrap_or("").contains("{LSHIFT}"));
    }
}

#[test]
fn peephole_accepts_same_vk_different_keyref_representation() {
    let ir = prog(vec![
        IrNode::KeyDown {
            key: KeyRef::named("LCTRL"),
        },
        IrNode::KeyTap {
            key: KeyRef::virtual_key(65),
            hold_ms: Some(12),
        },
        IrNode::KeyUp {
            key: KeyRef::virtual_key(0xA2),
        },
    ]);
    let res = export_xmbc(&ir);
    assert!(res.ok, "{res:?}");
    assert_eq!(res.text.as_deref(), Some("{CTRL}{HOLDMS:12}{VKC:65}"));
}

#[test]
fn peephole_rejects_mismatched_down_up_modifier() {
    let ir = prog(vec![key_down("LCTRL"), tap_named("C", 10), key_up("RCTRL")]);
    assert_export_unsupported(&export_xmbc(&ir), "0");
}

#[test]
fn non_modifier_key_down_tap_key_up_exports_press_release_roundtrip() {
    let ir = prog(vec![key_down("A"), tap_named("B", 10), key_up("A")]);
    let res = export_xmbc(&ir);
    assert!(res.ok, "{res:?}");
    assert_eq!(
        res.text.as_deref(),
        Some("{PRESS}A{CLEAR}{HOLDMS:10}B{RELEASE}A{CLEAR}")
    );
    let re = super::parse(res.text.as_deref().unwrap());
    assert!(!re.has_global_errors(), "{:?}", re.diagnostics);
    assert_eq!(re.candidates[0].program.root, ir.root);
}

#[test]
fn peephole_rejects_modifier_as_clicked_k() {
    let ir = prog(vec![
        key_down("LCTRL"),
        tap_named("RSHIFT", 10),
        key_up("LCTRL"),
    ]);
    assert_export_unsupported(&export_xmbc(&ir), "0");
}

#[test]
fn peephole_modifier_virtual_key_as_k_also_rejected() {
    let ir = prog(vec![
        key_down("LCTRL"),
        IrNode::KeyTap {
            key: KeyRef::virtual_key(0xA0),
            hold_ms: Some(10),
        },
        key_up("LCTRL"),
    ]);
    assert_export_unsupported(&export_xmbc(&ir), "0");
}

#[test]
fn peephole_allows_apps_as_k_but_not_as_m() {
    let good_k = prog(vec![
        key_down("LCTRL"),
        tap_named("APPS", 10),
        key_up("LCTRL"),
    ]);
    assert_eq!(
        export_xmbc(&good_k).text.as_deref(),
        Some("{CTRL}{HOLDMS:10}{APPS}")
    );
    // APPS 不是修饰键：不套用修饰键 peephole，但作为普通按键走 {PRESS}/{RELEASE} 配对导出。
    let bad_m = prog(vec![key_down("APPS"), tap_named("A", 10), key_up("APPS")]);
    let res = export_xmbc(&bad_m);
    assert!(res.ok, "{res:?}");
    assert_eq!(
        res.text.as_deref(),
        Some("{PRESS}{APPS}{CLEAR}{HOLDMS:10}A{RELEASE}{APPS}{CLEAR}")
    );
    assert!(!res.text.as_deref().unwrap().contains("{HOLDMS:10}{APPS}"));
    let re = super::parse(res.text.as_deref().unwrap());
    assert!(!re.has_global_errors(), "{:?}", re.diagnostics);
    assert_eq!(re.candidates[0].program.root, bad_m.root);
}

#[test]
fn peephole_allows_scancode_k_roundtrip() {
    let ir = prog(vec![
        key_down("LCTRL"),
        IrNode::KeyTap {
            key: KeyRef::scan_code(30, false),
            hold_ms: Some(10),
        },
        key_up("LCTRL"),
    ]);
    let res = export_xmbc(&ir);
    assert_eq!(res.text.as_deref(), Some("{CTRL}{HOLDMS:10}{SC:30}"));
    let re = super::parse(res.text.as_deref().unwrap());
    assert_eq!(
        re.candidates[0].program.root.steps().unwrap(),
        ir.root.steps().unwrap(),
        "ScanCode K peephole must roundtrip structurally"
    );
}

#[test]
fn unpaired_key_down_rejected_with_precise_index_node_path() {
    let ir = prog(vec![IrNode::DelayMs { ms: 10 }, key_down("LCTRL")]);
    assert_export_unsupported(&export_xmbc(&ir), "1");
}

#[test]
fn bare_key_up_at_non_sequence_root_uses_empty_node_path() {
    let ir = IrProgram::new(key_up("LCTRL"));
    assert_export_unsupported(&export_xmbc(&ir), "");
}

#[test]
fn cross_step_key_down_with_delay_rejected() {
    let ir = prog(vec![
        key_down("LCTRL"),
        IrNode::DelayMs { ms: 20 },
        tap_named("C", 10),
        key_up("LCTRL"),
    ]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .all(|d| d.code == "XMBC_EXPORT_UNSUPPORTED"));
    assert!(res
        .diagnostics
        .iter()
        .any(|d| d.node_path.as_deref() == Some("0")));
    assert!(res
        .diagnostics
        .iter()
        .any(|d| d.node_path.as_deref() == Some("3")));
}

#[test]
fn multiple_unsupported_nodes_all_listed_with_exact_paths() {
    let ir = prog(vec![
        IrNode::ReleaseModifiers,
        IrNode::MouseMoveAbsolute {
            x: 10.0,
            y: 20.0,
            space: CoordSpace::VirtualDesktopPixels,
        },
        IrNode::TypeText {
            text: "abc".to_string(),
        },
    ]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert_eq!(res.diagnostics.len(), 3);
    for (i, d) in res.diagnostics.iter().enumerate() {
        assert_eq!(d.code, "XMBC_EXPORT_UNSUPPORTED");
        assert_eq!(d.node_path.as_deref(), Some(i.to_string().as_str()));
        assert_eq!(d.severity, Severity::Error);
        assert!(d.suggestion.is_some());
    }
}

#[test]
fn mouse_down_up_export_exact_tags_button_semantics_not_enum_index() {
    let cases = [
        (MacroMouseButton::Left, "{LMBD}", "{LMBU}"),
        (MacroMouseButton::Right, "{RMBD}", "{RMBU}"),
        (MacroMouseButton::Middle, "{MMBD}", "{MMBU}"),
        (MacroMouseButton::X1, "{MB4D}", "{MB4U}"),
        (MacroMouseButton::X2, "{MB5D}", "{MB5U}"),
    ];
    for (btn, d_tag, u_tag) in cases {
        let ir = prog(vec![
            IrNode::MouseDown { button: btn },
            IrNode::MouseUp { button: btn },
        ]);
        assert_eq!(
            export_xmbc(&ir).text.as_deref(),
            Some(format!("{d_tag}{u_tag}").as_str())
        );
    }
}

#[test]
fn mouse_click_export_explicit_holdms_and_default() {
    let ir = prog(vec![
        IrNode::MouseClick {
            button: MacroMouseButton::Left,
            hold_ms: None,
        },
        IrNode::MouseClick {
            button: MacroMouseButton::Right,
            hold_ms: Some(33),
        },
        IrNode::MouseClick {
            button: MacroMouseButton::Middle,
            hold_ms: Some(5),
        },
        IrNode::MouseClick {
            button: MacroMouseButton::X1,
            hold_ms: Some(5),
        },
        IrNode::MouseClick {
            button: MacroMouseButton::X2,
            hold_ms: Some(5),
        },
    ]);
    assert_eq!(
        export_xmbc(&ir).text.as_deref(),
        Some("{HOLDMS:10}{LMB}{HOLDMS:33}{RMB}{HOLDMS:5}{MMB}{HOLDMS:5}{MB4}{HOLDMS:5}{MB5}")
    );
}

#[test]
fn delay_and_random_delay_export_deterministic_format() {
    let ir = prog(vec![
        IrNode::DelayMs { ms: 0 },
        IrNode::DelayMs { ms: 600_000 },
        IrNode::RandomDelayMs {
            min_ms: 10,
            max_ms: 200,
        },
        IrNode::RandomDelayMs {
            min_ms: 50,
            max_ms: 50,
        },
    ]);
    assert_eq!(
        export_xmbc(&ir).text.as_deref(),
        Some("{WAITMS:0}{WAITMS:600000}{WAITMS:10-200}{WAITMS:50-50}")
    );
}

#[test]
fn mouse_move_relative_exports_madd() {
    let ir = prog(vec![
        IrNode::MouseMoveRelative { dx: -15, dy: 0 },
        IrNode::MouseMoveRelative {
            dx: 1_000_000,
            dy: -1_000_000,
        },
    ]);
    assert_eq!(
        export_xmbc(&ir).text.as_deref(),
        Some("{MADD:-15,0}{MADD:1000000,-1000000}")
    );
}

#[test]
fn wheel_vertical_repeats_tags_by_abs_clicks_and_zero_rejected() {
    let pos = prog(vec![IrNode::MouseWheelVertical { clicks: 3 }]);
    assert_eq!(
        export_xmbc(&pos).text.as_deref(),
        Some("{MWUP}{MWUP}{MWUP}")
    );
    let neg = prog(vec![IrNode::MouseWheelVertical { clicks: -2 }]);
    assert_eq!(export_xmbc(&neg).text.as_deref(), Some("{MWDN}{MWDN}"));
    let zero = prog(vec![IrNode::MouseWheelVertical { clicks: 0 }]);
    assert_export_unsupported(&export_xmbc(&zero), "0");
}

#[test]
fn wheel_horizontal_repeats_tilt_tags_and_zero_rejected() {
    let pos = prog(vec![IrNode::MouseWheelHorizontal { clicks: 2 }]);
    assert_eq!(export_xmbc(&pos).text.as_deref(), Some("{TILTR}{TILTR}"));
    let neg = prog(vec![IrNode::MouseWheelHorizontal { clicks: -3 }]);
    assert_eq!(
        export_xmbc(&neg).text.as_deref(),
        Some("{TILTL}{TILTL}{TILTL}")
    );
    let zero = prog(vec![IrNode::MouseWheelHorizontal { clicks: 0 }]);
    assert_export_unsupported(&export_xmbc(&zero), "0");
}

#[test]
fn wheel_huge_clicks_rejected_without_oom() {
    let ir = prog(vec![IrNode::MouseWheelVertical { clicks: i32::MIN }]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_EXPORT_EXPAND_LIMIT"));
}

#[test]
fn type_text_pure_non_ascii_exports_raw_text() {
    let ir = prog(vec![IrNode::TypeText {
        text: "纯中文文本".to_string(),
    }]);
    let res = export_xmbc(&ir);
    assert!(res.ok);
    assert_eq!(res.text.as_deref(), Some("纯中文文本"));
}

#[test]
fn type_text_non_ascii_non_cjk_emoji_and_cyrillic_allowed() {
    let ir = prog(vec![IrNode::TypeText {
        text: "Привет😀".to_string(),
    }]);
    assert_eq!(export_xmbc(&ir).text.as_deref(), Some("Привет😀"));
}

#[test]
fn type_text_ascii_letters_rejected() {
    let ir = prog(vec![IrNode::TypeText {
        text: "hello".to_string(),
    }]);
    assert_export_unsupported(&export_xmbc(&ir), "0");
}

#[test]
fn type_text_braces_or_mixed_ascii_rejected() {
    assert_export_unsupported(
        &export_xmbc(&prog(vec![IrNode::TypeText {
            text: "{LMB}".to_string(),
        }])),
        "0",
    );
    assert_export_unsupported(
        &export_xmbc(&prog(vec![IrNode::TypeText {
            text: "中a文".to_string(),
        }])),
        "0",
    );
}

#[test]
fn type_text_empty_rejected() {
    assert_export_unsupported(
        &export_xmbc(&prog(vec![IrNode::TypeText {
            text: String::new(),
        }])),
        "0",
    );
}

#[test]
fn release_modifiers_and_mouse_move_absolute_rejected() {
    let a = prog(vec![IrNode::ReleaseModifiers]);
    assert_export_unsupported(&export_xmbc(&a), "0");
    let b = prog(vec![IrNode::MouseMoveAbsolute {
        x: 1.0,
        y: 2.0,
        space: CoordSpace::GHubNormalized65535,
    }]);
    assert_export_unsupported(&export_xmbc(&b), "0");
}

#[test]
fn repeat_times_exact_20000_leaves_boundary_ok() {
    let ir = prog(vec![IrNode::RepeatTimes {
        count: 20_000,
        steps: vec![IrNode::DelayMs { ms: 1 }],
    }]);
    let res = export_xmbc(&ir);
    assert!(res.ok, "20000 leaves must pass: {res:?}");
    let text = res.text.unwrap();
    assert_eq!(text.chars().count(), 20_000 * "{WAITMS:1}".len());
}

#[test]
fn repeat_times_20001_leaves_over_boundary_rejected_with_node_path() {
    let ir = prog(vec![
        IrNode::DelayMs { ms: 1 },
        IrNode::RepeatTimes {
            count: 20_001,
            steps: vec![IrNode::DelayMs { ms: 1 }],
        },
    ]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| { d.code == "XMBC_EXPORT_EXPAND_LIMIT" && d.node_path.as_deref() == Some("1") }));
}

#[test]
fn repeat_times_exact_1mib_chars_boundary_ok() {
    let chunk = "中".repeat(524_288);
    let ir = prog(vec![IrNode::RepeatTimes {
        count: 2,
        steps: vec![IrNode::TypeText { text: chunk }],
    }]);
    let res = export_xmbc(&ir);
    assert!(
        res.ok,
        "exact 1,048,576 chars must pass: {:?}",
        res.diagnostics
    );
    assert_eq!(res.text.unwrap().chars().count(), 1_048_576);
}

#[test]
fn repeat_times_over_1mib_chars_rejected_even_when_leaves_under_20000() {
    let chunk = "中".repeat(524_289);
    let ir = prog(vec![IrNode::RepeatTimes {
        count: 2,
        steps: vec![IrNode::TypeText { text: chunk }],
    }]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_EXPORT_EXPAND_LIMIT" && d.node_path.as_deref() == Some("0")));
}

#[test]
fn repeat_times_nested_counts_200x100_boundary_ok() {
    let ir = prog(vec![IrNode::RepeatTimes {
        count: 200,
        steps: vec![IrNode::RepeatTimes {
            count: 100,
            steps: vec![IrNode::DelayMs { ms: 5 }],
        }],
    }]);
    assert!(export_xmbc(&ir).ok);
}

#[test]
fn repeat_times_nested_counts_over_budget_rejected_at_outer_path() {
    let ir = prog(vec![IrNode::RepeatTimes {
        count: 201,
        steps: vec![IrNode::RepeatTimes {
            count: 100,
            steps: vec![IrNode::DelayMs { ms: 5 }],
        }],
    }]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| { d.code == "XMBC_EXPORT_EXPAND_LIMIT" && d.node_path.as_deref() == Some("0") }));
}

#[test]
fn repeat_times_u32_max_count_with_empty_body_returns_empty_without_hang() {
    let ir = prog(vec![IrNode::RepeatTimes {
        count: u32::MAX,
        steps: vec![],
    }]);
    let res = export_xmbc(&ir);
    assert!(res.ok);
    assert_eq!(res.text.as_deref(), Some(""));
}

#[test]
fn repeat_times_u32_max_count_with_nonempty_body_rejected_no_oom() {
    let ir = prog(vec![IrNode::RepeatTimes {
        count: u32::MAX,
        steps: vec![IrNode::DelayMs { ms: 1 }],
    }]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_EXPORT_EXPAND_LIMIT"));
}

#[test]
fn repeat_times_over_limit_never_truncates_and_outputs_no_partial_siblings() {
    let ir = prog(vec![
        IrNode::MouseClick {
            button: MacroMouseButton::Left,
            hold_ms: Some(10),
        },
        IrNode::RepeatTimes {
            count: 50_000,
            steps: vec![tap_named("A", 10)],
        },
        IrNode::MouseClick {
            button: MacroMouseButton::Left,
            hold_ms: Some(10),
        },
    ]);
    let res = export_xmbc(&ir);
    assert!(!res.ok);
    assert!(res.text.is_none(), "must never return half-exported text");
}

#[test]
fn repeat_times_inner_unsupported_leaf_reports_inner_child_path() {
    let ir = prog(vec![
        IrNode::DelayMs { ms: 1 },
        IrNode::RepeatTimes {
            count: 3,
            steps: vec![IrNode::ReleaseModifiers],
        },
    ]);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| { d.code == "XMBC_EXPORT_UNSUPPORTED" && d.node_path.as_deref() == Some("1.0") }));
}

#[test]
fn deeply_nested_sequence_beyond_guard_rejected_without_stack_overflow() {
    let mut node = IrNode::DelayMs { ms: 1 };
    for _ in 0..300 {
        node = IrNode::Sequence { steps: vec![node] };
    }
    let ir = IrProgram::new(node);
    let res = export_xmbc(&ir);
    assert!(!res.ok && res.text.is_none());
    assert!(res.diagnostics.iter().all(|d| d.node_path.is_some()));
}
