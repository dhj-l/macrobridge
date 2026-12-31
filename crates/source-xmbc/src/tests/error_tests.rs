use core_types::Severity;

use super::{err_code, parse};

#[test]
fn nested_open_brace_before_close_reports_malformed() {
    assert_eq!(err_code("{{CTRL}}"), "XMBC_MALFORMED_BRACE");
}

#[test]
fn double_nested_braces_report_malformed() {
    assert_eq!(err_code("{{{LMB}}}"), "XMBC_MALFORMED_BRACE");
}

#[test]
fn unclosed_open_brace_at_eof_reports_malformed() {
    assert_eq!(err_code("{CTRL"), "XMBC_MALFORMED_BRACE");
    assert_eq!(err_code("ABC{WAITMS:10"), "XMBC_MALFORMED_BRACE");
}

#[test]
fn second_tag_open_before_first_close_reports_nested_malformed() {
    assert_eq!(err_code("{WAITMS:10 {LMB}"), "XMBC_MALFORMED_BRACE");
}

#[test]
fn lone_stray_closing_brace_reports_malformed() {
    assert_eq!(err_code("}"), "XMBC_MALFORMED_BRACE");
    assert_eq!(err_code("A}B"), "XMBC_MALFORMED_BRACE");
}

#[test]
fn literal_braces_unescaped_input_both_rejected() {
    assert_eq!(err_code("hello { world"), "XMBC_MALFORMED_BRACE");
    assert_eq!(err_code("hello } world"), "XMBC_MALFORMED_BRACE");
}

#[test]
fn nested_malformed_span_starts_at_first_open_brace_byte() {
    let text = "AB{FOO{BAR}";
    let outcome = parse(text);
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_MALFORMED_BRACE");
    assert_eq!(d.span.unwrap().start_byte, 2);
    assert!(d.span.unwrap().end_byte <= text.len());
    assert!(d.source_excerpt.is_some());
    assert!(d.suggestion.is_some());
}

#[test]
fn unclosed_malformed_span_starts_at_unclosed_open_brace() {
    let text = "{LMB}\n中文{WAIT";
    let outcome = parse(text);
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_MALFORMED_BRACE");
    let span = d.span.unwrap();
    assert_eq!(span.start_byte, text.find("{WAIT").unwrap());
    assert_eq!(span.start_line, 2);
    assert_eq!(span.start_column, 3, "中文占两列，花括号在第 3 列");
}

#[test]
fn stray_closing_brace_span_exact_single_char() {
    let text = "A}B";
    let outcome = parse(text);
    let span = outcome.diagnostics[0].span.unwrap();
    assert_eq!((span.start_byte, span.end_byte), (1, 2));
}

#[test]
fn empty_or_colon_only_braces_report_unknown_tag() {
    assert_eq!(err_code("{}"), "XMBC_UNKNOWN_TAG");
    assert_eq!(err_code("{:10}"), "XMBC_UNKNOWN_TAG");
    assert_eq!(err_code("{   }"), "XMBC_UNKNOWN_TAG");
}

#[test]
fn brace_tag_inner_newline_whitespace_in_param_trimmed() {
    assert_eq!(
        super::ok_steps("{waitms:\n50}"),
        vec![core_types::IrNode::DelayMs { ms: 50 }]
    );
}

#[test]
fn tag_value_with_multiple_colons_param_error() {
    assert_eq!(err_code("{WAITMS:10:20}"), "XMBC_BAD_PARAM");
    assert_eq!(err_code("{SC:1:2}"), "XMBC_BAD_PARAM");
}

#[test]
fn fail_fast_first_error_stops_compilation_with_single_error_diagnostic() {
    let text = "{LMB}{FOO}{RUN:calc.exe}";
    let outcome = parse(text);
    assert!(outcome.candidates.is_empty());
    let errors: Vec<_> = outcome
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .collect();
    assert_eq!(errors.len(), 1, "fail-fast returns exactly first error");
    assert_eq!(errors[0].code, "XMBC_UNKNOWN_TAG");
    let span = errors[0].span.unwrap();
    assert_eq!(&text[span.start_byte..span.end_byte], "{FOO}");
}

#[test]
fn run_tag_in_middle_blocks_entire_input_no_partial_candidates() {
    let outcome = parse("{LMB}{RUN:calc.exe}{RMB}");
    assert!(outcome.candidates.is_empty());
    assert!(outcome
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_RUN_PATH_INVALID" && d.severity == Severity::Error));
}

#[test]
fn errors_never_treat_unknown_brace_text_as_plain_keystrokes() {
    let outcome = parse("abc{UNKNOWNXYZ}def");
    assert!(outcome.candidates.is_empty());
    assert_eq!(outcome.diagnostics.len(), 1);
    assert!(outcome.diagnostics[0].is_error());
}

#[test]
fn dangling_modifier_names_and_suggestion_actionable() {
    let outcome = parse("{CTRL}{RALT}");
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_DANGLING_MODIFIER");
    assert!(d.message.contains("LCTRL") && d.message.contains("RALT"));
    let sug = d.suggestion.as_deref().unwrap_or("");
    assert!(sug.contains("{CLEAR}") || sug.contains("CLEAR"));
}

#[test]
fn param_error_after_large_input_offset_has_correct_span() {
    let prefix = "{LMB}".repeat(2000);
    let text = format!("{prefix}{{SC:999}}");
    let outcome = parse(&text);
    let d = outcome.diagnostics.iter().find(|d| d.is_error()).unwrap();
    assert_eq!(d.code, "XMBC_BAD_PARAM");
    let span = d.span.unwrap();
    assert_eq!(&text[span.start_byte..span.end_byte], "{SC:999}");
    assert_eq!(span.start_byte, 2000 * "{LMB}".len());
}

#[test]
fn madd_unknown_key_does_not_silently_fall_back() {
    assert_eq!(err_code("{NUM0..}"), "XMBC_UNKNOWN_TAG");
    assert_eq!(err_code("{NUM/2}"), "XMBC_UNKNOWN_TAG");
}
