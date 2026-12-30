use core_types::{
    clear_parse_cancel, is_cancelled_outcome, request_parse_cancel, IrNode, KeyRef,
    MacroMouseButton, ParseOptions, Severity,
};

use crate::{export_xmbc, XmbcAdapter};

use super::{
    down_named, err_code, ok_program, ok_steps, parse, parse_with_options, source, tap_named,
    up_named,
};

/// 用户从 X-Mouse Button Control 2.20.5 复制的真实可运行宏（只作为文本样本使用）。
const USER_REAL_MACRO: &str = "{PRESS}e{WAITMS:310}{RELEASE}e{WAITMS:610}{LMB}{WAITMS:225}{LMB}{WAITMS:420}{LMB}{WAITMS:410}q{WAITMS:2010}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:250}{LMB}{WAITMS:380}{LMB}{WAITMS:600}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:225}{LMB}{WAITMS:420}{LMB}{WAITMS:410}e{WAITMS:700}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:225}{LMB}{WAITMS:420}{LMB}{WAITMS:410}e{WAITMS:400}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMB}{WAITMS:250}{LMB}{WAITMS:380}{LMB}{WAITMS:600}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}w{WAITMS:20}{LMB}{WAITMS:75}{RMB}{WAITMS:280}{LMBD}{WAITMS:105}{LMBU}{WAITMS:120}{LMBD}{WAITMS:105}{LMBU}{WAITMS:300}{LMBD}{WAITMS:245}{LMBU}{WAITMS:125}{RMBD}{WAITMS:100}{RMBU}{WAITMS:100}{LMBD}{WAITMS:105}{LMBU}{WAITMS:120}{LMBD}{WAITMS:105}{LMBU}{WAITMS:300}{LMBD}{WAITMS:245}{LMBU}{WAITMS:125}{RMBD}{WAITMS:100}{RMBU}{WAITMS:100}";

fn key_down_named(name: &str) -> IrNode {
    IrNode::KeyDown {
        key: KeyRef::named(name),
    }
}

fn key_up_named(name: &str) -> IrNode {
    IrNode::KeyUp {
        key: KeyRef::named(name),
    }
}

// ===== 解析成功 =====

#[test]
fn press_release_e_wait_310_release_e_exact_ir() {
    assert_eq!(
        ok_steps("{PRESS}e{WAITMS:310}{RELEASE}e"),
        vec![down_named("E"), IrNode::DelayMs { ms: 310 }, up_named("E"),]
    );
}

#[test]
fn press_release_official_example_abc_cba_exact_ir() {
    assert_eq!(
        ok_steps("{PRESS}abc{WAITMS:100}{RELEASE}cba"),
        vec![
            down_named("A"),
            down_named("B"),
            down_named("C"),
            IrNode::DelayMs { ms: 100 },
            up_named("C"),
            up_named("B"),
            up_named("A"),
        ]
    );
}

#[test]
fn press_release_ab_ab_and_ab_ba_both_pair() {
    assert_eq!(
        ok_steps("{PRESS}ab{RELEASE}ab"),
        vec![
            down_named("A"),
            down_named("B"),
            up_named("A"),
            up_named("B"),
        ]
    );
    assert_eq!(
        ok_steps("{PRESS}ab{RELEASE}ba"),
        vec![
            down_named("A"),
            down_named("B"),
            up_named("B"),
            up_named("A"),
        ]
    );
}

#[test]
fn press_release_run_ended_by_delay_then_plain_tap_before_release() {
    assert_eq!(
        ok_steps("{PRESS}e{WAITMS:10}q{RELEASE}e"),
        vec![
            down_named("E"),
            IrNode::DelayMs { ms: 10 },
            tap_named("Q", 10),
            up_named("E"),
        ]
    );
}

#[test]
fn press_release_a_delay_b_release_a_exact_ir() {
    assert_eq!(
        ok_steps("{PRESS}a{WAITMS:10}b{RELEASE}a"),
        vec![
            down_named("A"),
            IrNode::DelayMs { ms: 10 },
            tap_named("B", 10),
            up_named("A"),
        ]
    );
}

