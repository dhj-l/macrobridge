use core_types::{
    fixtures::{ExpectedLuaCandidate, GhubLuaFixtureCase},
    IrProgram, MacroSourceAdapter, ParseOptions, ProgramValidator, Severity,
    DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT,
};

mod common;
use common::*;

fn collect_ir_kinds(root: &core_types::IrNode) -> Vec<String> {
    let mut kinds = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        kinds.push(n.kind_str().to_string());
        if let Some(steps) = n.steps() {
            for s in steps.iter().rev() {
                stack.push(s);
            }
        }
    }
    kinds
}

fn assert_expected_candidate(
    case_id: &str,
    ec: &ExpectedLuaCandidate,
    c: &core_types::ParsedMacroCandidate,
) {
    if let Some(btn) = ec.trigger_mouse_button {
        assert_eq!(
            c.trigger_hint.as_ref().and_then(|h| h.mouse_button),
            Some(btn),
            "fixture {case_id} {} triggerMouseButton",
            ec.candidate_key
        );
    }
    if let Some(ev) = ec.trigger_event {
        assert_eq!(
            c.trigger_hint.as_ref().and_then(|h| h.event),
            Some(ev),
            "fixture {case_id} {} triggerEvent",
            ec.candidate_key
        );
    }
    if let Some(mode) = ec.playback_mode {
        assert_eq!(
            c.default_binding_suggestion.mode, mode,
            "fixture {case_id} {} defaultBindingSuggestion.mode",
            ec.candidate_key
        );
        assert_eq!(
            c.trigger_hint.as_ref().and_then(|h| h.playback_mode),
            Some(mode),
            "fixture {case_id} {} triggerHint.playbackMode must match suggestion",
            ec.candidate_key
        );
    }
    if let Some(block) = ec.suggest_block_original {
        assert_eq!(
            c.suggest_block_original, block,
            "fixture {case_id} {} suggestBlockOriginal",
            ec.candidate_key
        );
        assert_eq!(
            c.default_binding_suggestion.block_original, block,
            "fixture {case_id} {} default blockOriginal sync",
            ec.candidate_key
        );
    }
    if let Some(snap) = &ec.program_ir_snapshot {
        let actual = if snap.get("root").is_some() {
            serde_json::to_value(&c.program).unwrap()
        } else {
            serde_json::to_value(&c.program.root).unwrap()
        };
        assert_eq!(
            &actual, snap,
            "fixture {case_id} {} programIrSnapshot mismatch",
            ec.candidate_key
        );
    }
    if !ec.ir_node_types_contain.is_empty() {
        let kinds = collect_ir_kinds(&c.program.root);
        for tag in &ec.ir_node_types_contain {
            assert!(
                kinds.contains(tag),
                "fixture {case_id} {} missing IR kind {tag}: {kinds:?}",
                ec.candidate_key
            );
        }
    }
    for code in &ec.diagnostic_codes_contain {
        assert!(
            c.diagnostics.iter().any(|d| &d.code == code),
            "fixture {case_id} {} missing diagnostic code {code}: {:?}",
            ec.candidate_key,
            c.diagnostics
        );
    }
    for item in &ec.warnings_contain {
        assert!(
            c.diagnostics.iter().any(|d| {
                d.severity == Severity::Warning
                    && (&d.code == item || d.message.contains(item.as_str()))
            }),
            "fixture {case_id} {} missing warning {item}: {:?}",
            ec.candidate_key,
            c.diagnostics
        );
    }
    for code in &ec.expect_error_codes {
        assert!(
            c.diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error && &d.code == code),
            "fixture {case_id} {} missing Error {code}: {:?}",
            ec.candidate_key,
            c.diagnostics
        );
    }
    for note in &ec.downgrade_notes_contain {
        assert!(
            c.downgrade_notes
                .iter()
                .any(|n| n == note || n.contains(note)),
            "fixture {case_id} {} missing downgradeNote {note}: {:?}",
            ec.candidate_key,
            c.downgrade_notes
        );
    }
    for kind in &ec.suggested_fix_kinds_contain {
        assert!(
            c.diagnostics
                .iter()
                .filter_map(|d| d.suggested_fix.as_ref())
                .any(|f| f.kind == *kind),
            "fixture {case_id} {} missing suggestedFix {kind:?}: {:?}",
            ec.candidate_key,
            c.diagnostics
        );
    }
    if !ec.expect_error_codes.is_empty() {
        assert!(
            c.has_errors(),
            "fixture {case_id} {} expected has_errors()",
            ec.candidate_key
        );
        assert_eq!(
            c.program,
            IrProgram::sequence(Vec::new()),
            "fixture {case_id} {} blocked program must be empty sequence",
            ec.candidate_key
        );
        assert!(
            c.preview_steps.is_empty(),
            "fixture {case_id} {} blocked preview_steps must be empty",
            ec.candidate_key
        );
        assert_eq!(c.estimated_leaf_actions, 0);
        assert!(!c.xmbc_preview.exportable);
        assert!(c.xmbc_preview.preview_text.is_none());
    } else {
        assert!(
            ProgramValidator::validate(&c.program).is_ok(),
            "fixture {case_id} {} non-blocked program must pass ProgramValidator",
            ec.candidate_key
        );
    }
}

