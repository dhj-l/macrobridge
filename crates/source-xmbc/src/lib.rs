//! XMBC SimKeys 适配器与导出器（阶段 1 Agent A 实现）。
//!
//! - `ADAPTER_ID = "xmbc.simkeys"`、`ADAPTER_VERSION = "1.0.0"`。
//! - `XmbcAdapter` 实现 `core_types::MacroSourceAdapter`（`detect` 轻量特征识别、`parse` 白名单解析）。
//! - `export_xmbc` 将 IR 导出为 XMBC SimKeys 文本（契约 7.1 / ADR 0003）。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

mod config_xml;
mod export;
mod parse;

pub use config_xml::{
    parse_xmbc_config_xml, XmbcConfigImportPlan, XmbcPlanBinding, XmbcPlanProfile,
    MAX_XMBC_CONFIG_BYTES,
};
pub use export::export_xmbc;
pub use parse::XmbcAdapter;

pub const ADAPTER_ID: &str = "xmbc.simkeys";
pub const ADAPTER_VERSION: &str = "1.0.0";
pub const DISPLAY_NAME: &str = "XMBC SimKeys";

/// 单源输入 UTF-16 码元大小预检（PRD 8.1 上限 2 MiB 码元，超限返回 `INPUT_TOO_LARGE`）。
pub fn check_input_size(text: &str) -> Result<(), core_types::Diagnostic> {
    core_types::encoding::check_source_text_size(text)
}

#[cfg(test)]
mod tests;