#[test]
fn press_release_named_space_and_f1_pair_exact_ir() {
    assert_eq!(
        ok_steps("{PRESS}{SPACE}{WAITMS:50}{RELEASE}{SPACE}"),
        vec![
            down_named("SPACE"),
            IrNode::DelayMs { ms: 50 },
            up_named("SPACE"),
        ]
    );
    assert_eq!(
        ok_steps("{PRESS}{F1}{WAITMS:20}{RELEASE}{F1}"),
        vec![down_named("F1"), IrNode::DelayMs { ms: 20 }, up_named("F1")]
    );
}

#[test]
fn press_release_vkc_sc_sce_exact_ir() {
    assert_eq!(
        ok_steps("{PRESS}{VKC:69}{WAITMS:20}{RELEASE}{VKC:69}"),
        vec![
            IrNode::KeyDown {
                key: KeyRef::virtual_key(69)
            },
            IrNode::DelayMs { ms: 20 },
            IrNode::KeyUp {
                key: KeyRef::virtual_key(69)
            },
        ]
    );
    assert_eq!(
        ok_steps("{PRESS}{SC:30}{WAITMS:20}{RELEASE}{SC:30}"),
        vec![
            IrNode::KeyDown {
                key: KeyRef::scan_code(30, false)
            },
            IrNode::DelayMs { ms: 20 },
            IrNode::KeyUp {
                key: KeyRef::scan_code(30, false)
            },
        ]
    );
    assert_eq!(
        ok_steps("{PRESS}{SCE:29}{WAITMS:20}{RELEASE}{SCE:29}"),
        vec![
            IrNode::KeyDown {
                key: KeyRef::scan_code(29, true)
            },
            IrNode::DelayMs { ms: 20 },
            IrNode::KeyUp {
                key: KeyRef::scan_code(29, true)
            },
        ]
    );
}

#[test]
fn press_release_tags_case_insensitive_lowercase() {
    assert_eq!(
        ok_steps("{press}e{waitms:10}{release}e"),
        vec![down_named("E"), IrNode::DelayMs { ms: 10 }, up_named("E")]
    );
}

#[test]
fn press_release_named_tag_ends_run_then_plain_tap_and_unreleased_named_rejected() {
    assert_eq!(
        ok_steps("{PRESS}{SPACE}{WAITMS:10}{RELEASE}{SPACE}a"),
        vec![
            down_named("SPACE"),
            IrNode::DelayMs { ms: 10 },
            up_named("SPACE"),
            tap_named("A", 10),
            // 若具名键未结束 run，这里的 a 会被当成 KeyDown(A)
        ]
    );
    // 配对强校验优先：{PRESS}{SPACE}a 未释放 SPACE 必须拒绝
    assert_eq!(err_code("{PRESS}{SPACE}a"), "XMBC_BAD_PARAM");
}

#[test]
fn press_release_clear_ends_run_without_breaking_pair() {
    assert_eq!(
        ok_steps("{PRESS}e{CLEAR}{RELEASE}e"),
        vec![down_named("E"), up_named("E")]
    );
}

#[test]
fn press_release_mixed_mouse_delay_plain_click_exact_ir() {
    assert_eq!(
        ok_steps("{LMBD}{WAITMS:50}{LMBU}{PRESS}q{WAITMS:100}{RELEASE}q{LMB}"),
        vec![
            IrNode::MouseDown {
                button: MacroMouseButton::Left
            },
            IrNode::DelayMs { ms: 50 },
            IrNode::MouseUp {
                button: MacroMouseButton::Left
            },
            down_named("Q"),
            IrNode::DelayMs { ms: 100 },
            up_named("Q"),
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(10)
            },
        ]
    );
}

#[test]
fn press_release_run_ends_at_modifier_tag_and_next_key_gets_ctrl() {
    assert_eq!(
        ok_steps("{PRESS}e{CTRL}x{RELEASE}e"),
        vec![
            down_named("E"),
            down_named("LCTRL"),
            tap_named("X", 10),
            up_named("LCTRL"),
            up_named("E"),
        ]
    );
}

