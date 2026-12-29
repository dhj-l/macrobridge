//! `InputAction`、`InputSink`、`Clock` 等跨引擎/平台层契约（PRD 14.1 / 11.3 / 9.8）。

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ir::{CoordSpace, KeyRef, MacroMouseButton};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum KeyboardMode {
    #[default]
    #[serde(rename = "virtualKey")]
    VirtualKey,
    #[serde(rename = "scanCode")]
    ScanCode,
}

/// 引擎发往 `InputSink` 的原子输入动作（PRD 7.2：`key_tap`/`mouse_click` 由引擎展开为可中断子步骤；
/// 滚轮 `clicks` 单位是滚轮格数，后端乘 `WHEEL_DELTA=120`；`type_text` 按 Unicode 字符拆为 `TypeChar`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputAction {
    KeyDown { key: KeyRef },
    KeyUp { key: KeyRef },
    MouseDown { button: MacroMouseButton },
    MouseUp { button: MacroMouseButton },
    MouseMoveRelative { dx: i32, dy: i32 },
    MouseMoveAbsolute { x: f64, y: f64, space: CoordSpace },
    MouseWheelVertical { clicks: i32 },
    MouseWheelHorizontal { clicks: i32 },
    TypeChar { ch: char },
}

impl InputAction {
    /// 按 PRD 10.5 的令牌桶计费单位：每个 `InputAction` 计 1 个输入事件令牌（文本已按字符拆分）。
    pub fn rate_limit_tokens(&self) -> u32 {
        1
    }

    pub fn label_zh(&self) -> String {
        match self {
            Self::KeyDown { key } => format!("键盘按下 {}", display_key(key)),
            Self::KeyUp { key } => format!("键盘松开 {}", display_key(key)),
            Self::MouseDown { button } => format!("{}按下", button.label_zh()),
            Self::MouseUp { button } => format!("{}松开", button.label_zh()),
            Self::MouseMoveRelative { dx, dy } => format!("鼠标相对移动 ({dx}, {dy})"),
            Self::MouseMoveAbsolute { x, y, space } => match space {
                CoordSpace::GHubNormalized65535 => {
                    format!("鼠标绝对移动（G HUB 归一化）({x}, {y})")
                }
                CoordSpace::VirtualDesktopPixels => {
                    format!("鼠标绝对移动（虚拟桌面像素）({x}, {y})")
                }
            },
            Self::MouseWheelVertical { clicks } => {
                if *clicks > 0 {
                    format!("垂直滚轮向上 {clicks} 格")
                } else {
                    format!("垂直滚轮向下 {} 格", clicks.unsigned_abs())
                }
            }
            Self::MouseWheelHorizontal { clicks } => {
                if *clicks > 0 {
                    format!("水平滚轮向右 {clicks} 格")
                } else {
                    format!("水平滚轮向左 {} 格", clicks.unsigned_abs())
                }
            }
            Self::TypeChar { ch } => format!("输入 Unicode 字符 U+{:04X}", *ch as u32),
        }
    }
}

pub fn display_key(key: &KeyRef) -> String {
    match key {
        KeyRef::Named { name } => name.clone(),
        KeyRef::VirtualKey { code } => format!("VK({code})"),
        KeyRef::ScanCode { code, extended } => {
            if *extended {
                format!("SC(E0,{code})")
            } else {
                format!("SC({code})")
            }
        }
    }
}

/// 发送元数据。键盘发送优先级（冻结契约 ADR 0003）：
/// - 显式 `KeyRef::ScanCode`：**永远**按扫描码发送（`KEYEVENTF_SCANCODE` + `wScan = code` + `extended`
///   决定是否加 `KEYEVENTF_EXTENDEDKEY`），**不受 `keyboard_mode` 为 `VirtualKey` 覆盖**。
/// - `KeyRef::Named` / `KeyRef::VirtualKey`：按 `keyboard_mode` 发送：
///   `VirtualKey` 模式用 VK（扩展键带 `KEYEVENTF_EXTENDEDKEY`）；`ScanCode` 模式优先用 `scan_code`，
///   当 `scan_code == 0`（如 F13..F24、PAUSE、PRTSCN）时回退 VK 并记一次性 Warning。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendMeta {
    pub keyboard_mode: KeyboardMode,
}

impl Default for SendMeta {
    fn default() -> Self {
        Self {
            keyboard_mode: KeyboardMode::VirtualKey,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_error: Option<u32>,
}

impl BackendError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            expected_count: None,
            sent_count: None,
            os_error: None,
        }
    }

    pub fn send_partial(
        expected: u32,
        sent: u32,
        os_error: u32,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: crate::error_codes::INPUT_SEND_PARTIAL.to_string(),
            message: message.into(),
            expected_count: Some(expected),
            sent_count: Some(sent),
            os_error: Some(os_error),
        }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for BackendError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendCapabilities {
    pub relative_move: bool,
    pub absolute_move: bool,
    pub scan_code: bool,
    pub unicode_text: bool,
    pub horizontal_wheel: bool,
}

impl Default for BackendCapabilities {
    fn default() -> Self {
        Self {
            relative_move: true,
            absolute_move: true,
            scan_code: true,
            unicode_text: true,
            horizontal_wheel: true,
        }
    }
}

/// 模拟输入后端 Trait（PRD 14.1）。
///
/// 键盘优先级约束（实现者必须遵守，详见 `SendMeta`）：`KeyRef::ScanCode` 显式扫描码不受全局
/// `keyboard_mode` 影响，始终按 `KEYEVENTF_SCANCODE` 发送并尊重其 `extended` 标志。
pub trait InputSink: Send {
    fn send_batch(&mut self, actions: &[InputAction], meta: SendMeta) -> Result<(), BackendError>;

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }
}

/// 单调时钟抽象（微秒）。引擎内部所有调度必须只读 `Clock`，禁止直接读系统墙上时钟或 `thread::sleep`。
pub trait Clock: Send + Sync {
    fn now_micros(&self) -> u64;
}
