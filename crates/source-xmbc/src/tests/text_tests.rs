use core_types::{IrNode, KeyRef, ParseOptions, Severity};

use super::{down_named, err_code, ok_steps, parse, parse_with_options, tap_named, up_named};

#[test]
fn bare_uppercase_letters_no_extra_lshift() {
    assert_eq!(
        ok_steps("ABC"),
        vec![tap_named("A", 10), tap_named("B", 10), tap_named("C", 10)]
    );
}

#[test]
fn bare_lowercase_letters_no_extra_lshift() {
    assert_eq!(
        ok_steps("xyz"),
        vec![tap_named("X", 10), tap_named("Y", 10), tap_named("Z", 10)]
    );
}

#[test]
fn bare_digits_map_top_row_digit_keys_not_numpad() {
    let steps = ok_steps("0123456789");
    assert_eq!(steps.len(), 10);
    assert_eq!(steps[0], tap_named("0", 10));
    assert_eq!(steps[9], tap_named("9", 10));
}

#[test]
fn bare_space_is_clickable_space_and_consumes_pending_modifier() {
    let steps = ok_steps("{CTRL} A");
    assert_eq!(
        steps,
        vec![
            down_named("LCTRL"),
            tap_named("SPACE", 10),
            up_named("LCTRL"),
            tap_named("A", 10),
        ]
    );
}

#[test]
fn bare_tab_in_middle_maps_tab_key() {
    let steps = ok_steps("A\tB");
    assert_eq!(
        steps,
        vec![tap_named("A", 10), tap_named("TAB", 10), tap_named("B", 10)]
    );
}

#[test]
fn ascii_punctuation_without_shift_matches_stroke_table() {
    for ch in ['-', '=', '[', ']', '\\', ';', '\'', '`', ',', '.', '/'] {
        let src = format!("A{ch}B");
        let steps = ok_steps(&src);
        let expected_key = core_types::keys::ascii_char_to_stroke(ch).unwrap().key;
        assert_eq!(steps.len(), 3, "char {ch}");
        assert_eq!(
            steps[1],
            IrNode::KeyTap {
                key: expected_key,
                hold_ms: Some(10)
            },
            "punctuation {ch}"
        );
    }
}

#[test]
fn shift_punctuation_bang_wraps_lshift_once() {
    let steps = ok_steps("!");
    assert_eq!(
        steps,
        vec![down_named("LSHIFT"), tap_named("1", 10), up_named("LSHIFT")]
    );
}

#[test]
fn shift_punctuation_with_explicit_shift_deduplicates_lshift() {
    let steps = ok_steps("{SHIFT}!");
    assert_eq!(
        steps,
        vec![down_named("LSHIFT"), tap_named("1", 10), up_named("LSHIFT")],
        "LSHIFT from {{SHIFT}} and from '!' must deduplicate in union"
    );
}

#[test]
fn shift_punctuation_with_ctrl_unions_modifiers_in_canonical_order() {
    let steps = ok_steps("{CTRL}!");
    assert_eq!(
        steps,
        vec![
            down_named("LCTRL"),
            down_named("LSHIFT"),
            tap_named("1", 10),
            up_named("LSHIFT"),
            up_named("LCTRL"),
        ]
    );
}

#[test]
fn non_ascii_chinese_run_merges_into_one_type_text_and_one_info() {
    let outcome = parse("你好世界");
    assert!(!outcome.has_global_errors());
    let steps = outcome.candidates[0].program.root.steps().unwrap();
    assert_eq!(
        steps,
        [IrNode::TypeText {
            text: "你好世界".to_string()
        }]
    );
    let infos: Vec<_> = outcome
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Info)
        .collect();
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].code, "XMBC_NON_ASCII_TEXT");
    assert!(!outcome
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Warning));
}

#[test]
fn non_ascii_runs_split_by_ascii_key_into_multiple_nodes_with_single_info() {
    let outcome = parse("中A文");
    assert!(!outcome.has_global_errors());
    let steps = outcome.candidates[0].program.root.steps().unwrap();
    assert_eq!(
        steps,
        [
            IrNode::TypeText {
                text: "中".to_string()
            },
            tap_named("A", 10),
            IrNode::TypeText {
                text: "文".to_string()
            },
        ]
    );
    assert_eq!(
        outcome
            .diagnostics
            .iter()
            .filter(|d| d.code == "XMBC_NON_ASCII_TEXT")
            .count(),
        1
    );
}

#[test]
fn non_ascii_accented_char_between_ascii_letters() {
    let steps = ok_steps("aéb");
    assert_eq!(
        steps,
        vec![
            tap_named("A", 10),
            IrNode::TypeText {
                text: "é".to_string()
            },
            tap_named("B", 10),
        ]
    );
}

#[test]
fn non_ascii_run_breaks_at_newline_and_newline_skipped() {
    let steps = ok_steps("中\n文");
    assert_eq!(
        steps,
        vec![
            IrNode::TypeText {
                text: "中".to_string()
            },
            IrNode::TypeText {
                text: "文".to_string()
            },
        ]
    );
}

#[test]
fn non_ascii_type_text_does_not_consume_pending_modifiers() {
    let steps = ok_steps("{CTRL}中文A");
    assert_eq!(
        steps,
        vec![
            IrNode::TypeText {
                text: "中文".to_string()
            },
            down_named("LCTRL"),
            tap_named("A", 10),
            up_named("LCTRL"),
        ]
    );
}

