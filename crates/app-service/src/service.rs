//! `AppService` 应用服务门面：实现全部 60 个命令（42 个阶段 0 冻结命令 + 阶段 2～5/V1.2 增补命令）对应的业务逻辑与后台线程生命周期管理。
//!
//! 本结构为纯服务层（不依赖 Tauri），`src-tauri` 的 command 仅做参数透传与 `spawn_blocking` 包装。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use core_types::config::{TriggerEquivalenceKey, MAX_NAME_CHARS};
use core_types::dto::{ParseOptionsDto, ParseOutcomeDto, SourceInputDto};
use core_types::encoding::{check_source_text_size, decode_source_bytes};
use core_types::error_codes as codes;
use core_types::hashing::source_sha256_hex;
use core_types::time::now_iso8601;
use core_types::{
    map_ghub_action_button_with_map, request_parse_cancel, unique_name, AdapterInfo, ApiError,
    AppConfig, AppSettings, AutoSwitchContext, AutoSwitchStatusDto, Binding, CancelFlagGuard,
    Clock, CompiledProgram, ConfigBundle, Diagnostic, DryRunTraceDto, EngineControlCommand,
    EngineRunState, EngineStatusDto, ExecutionMode, ExportPreviewStatus, ExportXmbcDto,
    ExternalLaunchAuthorizationPreviewDto, HookEvent, HookEventKind, HookStatus, HotkeySettings,
    ImportPreviewDto, ImportResolutionDto, InputSink, IrNode, IrProgram, KeyRef, LogEntryDto,
    MacroDefaults, MacroDefinition, MacroDetailDto, MacroMouseButton, MacroSourceAdapter,
    MacroSourceKind, MacroSummaryDto, OriginMetadata, ParseOptions, PhysicalMouseButton, Profile,
    ProfileAutoSwitchRule, ProfileLayer, ProfileSwitchSource, ProfilesStateDto, ProgramValidator,
    RecordingOptionsDto, RecordingStateDto, RecordingSummaryDto, RunningTaskDto,
    RuntimeRoutingTable, SaveCandidateRequest, SaveCandidatesRequest, SelfTestEvent,
    SelfTestEventKind, SourceInput, TestSessionDto, TestSessionStatus, TriggerSpec,
    XmbcConfigCommitResultDto, XmbcConfigPreviewDto, MAX_BINDINGS_PER_PROFILE,
    MAX_LAYERS_PER_PROFILE, MAX_LAYER_NAME_CHARS, MAX_MACROS, MAX_PROFILES,
};
use crossbeam_channel::{Receiver, Sender};
use engine::EngineCore;
use profile_store::{
    build_import_preview, export_bundle, merge_bundle, ImportPreviewCache, LoadOutcome,
};
use source_xmbc::{export_xmbc, XmbcAdapter};
use win_platform::channels::{create_hook_event_queues, CONTROL_CHANNEL_CAPACITY};
use win_platform::hook::{deliver_hook_event_full, HookHandle, HookSenderSet, IdentForegroundGate};
use win_platform::hotkey::{find_hotkey_conflicts, GlobalHotkeyManager, HotkeyAction};
use win_platform::launcher::ExternalLauncher;
use win_platform::send_input_backend::{release_stuck_common_inputs, WinSendInputBackend};
use win_platform::startup::{StartupItemWriter, WinStartupItemWriter};
use win_platform::timer::HighResWaitTimer;

use crate::adapter_registry::AdapterRegistry;
use crate::auto_switch::{
    current_process_name, matched_profile_id, AutoSwitchShared, ForegroundProvider,
    NullForegroundProvider, WinForegroundProvider,
};
use crate::engine_host::{
    make_ctrl_channel, make_engine_hook_channels, run_engine_host, send_ctrl_and_wait,
    send_ctrl_no_wait, CtrlItem, EngineHostChannels, EngineHostContext, HotkeyNavRequest,
};
use crate::live_test::{LiveTestRecord, LiveTestShared};
use crate::logging::LogHub;
use crate::recorder::{Recorder, RecorderOptions};
use crate::runtime_manager::{RuntimeManager, RuntimeTestOptions};
use crate::state::{AppEvent, ConfigState, EventSink, ShellHooks};
use crate::xmbc_config::XmbcPreviewCache;

/// 配置包/用户路径大小限制（契约 4.5：导出 5 MiB 内目标；导入同样限制 5 MiB 防超大文件占内存）。
pub const BUNDLE_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_USER_PATH_CHARS: usize = 2_048;
pub const SINGLE_INSTANCE_MUTEX_NAME: &str = r"Local\MacroBridge.SingleInstance.Main";

pub struct AppServiceOptions {
    pub data_dir: PathBuf,
    pub input_sink: Option<Box<dyn InputSink>>,
    pub enable_os_hooks: bool,
    pub enable_os_hotkeys: bool,
    pub enable_disk_logging: bool,
    pub clock: Option<Arc<dyn Clock>>,
    pub event_sink: Arc<dyn EventSink>,
    pub shell_hooks: Arc<dyn ShellHooks>,
    /// 返回主窗口是否“可见且前台聚焦”（由壳层查询真实 HWND/窗口状态，测试注入可切换布尔）。
    pub main_window_foreground_check: Arc<dyn Fn() -> bool + Send + Sync>,
    /// 覆盖 `EngineStatusDto.ui_access` 的真实令牌查询（仅测试/Mock 注入用；生产为 `None` 走 `has_ui_access()`）。
    pub ui_access_override: Option<bool>,
    /// 阶段 0：沙箱运行时宿主测试选项（虚拟时钟；生产为 `None` 使用真实等待）。
    pub runtime_test_options: Option<RuntimeTestOptions>,
    /// 阶段 1：前台应用探测源（生产为 `None` 自动选择 Win 探测；测试注入 Mock，绝不真读桌面）。
    pub foreground_provider: Option<Arc<dyn ForegroundProvider>>,
    /// 阶段 1：测试用覆盖手动锁定持续时长（生产为 `None` 使用 `manualLockMinutes`）。
    pub auto_switch_lock_override: Option<Duration>,
    /// 阶段 5：开机启动项写入器（生产为 `WinStartupItemWriter`；测试注入 Mock 或 `None` 绝不触碰真实注册表）。
    pub startup_item_writer: Option<Arc<dyn StartupItemWriter>>,
    /// V1.2：外部程序启动器（生产为 `WinExternalLauncher`；测试注入 Mock 或 `None` 使用 Disabled 安全默认，绝不真实启动进程）。
    pub external_launcher: Option<Arc<dyn ExternalLauncher>>,
}

impl AppServiceOptions {
    pub fn production(
        event_sink: Arc<dyn EventSink>,
        shell_hooks: Arc<dyn ShellHooks>,
        main_window_foreground_check: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            data_dir: profile_store::app_data_dir(),
            input_sink: None,
            enable_os_hooks: true,
            enable_os_hotkeys: true,
            enable_disk_logging: true,
            clock: None,
            event_sink,
            shell_hooks,
            main_window_foreground_check,
            ui_access_override: None,
            runtime_test_options: None,
            foreground_provider: None,
            auto_switch_lock_override: None,
            startup_item_writer: Some(Arc::new(WinStartupItemWriter)),
            external_launcher: Some(Arc::new(win_platform::launcher::WinExternalLauncher)),
        }
    }
}

pub struct AppService {
    data_dir: PathBuf,
    clock: Arc<dyn Clock>,
    registry: AdapterRegistry,
    log_hub: Arc<LogHub>,
    shared_config: Arc<Mutex<ConfigState>>,
    op_lock: Mutex<()>,
    persist_lock: Arc<Mutex<()>>,
    flush_tx: Sender<()>,
    ctrl_tx: Sender<CtrlItem>,
    timer: Arc<HighResWaitTimer>,
    status_arcswap: Arc<ArcSwap<EngineStatusDto>>,
    tasks_arcswap: Arc<ArcSwap<Vec<RunningTaskDto>>>,
    hook_handle: Arc<Mutex<Option<HookHandle>>>,
    hotkey_mgr: Arc<Mutex<Option<GlobalHotkeyManager>>>,
    hook_senders: HookSenderSet,
    raw_hotkey_tx: Sender<HotkeyAction>,
    self_test_tx: Sender<HookEvent>,
    input_switches: Arc<InputEventSwitches>,
    /// 方案页按键识别模式最后心跳时间（单调时钟，用于 20 秒超时自动关闭兜底）。
    ident_heartbeat: Arc<Mutex<Instant>>,
    /// 主窗口前台门控共享标志：同时提供给钩子热路径原子读取，失焦/最小化/后台时立即停止识别屏蔽。
    ident_foreground_gate: IdentForegroundGate,
    preview_cache: ImportPreviewCache,
    xmbc_preview_cache: XmbcPreviewCache,
    live_test: Arc<LiveTestShared>,
    sim_sessions: Arc<Mutex<Vec<(String, Instant)>>>,
    shutdown: Arc<AtomicBool>,
    shutdown_running: AtomicBool,
    shutdown_done: Mutex<bool>,
    enable_os_hooks: bool,
    main_window_foreground_check: Arc<dyn Fn() -> bool + Send + Sync>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    engine_join: Mutex<Option<std::thread::JoinHandle<()>>>,
    monitor_stop_tx: Sender<()>,
    recent_runs: Arc<Mutex<std::collections::VecDeque<core_types::MacroRunSummary>>>,
    runtime_manager: Arc<RuntimeManager>,
    auto_switch: Arc<AutoSwitchShared>,
    auto_switch_lock_override: Option<Duration>,
    recorder: Arc<Mutex<Recorder>>,
    recorder_barrier_tx: Sender<Sender<()>>,
    /// 阶段 5：开机启动项写入器（`None` 仅用于测试，表示不触碰真实注册表）。
    startup_writer: Option<Arc<dyn StartupItemWriter>>,
    /// V1.2：外部程序启动请求队列（用于急停/关总闸/切方案/退出时 `invalidate()` 使已入队请求失效）。
    external_launch_queue: crate::external_launch::LaunchQueue,
}

fn lock_or_poison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// 自检面板、鼠标按键位置高亮与方案页按键识别模式共享的钩子离散事件开关（三者标志完全独立，钩子侧按并集开启）。
///
/// `sync_lock` 保证“更新标志 → 计算并集/识别标志 → 同步 `hook.set_self_test_enabled` 与
/// `hook.set_mouse_identification_enabled`”原子执行，避免多个命令并发时互相覆盖的竞态。
#[derive(Default)]
pub(crate) struct InputEventSwitches {
    panel_active: AtomicBool,
    key_flash_active: AtomicBool,
    identification_active: AtomicBool,
    /// 录制门控：录制阶段为 true（倒计时与空闲为 false），钩子据此不吞键、不触发宏、只投录制通道。
    recording_active: AtomicBool,
    sync_lock: Mutex<()>,
}

impl InputEventSwitches {
    fn new() -> Self {
        Self::default()
    }

    /// 在临界区内先执行 `mutate` 更新标志，再把（自检/高亮并集，识别模式标志）交给 `sync` 同步到钩子句柄。
    fn apply<M, S>(&self, mutate: M, sync: S)
    where
        M: FnOnce(&Self),
        S: FnOnce(bool, bool),
    {
        let _guard = lock_or_poison(&self.sync_lock);
        mutate(self);
        sync(self.union_unlocked(), self.identification_active());
    }

    fn union_unlocked(&self) -> bool {
        self.panel_active.load(Ordering::Relaxed)
            || self.key_flash_active.load(Ordering::Relaxed)
            || self.identification_active.load(Ordering::Relaxed)
    }

    fn panel_active(&self) -> bool {
        self.panel_active.load(Ordering::Relaxed)
    }

    fn key_flash_active(&self) -> bool {
        self.key_flash_active.load(Ordering::Relaxed)
    }

    fn identification_active(&self) -> bool {
        self.identification_active.load(Ordering::Relaxed)
    }

    pub(crate) fn recording_active(&self) -> bool {
        self.recording_active.load(Ordering::Relaxed)
    }

    /// 钩子离散事件通道当前是否应开启（自检面板、按键高亮或按键识别模式任一开启即开启）。
    fn hook_enabled(&self) -> bool {
        self.union_unlocked()
    }
}

/// 按键识别模式心跳超时阈值：超过 20 秒未续期自动关闭并恢复鼠标默认行为。
pub(crate) const IDENTIFICATION_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(20);

/// 录制事件通道容量（有界，满则丢弃并计数告警，绝不无界增长或阻塞钩子回调）。
pub const RECORDER_CHANNEL_CAPACITY: usize = 4_096;

/// 同步录制门控到共享开关与钩子句柄（钩子热路径只读原子布尔）。
pub(crate) fn sync_recording_gate(
    switches: &InputEventSwitches,
    hook_handle: &Mutex<Option<HookHandle>>,
    active: bool,
) {
    switches.recording_active.store(active, Ordering::Relaxed);
    let guard = lock_or_poison(hook_handle);
    if let Some(h) = guard.as_ref() {
        h.set_recording_active(active);
    }
}

/// 取消进行中的录制/倒计时并清门控（急停/切方案/关总开关/删除配置/退出等路径共用）。
/// 已经停止、等待保存的录制结果不受影响；返回是否确实取消了进行中的录制。
pub(crate) fn cancel_recording_now(
    recorder: &Mutex<Recorder>,
    switches: &InputEventSwitches,
    hook_handle: &Mutex<Option<HookHandle>>,
    log_hub: &LogHub,
    reason: &str,
) -> bool {
    let was_active = {
        let mut rec = lock_or_poison(recorder);
        let active = rec.is_active();
        if active {
            rec.cancel();
        }
        active
    };
    if was_active {
        sync_recording_gate(switches, hook_handle, false);
        log_hub.info(format!("已取消按键录制并丢弃本次未保存内容（{reason}）"));
    }
    was_active
}

/// 纯时间判定：识别模式开启且距上次心跳超过 20 秒即超时。
pub(crate) fn identification_heartbeat_expired(
    active: bool,
    last_heartbeat: Instant,
    now: Instant,
) -> bool {
    active && now.saturating_duration_since(last_heartbeat) > IDENTIFICATION_HEARTBEAT_TIMEOUT
}

/// 在 `input_switches.sync_lock` 内同步两个钩子原子布尔（锁顺序固定：先 `sync_lock`，后 `hook_handle`）。
pub(crate) fn sync_hook_switches(
    hook_handle: &Mutex<Option<HookHandle>>,
    union_self_test: bool,
    identification_active: bool,
) {
    let guard = lock_or_poison(hook_handle);
    if let Some(h) = guard.as_ref() {
        h.set_self_test_enabled(union_self_test);
        h.set_mouse_identification_enabled(identification_active);
    }
}

/// 无条件立即关闭识别模式（同步钩子两个原子布尔并 `clear_suppression()`），供急停/切方案/总开关/热键/退出等路径共用。
pub(crate) fn disable_identification_now(
    switches: &InputEventSwitches,
    hook_handle: &Mutex<Option<HookHandle>>,
    log_hub: &LogHub,
    reason: &str,
) {
    let mut was_active = false;
    switches.apply(
        |s| {
            was_active = s.identification_active.swap(false, Ordering::Relaxed);
        },
        |union, ident| sync_hook_switches(hook_handle, union, ident),
    );
    {
        let guard = lock_or_poison(hook_handle);
        if let Some(h) = guard.as_ref() {
            h.clear_suppression();
        }
    }
    if was_active {
        log_hub.info(format!(
            "已自动关闭鼠标按键识别模式（{reason}），已恢复鼠标默认行为"
        ));
    }
}

/// 心跳超时兜底（监控线程每 2 秒调用一次）：超时则关闭识别标志、同步钩子、清空吞键掩码并写一条 Warning 日志。
pub(crate) fn enforce_identification_timeout(
    switches: &InputEventSwitches,
    last_heartbeat: &Mutex<Instant>,
    hook_handle: &Mutex<Option<HookHandle>>,
    log_hub: &LogHub,
    now: Instant,
) -> bool {
    let last = *lock_or_poison(last_heartbeat);
    if !identification_heartbeat_expired(switches.identification_active(), last, now) {
        return false;
    }
    switches.apply(
        |s| s.identification_active.store(false, Ordering::Relaxed),
        |union, ident| sync_hook_switches(hook_handle, union, ident),
    );
    {
        let guard = lock_or_poison(hook_handle);
        if let Some(h) = guard.as_ref() {
            h.clear_suppression();
        }
    }
    log_hub.warn(
        Some("MOUSE_IDENTIFICATION_TIMEOUT"),
        "鼠标按键识别模式超过 20 秒未收到心跳续期，已自动关闭并恢复鼠标默认行为",
    );
    true
}

/// 仅当热键集合真的发生变化时才调用 OS 热键重注册；未变化时直接跳过，返回是否触发了重注册。
fn update_os_hotkeys_if_changed<F>(
    current: &HotkeySettings,
    next: &HotkeySettings,
    update_os: F,
) -> Result<bool, ApiError>
where
    F: FnOnce(&HotkeySettings) -> Result<(), ApiError>,
{
    if current == next {
        return Ok(false);
    }
    update_os(next)?;
    Ok(true)
}

fn err_invalid(msg: impl Into<String>) -> ApiError {
    ApiError::new(codes::CONFIG_SCHEMA_INVALID, msg)
}

fn validate_layer_name(name: &str) -> Result<String, ApiError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(err_invalid("临时层名称不能为空"));
    }
    if trimmed.chars().count() > MAX_LAYER_NAME_CHARS {
        return Err(err_invalid(format!(
            "临时层名称长度不能超过 {MAX_LAYER_NAME_CHARS} 个字符"
        )));
    }
    Ok(trimmed.to_string())
}

fn validate_layer_hold_trigger(trigger: &TriggerSpec) -> Result<PhysicalMouseButton, ApiError> {
    match trigger {
        TriggerSpec::MouseButton { button }
            if matches!(
                button,
                PhysicalMouseButton::Middle | PhysicalMouseButton::X1 | PhysicalMouseButton::X2
            ) =>
        {
            Ok(*button)
        }
        _ => Err(err_invalid(
            "临时层触发键仅允许鼠标中键/X1/X2（禁止左键、右键与键盘组合）",
        )),
    }
}

/// 层触发键冲突检查：不得与基础绑定、其他层触发键或任意层内绑定使用同一触发器。
fn layer_hold_trigger_conflict(
    profile: &Profile,
    exclude_layer_id: Option<&str>,
    button: PhysicalMouseButton,
) -> Option<String> {
    let key = TriggerEquivalenceKey::Mouse(button);
    if profile
        .bindings
        .iter()
        .any(|b| b.trigger.equivalence_key() == Some(key))
    {
        return Some("该鼠标键已被基础绑定占用".to_string());
    }
    for layer in &profile.layers {
        if Some(layer.id.as_str()) == exclude_layer_id {
            continue;
        }
        if layer.hold_trigger.equivalence_key() == Some(key) {
            return Some(format!("该鼠标键已被临时层「{}」用作层触发键", layer.name));
        }
    }
    for layer in &profile.layers {
        if layer
            .bindings
            .iter()
            .any(|b| b.trigger.equivalence_key() == Some(key))
        {
            return Some(format!("该鼠标键已被临时层「{}」的绑定占用", layer.name));
        }
    }
    None
}

fn filter_error_diags(diags: Vec<Diagnostic>) -> Vec<Diagnostic> {
    diags.into_iter().filter(Diagnostic::is_error).collect()
}

fn log_level_from_severity(s: core_types::Severity) -> core_types::LogLevel {
    match s {
        core_types::Severity::Error => core_types::LogLevel::Error,
        core_types::Severity::Warning => core_types::LogLevel::Warning,
        core_types::Severity::Info => core_types::LogLevel::Info,
    }
}

fn macro_to_physical(b: MacroMouseButton) -> PhysicalMouseButton {
    match b {
        MacroMouseButton::Left => PhysicalMouseButton::Left,
        MacroMouseButton::Middle => PhysicalMouseButton::Middle,
        MacroMouseButton::Right => PhysicalMouseButton::Right,
        MacroMouseButton::X1 => PhysicalMouseButton::X1,
        MacroMouseButton::X2 => PhysicalMouseButton::X2,
    }
}

fn paths_equivalent(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// V1.2：保存/编辑/重编译防护——`launch_app` 路径必须已授权（总开关开启且路径在允许列表），
/// 否则拒绝写入并返回 `EXTERNAL_LAUNCH_NOT_AUTHORIZED`（绝不把未授权启动节点落入配置）。
fn ensure_external_launch_authorized(
    program: &IrProgram,
    settings: &AppSettings,
) -> Result<(), ApiError> {
    let mut unauthorized: Vec<String> = Vec::new();
    for path in program.launch_app_paths() {
        if !core_types::is_external_launch_authorized(settings, path)
            && !unauthorized
                .iter()
                .any(|p| core_types::external_launch_path_eq(p, path))
        {
            unauthorized.push(path.to_string());
        }
    }
    if unauthorized.is_empty() {
        return Ok(());
    }
    let reason = if !settings.external_launch_enabled {
        "外部程序启动总开关未开启"
    } else {
        "存在未在允许列表中的外部程序路径"
    };
    Err(ApiError::new(
        codes::EXTERNAL_LAUNCH_NOT_AUTHORIZED,
        format!(
            "宏包含 launch_app 外部程序启动节点，但{}；请先在设置页「外部程序启动（高风险）」授权对应路径并开启外部程序启动总开关（完成显式两步确认）后再保存或导入（未授权路径：{}）",
            reason,
            unauthorized.join("、")
        ),
    )
    .with_details(serde_json::json!({
        "unauthorizedPaths": unauthorized,
        "externalLaunchEnabled": settings.external_launch_enabled,
    })))
}

fn validate_user_path(raw: &str) -> Result<PathBuf, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(err_invalid("文件路径不能为空"));
    }
    if trimmed.contains('\0') {
        return Err(err_invalid("文件路径不能包含 NUL 字符"));
    }
    if trimmed.chars().count() > MAX_USER_PATH_CHARS {
        return Err(err_invalid(format!(
            "文件路径长度超过上限 {MAX_USER_PATH_CHARS} 字符"
        )));
    }
    Ok(PathBuf::from(trimmed))
}

fn validate_name(name: &str, label: &str) -> Result<String, ApiError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(err_invalid(format!("{label}不能为空")));
    }
    if trimmed.chars().count() > MAX_NAME_CHARS {
        return Err(err_invalid(format!(
            "{label}长度不能超过 {MAX_NAME_CHARS} 个字符"
        )));
    }
    Ok(trimmed.to_string())
}

