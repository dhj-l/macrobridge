use core_types::keys::resolve_key_ref;
use core_types::{IrNode, KeyRef, MacroMouseButton, Severity};

use super::{down_named, err_code, ok_steps, parse, tap_named, up_named};

#[test]
fn prd24_seed_ctrl_copy_lmbd_exact_ir() {
    let steps = ok_steps("{CTRL}C{WAITMS:50}{LMBD}{WAITMS:80}{LMBU}");
    assert_eq!(
        steps,
        vec![
            down_named("LCTRL"),
            tap_named("C", 10),
            up_named("LCTRL"),
            IrNode::DelayMs { ms: 50 },
            IrNode::MouseDown {
                button: MacroMouseButton::Left
            },
            IrNode::DelayMs { ms: 80 },
            IrNode::MouseUp {
                button: MacroMouseButton::Left
            },
        ]
    );
}

#[test]
fn modifier_ctrl_only_wraps_first_key_of_ab() {
    let steps = ok_steps("{CTRL}AB");
    assert_eq!(
        steps,
        vec![
            down_named("LCTRL"),
            tap_named("A", 10),
            up_named("LCTRL"),
            tap_named("B", 10),
        ]
    );
}

#[test]
fn modifier_ctrl_shift_order_and_reverse_release() {
    let steps = ok_steps("{CTRL}{SHIFT}AB");
    assert_eq!(
        steps,
        vec![
            down_named("LCTRL"),
            down_named("LSHIFT"),
            tap_named("A", 10),
            up_named("LSHIFT"),
            up_named("LCTRL"),
            tap_named("B", 10),
        ]
    );
}

#[test]
fn modifier_scrambled_input_order_produces_fixed_press_order() {
    let a = ok_steps("{SHIFT}{CTRL}A");
    let b = ok_steps("{CTRL}{SHIFT}A");
    assert_eq!(
        a, b,
        "modifier press order must be canonical, not insertion order"
    );
}

#[test]
fn modifier_subset_canonical_order_and_reverse_up() {
    let steps = ok_steps("{LWIN}{RSHIFT}{ALT}{CTRL}Z");
    assert_eq!(
        steps,
        vec![
            down_named("LCTRL"),
            down_named("LALT"),
            down_named("RSHIFT"),
            down_named("LWIN"),
            tap_named("Z", 10),
            up_named("LWIN"),
            up_named("RSHIFT"),
            up_named("LALT"),
            up_named("LCTRL"),
        ]
    );
}

#[test]
fn modifier_all_8_distinct_press_order_exact() {
    let steps = ok_steps("{RWIN}{RSHIFT}{RALT}{RCTRL}{LWIN}{SHIFT}{ALT}{CTRL}A");
    let order = [
        "LCTRL", "RCTRL", "LALT", "RALT", "LSHIFT", "RSHIFT", "LWIN", "RWIN",
    ];
    let mut expected = Vec::new();
    for m in order {
        expected.push(down_named(m));
    }
    expected.push(tap_named("A", 10));
    for m in order.iter().rev() {
        expected.push(up_named(m));
    }
    assert_eq!(steps, expected);
}

#[test]
fn modifier_duplicate_tags_are_deduplicated() {
    let steps = ok_steps("{CTRL}{CTRL}{CTRL}C");
    assert_eq!(
        steps,
        vec![down_named("LCTRL"), tap_named("C", 10), up_named("LCTRL")]
    );
}

#[test]
fn modifier_tag_names_are_case_insensitive() {
    assert_eq!(ok_steps("{cTrL}A"), ok_steps("{CTRL}A"));
    assert_eq!(ok_steps("{rShIfT}x"), ok_steps("{RSHIFT}X"));
    assert_eq!(ok_steps("{lWiN}{rAlT}q"), ok_steps("{LWIN}{RALT}Q"));
}

#[test]
fn modifier_right_variants_map_to_canonical_r_names() {
    let steps = ok_steps("{RCTRL}{RALT}{RSHIFT}{RWIN}M");
    assert_eq!(steps[0], down_named("RCTRL"));
    assert_eq!(steps[1], down_named("RALT"));
    assert_eq!(steps[2], down_named("RSHIFT"));
    assert_eq!(steps[3], down_named("RWIN"));
    assert_eq!(steps[4], tap_named("M", 10));
}

#[test]
fn modifier_applies_only_next_key_across_delays_and_mouse() {
    let steps = ok_steps("{CTRL}{WAITMS:10}{LMB}K");
    assert_eq!(
        steps,
        vec![
            IrNode::DelayMs { ms: 10 },
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(10)
            },
            down_named("LCTRL"),
            tap_named("K", 10),
            up_named("LCTRL"),
        ]
    );
}

