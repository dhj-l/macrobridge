#![allow(dead_code)]

use core_types::{
    MacroSourceAdapter, ParseOptions, ParseOutcome, ParsedMacroCandidate, Severity, SourceInput,
};

pub fn input(text: &str) -> SourceInput {
    SourceInput {
        text: text.to_string(),
        file_name: None,
        declared_source_app: None,
        declared_source_version: None,
    }
}

pub fn parse(text: &str) -> ParseOutcome {
    parse_with(text, ParseOptions::default())
}

pub fn parse_with(text: &str, options: ParseOptions) -> ParseOutcome {
    source_ghub_lua::GhubLuaAdapter::new().parse(&input(text), &options)
}

pub fn find_candidate<'a>(outcome: &'a ParseOutcome, key: &str) -> &'a ParsedMacroCandidate {
    outcome
        .candidates
        .iter()
        .find(|c| c.candidate_key == key)
        .unwrap_or_else(|| panic!("missing candidate {key}; got {:?}", candidate_keys(outcome)))
}

pub fn maybe_candidate<'a>(
    outcome: &'a ParseOutcome,
    key: &str,
) -> Option<&'a ParsedMacroCandidate> {
    outcome.candidates.iter().find(|c| c.candidate_key == key)
}

pub fn candidate_keys(outcome: &ParseOutcome) -> Vec<String> {
    let mut keys: Vec<String> = outcome
        .candidates
        .iter()
        .map(|c| c.candidate_key.clone())
        .collect();
    keys.sort();
    keys
}

pub fn global_error_codes(outcome: &ParseOutcome) -> Vec<String> {
    outcome
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code.clone())
        .collect()
}

pub fn global_codes(outcome: &ParseOutcome) -> Vec<String> {
    outcome.diagnostics.iter().map(|d| d.code.clone()).collect()
}

pub fn candidate_error_codes(c: &ParsedMacroCandidate) -> Vec<String> {
    c.diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code.clone())
        .collect()
}

pub fn candidate_codes(c: &ParsedMacroCandidate) -> Vec<String> {
    c.diagnostics.iter().map(|d| d.code.clone()).collect()
}

pub fn assert_global_error(text: &str, code: &str) -> ParseOutcome {
    let out = parse(text);
    assert!(
        out.has_global_errors(),
        "expected global error {code}, got diagnostics {:?}, candidates {:?}",
        out.diagnostics,
        candidate_keys(&out)
    );
    assert!(
        out.candidates.is_empty(),
        "global error must produce no candidates, got {:?}",
        candidate_keys(&out)
    );
    assert!(
        global_error_codes(&out).iter().any(|c| c == code),
        "expected global error {code}, got {:?}",
        out.diagnostics
    );
    out
}

pub fn assert_candidate_error(text: &str, candidate_key: &str, code: &str) -> ParseOutcome {
    let out = parse(text);
    assert!(
        !out.has_global_errors(),
        "branch error must not become global Error: {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Warning
                && d.code == core_types::error_codes::LUA_PARTIAL_BRANCH_BLOCKED),
        "expected partial branch summary warning, got {:?}",
        out.diagnostics
    );
    let c = find_candidate(&out, candidate_key);
    assert!(
        c.has_errors(),
        "candidate {candidate_key} should be blocked"
    );
    assert!(
        candidate_error_codes(c).iter().any(|e| e == code),
        "expected candidate error {code}, got {:?}",
        c.diagnostics
    );
    assert_eq!(
        c.program,
        core_types::IrProgram::sequence(Vec::new()),
        "blocked candidate must have empty sequence program"
    );
    assert!(c.preview_steps.is_empty());
    assert_eq!(c.estimated_leaf_actions, 0);
    assert!(!c.xmbc_preview.exportable);
    assert!(c.xmbc_preview.preview_text.is_none());
    out
}

pub fn branch(arg: i64, body: &str) -> String {
    format!(
        "function OnEvent(event, arg)\n  if event == \"MOUSE_BUTTON_PRESSED\" and arg == {arg} then\n{body}\n  end\nend\n"
    )
}

pub fn press_branch(arg: i64, body: &str) -> String {
    branch(arg, &format!("    {body}"))
}

pub fn global_branch(arg: i64, body: &str) -> ParseOutcome {
    parse(&press_branch(arg, body))
}

pub fn global_branch_error(arg: i64, body: &str, code: &str) {
    assert_candidate_error(&press_branch(arg, body), &format!("pressed:{arg}"), code);
}

pub fn root_steps(c: &ParsedMacroCandidate) -> &[core_types::IrNode] {
    match &c.program.root {
        core_types::IrNode::Sequence { steps } => steps.as_slice(),
        other => panic!("expected sequence root, got {other:?}"),
    }
}

pub fn ir_kind_list(c: &ParsedMacroCandidate) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![&c.program.root];
    while let Some(node) = stack.pop() {
        out.push(node.kind_str().to_string());
        if let Some(children) = node.steps() {
            for child in children.iter().rev() {
                stack.push(child);
            }
        }
    }
    out
}

pub fn has_ir_kind(c: &ParsedMacroCandidate, kind: &str) -> bool {
    ir_kind_list(c).iter().any(|k| k == kind)
}

pub fn lua_single_quote_path(path: &std::path::Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    s.replace('"', "\\\"")
}
