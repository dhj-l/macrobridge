//! XMBC SimKeys 适配器与导出器（阶段 1 由 Agent A 实现解析与导出）。
//!
//! 阶段 0 冻结常量：`ADAPTER_ID = "xmbc.simkeys"`、`ADAPTER_VERSION = "1.0.0"`。
//! Agent A 在阶段 1 需实现 `core_types::MacroSourceAdapter` 并提供
//! `pub fn export_xmbc(ir: &core_types::IrProgram) -> core_types::ExportResult`（PRD 8.4）。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub const ADAPTER_ID: &str = "xmbc.simkeys";
pub const ADAPTER_VERSION: &str = "1.0.0";
pub const DISPLAY_NAME: &str = "XMBC SimKeys";

/// 单源输入 UTF-16 码元大小预检（PRD 8.1 上限 2 MiB 码元，超限返回 `INPUT_TOO_LARGE`）。
pub fn check_input_size(text: &str) -> Result<(), core_types::Diagnostic> {
    core_types::encoding::check_source_text_size(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_size_guard_works() {
        assert!(check_input_size("{CTRL}C{CTRL}V").is_ok());
        let too_big = "a".repeat(core_types::MAX_SOURCE_UTF16_UNITS + 1);
        assert_eq!(
            check_input_size(&too_big).unwrap_err().code,
            "INPUT_TOO_LARGE"
        );
    }
}