#[test]
fn press_release_non_ascii_after_key_ends_run_and_emits_type_text() {
    assert_eq!(
        ok_steps("{PRESS}e中{RELEASE}e"),
        vec![
            down_named("E"),
            IrNode::TypeText {
                text: "中".to_string()
            },
            up_named("E"),
        ]
    );
}

#[test]
fn press_release_user_real_macro_parses_140_steps_head_and_tail() {
    let steps = ok_steps(USER_REAL_MACRO);
    assert_eq!(steps.len(), 140);
    assert_eq!(
        steps[..8],
        [
            down_named("E"),
            IrNode::DelayMs { ms: 310 },
            up_named("E"),
            IrNode::DelayMs { ms: 610 },
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(10)
            },
            IrNode::DelayMs { ms: 225 },
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(10)
            },
            IrNode::DelayMs { ms: 420 },
        ]
    );
    assert_eq!(
        steps[steps.len() - 8..],
        [
            IrNode::MouseDown {
                button: MacroMouseButton::Left
            },
            IrNode::DelayMs { ms: 245 },
            IrNode::MouseUp {
                button: MacroMouseButton::Left
            },
            IrNode::DelayMs { ms: 125 },
            IrNode::MouseDown {
                button: MacroMouseButton::Right
            },
            IrNode::DelayMs { ms: 100 },
            IrNode::MouseUp {
                button: MacroMouseButton::Right
            },
            IrNode::DelayMs { ms: 100 },
        ]
    );
}

// ===== 解析失败（XMBC_BAD_PARAM 且候选未产出） =====

#[test]
fn press_after_eof_bad_param_with_press_span() {
    let outcome = parse("{PRESS}");
    assert!(outcome.candidates.is_empty());
    let d = outcome
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .expect("error diagnostic");
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("后必须紧跟至少一个键盘按键"));
    assert!(d.suggestion.as_deref().unwrap_or("").contains("{LMBD}"));
    let span = d.span.unwrap();
    assert_eq!((span.start_byte, span.end_byte), (0, 7));
}

#[test]
fn press_run_interrupted_by_non_key_tag_without_any_key_bad_param() {
    let outcome = parse("{PRESS}{WAITMS:10}");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("后必须紧跟至少一个键盘按键"));
    let span = d.span.unwrap();
    assert_eq!((span.start_byte, span.end_byte), (7, 18));
}

#[test]
fn press_release_mouse_target_bad_param_mentions_lmbd_lmbu() {
    let outcome = parse("{PRESS}{LMB}{RELEASE}{LMB}");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("{LMB}"));
    let suggestion = d.suggestion.as_deref().unwrap_or("");
    assert!(suggestion.contains("{LMBD}") && suggestion.contains("{LMBU}"));
}

#[test]
fn press_release_unclosed_key_reports_key_name_and_press_span() {
    let outcome = parse("{PRESS}e");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("E"), "message: {}", d.message);
    assert!(d.message.contains("{RELEASE}"));
    let span = d.span.unwrap();
    assert_eq!((span.start_byte, span.end_byte), (0, 7));
}

#[test]
fn release_without_press_bad_param() {
    let outcome = parse("{RELEASE}e");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("未由 {PRESS} 按住的键"));
    assert!(d.message.contains("E"));
}

#[test]
fn duplicate_press_same_key_bad_param() {
    let outcome = parse("{PRESS}e{PRESS}e{RELEASE}e");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("不能重复按下同一键"));
}

#[test]
fn release_unheld_key_bad_param() {
    let outcome = parse("{PRESS}e{RELEASE}q");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("Q"));
}

#[test]
fn press_ctrl_and_ctrl_press_both_bad_param() {
    let a = parse("{PRESS}{CTRL}e");
    let da = a.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(da.code, "XMBC_BAD_PARAM");
    assert!(da.message.contains("{CTRL}"));

    let b = parse("{CTRL}{PRESS}e");
    let db = b.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(db.code, "XMBC_BAD_PARAM");
    assert!(db.message.contains("待生效修饰键"));
}

