//! MacroBridge 跨 crate 冻结契约（阶段 0 冻结）。
//!
//! 本 crate 是所有模块共享的唯一类型事实源：IR v1、键名/扫描码映射、静态校验器、
//! 适配器与后端 Trait、配置 Schema、IPC DTO、Fixture 格式与错误码。
//! 任何对 `core-types` 的修改都必须先经总指挥 Agent 审批。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod adapter;
pub mod auto_switch;
pub mod cancel;
pub mod config;
pub mod diagnostic;
pub mod dto;
pub mod encoding;
pub mod engine_contract;
pub mod error_codes;
pub mod events;
pub mod external_launch;
pub mod fixtures;
pub mod ghub;
pub mod hashing;
pub mod input;
pub mod ipc;
pub mod ir;
pub mod keys;
pub mod time;
pub mod validator;

pub use adapter::{
    action_summary_zh, binding_from_suggestion, choose_auto_adapter_id, mouse_trigger_hint,
    node_label_zh, summarize_program, AppliedFix, BindingDefaults, DetectionResult,
    ExportPreviewStatus, ExportResult, MacroSourceAdapter, MacroSourceKind, ParseOptions,
    ParseOutcome, ParsedMacroCandidate, SkippedBranch, SourceInput, StepSummary, TriggerEventKind,
    TriggerHint, EXPORT_PREVIEW_MAX_CHARS,
};
pub use auto_switch::{
    glob_match_case_insensitive, process_rule_matches, resolve_auto_switch_target,
    AutoSwitchContext, ForegroundAppInfo,
};
pub use cancel::{
    cancelled_diagnostic, cancelled_outcome, clear_parse_cancel, global_cancellation_registry,
    is_cancelled_outcome, is_parse_cancelled, request_parse_cancel, CancelFlagGuard,
    CancellationRegistry,
};
pub use config::{
    unique_name, AppConfig, AppSettings, AutoSwitchSettings, Binding, DanglingReference,
    ExecutionMode, HotkeyCombo, HotkeyLookupKey, HotkeySettings, MacroDefaults, MacroDefinition,
    MacroReference, OriginMetadata, PlaybackMode, PrecisionMode, Profile, ProfileAutoSwitchRule,
    ProfileLayer, RetriggerPolicy, TriggerSpec, MAX_AUTO_SWITCH_PATTERNS,
    MAX_AUTO_SWITCH_PATTERN_CHARS, MAX_LAYERS_PER_PROFILE, MAX_LAYER_NAME_CHARS,
};
pub use diagnostic::{
    build_source_excerpt, compute_span, Diagnostic, Severity, SourceSpan, SuggestedFix,
    SuggestedFixKind,
};
pub use dto::{
    AdapterInfo, ApiError, AutoSwitchStatusDto, ConfigBundle, DetectionDto, DryRunActionDto,
    DryRunTraceDto, EngineStatusDto, ExportXmbcDto, ExternalLaunchAuthorizationPreviewDto,
    ImportPreviewDto, ImportPreviewProfileDto, ImportResolutionDto, LogEntryDto, MacroDetailDto,
    MacroSummaryDto, ProfilesStateDto, RecordingOptionsDto, RecordingPhaseDto, RecordingStateDto,
    RecordingSummaryDto, RunningTaskDto, SaveCandidateItem, SaveCandidateRequest,
    SaveCandidatesRequest, TestSessionDto, TestSessionStatus, XmbcConfigCommitResultDto,
    XmbcConfigPreviewDto, XmbcPreviewBindingDto, XmbcPreviewProfileDto, XmbcPreviewSummaryDto,
    XmbcUnsupportedEntryDto, MAX_DRY_RUN_TRACE_ITEMS,
};
pub use engine_contract::{
    EngineControlCommand, EngineHeldInputs, EngineNotification, EngineRunState, EngineRuntimeStats,
    HookEvent, HookEventKind, HookStatus, LogLevel, MacroEngine, MacroRunSummary,
    PhysicalTriggerKey, ProfileSwitchSource, RunOutcome, RuntimeLayerRoute, RuntimeRoute,
    RuntimeRoutingTable, TaskRunState, HOOK_FLAG_EXTENDED, HOOK_FLAG_INJECTED,
    HOOK_FLAG_SELF_INJECTED, MACRO_ENGINE_VERSION,
};
pub use events::{
    EngineStatusEvent, LogsBatchEvent, ProfileChangedEvent, SelfTestEvent, SelfTestEventKind,
    TasksChangedEvent, EVENT_ENGINE_STATUS, EVENT_KEY_FLASH, EVENT_LOGS, EVENT_PROFILE_CHANGED,
    EVENT_SELF_TEST, EVENT_TASKS_CHANGED,
};
pub use external_launch::{
    collect_launch_app_paths, external_launch_path_eq, is_external_launch_authorized,
    is_external_launch_path_allowed, is_normalized_external_launch_path,
    normalize_external_launch_path, MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS,
    MAX_EXTERNAL_LAUNCH_PATH_CHARS,
};
pub use ghub::{
    map_ghub_action_button, map_ghub_action_button_with_map, map_ghub_event_arg_to_trigger_mouse,
    GHUB_DEFAULT_ACTION_MAP, GHUB_RUNTIME_UNSUPPORTED_APIS,
};
pub use input::{
    display_key, BackendCapabilities, BackendError, Clock, InputAction, InputSink, KeyboardMode,
    SendMeta,
};
pub use ir::{
    CompiledProgram, CoordSpace, IrNode, IrProgram, KeyRef, LaunchStyle, MacroMouseButton,
};
pub use keys::{PhysicalMouseButton, ResolvedKey};
pub use validator::{
    count_ir_nodes, estimate_leaf_actions, ProgramStats, ProgramValidator, MAX_DELAY_MS,
    MAX_EXPANDED_LEAF_BUDGET, MAX_HOLD_MS, MAX_IR_DEPTH, MAX_IR_NODES, MAX_RELATIVE_MOVE,
    MAX_REPEAT_COUNT, MAX_TEXT_BYTES, MAX_WHEEL_CLICKS,
};

