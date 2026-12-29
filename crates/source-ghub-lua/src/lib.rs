//! 罗技 G HUB Lua 静态子集编译器（阶段 1 由 Agent B 实现静态部分求值器）。
//!
//! 阶段 0 已确认 `full_moon` 3.2.0 的 Lua 5.1 锁定方式并提供共享 AST 解析入口 [`parse_lua51_ast`]
//! 与区间转换工具 [`span_from_positions`]：
//! - `full_moon::parse()` 默认启用 Lua 5.2~5.4 / Luau 语法，**严禁**直接使用；
//! - 必须使用 `full_moon::parse_fallible(source, full_moon::LuaVersion::lua51()).into_result()`
//!   （本 crate 已在 `Cargo.toml` 关闭全部 `lua52+`/`luau` feature，并在运行时显式指定 `LuaVersion::lua51()`）。
//!
//! Agent B 在阶段 1 需实现 `core_types::MacroSourceAdapter`（`ID = "ghub.lua.static"`，`VERSION = "1.0.0"`）。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use core_types::SourceSpan;
use full_moon::tokenizer::Position;

mod ast_walk;
mod compiler;
mod value;

pub use compiler::GhubLuaAdapter;

pub const ADAPTER_ID: &str = "ghub.lua.static";
pub const ADAPTER_VERSION: &str = "1.0.0";
pub const DISPLAY_NAME: &str = "罗技 G HUB Lua（静态子集）";

/// 以纯 Lua 5.1 语法解析 AST（不执行任何 Lua 代码）。
/// 所有语法/词法错误原样返回（含非 5.1 运算符 `//`、`>>`、`goto`、`+=` 等）。
pub fn parse_lua51_ast(source: &str) -> Result<full_moon::ast::Ast, Vec<full_moon::Error>> {
    full_moon::parse_fallible(source, full_moon::LuaVersion::lua51()).into_result()
}

/// 将 `full_moon` 的 `Position`（其 `.bytes()` 为 0-based UTF-8 字节偏移）转换为统一 1-based 行列 `SourceSpan`。
pub fn span_from_positions(source: &str, start: Position, end: Position) -> SourceSpan {
    core_types::compute_span(source, start.bytes(), end.bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use full_moon::node::Node;

    #[test]
    fn lua51_parses_hex_and_on_event() {
        let src = "local A = 0x1E\nfunction OnEvent(event, arg)\n  if arg == 4 then PressKey(30) end\nend\n";
        let ast = parse_lua51_ast(src).expect("valid lua 5.1");
        assert!(ast.nodes().stmts().count() >= 1);
    }

    #[test]
    fn lua52_plus_and_luau_syntax_rejected() {
        let non_51 = [
            "local x = 7 // 2",
            "local x = 1 << 3",
            "goto label",
            "local x = a & b",
        ];
        for src in non_51 {
            assert!(
                parse_lua51_ast(src).is_err(),
                "expected Lua 5.1 rejection for: {src}"
            );
        }
        // 即使未启用的词法把 `continue` 当标识符，`x += 1` 在 5.1 语法中也必为语法错误
        assert!(parse_lua51_ast("x += 1").is_err());
    }

    #[test]
    fn positions_convert_to_accurate_utf8_span() {
        let src = "-- 注释中文\nPressKey(\"a\")\n";
        let ast = parse_lua51_ast(src).expect("parse ok");
        let stmt = ast.nodes().stmts().next().expect("one stmt");
        let (s, e) = stmt.range().expect("stmt range");
        let span = span_from_positions(src, s, e);
        assert_eq!(span.start_line, 2);
        assert_eq!(span.start_column, 1);
        assert_eq!(&src[span.start_byte..span.end_byte], "PressKey(\"a\")");
    }
}
