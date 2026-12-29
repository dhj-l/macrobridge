//! 自动化测试 Fixture 冻结格式（PRD 20.1）。
//!
//! 文件格式约定（顶层 JSON 数组）：
//! - `fixtures/xmbc/cases.json`：`Vec<XmbcFixtureCase>`（字段 `id`, `input`, `options?`, `expect`）。
//! - `fixtures/ghub-lua/cases.json`：`Vec<GhubLuaFixtureCase>`（字段 `id`, `lua`, `options?`, `expectCandidates`, `expectGlobalErrors`）。
//! - `fixtures/engine/scenarios.json`：`Vec<EngineScenario>`（字段 `id`, `description?`, `setup`, `steps`）。
//! - `fixtures/config/`：`v1-valid.json`（`AppConfig`）、`corrupt-truncated.json`（截断损坏原文）、`future-schema.json`（高版本 schemaVersion）。
//!
//! 所有结构使用 `deny_unknown_fields`：Fixture 字段拼写错误在反序列化时立即失败，绝不静默忽略。
//! 修改 Fixture 预期必须在变更说明中写明理由，禁止为了掩盖 bug 篡改断言。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::adapter::{ParseOptions, TriggerEventKind};
use crate::config::{AppSettings, PlaybackMode, Profile};
use crate::input::InputAction;
use crate::ir::{IrProgram, MacroMouseButton};
use crate::keys::PhysicalMouseButton;

fn default_true() -> bool {
    true
}

// ==================== XMBC Fixture ====================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct XmbcFixtureCase {
    pub id: String,
    pub input: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<ParseOptions>,
    pub expect: XmbcExpect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct XmbcExpect {
    pub ok: bool,
    /// 期望的 IR：可为完整 `IrProgram` JSON（含 `irVersion`/`root`），也可为 `root` 节点 JSON。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ir_snapshot: Option<serde_json::Value>,
    /// 阻塞错误码（至少一条 Error 诊断的 `code` 等于它）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// Warning 断言：每项匹配某条 Warning 的 `code` 精确值或 `message` 子串。
    #[serde(default)]
    pub warnings_contain: Vec<String>,
    /// 额外要求出现的 Error code 列表。
    #[serde(default)]
    pub error_codes_contain: Vec<String>,
    /// 若 `export_xmbc` 可导出，可选断言其精确输出文本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_text: Option<String>,
    /// 可选断言 `export_xmbc` 的 `ok` 值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_ok: Option<bool>,
}

// ==================== G HUB Lua Fixture ====================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GhubLuaFixtureCase {
    pub id: String,
    pub lua: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<ParseOptions>,
    /// 候选精确集合匹配：实际候选数量与 `candidateKey` 集合必须与此完全一致。
    #[serde(default)]
    pub expect_candidates: Vec<ExpectedLuaCandidate>,
    /// 全局 `ParseOutcome.diagnostics` 中必须出现的 Error code 列表（顺序不限）。
    #[serde(default)]
    pub expect_global_errors: Vec<String>,
    #[serde(default)]
    pub expect_skipped_branches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedLuaCandidate {
    pub candidate_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_mouse_button: Option<PhysicalMouseButton>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_event: Option<TriggerEventKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_mode: Option<PlaybackMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggest_block_original: Option<bool>,
    /// 期望 IR（完整 `IrProgram` 或 `root` 节点 JSON）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_ir_snapshot: Option<serde_json::Value>,
    /// IR 树中必须包含的节点 `type` 标签（例如 `["repeat_times"]` 验证紧凑循环）。
    #[serde(default)]
    pub ir_node_types_contain: Vec<String>,
    /// 候选 `diagnostics` 中必须出现的诊断 code（不区分级别或要求匹配对应 code）。
    #[serde(default)]
    pub diagnostic_codes_contain: Vec<String>,
    #[serde(default)]
    pub warnings_contain: Vec<String>,
    /// 分支含阻塞 Error 时断言其 Error code（候选标为 blocked 但不生成有效宏）。
    #[serde(default)]
    pub expect_error_codes: Vec<String>,
    #[serde(default)]
    pub downgrade_notes_contain: Vec<String>,
    /// 候选 `diagnostics` 中要求出现的 `suggestedFix.kind` 列表。
    #[serde(default)]
    pub suggested_fix_kinds_contain: Vec<crate::diagnostic::SuggestedFixKind>,
}