impl AppService {
    pub fn start(options: AppServiceOptions) -> Result<Arc<Self>, ApiError> {
        let data_dir = options.data_dir.clone();
        let _ = fs::create_dir_all(&data_dir);
        let log_dir = data_dir.join("logs");
        let log_hub = Arc::new(LogHub::new(if options.enable_disk_logging {
            Some(log_dir.as_path())
        } else {
            None
        }));

        let load_result = profile_store::load_from_dir(&data_dir);
        let (loaded_cfg, read_only) = match load_result {
            Ok(LoadOutcome {
                config,
                diagnostics,
                recovered_from_backup,
                read_only,
            }) => {
                for d in diagnostics {
                    log_hub.push(log_level_from_severity(d.severity), Some(d.code), d.message);
                }
                if recovered_from_backup {
                    log_hub.info("主配置文件异常，已从 .bak 备份恢复配置");
                }
                (config, read_only)
            }
            Err(err) => {
                log_hub.error(
                    Some(&err.code),
                    format!(
                        "配置加载失败（{}），临时以内存默认只读配置启动，不覆盖磁盘原文件",
                        err.message
                    ),
                );
                let cfg = AppConfig::new_default(&now_iso8601(), &profile_store::new_entity_id());
                (cfg, true)
            }
        };

        let initial_master =
            loaded_cfg.master_enabled && loaded_cfg.settings.restore_master_state_on_launch;
        let clock: Arc<dyn Clock> = options
            .clock
            .unwrap_or_else(|| Arc::new(win_platform::clock::QpcClock::new()) as Arc<dyn Clock>);

        let config_state = ConfigState::from_loaded(loaded_cfg, read_only);
        let active_profile = config_state
            .profile_by_id(&config_state.config.active_profile_id)
            .cloned()
            .or_else(|| config_state.sorted_profiles().into_iter().next());
        let active_profile = match active_profile {
            Some(p) => p,
            None => {
                return Err(err_invalid("默认配置缺少可用方案，无法启动"));
            }
        };
        let (initial_routing, init_warnings) =
            config_state.build_routing(&active_profile, 0, initial_master);
        for w in init_warnings {
            log_hub.push(log_level_from_severity(w.severity), Some(w.code), w.message);
        }

        let settings = config_state.config.settings.clone();
        let shared_config = Arc::new(Mutex::new(config_state));

        let routing_arcswap: Arc<ArcSwap<RuntimeRoutingTable>> =
            Arc::new(ArcSwap::from(initial_routing.clone()));
        let initial_stats = core_types::EngineRuntimeStats {
            master_enabled: initial_master,
            emergency_stopped: false,
            run_state: if initial_master {
                EngineRunState::Running
            } else {
                EngineRunState::Paused
            },
            status_message: None,
            active_profile_id: active_profile.id.clone(),
            active_profile_name: active_profile.name.clone(),
            profile_generation: 0,
            active_task_count: 0,
            max_concurrent_tasks: settings.max_concurrent_tasks,
            today_trigger_count: 0,
            rate_limited_count: 0,
            self_injected_filtered_count: 0,
            active_layer_id: None,
            active_layer_name: None,
        };
        let is_admin = win_platform::permissions::is_elevated();
        let ui_access = options
            .ui_access_override
            .unwrap_or_else(win_platform::permissions::has_ui_access);
        let hook_status = if options.enable_os_hooks {
            HookStatus::Reconnecting
        } else {
            HookStatus::Normal
        };
        let mut initial_status =
            EngineStatusDto::from_runtime(&initial_stats, hook_status, is_admin, None);
        initial_status.ui_access = ui_access;
        let status_arcswap = Arc::new(ArcSwap::from(Arc::new(initial_status)));
        let tasks_arcswap: Arc<ArcSwap<Vec<RunningTaskDto>>> =
            Arc::new(ArcSwap::from(Arc::new(Vec::new())));

        let timer = Arc::new(HighResWaitTimer::new());
        let shutdown = Arc::new(AtomicBool::new(false));
        let hook_status_code = Arc::new(AtomicU8::new(if options.enable_os_hooks { 2 } else { 0 }));
        let live_test = Arc::new(LiveTestShared::new());

        let (ctrl_tx, ctrl_rx) = make_ctrl_channel();
        let foreground_provider: Arc<dyn ForegroundProvider> = match options.foreground_provider {
            Some(p) => p,
            None if options.enable_os_hooks => Arc::new(WinForegroundProvider),
            None => Arc::new(NullForegroundProvider),
        };
        let auto_switch = Arc::new(AutoSwitchShared::new(
            foreground_provider,
            current_process_name(),
        ));
        let recorder = Arc::new(Mutex::new(Recorder::new()));
        let (runtime_tx, runtime_rx) = crossbeam_channel::bounded::<EngineControlCommand>(2_048);
        let physical_mouse = Arc::new(AtomicU8::new(0));
        let runtime_manager = Arc::new(RuntimeManager::new(
            shared_config.clone(),
            runtime_tx.clone(),
            timer.clone(),
            log_hub.clone(),
            physical_mouse.clone(),
            shutdown.clone(),
            options.runtime_test_options.clone().unwrap_or_default(),
        ));
        let queues = create_hook_event_queues();
        let (self_test_tx, self_test_rx) = crossbeam_channel::bounded::<HookEvent>(1_024);
        let (record_tx, record_rx) =
            crossbeam_channel::bounded::<HookEvent>(RECORDER_CHANNEL_CAPACITY);
        let (recorder_barrier_tx, recorder_barrier_rx) =
            crossbeam_channel::unbounded::<Sender<()>>();
        let input_switches = Arc::new(InputEventSwitches::new());
        let ident_heartbeat = Arc::new(Mutex::new(Instant::now()));
        let ident_foreground_gate = IdentForegroundGate::new();
        let ident_foreground_check = options.main_window_foreground_check.clone();
        let hook_senders = HookSenderSet::new(
            queues.normal_tx.clone(),
            queues.release_tx.clone(),
            self_test_tx.clone(),
        )
        .with_recorder(record_tx);
        let ((eng_normal_tx, eng_normal_rx), (eng_release_tx, eng_release_rx)) =
            make_engine_hook_channels();

        let raw_hotkey_cap = CONTROL_CHANNEL_CAPACITY;
        let (raw_hotkey_tx, raw_hotkey_rx) =
            crossbeam_channel::bounded::<HotkeyAction>(raw_hotkey_cap);
        let (eng_hotkey_tx, eng_hotkey_rx) = crossbeam_channel::unbounded::<HotkeyAction>();
        let (flush_tx, flush_rx) = crossbeam_channel::unbounded::<()>();
        let persist_lock: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
        let (monitor_stop_tx, monitor_stop_rx) = crossbeam_channel::bounded::<()>(1);
        // V1.2：外部程序启动请求队列与后台工作线程（fail-closed 复核 + 限流 + 异步启动，绝不阻塞引擎线程）。
        let (external_launch_queue, external_launch_rx) = crate::external_launch::LaunchQueue::new(
            log_hub.clone(),
            crate::external_launch::EXTERNAL_LAUNCH_QUEUE_CAP,
        );
        let external_launcher: Arc<dyn ExternalLauncher> = options
            .external_launcher
            .clone()
            .unwrap_or_else(|| Arc::new(crate::external_launch::DisabledExternalLauncher));

        // 钩子句柄与全局热键管理器（OS 模式启动真实 Win32 钩子与 RegisterHotKey；测试模式保持 None 走相同桥接/引擎路径）。
        let hook_handle: Arc<Mutex<Option<HookHandle>>> = Arc::new(Mutex::new(None));
        if options.enable_os_hooks {
            match HookHandle::start(
                routing_arcswap.clone(),
                hook_senders.clone(),
                ident_foreground_gate.clone(),
            ) {
                Ok(h) => {
                    lock_or_poison(&hook_handle).replace(h);
                    hook_status_code.store(0, Ordering::Relaxed);
                    log_hub.info("已安装全局鼠标/键盘底层钩子");
                }
                Err(e) => {
                    hook_status_code.store(2, Ordering::Relaxed);
                    log_hub.error(
                        Some(&e.code),
                        format!("安装全局钩子失败（{}），2 秒后自动重试", e.message),
                    );
                }
            }
        }

        let hotkey_mgr: Arc<Mutex<Option<GlobalHotkeyManager>>> = Arc::new(Mutex::new(None));
        if options.enable_os_hotkeys {
            match GlobalHotkeyManager::start(
                &settings.hotkeys,
                raw_hotkey_tx.clone(),
                raw_hotkey_cap,
            ) {
                Ok(m) => {
                    let skipped = m.skipped_hotkey_labels();
                    if skipped.is_empty() {
                        log_hub.info("已注册全局控制热键（上一套/下一套/直达方案/总开关/急停）");
                    } else {
                        log_hub.warn(
                            Some(codes::HOTKEY_CONFLICT),
                            format!(
                                "以下非急停热键被其他程序占用已跳过（急停热键已优先正常注册）：{}。可在设置中修改",
                                skipped.join("、")
                            ),
                        );
                    }
                    lock_or_poison(&hotkey_mgr).replace(m);
                }
                Err(e) => {
                    log_hub.warn(
                        Some(&e.code),
                        format!(
                            "注册全局控制热键失败（{}），可在设置中修改或先使用托盘与界面切换",
                            e.message
                        ),
                    );
                }
            }
        }

        // 共享后端注入（便于引擎宿主调用 take_fallback_warnings()）。
        let (input_sink_box, win_sink): (
            Box<dyn InputSink>,
            Option<Arc<Mutex<WinSendInputBackend>>>,
        ) = match options.input_sink {
            Some(s) => (s, None),
            None => {
                let shared = Arc::new(Mutex::new(WinSendInputBackend::new()));
                (
                    Box::new(crate::engine_host::SharedWinSink {
                        inner: shared.clone(),
                    }),
                    Some(shared),
                )
            }
        };

        let engine = EngineCore::new(
            clock.clone(),
            input_sink_box,
            initial_routing.clone(),
            settings.clone(),
            initial_master,
            0x4D42_5249_4447_4531,
        );
        let recent_runs: Arc<Mutex<std::collections::VecDeque<core_types::MacroRunSummary>>> =
            Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let (hotkey_nav_tx, hotkey_nav_rx) = crossbeam_channel::bounded::<HotkeyNavRequest>(64);
        let cancel_recorder = recorder.clone();
        let cancel_switches = input_switches.clone();
        let cancel_hook = hook_handle.clone();
        let cancel_log = log_hub.clone();
        let cancel_recording: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |reason: &str| {
            cancel_recording_now(
                &cancel_recorder,
                &cancel_switches,
                &cancel_hook,
                &cancel_log,
                reason,
            );
        });
        let engine_ctx = EngineHostContext {
            clock: clock.clone(),
            shared_config: shared_config.clone(),
            flush_tx: flush_tx.clone(),
            routing_arcswap: routing_arcswap.clone(),
            status_arcswap: status_arcswap.clone(),
            tasks_arcswap: tasks_arcswap.clone(),
            timer: timer.clone(),
            hook_handle: hook_handle.clone(),
            hook_status_code: hook_status_code.clone(),
            input_switches: input_switches.clone(),
            is_admin,
            ui_access,
            win_sink,
            live_test: live_test.clone(),
            log_hub: log_hub.clone(),
            event_sink: options.event_sink.clone(),
            shell_hooks: options.shell_hooks.clone(),
            shutdown: shutdown.clone(),
            recent_runs: recent_runs.clone(),
            physical_mouse: physical_mouse.clone(),
            runtime_manager: runtime_manager.clone(),
            auto_switch: auto_switch.clone(),
            hotkey_nav_tx,
            cancel_recording,
            external_launch_queue: external_launch_queue.clone(),
        };
        let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
        let engine_channels = EngineHostChannels {
            ctrl_rx,
            hotkey_rx: eng_hotkey_rx,
            release_rx: eng_release_rx,
            normal_rx: eng_normal_rx,
            runtime_rx,
        };
        let engine_join = std::thread::Builder::new()
            .name("macrobridge-engine".to_string())
            .spawn(move || run_engine_host(engine_ctx, engine, engine_channels, ready_tx))
            .map_err(|e| {
                ApiError::new(codes::CONFIG_IO_FAILED, format!("创建引擎线程失败：{e}"))
            })?;

        // 轻量桥接转发线程：阻塞读取原始钩子通道 → 转发进引擎通道 → timer.wake()（钩子回调不感知 wake）。
        // 另含自检离散事件节流泵与热键配置合并落盘工作线程（引擎线程不直接做磁盘 IO）。
        let recorder_overflow = hook_senders.record_overflow.clone();
        let recorder_foreground_check = options.main_window_foreground_check.clone();
        let mut threads: Vec<std::thread::JoinHandle<()>> = vec![
            spawn_recorder_thread(
                record_rx,
                recorder_barrier_rx,
                recorder.clone(),
                recorder_control(
                    clock.clone(),
                    input_switches.clone(),
                    hook_handle.clone(),
                    log_hub.clone(),
                ),
                recorder_foreground_check,
                recorder_overflow,
                shutdown.clone(),
            )?,
            spawn_bridge_thread(
                "macrobridge-bridge-normal",
                queues.normal_rx,
                eng_normal_tx,
                timer.clone(),
                shutdown.clone(),
            )?,
            spawn_bridge_thread(
                "macrobridge-bridge-release",
                queues.release_rx,
                eng_release_tx,
                timer.clone(),
                shutdown.clone(),
            )?,
            spawn_hotkey_bridge_thread(
                raw_hotkey_rx,
                eng_hotkey_tx,
                timer.clone(),
                shutdown.clone(),
            )?,
            spawn_self_test_pump(
                self_test_rx,
                routing_arcswap.clone(),
                options.event_sink.clone(),
                shutdown.clone(),
                input_switches.clone(),
            )?,
            spawn_flush_worker(
                flush_rx,
                data_dir.clone(),
                shared_config.clone(),
                shutdown.clone(),
                log_hub.clone(),
                persist_lock.clone(),
            )?,
            std::thread::Builder::new()
                .name("macrobridge-ext-launch".to_string())
                .spawn({
                    let shared = shared_config.clone();
                    let launcher = external_launcher.clone();
                    let log = log_hub.clone();
                    let sd = shutdown.clone();
                    let generation = external_launch_queue.generation_handle();
                    move || {
                        crate::external_launch::run_launch_worker(
                            external_launch_rx,
                            shared,
                            launcher,
                            log,
                            sd,
                            generation,
                        )
                    }
                })
                .map_err(|e| {
                    ApiError::new(
                        codes::CONFIG_IO_FAILED,
                        format!("创建外部程序启动工作线程失败：{e}"),
                    )
                })?,
        ];

        // 钩子健康监控与自动重装（PRD 11：2 秒心跳检查，异常退出自动重装，连续失败标记 Failed 并提示管理员）。
        if options.enable_os_hooks {
            threads.push(spawn_hook_monitor(
                hook_handle.clone(),
                hook_senders.clone(),
                routing_arcswap.clone(),
                input_switches.clone(),
                ident_heartbeat.clone(),
                ident_foreground_gate.clone(),
                hook_status_code.clone(),
                timer.clone(),
                monitor_stop_rx,
                shutdown.clone(),
                log_hub.clone(),
            )?);
        }

        // 轻量前台观察线程：仅在识别模式激活时按 50ms 周期检查主窗口前台；一旦失去前台立即强制关闭
        // 并写日志（不依赖 2 秒钩子监控循环），保证切到其他应用后右键/侧键立即恢复正常。
        threads.push(spawn_ident_foreground_watch(
            ident_foreground_check,
            ident_foreground_gate.clone(),
            input_switches.clone(),
            hook_handle.clone(),
            log_hub.clone(),
            shutdown.clone(),
        )?);

        let service = Arc::new(Self {
            data_dir,
            clock,
            registry: AdapterRegistry::new(),
            log_hub,
            shared_config,
            op_lock: Mutex::new(()),
            persist_lock,
            flush_tx,
            ctrl_tx,
            timer,
            status_arcswap,
            tasks_arcswap,
            hook_handle,
            hotkey_mgr,
            hook_senders,
            raw_hotkey_tx,
            self_test_tx,
            input_switches,
            ident_heartbeat,
            ident_foreground_gate,
            preview_cache: ImportPreviewCache::default(),
            xmbc_preview_cache: XmbcPreviewCache::default(),
            live_test,
            sim_sessions: Arc::new(Mutex::new(Vec::new())),
            shutdown,
            shutdown_running: AtomicBool::new(false),
            shutdown_done: Mutex::new(false),
            enable_os_hooks: options.enable_os_hooks,
            main_window_foreground_check: options.main_window_foreground_check,
            threads: Mutex::new(threads),
            engine_join: Mutex::new(Some(engine_join)),
            monitor_stop_tx,
            recent_runs,
            runtime_manager,
            auto_switch,
            auto_switch_lock_override: options.auto_switch_lock_override,
            recorder,
            recorder_barrier_tx,
            startup_writer: options.startup_item_writer,
            external_launch_queue,
        });

        let _ = ready_rx.recv_timeout(Duration::from_secs(5));
        service.runtime_manager.sync_active_profile();
        service.reconcile_startup_item_on_start();
        {
            let weak = Arc::downgrade(&service);
            if let Ok(handle) = std::thread::Builder::new()
                .name("macrobridge-auto-switch".to_string())
                .spawn(move || auto_switch_loop(weak))
            {
                lock_or_poison(&service.threads).push(handle);
            }
        }
        {
            let weak = Arc::downgrade(&service);
            if let Ok(handle) = std::thread::Builder::new()
                .name("macrobridge-hotkey-nav".to_string())
                .spawn(move || hotkey_nav_loop(weak, hotkey_nav_rx))
            {
                lock_or_poison(&service.threads).push(handle);
            }
        }
        service.log_hub.info(format!(
            "MacroBridge 服务已启动（数据目录：{}；初始运行时总开关={}）",
            service.data_dir.display(),
            service
                .get_engine_status()
                .map(|s| s.master_enabled)
                .unwrap_or(false)
        ));
        Ok(service)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// 按 `launch_at_startup` 同步系统启动项：true 写入带引号当前 exe 路径，false 移除该值。
    /// 测试注入 `None` 时为空操作；失败返回写入器/路径获取错误（调用方负责回滚或记录 Warning）。
    fn apply_startup_item(
        writer: Option<&dyn StartupItemWriter>,
        enabled: bool,
    ) -> Result<(), ApiError> {
        let Some(writer) = writer else {
            return Ok(());
        };
        if enabled {
            let command = win_platform::startup::current_exe_command()?;
            writer.enable(&command)
        } else {
            writer.disable()
        }
    }

    /// 应用启动时 best-effort 对齐开机启动项：只读模式跳过；失败仅写 Warning，不阻塞启动。
    fn reconcile_startup_item_on_start(&self) {
        let Some(writer) = self.startup_writer.as_deref() else {
            return;
        };
        let (desired, read_only) = {
            let st = lock_or_poison(&self.shared_config);
            (st.config.settings.launch_at_startup, st.read_only)
        };
        if read_only {
            self.log_hub.warn(
                Some(codes::CONFIG_READ_ONLY),
                "配置处于只读模式，跳过开机启动项对齐",
            );
            return;
        }
        match Self::apply_startup_item(Some(writer), desired) {
            Ok(()) => {
                if desired {
                    self.log_hub.info(
                        "已按当前设置对齐开机启动项（HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\\MacroBridge）",
                    );
                }
            }
            Err(e) => self.log_hub.warn(
                Some(&e.code),
                format!("开机启动项对齐失败（不影响本次启动）：{}", e.message),
            ),
        }
    }

    pub fn is_read_only(&self) -> bool {
        lock_or_poison(&self.shared_config).read_only
    }

    pub fn is_shutdown_done(&self) -> bool {
        *lock_or_poison(&self.shutdown_done)
    }

