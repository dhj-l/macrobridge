use core_types::error_codes::INPUT_TOO_LARGE;
use core_types::{
    clear_parse_cancel, is_cancelled_outcome, is_parse_cancelled, request_parse_cancel,
    CancelFlagGuard, MacroSourceAdapter, ParseOptions, Severity,
};

use crate::parse::parse_with_cancel_hook_for_test;
use crate::{export_xmbc, XmbcAdapter};

use super::{parse_with_options, source};

fn opts_with_request(id: &str) -> ParseOptions {
    ParseOptions {
        request_id: Some(id.to_string()),
        ..ParseOptions::default()
    }
}

#[test]
fn pre_cancelled_request_returns_cancelled_outcome_and_clears_explicitly() {
    let id = "xmbc-agent-a-pre-cancel-001";
    clear_parse_cancel(id);
    request_parse_cancel(id);
    assert!(is_parse_cancelled(id));

    let outcome = parse_with_options("{CTRL}C{LMB}", &opts_with_request(id));
    assert!(
        outcome.candidates.is_empty(),
        "cancelled outcome must have no candidates"
    );
    assert!(is_cancelled_outcome(&outcome));
    assert_eq!(outcome.adapter_id, "xmbc.simkeys");
    assert_eq!(outcome.adapter_version, "1.0.0");
    assert!(outcome
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error && d.code == "REQUEST_CANCELLED"));

    // 适配器自身不清理标记（由 app-service 的 CancelFlagGuard 或调用方清理）
    assert!(is_parse_cancelled(id));
    clear_parse_cancel(id);
    assert!(!is_parse_cancelled(id));
}

#[test]
fn cancel_flag_guard_drop_cleans_marker_and_subsequent_same_id_parse_succeeds() {
    let id = "xmbc-agent-a-guard-clean-002";
    clear_parse_cancel(id);
    request_parse_cancel(id);
    {
        let guard = CancelFlagGuard::new(Some(id.to_string()));
        assert!(guard.is_cancelled());
        let outcome = XmbcAdapter::new().parse(&source("{CTRL}C"), &opts_with_request(id));
        assert!(is_cancelled_outcome(&outcome));
    }
    assert!(
        !is_parse_cancelled(id),
        "CancelFlagGuard Drop must remove registry marker"
    );

    let outcome2 = parse_with_options("{CTRL}C", &opts_with_request(id));
    assert!(!is_cancelled_outcome(&outcome2));
    assert_eq!(outcome2.candidates.len(), 1);
}

#[test]
fn non_cancelled_request_id_and_none_request_id_parse_normally() {
    let id = "xmbc-agent-a-noncancelled-003";
    clear_parse_cancel(id);
    let outcome = parse_with_options("{LMB}A", &opts_with_request(id));
    assert!(!outcome.has_global_errors());
    assert_eq!(outcome.candidates.len(), 1);

    let other = "xmbc-agent-a-other-request-004";
    request_parse_cancel(other);
    let none_outcome = XmbcAdapter::new().parse(&source("{LMB}"), &ParseOptions::default());
    assert_eq!(none_outcome.candidates.len(), 1);
    assert!(!is_cancelled_outcome(&none_outcome));
    clear_parse_cancel(other);
}

#[test]
fn mid_parse_cancel_at_tag_boundary_checkpoint_aborts_early() {
    let id = "xmbc-agent-a-mid-tag-cancel-005";
    clear_parse_cancel(id);
    let input = source(&"{LMB}{WAITMS:5}".repeat(2000));
    let opts = opts_with_request(id);

    let mut calls = 0usize;
    let mut hook = || {
        calls += 1;
        if calls == 25 {
            request_parse_cancel(id);
        }
    };
    let outcome = parse_with_cancel_hook_for_test(&XmbcAdapter::new(), &input, &opts, &mut hook);
    assert!(
        is_cancelled_outcome(&outcome),
        "expected mid-parse cancel outcome, got {outcome:?}"
    );
    assert!(outcome.candidates.is_empty());
    assert_eq!(
        calls, 25,
        "must abort immediately inside checkpoint #25 where flag was set (not continue parsing remaining tags)"
    );
    clear_parse_cancel(id);
    assert!(!is_parse_cancelled(id));
}

#[test]
fn mid_parse_cancel_at_1024_char_scan_checkpoint_aborts_early() {
    let id = "xmbc-agent-a-mid-char-cancel-006";
    clear_parse_cancel(id);
    // 纯字符无标签文本，确保命中的是 1024 字符扫描检查点而非标签边界检查点。
    let input = source(&"A".repeat(50_000));
    let opts = opts_with_request(id);

    let mut calls = 0usize;
    let mut hook = || {
        calls += 1;
        if calls == 2 {
            request_parse_cancel(id);
        }
    };
    let outcome = parse_with_cancel_hook_for_test(&XmbcAdapter::new(), &input, &opts, &mut hook);
    assert!(is_cancelled_outcome(&outcome));
    assert!(outcome.candidates.is_empty());
    assert_eq!(
        calls, 2,
        "checkpoint #1 at start (cancel=false), checkpoint #2 at 1024th char sets flag and is detected immediately"
    );
    clear_parse_cancel(id);
}

#[test]
fn cancel_takes_precedence_over_subsequent_syntax_error() {
    let id = "xmbc-agent-a-cancel-vs-err-007";
    clear_parse_cancel(id);
    request_parse_cancel(id);
    let outcome = parse_with_options("{RUN:evil.exe}", &opts_with_request(id));
    assert!(is_cancelled_outcome(&outcome));
    assert!(!outcome
        .diagnostics
        .iter()
        .any(|d| d.code == "XMBC_RUN_PATH_INVALID" || d.code == "XMBC_RUN_REQUIRES_AUTHORIZATION"));
    clear_parse_cancel(id);
}

#[test]
fn input_too_large_rejected_with_no_candidates_and_suggestion() {
    let too_big = "a".repeat(core_types::MAX_SOURCE_UTF16_UNITS + 10);
    let outcome = super::parse(&too_big);
    assert!(outcome.candidates.is_empty());
    assert!(outcome.has_global_errors());
    assert_eq!(outcome.diagnostics[0].code, INPUT_TOO_LARGE);
    assert!(outcome.diagnostics[0].suggestion.is_some());
}

#[test]
fn candidate_fields_and_preview_contract_exact() {
    let outcome = super::parse("{CTRL}C{WAITMS:10}{LMB}");
    assert_eq!(outcome.adapter_id, "xmbc.simkeys");
    assert_eq!(outcome.adapter_version, "1.0.0");
    assert_eq!(outcome.candidates.len(), 1);
    assert!(outcome.enable_primary_mouse_button_events.is_none());
    assert!(outcome.skipped_branches.is_empty());
    let c = &outcome.candidates[0];
    assert_eq!(c.candidate_key, "xmbc:main");
    assert!(!c.suggested_name.is_empty());
    assert!(c.trigger_hint.is_none());
    assert!(!c.suggest_block_original);
    assert_eq!(
        c.default_binding_suggestion.mode,
        core_types::PlaybackMode::OnPress
    );
    assert!(!c.default_binding_suggestion.block_original);
    assert!(!c.has_errors());
    assert!(c.diagnostics.is_empty());
    assert!(c.xmbc_preview.exportable);
    assert_eq!(c.preview_steps.len(), c.program.root.steps().unwrap().len());
    assert_eq!(export_xmbc(&c.program).ok, c.xmbc_preview.exportable);
}