// ==================== Engine 场景 Fixture ====================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioMacro {
    pub id: String,
    pub ir: IrProgram,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineScenarioSetup {
    pub profiles: Vec<Profile>,
    pub active_profile_id: String,
    pub macros: Vec<ScenarioMacro>,
    #[serde(default = "default_true")]
    pub master_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<AppSettings>,
    #[serde(default)]
    pub rng_seed: u64,
    #[serde(default)]
    pub start_time_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ScenarioHookKind {
    #[serde(rename = "mouseDown")]
    MouseDown,
    #[serde(rename = "mouseUp")]
    MouseUp,
    #[serde(rename = "keyDown")]
    KeyDown,
    #[serde(rename = "keyUp")]
    KeyUp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioHookEvent {
    pub kind: ScenarioHookKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_button: Option<PhysicalMouseButton>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vk: Option<u16>,
    #[serde(default)]
    pub is_injected: bool,
    #[serde(default)]
    pub is_self_injected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type")]
pub enum ScenarioControlCommand {
    #[serde(rename = "switchProfile")]
    SwitchProfile {
        #[serde(rename = "profileId")]
        profile_id: String,
    },
    #[serde(rename = "setMasterEnabled")]
    SetMasterEnabled { enabled: bool },
    #[serde(rename = "emergencyStop")]
    EmergencyStop,
    #[serde(rename = "stopTask")]
    StopTask {
        #[serde(rename = "taskId")]
        task_id: String,
    },
    #[serde(rename = "reloadRouting")]
    ReloadRouting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op")]
pub enum EngineScenarioStep {
    #[serde(rename = "hook")]
    Hook { event: ScenarioHookEvent },
    #[serde(rename = "control")]
    Control {
        #[serde(rename = "command")]
        command: ScenarioControlCommand,
    },
    #[serde(rename = "advanceMs")]
    AdvanceMs { ms: u64 },
    #[serde(rename = "runUntilIdle")]
    RunUntilIdle {
        #[serde(rename = "maxVirtualMs")]
        max_virtual_ms: u64,
    },
    /// 热更新宏库中的宏定义并触发路由重载（验证“旧任务跑旧 Arc 快照、新任务跑新快照”）。
    #[serde(rename = "updateMacro")]
    UpdateMacro { id: String, ir: IrProgram },
    #[serde(rename = "assert")]
    Assert { expect: EngineStepAssert },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineStepAssert {
    /// 自上一次 `assert`（或场景开始）以来 `MockInputSink` 收到的全部动作（顺序精确匹配，断言后清零缓冲）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_since_last_assert: Option<Vec<InputAction>>,
    /// 当前引擎账本持有的键盘键（规范化后比较集合）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_keys: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_mouse_buttons: Option<Vec<MacroMouseButton>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_task_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emergency_stopped: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_barrier_mouse: Option<Vec<PhysicalMouseButton>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineScenario {
    pub id: String,
    #[serde(default)]
    pub description: String,
    pub setup: EngineScenarioSetup,
    pub steps: Vec<EngineScenarioStep>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_scenario_json_roundtrip() {
        let raw = serde_json::json!([
            {
                "id": "engine-onpress-basic",
                "description": "单击执行",
                "setup": {
                    "profiles": [
                        {
                            "id": "p1",
                            "name": "默认方案",
                            "notes": "",
                            "order": 0,
                            "bindings": [
                                {
                                    "id": "b1",
                                    "trigger": { "type": "mouse_button", "button": "X1" },
                                    "mode": "onPress",
                                    "blockOriginal": true,
                                    "retriggerPolicy": "ignoreIfRunning",
                                    "repeatIntervalMs": 10,
                                    "intervalIncludesBodyDelay": true,
                                    "macroId": "m1",
                                    "onPressMacroId": null,
                                    "onReleaseMacroId": null
                                }
                            ],
                            "createdAt": "2026-12-29T00:00:00Z",
                            "updatedAt": "2026-12-29T00:00:00Z"
                        }
                    ],
                    "activeProfileId": "p1",
                    "macros": [
                        {
                            "id": "m1",
                            "ir": { "irVersion": 1, "root": { "type": "sequence", "steps": [ { "type": "delay_ms", "ms": 20 } ] } }
                        }
                    ],
                    "masterEnabled": true,
                    "rngSeed": 42,
                    "startTimeMs": 0
                },
                "steps": [
                    { "op": "hook", "event": { "kind": "mouseDown", "mouseButton": "X1" } },
                    { "op": "advanceMs", "ms": 25 },
                    { "op": "assert", "expect": { "activeTaskCount": 0, "heldKeys": [] } }
                ]
            }
        ]);
        let parsed: Vec<EngineScenario> = serde_json::from_value(raw).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].setup.macros.len(), 1);
    }

    #[test]
    fn typo_fixture_field_fails_fast() {
        let bad = serde_json::json!({
            "id": "x1",
            "input": "{CTRL}C",
            "expect": { "ok": true, "warningContain": [] }
        });
        assert!(serde_json::from_value::<XmbcFixtureCase>(bad).is_err());
    }
}
