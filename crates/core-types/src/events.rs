//! Tauri 推送事件名常量与负载结构（PRD 16.3）。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::dto::{EngineStatusDto, LogEntryDto, RunningTaskDto};
use crate::engine_contract::ProfileSwitchSource;
use crate::ir::KeyRef;
use crate::keys::PhysicalMouseButton;

pub const EVENT_ENGINE_STATUS: &str = "engine://status";
pub const EVENT_PROFILE_CHANGED: &str = "engine://profile-changed";
pub const EVENT_TASKS_CHANGED: &str = "engine://tasks-changed";
pub const EVENT_LOGS: &str = "engine://logs";
pub const EVENT_SELF_TEST: &str = "engine://self-test";
/// `engine://key-flash`：鼠标按键位置指示器实时高亮事件（阶段 2 增补，负载复用 `SelfTestEvent`）。
pub const EVENT_KEY_FLASH: &str = "engine://key-flash";

/// `engine://status` 负载：状态快照整体（总开关/急停/钩子/权限/激活方案变化时推送）。
pub type EngineStatusEvent = EngineStatusDto;

/// `engine://profile-changed` 负载：PRD 16.3 `{ profileId, name, generation, source }`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfileChangedEvent {
    pub profile_id: String,
    pub name: String,
    pub generation: u64,
    pub source: ProfileSwitchSource,
}

/// `engine://tasks-changed` 负载：合并后以最多 10Hz 推送一次的聚合快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TasksChangedEvent {
    pub tasks: Vec<RunningTaskDto>,
    pub active_count: u32,
    pub max_concurrent_tasks: u32,
}

/// `engine://logs` 负载：最多每 200ms 或累计 50 条推送一批。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogsBatchEvent {
    pub entries: Vec<LogEntryDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SelfTestEventKind {
    #[serde(rename = "mouseDown")]
    MouseDown,
    #[serde(rename = "mouseUp")]
    MouseUp,
    #[serde(rename = "keyDown")]
    KeyDown,
    #[serde(rename = "keyUp")]
    KeyUp,
}

/// `engine://self-test` 负载：仅自检会话开启期间推送离散事件（绝不含鼠标移动）。
/// 同时复用为 `engine://key-flash` 负载（阶段 2 按键位置高亮，仅含非注入物理鼠标按下/松开）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SelfTestEvent {
    pub timestamp_micros: u64,
    pub kind: SelfTestEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<PhysicalMouseButton>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<KeyRef>,
    pub vk: Option<u16>,
    pub is_injected: bool,
    pub is_self_injected: bool,
    pub would_trigger: bool,
    pub summary: String,
}
