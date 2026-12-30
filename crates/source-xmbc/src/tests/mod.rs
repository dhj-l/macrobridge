use core_types::{
    MacroSourceAdapter, ParseOptions, ParseOutcome, ProgramValidator, Severity, SourceInput,
};

use crate::{export_xmbc, XmbcAdapter, ADAPTER_ID, ADAPTER_VERSION, DISPLAY_NAME};

mod cancel_tests;
mod detect_tests;
mod error_tests;
mod export_tests;
mod fixture_tests;
mod fuzz_tests;
mod param_tests;
mod press_release_tests;
mod roundtrip_tests;
mod tag_tests;
mod text_tests;

fn source(text: &str) -> SourceInput {
    SourceInput {
        text: text.to_string(),
        file_name: None,
        declared_source_app: None,
        declared_source_version: None,
    }
}

fn parse(text: &str) -> ParseOutcome {
    XmbcAdapter::new().parse(&source(text), &ParseOptions::default())
}

fn parse_with_options(text: &str, options: &ParseOptions) -> ParseOutcome {
    XmbcAdapter::new().parse(&source(text), options)
}

fn ok_steps(text: &str) -> Vec<core_types::IrNode> {
    let outcome = parse(text);
    assert!(
        !outcome.has_global_errors(),
        "expected `{text}` to parse Ok, got diagnostics: {:?}",
        outcome.diagnostics
    );
    assert_eq!(
        outcome.candidates.len(),
        1,
        "expected exactly 1 candidate for `{text}`"
    );
    outcome.candidates[0]
        .program
        .root
        .steps()
        .expect("root sequence")
        .to_vec()
}

fn ok_program(text: &str) -> core_types::IrProgram {
    let outcome = parse(text);
    assert!(
        !outcome.has_global_errors(),
        "expected `{text}` to parse Ok, got diagnostics: {:?}",
        outcome.diagnostics
    );
    outcome.candidates[0].program.clone()
}

fn err_code(text: &str) -> String {
    let outcome = parse(text);
    assert!(
        outcome.candidates.is_empty(),
        "failed parse of `{text}` must not return candidates"
    );
    let d = outcome
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .unwrap_or_else(|| panic!("expected Error diagnostic for `{text}`, got {outcome:?}"));
    d.code.clone()
}

fn tap_named(name: &str, hold_ms: u32) -> core_types::IrNode {
    core_types::IrNode::KeyTap {
        key: core_types::KeyRef::named(name),
        hold_ms: Some(hold_ms),
    }
}

fn down_named(name: &str) -> core_types::IrNode {
    core_types::IrNode::KeyDown {
        key: core_types::KeyRef::named(name),
    }
}

fn up_named(name: &str) -> core_types::IrNode {
    core_types::IrNode::KeyUp {
        key: core_types::KeyRef::named(name),
    }
}

#[test]
fn input_size_guard_works() {
    assert!(crate::check_input_size("{CTRL}C{CTRL}V").is_ok());
    let too_big = "a".repeat(core_types::MAX_SOURCE_UTF16_UNITS + 1);
    assert_eq!(
        crate::check_input_size(&too_big).unwrap_err().code,
        "INPUT_TOO_LARGE"
    );
}

#[test]
fn adapter_identity_and_construction_contract() {
    let a = XmbcAdapter;
    let b = XmbcAdapter::new();
    let c = <XmbcAdapter as Default>::default();
    assert_eq!(a.id(), ADAPTER_ID);
    assert_eq!(a.id(), "xmbc.simkeys");
    assert_eq!(a.version(), ADAPTER_VERSION);
    assert_eq!(a.version(), "1.0.0");
    assert_eq!(a.display_name(), DISPLAY_NAME);
    assert_eq!(a.display_name(), "XMBC SimKeys");
    assert_eq!(format!("{b:?}"), format!("{c:?}"));
}

#[test]
fn exported_symbols_and_program_validator_compatibility() {
    let program = ok_program("{CTRL}C{WAITMS:50}{LMB}");
    assert!(ProgramValidator::validate(&program).is_ok());
    let exp = export_xmbc(&program);
    assert!(exp.ok);
    assert!(exp.text.is_some());
}

#[test]
fn exact_2mib_utf16_units_passes_precheck_and_reports_node_budget_not_size() {
    let exact = "a".repeat(core_types::MAX_SOURCE_UTF16_UNITS);
    assert!(crate::check_input_size(&exact).is_ok());
    let outcome = parse(&exact);
    assert!(!outcome.candidates.is_empty() || outcome.has_global_errors());
    assert!(
        !outcome
            .diagnostics
            .iter()
            .any(|d| d.code == core_types::error_codes::INPUT_TOO_LARGE),
        "exact 2 Mi UTF-16 units must not trigger INPUT_TOO_LARGE"
    );
}