    /// 主线程异常退出路径的非阻塞兜底：只置停机标志并唤醒宿主线程，绝不 request-reply 或 join。
    /// 引擎宿主线程退出前的最终清理仍会执行一次 EmergencyStop 释放全部输入账本。
    pub fn request_nonblocking_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.timer.wake();
        let _ = self.monitor_stop_tx.try_send(());
    }

    /// 壳层退出前调用（只能由后台工作线程调用）：幂等且按安全顺序释放输入、停钩子、注销热键并 flush。
    pub fn shutdown(&self) {
        if self.is_shutdown_done() {
            return;
        }
        if self.shutdown_running.swap(true, Ordering::SeqCst) {
            // 并发重复调用只会来自后台工作线程：短轮询等待首个停机线程完成，绝不把锁跨等待持有。
            while !self.is_shutdown_done() {
                std::thread::sleep(Duration::from_millis(10));
            }
            return;
        }

        // 1. 先让已入队的外部程序启动请求失效，再发同步总开关关闭命令。
        self.external_launch_queue.invalidate();
        let _ = send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::SetMasterEnabled { enabled: false },
            true,
        );
        self.live_test.mark_shutdown();
        self.force_disable_mouse_identification("退出流程");
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "退出流程",
        );
        // 1.5 停止全部沙箱运行时会话（引擎仍存活以接收 PROFILE_DEACTIVATED 期间的动作并兜底释放账本）。
        self.runtime_manager.shutdown();

        // 2. 置停机标志并唤醒所有挂起中的线程。
        self.shutdown.store(true, Ordering::Release);
        self.auto_switch.notify();
        self.timer.wake();
        let _ = self.monitor_stop_tx.try_send(());
        let _ = self.flush_tx.send(());

        // 3. 停全局钩子并注销控制热键（释放对应 OS 资源并 join 各自消息泵线程）。
        if let Some(h) = lock_or_poison(&self.hook_handle).take() {
            h.stop();
        }
        if let Some(m) = lock_or_poison(&self.hotkey_mgr).take() {
            m.stop();
        }
        if self.enable_os_hooks {
            let _ = release_stuck_common_inputs();
        }

        // 4. join 引擎与后台工作线程（所有循环均检查 shutdown 且最长 200ms 超时，可保证快速退出）。
        if let Some(join) = lock_or_poison(&self.engine_join).take() {
            let _ = join.join();
        }
        for join in lock_or_poison(&self.threads).drain(..) {
            let _ = join.join();
        }

        // 5. flush 配置目录与磁盘日志缓冲。
        let _ = profile_store::ConfigStore::new(&self.data_dir).flush();
        self.log_hub.shutdown_flush();
        *lock_or_poison(&self.shutdown_done) = true;
    }

    /// 管理员重启第 ① 步（仅在工作线程调用）：内部 `ShellExecuteW("runas")` 阻塞至用户处理 UAC。
    /// 返回 Err 时旧实例保持原状态继续运行；调用方仅在返回 `Ok(())` 后于后台工作线程执行停机再退出。
    pub fn launch_elevated_process(&self) -> Result<(), ApiError> {
        let exe = std::env::current_exe().map_err(|e| {
            ApiError::new(
                codes::ELEVATION_FAILED,
                format!("获取当前可执行文件路径失败：{e}"),
            )
        })?;
        win_platform::permissions::restart_process_as_admin(&exe)
    }

    fn ensure_writable(&self) -> Result<(), ApiError> {
        let st = lock_or_poison(&self.shared_config);
        if st.read_only {
            return Err(ApiError::new(
                codes::CONFIG_READ_ONLY,
                "当前配置处于只读模式（配置文件来自更高版本或存在未恢复的读写限制），禁止保存修改",
            ));
        }
        Ok(())
    }

    /// 通用事务型配置修改：克隆 → 修改 → `AppConfig::validate(true)` → 原子 `save_to_dir` → 替换内存并重建编译缓存。
    /// 任何失败都不会污染内存配置或覆盖磁盘文件。
    fn mutate_config<T, F>(&self, f: F) -> Result<(T, AppConfig), ApiError>
    where
        F: FnOnce(&mut AppConfig) -> Result<T, ApiError>,
    {
        let _op = lock_or_poison(&self.op_lock);
        let mut draft = {
            let st = lock_or_poison(&self.shared_config);
            if st.read_only {
                return Err(ApiError::new(
                    codes::CONFIG_READ_ONLY,
                    "当前配置处于只读模式（配置文件来自更高版本或只读保护），禁止保存修改",
                ));
            }
            st.config.clone()
        };
        let value = f(&mut draft)?;
        let errs = filter_error_diags(draft.validate(true));
        if !errs.is_empty() {
            return Err(ApiError::from_diagnostics(errs));
        }
        // 持 `persist_lock` 完成「写盘 + 发布到 shared_config」：防止后台 flush 在写盘后、更新内存前
        // 取得锁并读到旧配置，把刚写入的新配置覆盖回旧值（统一锁顺序：persist_lock → shared_config）。
        {
            let _pg = lock_or_poison(&self.persist_lock);
            profile_store::save_to_dir(&self.data_dir, &draft)?;
            let mut st = lock_or_poison(&self.shared_config);
            st.config = draft.clone();
            st.rebuild_compiled(true)?;
        }
        self.auto_switch.notify();
        Ok((value, draft))
    }

    fn clear_hook_suppression(&self) {
        let guard = lock_or_poison(&self.hook_handle);
        if let Some(h) = guard.as_ref() {
            h.clear_suppression();
        }
    }

    fn reload_engine_routing(&self, cfg: &AppConfig) -> Result<(), ApiError> {
        let status = self.status_arcswap.load_full();
        let routing = {
            let st = lock_or_poison(&self.shared_config);
            let p = st
                .profile_by_id(&status.active_profile_id)
                .or_else(|| st.profile_by_id(&cfg.active_profile_id))
                .cloned();
            match p {
                Some(p) => {
                    st.build_routing(&p, status.profile_generation, status.master_enabled)
                        .0
                }
                None => return Err(err_invalid("找不到可用于热更新路由的方案")),
            }
        };
        send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::ReloadRouting { routing },
            true,
        )?;
        Ok(())
    }

    /// 更新运行时标志并唤醒后台配置落盘线程（不阻塞调用方等待磁盘 `sync_all`）。
    /// 用于急停等延迟敏感路径：输入释放由引擎同步完成，磁盘持久化由 `macrobridge-config-flush`
    /// 线程按最新配置快照异步完成；退出时 `shutdown()` 会先发送 flush 再 join 该线程确保落盘。
    fn update_runtime_flag_and_flush_async(&self, update: impl FnOnce(&mut AppConfig)) {
        let writable = {
            let mut st = lock_or_poison(&self.shared_config);
            update(&mut st.config);
            !st.read_only
        };
        if writable {
            let _ = self.flush_tx.try_send(());
        } else {
            self.log_hub
                .info("只读模式下仅更新运行时状态，跳过磁盘写入");
        }
    }

    fn persist_runtime_flag_best_effort(&self, update: impl FnOnce(&mut AppConfig)) {
        // 统一锁顺序：先取 persist_lock，再在锁内修改 shared_config 并克隆最新快照写盘。
        // 避免「先克隆旧快照、等锁期间后台 flush 已写入新配置、随后把旧快照写回」造成更新丢失。
        let _pg = lock_or_poison(&self.persist_lock);
        let snapshot = {
            let mut st = lock_or_poison(&self.shared_config);
            update(&mut st.config);
            if st.read_only {
                None
            } else {
                Some(st.config.clone())
            }
        };
        if let Some(cfg) = snapshot {
            if let Err(e) = profile_store::save_to_dir(&self.data_dir, &cfg) {
                self.log_hub.warn(
                    Some(&e.code),
                    format!("运行时状态持久化失败（运行时操作已生效）：{}", e.message),
                );
            }
        } else {
            self.log_hub
                .info("只读模式下仅更新运行时状态，跳过磁盘写入");
        }
    }

    // ===== 4.1 适配器与解析（3 个） =====

    pub fn list_adapters(&self) -> Result<Vec<AdapterInfo>, ApiError> {
        Ok(self.registry.list())
    }

    pub fn detect_source(
        &self,
        input: SourceInputDto,
    ) -> Result<Vec<core_types::DetectionDto>, ApiError> {
        let (detections, _winner) = self.registry.run_detect(&input);
        Ok(detections)
    }

    /// 同步执行解析（含编译）；在 Tauri command 中由 `spawn_blocking` 闭包直接调用，
    /// 因此闭包第一行的 `CancelFlagGuard` 满足契约 2.2 的预取消与自动清理协议。
    pub fn parse_source(
        &self,
        input: SourceInputDto,
        adapter_id: Option<String>,
        options: ParseOptionsDto,
    ) -> Result<ParseOutcomeDto, ApiError> {
        let _guard = CancelFlagGuard::new(options.request_id.clone());
        let chosen_id = match adapter_id.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => {
                if self.registry.get(id).is_none() {
                    return Err(ApiError::new(
                        codes::ADAPTER_UNKNOWN,
                        format!(
                            "未知的适配器 id：`{id}`（仅支持 xmbc.simkeys 与 ghub.lua.static）"
                        ),
                    ));
                }
                id.to_string()
            }
            _ => {
                let (_detections, winner) = self.registry.run_detect(&input);
                match winner {
                    Some(w) => w,
                    None => {
                        let (dtos, _) = self.registry.run_detect(&input);
                        let top = dtos.iter().max_by(|a, b| {
                            a.confidence
                                .cmp(&b.confidence)
                                .then_with(|| b.adapter_id.cmp(&a.adapter_id))
                        });
                        let (fallback_id, fallback_ver) = match top {
                            Some(t) => (
                                t.adapter_id.clone(),
                                self.registry
                                    .get(&t.adapter_id)
                                    .map(|a| a.version().to_string())
                                    .unwrap_or_else(|| "1.0.0".to_string()),
                            ),
                            None => (String::new(), "1.0.0".to_string()),
                        };
                        return Ok(ParseOutcomeDto {
                            adapter_id: fallback_id,
                            adapter_version: fallback_ver,
                            candidates: Vec::new(),
                            diagnostics: vec![Diagnostic::info(
                                codes::ADAPTER_SELECTION_REQUIRED,
                                "输入特征不足以自动确定来源格式，请手动选择 XMBC 或 G HUB Lua 适配器后重新解析",
                            )],
                            enable_primary_mouse_button_events: None,
                            skipped_branches: Vec::new(),
                        });
                    }
                }
            }
        };
        let Some(adapter) = self.registry.get(&chosen_id) else {
            return Err(ApiError::new(
                codes::ADAPTER_UNKNOWN,
                format!("适配器 `{chosen_id}` 未注册"),
            ));
        };
        let mut outcome = adapter.parse(&input, &options);
        if core_types::is_cancelled_outcome(&outcome) {
            return Err(ApiError::from_diagnostics(outcome.diagnostics));
        }
        for cand in &mut outcome.candidates {
            if !cand.has_errors() && cand.execution_mode == ExecutionMode::StaticIr {
                let exp = export_xmbc(&cand.program);
                cand.xmbc_preview = ExportPreviewStatus::from_export(&exp);
            }
        }
        Ok(outcome)
    }

    // ===== 4.2 宏库（10 个） =====

    pub fn list_macros(&self) -> Result<Vec<MacroSummaryDto>, ApiError> {
        let st = lock_or_poison(&self.shared_config);
        let mut list: Vec<MacroSummaryDto> = st
            .config
            .macros
            .values()
            .map(|m| {
                MacroSummaryDto::from_macro(m, profile_store::reference_count(&st.config, &m.id))
            })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        Ok(list)
    }

    pub fn get_macro(&self, id: String) -> Result<MacroDetailDto, ApiError> {
        let st = lock_or_poison(&self.shared_config);
        let m =
            st.config.macros.get(&id).ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
        Ok(MacroDetailDto::from_macro(m, &st.config.profiles))
    }

    pub fn save_macro_candidate(
        &self,
        req: SaveCandidateRequest,
    ) -> Result<MacroDetailDto, ApiError> {
        let list = self.save_macro_candidates(SaveCandidatesRequest {
            input: req.input,
            adapter_id: req.adapter_id,
            options: req.options,
            items: vec![req.item],
        })?;
        list.into_iter()
            .next()
            .ok_or_else(|| ApiError::new(codes::CANDIDATE_BLOCKED, "未生成任何宏候选"))
    }

    pub fn save_macro_candidates(
        &self,
        req: SaveCandidatesRequest,
    ) -> Result<Vec<MacroDetailDto>, ApiError> {
        if req.items.is_empty() {
            return Err(err_invalid("批量导入候选列表 items 不能为空"));
        }
        self.ensure_writable()?;
        let adapter = self.registry.get(&req.adapter_id).ok_or_else(|| {
            ApiError::new(
                codes::ADAPTER_UNKNOWN,
                format!("未知适配器 id：`{}`", req.adapter_id),
            )
        })?;
        let _guard = CancelFlagGuard::new(req.options.request_id.clone());
        let outcome = adapter.parse(&req.input, &req.options);
        if core_types::is_cancelled_outcome(&outcome) {
            return Err(ApiError::from_diagnostics(outcome.diagnostics));
        }

        // 预检全部候选（无 Error 且通过 ProgramValidator）后才进入写事务，确保多选原子导入。
        let launch_settings = lock_or_poison(&self.shared_config).config.settings.clone();
        let mut resolved = Vec::with_capacity(req.items.len());
        for item in &req.items {
            let cand = outcome
                .candidates
                .iter()
                .find(|c| c.candidate_key == item.candidate_key);
            let Some(cand) = cand else {
                return Err(ApiError::new(
                    codes::CANDIDATE_BLOCKED,
                    format!(
                        "未找到候选 `{}`（可能未解析出该分支或解析失败）",
                        item.candidate_key
                    ),
                )
                .with_details(serde_json::json!({ "diagnostics": outcome.diagnostics })));
            };
            if cand.has_errors() || outcome.has_global_errors() {
                let diags = cand
                    .diagnostics
                    .iter()
                    .chain(outcome.diagnostics.iter())
                    .cloned()
                    .collect::<Vec<_>>();
                return Err(ApiError::new(
                    codes::CANDIDATE_BLOCKED,
                    format!("候选 `{}` 包含阻塞错误，拒绝导入", cand.candidate_key),
                )
                .with_details(serde_json::json!({ "diagnostics": diags })));
            }
            if cand.execution_mode == ExecutionMode::StaticIr {
                if let Err(ir_errs) = ProgramValidator::validate(&cand.program) {
                    return Err(ApiError::from_diagnostics(ir_errs));
                }
            }
            // V1.2：含 launch_app 的候选必须已完成显式授权，否则整批拒绝（含 Warning 不足以放行）。
            ensure_external_launch_authorized(&cand.program, &launch_settings)?;
            let desired_name = item
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| cand.suggested_name.trim());
            let final_name = if desired_name.is_empty() {
                "导入的宏".to_string()
            } else {
                validate_name(desired_name, "宏名称")?
            };
            resolved.push((cand.clone(), final_name));
        }

        let source_kind = match adapter.id() {
            source_xmbc::ADAPTER_ID => MacroSourceKind::Xmbc,
            source_ghub_lua::ADAPTER_ID => MacroSourceKind::GhubLua,
            _ => MacroSourceKind::Manual,
        };
        let (built, committed_cfg) = self.mutate_config(|draft| {
            if draft.macros.len().saturating_add(resolved.len()) > MAX_MACROS {
                return Err(ApiError::new(
                    codes::MACRO_LIMIT_EXCEEDED,
                    format!("宏库数量将超过上限 {MAX_MACROS} 个"),
                ));
            }
            let now = now_iso8601();
            let mut defs = Vec::with_capacity(resolved.len());
            for (cand, final_name) in &resolved {
                let ghub_map = if source_kind == MacroSourceKind::GhubLua {
                    Some(
                        req.options
                            .ghub_action_button_map
                            .clone()
                            .unwrap_or_else(|| draft.settings.ghub_action_button_map.clone()),
                    )
                } else {
                    req.options.ghub_action_button_map.clone()
                };
                let m = MacroDefinition {
                    id: profile_store::new_entity_id(),
                    name: final_name.clone(),
                    notes: String::new(),
                    revision: 1,
                    ir_version: core_types::IR_VERSION,
                    origin: OriginMetadata {
                        adapter_id: adapter.id().to_string(),
                        adapter_version: adapter.version().to_string(),
                        source_kind,
                        source_app: req.input.declared_source_app.clone(),
                        source_app_version: req.input.declared_source_version.clone(),
                        source_hash: source_sha256_hex(&req.input.text),
                        imported_at: now.clone(),
                        downgrade_notes: cand.downgrade_notes.clone(),
                        ghub_action_map: ghub_map,
                    },
                    trigger_hint: cand.trigger_hint.clone(),
                    defaults: MacroDefaults {
                        click_hold_ms: draft.settings.click_hold_ms,
                    },
                    program: cand.program.clone(),
                    source_text: Some(req.input.text.clone()),
                    execution_mode: cand.execution_mode,
                    recording: None,
                };
                defs.push(m);
            }
            for m in &defs {
                draft.macros.insert(m.id.clone(), m.clone());
            }
            Ok(defs)
        })?;

        let dtos = built
            .iter()
            .filter_map(|m| {
                committed_cfg
                    .macros
                    .get(&m.id)
                    .map(|cm| MacroDetailDto::from_macro(cm, &committed_cfg.profiles))
            })
            .collect::<Vec<_>>();
        if dtos.len() != resolved.len() {
            return Err(ApiError::new(
                codes::CONFIG_IO_FAILED,
                "宏保存后读取详情不一致",
            ));
        }
        self.log_hub.info(format!(
            "已导入 {} 个宏候选到宏库（未自动绑定、未自动运行）",
            dtos.len()
        ));
        Ok(dtos)
    }

    pub fn apply_macro_ir_draft(
        &self,
        id: String,
        draft_ir: serde_json::Value,
    ) -> Result<MacroDetailDto, ApiError> {
        let program = IrProgram::from_json_value(draft_ir).map_err(ApiError::from)?;
        if let Err(errs) = ProgramValidator::validate(&program) {
            return Err(ApiError::from_diagnostics(errs));
        }
        {
            let launch_settings = lock_or_poison(&self.shared_config).config.settings.clone();
            ensure_external_launch_authorized(&program, &launch_settings)?;
        }
        let (_val, committed) = self.mutate_config(|draft| {
            let m = draft.macros.get_mut(&id).ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
            if m.execution_mode == ExecutionMode::LuaRuntime {
                return Err(err_invalid(
                    "沙箱运行时脚本按事件动态执行，不支持静态 IR 步骤编辑",
                ));
            }
            m.program = program.clone();
            m.revision = m.revision.saturating_add(1);
            Ok(())
        })?;
        self.reload_engine_routing(&committed)?;
        let st = lock_or_poison(&self.shared_config);
        st.config
            .macros
            .get(&id)
            .map(|m| MacroDetailDto::from_macro(m, &st.config.profiles))
            .ok_or_else(|| ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在")))
    }

    pub fn recompile_macro_from_xmbc(
        &self,
        id: String,
        source: String,
    ) -> Result<MacroDetailDto, ApiError> {
        check_source_text_size(&source).map_err(ApiError::from)?;
        let adapter = XmbcAdapter::new();
        let options = ParseOptions::default();
        let _guard = CancelFlagGuard::new(None);
        let outcome = adapter.parse(
            &SourceInput {
                text: source.clone(),
                file_name: None,
                declared_source_app: None,
                declared_source_version: None,
            },
            &options,
        );
        if outcome.has_global_errors() {
            return Err(ApiError::from_diagnostics(outcome.diagnostics));
        }
        let cand = outcome
            .candidates
            .iter()
            .find(|c| c.candidate_key == "xmbc:main")
            .or_else(|| outcome.candidates.first())
            .ok_or_else(|| {
                ApiError::new(
                    codes::CANDIDATE_BLOCKED,
                    "XMBC 重编译未产生任何候选动作，保留原宏不变",
                )
            })?;
        let new_program = cand.program.clone();
        let downgrade_notes = cand.downgrade_notes.clone();
        {
            let launch_settings = lock_or_poison(&self.shared_config).config.settings.clone();
            ensure_external_launch_authorized(&new_program, &launch_settings)?;
        }
        let (_v, committed) = self.mutate_config(|draft| {
            let m = draft.macros.get_mut(&id).ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
            if m.execution_mode == ExecutionMode::LuaRuntime {
                return Err(err_invalid(
                    "沙箱运行时脚本不支持用 XMBC 文本重编译（请编辑 Lua 原文）",
                ));
            }
            m.program = new_program.clone();
            m.source_text = Some(source.clone());
            m.revision = m.revision.saturating_add(1);
            m.origin.source_hash = source_sha256_hex(&source);
            m.origin.imported_at = now_iso8601();
            m.origin.downgrade_notes = downgrade_notes;
            Ok(())
        })?;
        self.reload_engine_routing(&committed)?;
        let st = lock_or_poison(&self.shared_config);
        st.config
            .macros
            .get(&id)
            .map(|m| MacroDetailDto::from_macro(m, &st.config.profiles))
            .ok_or_else(|| ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在")))
    }

    pub fn duplicate_macro(
        &self,
        id: String,
        new_name: Option<String>,
    ) -> Result<MacroDetailDto, ApiError> {
        let desired_name = new_name.and_then(|s| {
            let t = s.trim().to_string();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        });
        if let Some(n) = &desired_name {
            validate_name(n, "宏名称")?;
        }
        let (new_id, _committed) = self.mutate_config(|draft| {
            if draft.macros.len() >= MAX_MACROS {
                return Err(ApiError::new(
                    codes::MACRO_LIMIT_EXCEEDED,
                    format!("宏库已达上限 {MAX_MACROS}"),
                ));
            }
            let source = draft.macros.get(&id).cloned().ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
            let new_id = profile_store::new_entity_id();
            let mut copy = source;
            copy.id = new_id.clone();
            copy.name = desired_name.unwrap_or_else(|| format!("{} 副本", copy.name));
            copy.revision = 1;
            draft.macros.insert(new_id.clone(), copy.clone());
            Ok(new_id)
        })?;
        self.get_macro(new_id)
    }

    pub fn rename_macro(&self, id: String, name: String) -> Result<MacroDetailDto, ApiError> {
        let clean_name = validate_name(&name, "宏名称")?;
        let (_v, committed) = self.mutate_config(|draft| {
            let m = draft.macros.get_mut(&id).ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
            m.name = clean_name;
            Ok(())
        })?;
        self.reload_engine_routing(&committed)?;
        self.get_macro(id)
    }

    pub fn delete_macro(&self, id: String, unbind_references: bool) -> Result<(), ApiError> {
        let (_v, committed) = self.mutate_config(|draft| {
            if !draft.macros.contains_key(&id) {
                return Err(ApiError::new(
                    codes::MACRO_NOT_FOUND,
                    format!("宏 `{id}` 不存在"),
                ));
            }
            let refs = draft.macro_references(&id);
            if !refs.is_empty() && !unbind_references {
                let details = serde_json::json!({ "references": refs });
                return Err(ApiError::new(
                    codes::MACRO_IN_USE,
                    format!(
                        "宏 `{id}` 正被 {} 条绑定引用，需先解绑或确认同时解除引用",
                        refs.len()
                    ),
                )
                .with_details(details));
            }
            draft.macros.remove(&id);
            if unbind_references {
                draft.remove_macro_references(&id);
            }
            Ok(())
        })?;
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "方案/绑定/配置变更",
        );
        self.reload_engine_routing(&committed)?;
        self.clear_hook_suppression();
        self.runtime_manager.sync_active_profile();
        Ok(())
    }

    pub fn export_macro_xmbc(&self, id: String) -> Result<ExportXmbcDto, ApiError> {
        let st = lock_or_poison(&self.shared_config);
        let m =
            st.config.macros.get(&id).ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
        if m.execution_mode == ExecutionMode::LuaRuntime {
            return Ok(ExportXmbcDto {
                macro_id: m.id.clone(),
                ok: false,
                text: None,
                byte_length: 0,
                diagnostics: vec![Diagnostic::error(
                    codes::XMBC_EXPORT_UNSUPPORTED,
                    "沙箱运行时脚本（Lua 5.1）按事件动态执行，不是固定线性指令，无法导出为 XMBC 文本",
                )],
                message: Some(
                    "沙箱运行时脚本不支持 XMBC 导出/静态步骤编辑（由隔离 Lua 运行时执行）".to_string(),
                ),
            });
        }
        let result = export_xmbc(&m.program);
        Ok(ExportXmbcDto::from_result(&m.id, &result))
    }

    // ===== 4.3 方案与绑定（10 个） =====

    pub fn list_profiles(&self) -> Result<ProfilesStateDto, ApiError> {
        let st = lock_or_poison(&self.shared_config);
        let runtime_master = self.status_arcswap.load_full().master_enabled;
        Ok(st.profiles_dto(runtime_master))
    }

    pub fn create_profile(
        &self,
        name: String,
        copy_from_id: Option<String>,
    ) -> Result<Profile, ApiError> {
        let (_p, _cfg) = self.mutate_config(|draft| {
            if draft.profiles.len() >= MAX_PROFILES {
                return Err(ApiError::new(
                    codes::PROFILE_LIMIT_EXCEEDED,
                    format!("方案数量已达上限 {MAX_PROFILES} 套"),
                ));
            }
            let existing_names: Vec<String> =
                draft.profiles.iter().map(|p| p.name.clone()).collect();
            let fallback = format!("未命名方案 {}", draft.profiles.len() + 1);
            let final_name = unique_name(&existing_names, name.trim(), &fallback);
            let max_order = draft
                .profiles
                .iter()
                .map(|p| p.order)
                .max()
                .unwrap_or(0)
                .max(0);
            let now = now_iso8601();
            let new_id = profile_store::new_entity_id();
            let profile = if let Some(src_id) = &copy_from_id {
                let src = draft
                    .profiles
                    .iter()
                    .find(|p| &p.id == src_id)
                    .cloned()
                    .ok_or_else(|| {
                        ApiError::new(
                            codes::PROFILE_NOT_FOUND,
                            format!("源方案 `{src_id}` 不存在"),
                        )
                    })?;
                let new_bids: Vec<String> = src
                    .bindings
                    .iter()
                    .chain(src.layers.iter().flat_map(|l| l.bindings.iter()))
                    .map(|_| profile_store::new_entity_id())
                    .collect();
                let new_lids: Vec<String> = src
                    .layers
                    .iter()
                    .map(|_| profile_store::new_entity_id())
                    .collect();
                src.duplicated(new_id, final_name, new_bids, new_lids, &now, max_order + 1)
            } else {
                Profile {
                    id: new_id,
                    name: final_name,
                    notes: String::new(),
                    order: max_order + 1,
                    bindings: Vec::new(),
                    created_at: now.clone(),
                    updated_at: now,
                    auto_switch_rule: core_types::ProfileAutoSwitchRule::default(),
                    layers: Vec::new(),
                }
            };
            draft.profiles.push(profile.clone());
            Ok(profile)
        })?;
        Ok(_p)
    }

    pub fn rename_profile(
        &self,
        id: String,
        name: String,
        notes: String,
    ) -> Result<Profile, ApiError> {
        if name.trim().is_empty() {
            return Err(err_invalid("方案名称不能为空"));
        }
        if name.trim().chars().count() > MAX_NAME_CHARS {
            return Err(err_invalid(format!(
                "方案名称长度不能超过 {MAX_NAME_CHARS} 个字符"
            )));
        }
        let (updated, _cfg) = self.mutate_config(|draft| {
            let other_names: Vec<String> = draft
                .profiles
                .iter()
                .filter(|p| p.id != id)
                .map(|p| p.name.clone())
                .collect();
            let final_name = unique_name(&other_names, name.trim(), "未命名方案");
            let p = draft
                .profiles
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or_else(|| {
                    ApiError::new(codes::PROFILE_NOT_FOUND, format!("方案 `{id}` 不存在"))
                })?;
            p.name = final_name;
            p.notes = notes;
            p.updated_at = now_iso8601();
            Ok(p.clone())
        })?;
        self.reload_engine_routing(&_cfg)?;
        Ok(updated)
    }

    pub fn delete_profile(&self, id: String) -> Result<ProfilesStateDto, ApiError> {
        let ((active_changed, switched_target), committed_cfg) = self.mutate_config(|draft| {
            if !draft.profiles.iter().any(|p| p.id == id) {
                return Err(ApiError::new(
                    codes::PROFILE_NOT_FOUND,
                    format!("方案 `{id}` 不存在"),
                ));
            }
            if draft.profiles.len() <= 1 {
                return Err(ApiError::new(
                    codes::PROFILE_MIN_REQUIRED,
                    "至少需要保留 1 套方案，不能删除最后一套",
                ));
            }
            draft.profiles.retain(|p| p.id != id);
            for (idx, p) in draft.profiles.iter_mut().enumerate() {
                p.order = idx as i32;
            }
            let mut target_to_switch: Option<String> = None;
            let active_changed = draft.active_profile_id == id;
            if active_changed {
                let first_id = draft
                    .profiles
                    .iter()
                    .min_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)))
                    .map(|p| p.id.clone());
                if let Some(fid) = first_id {
                    draft.active_profile_id = fid.clone();
                    target_to_switch = Some(fid);
                }
            }
            Ok((active_changed, target_to_switch))
        })?;

        if let Some(target_id) = switched_target.as_deref() {
            let status_master = self.status_arcswap.load_full().master_enabled;
            let routing = {
                let st = lock_or_poison(&self.shared_config);
                st.profile_by_id(target_id)
                    .map(|p| st.build_routing(p, 0, status_master).0)
            };
            if let Some(routing) = routing {
                // V1.2 验收修复：删除方案触发自动切换时同样让旧方案入队的外部启动请求失效。
                self.external_launch_queue.invalidate();
                send_ctrl_and_wait(
                    &self.ctrl_tx,
                    &self.timer,
                    EngineControlCommand::ApplyProfileSwitch {
                        routing,
                        source: ProfileSwitchSource::Ui,
                    },
                    true,
                )?;
            }
        } else if active_changed {
            // 保底：配置激活项未变但引擎仍指向被删项时同步刷新
            self.reload_engine_routing(&committed_cfg)?;
        }
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "删除方案",
        );
        self.clear_hook_suppression();
        if switched_target.is_some() {
            self.runtime_manager.on_profile_switched();
        } else {
            self.runtime_manager.sync_active_profile();
        }
        self.list_profiles()
    }

    pub fn reorder_profiles(&self, ordered_ids: Vec<String>) -> Result<ProfilesStateDto, ApiError> {
        let (_v, _cfg) = self.mutate_config(|draft| {
            let existing: HashSet<&str> = draft.profiles.iter().map(|p| p.id.as_str()).collect();
            let given: HashSet<&str> = ordered_ids.iter().map(String::as_str).collect();
            if ordered_ids.len() != draft.profiles.len() || existing != given {
                return Err(err_invalid(
                    "orderedIds 必须与当前全部方案 ID 完全一致（不允许缺漏或重复）",
                ));
            }
            let rank: HashMap<&str, usize> = ordered_ids
                .iter()
                .enumerate()
                .map(|(i, s)| (s.as_str(), i))
                .collect();
            draft
                .profiles
                .sort_by_key(|p| rank.get(p.id.as_str()).copied().unwrap_or(usize::MAX));
            for (idx, p) in draft.profiles.iter_mut().enumerate() {
                p.order = idx as i32;
            }
            Ok(())
        })?;
        self.list_profiles()
    }

    pub fn upsert_binding(
        &self,
        profile_id: String,
        binding: Binding,
    ) -> Result<Profile, ApiError> {
        self.upsert_binding_scoped(profile_id, None, binding)
    }

    /// 阶段 4：绑定写入支持可选临时层作用域（`layer_id = None` 表示基础层绑定）。
    pub fn upsert_binding_scoped(
        &self,
        profile_id: String,
        layer_id: Option<String>,
        binding: Binding,
    ) -> Result<Profile, ApiError> {
        let b_errs = filter_error_diags(binding.validate());
        if !b_errs.is_empty() {
            return Err(ApiError::from_diagnostics(b_errs));
        }
        {
            let st = lock_or_poison(&self.shared_config);
            let missing: Vec<&str> = binding
                .required_macro_ids()
                .into_iter()
                .filter(|mid| !st.config.macros.contains_key(*mid))
                .collect();
            if !missing.is_empty() {
                return Err(ApiError::new(
                    codes::MACRO_NOT_FOUND,
                    format!("绑定引用的宏不存在：{}", missing.join(", ")),
                ));
            }
            if let Some(lookup) = binding.trigger.keyboard_lookup_key() {
                let conflicts = filter_error_diags(find_hotkey_conflicts(
                    &st.config.settings.hotkeys,
                    &[lookup],
                ));
                if !conflicts.is_empty() {
                    return Err(ApiError::from_diagnostics(conflicts));
                }
            }
        }

        let (updated, committed) = self.mutate_config(|draft| {
            let p = draft
                .profiles
                .iter_mut()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::PROFILE_NOT_FOUND,
                        format!("方案 `{profile_id}` 不存在"),
                    )
                })?;
            let profile_name = p.name.clone();
            let layer_idx = match layer_id.as_deref() {
                Some(lid) => Some(p.layers.iter().position(|l| l.id == lid).ok_or_else(|| {
                    ApiError::new(
                        codes::LAYER_NOT_FOUND,
                        format!("方案 `{profile_name}` 中临时层 `{lid}` 不存在"),
                    )
                })?),
                None => None,
            };
            let (scope_label, bindings) = match layer_idx {
                Some(idx) => {
                    let layer = &mut p.layers[idx];
                    (
                        format!("方案 `{profile_name}` 临时层「{}」", layer.name),
                        &mut layer.bindings,
                    )
                }
                None => (format!("方案 `{profile_name}`"), &mut p.bindings),
            };
            let key = binding.trigger.equivalence_key();
            if let Some(key) = key {
                if bindings
                    .iter()
                    .any(|b| b.id != binding.id && b.trigger.equivalence_key() == Some(key))
                {
                    return Err(ApiError::new(
                        codes::BINDING_TRIGGER_CONFLICT,
                        format!(
                            "{scope_label} 中触发器 `{}` 已被其他绑定占用",
                            binding.trigger.display_label()
                        ),
                    ));
                }
            }
            if let Some(existing) = bindings.iter_mut().find(|b| b.id == binding.id) {
                *existing = binding.clone();
            } else {
                if bindings.len() >= MAX_BINDINGS_PER_PROFILE {
                    return Err(ApiError::new(
                        codes::BINDING_LIMIT_EXCEEDED,
                        format!("{scope_label} 绑定数已达上限 {MAX_BINDINGS_PER_PROFILE}"),
                    ));
                }
                bindings.push(binding.clone());
            }
            let now = now_iso8601();
            if let Some(idx) = layer_idx {
                p.layers[idx].updated_at = now.clone();
            }
            p.updated_at = now;
            Ok(p.clone())
        })?;
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "方案/绑定/配置变更",
        );
        self.reload_engine_routing(&committed)?;
        self.clear_hook_suppression();
        self.runtime_manager.sync_active_profile();
        Ok(updated)
    }

    pub fn remove_binding(
        &self,
        profile_id: String,
        binding_id: String,
    ) -> Result<Profile, ApiError> {
        self.remove_binding_scoped(profile_id, None, binding_id)
    }

    /// 阶段 4：删除绑定支持可选临时层作用域（`layer_id = None` 表示基础层绑定）。
    pub fn remove_binding_scoped(
        &self,
        profile_id: String,
        layer_id: Option<String>,
        binding_id: String,
    ) -> Result<Profile, ApiError> {
        let (updated, committed) = self.mutate_config(|draft| {
            let p = draft
                .profiles
                .iter_mut()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::PROFILE_NOT_FOUND,
                        format!("方案 `{profile_id}` 不存在"),
                    )
                })?;
            let profile_name = p.name.clone();
            let layer_idx = match layer_id.as_deref() {
                Some(lid) => Some(p.layers.iter().position(|l| l.id == lid).ok_or_else(|| {
                    ApiError::new(
                        codes::LAYER_NOT_FOUND,
                        format!("方案 `{profile_name}` 中临时层 `{lid}` 不存在"),
                    )
                })?),
                None => None,
            };
            let (scope_label, bindings) = match layer_idx {
                Some(idx) => {
                    let layer = &mut p.layers[idx];
                    (
                        format!("方案 `{profile_name}` 临时层「{}」", layer.name),
                        &mut layer.bindings,
                    )
                }
                None => (format!("方案 `{profile_name}`"), &mut p.bindings),
            };
            if !bindings.iter().any(|b| b.id == binding_id) {
                return Err(ApiError::new(
                    codes::BINDING_NOT_FOUND,
                    format!("{scope_label} 中绑定 `{binding_id}` 不存在"),
                ));
            }
            bindings.retain(|b| b.id != binding_id);
            let now = now_iso8601();
            if let Some(idx) = layer_idx {
                p.layers[idx].updated_at = now.clone();
            }
            p.updated_at = now;
            Ok(p.clone())
        })?;
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "方案/绑定/配置变更",
        );
        self.reload_engine_routing(&committed)?;
        self.clear_hook_suppression();
        self.runtime_manager.sync_active_profile();
        Ok(updated)
    }

    // ===== 阶段 4：按住临时层（Fn 层）CRUD =====

    pub fn create_profile_layer(
        &self,
        profile_id: String,
        name: String,
        hold_trigger: TriggerSpec,
    ) -> Result<Profile, ApiError> {
        let layer_name = validate_layer_name(&name)?;
        let button = validate_layer_hold_trigger(&hold_trigger)?;
        let (updated, committed) = self.mutate_config(|draft| {
            let p = draft
                .profiles
                .iter_mut()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::PROFILE_NOT_FOUND,
                        format!("方案 `{profile_id}` 不存在"),
                    )
                })?;
            if p.layers.len() >= MAX_LAYERS_PER_PROFILE {
                return Err(err_invalid(format!(
                    "方案 `{}` 临时层数量已达上限 {MAX_LAYERS_PER_PROFILE}",
                    p.name
                )));
            }
            if p.layers.iter().any(|l| l.name.trim() == layer_name) {
                return Err(err_invalid(format!(
                    "方案 `{}` 已存在同名临时层「{layer_name}」",
                    p.name
                )));
            }
            if let Some(reason) = layer_hold_trigger_conflict(p, None, button) {
                return Err(ApiError::new(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!("层触发键不可用：{reason}"),
                ));
            }
            let now = now_iso8601();
            p.layers.push(ProfileLayer {
                id: profile_store::new_entity_id(),
                name: layer_name,
                hold_trigger,
                bindings: Vec::new(),
                created_at: now.clone(),
                updated_at: now.clone(),
            });
            p.updated_at = now;
            Ok(p.clone())
        })?;
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "方案/绑定/配置变更",
        );
        self.reload_engine_routing(&committed)?;
        self.clear_hook_suppression();
        self.runtime_manager.sync_active_profile();
        Ok(updated)
    }

    pub fn update_profile_layer(
        &self,
        profile_id: String,
        layer_id: String,
        name: String,
        hold_trigger: TriggerSpec,
    ) -> Result<Profile, ApiError> {
        let layer_name = validate_layer_name(&name)?;
        let button = validate_layer_hold_trigger(&hold_trigger)?;
        let (updated, committed) = self.mutate_config(|draft| {
            let p = draft
                .profiles
                .iter_mut()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::PROFILE_NOT_FOUND,
                        format!("方案 `{profile_id}` 不存在"),
                    )
                })?;
            let idx = p
                .layers
                .iter()
                .position(|l| l.id == layer_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::LAYER_NOT_FOUND,
                        format!("方案 `{}` 中临时层 `{layer_id}` 不存在", p.name),
                    )
                })?;
            if p.layers
                .iter()
                .enumerate()
                .any(|(i, l)| i != idx && l.name.trim() == layer_name)
            {
                return Err(err_invalid(format!(
                    "方案 `{}` 已存在同名临时层「{layer_name}」",
                    p.name
                )));
            }
            if let Some(reason) = layer_hold_trigger_conflict(p, Some(&layer_id), button) {
                return Err(ApiError::new(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!("层触发键不可用：{reason}"),
                ));
            }
            let now = now_iso8601();
            let layer = &mut p.layers[idx];
            layer.name = layer_name;
            layer.hold_trigger = hold_trigger;
            layer.updated_at = now.clone();
            p.updated_at = now;
            Ok(p.clone())
        })?;
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "方案/绑定/配置变更",
        );
        self.reload_engine_routing(&committed)?;
        self.clear_hook_suppression();
        self.runtime_manager.sync_active_profile();
        Ok(updated)
    }

    pub fn delete_profile_layer(
        &self,
        profile_id: String,
        layer_id: String,
    ) -> Result<Profile, ApiError> {
        let (updated, committed) = self.mutate_config(|draft| {
            let p = draft
                .profiles
                .iter_mut()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::PROFILE_NOT_FOUND,
                        format!("方案 `{profile_id}` 不存在"),
                    )
                })?;
            let idx = p
                .layers
                .iter()
                .position(|l| l.id == layer_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::LAYER_NOT_FOUND,
                        format!("方案 `{}` 中临时层 `{layer_id}` 不存在", p.name),
                    )
                })?;
            p.layers.remove(idx);
            p.updated_at = now_iso8601();
            Ok(p.clone())
        })?;
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "方案/绑定/配置变更",
        );
        self.reload_engine_routing(&committed)?;
        self.clear_hook_suppression();
        self.runtime_manager.sync_active_profile();
        Ok(updated)
    }

    pub fn switch_profile(&self, id: String) -> Result<EngineStatusDto, ApiError> {
        self.switch_profile_with_source(&id, ProfileSwitchSource::Ui)
    }

    pub fn switch_profile_with_source(
        &self,
        id: &str,
        source: ProfileSwitchSource,
    ) -> Result<EngineStatusDto, ApiError> {
        let _op = lock_or_poison(&self.op_lock);
        // 手动切换期间持有自动切换评估锁：防止评估线程在「引擎已切到新方案但手动锁定尚未写入」
        // 的窗口内按旧前台进程反向切回（与 auto_switch_evaluate_once 串行化）。
        let _manual_eval_guard = (source != ProfileSwitchSource::Auto)
            .then(|| lock_or_poison(&self.auto_switch.eval_lock));
        let routing = {
            let st = lock_or_poison(&self.shared_config);
            let profile = st.profile_by_id(id).ok_or_else(|| {
                ApiError::new(codes::PROFILE_NOT_FOUND, format!("方案 `{id}` 不存在"))
            })?;
            let master = self.status_arcswap.load_full().master_enabled;
            st.build_routing(profile, 0, master).0
        };
        // V1.2 验收修复：切换方案立即让旧方案期间入队的外部启动请求失效。
        self.external_launch_queue.invalidate();
        let status = send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::ApplyProfileSwitch { routing, source },
            true,
        )?;
        self.persist_runtime_flag_best_effort(|c| c.active_profile_id = id.to_string());
        self.force_disable_mouse_identification("切换方案");
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "切换方案",
        );
        self.clear_hook_suppression();
        self.runtime_manager.on_profile_switched();
        let mut status = status;
        if source != ProfileSwitchSource::Auto {
            let minutes = lock_or_poison(&self.shared_config)
                .config
                .settings
                .auto_switch
                .manual_lock_minutes;
            self.auto_switch
                .lock_manual(minutes, self.auto_switch_lock_override);
            self.auto_switch.notify();
            self.timer.wake();
            status.auto_switch_locked = self.auto_switch.is_locked_now();
        }
        Ok(status)
    }

    pub fn switch_profile_relative(&self, delta: i32) -> Result<EngineStatusDto, ApiError> {
        let target_id = {
            let st = lock_or_poison(&self.shared_config);
            let sorted = st.sorted_profiles();
            if sorted.is_empty() {
                return Err(ApiError::new(
                    codes::PROFILE_MIN_REQUIRED,
                    "没有可切换的方案",
                ));
            }
            let cur_active = self.status_arcswap.load_full().active_profile_id.clone();
            let idx = sorted.iter().position(|p| p.id == cur_active).unwrap_or(0) as i64;
            let len = sorted.len() as i64;
            let next = (idx + i64::from(delta)).rem_euclid(len);
            sorted.get(next as usize).map(|p| p.id.clone())
        };
        match target_id {
            Some(id) => self.switch_profile(id),
            None => Err(ApiError::new(
                codes::PROFILE_NOT_FOUND,
                "方案列表为空，无法切换",
            )),
        }
    }

    pub fn set_master_enabled(&self, enabled: bool) -> Result<EngineStatusDto, ApiError> {
        // V1.2 验收修复：关闭总开关/停用立即让已入队的外部启动请求失效。
        if !enabled {
            self.external_launch_queue.invalidate();
        }
        let status = send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::SetMasterEnabled { enabled },
            true,
        )?;
        self.persist_runtime_flag_best_effort(|c| c.master_enabled = enabled);
        self.force_disable_mouse_identification("切换总开关");
        if !enabled {
            cancel_recording_now(
                &self.recorder,
                &self.input_switches,
                &self.hook_handle,
                &self.log_hub,
                "关闭总开关",
            );
        }
        self.clear_hook_suppression();
        // 重新开启总开关（含急停后手动恢复）后重建沙箱运行时会话；关闭时不启动任何会话。
        // sync_active_profile 只投递 StartRuntimeSession 并启动脚本线程，不阻塞 UI/引擎线程。
        if enabled {
            self.runtime_manager.sync_active_profile();
        }
        Ok(status)
    }

    pub fn emergency_stop(&self) -> Result<EngineStatusDto, ApiError> {
        // V1.2 验收修复：急停立即让已入队但未处理的外部程序启动请求失效（工作线程比对代次后拒绝）。
        self.external_launch_queue.invalidate();
        let status = send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::EmergencyStop,
            true,
        )?;
        self.live_test.cancel_active("急停取消了真实测试");
        // 急停延迟敏感：输入已由引擎同步释放，运行标志的磁盘持久化交给后台落盘线程（与热键急停路径一致），
        // 不再在返回前同步 save_to_dir/sync_all 阻塞。
        self.update_runtime_flag_and_flush_async(|c| c.master_enabled = false);
        self.force_disable_mouse_identification("急停");
        cancel_recording_now(
            &self.recorder,
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            "急停",
        );
        self.clear_hook_suppression();
        Ok(status)
    }

    // ===== 4.4 运行控制与监控（8 个） =====

    pub fn get_engine_status(&self) -> Result<EngineStatusDto, ApiError> {
        Ok(self.status_arcswap.load_full().as_ref().clone())
    }

    pub fn list_running_tasks(&self) -> Result<Vec<RunningTaskDto>, ApiError> {
        Ok(self.tasks_arcswap.load_full().as_ref().clone())
    }

    pub fn stop_task(&self, task_id: String) -> Result<(), ApiError> {
        {
            let is_live = lock_or_poison(&self.live_test.inner)
                .current
                .as_ref()
                .map(|r| r.session_id == task_id && r.status == TestSessionStatus::Running)
                .unwrap_or(false);
            if is_live {
                let _ = self.live_test.cancel_active("手动停止真实测试");
            }
        }
        self.runtime_manager.stop_by_task_id(&task_id);
        let _ = send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::StopTask {
                task_id: task_id.clone(),
            },
            true,
        )?;
        // 清理真实测试/自检模拟任务追踪记录
        lock_or_poison(&self.sim_sessions).retain(|(id, _)| id != &task_id);
        self.timer.wake();
        Ok(())
    }

    pub fn dry_run_macro(&self, id: String, skip_delays: bool) -> Result<DryRunTraceDto, ApiError> {
        let (program, hold, execution_mode) = {
            let st = lock_or_poison(&self.shared_config);
            let m = st.config.macros.get(&id).ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
            (
                m.program.clone(),
                st.config.settings.click_hold_ms,
                m.execution_mode,
            )
        };
        if execution_mode == ExecutionMode::LuaRuntime {
            return Ok(DryRunTraceDto {
                macro_id: id,
                skip_delays,
                completed: false,
                truncated: false,
                virtual_duration_ms: 0,
                display_duration_ms: 0,
                elapsed_wall_micros: 0,
                action_count: 0,
                actions: Vec::new(),
                notes: vec![
                    "沙箱运行时脚本按事件动态执行（含状态机/物理按键查询），无法静态 DryRun 推演；请绑定触发键后通过真实触发流程验证".to_string(),
                ],
            });
        }
        let mut trace = engine::dry_run(&program, skip_delays, hold);
        trace.macro_id = id;
        Ok(trace)
    }

    pub fn test_macro_live(
        &self,
        id: String,
        countdown_ms: u32,
    ) -> Result<TestSessionDto, ApiError> {
        if countdown_ms > 10_000 {
            return Err(err_invalid(
                "真实测试倒计时 countdownMs 必须在 0..=10000 范围内",
            ));
        }
        let status = self.get_engine_status()?;
        if status.emergency_stopped || status.run_state == EngineRunState::EmergencyStopped {
            return Err(ApiError::new(
                codes::ENGINE_EMERGENCY_STOPPED,
                "引擎处于急停保护状态，请先手动开启总开关恢复后再发起真实测试",
            ));
        }
        if status.run_state == EngineRunState::RateLimited {
            return Err(ApiError::new(
                codes::ENGINE_RATE_LIMIT_TRIPPED,
                "引擎处于超速率保护停机状态，请先排查宏间隔并手动恢复总开关",
            ));
        }
        if status.run_state == EngineRunState::Faulted {
            return Err(ApiError::new(
                codes::INPUT_SEND_PARTIAL,
                "引擎处于后端故障保护状态，请先恢复总开关",
            ));
        }
        let (program, macro_name) = {
            let st = lock_or_poison(&self.shared_config);
            let m = st.config.macros.get(&id).ok_or_else(|| {
                ApiError::new(codes::MACRO_NOT_FOUND, format!("宏 `{id}` 不存在"))
            })?;
            if m.execution_mode == ExecutionMode::LuaRuntime {
                return Err(err_invalid(
                    "沙箱运行时脚本依赖真实物理按键状态与事件流，不支持静态真实测试倒计时；请绑定触发键后在目标窗口直接验证",
                ));
            }
            let compiled = st
                .compiled
                .get(&id)
                .cloned()
                .or_else(|| CompiledProgram::compile(m.program.clone()).ok());
            match compiled {
                Some(c) => (c, m.name.clone()),
                None => {
                    return Err(ApiError::from_diagnostics(vec![Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        "宏 IR 编译失败，无法执行真实测试",
                    )]))
                }
            }
        };

        if let Some(old_sid) = self
            .live_test
            .cancel_active("新的真实测试已开始，替换旧测试")
        {
            let _ = send_ctrl_no_wait(
                &self.ctrl_tx,
                &self.timer,
                EngineControlCommand::StopTask { task_id: old_sid },
            );
        }
        let session_id = profile_store::new_entity_id();
        let now_us = self.clock.now_micros();
        {
            let mut inner = lock_or_poison(&self.live_test.inner);
            inner.current = Some(LiveTestRecord {
                session_id: session_id.clone(),
                macro_id: id.clone(),
                macro_name,
                countdown_ms,
                status: TestSessionStatus::CountingDown,
                message: None,
                due_micros: now_us.saturating_add(u64::from(countdown_ms).saturating_mul(1_000)),
                program,
            });
        }
        self.live_test.bump_revision();
        self.timer.wake();
        Ok(TestSessionDto {
            session_id,
            macro_id: id,
            countdown_ms,
            status: TestSessionStatus::CountingDown,
            message: None,
        })
    }

    pub fn cancel_live_test(&self, session_id: String) -> Result<(), ApiError> {
        let cancelled = {
            let inner = lock_or_poison(&self.live_test.inner);
            inner.current.as_ref().and_then(|r| {
                if r.session_id == session_id
                    && matches!(
                        r.status,
                        TestSessionStatus::CountingDown | TestSessionStatus::Running
                    )
                {
                    Some(r.status)
                } else {
                    None
                }
            })
        };
        if let Some(prev_status) = cancelled {
            let _ = self.live_test.cancel_active("用户主动取消测试");
            if prev_status == TestSessionStatus::Running {
                send_ctrl_and_wait(
                    &self.ctrl_tx,
                    &self.timer,
                    EngineControlCommand::StopTask {
                        task_id: session_id.clone(),
                    },
                    true,
                )?;
            }
        }
        self.timer.wake();
        Ok(())
    }

    pub fn get_recent_logs(&self, limit: u32) -> Result<Vec<LogEntryDto>, ApiError> {
        Ok(self.log_hub.recent(limit))
    }

    pub fn clear_runtime_logs(&self) -> Result<(), ApiError> {
        self.log_hub.clear();
        Ok(())
    }

    // ===== 4.5 设置、数据与自检（11 个） =====

    pub fn get_settings(&self) -> Result<AppSettings, ApiError> {
        Ok(lock_or_poison(&self.shared_config).config.settings.clone())
    }

    pub fn update_settings(&self, patch: AppSettings) -> Result<AppSettings, ApiError> {
        let _op = lock_or_poison(&self.op_lock);
        let mut draft = {
            let st = lock_or_poison(&self.shared_config);
            if st.read_only {
                return Err(ApiError::new(
                    codes::CONFIG_READ_ONLY,
                    "当前配置处于只读模式，禁止修改全局设置",
                ));
            }
            st.config.clone()
        };
        // V1.2：外部程序启动授权只能通过专用授权命令（两步确认）修改，禁止经 update_settings 绕过。
        if patch.external_launch_enabled != draft.settings.external_launch_enabled
            || patch.external_launch_allowed_paths != draft.settings.external_launch_allowed_paths
        {
            return Err(ApiError::new(
                codes::CONFIG_SCHEMA_INVALID,
                "外部程序启动授权字段（externalLaunchEnabled / externalLaunchAllowedPaths）必须通过 authorize_external_launch、revoke_external_launch 或 set_external_launch_enabled 专用命令修改",
            ));
        }
        let mut diags = filter_error_diags(patch.validate());
        let macro_hotkeys: Vec<core_types::HotkeyLookupKey> = draft
            .profiles
            .iter()
            .flat_map(|p| {
                p.bindings
                    .iter()
                    .filter_map(|b| b.trigger.keyboard_lookup_key())
            })
            .collect();
        diags.extend(filter_error_diags(find_hotkey_conflicts(
            &patch.hotkeys,
            &macro_hotkeys,
        )));
        if !diags.is_empty() {
            return Err(ApiError::from_diagnostics(diags));
        }

        // 阶段 5：开机自启仅在 launchAtStartup 变化时同步写入/移除 HKCU Run 启动项；
        // 失败立即返回明确错误，内存配置与磁盘配置保持旧值（draft 未提交）。
        let old_launch = draft.settings.launch_at_startup;
        let startup_changed = old_launch != patch.launch_at_startup;
        if startup_changed {
            Self::apply_startup_item(self.startup_writer.as_deref(), patch.launch_at_startup)?;
        }

        // 先更新 OS 全局热键（内部失败会尽力恢复旧热键），成功后再原子落盘配置。
        // 热键未变化时跳过 OS 重注册：避免启动时已跳过的冲突热键导致普通设置保存失败。
        let commit_result: Result<(), ApiError> = (|| {
            let current_hotkeys = draft.settings.hotkeys.clone();
            update_os_hotkeys_if_changed(&current_hotkeys, &patch.hotkeys, |hk| {
                let mgr = lock_or_poison(&self.hotkey_mgr);
                match mgr.as_ref() {
                    Some(m) => m.update_hotkeys(hk),
                    None => Ok(()),
                }
            })?;

            draft.settings = patch.clone();
            let errs = filter_error_diags(draft.validate(true));
            if !errs.is_empty() {
                return Err(ApiError::from_diagnostics(errs));
            }
            // 持 persist_lock 同时完成写盘与内存发布，避免后台 flush 在两步之间读取旧配置覆盖新值。
            let _pg = lock_or_poison(&self.persist_lock);
            profile_store::save_to_dir(&self.data_dir, &draft)?;
            let mut st = lock_or_poison(&self.shared_config);
            st.config = draft.clone();
            st.routing_epoch = st.routing_epoch.wrapping_add(1);
            Ok(())
        })();
        if let Err(e) = commit_result {
            // 后续步骤失败时尽力把已改动的系统启动项恢复为旧值。
            if startup_changed {
                let _ = Self::apply_startup_item(self.startup_writer.as_deref(), old_launch);
            }
            return Err(e);
        }
        send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::UpdateSettings {
                settings: patch.clone(),
            },
            true,
        )?;
        self.clear_hook_suppression();
        self.runtime_manager.restart_all();
        self.auto_switch.notify();
        Ok(patch)
    }

    // ===== V1.2 外部程序启动显式授权（独立 IPC 命令，两步确认后端侧） =====

    /// 预检待授权外部程序路径（不落盘、不改开关）：路径必须存在且为普通 `.exe` 非重解析点文件，
    /// 返回规范化完整路径与前端二次确认所需信息。
    pub fn prepare_external_launch_authorization(
        &self,
        path: String,
    ) -> Result<ExternalLaunchAuthorizationPreviewDto, ApiError> {
        let normalized = win_platform::launcher::resolve_existing_exe_path(&path)?;
        let meta = fs::metadata(&normalized).map_err(|e| {
            ApiError::new(
                codes::EXTERNAL_LAUNCH_INVALID_PATH,
                format!("读取外部程序文件信息失败（{normalized}）：{e}"),
            )
        })?;
        let file_name = Path::new(&normalized)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| normalized.clone());
        Ok(ExternalLaunchAuthorizationPreviewDto {
            normalized_path: normalized,
            file_name,
            file_size_bytes: meta.len(),
            warning: "高风险：授权并开启总开关后，任何已保存的宏都可以在不再次确认的情况下启动该程序。仅授权你完全信任且路径固定的 .exe；程序被移动、删除，或在其路径上被替换为符号链接/重解析点等导致规范化路径变化时，运行时将拒绝启动（仅校验路径与文件属性，不校验文件内容哈希）。".to_string(),
        })
    }

    /// 显式授权一个外部程序路径（加入允许列表并原子落盘）；不会自动开启总开关。
    pub fn authorize_external_launch(&self, path: String) -> Result<AppSettings, ApiError> {
        let normalized = win_platform::launcher::resolve_existing_exe_path(&path)?;
        let (settings, _cfg) = self.mutate_config(|draft| {
            let list = &mut draft.settings.external_launch_allowed_paths;
            if !list
                .iter()
                .any(|p| core_types::external_launch_path_eq(p, &normalized))
            {
                if list.len() >= core_types::MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS {
                    return Err(ApiError::new(
                        codes::CONFIG_SCHEMA_INVALID,
                        format!(
                            "外部程序启动允许列表最多 {} 条，请先撤销不再需要的路径",
                            core_types::MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS
                        ),
                    ));
                }
                list.push(normalized.clone());
            }
            Ok(draft.settings.clone())
        })?;
        self.log_hub.info(format!(
            "已显式授权外部程序启动路径：{normalized}（总开关当前{}）",
            if settings.external_launch_enabled {
                "已开启"
            } else {
                "关闭"
            }
        ));
        Ok(settings)
    }

    /// 按规范化路径（大小写不敏感）撤销外部程序启动授权并原子落盘。
    pub fn revoke_external_launch(&self, path: String) -> Result<AppSettings, ApiError> {
        let normalized = win_platform::launcher::validate_launch_path_shape(&path)?;
        let ((settings, removed), _cfg) = self.mutate_config(|draft| {
            let before = draft.settings.external_launch_allowed_paths.len();
            draft
                .settings
                .external_launch_allowed_paths
                .retain(|p| !core_types::external_launch_path_eq(p, &normalized));
            let removed = before != draft.settings.external_launch_allowed_paths.len();
            Ok((draft.settings.clone(), removed))
        })?;
        if removed {
            self.log_hub
                .info(format!("已撤销外部程序启动授权路径：{normalized}"));
        }
        Ok(settings)
    }

    /// 切换外部程序启动总开关并原子落盘（默认关闭；开启不会自动授权任何路径）。
    pub fn set_external_launch_enabled(&self, enabled: bool) -> Result<AppSettings, ApiError> {
        let (settings, _cfg) = self.mutate_config(|draft| {
            draft.settings.external_launch_enabled = enabled;
            Ok(draft.settings.clone())
        })?;
        self.log_hub.info(format!(
            "外部程序启动总开关已{}（已授权路径 {} 条）",
            if enabled { "开启" } else { "关闭" },
            settings.external_launch_allowed_paths.len()
        ));
        Ok(settings)
    }

    /// 阶段 1：保存某方案的「按应用自动切换」规则（进程名/排除路径子串）。
    pub fn update_profile_auto_switch_rule(
        &self,
        profile_id: String,
        rule: ProfileAutoSwitchRule,
    ) -> Result<Profile, ApiError> {
        let rule_errs = filter_error_diags(rule.validate());
        if !rule_errs.is_empty() {
            return Err(ApiError::from_diagnostics(rule_errs));
        }
        let (updated, _cfg) = self.mutate_config(|draft| {
            let p = draft
                .profiles
                .iter_mut()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| {
                    ApiError::new(
                        codes::PROFILE_NOT_FOUND,
                        format!("方案 `{profile_id}` 不存在"),
                    )
                })?;
            p.auto_switch_rule = rule.clone();
            p.updated_at = now_iso8601();
            Ok(p.clone())
        })?;
        Ok(updated)
    }

    /// 等待录制线程处理完此前已投递的全部事件（屏障）。
    fn sync_recorder(&self) {
        let (reply_tx, reply_rx) = crossbeam_channel::bounded::<()>(1);
        if self.recorder_barrier_tx.send(reply_tx).is_err() {
            return;
        }
        let _ = reply_rx.recv_timeout(Duration::from_millis(500));
    }

    /// 阶段 3 V1.1-4：开始按键录制（先进入 3 秒可取消倒计时；忽略注入事件；不会改变总开关/急停状态）。
    pub fn start_recording(
        &self,
        options: Option<RecordingOptionsDto>,
    ) -> Result<RecordingStateDto, ApiError> {
        let opts = RecorderOptions::from_dto(options.as_ref())
            .map_err(|d| ApiError::from_diagnostics(vec![d]))?;
        self.sync_recorder();
        let mut rec = lock_or_poison(&self.recorder);
        if rec.is_active() {
            return Err(err_invalid("已在录制或倒计时中，请先停止当前录制"));
        }
        self.force_disable_mouse_identification("开始按键录制");
        self.clear_hook_suppression();
        let now_ms = self.clock.now_micros() / 1_000;
        rec.start(now_ms, opts);
        // 倒计时与录制阶段都开启录制门控：不触发宏、不吞原键；倒计时期间事件不录入。
        let state = rec.state(now_ms);
        drop(rec);
        sync_recording_gate(&self.input_switches, &self.hook_handle, true);
        self.log_hub.info(format!(
            "已开始按键录制倒计时（{} ms 后自动开始；全局停止热键 {}；合并阈值 {}ms，最大时长 {}ms，最大动作数 {}）",
            crate::recorder::COUNTDOWN_MS,
            crate::recorder::STOP_HOTKEY_LABEL,
            state.merge_gap_ms,
            state.max_duration_ms,
            state.max_actions
        ));
        Ok(state)
    }

    /// 阶段 3 V1.1-4：停止按键录制并返回摘要（达到上限自动停止后也返回摘要）。
    /// 倒计时阶段停止视为取消倒计时：不产生可保存的录制结果。
    pub fn stop_recording(&self) -> Result<RecordingSummaryDto, ApiError> {
        self.sync_recorder();
        let now_ms = self.clock.now_micros() / 1_000;
        let summary = {
            let mut rec = lock_or_poison(&self.recorder);
            rec.stop(now_ms)
                .map_err(|d| ApiError::from_diagnostics(vec![d]))?
        };
        sync_recording_gate(&self.input_switches, &self.hook_handle, false);
        self.log_hub.info(format!(
            "已停止按键录制：{} 个动作 / {} ms（忽略 {} 次，截断={}）",
            summary.action_count, summary.duration_ms, summary.ignored_count, summary.truncated
        ));
        Ok(summary)
    }

    /// 阶段 3 V1.1-4：录制器实时状态（内部推进倒计时/自动停止并同步录制门控）。
    pub fn get_recording_state(&self) -> Result<RecordingStateDto, ApiError> {
        self.sync_recorder();
        let now_ms = self.clock.now_micros() / 1_000;
        let (state, active) = {
            let mut rec = lock_or_poison(&self.recorder);
            let state = rec.state(now_ms);
            (state, rec.is_active())
        };
        sync_recording_gate(&self.input_switches, &self.hook_handle, active);
        Ok(state)
    }

    /// 阶段 3 V1.1-4：保存录制结果为宏（保存成功后清空录制缓冲，防止重复保存）。
    pub fn save_recorded_macro(&self, name: String) -> Result<MacroDetailDto, ApiError> {
        self.sync_recorder();
        let name_trim = name.trim().to_string();
        if name_trim.is_empty() {
            return Err(err_invalid("录制宏名称不能为空"));
        }
        let (program, summary) = {
            let rec = lock_or_poison(&self.recorder);
            if rec.is_active() {
                return Err(err_invalid("请先停止录制后再保存为宏"));
            }
            rec.take_savable().ok_or_else(|| {
                err_invalid("没有可保存的录制内容（请先完成一次录制，空录制不可保存）")
            })?
        };
        let now = now_iso8601();
        let click_hold_ms = lock_or_poison(&self.shared_config)
            .config
            .settings
            .click_hold_ms;
        let program_json = serde_json::to_string(&program).map_err(|e| {
            ApiError::new(codes::CONFIG_IO_FAILED, format!("录制 IR 序列化失败：{e}"))
        })?;
        let source_hash = source_sha256_hex(&program_json);
        let (macro_id, _cfg) = self.mutate_config(|draft| {
            let existing: Vec<String> = draft.macros.values().map(|m| m.name.clone()).collect();
            let macro_name = unique_name(&existing, &name_trim, "录制宏");
            let id = profile_store::new_entity_id();
            let mut notes = format!(
                "按键录制：{} 个动作 / {} ms（忽略 {} 次）",
                summary.action_count, summary.duration_ms, summary.ignored_count
            );
            if summary.truncated {
                notes.push_str("；录制达到上限被截断");
            }
            let mut downgrade_notes = vec![format!(
                "来源：按键录制器（合并阈值 {} ms）",
                summary.merge_gap_ms
            )];
            for w in &summary.warnings {
                downgrade_notes.push(format!("警告：{w}"));
            }
            if summary.ignored_count > 0 {
                downgrade_notes.push(format!("忽略统计：{:?}", summary.ignored_breakdown));
            }
            let m = MacroDefinition {
                id: id.clone(),
                name: macro_name,
                notes,
                revision: 1,
                ir_version: core_types::IR_VERSION,
                origin: OriginMetadata {
                    adapter_id: "recorded".to_string(),
                    adapter_version: "1.0.0".to_string(),
                    source_kind: MacroSourceKind::Recorded,
                    source_app: None,
                    source_app_version: None,
                    source_hash,
                    imported_at: now.clone(),
                    downgrade_notes,
                    ghub_action_map: None,
                },
                trigger_hint: None,
                defaults: MacroDefaults { click_hold_ms },
                program: program.clone(),
                source_text: None,
                execution_mode: ExecutionMode::StaticIr,
                recording: Some(summary.clone()),
            };
            draft.macros.insert(id.clone(), m);
            Ok(id)
        })?;
        {
            let mut rec = lock_or_poison(&self.recorder);
            rec.clear_after_save();
        }
        self.log_hub.info(format!(
            "已保存录制宏 `{name_trim}`：{} 个动作 / {} ms",
            summary.action_count, summary.duration_ms
        ));
        self.get_macro(macro_id)
    }

    /// 阶段 1：按应用自动切换状态快照。
    pub fn get_auto_switch_status(&self) -> Result<AutoSwitchStatusDto, ApiError> {
        let enabled = lock_or_poison(&self.shared_config)
            .config
            .settings
            .auto_switch
            .enabled;
        let (locked, remaining) = self.auto_switch.lock_status_now();
        let state = lock_or_poison(&self.auto_switch.state);
        Ok(AutoSwitchStatusDto {
            enabled,
            locked,
            lock_remaining_sec: remaining,
            current_foreground_process: state.current_foreground_process.clone(),
            matched_profile_id: state.matched_profile_id.clone(),
            last_auto_switch_at: state.last_auto_switch_at.clone(),
        })
    }

    /// 阶段 1：立即解除手动锁定并立刻触发一次重新评估（若命中则切换）。
    pub fn unlock_auto_switch(&self) -> Result<AutoSwitchStatusDto, ApiError> {
        self.auto_switch.clear_lock();
        self.auto_switch.notify();
        self.auto_switch_evaluate_once();
        self.timer.wake();
        self.get_auto_switch_status()
    }

    /// 自动切换单次评估（监听线程与 `unlock_auto_switch` 共用；由 `eval_lock` 串行化）。
    fn auto_switch_evaluate_once(&self) {
        let _eval_guard = lock_or_poison(&self.auto_switch.eval_lock);
        if self.shutdown.load(Ordering::Acquire) {
            return;
        }
        let (profiles, settings, cfg_active_id) = {
            let st = lock_or_poison(&self.shared_config);
            (
                st.config.profiles.clone(),
                st.config.settings.clone(),
                st.config.active_profile_id.clone(),
            )
        };
        // 自动切换关闭时不做任何前台 OS 探测（避免每 250ms 无意义调用前台窗口查询）。
        if !settings.auto_switch.enabled {
            return;
        }
        let active_id = {
            let status = self.status_arcswap.load_full();
            if status.active_profile_id.is_empty() {
                cfg_active_id
            } else {
                status.active_profile_id.clone()
            }
        };

        // 锁定到期清理与日志
        let now = Instant::now();
        let expired = {
            let mut state = lock_or_poison(&self.auto_switch.state);
            match state.manual_lock_until {
                Some(until) if now >= until && !state.lock_forever => {
                    state.manual_lock_until = None;
                    true
                }
                _ => false,
            }
        };
        if expired {
            self.log_hub.info("手动切换锁定已到期，恢复按应用自动切换");
        }

        // 默认方案 id 失效仅 Warning 一次
        let configured_default = settings.auto_switch.default_profile_id.trim();
        if !configured_default.is_empty() && !profiles.iter().any(|p| p.id == configured_default) {
            let mut state = lock_or_poison(&self.auto_switch.state);
            if !state.warned_missing_default {
                state.warned_missing_default = true;
                drop(state);
                self.log_hub.warn(
                    Some(codes::PROFILE_NOT_FOUND),
                    format!(
                        "autoSwitch.defaultProfileId `{configured_default}` 不存在，自动切换将回退到 order 最小的一套方案"
                    ),
                );
            }
        }

        let foreground = self.auto_switch.provider.foreground_app();
        let (locked, _) = self.auto_switch.lock_status_now();
        let matched = matched_profile_id(
            &profiles,
            &settings,
            foreground.as_ref(),
            &self.auto_switch.own_process_name,
        );
        {
            let mut state = lock_or_poison(&self.auto_switch.state);
            state.current_foreground_process = foreground
                .as_ref()
                .map(|f| f.process_name.clone())
                .filter(|s| !s.is_empty());
            state.matched_profile_id = matched;
        }

        let target = core_types::resolve_auto_switch_target(&AutoSwitchContext {
            profiles: &profiles,
            settings: &settings,
            foreground: foreground.as_ref(),
            current_profile_id: &active_id,
            manual_locked: locked,
            own_process_name: &self.auto_switch.own_process_name,
        });
        let Some(target_id) = target else {
            return;
        };
        if target_id == active_id {
            return;
        }
        let routing = {
            let st = lock_or_poison(&self.shared_config);
            let master = self.status_arcswap.load_full().master_enabled;
            st.profile_by_id(&target_id)
                .map(|p| st.build_routing(p, 0, master).0)
        };
        let Some(routing) = routing else {
            return;
        };
        // V1.2 验收修复：自动切换方案同样让旧方案入队的外部启动请求失效。
        self.external_launch_queue.invalidate();
        match send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::ApplyProfileSwitch {
                routing,
                source: ProfileSwitchSource::Auto,
            },
            true,
        ) {
            Ok(_) => {
                let profile_name = profiles
                    .iter()
                    .find(|p| p.id == target_id)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| target_id.clone());
                self.persist_runtime_flag_best_effort(|c| {
                    c.active_profile_id = target_id.clone();
                });
                self.force_disable_mouse_identification("自动切换方案");
                cancel_recording_now(
                    &self.recorder,
                    &self.input_switches,
                    &self.hook_handle,
                    &self.log_hub,
                    "自动切换方案",
                );
                self.clear_hook_suppression();
                self.runtime_manager.on_profile_switched();
                {
                    let mut state = lock_or_poison(&self.auto_switch.state);
                    state.matched_profile_id = Some(target_id.clone());
                    state.last_auto_switch_at = Some(now_iso8601());
                }
                let fg_label = foreground
                    .as_ref()
                    .map(|f| f.process_name.clone())
                    .unwrap_or_default();
                self.log_hub.info(format!(
                    "按前台应用自动切换方案：{fg_label} → 方案「{profile_name}」"
                ));
                self.timer.wake();
            }
            Err(e) => {
                self.log_hub.warn(
                    Some(&e.code),
                    format!("自动切换方案失败（已忽略）：{}", e.message),
                );
            }
        }
    }

    pub fn export_config_bundle(&self, path: String) -> Result<(), ApiError> {
        let target = validate_user_path(&path)?;
        if paths_equivalent(
            &target,
            &self.data_dir.join(profile_store::CONFIG_FILE_NAME),
        ) {
            return Err(err_invalid(
                "不能将配置包导出覆盖本软件自身的 config.json 配置文件",
            ));
        }
        let parent = target.parent().map(Path::to_path_buf).unwrap_or_default();
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(ApiError::new(
                codes::INPUT_FILE_IO,
                format!("导出目录不存在：{}", parent.display()),
            ));
        }
        let bundle = {
            let st = lock_or_poison(&self.shared_config);
            export_bundle(&st.config, None)?
        };
        let text = profile_store::serialize_pretty(&bundle)?;
        if text.len() as u64 > BUNDLE_MAX_BYTES {
            return Err(err_invalid(
                "导出的配置包大小超过 5 MiB 上限，请分批导出方案",
            ));
        }
        let tmp = target.with_file_name(format!(
            "{}.mb-tmp",
            target
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "bundle.json".to_string())
        ));
        fs::write(&tmp, text.as_bytes()).map_err(|e| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("写入导出临时文件失败（{}）：{e}", tmp.display()),
            )
        })?;
        if let Ok(f) = fs::File::open(&tmp) {
            let _ = f.sync_all();
        }
        if let Err(e) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("原子替换导出文件失败（{}）：{e}", target.display()),
            ));
        }
        self.log_hub
            .info(format!("已导出配置包到 {}", target.display()));
        Ok(())
    }

    pub fn preview_import_bundle(&self, path: String) -> Result<ImportPreviewDto, ApiError> {
        let p = validate_user_path(&path)?;
        let meta = fs::metadata(&p).map_err(|e| {
            ApiError::new(
                codes::INPUT_FILE_IO,
                format!("读取配置包文件失败（{}）：{e}", p.display()),
            )
        })?;
        if meta.len() > BUNDLE_MAX_BYTES {
            return Err(ApiError::new(
                codes::INPUT_TOO_LARGE,
                format!("配置包大小 {} 字节超过 5 MiB 上限", meta.len()),
            ));
        }
        let bytes = fs::read(&p).map_err(|e| {
            ApiError::new(
                codes::INPUT_FILE_IO,
                format!("读取配置包内容失败（{}）：{e}", p.display()),
            )
        })?;
        let bundle: ConfigBundle = serde_json::from_slice(&bytes).map_err(|e| {
            ApiError::new(
                codes::BUNDLE_FORMAT_INVALID,
                format!("配置包 JSON 格式非法，无法解析为 MacroBridge 配置包：{e}"),
            )
        })?;
        bundle
            .validate_header()
            .map_err(ApiError::from_diagnostics)?;

        let token = self.preview_cache.insert(bundle.clone());
        let existing = lock_or_poison(&self.shared_config).config.clone();
        let mut preview = build_import_preview(&bundle, &existing, token)?;
        // 高风险安全声明：导入的包绝不包含或执行可自动运行内容；预览提示明确标注不自动播放。
        preview.diagnostics.push(Diagnostic::info(
            "BUNDLE_IMPORT_SAFETY_NOTE",
            "导入宏不会自动绑定或播放；如包含高风险键位覆盖绑定，请导入后在方案页检查确认",
        ));
        Ok(preview)
    }

    /// 阶段 2 V1.1-1：读取并预览 XMBC 完整配置文件（`XMBCSettings.xml`），不修改任何配置。
    pub fn preview_xmbc_config_file(&self, path: String) -> Result<XmbcConfigPreviewDto, ApiError> {
        let p = std::path::PathBuf::from(&path);
        let meta = std::fs::metadata(&p).map_err(|e| {
            ApiError::new(
                codes::XMBC_CONFIG_XML_INVALID,
                format!("无法读取 XMBC 配置文件 `{path}`：{e}"),
            )
        })?;
        if meta.len() as usize > source_xmbc::MAX_XMBC_CONFIG_BYTES {
            return Err(ApiError::new(
                codes::XMBC_CONFIG_TOO_LARGE,
                format!(
                    "XMBC 配置文件大小 {} 字节超过上限 {}（10 MiB）",
                    meta.len(),
                    source_xmbc::MAX_XMBC_CONFIG_BYTES
                ),
            ));
        }
        let bytes = std::fs::read(&p).map_err(|e| {
            ApiError::new(
                codes::XMBC_CONFIG_XML_INVALID,
                format!("读取 XMBC 配置文件 `{path}` 失败：{e}"),
            )
        })?;
        if bytes.len() > source_xmbc::MAX_XMBC_CONFIG_BYTES {
            return Err(ApiError::new(
                codes::XMBC_CONFIG_TOO_LARGE,
                format!(
                    "XMBC 配置文件大小 {} 字节超过上限 {}（10 MiB）",
                    bytes.len(),
                    source_xmbc::MAX_XMBC_CONFIG_BYTES
                ),
            ));
        }
        // XMBC 配置导入使用独立的 10 MiB 上限（与源码 2 MiB 上限分开），避免 2～10 MiB 文件被误报为编码错误。
        let decoded = core_types::encoding::decode_source_bytes_with_limit(
            &bytes,
            win_platform::permissions::system_ansi_encoding(),
            source_xmbc::MAX_XMBC_CONFIG_BYTES,
        )
        .map_err(|d| {
            if d.code == codes::INPUT_TOO_LARGE {
                ApiError::new(codes::XMBC_CONFIG_TOO_LARGE, d.message)
            } else {
                ApiError::from_diagnostics(vec![Diagnostic::error(
                    codes::XMBC_CONFIG_XML_INVALID,
                    format!("XMBC 配置文件编码无法识别：{}", d.message),
                )])
            }
        })?;
        let click_hold_ms = lock_or_poison(&self.shared_config)
            .config
            .settings
            .click_hold_ms;
        let options = ParseOptions {
            click_hold_ms,
            ..ParseOptions::default()
        };
        let plan = source_xmbc::parse_xmbc_config_xml(&decoded.text, &options)
            .map_err(|d| ApiError::from_diagnostics(vec![d]))?;
        let file_name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "XMBCSettings.xml".to_string());
        let token = self.xmbc_preview_cache.insert(plan, path, file_name);
        self.xmbc_preview_cache
            .peek_dto(&token)
            .ok_or_else(|| ApiError::new(codes::IMPORT_PREVIEW_NOT_FOUND, "XMBC 预览快照创建失败"))
    }

    /// 阶段 2 V1.1-1：按预览快照事务性提交 XMBC 配置导入（只消费缓存，不重读磁盘）。
    pub fn commit_xmbc_config_import(
        &self,
        preview_token: String,
        selections: Option<Vec<String>>,
    ) -> Result<XmbcConfigCommitResultDto, ApiError> {
        self.ensure_writable()?;
        let cached = self
            .xmbc_preview_cache
            .take(&preview_token)
            .ok_or_else(|| {
                ApiError::new(
                    codes::IMPORT_PREVIEW_NOT_FOUND,
                    "XMBC 导入预览已过期或不存在，请重新选择文件预览",
                )
            })?;
        let plan = cached.plan;
        let include_empty_default = selections.is_none();
        let mut selected: std::collections::HashSet<String> = std::collections::HashSet::new();
        match selections {
            None => {
                // 默认勾选：仅可导入且非 active="false" 的绑定；禁用项保留展示，需用户手动勾选才导入。
                for p in &plan.profiles {
                    for b in &p.bindings {
                        if b.importable() && !b.disabled_in_xmbc {
                            selected.insert(b.key.clone());
                        }
                    }
                }
            }
            Some(list) => {
                for key in list {
                    let found = plan
                        .profiles
                        .iter()
                        .flat_map(|p| p.bindings.iter())
                        .find(|b| b.key == key);
                    match found {
                        None => {
                            return Err(ApiError::new(
                                codes::CONFIG_SCHEMA_INVALID,
                                format!("未知的 XMBC 绑定键 `{key}`"),
                            ));
                        }
                        Some(b) if !b.importable() => {
                            return Err(ApiError::new(
                                codes::CANDIDATE_BLOCKED,
                                format!("绑定 `{key}` 未通过校验，不能导入"),
                            ));
                        }
                        Some(_) => {
                            selected.insert(key);
                        }
                    }
                }
            }
        }
        if selected.is_empty() {
            let has_disabled = plan
                .profiles
                .iter()
                .flat_map(|p| p.bindings.iter())
                .any(|b| b.importable() && b.disabled_in_xmbc);
            return Err(ApiError::new(
                codes::CONFIG_SCHEMA_INVALID,
                if has_disabled {
                    "没有选中任何可导入的 XMBC 绑定（active=\"false\" 的按钮默认不勾选，请手动勾选后再导入）"
                } else {
                    "没有选中任何可导入的 XMBC 绑定"
                },
            ));
        }
        let mut skipped_bindings: Vec<String> = Vec::new();
        for p in &plan.profiles {
            for b in &p.bindings {
                if !selected.contains(&b.key) {
                    skipped_bindings.push(b.key.clone());
                }
            }
        }
        let now = now_iso8601();
        let xmbc_version = plan.xmbc_version.clone();
        let click_hold_ms = lock_or_poison(&self.shared_config)
            .config
            .settings
            .click_hold_ms;
        let (result, committed) = self.mutate_config(|draft| {
            let included: Vec<&source_xmbc::XmbcPlanProfile> = plan
                .profiles
                .iter()
                .filter(|p| {
                    p.bindings.iter().any(|b| selected.contains(&b.key))
                        || (include_empty_default
                            && p.key == "default:layer0"
                            && p.bindings.is_empty())
                })
                .collect();
            if included.is_empty() {
                return Err(ApiError::new(
                    codes::CONFIG_SCHEMA_INVALID,
                    "没有可导入的 XMBC 方案",
                ));
            }
            if draft.profiles.len() + included.len() > MAX_PROFILES {
                return Err(ApiError::new(
                    codes::PROFILE_LIMIT_EXCEEDED,
                    format!("导入后方案数将超过上限 {MAX_PROFILES}，已整体回滚"),
                ));
            }
            let new_macro_count: usize = included
                .iter()
                .map(|p| {
                    p.bindings
                        .iter()
                        .filter(|b| selected.contains(&b.key))
                        .count()
                })
                .sum();
            if draft.macros.len() + new_macro_count > MAX_MACROS {
                return Err(ApiError::new(
                    codes::MACRO_LIMIT_EXCEEDED,
                    format!("导入后宏数量将超过上限 {MAX_MACROS}，已整体回滚"),
                ));
            }
            if included.iter().any(|p| {
                p.bindings
                    .iter()
                    .filter(|b| selected.contains(&b.key))
                    .count()
                    > MAX_BINDINGS_PER_PROFILE
            }) {
                return Err(ApiError::new(
                    codes::BINDING_LIMIT_EXCEEDED,
                    format!("单个方案绑定数超过上限 {MAX_BINDINGS_PER_PROFILE}，已整体回滚"),
                ));
            }

            // V1.2 验收修复（P1）：写入任何方案/宏/绑定之前，对本次待入库的全部绑定 program 复核
            // 外部程序启动授权（总开关 + 允许列表），任一未授权即返回 `EXTERNAL_LAUNCH_NOT_AUTHORIZED`
            // 并整笔回滚（`draft` 被丢弃，不落盘、不发布内存配置、不新增任何方案/宏/绑定）。
            // 使用事务内 `draft.settings` 作为授权依据。
            for p in &included {
                for b in p.bindings.iter().filter(|b| selected.contains(&b.key)) {
                    if let Some(program) = b.program.as_ref() {
                        ensure_external_launch_authorized(program, &draft.settings)?;
                    }
                }
            }

            let mut existing_profile_names: Vec<String> =
                draft.profiles.iter().map(|p| p.name.clone()).collect();
            let mut existing_macro_names: Vec<String> =
                draft.macros.values().map(|m| m.name.clone()).collect();
            let mut max_order = draft.profiles.iter().map(|p| p.order).max().unwrap_or(-1);
            let mut imported_profile_ids: Vec<String> = Vec::new();
            let mut imported_macro_ids: Vec<String> = Vec::new();
            let mut imported_binding_count = 0u32;
            for p in included {
                max_order = max_order.saturating_add(1);
                let profile_id = profile_store::new_entity_id();
                let profile_name = unique_name(&existing_profile_names, &p.name, "XMBC 方案");
                existing_profile_names.push(profile_name.clone());
                let mut bindings: Vec<Binding> = Vec::new();
                for b in p.bindings.iter().filter(|b| selected.contains(&b.key)) {
                    let (Some(program), Some(trigger)) = (b.program.clone(), b.trigger) else {
                        continue;
                    };
                    let macro_id = profile_store::new_entity_id();
                    let macro_name = unique_name(&existing_macro_names, &b.macro_name, "XMBC 宏");
                    existing_macro_names.push(macro_name.clone());
                    let m = MacroDefinition {
                        id: macro_id.clone(),
                        name: macro_name,
                        notes: format!("来自 XMBC 配置：按钮 {}（{}）", b.button, p.name),
                        revision: 1,
                        ir_version: core_types::IR_VERSION,
                        origin: OriginMetadata {
                            adapter_id: "xmbc.config".to_string(),
                            adapter_version: xmbc_version.clone(),
                            source_kind: MacroSourceKind::Xmbc,
                            source_app: Some("XMBC".to_string()),
                            source_app_version: Some(xmbc_version.clone()),
                            source_hash: source_sha256_hex(&b.keys_source),
                            imported_at: now.clone(),
                            downgrade_notes: vec![format!(
                                "来源 XMBC 配置按钮 {}（{}）",
                                b.button, p.name
                            )],
                            ghub_action_map: None,
                        },
                        trigger_hint: None,
                        defaults: MacroDefaults { click_hold_ms },
                        program,
                        source_text: Some(b.keys_source.clone()),
                        execution_mode: ExecutionMode::StaticIr,
                        recording: None,
                    };
                    draft.macros.insert(macro_id.clone(), m);
                    imported_macro_ids.push(macro_id.clone());
                    let mut binding = Binding::new(
                        profile_store::new_entity_id(),
                        TriggerSpec::mouse(trigger),
                        b.playback_mode,
                    );
                    binding.macro_id = Some(macro_id);
                    binding.block_original = b.block_original;
                    bindings.push(binding);
                    imported_binding_count += 1;
                }
                let profile = Profile {
                    id: profile_id.clone(),
                    name: profile_name,
                    notes: p.notes.clone(),
                    order: max_order,
                    bindings,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    auto_switch_rule: ProfileAutoSwitchRule {
                        process_names: p.process_rule.clone(),
                        exclude_path_substrings: Vec::new(),
                    },
                    layers: Vec::new(),
                };
                draft.profiles.push(profile);
                imported_profile_ids.push(profile_id);
            }
            Ok(XmbcConfigCommitResultDto {
                imported_profile_ids,
                imported_macro_ids,
                skipped_bindings,
                imported_binding_count,
            })
        })?;
        self.reload_engine_routing(&committed)?;
        self.clear_hook_suppression();
        self.auto_switch.notify();
        self.log_hub.info(format!(
            "已导入 XMBC 配置（{xmbc_version}）：新增 {} 个方案、{} 个宏、{} 个绑定（未自动切换或运行宏）",
            result.imported_profile_ids.len(),
            result.imported_macro_ids.len(),
            result.imported_binding_count
        ));
        Ok(result)
    }

    pub fn commit_import_bundle(
        &self,
        preview_token: String,
        resolution: ImportResolutionDto,
    ) -> Result<(), ApiError> {
        let _op = lock_or_poison(&self.op_lock);
        self.ensure_writable()?;
        // 只从后端缓存读取预览时快照，绝不重新读磁盘文件（PRD 16.2 防文件替换攻击）。
        let bundle = self.preview_cache.peek(&preview_token)?;

        let mut next = {
            let st = lock_or_poison(&self.shared_config);
            st.config.clone()
        };
        let _summary = merge_bundle(&mut next, &bundle, &resolution)?;
        let errs = filter_error_diags(next.validate(true));
        if !errs.is_empty() {
            return Err(ApiError::from_diagnostics(errs));
        }

        let previous_active = {
            let st = lock_or_poison(&self.shared_config);
            st.config.active_profile_id.clone()
        };
        let active_changed = next.active_profile_id != previous_active;

        {
            // 写盘与内存发布同持 persist_lock，防止后台 flush 在中间窗口读到旧配置覆盖新值。
            let _pg = lock_or_poison(&self.persist_lock);
            profile_store::save_to_dir(&self.data_dir, &next)?;
            let mut st = lock_or_poison(&self.shared_config);
            st.config = next.clone();
            st.rebuild_compiled(true)?;
        }
        // 提交成功后消费一次性 token，防止同一预览被重复导入。
        let _ = self.preview_cache.take(&preview_token);

        let status_master = self.status_arcswap.load_full().master_enabled;
        let active_id = next.active_profile_id.clone();
        let routing = {
            let st = lock_or_poison(&self.shared_config);
            st.profile_by_id(&active_id)
                .map(|p| st.build_routing(p, 0, status_master).0)
        };
        if let Some(routing) = routing {
            if active_changed {
                // V1.2 验收修复：配置包导入触发切方案时同样让旧方案入队的外部启动请求失效。
                self.external_launch_queue.invalidate();
                send_ctrl_and_wait(
                    &self.ctrl_tx,
                    &self.timer,
                    EngineControlCommand::ApplyProfileSwitch {
                        routing,
                        source: ProfileSwitchSource::Ui,
                    },
                    true,
                )?;
            } else {
                send_ctrl_and_wait(
                    &self.ctrl_tx,
                    &self.timer,
                    EngineControlCommand::ReloadRouting { routing },
                    true,
                )?;
            }
        }
        self.clear_hook_suppression();
        self.runtime_manager.sync_active_profile();
        self.auto_switch.notify();
        self.log_hub.info("配置包已事务性导入完成（未自动运行宏）");
        Ok(())
    }

    /// 在 `input_switches` 临界区内把并集与识别标志同步到当前钩子句柄（锁顺序固定：先 switches，后 hook_handle）。
    fn apply_hook_switches(&self, self_test_enabled: bool, identification_active: bool) {
        sync_hook_switches(&self.hook_handle, self_test_enabled, identification_active);
    }

    fn update_input_switches<M: FnOnce(&InputEventSwitches)>(&self, mutate: M) {
        self.input_switches.apply(mutate, |union, ident| {
            self.apply_hook_switches(union, ident)
        });
    }

    pub fn start_input_self_test(&self) -> Result<(), ApiError> {
        self.update_input_switches(|s| s.panel_active.store(true, Ordering::Relaxed));
        self.log_hub
            .info("已开启输入自检会话（仅推送离散按键/鼠标 down/up，不含鼠标移动）");
        Ok(())
    }

    pub fn stop_input_self_test(&self) -> Result<(), ApiError> {
        self.update_input_switches(|s| s.panel_active.store(false, Ordering::Relaxed));
        // 关闭自检时立即取消仍在保持按下的自检模拟点击，释放鼠标键账本。
        let sim_ids: Vec<String> = {
            let mut v = lock_or_poison(&self.sim_sessions);
            let ids = v.iter().map(|(id, _)| id.clone()).collect();
            v.clear();
            ids
        };
        for sid in sim_ids {
            let _ = send_ctrl_no_wait(
                &self.ctrl_tx,
                &self.timer,
                EngineControlCommand::StopTask { task_id: sid },
            );
        }
        self.log_hub.info("已停止输入自检会话");
        Ok(())
    }

    /// 开启/关闭鼠标按键位置实时高亮（幂等，旁路观察）：
    /// 只切换 `key_flash_active` 并按并集同步钩子离散事件开关；
    /// 绝不修改自检面板标志、不取消自检模拟会话、不发引擎控制命令、不动宏总开关、不写配置持久化。
    pub fn set_key_flash_enabled(&self, enabled: bool) -> Result<(), ApiError> {
        let mut changed = false;
        self.input_switches.apply(
            |s| {
                changed = s.key_flash_active.load(Ordering::Relaxed) != enabled;
                s.key_flash_active.store(enabled, Ordering::Relaxed);
            },
            |union, ident| self.apply_hook_switches(union, ident),
        );
        if changed {
            if enabled {
                self.log_hub
                    .info("已开启鼠标按键位置高亮（旁路观察，不改变宏是否执行）");
            } else {
                self.log_hub.info("已关闭鼠标按键位置高亮");
            }
        }
        Ok(())
    }

    /// 方案页「按键识别模式」开关（幂等）：
    /// - 只有主窗口可见、未最小化且系统前台属于主窗口窗口树时才允许启用/续期（后端硬门控，前端无法绕过）；
    /// - 前台检查失败时 `enabled=true` 返回 `IDENT_FOREGROUND_NOT_ACTIVE` 错误且不刷新心跳；若此前处于激活态则立即强制关闭；
    /// - 开启后右键/中键/X1/X2 只高亮识别，屏蔽系统默认行为；Down 不投引擎，物理 Up 仍送引擎 release 通道做清理；
    /// - 左键永不屏蔽；绝不阻塞等待引擎线程。
    pub fn set_mouse_identification_mode(&self, enabled: bool) -> Result<(), ApiError> {
        if !enabled {
            self.ident_foreground_gate.set_allowed(false);
            let mut changed = false;
            self.input_switches.apply(
                |s| {
                    changed = s.identification_active.swap(false, Ordering::Relaxed);
                },
                |union, ident| self.apply_hook_switches(union, ident),
            );
            if changed {
                self.log_hub
                    .info("已关闭鼠标按键识别模式，已恢复鼠标默认行为");
            }
            // 显式关闭：无条件清空吞键/识别掩码，保证物理 Up 全部放行给系统。
            self.clear_hook_suppression();
            return Ok(());
        }

        // 权威前台门控：主窗口不可见/最小化/不在系统前台时禁止启用与心跳续期，避免后台全局吞右键/侧键。
        if !(self.main_window_foreground_check)() {
            self.ident_foreground_gate.set_allowed(false);
            if self.mouse_identification_active() {
                self.force_disable_mouse_identification("主窗口失去前台");
            }
            return Err(ApiError::new(
                codes::IDENT_FOREGROUND_NOT_ACTIVE,
                "主窗口未处于系统前台，已保持默认鼠标行为",
            ));
        }

        self.ident_foreground_gate.set_allowed(true);
        *lock_or_poison(&self.ident_heartbeat) = Instant::now();
        let mut became_active = false;
        self.input_switches.apply(
            |s| {
                became_active = !s.identification_active.load(Ordering::Relaxed);
                s.identification_active.store(true, Ordering::Relaxed);
            },
            |union, ident| self.apply_hook_switches(union, ident),
        );
        // 开启识别模式时走与 clear_suppression 相同的清空路径：清空钩子吞键/层状态，避免按住层触发键时残留层状态。
        self.clear_hook_suppression();
        if became_active {
            self.log_hub.info(
                "已开启鼠标按键识别模式（右键/中键/X1/X2 仅高亮识别：屏蔽系统默认行为且不触发宏，左键保持正常）",
            );
        }
        Ok(())
    }

    /// 壳层窗口事件（`Focused(false)` 延迟复核确认 / 最小化 / 隐藏到托盘 / `CloseRequested`）与前台观察线程共用的
    /// 立即强制关闭入口：清前台门控、同步钩子开关、清吞键/识别掩码，并写“主窗口失去前台”自动关闭日志。
    pub fn notify_main_window_foreground_lost(&self) {
        self.ident_foreground_gate.set_allowed(false);
        self.force_disable_mouse_identification("主窗口失去前台");
    }

    /// 当前是否处于鼠标按键识别模式（供壳层/测试查询）。
    pub fn mouse_identification_active(&self) -> bool {
        self.input_switches.identification_active()
    }

    /// 最近一次识别模式心跳时间（单调时钟；测试可基于它注入未来时间点验证 20 秒超时，无需真 sleep）。
    pub fn mouse_identification_heartbeat(&self) -> Instant {
        *lock_or_poison(&self.ident_heartbeat)
    }

    /// 在指定单调时间点执行一次心跳超时检查（监控线程每 2 秒用 `Instant::now()` 调用；返回是否触发自动关闭）。
    pub fn enforce_mouse_identification_timeout_at(&self, now: Instant) -> bool {
        enforce_identification_timeout(
            &self.input_switches,
            &self.ident_heartbeat,
            &self.hook_handle,
            &self.log_hub,
            now,
        )
    }

    /// 急停/切方案/总开关/退出/隐藏到托盘等路径无条件强制关闭识别模式并清空吞键掩码（幂等、不重复刷日志）。
    fn force_disable_mouse_identification(&self, reason: &str) {
        disable_identification_now(
            &self.input_switches,
            &self.hook_handle,
            &self.log_hub,
            reason,
        );
    }

    pub fn test_simulate_mouse_action(&self, button_number: u8) -> Result<(), ApiError> {
        if !self.input_switches.panel_active() {
            return Err(err_invalid(
                "模拟鼠标动作仅在自检会话开启时允许：请先点击「开启自检」",
            ));
        }
        if !(self.main_window_foreground_check)() {
            return Err(err_invalid(
                "模拟鼠标动作要求主窗口可见且前台聚焦；请保持 MacroBridge 主窗口在前台后重试",
            ));
        }
        let (map, hold_ms) = {
            let st = lock_or_poison(&self.shared_config);
            (
                st.config.settings.ghub_action_button_map.clone(),
                st.config.settings.click_hold_ms.min(10_000),
            )
        };
        let button = map_ghub_action_button_with_map(i64::from(button_number), Some(&map))
            .map_err(ApiError::from)?;

        // 复用引擎 mouse_click 任务（账本由引擎托管，急停/StopTask 立即释放鼠标键，不阻塞 Tauri 主线程）。
        let click_ir = IrProgram::sequence(vec![IrNode::MouseClick {
            button,
            hold_ms: Some(hold_ms),
        }]);
        let compiled = CompiledProgram::compile(click_ir).map_err(ApiError::from_diagnostics)?;
        let session_id = profile_store::new_entity_id();
        {
            let mut v = lock_or_poison(&self.sim_sessions);
            let now = Instant::now();
            v.retain(|(_, at)| now.duration_since(*at) < Duration::from_secs(30));
            if v.len() >= 16 {
                return Err(err_invalid("并发的自检模拟点击过多，请稍后再试"));
            }
            v.push((session_id.clone(), now));
        }
        send_ctrl_and_wait(
            &self.ctrl_tx,
            &self.timer,
            EngineControlCommand::RunMacroOnce {
                macro_id: format!("self-test-sim-{button_number}"),
                macro_name: format!("自检模拟动作 {button_number}"),
                program: compiled,
                session_id,
            },
            true,
        )?;

        // 同步把离散 down/up 推入 self_test_tx，与真实钩子离散事件走同一条自检节流通道。
        // up 事件由轻量短线程在保持时间后发送（不在 Tauri 主线程 sleep），保持时长上限 10s。
        let physical = macro_to_physical(button);
        let down_ev = HookEvent::mouse_button(physical, true, true, false, self.clock.now_micros());
        let _ = self.self_test_tx.try_send(down_ev);
        let up_tx = self.self_test_tx.clone();
        let clock_ref = self.clock.clone();
        let hold_ms_u64 = u64::from(hold_ms);
        let shutdown_ref = self.shutdown.clone();
        let switches_ref = self.input_switches.clone();
        let _ = std::thread::Builder::new()
            .name("macrobridge-self-test-up".to_string())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(hold_ms_u64));
                if !shutdown_ref.load(Ordering::Acquire) && switches_ref.panel_active() {
                    let up_ev = HookEvent::mouse_button(
                        physical,
                        false,
                        true,
                        false,
                        clock_ref.now_micros(),
                    );
                    let _ = up_tx.try_send(up_ev);
                }
            });
        Ok(())
    }

    pub fn cancel_request(&self, request_id: String) -> Result<(), ApiError> {
        if request_id.trim().is_empty() {
            return Err(err_invalid("requestId 不能为空"));
        }
        request_parse_cancel(&request_id);
        Ok(())
    }

    // ===== 壳层与集成测试辅助入口（非冻结 IPC 命令） =====

    /// 发送热键动作进入真实热键桥接通道（测试与壳层共用同一桥接唤醒路径）。
    pub fn dispatch_hotkey_action(&self, action: HotkeyAction) -> Result<(), ApiError> {
        self.raw_hotkey_tx
            .try_send(action)
            .map_err(|e| ApiError::new(codes::HOTKEY_CONFLICT, format!("热键动作投递失败：{e}")))
    }

    /// 注入模拟物理事件（使用与真实 Win32 钩子回调完全相同的分流/录制门控与队列）。
    pub fn inject_physical_event(&self, ev: HookEvent) {
        deliver_hook_event_full(
            ev,
            &self.hook_senders,
            self.input_switches.hook_enabled(),
            false,
            self.input_switches.recording_active(),
        );
        // 注意：刻意不调用 timer.wake()，用于验证“桥接转发线程负责唤醒引擎”链路。
    }

    pub fn recent_runs_snapshot(&self) -> Vec<core_types::MacroRunSummary> {
        lock_or_poison(&self.recent_runs).iter().cloned().collect()
    }

    /// 当前活跃的沙箱运行时会话数（测试/诊断用）。
    pub fn runtime_active_session_count(&self) -> usize {
        self.runtime_manager.active_session_count()
    }

    /// 已停用但脚本线程尚未退出的会话数（正在执行 PROFILE_DEACTIVATED 或收尾；测试/诊断用）。
    pub fn runtime_deactivating_session_count(&self) -> usize {
        self.runtime_manager.deactivating_session_count()
    }

    /// 当前物理鼠标按键位掩码（测试/诊断用；排除注入事件）。
    pub fn runtime_physical_mouse_mask(&self) -> u8 {
        self.runtime_manager.physical_mouse_mask()
    }

    /// 供外部文件导入工具在字节解码阶段复用（UTF-8/UTF-16/系统 ANSI 回退）。
    pub fn decode_source_file_bytes(
        bytes: &[u8],
        file_name: Option<String>,
    ) -> Result<SourceInputDto, ApiError> {
        let decoded = decode_source_bytes(bytes, win_platform::permissions::system_ansi_encoding())
            .map_err(ApiError::from)?;
        Ok(SourceInput {
            text: decoded.text,
            file_name,
            declared_source_app: None,
            declared_source_version: None,
        })
    }
}