#[test]
fn press_release_with_param_bad_param_message() {
    for src in ["{PRESS:abc}", "{RELEASE:e}", "{press:1}", "{release:}"] {
        let outcome = parse(src);
        assert!(outcome.candidates.is_empty(), "{src}");
        let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
        assert_eq!(d.code, "XMBC_BAD_PARAM", "{src}");
        assert!(d.message.contains("不接受参数"), "{src}: {}", d.message);
        assert!(d.suggestion.is_some());
    }
}

#[test]
fn partial_release_reports_remaining_unreleased_key() {
    let outcome = parse("{PRESS}ab{WAITMS:10}{RELEASE}a");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    assert!(d.message.contains("未 {RELEASE} 的按键：B"));
    assert!(!d.message.contains("未 {RELEASE} 的按键：A"));
}

#[test]
fn press_non_ascii_without_any_key_bad_param() {
    assert_eq!(err_code("{PRESS}中文{RELEASE}e"), "XMBC_BAD_PARAM");
}

#[test]
fn press_release_long_macro_cancel_midway_returns_request_cancelled() {
    let id = "xmbc-press-release-mid-cancel-001";
    clear_parse_cancel(id);
    let input = source(&"{PRESS}e{WAITMS:1}{RELEASE}e".repeat(500));
    let opts = ParseOptions {
        request_id: Some(id.to_string()),
        ..ParseOptions::default()
    };
    let mut calls = 0usize;
    let mut hook = || {
        calls += 1;
        if calls == 10 {
            request_parse_cancel(id);
        }
    };
    let outcome = crate::parse::parse_with_cancel_hook_for_test(
        &XmbcAdapter::new(),
        &input,
        &opts,
        &mut hook,
    );
    assert!(is_cancelled_outcome(&outcome), "got {outcome:?}");
    assert!(outcome.candidates.is_empty());
    assert_eq!(calls, 10);
    clear_parse_cancel(id);
}

#[test]
fn repeated_valid_press_release_parses_without_cancel_diagnostics() {
    let outcome = parse_with_options(
        &"{PRESS}e{WAITMS:1}{RELEASE}e".repeat(200),
        &ParseOptions::default(),
    );
    assert!(!outcome.has_global_errors(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.candidates.len(), 1);
    assert_eq!(
        outcome.candidates[0].program.root.steps().unwrap().len(),
        600
    );
}

// ===== 导出与往返 =====

#[test]
fn export_press_release_roundtrip_user_real_macro_identical() {
    let program = ok_program(USER_REAL_MACRO);
    let exp = export_xmbc(&program);
    assert!(exp.ok, "{:?}", exp.diagnostics);
    let text = exp.text.as_deref().unwrap();
    assert!(text.starts_with("{PRESS}E{CLEAR}{WAITMS:310}{RELEASE}E{CLEAR}{WAITMS:610}"));
    let re = parse(text);
    assert!(!re.has_global_errors(), "{:?}", re.diagnostics);
    assert_eq!(re.candidates[0].program.root, program.root);
}

#[test]
fn export_adjacent_key_down_up_mixed_with_key_tap_roundtrip() {
    let ir = core_types::IrProgram::sequence(vec![
        key_down_named("E"),
        key_down_named("Q"),
        IrNode::DelayMs { ms: 50 },
        key_up_named("E"),
        key_up_named("Q"),
        tap_named("W", 10),
    ]);
    let exp = export_xmbc(&ir);
    assert!(exp.ok, "{:?}", exp.diagnostics);
    assert_eq!(
        exp.text.as_deref(),
        Some(
            "{PRESS}E{CLEAR}{PRESS}Q{CLEAR}{WAITMS:50}{RELEASE}E{CLEAR}{RELEASE}Q{CLEAR}{HOLDMS:10}W"
        )
    );
    let re = parse(exp.text.as_deref().unwrap());
    assert!(!re.has_global_errors(), "{:?}", re.diagnostics);
    assert_eq!(re.candidates[0].program.root, ir.root);
}

#[test]
fn export_unbalanced_lone_key_down_and_key_up_unsupported() {
    let down = core_types::IrProgram::sequence(vec![key_down_named("E")]);
    let res = export_xmbc(&down);
    assert!(!res.ok);
    assert!(res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| { d.code == "XMBC_EXPORT_UNSUPPORTED" && d.node_path.as_deref() == Some("0") }));

    let up = core_types::IrProgram::sequence(vec![key_up_named("E")]);
    let res_up = export_xmbc(&up);
    assert!(!res_up.ok);
    assert!(res_up.text.is_none());
    assert!(res_up
        .diagnostics
        .iter()
        .any(|d| { d.code == "XMBC_EXPORT_UNSUPPORTED" && d.node_path.as_deref() == Some("0") }));
}

