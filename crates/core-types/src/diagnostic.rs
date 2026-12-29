//! 统一诊断结构、行列号与源码摘录工具（PRD 19.1）。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// 源码区间：`start_byte`/`end_byte` 为 0-based UTF-8 字节半开区间 `[start, end)`；
/// `start_line`/`end_line` 与 `start_column`/`end_column` 为 1-based 行号与字符列号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestedFixKind {
    /// 提取循环体并设为 `holdRepeat` 播放模式（PRD 9.6）。
    ExtractLoopBodyAsHoldRepeat,
    /// 忽略外设灯效/LCD 指令并继续编译（PRD 9.7）。
    IgnorePeripheralEffects,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedFix {
    pub kind: SuggestedFixKind,
    pub payload: serde_json::Value,
}

impl SuggestedFix {
    pub fn new(kind: SuggestedFixKind) -> Self {
        Self {
            kind,
            payload: serde_json::json!({}),
        }
    }

    pub fn with_payload(kind: SuggestedFixKind, payload: serde_json::Value) -> Self {
        Self { kind, payload }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<SourceSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_fix: Option<SuggestedFix>,
    /// IR 节点路径（形如 `0.2` 或 `root`），用于步骤编辑器定位与导出错误定位。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_path: Option<String>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Error, code, message)
    }

    pub fn warning(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, code, message)
    }

    pub fn info(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Info, code, message)
    }

    pub fn new(severity: Severity, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity,
            code: code.into(),
            message: message.into(),
            span: None,
            source_excerpt: None,
            suggestion: None,
            suggested_fix: None,
            node_path: None,
        }
    }

    pub fn with_span(mut self, span: SourceSpan) -> Self {
        self.span = Some(span);
        self
    }

    pub fn with_source(mut self, source: &str, start_byte: usize, end_byte: usize) -> Self {
        let span = compute_span(source, start_byte, end_byte);
        self.source_excerpt = Some(build_source_excerpt(source, &span));
        self.span = Some(span);
        self
    }

    pub fn with_excerpt_from_span(mut self, source: &str) -> Self {
        if let Some(span) = self.span {
            self.source_excerpt = Some(build_source_excerpt(source, &span));
        }
        self
    }

    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    pub fn with_fix(mut self, fix: SuggestedFix) -> Self {
        self.suggested_fix = Some(fix);
        self
    }

    pub fn with_node_path(mut self, path: impl Into<String>) -> Self {
        self.node_path = Some(path.into());
        self
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// 按 UTF-8 字符边界夹取 `[start_byte, end_byte)` 并计算 1-based 行列号。
pub fn compute_span(source: &str, start_byte: usize, end_byte: usize) -> SourceSpan {
    let len = source.len();
    let mut start = start_byte.min(len);
    let mut end = end_byte.min(len).max(start);
    while start > 0 && !source.is_char_boundary(start) {
        start -= 1;
    }
    while end > start && !source.is_char_boundary(end) {
        end -= 1;
    }
    if !source.is_char_boundary(end) {
        end = len;
    }

    let (start_line, start_column) = line_and_col(source, start);
    let (end_line, end_column) = line_and_col(source, end);
    SourceSpan {
        start_byte: start,
        end_byte: end,
        start_line,
        start_column,
        end_line,
        end_column,
    }
}

fn line_and_col(source: &str, byte_pos: usize) -> (u32, u32) {
    let mut line: u32 = 1;
    let mut col: u32 = 1;
    for ch in source[..byte_pos].chars() {
        if ch == '\n' {
            line = line.saturating_add(1);
            col = 1;
        } else {
            col = col.saturating_add(1);
        }
    }
    (line, col)
}

/// 生成最多 500 字符、上下文不超过前后各 3 行的源码摘录，截断处加 `…`。
pub fn build_source_excerpt(source: &str, span: &SourceSpan) -> String {
    const MAX_CHARS: usize = 500;
    let lines: Vec<&str> = source.split('\n').collect();
    if lines.is_empty() {
        return String::new();
    }
    let total_lines = lines.len() as u32;
    let first_line = span.start_line.saturating_sub(3).max(1).min(total_lines);
    let last_target = span.end_line.min(total_lines);
    // 目标跨度最多保留 3 行，避免单行 500 字符场景外超大区间全部展开
    let target_end = last_target.min(span.start_line.saturating_add(2));
    let last_line = (target_end.saturating_add(3)).min(total_lines);

    let from_idx = (first_line - 1) as usize;
    let to_idx_excl = last_line as usize;
    let mut text = lines[from_idx..to_idx_excl.min(lines.len())].join("\n");

    let need_prefix = from_idx > 0;
    let need_suffix = to_idx_excl < lines.len() || span.end_line > target_end;
    if need_prefix {
        text = format!("…\n{text}");
    }
    if need_suffix {
        text.push_str("\n…");
    }
    if text.chars().count() > MAX_CHARS {
        let mut truncated: String = text.chars().take(MAX_CHARS.saturating_sub(1)).collect();
        truncated.push('…');
        truncated
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_span_uses_utf8_bytes_and_char_columns() {
        let src = "第一行\n{CTRL}中文{FOO}\n末行";
        let start = src.find("{FOO}").unwrap();
        let end = start + "{FOO}".len();
        let span = compute_span(src, start, end);
        assert_eq!(span.start_byte, start);
        assert_eq!(span.end_byte, end);
        assert_eq!(span.start_line, 2);
        // "{CTRL}中文" = 6 + 2 = 8 个字符 -> "{" 在第 9 列
        assert_eq!(span.start_column, 9);
        assert_eq!(span.end_column, 14);
        let ex = build_source_excerpt(src, &span);
        assert!(ex.contains("{FOO}"));
        assert!(ex.contains("中文"));
    }

    #[test]
    fn long_source_excerpt_is_capped() {
        let line = "x".repeat(2000);
        let src = format!("{line}\n{line}\n{line}\n{line}\n{line}");
        let span = compute_span(&src, 0, 10);
        let ex = build_source_excerpt(&src, &span);
        assert!(ex.chars().count() <= 500);
        assert!(ex.ends_with('…'));
    }

    #[test]
    fn serde_skips_absent_optionals() {
        let d = Diagnostic::error("X", "msg");
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["severity"], "error");
        assert!(v.get("span").is_none());
        assert!(v.get("suggestedFix").is_none());
    }
}
