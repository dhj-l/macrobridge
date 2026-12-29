use core_types::{summarize_program, MacroSourceAdapter, ProgramValidator, Severity, SourceInput};
use proptest::prelude::*;

use crate::XmbcAdapter;

fn program_has_release_modifiers(program: &core_types::IrProgram) -> bool {
    summarize_program(program)
        .iter()
        .any(|s| s.node_kind == "release_modifiers")
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3_000))]

    #[test]
    fn proptest_random_simkeys_like_strings_never_panic_or_emit_partial_or_release_nodes(
        raw in prop::collection::vec(
            prop::sample::select(vec![
                '{', '}', ':', '-', ',', '+', '*', '/', '.', 'A', 'z', '0', '9', ' ',
                '\t', '\r', '\n', '中', '文', 'é', '😀', 'C', 'L', 'R', 'M', 'B', 'W', 'S', 'K', 'X',
            ]),
            0..160
        ),
        trim_ws in prop::bool::ANY,
        hold in prop::option::of(0u32..700_000u32),
    ) {
        let text: String = raw.into_iter().collect();
        let input = SourceInput {
            text,
            file_name: None,
            declared_source_app: None,
            declared_source_version: None,
        };
        let adapter = XmbcAdapter::new();
        let det = adapter.detect(&input);
        prop_assert!(!det.evidence.is_empty());
        prop_assert_eq!(det.adapter_id.as_str(), "xmbc.simkeys");

        let opts = core_types::ParseOptions {
            trim_whitespace: trim_ws,
            click_hold_ms: hold.unwrap_or(core_types::DEFAULT_CLICK_HOLD_MS),
            ..core_types::ParseOptions::default()
        };
        let outcome = core_types::MacroSourceAdapter::parse(&adapter, &input, &opts);
        prop_assert_eq!(outcome.adapter_id.as_str(), "xmbc.simkeys");
        if outcome.has_global_errors() {
            prop_assert!(outcome.candidates.is_empty(), "global errors must mean zero candidates");
            for d in outcome.diagnostics.iter().filter(|d| d.severity == Severity::Error) {
                prop_assert!(d.suggestion.is_some(), "Error {} must carry suggestion", d.code);
            }
        } else {
            prop_assert_eq!(outcome.candidates.len(), 1);
            let c = &outcome.candidates[0];
            prop_assert!(!c.has_errors());
            prop_assert!(!program_has_release_modifiers(&c.program));
            prop_assert!(ProgramValidator::validate(&c.program).is_ok());
        }
    }

    #[test]
    fn proptest_brace_tag_params_and_brace_fragments_never_panic(
        head in prop::sample::select(vec![
            "WAIT", "WAITMS", "HOLD", "HOLDMS", "VKC", "EXT", "SC", "SCE", "MADD",
            "RUN", "CB", "PRESS", "RELEASE", "CLEAR", "CTRL", "LMB", "VOL+", "FOO", "F1", "F25",
        ]),
        arg in ".*",
        close in prop::bool::ANY,
    ) {
        let clean_arg: String = arg.chars().filter(|c| *c != '\n' && *c != '\r').take(64).collect();
        let text = if close {
            format!("{{{head}:{clean_arg}}}")
        } else {
            format!("{{{head}:{clean_arg}")
        };
        let input = SourceInput {
            text,
            file_name: None,
            declared_source_app: None,
            declared_source_version: None,
        };
        let outcome = core_types::MacroSourceAdapter::parse(
            &XmbcAdapter::new(),
            &input,
            &core_types::ParseOptions::default(),
        );
        if outcome.has_global_errors() {
            prop_assert!(outcome.candidates.is_empty());
        } else {
            prop_assert_eq!(outcome.candidates.len(), 1);
            prop_assert!(!program_has_release_modifiers(&outcome.candidates[0].program));
        }
    }
}