#[test]
fn lctrl_alias_unknown_tag() {
    assert_eq!(err_code("{LCTRL}A"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn lalt_alias_unknown_tag() {
    assert_eq!(err_code("{LALT}A"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn lshift_alias_unknown_tag() {
    assert_eq!(err_code("{LSHIFT}A"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn win_short_alias_not_in_xmbc_whitelist() {
    assert_eq!(err_code("{WIN}R"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn modifier_tag_with_colon_param_bad_param() {
    assert_eq!(err_code("{CTRL:1}A"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{RALT:x}A"), "XMBC_BAD_PARAM");
}

#[test]
fn enter_alias_unknown_tag() {
    assert_eq!(err_code("{ENTER}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn esc_alias_unknown_tag() {
    assert_eq!(err_code("{ESC}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn clear_only_clears_pending_no_release_modifiers_node() {
    let steps = ok_steps("{CTRL}{ALT}{CLEAR}A");
    assert_eq!(steps, vec![tap_named("A", 10)]);
    assert!(steps.iter().all(|s| !matches!(s, IrNode::ReleaseModifiers)));
}

#[test]
fn clear_ctrl_clear_a_ir_exactly_equals_plain_a() {
    let with_clear = ok_program_root("{CTRL}{CLEAR}A");
    let plain = ok_program_root("A");
    assert_eq!(with_clear, plain);
}

fn ok_program_root(text: &str) -> IrNode {
    super::ok_program(text).root
}

#[test]
fn clear_at_end_no_dangling_and_produces_empty_steps() {
    let outcome = parse("{CTRL}{CLEAR}");
    assert!(!outcome.has_global_errors(), "{outcome:?}");
    let root = &outcome.candidates[0].program.root;
    assert!(root.steps().is_some_and(|s| s.is_empty()));
    assert!(outcome
        .diagnostics
        .iter()
        .all(|d| d.severity != Severity::Warning));
    assert!(crate::export_xmbc(&outcome.candidates[0].program).ok);
}

#[test]
fn clear_does_not_clear_pending_hold_ms() {
    let steps = ok_steps("{HOLDMS:45}{CTRL}{CLEAR}B");
    assert_eq!(steps, vec![tap_named("B", 45)]);
}

#[test]
fn clear_then_new_modifier_starts_fresh_state() {
    let steps = ok_steps("{CTRL}{CLEAR}{ALT}X");
    assert_eq!(
        steps,
        vec![down_named("LALT"), tap_named("X", 10), up_named("LALT")]
    );
}

#[test]
fn apps_tag_is_clickable_target_not_modifier_state() {
    let steps = ok_steps("{APPS}A");
    assert_eq!(steps, vec![tap_named("APPS", 10), tap_named("A", 10)]);
}

#[test]
fn apps_tag_can_be_wrapped_by_ctrl() {
    let steps = ok_steps("{CTRL}{APPS}");
    assert_eq!(
        steps,
        vec![
            down_named("LCTRL"),
            tap_named("APPS", 10),
            up_named("LCTRL")
        ]
    );
}

#[test]
fn editing_and_control_named_tags_all_supported() {
    let tags = [
        "DEL",
        "INS",
        "PGUP",
        "PGDN",
        "HOME",
        "END",
        "RETURN",
        "ESCAPE",
        "BACKSPACE",
        "TAB",
        "SPACE",
    ];
    let mut src = String::new();
    for t in tags {
        src.push('{');
        src.push_str(t);
        src.push('}');
    }
    let steps = ok_steps(&src);
    assert_eq!(steps.len(), tags.len());
    for (i, name) in tags.iter().enumerate() {
        assert_eq!(steps[i], tap_named(name, 10));
    }
    assert!(crate::export_xmbc(&super::ok_program(&src)).ok);
}

#[test]
fn lock_and_system_tags_prtscn_pause_use_named_with_vk_fallback() {
    let steps = ok_steps("{CAPSLOCK}{NUMLOCK}{SCROLLLOCK}{BREAK}{CTRLBREAK}{PRTSCN}{PAUSE}");
    let names = [
        "CAPSLOCK",
        "NUMLOCK",
        "SCROLLLOCK",
        "BREAK",
        "CTRLBREAK",
        "PRTSCN",
        "PAUSE",
    ];
    for (i, name) in names.iter().enumerate() {
        assert_eq!(steps[i], tap_named(name, 10));
    }
    if let KeyRef::Named { .. } = &tap_key(&steps[5]) {
        let r = resolve_key_ref(&tap_key(&steps[5])).unwrap();
        assert_eq!(r.scan_code, 0);
        assert_eq!(r.vk, 0x2C);
    } else {
        panic!("PRTSCN must be Named KeyRef");
    }
    let pause_r = resolve_key_ref(&tap_key(&steps[6])).unwrap();
    assert_eq!(pause_r.scan_code, 0);
    assert_eq!(pause_r.vk, 0x13);
}

fn tap_key(node: &IrNode) -> KeyRef {
    match node {
        IrNode::KeyTap { key, .. } => key.clone(),
        other => panic!("expected KeyTap, got {other:?}"),
    }
}

#[test]
fn direction_arrow_tags_map_named() {
    let steps = ok_steps("{UP}{DOWN}{LEFT}{RIGHT}");
    assert_eq!(
        steps,
        vec![
            tap_named("UP", 10),
            tap_named("DOWN", 10),
            tap_named("LEFT", 10),
            tap_named("RIGHT", 10),
        ]
    );
}

#[test]
fn function_keys_f1_through_f24_whitelist() {
    let mut src = String::new();
    for i in 1..=24 {
        src.push_str(&format!("{{F{i}}}"));
    }
    let steps = ok_steps(&src);
    assert_eq!(steps.len(), 24);
    assert_eq!(steps[0], tap_named("F1", 10));
    assert_eq!(steps[23], tap_named("F24", 10));
}

#[test]
fn f25_unknown_tag() {
    assert_eq!(err_code("{F25}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn f01_leading_zero_unknown_tag() {
    assert_eq!(err_code("{F01}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn f00_unknown_tag() {
    assert_eq!(err_code("{F00}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn numpad_digits_num0_to_num9_map_canonical() {
    let mut src = String::new();
    for i in 0..=9 {
        src.push_str(&format!("{{NUM{i}}}"));
    }
    let steps = ok_steps(&src);
    assert_eq!(steps.len(), 10);
    for (i, step) in steps.iter().enumerate() {
        assert_eq!(step, &tap_named(&format!("NUM{i}"), 10));
    }
}

#[test]
fn numpad_operators_and_numdiv_mapping() {
    let steps = ok_steps("{NUM+}{NUM-}{NUM*}{NUM.}{NUM/}{NUMENTER}");
    assert_eq!(
        steps,
        vec![
            tap_named("NUMADD", 10),
            tap_named("NUMSUB", 10),
            tap_named("NUMMUL", 10),
            tap_named("NUMDEC", 10),
            tap_named("NUMDIV", 10),
            tap_named("NUMENTER", 10),
        ]
    );
}

#[test]
fn internal_key_name_minus_tag_not_accepted_in_xmbc() {
    assert_eq!(err_code("{MINUS}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn internal_key_name_leftbracket_tag_not_accepted_in_xmbc() {
    assert_eq!(err_code("{LEFTBRACKET}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn letter_a_inside_braces_is_unknown_tag() {
    assert_eq!(err_code("{A}"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn mouse_single_clicks_map_five_buttons_with_explicit_hold() {
    let steps = ok_steps("{LMB}{RMB}{MMB}{MB4}{MB5}");
    assert_eq!(
        steps,
        vec![
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(10)
            },
            IrNode::MouseClick {
                button: MacroMouseButton::Right,
                hold_ms: Some(10)
            },
            IrNode::MouseClick {
                button: MacroMouseButton::Middle,
                hold_ms: Some(10)
            },
            IrNode::MouseClick {
                button: MacroMouseButton::X1,
                hold_ms: Some(10)
            },
            IrNode::MouseClick {
                button: MacroMouseButton::X2,
                hold_ms: Some(10)
            },
        ]
    );
}

#[test]
fn mouse_click_consumes_pending_holdms_only_once() {
    let steps = ok_steps("{HOLDMS:65}{LMB}{LMB}");
    assert_eq!(
        steps,
        vec![
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(65)
            },
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(10)
            },
        ]
    );
}

#[test]
fn mouse_down_up_tags_map_all_buttons() {
    let steps = ok_steps("{LMBD}{LMBU}{RMBD}{RMBU}{MMBD}{MMBU}{MB4D}{MB4U}{MB5D}{MB5U}");
    let expected = [
        (true, MacroMouseButton::Left),
        (false, MacroMouseButton::Left),
        (true, MacroMouseButton::Right),
        (false, MacroMouseButton::Right),
        (true, MacroMouseButton::Middle),
        (false, MacroMouseButton::Middle),
        (true, MacroMouseButton::X1),
        (false, MacroMouseButton::X1),
        (true, MacroMouseButton::X2),
        (false, MacroMouseButton::X2),
    ];
    for (i, (is_down, btn)) in expected.into_iter().enumerate() {
        let want = if is_down {
            IrNode::MouseDown { button: btn }
        } else {
            IrNode::MouseUp { button: btn }
        };
        assert_eq!(steps[i], want, "step {i}");
    }
}

#[test]
fn mouse_down_up_do_not_consume_pending_holdms() {
    let steps = ok_steps("{HOLDMS:70}{LMBD}{LMBU}{LMB}");
    assert_eq!(
        steps,
        vec![
            IrNode::MouseDown {
                button: MacroMouseButton::Left
            },
            IrNode::MouseUp {
                button: MacroMouseButton::Left
            },
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(70)
            },
        ]
    );
}

#[test]
fn mouse_click_leaves_pending_modifier_for_next_keyboard_key() {
    let steps = ok_steps("{CTRL}{LMB}C");
    assert_eq!(
        steps,
        vec![
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(10)
            },
            down_named("LCTRL"),
            tap_named("C", 10),
            up_named("LCTRL"),
        ]
    );
}

#[test]
fn mouse_click_at_end_with_unconsumed_modifier_is_dangling() {
    assert_eq!(err_code("{CTRL}{LMB}"), "XMBC_DANGLING_MODIFIER");
}

#[test]
fn delay_wheel_madd_do_not_consume_pending_modifiers_or_holdms() {
    let steps = ok_steps("{HOLDMS:55}{CTRL}{WAITMS:5}{MWUP}{MADD:1,2}{RETURN}");
    assert_eq!(
        steps,
        vec![
            IrNode::DelayMs { ms: 5 },
            IrNode::MouseWheelVertical { clicks: 1 },
            IrNode::MouseMoveRelative { dx: 1, dy: 2 },
            down_named("LCTRL"),
            tap_named("RETURN", 55),
            up_named("LCTRL"),
        ]
    );
}

#[test]
fn compat_aliases_xmb1_xmb2_family_map_and_emit_single_info() {
    let outcome = parse("{XMB1}{XMB2}{XMB1D}{XMB1U}{XMB2D}{XMB2U}");
    assert!(!outcome.has_global_errors());
    let steps = outcome.candidates[0].program.root.steps().unwrap().to_vec();
    assert_eq!(
        steps,
        vec![
            IrNode::MouseClick {
                button: MacroMouseButton::X1,
                hold_ms: Some(10)
            },
            IrNode::MouseClick {
                button: MacroMouseButton::X2,
                hold_ms: Some(10)
            },
            IrNode::MouseDown {
                button: MacroMouseButton::X1
            },
            IrNode::MouseUp {
                button: MacroMouseButton::X1
            },
            IrNode::MouseDown {
                button: MacroMouseButton::X2
            },
            IrNode::MouseUp {
                button: MacroMouseButton::X2
            },
        ]
    );
    let infos: Vec<_> = outcome
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Info)
        .collect();
    assert_eq!(infos.len(), 1, "must emit exactly one compat alias Info");
    assert_eq!(infos[0].code, "XMBC_COMPAT_ALIAS");
    assert!(infos[0].message.contains("{MB4}") && infos[0].message.contains("{MB5}"));
    assert!(outcome
        .diagnostics
        .iter()
        .all(|d| d.severity != Severity::Warning));
}

#[test]
fn standard_mb4_mb5_tags_emit_no_alias_info() {
    let outcome = parse("{MB4}{MB5D}{MB5U}");
    assert!(!outcome.has_global_errors());
    assert!(
        outcome.diagnostics.is_empty(),
        "standard tags need no alias note"
    );
}

#[test]
fn wheel_tags_directions_and_signs() {
    let steps = ok_steps("{MWUP}{MWDN}{TILTL}{TILTR}");
    assert_eq!(
        steps,
        vec![
            IrNode::MouseWheelVertical { clicks: 1 },
            IrNode::MouseWheelVertical { clicks: -1 },
            IrNode::MouseWheelHorizontal { clicks: -1 },
            IrNode::MouseWheelHorizontal { clicks: 1 },
        ]
    );
}

#[test]
fn tag_head_surrounding_whitespace_trimmed_and_accepted() {
    let steps = ok_steps("{  ctrl  }A");
    assert_eq!(
        steps,
        vec![down_named("LCTRL"), tap_named("A", 10), up_named("LCTRL")]
    );
}

#[test]
fn media_volume_browser_tags_map_to_canonical_named_keys() {
    // 媒体键
    assert_eq!(ok_steps("{MEDIAPLAY}"), vec![tap_named("MEDIAPLAY", 10)]);
    assert_eq!(ok_steps("{MEDIASTOP}"), vec![tap_named("MEDIASTOP", 10)]);
    assert_eq!(ok_steps("{MEDIANEXT}"), vec![tap_named("MEDIANEXT", 10)]);
    assert_eq!(ok_steps("{MEDIAPREV}"), vec![tap_named("MEDIAPREV", 10)]);
    // 音量键（含 + / - 的标签名不会被参数解析误判）
    assert_eq!(ok_steps("{VOL+}"), vec![tap_named("VOLUMEUP", 10)]);
    assert_eq!(ok_steps("{VOL-}"), vec![tap_named("VOLUMEDOWN", 10)]);
    assert_eq!(ok_steps("{MUTE}"), vec![tap_named("VOLUMEMUTE", 10)]);
    // 浏览器键
    assert_eq!(ok_steps("{BACK}"), vec![tap_named("BROWSERBACK", 10)]);
    assert_eq!(ok_steps("{FORWARD}"), vec![tap_named("BROWSERFORWARD", 10)]);
    assert_eq!(ok_steps("{STOP}"), vec![tap_named("BROWSERSTOP", 10)]);
    assert_eq!(ok_steps("{REFRESH}"), vec![tap_named("BROWSERREFRESH", 10)]);
    assert_eq!(ok_steps("{WEBHOME}"), vec![tap_named("BROWSERHOME", 10)]);
    assert_eq!(ok_steps("{SEARCH}"), vec![tap_named("BROWSERSEARCH", 10)]);
    assert_eq!(
        ok_steps("{FAVORITES}"),
        vec![tap_named("BROWSERFAVORITES", 10)]
    );
}

#[test]
fn media_and_browser_keys_use_vk_fallback_and_respect_modifier_and_hold() {
    for name in [
        "MEDIAPLAY",
        "MEDIASTOP",
        "MEDIANEXT",
        "MEDIAPREV",
        "VOLUMEUP",
        "VOLUMEDOWN",
        "VOLUMEMUTE",
        "BROWSERBACK",
        "BROWSERFORWARD",
        "BROWSERREFRESH",
        "BROWSERSTOP",
        "BROWSERSEARCH",
        "BROWSERFAVORITES",
        "BROWSERHOME",
    ] {
        let resolved = resolve_key_ref(&KeyRef::named(name)).unwrap();
        assert_eq!(resolved.scan_code, 0, "{name} 必须走 VK 回退");
        assert!(resolved.extended, "{name}");
        assert!(resolved.vk >= 0xA6 && resolved.vk <= 0xB3, "{name}");
    }
    // 标签名大小写不敏感（官方标签名本身，不是内部规范键名）
    assert_eq!(ok_steps("{mediaplay}"), vec![tap_named("MEDIAPLAY", 10)]);
    assert_eq!(ok_steps("{vol+}"), vec![tap_named("VOLUMEUP", 10)]);
    assert_eq!(ok_steps("{WebHome}"), vec![tap_named("BROWSERHOME", 10)]);
    // 消费 {HOLDMS} 与待生效修饰键
    assert_eq!(
        ok_steps("{HOLDMS:25}{MEDIANEXT}"),
        vec![tap_named("MEDIANEXT", 25)]
    );
    assert_eq!(
        ok_steps("{CTRL}{VOL+}"),
        vec![
            down_named("LCTRL"),
            tap_named("VOLUMEUP", 10),
            up_named("LCTRL")
        ]
    );
    // 不再落到 XMBC_UNKNOWN_TAG / XMBC_UNSUPPORTED_TAG（上方 ok_steps 成功即解析为 Named 键）
}

#[test]
fn brightness_and_lock_switch_tags_remain_unsupported_after_v12() {
    for tag in [
        "{BRIGHTNESS+}",
        "{BRIGHTNESS-}",
        "{NUMLOCKON}",
        "{NUMLOCKOFF}",
        "{CAPSLOCKON}",
        "{CAPSLOCKOFF}",
        "{SCROLLLOCKON}",
        "{SCROLLLOCKOFF}",
    ] {
        assert_eq!(err_code(tag), "XMBC_UNSUPPORTED_TAG", "{tag}");
    }
}
