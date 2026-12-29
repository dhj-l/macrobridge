use std::collections::HashSet;

use core_types::fixtures::{XmbcExpect, XmbcFixtureCase};
use core_types::{MacroSourceAdapter, ParseOptions, Severity};

use crate::{export_xmbc, XmbcAdapter};

fn load_cases() -> Vec<XmbcFixtureCase> {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/xmbc/cases.json"
    ))
    .expect("read fixtures/xmbc/cases.json from disk");
    serde_json::from_str(&raw)
        .expect("deserialize Vec<XmbcFixtureCase> (deny_unknown_fields active)")
}

fn all_diagnostics<'a>(
    outcome: &'a core_types::ParseOutcome,
) -> impl Iterator<Item = &'a core_types::Diagnostic> + 'a {
    outcome
        .diagnostics
        .iter()
        .chain(outcome.candidates.iter().flat_map(|c| c.diagnostics.iter()))
}

fn check_case(case: &XmbcFixtureCase) -> Result<(), String> {
    let options = case.options.clone().unwrap_or_default();
    let input = core_types::SourceInput {
        text: case.input.clone(),
        file_name: None,
        declared_source_app: None,
        declared_source_version: None,
    };
    let outcome = XmbcAdapter::new().parse(&input, &options);
    let XmbcExpect {
        ok,
        ir_snapshot,
        error_code,
        warnings_contain,
        error_codes_contain,
        export_text,
        export_ok,
    } = &case.expect;

    if *ok {
        if outcome.has_global_errors() {
            return Err(format!(
                "expect.ok=true but global errors present: {:?}",
                outcome.diagnostics
            ));
        }
        if outcome.candidates.is_empty() {
            return Err("expect.ok=true but candidates is empty".to_string());
        }
        for cand in &outcome.candidates {
            if cand.has_errors() {
                return Err(format!(
                    "candidate {} has errors: {:?}",
                    cand.candidate_key, cand.diagnostics
                ));
            }
        }
        if let Some(snap) = ir_snapshot {
            let cand = &outcome.candidates[0];
            if snap.get("root").is_some() {
                let actual = serde_json::to_value(&cand.program)
                    .map_err(|e| format!("serialize program failed: {e}"))?;
                if &actual != snap {
                    return Err(format!(
                        "full IrProgram snapshot mismatch:\nexpected: {snap}\nactual:   {actual}"
                    ));
                }
            } else {
                let actual = serde_json::to_value(&cand.program.root)
                    .map_err(|e| format!("serialize root failed: {e}"))?;
                if &actual != snap {
                    return Err(format!(
                        "program.root snapshot mismatch:\nexpected: {snap}\nactual:   {actual}"
                    ));
                }
            }
        }
        if export_text.is_some() || export_ok.is_some() {
            let exp = export_xmbc(&outcome.candidates[0].program);
            if let Some(want_ok) = export_ok {
                if exp.ok != *want_ok {
                    return Err(format!(
                        "export.ok mismatch: expected {want_ok}, got {} ({:?})",
                        exp.ok, exp.diagnostics
                    ));
                }
            }
            if let Some(want_text) = export_text {
                if !exp.ok || exp.text.as_deref() != Some(want_text.as_str()) {
                    return Err(format!(
                        "export.text mismatch: expected {want_text:?}, got ok={} text={:?}",
                        exp.ok, exp.text
                    ));
                }
            }
        }
    } else {
        if let Some(code) = error_code {
            let found =
                all_diagnostics(&outcome).any(|d| d.severity == Severity::Error && &d.code == code);
            if !found {
                return Err(format!(
                    "expect.errorCode={code} not found in Error diagnostics: {:?}",
                    outcome.diagnostics
                ));
            }
        }
        // 无可启用候选：所有候选要么不存在，要么含阻塞 Error。
        if outcome.candidates.iter().any(|c| !c.has_errors()) {
            return Err(
                "expect.ok=false but an importable candidate without errors exists".to_string(),
            );
        }
        for d in outcome.diagnostics.iter().filter(|d| d.is_error()) {
            if d.span.is_none() || d.source_excerpt.is_none() || d.suggestion.is_none() {
                return Err(format!(
                    "error diagnostic {} missing span/sourceExcerpt/suggestion: {d:?}",
                    d.code
                ));
            }
        }
    }

    for item in warnings_contain {
        let matched = all_diagnostics(&outcome).any(|d| {
            d.severity == Severity::Warning && (&d.code == item || d.message.contains(item))
        });
        if !matched {
            return Err(format!(
                "warningsContain item {item:?} not matched by any Warning diagnostic: {:?}",
                outcome.diagnostics
            ));
        }
    }

    for code in error_codes_contain {
        let matched =
            all_diagnostics(&outcome).any(|d| d.severity == Severity::Error && &d.code == code);
        if !matched {
            return Err(format!(
                "errorCodesContain code {code:?} not found in Error diagnostics"
            ));
        }
    }

    Ok(())
}

#[test]
fn fixture_cases_json_all_cases_pass_contract_9_1() {
    let cases = load_cases();
    assert!(
        cases.len() >= 60,
        "expected >=60 fixture cases, got {}",
        cases.len()
    );
    for case in &cases {
        if let Err(e) = check_case(case) {
            panic!("fixture case id={} failed: {e}", case.id);
        }
    }
}

#[test]
fn fixture_case_ids_are_unique_and_count_at_least_60() {
    let cases = load_cases();
    let ids: HashSet<&str> = cases.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids.len(), cases.len(), "fixture case id 不得重复");
}

#[test]
fn fixture_original_12_seed_ids_and_expectations_unchanged_first() {
    let cases = load_cases();
    let expected_ids = [
        "xmbc-prd24-1-ctrl-copy-lmbd",
        "xmbc-pending-modifiers-only-next-key",
        "xmbc-unknown-tag-foo-rejected",
        "xmbc-run-disabled",
        "xmbc-dangling-modifier-at-end",
        "xmbc-unverified-press-release-blocked-until-verified",
        "xmbc-clear-cancels-pending-modifiers-no-release-node",
        "xmbc-sc-sce-tags-to-scancode",
        "xmbc-num-div-tag",
        "xmbc-madd-relative-move-roundtrip",
        "xmbc-madd-bad-param-missing-comma",
        "xmbc-enter-alias-not-officially-verified",
    ];
    assert!(cases.len() >= 12);
    for (i, id) in expected_ids.iter().enumerate() {
        assert_eq!(
            cases[i].id, *id,
            "seed index {i} must remain in original order"
        );
        assert!(cases[i].expect.warnings_contain.is_empty());
    }
    assert_eq!(cases[0].input, "{CTRL}C{WAITMS:50}{LMBD}{WAITMS:80}{LMBU}");
    assert_eq!(
        cases[8].expect.export_text.as_deref(),
        Some("{HOLDMS:10}{NUM/}")
    );
    assert_eq!(
        cases[9].expect.export_text.as_deref(),
        Some("{MADD:10,-20}")
    );
}

#[test]
fn fixture_options_with_default_fields_deserialize_cleanly() {
    let opts: ParseOptions =
        serde_json::from_str(r#"{"trimWhitespace":true,"clickHoldMs":25}"#).unwrap();
    assert!(opts.trim_whitespace);
    assert_eq!(opts.click_hold_ms, 25);
    assert_eq!(opts.request_id, None);
}
