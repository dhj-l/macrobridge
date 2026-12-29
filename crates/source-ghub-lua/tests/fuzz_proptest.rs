use core_types::{MacroSourceAdapter, ParseOptions, ProgramValidator, SourceInput};
use proptest::{prelude::*, test_runner::Config as ProptestConfig};

fn fragment_strategy() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "function",
        "OnEvent",
        "local",
        "if",
        "then",
        "elseif",
        "else",
        "end",
        "for",
        "in",
        "do",
        "while",
        "repeat",
        "until",
        "return",
        "PressKey(",
        "PressMouseButton(",
        "ReleaseKey(",
        "PressAndReleaseKey(",
        "Sleep(",
        "MoveMouseRelative(",
        "IsMouseButtonPressed(",
        "math.random(",
        "require(",
        "os.execute(",
        "io.open(",
        "loadstring(",
        "OutputLogMessage(",
        "CancelDefaultEvent(",
        "EnablePrimaryMouseButtonEvents(",
        "MOUSE_BUTTON_PRESSED",
        "MOUSE_BUTTON_RELEASED",
        "PROFILE_ACTIVATED",
        "event",
        "arg",
        "==",
        "~=",
        "<",
        "and",
        "or",
        "not",
        "+",
        "-",
        "*",
        "//",
        "<<",
        "..",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        "\"",
        "'",
        "\\",
        ",",
        ";",
        "1",
        "2",
        "30",
        "200",
        "0x1E",
        "true",
        "false",
        "nil",
        "中文注释",
        "--",
        "--[[",
        "]]",
        "\n",
        "\r\n",
        " ",
        "\0",
    ])
}

fn lua_like_input_strategy() -> impl Strategy<Value = String> {
    (0u8..4u8, prop::collection::vec(fragment_strategy(), 0..45usize)).prop_map(|(mode, parts)| {
        let body: String = parts.concat();
        let combined = match mode {
            0 => body,
            1 => format!("function OnEvent(event, arg)\n{body}\nend"),
            2 => format!(
                "function OnEvent(event, arg)\n if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n{body}\n end\nend"
            ),
            _ => format!(
                "local X = 4\nfunction helper(a) {body} end\nfunction OnEvent(e, a)\n if e == \"MOUSE_BUTTON_PRESSED\" then helper(a) end\nend"
            ),
        };
        combined.chars().take(1024).collect::<String>()
    })
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 10_000,
        failure_persistence: None,
        source_file: Some(file!()),
        ..ProptestConfig::default()
    })]

    #[test]
    fn fuzz_10000_random_malformed_lua_never_panics_and_keeps_ir_invariants(src in lua_like_input_strategy()) {
        let adapter = source_ghub_lua::GhubLuaAdapter::new();
        let input = SourceInput {
            text: src,
            file_name: None,
            declared_source_app: None,
            declared_source_version: None,
        };
        let out = adapter.parse(&input, &ParseOptions::default());

        assert_eq!(out.adapter_id, source_ghub_lua::ADAPTER_ID);
        assert_eq!(out.adapter_version, source_ghub_lua::ADAPTER_VERSION);

        if out.has_global_errors() {
            prop_assert!(
                out.candidates.is_empty(),
                "global errors must produce no candidates"
            );
        }

        let mut keys: Vec<&str> = out.candidates.iter().map(|c| c.candidate_key.as_str()).collect();
        keys.sort_unstable();
        keys.dedup();
        prop_assert_eq!(
            keys.len(),
            out.candidates.len(),
            "candidate keys must be unique"
        );

        for c in &out.candidates {
            prop_assert!(
                c.candidate_key.starts_with("pressed:") || c.candidate_key.starts_with("released:")
            );
            if c.has_errors() {
                prop_assert_eq!(
                    &c.program,
                    &core_types::IrProgram::sequence(Vec::new())
                );
                prop_assert!(c.preview_steps.is_empty());
                prop_assert_eq!(c.estimated_leaf_actions, 0);
                prop_assert!(!c.xmbc_preview.exportable);
                prop_assert!(c.xmbc_preview.preview_text.is_none());
            } else {
                prop_assert!(
                    ProgramValidator::validate(&c.program).is_ok(),
                    "non-blocked candidate must pass ProgramValidator"
                );
            }
        }

    }
}
