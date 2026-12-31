//! Tauri IPC 对外 DTO（PRD 16.1–16.3）。
//!
//! 所有结构统一 `#[serde(rename_all = "camelCase")]`，前端 `src/types/api.ts` 由
//! `core-types/examples/export_schema.rs` 导出的 JSON Schema 机器生成，禁止手工漂移。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::adapter::{
    ExportResult, MacroSourceKind, ParseOptions, ParseOutcome, SourceInput, TriggerHint,
};
use crate::config::{
    AppSettings, Binding, MacroDefaults, MacroDefinition, OriginMetadata, PlaybackMode, Profile,
    TriggerSpec,
};
use crate::diagnostic::{Diagnostic, Severity};
use crate::engine_contract::{
    EngineRunState, EngineRuntimeStats, HookStatus, LogLevel, TaskRunState,
};
use crate::input::InputAction;
use crate::ir::IrProgram;
use crate::validator::count_ir_nodes;
use crate::{BUNDLE_FORMAT, BUNDLE_VERSION};

/// Dry Run 单次最多返回的轨迹动作条数（防止展开百万步宏卡死 WebView）。
pub const MAX_DRY_RUN_TRACE_ITEMS: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl ApiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn from_diagnostics(diags: Vec<Diagnostic>) -> Self {
        let primary = diags
            .iter()
            .find(|d| d.severity == Severity::Error)
            .or_else(|| diags.first());
        let (code, message) = match primary {
            Some(d) => (d.code.clone(), d.message.clone()),
            None => (
                crate::error_codes::CONFIG_SCHEMA_INVALID.to_string(),
                "未知校验失败".to_string(),
            ),
        };
        let mut err = Self::new(code, message);
        if let Ok(v) = serde_json::to_value(&diags) {
            err = err.with_details(serde_json::json!({ "diagnostics": v }));
        }
        err
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<Diagnostic> for ApiError {
    fn from(d: Diagnostic) -> Self {
        Self::from_diagnostics(vec![d])
    }
}

impl From<Vec<Diagnostic>> for ApiError {
    fn from(diags: Vec<Diagnostic>) -> Self {
        Self::from_diagnostics(diags)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdapterInfo {
    pub id: String,
    pub display_name: String,
    pub adapter_version: String,
    pub file_extensions: Vec<String>,
}

pub type SourceInputDto = SourceInput;
pub type ParseOptionsDto = ParseOptions;
pub type ParseOutcomeDto = ParseOutcome;
pub type AppSettingsDto = AppSettings;
pub type BindingDto = Binding;
pub type ProfileDto = Profile;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DetectionDto {
    pub adapter_id: String,
    pub display_name: String,
    pub confidence: u8,
    pub evidence: Vec<String>,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MacroSummaryDto {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub revision: u64,
    pub ir_version: u32,
    pub source_kind: MacroSourceKind,
    pub adapter_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_hint: Option<TriggerHint>,
    pub node_count: u32,
    pub reference_count: u32,
    #[serde(default)]
    pub execution_mode: crate::config::ExecutionMode,
}

impl MacroSummaryDto {
    pub fn from_macro(m: &MacroDefinition, reference_count: u32) -> Self {
        Self {
            id: m.id.clone(),
            name: m.name.clone(),
            notes: m.notes.clone(),
            revision: m.revision,
            ir_version: m.ir_version,
            source_kind: m.origin.source_kind,
            adapter_id: m.origin.adapter_id.clone(),
            trigger_hint: m.trigger_hint.clone(),
            node_count: count_ir_nodes(&m.program),
            reference_count,
            execution_mode: m.execution_mode,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MacroDetailDto {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub revision: u64,
    pub ir_version: u32,
    pub origin: OriginMetadata,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_hint: Option<TriggerHint>,
    pub defaults: MacroDefaults,
    pub program: IrProgram,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
    pub reference_count: u32,
    pub referencing_profile_names: Vec<String>,
    pub node_count: u32,
    #[serde(default)]
    pub execution_mode: crate::config::ExecutionMode,
    /// 按键录制元数据（阶段 3 新增，仅录制宏携带）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<RecordingSummaryDto>,
}

impl MacroDetailDto {
    pub fn from_macro(m: &MacroDefinition, profiles: &[Profile]) -> Self {
        let refs = {
            let fake_cfg = crate::AppConfig {
                schema_version: crate::CONFIG_SCHEMA_VERSION,
                active_profile_id: String::new(),
                master_enabled: false,
                macros: BTreeMap::new(),
                profiles: profiles.to_vec(),
                settings: AppSettings::default(),
            };
            fake_cfg.macro_references(&m.id)
        };
        let mut names: BTreeSet<String> = BTreeSet::new();
        for r in &refs {
            names.insert(r.profile_name.clone());
        }
        Self {
            id: m.id.clone(),
            name: m.name.clone(),
            notes: m.notes.clone(),
            revision: m.revision,
            ir_version: m.ir_version,
            origin: m.origin.clone(),
            trigger_hint: m.trigger_hint.clone(),
            defaults: m.defaults.clone(),
            program: m.program.clone(),
            source_text: m.source_text.clone(),
            reference_count: refs.len() as u32,
            referencing_profile_names: names.into_iter().collect(),
            node_count: count_ir_nodes(&m.program),
            execution_mode: m.execution_mode,
            recording: m.recording.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveCandidateItem {
    pub candidate_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// PRD 16.2 单条候选事务性导入（与 `-> MacroDetailDto` 签名对应）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveCandidateRequest {
    pub input: SourceInputDto,
    pub adapter_id: String,
    pub options: ParseOptionsDto,
    pub item: SaveCandidateItem,
}

/// PRD 16.2 注释所述“批量勾选候选一次传多条事务性导入”的补充请求（见 ADR 0002），返回 `Vec<MacroDetailDto>`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveCandidatesRequest {
    pub input: SourceInputDto,
    pub adapter_id: String,
    pub options: ParseOptionsDto,
    pub items: Vec<SaveCandidateItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesStateDto {
    pub profiles: Vec<ProfileDto>,
    pub active_profile_id: String,
    /// 引擎运行时 `master_enabled`（与 `get_engine_status` 的 `masterEnabled` 完全一致），
    /// **不是**持久化的 `AppConfig.masterEnabled`（持久化偏好默认 true，而启动后运行时默认 false）。
    pub master_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TestSessionStatus {
    #[serde(rename = "countingDown")]
    CountingDown,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "completed")]
    Completed,
    #[serde(rename = "cancelled")]
    Cancelled,
    #[serde(rename = "failed")]
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestSessionDto {
    pub session_id: String,
    pub macro_id: String,
    pub countdown_ms: u32,
    pub status: TestSessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatusDto {
    pub master_enabled: bool,
    pub emergency_stopped: bool,
    pub effective_enabled: bool,
    pub run_state: EngineRunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
    pub active_profile_id: String,
    pub active_profile_name: String,
    pub profile_generation: u64,
    pub hook_status: HookStatus,
    pub is_admin: bool,
    /// 当前进程是否真正持有 Windows `UIAccess` 特权（`TokenUIAccess` 非 0；阶段 2 追加字段，默认 false）。
    #[serde(default)]
    pub ui_access: bool,
    pub active_task_count: u32,
    pub max_concurrent_tasks: u32,
    pub today_trigger_count: u64,
    pub rate_limited_count: u64,
    pub self_injected_filtered_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_test_session: Option<TestSessionDto>,
    /// 当前是否处于手动切换后的自动切换锁定状态（阶段 1 新增可选字段，默认 false）。
    #[serde(default)]
    pub auto_switch_locked: bool,
    /// 阶段 4：当前生效的按住临时层 id/名称（可选，无层生效时省略）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_layer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_layer_name: Option<String>,
}

/// 按应用自动切换状态（阶段 1 V1.1-2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutoSwitchStatusDto {
    pub enabled: bool,
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_remaining_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_foreground_process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_auto_switch_at: Option<String>,
}

impl EngineStatusDto {
    pub fn from_runtime(
        stats: &EngineRuntimeStats,
        hook_status: HookStatus,
        is_admin: bool,
        active_test_session: Option<TestSessionDto>,
    ) -> Self {
        Self {
            master_enabled: stats.master_enabled,
            emergency_stopped: stats.emergency_stopped,
            effective_enabled: stats.master_enabled
                && !stats.emergency_stopped
                && stats.run_state == EngineRunState::Running,
            run_state: stats.run_state,
            status_message: stats.status_message.clone(),
            active_profile_id: stats.active_profile_id.clone(),
            active_profile_name: stats.active_profile_name.clone(),
            profile_generation: stats.profile_generation,
            hook_status,
            is_admin,
            ui_access: false,
            active_task_count: stats.active_task_count,
            max_concurrent_tasks: stats.max_concurrent_tasks,
            today_trigger_count: stats.today_trigger_count,
            rate_limited_count: stats.rate_limited_count,
            self_injected_filtered_count: stats.self_injected_filtered_count,
            active_test_session,
            auto_switch_locked: false,
            active_layer_id: stats.active_layer_id.clone(),
            active_layer_name: stats.active_layer_name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunningTaskDto {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macro_id: Option<String>,
    pub macro_name: String,
    pub profile_id: String,
    pub profile_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<TriggerSpec>,
    pub mode: PlaybackMode,
    pub elapsed_ms: u64,
    pub round_count: u64,
    pub step_count: u64,
    pub state: TaskRunState,
    pub is_live_test: bool,
    /// 阶段 4：层内任务所属临时层 id（基础层任务省略）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DryRunActionDto {
    pub sequence: u32,
    /// 展示用时间轴毫秒：skipDelays=true 时为压缩等待后的时间；否则等于 virtual_time_ms。
    pub time_ms: u64,
    /// 包含原始 Delay 的虚拟时间轴毫秒。
    pub virtual_time_ms: u64,
    pub summary: String,
    pub action: InputAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DryRunTraceDto {
    pub macro_id: String,
    pub skip_delays: bool,
    pub completed: bool,
    pub truncated: bool,
    pub virtual_duration_ms: u64,
    pub display_duration_ms: u64,
    pub elapsed_wall_micros: u64,
    pub action_count: u64,
    pub actions: Vec<DryRunActionDto>,
    pub notes: Vec<String>,
}

/// XMBC 完整配置文件预览中的单个按钮绑定（阶段 2 V1.1-1）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct XmbcPreviewBindingDto {
    /// 全局唯一键（`{profileKey}:{buttonTag}`），提交时作为 selections 项。
    pub key: String,
    pub button: String,
    pub action_code: i32,
    pub desc: String,
    pub keys_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<crate::keys::PhysicalMouseButton>,
    pub playback_mode: PlaybackMode,
    pub block_original: bool,
    pub macro_name: String,
    pub importable: bool,
    /// XMBC 中该按钮 `active="false"`（已禁用）：仍解析展示，但默认不勾选，用户可手动勾选导入。
    #[serde(default)]
    pub disabled_in_xmbc: bool,
    /// 预览弹窗的默认勾选状态：`importable && !disabled_in_xmbc`。
    #[serde(default)]
    pub default_selected: bool,
    pub diagnostics: Vec<Diagnostic>,
}

/// XMBC 完整配置文件预览中的方案（按 <Default>/<Application> × 层拆分）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct XmbcPreviewProfileDto {
    pub key: String,
    pub name: String,
    pub source_layer: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_application: Option<String>,
    pub process_rule: Vec<String>,
    pub bindings: Vec<XmbcPreviewBindingDto>,
    pub macro_count: u32,
    pub importable: bool,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct XmbcPreviewSummaryDto {
    pub profiles: u32,
    pub bindings: u32,
    pub macros: u32,
    pub blocked: u32,
    pub unsupported: u32,
}

/// 兼容报告中不支持的条目（Tilt/Wheel 按钮、原生动作码、mts 鼠标增强元素等）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct XmbcUnsupportedEntryDto {
    pub profile_name: String,
    pub source_layer: u32,
    pub button: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_code: Option<i32>,
    pub desc: String,
    pub keys_source: String,
    /// `tiltWheel` / `nativeAction` / `mts`
    pub category: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct XmbcConfigPreviewDto {
    pub preview_token: String,
    pub source_path: String,
    pub file_name: String,
    pub xmbc_version: String,
    pub profiles: Vec<XmbcPreviewProfileDto>,
    pub summary: XmbcPreviewSummaryDto,
    pub unsupported: Vec<XmbcUnsupportedEntryDto>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct XmbcConfigCommitResultDto {
    pub imported_profile_ids: Vec<String>,
    pub imported_macro_ids: Vec<String>,
    pub skipped_bindings: Vec<String>,
    pub imported_binding_count: u32,
}

/// 按键录制器选项（阶段 3 V1.1-4，全部可选，缺省使用默认值）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordingOptionsDto {
    /// 相邻相同点击合并阈值（毫秒，默认 30，范围 0..=200）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_gap_ms: Option<u32>,
    /// 最大录制时长（毫秒，默认 600000，范围 1000..=3600000）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duration_ms: Option<u32>,
    /// 最大动作数（默认 5000，范围 1..=20000）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_actions: Option<u32>,
    /// 额外始终忽略的按键名（如 `Tab`、`Esc`；系统组合热键 Alt+Tab/Alt+F4/Win 等内置忽略）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_keys: Option<Vec<String>>,
}

/// 录制器阶段（阶段 3 验收修复：开始前 3 秒倒计时可取消，倒计时期间不录制任何事件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RecordingPhaseDto {
    Idle,
    CountingDown,
    Recording,
    Stopped,
}

/// 录制器实时状态（`get_recording_state`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStateDto {
    /// 当前阶段（idle / countingDown / recording / stopped）。
    pub phase: RecordingPhaseDto,
    /// 兼容字段：等价于 `phase == "recording"`。
    pub recording: bool,
    /// 倒计时剩余毫秒数（仅 countingDown 阶段非 0）。
    pub countdown_remaining_ms: u32,
    /// 全局停止录制热键展示文本（默认 `Ctrl+Alt+Shift+F11`）。
    pub stop_hotkey: String,
    pub has_recording: bool,
    pub elapsed_ms: u64,
    pub action_count: u32,
    pub ignored_count: u32,
    pub ignored_breakdown: std::collections::BTreeMap<String, u32>,
    pub ignored_keys: Vec<crate::KeyRef>,
    pub ignored_mouse_buttons: Vec<crate::MacroMouseButton>,
    pub warnings: Vec<String>,
    pub truncated: bool,
    pub merge_gap_ms: u32,
    pub max_duration_ms: u32,
    pub max_actions: u32,
}

/// 录制摘要（`stop_recording` 返回；同时持久化到录制宏的 `recording` 元数据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordingSummaryDto {
    pub duration_ms: u64,
    pub action_count: u32,
    pub ignored_count: u32,
    pub ignored_breakdown: std::collections::BTreeMap<String, u32>,
    pub ignored_keys: Vec<crate::KeyRef>,
    pub ignored_mouse_buttons: Vec<crate::MacroMouseButton>,
    pub warnings: Vec<String>,
    pub truncated: bool,
    pub merge_gap_ms: u32,
    pub max_duration_ms: u32,
    pub max_actions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogEntryDto {
    pub seq: u64,
    pub timestamp: String,
    pub level: LogLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
}

/// V1.2 外部程序启动授权预检结果（`prepare_external_launch_authorization` 返回，不落盘）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalLaunchAuthorizationPreviewDto {
    /// 校验并规范化后的完整绝对 `.exe` 路径（反斜杠形式）。
    pub normalized_path: String,
    /// 文件名（仅展示用）。
    pub file_name: String,
    /// 文件大小（字节，仅展示用）。
    pub file_size_bytes: u64,
    /// 固定高风险提示文案（前端二次确认必须原样展示）。
    pub warning: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExportXmbcDto {
    pub macro_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub byte_length: u32,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl ExportXmbcDto {
    pub fn from_result(macro_id: impl Into<String>, result: &ExportResult) -> Self {
        let byte_length = result.text.as_deref().unwrap_or("").len() as u32;
        let message = if result.ok {
            None
        } else {
            Some(
                "部分 IR 节点超出纯 XMBC 文本表达能力或超展开上限；不影响本软件直接运行"
                    .to_string(),
            )
        };
        Self {
            macro_id: macro_id.into(),
            ok: result.ok,
            text: result.text.clone(),
            byte_length,
            diagnostics: result.diagnostics.clone(),
            message,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewProfileDto {
    pub id: String,
    pub name: String,
    pub binding_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewDto {
    pub preview_token: String,
    pub exported_at: String,
    pub macro_count: u32,
    pub profile_count: u32,
    pub binding_count: u32,
    pub duplicate_macro_count: u32,
    pub profiles: Vec<ImportPreviewProfileDto>,
    pub macro_names: Vec<String>,
    pub missing_macro_refs: Vec<String>,
    pub resolvable_external_macro_refs: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
}

impl ImportPreviewDto {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportResolutionDto {
    /// 默认 `true`：为导入宏与方案生成新 ID 合并（绝不覆盖现有同名方案）。
    #[serde(default = "default_true")]
    pub regenerate_ids: bool,
    /// 是否连带导入/关联包内引用的外部宏（默认 `false`）。
    #[serde(default)]
    pub include_referenced_macros: bool,
    /// 导入完成后是否切换激活到首个导入方案（PRD 13.3：默认 `false`，不自动切换）。
    #[serde(default)]
    pub switch_to_imported_profile: bool,
}

impl Default for ImportResolutionDto {
    fn default() -> Self {
        Self {
            regenerate_ids: true,
            include_referenced_macros: false,
            switch_to_imported_profile: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigBundle {
    pub export_format: String,
    pub export_version: u32,
    pub exported_at: String,
    pub macros: BTreeMap<String, MacroDefinition>,
    pub profiles: Vec<Profile>,
}

impl ConfigBundle {
    pub fn new(
        macros: BTreeMap<String, MacroDefinition>,
        profiles: Vec<Profile>,
        now_iso: &str,
    ) -> Self {
        Self {
            export_format: BUNDLE_FORMAT.to_string(),
            export_version: BUNDLE_VERSION,
            exported_at: now_iso.to_string(),
            macros,
            profiles,
        }
    }

    pub fn validate_header(&self) -> Result<(), Vec<Diagnostic>> {
        let mut errs = Vec::new();
        if self.export_format != BUNDLE_FORMAT {
            errs.push(Diagnostic::error(
                crate::error_codes::BUNDLE_FORMAT_INVALID,
                format!(
                    "配置包格式标识错误：`{}`（期望 `{}`）",
                    self.export_format, BUNDLE_FORMAT
                ),
            ));
        }
        if self.export_version > BUNDLE_VERSION {
            errs.push(Diagnostic::error(
                crate::error_codes::BUNDLE_VERSION_UNSUPPORTED,
                format!(
                    "配置包版本 {} 高于当前支持版本 {}",
                    self.export_version, BUNDLE_VERSION
                ),
            ));
        } else if self.export_version != BUNDLE_VERSION {
            errs.push(Diagnostic::error(
                crate::error_codes::BUNDLE_VERSION_UNSUPPORTED,
                format!("配置包版本 {} 非法", self.export_version),
            ));
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::IrNode;
    use crate::keys::PhysicalMouseButton;

    #[test]
    fn macro_detail_and_status_from_runtime_work() {
        let origin = OriginMetadata {
            adapter_id: "xmbc.simkeys".into(),
            adapter_version: "1.0.0".into(),
            source_kind: MacroSourceKind::Xmbc,
            source_app: None,
            source_app_version: None,
            source_hash: "a".repeat(64),
            imported_at: "2026-12-29T00:00:00Z".into(),
            downgrade_notes: vec![],
            ghub_action_map: None,
        };
        let m = MacroDefinition {
            id: "m1".into(),
            name: "复制".into(),
            notes: String::new(),
            revision: 1,
            ir_version: 1,
            origin,
            trigger_hint: None,
            defaults: MacroDefaults::default(),
            program: IrProgram::sequence(vec![IrNode::KeyTap {
                key: crate::KeyRef::named("C"),
                hold_ms: None,
            }]),
            source_text: Some("{CTRL}C".into()),
            execution_mode: crate::config::ExecutionMode::StaticIr,
            recording: None,
        };

        let mut b = Binding::new(
            "b1",
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            PlaybackMode::OnPress,
        );
        b.macro_id = Some("m1".into());
        let p = Profile {
            id: "p1".into(),
            name: "办公方案".into(),
            notes: String::new(),
            order: 0,
            bindings: vec![b],
            created_at: "2026-12-29T00:00:00Z".into(),
            updated_at: "2026-12-29T00:00:00Z".into(),
            auto_switch_rule: crate::config::ProfileAutoSwitchRule::default(),
            layers: Vec::new(),
        };
        let d = MacroDetailDto::from_macro(&m, std::slice::from_ref(&p));
        assert_eq!(d.reference_count, 1);
        assert_eq!(d.referencing_profile_names, vec!["办公方案".to_string()]);
        assert_eq!(d.node_count, 2);
        let v = serde_json::to_value(&d).unwrap();
        assert!(v.get("referencingProfileNames").is_some());
    }
}