#[test]
fn ghub_lua_fixture_schema_and_count_and_seed_preservation() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/ghub-lua/cases.json"
    );
    let raw = std::fs::read_to_string(path).expect("read ghub-lua cases.json");
    let cases: Vec<GhubLuaFixtureCase> = serde_json::from_str(&raw)
        .expect("cases.json must deserialize strictly into GhubLuaFixtureCase");
    assert!(
        cases.len() >= 40,
        "expected >= 40 fixture cases, got {}",
        cases.len()
    );
    let mut ids: Vec<&str> = cases.iter().map(|c| c.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), cases.len(), "fixture ids must be unique");
    for seed in [
        "lua-prd24-2-two-candidates",
        "lua-button-numbering-anti-confusion",
        "lua-dynamic-loop-blocked-with-suggested-fix",
        "lua-dynamic-loop-explicit-fix-applied",
    ] {
        assert!(cases.iter().any(|c| c.id == seed), "missing seed {seed}");
    }
}

#[test]
fn ghub_lua_fixture_all_cases_match_contract_semantics() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/ghub-lua/cases.json"
    );
    let raw = std::fs::read_to_string(path).expect("read ghub-lua cases.json");
    let cases: Vec<GhubLuaFixtureCase> =
        serde_json::from_str(&raw).expect("deserialize cases.json");
    let adapter = source_ghub_lua::GhubLuaAdapter::new();

    for case in &cases {
        let options = case.options.clone().unwrap_or_default();
        let outcome = adapter.parse(&input(&case.lua), &options);

        for code in &case.expect_global_errors {
            assert!(
                outcome
                    .diagnostics
                    .iter()
                    .any(|d| d.severity == Severity::Error && &d.code == code),
                "fixture {} missing global Error {code}: {:?}",
                case.id,
                outcome.diagnostics
            );
        }

        let mut actual_keys: Vec<String> = outcome
            .candidates
            .iter()
            .map(|c| c.candidate_key.clone())
            .collect();
        let mut sorted_actual = actual_keys.clone();
        sorted_actual.sort();
        sorted_actual.dedup();
        assert_eq!(
            actual_keys.len(),
            sorted_actual.len(),
            "fixture {} duplicate candidate keys: {:?}",
            case.id,
            actual_keys
        );
        let mut expected_keys: Vec<String> = case
            .expect_candidates
            .iter()
            .map(|e| e.candidate_key.clone())
            .collect();
        expected_keys.sort();
        actual_keys.sort();
        assert_eq!(
            actual_keys, expected_keys,
            "fixture {} expectCandidates exact key set mismatch (got keys {:?}, global diags {:?})",
            case.id, actual_keys, outcome.diagnostics
        );

        for ec in &case.expect_candidates {
            let c = outcome
                .candidates
                .iter()
                .find(|c| c.candidate_key == ec.candidate_key)
                .expect("candidate existence guaranteed by exact set check");
            assert_expected_candidate(&case.id, ec, c);
        }

        for key in &case.expect_skipped_branches {
            assert!(
                outcome
                    .skipped_branches
                    .iter()
                    .any(|s| &s.candidate_key == key),
                "fixture {} expectSkippedBranches missing {key}: {:?}",
                case.id,
                outcome.skipped_branches
            );
        }
    }
}

