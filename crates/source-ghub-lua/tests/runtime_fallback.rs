use core_types::{ExecutionMode, MacroSourceAdapter, ParseOptions, SourceInput};
use source_ghub_lua::GhubLuaAdapter;

const G102_SOURCE: &str = include_str!("../../../fixtures/ghub-lua/runtime/G102_Standard_113.lua");

fn parse_named(text: &str, file_name: Option<&str>) -> core_types::ParseOutcome {
    let adapter = GhubLuaAdapter::new();
    adapter.parse(
        &SourceInput {
            text: text.to_string(),
            file_name: file_name.map(str::to_string),
            declared_source_app: None,
            declared_source_version: None,
        },
        &ParseOptions::default(),
    )
}

#[test]
fn g102_real_script_returns_runtime_candidate_without_blocking_errors() {
    let out = parse_named(G102_SOURCE, Some("G102_Standard_113.lua"));
    assert!(
        !out.has_global_errors(),
        "diagnostics={:?}",
        out.diagnostics
    );
    assert_eq!(out.candidates.len(), 1);
    let cand = &out.candidates[0];
    assert!(!cand.has_errors(), "diagnostics={:?}", cand.diagnostics);
    assert_eq!(cand.execution_mode, ExecutionMode::LuaRuntime);
    assert_eq!(cand.candidate_key, "runtime:main");
    assert_eq!(cand.suggested_name, "G102_Standard_113");
    assert_eq!(cand.program, core_types::IrProgram::sequence(vec![]));
    assert!(cand.preview_steps.is_empty());
    assert_eq!(cand.estimated_leaf_actions, 0);
    assert!(!cand.xmbc_preview.exportable);
    assert!(cand.xmbc_preview.preview_text.is_none());
    assert!(cand
        .diagnostics
        .iter()
        .any(|d| d.code == "LUA_RUNTIME_MODE" && d.severity == core_types::Severity::Warning));
    assert!(out.diagnostics.iter().any(|d| d.code == "LUA_RUNTIME_MODE"));
}

#[test]
fn runtime_candidate_name_derives_from_comment_when_no_file_name() {
    let out = parse_named(G102_SOURCE, None);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    let cand = &out.candidates[0];
    assert_eq!(cand.execution_mode, ExecutionMode::LuaRuntime);
    assert_eq!(cand.suggested_name, "罗技 G102");
}

#[test]
fn static_compilable_script_still_uses_static_path() {
    let src = "function OnEvent(event, arg)\n  if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then PressKey(\"a\") end\nend";
    let out = parse_named(src, Some("simple.lua"));
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(out.candidates.len(), 1);
    assert_eq!(out.candidates[0].execution_mode, ExecutionMode::StaticIr);
    assert_eq!(out.candidates[0].candidate_key, "pressed:4");
}

#[test]
fn syntax_error_no_onevent_and_oversize_are_still_rejected() {
    let syntax = parse_named("function OnEvent(e, a) local t = { if end end", None);
    assert!(syntax.has_global_errors());
    assert!(syntax.candidates.is_empty());

    let no_onevent = parse_named("local t = {1, 2}\nPressKey(\"a\")", None);
    assert!(no_onevent.has_global_errors());
    assert!(no_onevent
        .diagnostics
        .iter()
        .any(|d| d.code == "LUA_NO_ON_EVENT"));
    assert!(no_onevent.candidates.is_empty());

    let oversize = format!(
        "local t = {{}}\nfunction OnEvent(e, a) PressKey(\"a\") end\n-- {}",
        "x".repeat(2 * 1024 * 1024 + 32)
    );
    let over = parse_named(&oversize, None);
    assert!(over.has_global_errors());
    assert!(over.candidates.is_empty());
}

#[test]
fn simple_table_only_snippet_keeps_old_static_rejection() {
    // 旧静态子集测试片段（无动作调用）不得被降级为运行时候选
    let out = parse_named("local t = {}\nfunction OnEvent(e, a) end", None);
    assert!(out.has_global_errors());
    assert!(out.candidates.is_empty());
    assert!(out
        .diagnostics
        .iter()
        .any(|d| d.code == "LUA_UNSUPPORTED_TABLE"));
}

#[test]
fn unsupported_api_mention_produces_warning_hint_only() {
    let src = r#"
local t = {1, 2}
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" and arg == 4 then
    PressKey("a")
    PlayMacro("x")
  end
end
"#;
    let out = parse_named(src, None);
    assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
    assert_eq!(out.candidates.len(), 1);
    let cand = &out.candidates[0];
    assert_eq!(cand.execution_mode, ExecutionMode::LuaRuntime);
    assert!(!cand.has_errors());
    assert!(cand
        .diagnostics
        .iter()
        .any(|d| d.code == "LUA_RUNTIME_UNSUPPORTED_API_HINT" && d.message.contains("PlayMacro")));
}