#[test]
fn non_ascii_type_text_does_not_consume_pending_holdms() {
    let steps = ok_steps("{HOLDMS:88}中文B");
    assert_eq!(
        steps,
        vec![
            IrNode::TypeText {
                text: "中文".to_string()
            },
            tap_named("B", 88),
        ]
    );
}

#[test]
fn non_ascii_at_end_with_unconsumed_modifier_reports_dangling() {
    assert_eq!(err_code("{CTRL}中文"), "XMBC_DANGLING_MODIFIER");
}

#[test]
fn cr_lf_and_crlf_inside_text_all_skipped() {
    assert_eq!(
        ok_steps("A\r\nB\nC\rD"),
        vec![
            tap_named("A", 10),
            tap_named("B", 10),
            tap_named("C", 10),
            tap_named("D", 10),
        ]
    );
}

#[test]
fn trim_default_only_strips_leading_trailing_newlines_keeps_spaces() {
    let steps = ok_steps("\r\n A \r\n");
    assert_eq!(
        steps,
        vec![
            tap_named("SPACE", 10),
            tap_named("A", 10),
            tap_named("SPACE", 10)
        ]
    );
}

#[test]
fn trim_whitespace_true_strips_spaces_tabs_and_newlines_at_edges() {
    let opts = ParseOptions {
        trim_whitespace: true,
        ..ParseOptions::default()
    };
    let steps = parse_with_options(" \t\r\n  A B  \r\n\t ", &opts)
        .candidates
        .into_iter()
        .next()
        .unwrap()
        .program
        .root
        .steps()
        .unwrap()
        .to_vec();
    assert_eq!(
        steps,
        vec![
            tap_named("A", 10),
            tap_named("SPACE", 10),
            tap_named("B", 10),
        ]
    );
}

#[test]
fn trim_whitespace_true_does_not_strip_inner_tab_which_becomes_tab_key() {
    let opts = ParseOptions {
        trim_whitespace: true,
        ..ParseOptions::default()
    };
    let outcome = parse_with_options("\tA\t", &opts);
    let steps = outcome.candidates[0].program.root.steps().unwrap();
    assert_eq!(steps, [tap_named("A", 10)]);
}

#[test]
fn empty_input_and_newline_only_input_produce_empty_sequence() {
    for text in ["", "\r\n", "\n\r\n"] {
        let outcome = parse(text);
        assert!(!outcome.has_global_errors());
        assert!(outcome.candidates[0]
            .program
            .root
            .steps()
            .is_some_and(|s| s.is_empty()));
    }
}

#[test]
fn span_after_multibyte_cjk_uses_exact_utf8_bytes_and_char_columns() {
    let outcome = parse("中文{FOO}");
    assert!(outcome.has_global_errors());
    assert!(outcome.candidates.is_empty());
    let d = &outcome.diagnostics[0];
    assert_eq!(d.code, "XMBC_UNKNOWN_TAG");
    assert_eq!(d.severity, Severity::Error);
    let span = d.span.expect("span present");
    assert_eq!(span.start_byte, 6, "两个汉字共 6 个 UTF-8 字节");
    assert_eq!(span.end_byte, 11, "{{FOO}} 占 5 字节");
    assert_eq!(span.start_line, 1);
    assert_eq!(span.start_column, 3, "列按 Unicode 字符 1-based 计");
    assert_eq!(span.end_column, 8);
    let excerpt = d.source_excerpt.as_deref().unwrap_or("");
    assert!(excerpt.contains("{FOO}"));
    assert!(d.suggestion.as_deref().is_some_and(|s| !s.is_empty()));
}

#[test]
fn span_on_second_line_after_crlf_and_newline() {
    let outcome = parse("{CTRL}A\r\n{BAR}");
    let d = outcome
        .diagnostics
        .iter()
        .find(|d| d.is_error())
        .expect("error");
    let span = d.span.unwrap();
    assert_eq!(span.start_line, 2);
    assert_eq!(span.start_column, 1);
    assert_eq!(span.start_byte, "{CTRL}A\r\n".len());
}

#[test]
fn span_on_dangling_modifier_points_to_last_pending_modifier_tag() {
    let outcome = parse("A{CTRL}");
    let d = &outcome.diagnostics[0];
    assert_eq!(d.code, "XMBC_DANGLING_MODIFIER");
    let span = d.span.unwrap();
    assert_eq!(span.start_byte, 1);
    assert_eq!(span.end_byte, 7);
    assert!(d.message.contains("LCTRL"));
}

#[test]
fn ascii_control_char_in_text_rejected_not_silently_dropped() {
    let err = err_code("A\u{0001}B");
    assert_eq!(err, "XMBC_BAD_PARAM");
    assert_eq!(err_code("{CTRL}\u{0007}"), "XMBC_BAD_PARAM");
}

#[test]
fn type_text_keyrefs_and_tap_hold_ms_always_some() {
    let steps = ok_steps("A{SPACE}{VKC:66}");
    for s in &steps {
        match s {
            IrNode::KeyTap { hold_ms, .. } => assert!(hold_ms.is_some()),
            other => panic!("unexpected non-tap node {other:?}"),
        }
    }
    if let IrNode::KeyTap { key, .. } = &steps[0] {
        assert_eq!(key, &KeyRef::named("A"));
    } else {
        panic!("expected KeyTap at steps[0]");
    }
}