#[test]
fn downgrade_note_constant_value_exact() {
    assert_eq!(
        DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT,
        "原始脚本循环条件被移除，改由软件触发模式接管循环"
    );
}

#[test]
fn pre_cancelled_request_immediately_returns_cancelled_outcome() {
    let id = format!("lua-pre-cancel-{}", std::process::id());
    let _guard = core_types::CancelFlagGuard::new(Some(id.clone()));
    core_types::request_parse_cancel(&id);
    let opts = ParseOptions {
        request_id: Some(id.clone()),
        ..ParseOptions::default()
    };
    let out = parse_with(
        "function OnEvent(e, a) if a == 4 then PressKey(\"a\") end end",
        opts,
    );
    assert!(core_types::is_cancelled_outcome(&out));
    assert!(out.candidates.is_empty());
    assert!(out.skipped_branches.is_empty());
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].code, "REQUEST_CANCELLED");
    assert_eq!(out.diagnostics[0].severity, Severity::Error);
}

#[test]
fn unrelated_request_id_cancellation_does_not_affect_parse() {
    let other = format!("lua-other-cancel-{}", std::process::id());
    let _guard = core_types::CancelFlagGuard::new(Some(other.clone()));
    core_types::request_parse_cancel(&other);
    let opts = ParseOptions {
        request_id: Some(format!("lua-uncancelled-{}", std::process::id())),
        ..ParseOptions::default()
    };
    let out = parse_with(&press_branch(4, "PressKey(\"a\")"), opts);
    assert!(!core_types::is_cancelled_outcome(&out));
    assert_eq!(candidate_keys(&out), vec!["pressed:4"]);
}

#[test]
fn nested_expanding_for_loop_shape_completes_normally_when_not_cancelled() {
    let src = press_branch(
        4,
        "for i = 1, 20 do for j = 1, 20 do MoveMouseRelative(i + j, j) end end",
    );
    let out = parse(&src);
    let c = find_candidate(&out, "pressed:4");
    assert!(!c.has_errors(), "{:?}", c.diagnostics);
    assert_eq!(root_steps(c).len(), 400);
}

#[test]
fn cancellation_mid_evaluation_hits_checkpoint_and_discards_partial_candidates() {
    let src = r#"
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" then
    for i = 1, 150 do
      for j = 1, 50 do
        MoveMouseRelative(i + j, j)
      end
    end
  end
end
"#;
    let id = format!("lua-mid-cancel-{}", std::process::id());
    let id_worker = id.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(5));
        core_types::request_parse_cancel(&id_worker);
    });
    let _guard = core_types::CancelFlagGuard::new(Some(id.clone()));
    let opts = ParseOptions {
        request_id: Some(id.clone()),
        ..ParseOptions::default()
    };
    let out = parse_with(src, opts);
    worker.join().expect("cancel worker join");
    assert!(
        core_types::is_cancelled_outcome(&out),
        "expected mid-parse cancellation, got candidates {:?} diags {:?}",
        candidate_keys(&out),
        out.diagnostics
    );
    assert!(out.candidates.is_empty());
}

#[test]
fn malicious_scripts_create_no_files_in_working_or_temp_directory() {
    let dir = tempfile::tempdir().unwrap();
    let marker1 = dir.path().join("marker_require.txt");
    let marker2 = dir.path().join("marker_io_open.txt");
    let p1 = lua_single_quote_path(&marker1);
    let p2 = lua_single_quote_path(&marker2);
    let scripts = vec![
        format!("local f = io.open(\"{p2}\", \"w\")\nfunction OnEvent(e,a) end"),
        format!("function OnEvent(e, a) if a == 4 then io.open(\"{p2}\", \"w\") end end"),
        format!("function OnEvent(e, a) local m = require(\"{p1}\") end"),
        format!("function OnEvent(e, a) loadstring(\"io.open('{p2}','w')\")() end"),
        format!("function OnEvent(e, a) if a == 4 then OutputLogMessage(os.execute(\"echo x > {p1}\")) end end"),
    ];
    for s in &scripts {
        let _ = parse(s);
    }
    assert!(!marker1.exists());
    assert!(!marker2.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