fn forward_one_event(dst: &Sender<HookEvent>, ev: HookEvent, shutdown: &AtomicBool) -> bool {
    let mut pending = ev;
    loop {
        match dst.try_send(pending) {
            Ok(()) => return true,
            Err(crossbeam_channel::TrySendError::Full(returned)) => {
                if shutdown.load(Ordering::Acquire) {
                    return false;
                }
                pending = returned;
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => return false,
        }
    }
}

/// 录制线程共享控制句柄（阶段 3 验收修复：倒计时/自动停止/全局停止热键/录制门控同步）。
pub(crate) struct RecorderControl {
    pub clock: Arc<dyn Clock>,
    pub switches: Arc<InputEventSwitches>,
    pub hook_handle: Arc<Mutex<Option<HookHandle>>>,
    pub log_hub: Arc<LogHub>,
}

fn recorder_control(
    clock: Arc<dyn Clock>,
    switches: Arc<InputEventSwitches>,
    hook_handle: Arc<Mutex<Option<HookHandle>>>,
    log_hub: Arc<LogHub>,
) -> RecorderControl {
    RecorderControl {
        clock,
        switches,
        hook_handle,
        log_hub,
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_recorder_thread(
    rx: Receiver<HookEvent>,
    barrier_rx: Receiver<Sender<()>>,
    recorder: Arc<Mutex<Recorder>>,
    control: RecorderControl,
    foreground_check: Arc<dyn Fn() -> bool + Send + Sync>,
    overflow: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>, ApiError> {
    std::thread::Builder::new()
        .name("macrobridge-recorder".to_string())
        .spawn(move || {
            let mut last_overflow: u64 = 0;
            while !shutdown.load(Ordering::Acquire) {
                let mut stop = false;
                // 倒计时/录制中 10ms 唤醒一次驱动自动转换与自动停止；空闲时 100ms 轻量等待（不因每个事件唤醒）。
                let tick_ms = {
                    let rec = lock_or_poison(&recorder);
                    if rec.is_active() {
                        10
                    } else {
                        100
                    }
                };
                crossbeam_channel::select! {
                    recv(rx) -> msg => match msg {
                        Ok(first) => {
                            // 本软件自身窗口在前台时（例如点击「停止录制」按钮）普通事件不录入。
                            let own_window = (foreground_check)();
                            let mut rec = lock_or_poison(&recorder);
                            rec.on_hook_event_ex(&first, own_window);
                            for _ in 0..511 {
                                match rx.try_recv() {
                                    Ok(next) => rec.on_hook_event_ex(&next, own_window),
                                    Err(_) => break,
                                }
                            }
                        }
                        Err(_) => stop = true,
                    },
                    recv(barrier_rx) -> barrier => match barrier {
                        Ok(reply) => {
                            // 屏障到达时先排空此前已入队的录制事件，确保 stop/state/save 看到完整前缀。
                            let own_window = (foreground_check)();
                            let now_ms = control.clock.now_micros() / 1_000;
                            {
                                let mut rec = lock_or_poison(&recorder);
                                while let Ok(ev) = rx.try_recv() {
                                    rec.on_hook_event_ex(&ev, own_window);
                                }
                                rec.tick(now_ms);
                            }
                            let _ = reply.send(());
                        }
                        Err(_) => stop = true,
                    },
                    default(Duration::from_millis(tick_ms)) => {}
                }
                if stop {
                    break;
                }
                // 推进倒计时/最大时长自动停止、读取通道溢出、处理录制热键并同步门控。
                let now_ms = control.clock.now_micros() / 1_000;
                let mut log_messages: Vec<String> = Vec::new();
                {
                    let mut rec = lock_or_poison(&recorder);
                    rec.tick(now_ms);
                    let current = overflow.load(Ordering::Relaxed);
                    if current > last_overflow {
                        let delta = current - last_overflow;
                        rec.note_channel_overflow(delta.min(u64::from(u32::MAX)) as u32);
                        last_overflow = current;
                    }
                    if let Some(action) = rec.take_hotkey_action() {
                        match action {
                            crate::recorder::RecorderHotkeyAction::Stop => {
                                if let Ok(summary) = rec.stop(now_ms) {
                                    log_messages.push(format!(
                                        "检测到全局停止热键 {}，已停止按键录制：{} 个动作 / {} ms",
                                        crate::recorder::STOP_HOTKEY_LABEL,
                                        summary.action_count,
                                        summary.duration_ms
                                    ));
                                }
                            }
                            crate::recorder::RecorderHotkeyAction::Cancel => {
                                rec.cancel();
                                log_messages
                                    .push("检测到急停热键，已取消并丢弃本次按键录制".to_string());
                            }
                        }
                    }
                }
                for message in log_messages {
                    control.log_hub.info(message);
                }
                let active = { lock_or_poison(&recorder).is_active() };
                sync_recording_gate(&control.switches, &control.hook_handle, active);
            }
            sync_recording_gate(&control.switches, &control.hook_handle, false);
        })
        .map_err(|e| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("创建按键录制线程失败：{e}"),
            )
        })
}

fn spawn_bridge_thread(
    name: &str,
    src: Receiver<HookEvent>,
    dst: Sender<HookEvent>,
    timer: Arc<HighResWaitTimer>,
    shutdown: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>, ApiError> {
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                match src.recv_timeout(Duration::from_millis(200)) {
                    Ok(first) => {
                        if !forward_one_event(&dst, first, &shutdown) {
                            break;
                        }
                        for _ in 0..255 {
                            match src.try_recv() {
                                Ok(next) => {
                                    if !forward_one_event(&dst, next, &shutdown) {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        timer.wake();
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .map_err(|e| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("创建桥接线程 {name} 失败：{e}"),
            )
        })
}

fn spawn_hotkey_bridge_thread(
    src: Receiver<HotkeyAction>,
    dst: Sender<HotkeyAction>,
    timer: Arc<HighResWaitTimer>,
    shutdown: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>, ApiError> {
    std::thread::Builder::new()
        .name("macrobridge-bridge-hotkey".to_string())
        .spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                match src.recv_timeout(Duration::from_millis(200)) {
                    Ok(first) => {
                        if dst.send(first).is_err() {
                            break;
                        }
                        for _ in 0..63 {
                            match src.try_recv() {
                                Ok(next) => {
                                    if dst.send(next).is_err() {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        timer.wake();
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .map_err(|e| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("创建热键桥接线程失败：{e}"),
            )
        })
}

/// Ctrl / Alt / Shift / Win 修饰键快照（供自检 `would_trigger` 判定）。
type ModifierSnapshot = (bool, bool, bool, bool);

/// 单泵双路分发：只保留这一个读取 `self_test_rx` 的后台线程（绝不另起消费者抢消息）。
/// - 每收到一个事件都先无条件更新修饰键快照，保证后续开启自检时修饰状态准确；
/// - `panel_active` 为真时按原有 50ms / 32 条合批规则推送 `AppEvent::SelfTest`；
/// - `key_flash_active` 为真时对非注入物理鼠标按下/松开事件立即推送 `AppEvent::KeyFlash`（低延迟，不套用 50ms 合批）。
fn spawn_self_test_pump(
    rx: Receiver<HookEvent>,
    routing: Arc<ArcSwap<RuntimeRoutingTable>>,
    sink: Arc<dyn EventSink>,
    shutdown: Arc<AtomicBool>,
    switches: Arc<InputEventSwitches>,
) -> Result<std::thread::JoinHandle<()>, ApiError> {
    std::thread::Builder::new()
        .name("macrobridge-self-test-pump".to_string())
        .spawn(move || {
            let mut buffer: Vec<(HookEvent, ModifierSnapshot)> = Vec::new();
            let mut last_flush = Instant::now();
            let mut mods = (false, false, false, false);
            while !shutdown.load(Ordering::Acquire) {
                match rx.recv_timeout(Duration::from_millis(40)) {
                    Ok(ev) => {
                        pump_dispatch_event(ev, &switches, sink.as_ref(), &mut buffer, &mut mods);
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
                while buffer.len() < 64 {
                    match rx.try_recv() {
                        Ok(ev) => {
                            pump_dispatch_event(
                                ev,
                                &switches,
                                sink.as_ref(),
                                &mut buffer,
                                &mut mods,
                            );
                        }
                        Err(_) => break,
                    }
                }
                if buffer.is_empty() {
                    continue;
                }
                let due = buffer.len() >= 32 || last_flush.elapsed() >= Duration::from_millis(50);
                if due {
                    let routing = routing.load_full();
                    for (ev, mods_at_event) in buffer.drain(..) {
                        if let Some(se) = make_self_test_event(&ev, &routing, mods_at_event) {
                            sink.emit_event(AppEvent::SelfTest(se));
                        }
                    }
                    last_flush = Instant::now();
                }
            }
        })
        .map_err(|e| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("创建自检事件线程失败：{e}"),
            )
        })
}

fn pump_dispatch_event(
    ev: HookEvent,
    switches: &InputEventSwitches,
    sink: &dyn EventSink,
    buffer: &mut Vec<(HookEvent, ModifierSnapshot)>,
    mods: &mut ModifierSnapshot,
) {
    *mods = update_modifier_snapshot(*mods, &ev);
    if switches.key_flash_active() {
        if let Some(fe) = make_key_flash_event(&ev) {
            sink.emit_event(AppEvent::KeyFlash(fe));
        }
    }
    if switches.panel_active() {
        buffer.push((ev, *mods));
    }
}

/// 根据按键按下/松开事件更新 Ctrl/Alt/Shift/Win 修饰键快照（供自检 `would_trigger` 判定）。
fn update_modifier_snapshot(mut mods: ModifierSnapshot, ev: &HookEvent) -> ModifierSnapshot {
    match ev.kind {
        HookEventKind::KeyDown => match ev.code {
            0xA2 | 0xA3 => mods.0 = true,
            0xA4 | 0xA5 => mods.1 = true,
            0xA0 | 0xA1 => mods.2 = true,
            0x5B | 0x5C => mods.3 = true,
            _ => {}
        },
        HookEventKind::KeyUp => match ev.code {
            0xA2 | 0xA3 => mods.0 = false,
            0xA4 | 0xA5 => mods.1 = false,
            0xA0 | 0xA1 => mods.2 = false,
            0x5B | 0x5C => mods.3 = false,
            _ => {}
        },
        _ => {}
    }
    mods
}

/// 按键位置高亮事件过滤：仅保留真实物理（非注入、非自有注入）鼠标按下/松开事件；
/// 鼠标滚轮、键盘事件、鼠标移动（钩子本就不发）与第三方/自有注入事件一律返回 None。
fn make_key_flash_event(ev: &HookEvent) -> Option<SelfTestEvent> {
    if ev.is_self_injected() || ev.is_injected() {
        return None;
    }
    let (kind, button) = match ev.kind {
        HookEventKind::MouseDown => (SelfTestEventKind::MouseDown, ev.mouse_button_from_code()?),
        HookEventKind::MouseUp => (SelfTestEventKind::MouseUp, ev.mouse_button_from_code()?),
        HookEventKind::Wheel | HookEventKind::KeyDown | HookEventKind::KeyUp => return None,
    };
    let action = if kind == SelfTestEventKind::MouseDown {
        "按下"
    } else {
        "松开"
    };
    Some(SelfTestEvent {
        timestamp_micros: ev.timestamp_micros,
        kind,
        button: Some(button),
        key: None,
        vk: Some(ev.code),
        is_injected: false,
        is_self_injected: false,
        would_trigger: false,
        summary: format!("鼠标 {} {action}", button.label_zh()),
    })
}

fn make_self_test_event(
    ev: &HookEvent,
    routing: &RuntimeRoutingTable,
    mods: ModifierSnapshot,
) -> Option<SelfTestEvent> {
    let (kind, button, key, label): (
        SelfTestEventKind,
        Option<PhysicalMouseButton>,
        Option<KeyRef>,
        String,
    ) = match ev.kind {
        HookEventKind::MouseDown => {
            let b = ev.mouse_button_from_code()?;
            (
                SelfTestEventKind::MouseDown,
                Some(b),
                None,
                format!("鼠标 {} 按下", b.label_zh()),
            )
        }
        HookEventKind::MouseUp => {
            let b = ev.mouse_button_from_code()?;
            (
                SelfTestEventKind::MouseUp,
                Some(b),
                None,
                format!("鼠标 {} 松开", b.label_zh()),
            )
        }
        HookEventKind::KeyDown => {
            let key = KeyRef::virtual_key(ev.code);
            let name = key_label_short(&key);
            (
                SelfTestEventKind::KeyDown,
                None,
                Some(key),
                format!("按键 {name} 按下"),
            )
        }
        HookEventKind::KeyUp => {
            let key = KeyRef::virtual_key(ev.code);
            let name = key_label_short(&key);
            (
                SelfTestEventKind::KeyUp,
                None,
                Some(key),
                format!("按键 {name} 松开"),
            )
        }
        HookEventKind::Wheel => return None,
    };

    let would_trigger = !ev.is_self_injected()
        && routing.triggers_enabled
        && match (&button, &key) {
            (Some(b), _) => routing.lookup_mouse(*b).is_some(),
            (_, Some(k)) => {
                let vk = match k {
                    KeyRef::VirtualKey { code } => *code,
                    _ => ev.code,
                };
                routing
                    .lookup_keyboard(vk, mods.0, mods.1, mods.2, mods.3)
                    .is_some()
            }
            (None, None) => false,
        };
    let summary = if would_trigger {
        format!("{label}（当前方案可匹配触发）")
    } else {
        label
    };
    Some(SelfTestEvent {
        timestamp_micros: ev.timestamp_micros,
        kind,
        button,
        key,
        vk: Some(ev.code),
        is_injected: ev.is_injected(),
        is_self_injected: ev.is_self_injected(),
        would_trigger,
        summary,
    })
}

fn key_label_short(key: &KeyRef) -> String {
    match core_types::keys::resolve_key_ref(key) {
        Some(r) => r
            .canonical_name
            .map(str::to_string)
            .unwrap_or_else(|| format!("VK({})", r.vk)),
        None => format!("{key:?}"),
    }
}

fn spawn_flush_worker(
    rx: Receiver<()>,
    data_dir: PathBuf,
    shared_config: Arc<Mutex<ConfigState>>,
    shutdown: Arc<AtomicBool>,
    log_hub: Arc<LogHub>,
    persist_lock: Arc<Mutex<()>>,
) -> Result<std::thread::JoinHandle<()>, ApiError> {
    std::thread::Builder::new()
        .name("macrobridge-config-flush".to_string())
        .spawn(move || {
            let mut dirty = false;
            loop {
                let mut disconnected = false;
                match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(()) => {
                        dirty = true;
                        while rx.try_recv().is_ok() {}
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                        disconnected = true;
                    }
                }
                // 先落盘再检查停机标志：`shutdown()` 会先置停机并发送最后一条 flush 再 join 本线程，
                // 保证最后一条运行时标志（如急停 masterEnabled=false）不会因提前 break 丢失。
                if dirty {
                    dirty = false;
                    // 与同步保存路径共用 persist_lock，避免后台快照覆盖更新的同步保存或反之。
                    let _persist_guard = lock_or_poison(&persist_lock);
                    let snap = {
                        let st = lock_or_poison(&shared_config);
                        if st.read_only {
                            None
                        } else {
                            Some(st.config.clone())
                        }
                    };
                    if let Some(cfg) = snap {
                        if let Err(e) = profile_store::save_to_dir(&data_dir, &cfg) {
                            log_hub.warn(
                                Some(&e.code),
                                format!("后台合并持久化配置失败：{}", e.message),
                            );
                        }
                    }
                }
                if disconnected || shutdown.load(Ordering::Acquire) {
                    break;
                }
            }
        })
        .map_err(|e| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("创建配置落盘线程失败：{e}"),
            )
        })
}

/// 轻量主窗口前台观察线程：识别模式激活期间每 50ms 检查一次前台，失焦/最小化/隐藏时立即强制关闭并写日志。
/// 未激活时不调用壳层前台闭包、不改门控，避免后台空转开销。
fn spawn_ident_foreground_watch(
    foreground_check: Arc<dyn Fn() -> bool + Send + Sync>,
    gate: IdentForegroundGate,
    input_switches: Arc<InputEventSwitches>,
    hook_handle: Arc<Mutex<Option<HookHandle>>>,
    log_hub: Arc<LogHub>,
    shutdown: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>, ApiError> {
    std::thread::Builder::new()
        .name("macrobridge-ident-foreground".to_string())
        .spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                if input_switches.identification_active() {
                    if foreground_check() {
                        gate.set_allowed(true);
                    } else {
                        gate.set_allowed(false);
                        disable_identification_now(
                            &input_switches,
                            &hook_handle,
                            &log_hub,
                            "主窗口失去前台",
                        );
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            gate.set_allowed(false);
        })
        .map_err(|e| {
            ApiError::new(
                codes::CONFIG_IO_FAILED,
                format!("创建前台观察线程失败：{e}"),
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn spawn_hook_monitor(
    hook_handle: Arc<Mutex<Option<HookHandle>>>,
    senders: HookSenderSet,
    routing: Arc<ArcSwap<RuntimeRoutingTable>>,
    input_switches: Arc<InputEventSwitches>,
    ident_heartbeat: Arc<Mutex<Instant>>,
    ident_foreground_gate: IdentForegroundGate,
    hook_status_code: Arc<AtomicU8>,
    timer: Arc<HighResWaitTimer>,
    stop_rx: Receiver<()>,
    shutdown: Arc<AtomicBool>,
    log_hub: Arc<LogHub>,
) -> Result<std::thread::JoinHandle<()>, ApiError> {
    std::thread::Builder::new()
        .name("macrobridge-hook-monitor".to_string())
        .spawn(move || {
            let mut consecutive_failures: u32 = 0;
            while !shutdown.load(Ordering::Acquire) {
                match stop_rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(()) => break,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                }
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                // 方案页按键识别模式心跳超时兜底：超过 20 秒未续期自动关闭并恢复鼠标默认行为。
                enforce_identification_timeout(
                    &input_switches,
                    &ident_heartbeat,
                    &hook_handle,
                    &log_hub,
                    Instant::now(),
                );
                let alive = {
                    let guard = lock_or_poison(&hook_handle);
                    guard.as_ref().map(|h| h.is_alive()).unwrap_or(false)
                };
                if alive {
                    if consecutive_failures > 0 {
                        consecutive_failures = 0;
                        hook_status_code.store(0, Ordering::Relaxed);
                        timer.wake();
                    }
                    continue;
                }

                // 移除已失效句柄并尝试重新安装；重装后按“自检面板 || 按键高亮 || 识别模式”恢复离散事件与识别标志。
                if let Some(old) = lock_or_poison(&hook_handle).take() {
                    old.stop();
                }
                match HookHandle::start(
                    routing.clone(),
                    senders.clone(),
                    ident_foreground_gate.clone(),
                ) {
                    Ok(new_h) => {
                        // 在 switches 临界区内设置并集与识别标志并替换句柄（锁顺序：switches → hook_handle），
                        // 确保重连后若“鼠标按键位置指示/按键识别模式”仍开着，高亮与屏蔽能自动继续工作。
                        input_switches.apply(
                            |_| {},
                            |union, ident| {
                                new_h.set_self_test_enabled(union);
                                new_h.set_mouse_identification_enabled(ident);
                                new_h.set_recording_active(input_switches.recording_active());
                                lock_or_poison(&hook_handle).replace(new_h);
                            },
                        );
                        consecutive_failures = 0;
                        hook_status_code.store(0, Ordering::Relaxed);
                        log_hub.info("检测到钩子异常退出，已自动重新安装并恢复");
                    }
                    Err(e) => {
                        consecutive_failures = consecutive_failures.saturating_add(1);
                        if consecutive_failures >= 3 {
                            hook_status_code.store(3, Ordering::Relaxed);
                            log_hub.error(
                                Some(codes::HOOK_INSTALL_FAILED),
                                format!("连续 {} 次重装钩子失败（{}），已标记钩子异常；建议使用“以管理员身份重启”", consecutive_failures, e.message),
                            );
                        } else {
                            hook_status_code.store(2, Ordering::Relaxed);
                            log_hub.warn(Some(&e.code), format!("钩子未存活，尝试重新安装失败（第 {} 次）：{}", consecutive_failures, e.message));
                        }
                    }
                }
                timer.wake();
            }
        })
        .map_err(|e| ApiError::new(codes::CONFIG_IO_FAILED, format!("创建钩子监控线程失败：{e}")))
}

/// 热键方案导航串行工作线程：消费引擎宿主线程投递的 `HotkeyNavRequest`，按 FIFO 顺序调用
/// `switch_profile_with_source(..., ProfileSwitchSource::Hotkey)`。
///
/// 顺序与互斥保证：
/// - 单一消费线程保证快速连按按到达顺序依次生效（每次都在上一次切换完成后才计算下一套）；
/// - 完整切换事务复用 `switch_profile_with_source` 的全局锁顺序 `op_lock → eval_lock`，
///   与 UI/托盘/自动切换评估共用同一临界区，手动锁定在释放 `eval_lock` 前写入，自动评估不会反向覆盖；
/// - 不在引擎宿主线程内持锁等待回包，避免与自动切换评估线程互相等待造成死锁。
fn hotkey_nav_loop(weak: std::sync::Weak<AppService>, rx: Receiver<HotkeyNavRequest>) {
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(req) => {
                let Some(svc) = weak.upgrade() else {
                    break;
                };
                if svc.shutdown.load(Ordering::Acquire) {
                    break;
                }
                match req {
                    HotkeyNavRequest::Relative(delta) => {
                        let target_id = {
                            let st = lock_or_poison(&svc.shared_config);
                            let sorted = st.sorted_profiles();
                            if sorted.is_empty() {
                                None
                            } else {
                                let cur_active =
                                    svc.status_arcswap.load_full().active_profile_id.clone();
                                let idx =
                                    sorted.iter().position(|p| p.id == cur_active).unwrap_or(0)
                                        as i64;
                                let len = sorted.len() as i64;
                                let next = (idx + i64::from(delta)).rem_euclid(len);
                                sorted.get(next as usize).map(|p| p.id.clone())
                            }
                        };
                        if let Some(id) = target_id {
                            if let Err(e) =
                                svc.switch_profile_with_source(&id, ProfileSwitchSource::Hotkey)
                            {
                                svc.log_hub.warn(
                                    Some(&e.code),
                                    format!("热键切换方案失败（已忽略）：{}", e.message),
                                );
                            }
                        }
                    }
                    HotkeyNavRequest::Direct(slot) => {
                        let target_id = {
                            let st = lock_or_poison(&svc.shared_config);
                            st.sorted_profiles().get(slot).map(|p| p.id.clone())
                        };
                        match target_id {
                            Some(id) => {
                                if let Err(e) =
                                    svc.switch_profile_with_source(&id, ProfileSwitchSource::Hotkey)
                                {
                                    svc.log_hub.warn(
                                        Some(&e.code),
                                        format!("热键直达方案失败（已忽略）：{}", e.message),
                                    );
                                }
                            }
                            None => {
                                svc.log_hub.push(
                                    core_types::LogLevel::Debug,
                                    None,
                                    format!(
                                        "直达方案热键槽位 {}（第 {} 套）越界或不存在方案，已忽略",
                                        slot,
                                        slot + 1
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if weak
                    .upgrade()
                    .map(|s| s.shutdown.load(Ordering::Acquire))
                    .unwrap_or(true)
                {
                    break;
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// 按应用自动切换后台监听线程：使用可唤醒等待（Condvar 超时 = 设置中的 `foregroundPollMs`），
/// 空闲时零忙轮询；收到设置/规则变更通知或解锁请求时立即唤醒评估；退出时快速停止并 join。
fn auto_switch_loop(weak: std::sync::Weak<AppService>) {
    loop {
        let Some(svc) = weak.upgrade() else {
            break;
        };
        if svc.shutdown.load(Ordering::Acquire) {
            break;
        }
        let (poll_ms, enabled) = {
            let st = lock_or_poison(&svc.shared_config);
            (
                st.config
                    .settings
                    .auto_switch
                    .foreground_poll_ms
                    .clamp(100, 2000),
                st.config.settings.auto_switch.enabled,
            )
        };
        if !enabled {
            // 自动切换关闭：跳过 OS 前台探测，明显降频等待唤醒（设置变更/解锁会 notify 立即唤醒）。
            svc.auto_switch.wait_timeout(Duration::from_secs(1));
            continue;
        }
        svc.auto_switch
            .wait_timeout(Duration::from_millis(u64::from(poll_ms)));
        if svc.shutdown.load(Ordering::Acquire) {
            break;
        }
        svc.auto_switch_evaluate_once();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn non_hotkey_patch_skips_os_reload_while_hotkey_change_triggers_it() {
        let current = HotkeySettings::default();
        // 模拟启动时 Ctrl+Alt+M 已被跳过（skipped_labels 非空），该热键仍保留在用户配置里。
        let skipped_labels = ["总开关热键（Ctrl+Alt+M）".to_string()];
        assert_eq!(skipped_labels.len(), 1);

        let normal_patch = AppSettings {
            hotkeys: current.clone(),
            click_hold_ms: 42,
            ..AppSettings::default()
        };

        let reload_calls = Cell::new(0usize);
        let reloaded = update_os_hotkeys_if_changed(&current, &normal_patch.hotkeys, |_| {
            reload_calls.set(reload_calls.get() + 1);
            Err(ApiError::new(
                codes::HOTKEY_CONFLICT,
                "模拟 Ctrl+Alt+M 仍被外部占用，不应被调用",
            ))
        })
        .expect("未变更热键不得触发 OS 冲突");
        assert!(!reloaded);
        assert_eq!(reload_calls.get(), 0);

        let mut hotkey_patch = current.clone();
        hotkey_patch.master_toggle.alt = false;
        let reloaded = update_os_hotkeys_if_changed(&current, &hotkey_patch, |_| {
            reload_calls.set(reload_calls.get() + 1);
            Ok(())
        })
        .expect("变更热键应走重注册");
        assert!(reloaded);
        assert_eq!(reload_calls.get(), 1);
    }

    #[test]
    fn input_event_switches_keep_three_flags_independent_and_sync_union_and_ident() {
        let switches = InputEventSwitches::new();
        let targets = std::cell::RefCell::new(Vec::new());
        let set_panel = |on: bool| {
            switches.apply(
                |s| s.panel_active.store(on, Ordering::Relaxed),
                |union, ident| targets.borrow_mut().push((union, ident)),
            );
        };
        let set_flash = |on: bool| {
            switches.apply(
                |s| s.key_flash_active.store(on, Ordering::Relaxed),
                |union, ident| targets.borrow_mut().push((union, ident)),
            );
        };
        let set_ident = |on: bool| {
            switches.apply(
                |s| s.identification_active.store(on, Ordering::Relaxed),
                |union, ident| targets.borrow_mut().push((union, ident)),
            );
        };

        set_panel(true);
        assert!(switches.panel_active() && !switches.key_flash_active());
        set_flash(true);
        set_panel(false);
        // 仅识别模式开启时，钩子离散事件并集也必须为 true（识别事件只走 self_test_tx）。
        set_ident(true);
        assert!(switches.identification_active() && switches.hook_enabled());
        set_flash(false);
        assert!(
            !switches.panel_active()
                && !switches.key_flash_active()
                && switches.identification_active()
        );
        assert!(
            switches.hook_enabled(),
            "识别模式开启时钩子自检通道仍须开启"
        );
        set_ident(false);
        assert!(!switches.hook_enabled());
        set_flash(true);
        set_panel(true);
        set_ident(true);
        assert!(switches.hook_enabled());

        assert_eq!(
            *targets.borrow(),
            vec![
                (true, false),
                (true, false),
                (true, false),
                (true, true),
                (true, true),
                (false, false),
                (true, false),
                (true, false),
                (true, true),
            ],
            "每次变更都须在同一临界区内同步（自检/高亮/识别并集, 识别标志）"
        );
        set_flash(false);
        set_panel(false);
        set_ident(false);
        assert!(!switches.hook_enabled());
        assert!(!switches.identification_active());
    }

    #[test]
    fn identification_heartbeat_expires_only_after_20_seconds() {
        let base = Instant::now();
        assert!(!identification_heartbeat_expired(
            false,
            base,
            base + Duration::from_secs(100)
        ));
        assert!(!identification_heartbeat_expired(
            true,
            base,
            base + Duration::from_secs(20)
        ));
        assert!(identification_heartbeat_expired(
            true,
            base,
            base + Duration::from_secs(20) + Duration::from_millis(1)
        ));
        assert!(!identification_heartbeat_expired(true, base, base));
    }

    #[test]
    fn key_flash_event_filter_drops_injected_wheel_and_keyboard_but_keeps_physical_mouse() {
        // 自有注入与第三方注入默认都忽略（只高亮真实物理鼠标事件）。
        let self_injected = HookEvent::mouse_button(PhysicalMouseButton::Left, true, true, true, 1);
        assert!(make_key_flash_event(&self_injected).is_none());
        let third_party = HookEvent::mouse_button(PhysicalMouseButton::Left, true, true, false, 2);
        assert!(make_key_flash_event(&third_party).is_none());

        // 滚轮与键盘事件不进入按键位置高亮。
        let wheel = HookEvent {
            timestamp_micros: 3,
            code: 0,
            scan_code: 0,
            kind: HookEventKind::Wheel,
            flags: 0,
            extra_data: 120,
        };
        assert!(make_key_flash_event(&wheel).is_none());
        let key_down = HookEvent::keyboard(0x41, 0x1E, true, false, false, false, 4);
        assert!(make_key_flash_event(&key_down).is_none());

        // 普通物理鼠标 X1/X2/Middle 的按下/松开均保留，并携带正确的 button 枚举。
        let cases = [
            (PhysicalMouseButton::X1, true, SelfTestEventKind::MouseDown),
            (PhysicalMouseButton::X1, false, SelfTestEventKind::MouseUp),
            (PhysicalMouseButton::X2, true, SelfTestEventKind::MouseDown),
            (PhysicalMouseButton::X2, false, SelfTestEventKind::MouseUp),
            (
                PhysicalMouseButton::Middle,
                true,
                SelfTestEventKind::MouseDown,
            ),
            (
                PhysicalMouseButton::Middle,
                false,
                SelfTestEventKind::MouseUp,
            ),
            (
                PhysicalMouseButton::Left,
                true,
                SelfTestEventKind::MouseDown,
            ),
            (
                PhysicalMouseButton::Right,
                false,
                SelfTestEventKind::MouseUp,
            ),
        ];
        for (button, down, expected_kind) in cases {
            let ev = HookEvent::mouse_button(button, down, false, false, 10);
            let fe = make_key_flash_event(&ev).expect("物理鼠标事件必须保留");
            assert_eq!(fe.kind, expected_kind);
            assert_eq!(fe.button, Some(button));
            assert_eq!(fe.vk, Some(ev.code));
            assert_eq!(fe.key, None);
            assert!(!fe.is_injected);
            assert!(!fe.is_self_injected);
            assert!(!fe.would_trigger);
        }
    }

    #[test]
    fn modifier_snapshot_updates_only_for_modifier_keys() {
        let mut mods = (false, false, false, false);
        mods = update_modifier_snapshot(
            mods,
            &HookEvent::keyboard(0xA2, 0x1D, true, false, false, false, 1),
        );
        assert!(mods.0);
        mods = update_modifier_snapshot(
            mods,
            &HookEvent::keyboard(0xA4, 0x38, true, false, false, false, 2),
        );
        assert!(mods.1);
        mods = update_modifier_snapshot(
            mods,
            &HookEvent::keyboard(0x41, 0x1E, true, false, false, false, 3),
        );
        assert_eq!(mods, (true, true, false, false));
        mods = update_modifier_snapshot(
            mods,
            &HookEvent::keyboard(0xA2, 0x1D, false, false, false, false, 4),
        );
        mods = update_modifier_snapshot(
            mods,
            &HookEvent::keyboard(0xA4, 0x38, false, false, false, false, 5),
        );
        assert_eq!(mods, (false, false, false, false));
    }

    fn start_test_service() -> (Arc<AppService>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = AppService::start(AppServiceOptions {
            data_dir: dir.path().to_path_buf(),
            input_sink: None,
            enable_os_hooks: false,
            enable_os_hotkeys: false,
            enable_disk_logging: false,
            clock: None,
            event_sink: Arc::new(crate::state::NoopEventSink),
            shell_hooks: Arc::new(crate::state::NoopShellHooks),
            main_window_foreground_check: Arc::new(|| false),
            ui_access_override: Some(false),
            runtime_test_options: None,
            foreground_provider: None,
            auto_switch_lock_override: None,
            startup_item_writer: None,
            external_launcher: None,
        })
        .expect("start test service");
        (service, dir)
    }

    fn read_disk_config(dir: &Path) -> serde_json::Value {
        let bytes = fs::read(dir.join("config.json")).expect("read config.json");
        serde_json::from_slice(&bytes).expect("parse config.json")
    }

    #[test]
    fn persist_runtime_flag_resamples_latest_config_inside_persist_lock() {
        let (service, dir) = start_test_service();
        let initial_click = {
            let st = lock_or_poison(&service.shared_config);
            st.config.settings.click_hold_ms
        };
        let target_click = if initial_click == 77 { 88 } else { 77 };

        // 复现旧快照写入顺序：主线程先持有 persist_lock，模拟后台 flush 已准备写入新配置；
        // 工作线程调用 persist_runtime_flag_best_effort。修复后该函数必须先等锁、再在锁内取最新快照，
        // 因此主线程期间写入的 masterEnabled 不会被工作线程的旧快照覆盖。
        let guard = lock_or_poison(&service.persist_lock);
        let worker_service = Arc::clone(&service);
        let handle = std::thread::spawn(move || {
            worker_service
                .persist_runtime_flag_best_effort(|c| c.settings.click_hold_ms = target_click);
        });
        // 给工作线程时间进入等待（旧实现会在此前先克隆旧快照并阻塞在锁上）。
        std::thread::sleep(Duration::from_millis(60));

        let latest = {
            let mut st = lock_or_poison(&service.shared_config);
            st.config.master_enabled = true;
            st.config.clone()
        };
        profile_store::save_to_dir(dir.path(), &latest).expect("simulate background flush write");
        drop(guard);
        handle.join().expect("join worker");

        let disk = read_disk_config(dir.path());
        assert_eq!(
            disk["masterEnabled"],
            serde_json::json!(true),
            "工作线程不得用旧快照覆盖后台写入的新配置: {disk}"
        );
        assert_eq!(
            disk["settings"]["clickHoldMs"],
            serde_json::json!(target_click),
            "工作线程的运行时标志更新必须保留: {disk}"
        );
        service.shutdown();
    }

    #[test]
    fn background_flush_and_mutate_config_do_not_overwrite_each_other() {
        use std::sync::atomic::AtomicBool;

        let (service, dir) = start_test_service();
        let stop_flush = Arc::new(AtomicBool::new(false));
        let flush_service = Arc::clone(&service);
        let flush_stop = Arc::clone(&stop_flush);
        // 模拟后台 flush 持续按最新 shared_config 落盘，同时同步 mutate_config 持续保存新配置。
        let flush_thread = std::thread::spawn(move || {
            while !flush_stop.load(Ordering::Relaxed) {
                flush_service.update_runtime_flag_and_flush_async(|c| {
                    c.master_enabled = !c.master_enabled;
                });
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let mutate_service = Arc::clone(&service);
        let mutate_thread = std::thread::spawn(move || {
            for i in 0..40u32 {
                mutate_service
                    .mutate_config(|c| {
                        c.settings.click_hold_ms = 100 + i;
                        Ok(())
                    })
                    .expect("mutate config");
            }
        });
        mutate_thread.join().expect("join mutate thread");
        stop_flush.store(true, Ordering::Relaxed);
        flush_thread.join().expect("join flush thread");
        // 等待后台 flush 队列处理完：同步写一次最新配置（共享 persist_lock 保证与后台 flush 串行）。
        service.persist_runtime_flag_best_effort(|_| {});
        let memory = {
            let st = lock_or_poison(&service.shared_config);
            serde_json::to_value(&st.config).expect("serialize memory config")
        };
        let disk = read_disk_config(dir.path());
        assert_eq!(
            disk, memory,
            "后台 flush 与同步保存不得互相覆盖导致磁盘与内存配置不一致"
        );
        assert_eq!(
            memory["settings"]["clickHoldMs"],
            serde_json::json!(139),
            "最后一次 mutate_config 的更新必须保留: {memory}"
        );
        service.shutdown();
    }
}