/// 应用数据目录名（`%APPDATA%\MacroBridge`）。
pub const APP_DATA_DIR_NAME: &str = "MacroBridge";

/// 当前 IR 主版本号。
pub const IR_VERSION: u32 = 1;

/// 当前持久化配置 Schema 版本。
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// 配置包导出格式标识。
pub const BUNDLE_FORMAT: &str = "macrobridge.bundle";

/// 配置包格式版本。
pub const BUNDLE_VERSION: u32 = 1;

/// 自有 `SendInput` 注入事件的 `dwExtraInfo` 魔数（`"MBRIDGE1"` ASCII 大写编码）。
/// 钩子通过比对 `dwExtraInfo` 是否等于此值识别并过滤本软件注入事件。
pub const SELF_INJECT_EXTRA_INFO_MAGIC: u64 = 0x4D42_5249_4447_4531;

/// 默认单击/按键保持毫秒数（PRD 7.2 / 10.2）。
pub const DEFAULT_CLICK_HOLD_MS: u32 = 10;

/// 单源文本 UTF-16 码元上限（2 Mi，对应 PRD 8.1 的 2 MiB 码元约束）。
pub const MAX_SOURCE_UTF16_UNITS: usize = 2 * 1024 * 1024;

/// 单源原始文件字节上限（2 MiB）。
pub const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;

/// 容量上限：宏库最多 1000 个宏（PRD 18.2）。
pub const MAX_MACROS: usize = 1_000;
/// 容量上限：方案最多 100 套（PRD 18.2）。
pub const MAX_PROFILES: usize = 100;
/// 容量上限：单方案最多 64 条绑定（PRD 18.2）。
pub const MAX_BINDINGS_PER_PROFILE: usize = 64;

/// 运行监控内存日志上限（PRD 18.2）。
pub const LOG_MEMORY_CAPACITY: usize = 500;
/// 宏库详情最近运行记录上限（PRD 15.3 Tab D）。
pub const RECENT_RUN_RECORD_CAPACITY: usize = 50;

/// Lua AST 静态部分求值参数上限（PRD 9.3 / 9.4 / 9.5 / 9.6）。
pub const MAX_LUA_SOURCE_BYTES: usize = MAX_SOURCE_BYTES;
pub const MAX_LUA_AST_NODES: usize = 100_000;
pub const LUA_MAX_LINE_BYTES: usize = 32 * 1024;
pub const LUA_MAX_AST_EVAL_STEPS: u32 = 50_000;
pub const LUA_MAX_INLINE_DEPTH: u32 = 16;
pub const LUA_MAX_INLINE_CALLS: u32 = 1_000;
pub const LUA_MAX_FOR_ITERATIONS: u32 = 200;
pub const LUA_MAX_FOR_TOTAL_ITERATIONS: u32 = 20_000;

/// Lua `OnEvent` 事件名常量（PRD 9.4）。
pub const LUA_EVENT_PRESSED: &str = "MOUSE_BUTTON_PRESSED";
pub const LUA_EVENT_RELEASED: &str = "MOUSE_BUTTON_RELEASED";
pub const LUA_EVENT_PROFILE_ACTIVATED: &str = "PROFILE_ACTIVATED";
pub const LUA_EVENT_PROFILE_DEACTIVATED: &str = "PROFILE_DEACTIVATED";

/// 降级建议固定说明文案（PRD 9.6 要求写入 `origin.downgradeNotes`）。
pub const DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT: &str =
    "原始脚本循环条件被移除，改由软件触发模式接管循环";
