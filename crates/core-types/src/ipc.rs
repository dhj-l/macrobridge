//! Tauri Command 参数/返回类型与 Schema 导出清单（PRD 16.1 / 16.2 冻结）。
//!
//! Tauri 2 默认将 Rust 函数 snake_case 参数映射为 camelCase 调用参数；本模块所有 `*Args`
//! 字段经 `serde(rename_all = "camelCase")` 后即为前端 `invoke(command, args)` 传入对象的键名。
//! 若 `options` / `patch` 等结构体字段未写 `Option` 或 `default`，前端必须完整传入。
//! Rust `() -> ()` 经 serde 序列化为 JSON `null`，因此返回 `()` 的命令 TS `result` 为 `null`。

use schemars::{JsonSchema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::config::{
    AppSettings, Binding, Profile, ProfileAutoSwitchRule, ProfileLayer, TriggerSpec,
};
use crate::dto::{
    AdapterInfo, AutoSwitchStatusDto, DetectionDto, DryRunTraceDto, EngineStatusDto, ExportXmbcDto,
    ExternalLaunchAuthorizationPreviewDto, ImportPreviewDto, ImportResolutionDto, LogEntryDto,
    MacroDetailDto, MacroSummaryDto, ProfilesStateDto, RecordingOptionsDto, RecordingStateDto,
    RecordingSummaryDto, RunningTaskDto, SaveCandidateRequest, SaveCandidatesRequest,
    TestSessionDto, XmbcConfigCommitResultDto, XmbcConfigPreviewDto,
};
use crate::events::{
    EngineStatusEvent, LogsBatchEvent, ProfileChangedEvent, SelfTestEvent, TasksChangedEvent,
    EVENT_ENGINE_STATUS, EVENT_KEY_FLASH, EVENT_LOGS, EVENT_PROFILE_CHANGED, EVENT_SELF_TEST,
    EVENT_TASKS_CHANGED,
};
use crate::{AppConfig, ParseOptions, ParseOutcome, SourceInput};

pub type SourceInputDto = SourceInput;
pub type ParseOptionsDto = ParseOptions;
pub type ParseOutcomeDto = ParseOutcome;
pub type AppSettingsDto = AppSettings;
pub type BindingDto = Binding;
pub type ProfileDto = Profile;

/// 无参数命令的入参（JSON `{}`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DetectSourceArgs {
    pub input: SourceInputDto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParseSourceArgs {
    pub input: SourceInputDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_id: Option<String>,
    pub options: ParseOptionsDto,
}

/// 只含 `id: string` 的通用入参（`get_macro` / `delete_macro` 以外的纯 id 命令共用，避免重复类型）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdArgs {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveMacroCandidateArgs {
    pub req: SaveCandidateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveMacroCandidatesArgs {
    pub req: SaveCandidatesRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyMacroIrDraftArgs {
    pub id: String,
    pub draft_ir: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecompileMacroFromXmbcArgs {
    pub id: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DuplicateMacroArgs {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameMacroArgs {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteMacroArgs {
    pub id: String,
    #[serde(default)]
    pub unbind_references: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateProfileArgs {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_from_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameProfileArgs {
    pub id: String,
    pub name: String,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderProfilesArgs {
    pub ordered_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpsertBindingArgs {
    pub profile_id: String,
    pub binding: BindingDto,
    /// 阶段 4：可选临时层作用域；缺省或 `null` 表示基础层绑定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_id: Option<String>,
}

/// 阶段 4：新建按住临时层（Fn 层）。`holdTrigger` 仅允许鼠标中键/X1/X2。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateProfileLayerArgs {
    pub profile_id: String,
    pub name: String,
    pub hold_trigger: TriggerSpec,
}

/// 阶段 4：编辑按住临时层的名称与层触发键（不改变层 id 与层内绑定）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateProfileLayerArgs {
    pub profile_id: String,
    pub layer_id: String,
    pub name: String,
    pub hold_trigger: TriggerSpec,
}

/// 阶段 4：删除按住临时层及其层内绑定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteProfileLayerArgs {
    pub profile_id: String,
    pub layer_id: String,
}

/// 阶段 1 增补：保存某方案的「按应用自动切换」规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateProfileAutoSwitchRuleArgs {
    pub profile_id: String,
    pub rule: ProfileAutoSwitchRule,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoveBindingArgs {
    pub profile_id: String,
    pub binding_id: String,
    /// 阶段 4：可选临时层作用域；缺省或 `null` 表示基础层绑定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SwitchProfileRelativeArgs {
    pub delta: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetMasterEnabledArgs {
    pub enabled: bool,
}

/// 阶段 2 增补：开启/关闭鼠标按键位置实时高亮推送（幂等）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetKeyFlashEnabledArgs {
    pub enabled: bool,
}

/// 方案页「按键识别模式」：开启后仅识别右键/中键/X1/X2 并高亮，屏蔽系统默认行为且不触发宏（幂等，兼作心跳续期）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetMouseIdentificationModeArgs {
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopTaskArgs {
    pub task_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DryRunMacroArgs {
    pub id: String,
    #[serde(default = "default_true_fn")]
    pub skip_delays: bool,
}

fn default_true_fn() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TestMacroLiveArgs {
    pub id: String,
    pub countdown_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelLiveTestArgs {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetRecentLogsArgs {
    #[serde(default = "default_log_limit")]
    pub limit: u32,
}

fn default_log_limit() -> u32 {
    100
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSettingsArgs {
    pub patch: AppSettingsDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathArgs {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitImportBundleArgs {
    pub preview_token: String,
    pub resolution: ImportResolutionDto,
}

/// 阶段 3 增补：开始按键录制。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRecordingArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<RecordingOptionsDto>,
}

/// 阶段 3 增补：保存录制结果为宏。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveRecordedMacroArgs {
    pub name: String,
}

/// 阶段 2 增补：提交 XMBC 配置导入（只消费缓存快照，不重读磁盘）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitXmbcConfigImportArgs {
    pub preview_token: String,
    /// 选中的绑定键列表（来自预览 `bindings[].key`）；缺省/None 表示导入全部可导入绑定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selections: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TestSimulateMouseActionArgs {
    pub button_number: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelRequestArgs {
    pub request_id: String,
}

/// V1.2：外部程序启动授权的 `{ path }` 入参复用 [`PathArgs`]（`prepare`/`authorize`/`revoke` 共用）。
pub type ExternalLaunchPathArgs = PathArgs;

/// V1.2：外部程序启动总开关入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetExternalLaunchEnabledArgs {
    pub enabled: bool,
}

/// 所有冻结的 Tauri Command 名称（PRD 16.2 全集 + 批量导入补充命令 + PRD 16.1 `cancel_request`）。
pub const ALL_COMMAND_NAMES: &[&str] = &[
    "list_adapters",
    "detect_source",
    "parse_source",
    "list_macros",
    "get_macro",
    "save_macro_candidate",
    "save_macro_candidates",
    "apply_macro_ir_draft",
    "recompile_macro_from_xmbc",
    "duplicate_macro",
    "rename_macro",
    "delete_macro",
    "export_macro_xmbc",
    "list_profiles",
    "create_profile",
    "rename_profile",
    "delete_profile",
    "reorder_profiles",
    "upsert_binding",
    "remove_binding",
    "create_profile_layer",
    "update_profile_layer",
    "delete_profile_layer",
    "switch_profile",
    "switch_profile_relative",
    "set_master_enabled",
    "emergency_stop",
    "get_engine_status",
    "list_running_tasks",
    "stop_task",
    "dry_run_macro",
    "test_macro_live",
    "cancel_live_test",
    "get_recent_logs",
    "clear_runtime_logs",
    "get_settings",
    "update_settings",
    "restart_as_admin",
    "export_config_bundle",
    "preview_import_bundle",
    "commit_import_bundle",
    "start_input_self_test",
    "stop_input_self_test",
    "test_simulate_mouse_action",
    "cancel_request",
    "set_key_flash_enabled",
    "set_mouse_identification_mode",
    "get_auto_switch_status",
    "unlock_auto_switch",
    "update_profile_auto_switch_rule",
    "preview_xmbc_config_file",
    "commit_xmbc_config_import",
    "start_recording",
    "stop_recording",
    "get_recording_state",
    "save_recorded_macro",
    "prepare_external_launch_authorization",
    "authorize_external_launch",
    "revoke_external_launch",
    "set_external_launch_enabled",
];

fn cmd<R: JsonSchema>(gen: &mut SchemaGenerator) -> Value {
    cmd_with::<NoArgs, R>(gen)
}

fn cmd_with<A: JsonSchema, R: JsonSchema>(gen: &mut SchemaGenerator) -> Value {
    let args_schema = serde_json::to_value(gen.subschema_for::<A>()).unwrap_or_else(|_| json!({}));
    let res_schema = serde_json::to_value(gen.subschema_for::<R>()).unwrap_or_else(|_| json!({}));
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "args": args_schema,
            "result": res_schema
        },
        "required": ["args", "result"]
    })
}

fn event_payload<T: JsonSchema>(gen: &mut SchemaGenerator) -> Value {
    serde_json::to_value(gen.subschema_for::<T>()).unwrap_or_else(|_| json!({}))
}

fn register_core_named_types(gen: &mut SchemaGenerator) {
    let _ = gen.subschema_for::<crate::ApiError>();
    let _ = gen.subschema_for::<AppConfig>();
    let _ = gen.subschema_for::<crate::IrProgram>();
    let _ = gen.subschema_for::<crate::IrNode>();
    let _ = gen.subschema_for::<crate::KeyRef>();
    let _ = gen.subschema_for::<crate::HookEvent>();
    let _ = gen.subschema_for::<crate::Diagnostic>();
    let _ = gen.subschema_for::<crate::SourceSpan>();
    let _ = gen.subschema_for::<crate::SuggestedFix>();
    let _ = gen.subschema_for::<crate::SuggestedFixKind>();
    let _ = gen.subschema_for::<crate::ParseOptions>();
    let _ = gen.subschema_for::<crate::SourceInput>();
    let _ = gen.subschema_for::<crate::AppSettings>();
    let _ = gen.subschema_for::<crate::Binding>();
    let _ = gen.subschema_for::<crate::Profile>();
    let _ = gen.subschema_for::<ProfileLayer>();
    let _ = gen.subschema_for::<crate::MacroDefinition>();
    let _ = gen.subschema_for::<crate::TriggerSpec>();
}

/// 生成单个根 JSON Schema（Draft 7），内含全部类型定义、`CommandContractMap` 与 `EventContractMap`。
/// 供 `examples/export_schema.rs` 调用并由 `scripts/generate-api.mjs` 编译为 `src/types/api.ts`。
pub fn collect_all_schemas() -> Value {
    let settings = schemars::generate::SchemaSettings::draft07();
    let mut gen = settings.into_generator();

    let mut cmd_props = Map::new();
    cmd_props.insert("list_adapters".into(), cmd::<Vec<AdapterInfo>>(&mut gen));
    cmd_props.insert(
        "detect_source".into(),
        cmd_with::<DetectSourceArgs, Vec<DetectionDto>>(&mut gen),
    );
    cmd_props.insert(
        "parse_source".into(),
        cmd_with::<ParseSourceArgs, ParseOutcomeDto>(&mut gen),
    );
    cmd_props.insert("list_macros".into(), cmd::<Vec<MacroSummaryDto>>(&mut gen));
    cmd_props.insert(
        "get_macro".into(),
        cmd_with::<IdArgs, MacroDetailDto>(&mut gen),
    );
    cmd_props.insert(
        "save_macro_candidate".into(),
        cmd_with::<SaveMacroCandidateArgs, MacroDetailDto>(&mut gen),
    );
    cmd_props.insert(
        "save_macro_candidates".into(),
        cmd_with::<SaveMacroCandidatesArgs, Vec<MacroDetailDto>>(&mut gen),
    );
    cmd_props.insert(
        "apply_macro_ir_draft".into(),
        cmd_with::<ApplyMacroIrDraftArgs, MacroDetailDto>(&mut gen),
    );
    cmd_props.insert(
        "recompile_macro_from_xmbc".into(),
        cmd_with::<RecompileMacroFromXmbcArgs, MacroDetailDto>(&mut gen),
    );
    cmd_props.insert(
        "duplicate_macro".into(),
        cmd_with::<DuplicateMacroArgs, MacroDetailDto>(&mut gen),
    );
    cmd_props.insert(
        "rename_macro".into(),
        cmd_with::<RenameMacroArgs, MacroDetailDto>(&mut gen),
    );
    cmd_props.insert(
        "delete_macro".into(),
        cmd_with::<DeleteMacroArgs, ()>(&mut gen),
    );
    cmd_props.insert(
        "export_macro_xmbc".into(),
        cmd_with::<IdArgs, ExportXmbcDto>(&mut gen),
    );
    cmd_props.insert("list_profiles".into(), cmd::<ProfilesStateDto>(&mut gen));
    cmd_props.insert(
        "create_profile".into(),
        cmd_with::<CreateProfileArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "rename_profile".into(),
        cmd_with::<RenameProfileArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "delete_profile".into(),
        cmd_with::<IdArgs, ProfilesStateDto>(&mut gen),
    );
    cmd_props.insert(
        "reorder_profiles".into(),
        cmd_with::<ReorderProfilesArgs, ProfilesStateDto>(&mut gen),
    );
    cmd_props.insert(
        "upsert_binding".into(),
        cmd_with::<UpsertBindingArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "remove_binding".into(),
        cmd_with::<RemoveBindingArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "create_profile_layer".into(),
        cmd_with::<CreateProfileLayerArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "update_profile_layer".into(),
        cmd_with::<UpdateProfileLayerArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "delete_profile_layer".into(),
        cmd_with::<DeleteProfileLayerArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "switch_profile".into(),
        cmd_with::<IdArgs, EngineStatusDto>(&mut gen),
    );
    cmd_props.insert(
        "switch_profile_relative".into(),
        cmd_with::<SwitchProfileRelativeArgs, EngineStatusDto>(&mut gen),
    );
    cmd_props.insert(
        "set_master_enabled".into(),
        cmd_with::<SetMasterEnabledArgs, EngineStatusDto>(&mut gen),
    );
    cmd_props.insert("emergency_stop".into(), cmd::<EngineStatusDto>(&mut gen));
    cmd_props.insert("get_engine_status".into(), cmd::<EngineStatusDto>(&mut gen));
    cmd_props.insert(
        "list_running_tasks".into(),
        cmd::<Vec<RunningTaskDto>>(&mut gen),
    );
    cmd_props.insert("stop_task".into(), cmd_with::<StopTaskArgs, ()>(&mut gen));
    cmd_props.insert(
        "dry_run_macro".into(),
        cmd_with::<DryRunMacroArgs, DryRunTraceDto>(&mut gen),
    );
    cmd_props.insert(
        "test_macro_live".into(),
        cmd_with::<TestMacroLiveArgs, TestSessionDto>(&mut gen),
    );
    cmd_props.insert(
        "cancel_live_test".into(),
        cmd_with::<CancelLiveTestArgs, ()>(&mut gen),
    );
    cmd_props.insert(
        "get_recent_logs".into(),
        cmd_with::<GetRecentLogsArgs, Vec<LogEntryDto>>(&mut gen),
    );
    cmd_props.insert("clear_runtime_logs".into(), cmd::<()>(&mut gen));
    cmd_props.insert("get_settings".into(), cmd::<AppSettingsDto>(&mut gen));
    cmd_props.insert(
        "update_settings".into(),
        cmd_with::<UpdateSettingsArgs, AppSettingsDto>(&mut gen),
    );
    cmd_props.insert("restart_as_admin".into(), cmd::<()>(&mut gen));
    cmd_props.insert(
        "export_config_bundle".into(),
        cmd_with::<PathArgs, ()>(&mut gen),
    );
    cmd_props.insert(
        "preview_import_bundle".into(),
        cmd_with::<PathArgs, ImportPreviewDto>(&mut gen),
    );
    cmd_props.insert(
        "commit_import_bundle".into(),
        cmd_with::<CommitImportBundleArgs, ()>(&mut gen),
    );
    cmd_props.insert("start_input_self_test".into(), cmd::<()>(&mut gen));
    cmd_props.insert("stop_input_self_test".into(), cmd::<()>(&mut gen));
    cmd_props.insert(
        "test_simulate_mouse_action".into(),
        cmd_with::<TestSimulateMouseActionArgs, ()>(&mut gen),
    );
    cmd_props.insert(
        "cancel_request".into(),
        cmd_with::<CancelRequestArgs, ()>(&mut gen),
    );
    cmd_props.insert(
        "set_key_flash_enabled".into(),
        cmd_with::<SetKeyFlashEnabledArgs, ()>(&mut gen),
    );
    cmd_props.insert(
        "set_mouse_identification_mode".into(),
        cmd_with::<SetMouseIdentificationModeArgs, ()>(&mut gen),
    );
    cmd_props.insert(
        "get_auto_switch_status".into(),
        cmd::<AutoSwitchStatusDto>(&mut gen),
    );
    cmd_props.insert(
        "unlock_auto_switch".into(),
        cmd::<AutoSwitchStatusDto>(&mut gen),
    );
    cmd_props.insert(
        "update_profile_auto_switch_rule".into(),
        cmd_with::<UpdateProfileAutoSwitchRuleArgs, ProfileDto>(&mut gen),
    );
    cmd_props.insert(
        "preview_xmbc_config_file".into(),
        cmd_with::<PathArgs, XmbcConfigPreviewDto>(&mut gen),
    );
    cmd_props.insert(
        "commit_xmbc_config_import".into(),
        cmd_with::<CommitXmbcConfigImportArgs, XmbcConfigCommitResultDto>(&mut gen),
    );
    cmd_props.insert(
        "start_recording".into(),
        cmd_with::<StartRecordingArgs, RecordingStateDto>(&mut gen),
    );
    cmd_props.insert(
        "stop_recording".into(),
        cmd::<RecordingSummaryDto>(&mut gen),
    );
    cmd_props.insert(
        "get_recording_state".into(),
        cmd::<RecordingStateDto>(&mut gen),
    );
    cmd_props.insert(
        "save_recorded_macro".into(),
        cmd_with::<SaveRecordedMacroArgs, MacroDetailDto>(&mut gen),
    );
    cmd_props.insert(
        "prepare_external_launch_authorization".into(),
        cmd_with::<ExternalLaunchPathArgs, ExternalLaunchAuthorizationPreviewDto>(&mut gen),
    );
    cmd_props.insert(
        "authorize_external_launch".into(),
        cmd_with::<ExternalLaunchPathArgs, AppSettingsDto>(&mut gen),
    );
    cmd_props.insert(
        "revoke_external_launch".into(),
        cmd_with::<ExternalLaunchPathArgs, AppSettingsDto>(&mut gen),
    );
    cmd_props.insert(
        "set_external_launch_enabled".into(),
        cmd_with::<SetExternalLaunchEnabledArgs, AppSettingsDto>(&mut gen),
    );

    let mut ev_props = Map::new();
    ev_props.insert(
        EVENT_ENGINE_STATUS.to_string(),
        event_payload::<EngineStatusEvent>(&mut gen),
    );
    ev_props.insert(
        EVENT_PROFILE_CHANGED.to_string(),
        event_payload::<ProfileChangedEvent>(&mut gen),
    );
    ev_props.insert(
        EVENT_TASKS_CHANGED.to_string(),
        event_payload::<TasksChangedEvent>(&mut gen),
    );
    ev_props.insert(
        EVENT_LOGS.to_string(),
        event_payload::<LogsBatchEvent>(&mut gen),
    );
    ev_props.insert(
        EVENT_SELF_TEST.to_string(),
        event_payload::<SelfTestEvent>(&mut gen),
    );
    ev_props.insert(
        EVENT_KEY_FLASH.to_string(),
        event_payload::<SelfTestEvent>(&mut gen),
    );

    let cmd_map_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": Value::Object(cmd_props),
        "required": Value::Array(ALL_COMMAND_NAMES.iter().map(|s| Value::String((*s).to_string())).collect())
    });
    let ev_keys: Vec<Value> = ev_props.keys().map(|k| Value::String(k.clone())).collect();
    let ev_map_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": Value::Object(ev_props),
        "required": Value::Array(ev_keys)
    });

    register_core_named_types(&mut gen);

    let mut definitions = gen.take_definitions(true);
    definitions.insert("CommandContractMap".into(), cmd_map_schema);
    definitions.insert("EventContractMap".into(), ev_map_schema);

    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "MacroBridgeTypesIndex",
        "type": "object",
        "additionalProperties": false,
        "definitions": Value::Object(definitions),
        "properties": {
            "commandContractMap": { "$ref": "#/definitions/CommandContractMap" },
            "eventContractMap": { "$ref": "#/definitions/EventContractMap" }
        },
        "required": ["commandContractMap", "eventContractMap"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn all_command_names_present_and_unique_in_schema() {
        let schema = collect_all_schemas();
        let props = schema["definitions"]["CommandContractMap"]["properties"]
            .as_object()
            .expect("properties object");
        let names: BTreeSet<&str> = ALL_COMMAND_NAMES.iter().copied().collect();
        assert_eq!(
            names.len(),
            ALL_COMMAND_NAMES.len(),
            "command names duplicated"
        );
        assert_eq!(props.len(), names.len());
        for n in ALL_COMMAND_NAMES {
            assert!(props.contains_key(*n), "missing command in schema: {n}");
        }
    }

    #[test]
    fn command_arg_keys_match_camel_case() {
        let schema = collect_all_schemas();
        let ps = &schema["definitions"]["ParseSourceArgs"];
        assert!(ps["properties"].get("adapterId").is_some());
        assert!(ps["required"]
            .as_array()
            .map(|a| !a.iter().any(|v| v == "adapterId"))
            .unwrap_or(false));

        let del = &schema["definitions"]["DeleteMacroArgs"];
        assert!(del["properties"].get("unbindReferences").is_some());
        let test_sim = &schema["definitions"]["TestSimulateMouseActionArgs"];
        assert!(test_sim["required"]
            .as_array()
            .map(|a| a.iter().any(|v| v == "buttonNumber"))
            .unwrap_or(false));
        let apply = &schema["definitions"]["ApplyMacroIrDraftArgs"];
        assert!(apply["required"]
            .as_array()
            .map(|a| a.iter().any(|v| v == "draftIr"))
            .unwrap_or(false));
        let cp = &schema["definitions"]["CreateProfileArgs"];
        assert!(cp["properties"].get("copyFromId").is_some());
    }
}