#[test]
fn export_duplicate_press_and_release_before_press_unsupported() {
    let dup = core_types::IrProgram::sequence(vec![
        key_down_named("E"),
        key_down_named("E"),
        key_up_named("E"),
    ]);
    let res = export_xmbc(&dup);
    assert!(!res.ok && res.text.is_none());
    assert!(res
        .diagnostics
        .iter()
        .any(|d| { d.code == "XMBC_EXPORT_UNSUPPORTED" && d.node_path.as_deref() == Some("1") }));

    let reversed = core_types::IrProgram::sequence(vec![key_up_named("E"), key_down_named("E")]);
    let res_rev = export_xmbc(&reversed);
    assert!(!res_rev.ok && res_rev.text.is_none());
    assert!(res_rev
        .diagnostics
        .iter()
        .any(|d| { d.code == "XMBC_EXPORT_UNSUPPORTED" && d.node_path.as_deref() == Some("0") }));
}

#[test]
fn export_named_vkc_sc_sce_press_release_roundtrip_identical() {
    let ir = core_types::IrProgram::sequence(vec![
        key_down_named("SPACE"),
        IrNode::DelayMs { ms: 50 },
        key_up_named("SPACE"),
        IrNode::KeyDown {
            key: KeyRef::virtual_key(69),
        },
        IrNode::DelayMs { ms: 20 },
        IrNode::KeyUp {
            key: KeyRef::virtual_key(69),
        },
        IrNode::KeyDown {
            key: KeyRef::scan_code(30, false),
        },
        IrNode::KeyUp {
            key: KeyRef::scan_code(30, false),
        },
        IrNode::KeyDown {
            key: KeyRef::scan_code(72, true),
        },
        IrNode::DelayMs { ms: 5 },
        IrNode::KeyUp {
            key: KeyRef::scan_code(72, true),
        },
    ]);
    let exp = export_xmbc(&ir);
    assert!(exp.ok, "{:?}", exp.diagnostics);
    assert_eq!(
        exp.text.as_deref(),
        Some(
            "{PRESS}{SPACE}{CLEAR}{WAITMS:50}{RELEASE}{SPACE}{CLEAR}{PRESS}{VKC:69}{CLEAR}{WAITMS:20}{RELEASE}{VKC:69}{CLEAR}{PRESS}{SC:30}{CLEAR}{RELEASE}{SC:30}{CLEAR}{PRESS}{SCE:72}{CLEAR}{WAITMS:5}{RELEASE}{SCE:72}{CLEAR}"
        )
    );
    let re = parse(exp.text.as_deref().unwrap());
    assert!(!re.has_global_errors(), "{:?}", re.diagnostics);
    assert_eq!(re.candidates[0].program.root, ir.root);
}

#[test]
fn export_modifier_press_release_without_peephole_still_unsupported() {
    let ir = core_types::IrProgram::sequence(vec![
        key_down_named("LCTRL"),
        IrNode::DelayMs { ms: 10 },
        key_up_named("LCTRL"),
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
        .any(|d| d.node_path.as_deref() == Some("2")));
}
