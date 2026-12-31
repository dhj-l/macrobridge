//! G HUB Lua 沙箱运行时会话管理器（阶段 0，ADR 0009）。
//!
//! 职责：
//! - 为当前激活方案中绑定的每个 `executionMode = "luaRuntime"` 宏维护**一个** Lua 5.1 沙箱实例
//!   （同一脚本绑定 X1/X2 共用实例，事件按队列串行派发）；
//! - 每个实例在专用 OS 线程创建/运行/销毁 Lua VM（绝不在 Tauri/引擎/钩子线程执行 Lua）；
//! - 脚本动作通过 `RuntimeHost` 发到引擎运行时动作通道，由引擎统一记账本/限流/`InputSink`；
//! - 方案切换、总开关关闭、急停、退出、绑定变更、脚本错误时发送 `PROFILE_DEACTIVATED`
//!   并通知引擎结束会话释放账本；
//! - 物理鼠标按键状态由引擎宿主线程维护的共享原子位掩码提供（排除注入事件）。

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use core_types::{
    EngineControlCommand, ExecutionMode, InputAction, KeyRef, LogLevel, MacroMouseButton,
    RunOutcome,
};
use crossbeam_channel::{Receiver, Sender};
use ghub_lua_runtime::{
    RuntimeAbort, RuntimeConfig, RuntimeEngine, RuntimeError, RuntimeErrorKind, RuntimeHost,
};

use win_platform::timer::HighResWaitTimer;

use crate::logging::LogHub;
use crate::state::{lock_or_recover, ConfigState};

const SESSION_EVENT_QUEUE_CAPACITY: usize = 64;
const MAX_LOG_LINES_PER_SESSION: u32 = 400;
const MAX_LOG_LINE_CHARS: usize = 500;
const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_millis(1_500);
const DEACTIVATE_WAIT_TIMEOUT: Duration = Duration::from_millis(800);
/// `PROFILE_DEACTIVATED` 独立执行时限：普通停止仍允许脚本释放自身输入，但绝不能长期阻塞会话回收。
pub const DEACTIVATE_MAX_DURATION_MS: u64 = 500;

/// 测试注入选项：虚拟时钟让 15 秒脚本在毫秒级完成；生产使用默认值（真实等待）。
#[derive(Clone, Default)]
pub struct RuntimeTestOptions {
    /// true 时 `Sleep` 不真实等待，仅累加虚拟毫秒（集成测试用）。
    pub virtual_time: bool,
    /// 每次虚拟 Sleep 后回调（参数为累计虚拟毫秒），测试可在此注入物理松开/急停。
    pub on_virtual_sleep: Option<Arc<dyn Fn(u64) + Send + Sync>>,
}

pub struct RuntimeManager {
    shared_config: Arc<Mutex<ConfigState>>,
    runtime_tx: Sender<EngineControlCommand>,
    timer: Arc<HighResWaitTimer>,
    log_hub: Arc<LogHub>,
    physical_mouse: Arc<AtomicU8>,
    shutdown: Arc<AtomicBool>,
    test_options: RuntimeTestOptions,
    sessions: Arc<Mutex<HashMap<String, Arc<SessionEntry>>>>,
    /// 已从 `sessions` 移除但脚本线程尚未退出的会话（例如正在执行 `PROFILE_DEACTIVATED`），
    /// 供急停 `hard_stop_all` 置位 `hard_cancel` 立即中断并回收线程。
    deactivating: Arc<Mutex<Vec<Arc<SessionEntry>>>>,
    /// 串行化 `sync_active_profile` / `on_profile_switched` / `restart_all`，避免并发同步重复启动或互相覆盖。
    sync_lock: Mutex<()>,
}

struct SessionEntry {
    session_id: String,
    macro_name: String,
    fingerprint: u64,
    abort: Arc<AtomicBool>,
    /// 急停/强制停止标志：置位后跳过 `PROFILE_DEACTIVATED`、立即中断 `Sleep` 与死循环。
    hard_cancel: Arc<AtomicBool>,
    wake: Arc<WakeSignal>,
    stop_tx: Sender<()>,
    event_tx: Sender<(String, i64)>,
    finished: Arc<AtomicBool>,
    dropped_events: AtomicU64,
}

struct WakeSignal {
    mutex: Mutex<()>,
    cv: Condvar,
}

impl WakeSignal {
    fn new() -> Self {
        Self {
            mutex: Mutex::new(()),
            cv: Condvar::new(),
        }
    }

    fn notify_all(&self) {
        let _guard = lock_or_recover(&self.mutex);
        self.cv.notify_all();
    }
}

#[derive(Clone)]
struct RuntimeMacroSpec {
    macro_id: String,
    macro_name: String,
    source: String,
    fingerprint: u64,
    click_hold_ms: u32,
    action_map: [MacroMouseButton; 5],
}

fn hash_spec(
    macro_id: &str,
    revision: u64,
    source: &str,
    click_hold_ms: u32,
    action_map: &[MacroMouseButton],
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    macro_id.hash(&mut h);
    revision.hash(&mut h);
    source.hash(&mut h);
    click_hold_ms.hash(&mut h);
    for b in action_map {
        b.as_str().hash(&mut h);
    }
    h.finish()
}

fn action_map_from_settings(map: &[MacroMouseButton]) -> [MacroMouseButton; 5] {
    if map.len() == 5 {
        [map[0], map[1], map[2], map[3], map[4]]
    } else {
        [
            MacroMouseButton::Left,
            MacroMouseButton::Middle,
            MacroMouseButton::Right,
            MacroMouseButton::X1,
            MacroMouseButton::X2,
        ]
    }
}

impl RuntimeManager {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        shared_config: Arc<Mutex<ConfigState>>,
        runtime_tx: Sender<EngineControlCommand>,
        timer: Arc<HighResWaitTimer>,
        log_hub: Arc<LogHub>,
        physical_mouse: Arc<AtomicU8>,
        shutdown: Arc<AtomicBool>,
        test_options: RuntimeTestOptions,
    ) -> Self {
        Self {
            shared_config,
            runtime_tx,
            timer,
            log_hub,
            physical_mouse,
            shutdown,
            test_options,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            deactivating: Arc::new(Mutex::new(Vec::new())),
            sync_lock: Mutex::new(()),
        }
    }

    /// 引擎派发的运行时宏触发事件：投递到对应宏实例的有界事件队列（满则丢弃并节流告警）。
    pub fn dispatch_engine_event(&self, macro_id: &str, event: String, arg: i64) {
        let entry = {
            let map = lock_or_recover(&self.sessions);
            map.get(macro_id).cloned()
        };
        let Some(entry) = entry else {
            return;
        };
        if entry.abort.load(Ordering::SeqCst) {
            return;
        }
        match entry.event_tx.try_send((event, arg)) {
            Ok(()) => {}
            Err(crossbeam_channel::TrySendError::Full(_)) => {
                let n = entry.dropped_events.fetch_add(1, Ordering::Relaxed) + 1;
                if n == 1 || n % 20 == 0 {
                    self.log_hub.warn(
                        Some("LUA_RUNTIME_EVENT_QUEUE_FULL"),
                        format!(
                            "沙箱运行时脚本「{}」事件队列已满，已丢弃 {n} 个事件（脚本可能未及时响应）",
                            entry.macro_name
                        ),
                    );
                }
            }
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => {}
        }
    }

    /// 当前激活方案切换后调用：停掉旧实例（发送 PROFILE_DEACTIVATED）并为新方案启动实例。
    pub fn on_profile_switched(&self) {
        let _sync_guard = lock_or_recover(&self.sync_lock);
        self.deactivate_all("切换方案");
        self.sync_active_profile_locked();
    }

    /// 按当前配置/激活方案对齐运行时会话：多余的停止、指纹变化的重启、缺失的启动。
    pub fn sync_active_profile(&self) {
        let _sync_guard = lock_or_recover(&self.sync_lock);
        self.sync_active_profile_locked();
    }

    fn sync_active_profile_locked(&self) {
        let specs = self.desired_specs();
        let to_stop: Vec<Arc<SessionEntry>> = {
            let mut map = lock_or_recover(&self.sessions);
            let stop_keys: Vec<String> = map
                .iter()
                .filter(|(macro_id, entry)| match specs.get(*macro_id) {
                    Some(spec) => spec.fingerprint != entry.fingerprint,
                    None => true,
                })
                .map(|(k, _)| k.clone())
                .collect();
            stop_keys
                .into_iter()
                .filter_map(|k| map.remove(&k))
                .collect()
        };
        for entry in to_stop {
            self.signal_stop(&entry, "方案/绑定/配置变更");
        }
        for (macro_id, spec) in specs {
            let already = lock_or_recover(&self.sessions).contains_key(&macro_id);
            if !already {
                self.start_session(spec);
            }
        }
    }

    /// 重启全部运行时会话（设置中的点击保持时长/动作按钮映射变更后生效）。
    pub fn restart_all(&self) {
        let _sync_guard = lock_or_recover(&self.sync_lock);
        self.deactivate_all("全局设置变更");
        self.sync_active_profile_locked();
    }

    /// 急停/强制停止：立即置位 `hard_cancel` 并唤醒所有会话（含正在执行 `PROFILE_DEACTIVATED` 的会话），
    /// 跳过停用回调、打断 `Sleep` 与死循环。返回被强制停止的会话数。
    pub fn hard_stop_all(&self, reason: &str) -> usize {
        let entries: Vec<Arc<SessionEntry>> = {
            let mut map = lock_or_recover(&self.sessions);
            let keys: Vec<String> = map.keys().cloned().collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        // 与普通停用一致：被硬取消的会话立即进入 `deactivating` 追踪列表，直到脚本线程真正退出
        // （`remove_session_entry`）才移除；这样 `deactivating_session_count()` 在急停返回后反映的是
        // 尚未结束的脚本线程而不是提前清零，调用方/测试可据此等待线程真实结束。
        let to_signal: Vec<Arc<SessionEntry>> = {
            let mut list = lock_or_recover(&self.deactivating);
            for entry in &entries {
                if !list.iter().any(|e| e.session_id == entry.session_id) {
                    list.push(Arc::clone(entry));
                }
            }
            list.clone()
        };
        for entry in &to_signal {
            self.signal_hard_stop(entry, reason);
        }
        to_signal.len()
    }

    /// 停止指定会话 ID（供 `stop_task` 使用）。
    pub fn stop_by_task_id(&self, task_id: &str) {
        let entry = {
            let mut map = lock_or_recover(&self.sessions);
            let key = map
                .iter()
                .find(|(_, e)| e.session_id == task_id)
                .map(|(k, _)| k.clone());
            key.and_then(|k| map.remove(&k))
        };
        if let Some(entry) = entry {
            self.signal_stop(&entry, "用户停止任务");
        }
    }

    /// 引擎拒绝启动会话（如并发已满）：立即停止并移除对应脚本线程，避免脚本空跑后动作被丢弃。
    pub fn reject_session(&self, session_id: &str, reason: &str) {
        let entry = {
            let mut map = lock_or_recover(&self.sessions);
            let key = map
                .iter()
                .find(|(_, e)| e.session_id == session_id)
                .map(|(k, _)| k.clone());
            key.and_then(|k| map.remove(&k))
        };
        if let Some(entry) = entry {
            self.signal_stop(&entry, reason);
        }
    }

    /// 引擎侧已不存在对应运行时任务（急停/切方案/限流熔断/故障保护等）时，停止对应脚本线程。
    pub fn stop_missing_from_engine(&self, active_task_ids: &HashSet<String>) {
        let to_stop: Vec<Arc<SessionEntry>> = {
            let mut map = lock_or_recover(&self.sessions);
            let missing: Vec<String> = map
                .iter()
                .filter(|(_, e)| !active_task_ids.contains(&e.session_id))
                .map(|(k, _)| k.clone())
                .collect();
            missing.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        for entry in to_stop {
            self.signal_stop(&entry, "引擎会话已结束");
        }
    }

    /// 停止全部运行时会话并等待线程退出（退出流程调用）。
    pub fn shutdown(&self) {
        let entries = self.deactivate_all("应用退出");
        let start = Instant::now();
        while start.elapsed() < SHUTDOWN_WAIT_TIMEOUT {
            if entries.iter().all(|e| e.finished.load(Ordering::SeqCst)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 停止全部会话（发送 PROFILE_DEACTIVATED 并等待脚本线程尽量退出）。
    /// 超过等待时限仍未退出的会话（例如 `PROFILE_DEACTIVATED` 中卡住）会被置位 `hard_cancel` 强制中断。
    fn deactivate_all(&self, reason: &str) -> Vec<Arc<SessionEntry>> {
        let entries: Vec<Arc<SessionEntry>> = {
            let mut map = lock_or_recover(&self.sessions);
            let keys: Vec<String> = map.keys().cloned().collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        if entries.is_empty() {
            return entries;
        }
        for entry in &entries {
            self.signal_stop(entry, reason);
        }
        let start = Instant::now();
        while start.elapsed() < DEACTIVATE_WAIT_TIMEOUT {
            if entries.iter().all(|e| e.finished.load(Ordering::SeqCst)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        for entry in &entries {
            if !entry.finished.load(Ordering::SeqCst) {
                self.signal_hard_stop(entry, reason);
            }
        }
        entries
    }

    pub fn active_session_count(&self) -> usize {
        lock_or_recover(&self.sessions).len()
    }

    /// 已从活动会话表移除但脚本线程尚未退出的会话数（正在执行 `PROFILE_DEACTIVATED` 或收尾）。
    pub fn deactivating_session_count(&self) -> usize {
        lock_or_recover(&self.deactivating).len()
    }

    /// 当前物理鼠标按键位掩码（测试/诊断用）。
    pub fn physical_mouse_mask(&self) -> u8 {
        self.physical_mouse.load(Ordering::SeqCst)
    }

    fn signal_stop(&self, entry: &Arc<SessionEntry>, reason: &str) {
        entry.abort.store(true, Ordering::SeqCst);
        let _ = entry.stop_tx.try_send(());
        entry.wake.notify_all();
        // 记录到停用中列表：线程尚未退出前若发生急停，hard_stop_all 仍能置位 hard_cancel 立即中断。
        let mut list = lock_or_recover(&self.deactivating);
        if !list.iter().any(|e| e.session_id == entry.session_id) {
            list.push(Arc::clone(entry));
        }
        drop(list);
        self.log_hub.info(format!(
            "正在停用沙箱运行时脚本「{}」（{reason}）",
            entry.macro_name
        ));
    }

    fn signal_hard_stop(&self, entry: &Arc<SessionEntry>, reason: &str) {
        entry.hard_cancel.store(true, Ordering::SeqCst);
        entry.abort.store(true, Ordering::SeqCst);
        let _ = entry.stop_tx.try_send(());
        entry.wake.notify_all();
        self.log_hub.info(format!(
            "正在强制停止沙箱运行时脚本「{}」（{reason}：跳过停用回调并立即中断）",
            entry.macro_name
        ));
    }

    fn desired_specs(&self) -> HashMap<String, RuntimeMacroSpec> {
        let st = lock_or_recover(&self.shared_config);
        let cfg = &st.config;
        let Some(profile) = cfg
            .profile(&cfg.active_profile_id)
            .or_else(|| cfg.sorted_profiles().into_iter().next())
        else {
            return HashMap::new();
        };
        let click_hold_ms = cfg.settings.click_hold_ms;
        let action_map = action_map_from_settings(&cfg.settings.ghub_action_button_map);
        let mut specs: HashMap<String, RuntimeMacroSpec> = HashMap::new();
        for binding in profile
            .bindings
            .iter()
            .chain(profile.layers.iter().flat_map(|l| l.bindings.iter()))
        {
            for macro_id in binding.required_macro_ids() {
                if specs.contains_key(macro_id) {
                    continue;
                }
                let Some(m) = cfg.macros.get(macro_id) else {
                    continue;
                };
                if m.execution_mode != ExecutionMode::LuaRuntime {
                    continue;
                }
                let Some(source) = m.source_text.clone() else {
                    continue;
                };
                let fingerprint = hash_spec(&m.id, m.revision, &source, click_hold_ms, &action_map);
                specs.insert(
                    macro_id.to_string(),
                    RuntimeMacroSpec {
                        macro_id: macro_id.to_string(),
                        macro_name: m.name.clone(),
                        source,
                        fingerprint,
                        click_hold_ms,
                        action_map,
                    },
                );
            }
        }
        specs
    }

    fn start_session(&self, spec: RuntimeMacroSpec) {
        if self.shutdown.load(Ordering::Acquire) {
            return;
        }
        let session_id = profile_store::new_entity_id();
        let (event_tx, event_rx) =
            crossbeam_channel::bounded::<(String, i64)>(SESSION_EVENT_QUEUE_CAPACITY);
        let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(1);
        let abort = Arc::new(AtomicBool::new(false));
        let hard_cancel = Arc::new(AtomicBool::new(false));
        let in_deactivate = Arc::new(AtomicBool::new(false));
        let fatal: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let wake = Arc::new(WakeSignal::new());
        let finished = Arc::new(AtomicBool::new(false));

        let entry = Arc::new(SessionEntry {
            session_id: session_id.clone(),
            macro_name: spec.macro_name.clone(),
            fingerprint: spec.fingerprint,
            abort: abort.clone(),
            hard_cancel: hard_cancel.clone(),
            wake: wake.clone(),
            stop_tx,
            event_tx,
            finished: finished.clone(),
            dropped_events: AtomicU64::new(0),
        });
        lock_or_recover(&self.sessions).insert(spec.macro_id.clone(), entry);

        if self
            .runtime_tx
            .send(EngineControlCommand::StartRuntimeSession {
                session_id: session_id.clone(),
                macro_id: spec.macro_id.clone(),
                macro_name: spec.macro_name.clone(),
            })
            .is_err()
        {
            lock_or_recover(&self.sessions).remove(&spec.macro_id);
            finished.store(true, Ordering::SeqCst);
            return;
        }
        self.timer.wake();

        let host = AppRuntimeHost {
            session_id: session_id.clone(),
            macro_name: spec.macro_name.clone(),
            runtime_tx: self.runtime_tx.clone(),
            timer: self.timer.clone(),
            log_hub: self.log_hub.clone(),
            physical_mouse: self.physical_mouse.clone(),
            abort: abort.clone(),
            hard_cancel: hard_cancel.clone(),
            in_deactivate: in_deactivate.clone(),
            fatal,
            wake: wake.clone(),
            deadline: Instant::now() + Duration::from_secs(600),
            virtual_time: self.test_options.virtual_time,
            on_virtual_sleep: self.test_options.on_virtual_sleep.clone(),
            now_ms: 0,
            real_start: Instant::now(),
            click_hold_ms: spec.click_hold_ms,
            log_count: 0,
        };
        let runtime_config = RuntimeConfig {
            action_button_map: spec.action_map,
            ..RuntimeConfig::default()
        };
        let args = SessionThreadArgs {
            session_id: session_id.clone(),
            macro_id: spec.macro_id.clone(),
            macro_name: spec.macro_name.clone(),
            source: spec.source,
            runtime_config,
            host,
            event_rx,
            stop_rx,
            abort,
            hard_cancel,
            in_deactivate,
            wake,
            finished: finished.clone(),
            sessions: self.sessions.clone(),
            deactivating: self.deactivating.clone(),
            log_hub: self.log_hub.clone(),
            runtime_tx: self.runtime_tx.clone(),
            timer: self.timer.clone(),
            shutdown: self.shutdown.clone(),
        };
        let short_id: String = session_id.chars().take(8).collect();
        let spawn_result = std::thread::Builder::new()
            .name(format!("macrobridge-lua-runtime-{short_id}"))
            .spawn(move || run_session_thread(args));
        if spawn_result.is_err() {
            lock_or_recover(&self.sessions).remove(&spec.macro_id);
            finished.store(true, Ordering::SeqCst);
            let _ = self
                .runtime_tx
                .send(EngineControlCommand::EndRuntimeSession {
                    session_id,
                    outcome: RunOutcome::InputSendFailed,
                });
            self.timer.wake();
            self.log_hub.error(
                Some("LUA_RUNTIME_THREAD_FAILED"),
                format!("创建沙箱运行时线程失败：宏「{}」", spec.macro_name),
            );
        }
    }
}

struct SessionThreadArgs {
    session_id: String,
    macro_id: String,
    macro_name: String,
    source: String,
    runtime_config: RuntimeConfig,
    host: AppRuntimeHost,
    event_rx: Receiver<(String, i64)>,
    stop_rx: Receiver<()>,
    abort: Arc<AtomicBool>,
    hard_cancel: Arc<AtomicBool>,
    in_deactivate: Arc<AtomicBool>,
    wake: Arc<WakeSignal>,
    finished: Arc<AtomicBool>,
    sessions: Arc<Mutex<HashMap<String, Arc<SessionEntry>>>>,
    deactivating: Arc<Mutex<Vec<Arc<SessionEntry>>>>,
    log_hub: Arc<LogHub>,
    runtime_tx: Sender<EngineControlCommand>,
    timer: Arc<HighResWaitTimer>,
    shutdown: Arc<AtomicBool>,
}

fn remove_session_entry(
    sessions: &Arc<Mutex<HashMap<String, Arc<SessionEntry>>>>,
    deactivating: &Arc<Mutex<Vec<Arc<SessionEntry>>>>,
    macro_id: &str,
    session_id: &str,
) {
    let mut map = lock_or_recover(sessions);
    if map
        .get(macro_id)
        .map(|e| e.session_id == session_id)
        .unwrap_or(false)
    {
        map.remove(macro_id);
    }
    drop(map);
    lock_or_recover(deactivating).retain(|e| e.session_id != session_id);
}

/// `PROFILE_DEACTIVATED` 派发失败分类日志：超时必须显式告警（避免静默 500ms 超时），
/// 急停硬取消（`Cancelled`）保持静默不产生误导性告警；其他普通/内存/加载错误记录 Warning。
fn log_deactivate_failure(log_hub: &LogHub, macro_name: &str, err: &RuntimeError) {
    match err.kind {
        RuntimeErrorKind::Cancelled => {}
        RuntimeErrorKind::TimeLimit => log_hub.warn(
            Some("LUA_RUNTIME_DEACTIVATE_TIMEOUT"),
            format!(
                "沙箱运行时脚本「{macro_name}」处理 PROFILE_DEACTIVATED 超过 {DEACTIVATE_MAX_DURATION_MS} ms 上限，已强制结束停用并交由引擎账本兜底释放已按下输入：{}",
                err.message
            ),
        ),
        _ => log_hub.warn(
            Some("LUA_RUNTIME_DEACTIVATE_ERROR"),
            format!(
                "沙箱运行时脚本「{macro_name}」处理 PROFILE_DEACTIVATED 时出错（宿主账本仍会兜底释放）：{}",
                err.message
            ),
        ),
    }
}

fn run_session_thread(args: SessionThreadArgs) {
    run_session_thread_guarded(args, run_session_thread_inner);
}

/// 会话线程统一收尾保护：正常返回、提前 return 与 panic 都必须完成
/// `finished=true` / `wake.notify_all` / `EndRuntimeSession` / 从 `sessions` 与 `deactivating` 移除。
/// panic 被 `catch_unwind` 捕获后记录 `LUA_RUNTIME_PANIC`；`SessionThreadFinalizer::drop` 作为
/// 收尾路径自身异常展开时的最终兜底（不得 unwrap/expect/panic）。
fn run_session_thread_guarded<F>(args: SessionThreadArgs, inner: F)
where
    F: FnOnce(SessionThreadArgs) -> SessionExit,
{
    let mut finalizer = SessionThreadFinalizer::new(&args);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner(args))) {
        Ok(exit) => finalizer.finish(exit),
        Err(payload) => finalizer.panic_cleanup(payload.as_ref()),
    }
}

struct SessionExit {
    outcome: RunOutcome,
    /// 正常退出时输出「已停止」Info；加载失败路径沿用既有行为不输出该条。
    log_stopped: bool,
}

fn panic_payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&'static str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "未知 panic 负载".to_string()
    }
}

struct SessionThreadFinalizer {
    session_id: String,
    macro_id: String,
    macro_name: String,
    wake: Arc<WakeSignal>,
    finished: Arc<AtomicBool>,
    sessions: Arc<Mutex<HashMap<String, Arc<SessionEntry>>>>,
    deactivating: Arc<Mutex<Vec<Arc<SessionEntry>>>>,
    log_hub: Arc<LogHub>,
    runtime_tx: Sender<EngineControlCommand>,
    timer: Arc<HighResWaitTimer>,
    end_sent: bool,
}

impl SessionThreadFinalizer {
    fn new(args: &SessionThreadArgs) -> Self {
        Self {
            session_id: args.session_id.clone(),
            macro_id: args.macro_id.clone(),
            macro_name: args.macro_name.clone(),
            wake: Arc::clone(&args.wake),
            finished: Arc::clone(&args.finished),
            sessions: Arc::clone(&args.sessions),
            deactivating: Arc::clone(&args.deactivating),
            log_hub: Arc::clone(&args.log_hub),
            runtime_tx: args.runtime_tx.clone(),
            timer: Arc::clone(&args.timer),
            end_sent: false,
        }
    }

    /// 幂等发送 `EndRuntimeSession`（至多一次，避免 panic 兜底路径与正常路径重复发送）。
    fn send_end(&mut self, outcome: RunOutcome) {
        if self.end_sent {
            return;
        }
        self.end_sent = true;
        let _ = self
            .runtime_tx
            .send(EngineControlCommand::EndRuntimeSession {
                session_id: self.session_id.clone(),
                outcome,
            });
        self.timer.wake();
    }

    fn complete(&mut self) {
        self.finished.store(true, Ordering::SeqCst);
        self.wake.notify_all();
        remove_session_entry(
            &self.sessions,
            &self.deactivating,
            &self.macro_id,
            &self.session_id,
        );
    }

    fn finish(&mut self, exit: SessionExit) {
        self.send_end(exit.outcome);
        if exit.log_stopped {
            self.log_hub
                .info(format!("沙箱运行时脚本「{}」已停止", self.macro_name));
        }
        self.complete();
    }

    fn panic_cleanup(&mut self, payload: &(dyn std::any::Any + Send)) {
        let detail = panic_payload_text(payload);
        self.log_hub.error(
            Some("LUA_RUNTIME_PANIC"),
            format!(
                "沙箱运行时脚本「{}」会话线程发生 panic，已强制清理会话并交由引擎账本兜底释放已按下输入：{detail}",
                self.macro_name
            ),
        );
        self.send_end(RunOutcome::InputSendFailed);
        self.complete();
    }
}

impl Drop for SessionThreadFinalizer {
    fn drop(&mut self) {
        if self.finished.load(Ordering::SeqCst) {
            return;
        }
        // 最后兜底：收尾流程本身异常展开（或未走 finish/panic_cleanup）时仍必须清理状态并通知引擎，
        // 全程不得 panic（二次 panic 会导致进程 abort）。
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.send_end(RunOutcome::InputSendFailed);
            self.complete();
        }));
        let log_hub = Arc::clone(&self.log_hub);
        let macro_name = self.macro_name.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            log_hub.error(
                Some("LUA_RUNTIME_PANIC"),
                format!(
                    "沙箱运行时脚本「{macro_name}」会话线程异常终止（panic/收尾失败），已强制清理会话并交由引擎账本兜底释放已按下输入"
                ),
            );
        }));
    }
}

fn run_session_thread_inner(args: SessionThreadArgs) -> SessionExit {
    let SessionThreadArgs {
        macro_name,
        source,
        runtime_config,
        host,
        event_rx,
        stop_rx,
        abort,
        hard_cancel,
        in_deactivate,
        log_hub,
        shutdown,
        ..
    } = args;

    let mut engine = match RuntimeEngine::load(&source, runtime_config, Box::new(host)) {
        Ok(e) => e,
        Err(err) => {
            // 顶层加载阶段与 OnEvent 共用 hook/取消/超时/内存上限保护：取消/超时/内存超限给出明确原因并结束会话。
            match err.kind {
                RuntimeErrorKind::Cancelled => log_hub.info(format!(
                    "沙箱运行时脚本「{macro_name}」在加载阶段被取消，会话已结束：{}",
                    err.message
                )),
                RuntimeErrorKind::TimeLimit => log_hub.error(
                    Some("LUA_RUNTIME_TIME_LIMIT"),
                    format!(
                        "沙箱运行时脚本「{macro_name}」顶层代码执行超过时长上限，已强制终止：{}",
                        err.message
                    ),
                ),
                RuntimeErrorKind::MemoryLimit => log_hub.error(
                    Some("LUA_RUNTIME_MEMORY_LIMIT"),
                    format!(
                        "沙箱运行时脚本「{macro_name}」顶层代码触发内存上限，已安全终止：{}",
                        err.message
                    ),
                ),
                RuntimeErrorKind::LoadError | RuntimeErrorKind::LuaError => log_hub.error(
                    Some("LUA_RUNTIME_LOAD_FAILED"),
                    format!(
                        "沙箱运行时脚本「{macro_name}」加载失败（不会运行任何动作）：{}",
                        err.message
                    ),
                ),
            }
            return SessionExit {
                outcome: RunOutcome::InputSendFailed,
                log_stopped: false,
            };
        }
    };

    log_hub.info(format!(
        "已启动沙箱运行时脚本「{macro_name}」（Lua 5.1 隔离沙箱，单实例串行处理事件）"
    ));
    if let Err(err) = engine.dispatch_event("PROFILE_ACTIVATED", 0) {
        if err.kind != RuntimeErrorKind::Cancelled {
            log_hub.warn(
                Some("LUA_RUNTIME_ACTIVATED_ERROR"),
                format!(
                    "沙箱运行时脚本「{macro_name}」处理 PROFILE_ACTIVATED 时出错：{}",
                    err.message
                ),
            );
        }
    }

    let mut outcome = RunOutcome::Completed;
    loop {
        if shutdown.load(Ordering::Acquire)
            || abort.load(Ordering::SeqCst)
            || hard_cancel.load(Ordering::SeqCst)
        {
            break;
        }
        let next_event = crossbeam_channel::select! {
            recv(event_rx) -> msg => msg.ok(),
            recv(stop_rx) -> _ => None,
        };
        let Some((event, arg)) = next_event else {
            break;
        };
        match engine.dispatch_event(&event, arg) {
            Ok(()) => {}
            Err(err) => match err.kind {
                RuntimeErrorKind::Cancelled => {
                    log_hub.info(format!(
                        "沙箱运行时脚本「{macro_name}」执行被中断（{event}）"
                    ));
                    break;
                }
                RuntimeErrorKind::TimeLimit => {
                    log_hub.error(
                        Some("LUA_RUNTIME_TIME_LIMIT"),
                        format!(
                            "沙箱运行时脚本「{macro_name}」单次事件执行超过最大时长上限，已强制终止：{}",
                            err.message
                        ),
                    );
                    outcome = RunOutcome::StoppedByUser;
                    break;
                }
                RuntimeErrorKind::MemoryLimit => {
                    log_hub.error(
                        Some("LUA_RUNTIME_MEMORY_LIMIT"),
                        format!(
                            "沙箱运行时脚本「{macro_name}」触发内存上限，已安全终止：{}",
                            err.message
                        ),
                    );
                    outcome = RunOutcome::StoppedByUser;
                    break;
                }
                RuntimeErrorKind::LuaError | RuntimeErrorKind::LoadError => {
                    log_hub.error(
                        Some("LUA_RUNTIME_ERROR"),
                        format!(
                            "沙箱运行时脚本「{macro_name}」运行出错，已停止并释放输入：{}",
                            err.message
                        ),
                    );
                    outcome = RunOutcome::InputSendFailed;
                    break;
                }
            },
        }
        if abort.load(Ordering::SeqCst) || hard_cancel.load(Ordering::SeqCst) {
            break;
        }
    }

    // 停用/切换/关闭时尝试让脚本执行 PROFILE_DEACTIVATED（releaseHeldInputs）；急停硬取消时跳过。
    // 普通停止仍允许执行，但有独立短时限（DEACTIVATE_MAX_DURATION_MS）且可被 hard_cancel 立即中断。
    if !hard_cancel.load(Ordering::SeqCst) {
        in_deactivate.store(true, Ordering::SeqCst);
        if let Err(err) =
            engine.dispatch_event_with_limit("PROFILE_DEACTIVATED", 0, DEACTIVATE_MAX_DURATION_MS)
        {
            log_deactivate_failure(&log_hub, &macro_name, &err);
        }
        in_deactivate.store(false, Ordering::SeqCst);
    }

    SessionExit {
        outcome,
        log_stopped: true,
    }
}

struct AppRuntimeHost {
    session_id: String,
    macro_name: String,
    runtime_tx: Sender<EngineControlCommand>,
    timer: Arc<HighResWaitTimer>,
    log_hub: Arc<LogHub>,
    physical_mouse: Arc<AtomicU8>,
    abort: Arc<AtomicBool>,
    hard_cancel: Arc<AtomicBool>,
    in_deactivate: Arc<AtomicBool>,
    fatal: Arc<Mutex<Option<String>>>,
    wake: Arc<WakeSignal>,
    /// 引擎同步的当前执行截止时间：`sleep_ms` 不得晚于该时刻返回（到达后由 Lua hook 判定超时）。
    deadline: Instant,
    virtual_time: bool,
    on_virtual_sleep: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    now_ms: u64,
    real_start: Instant,
    click_hold_ms: u32,
    log_count: u32,
}

impl AppRuntimeHost {
    fn send_action(&self, action: InputAction) -> Result<(), RuntimeAbort> {
        self.runtime_tx
            .send(EngineControlCommand::RuntimeSessionActions {
                session_id: self.session_id.clone(),
                actions: vec![action],
            })
            .map_err(|_| RuntimeAbort::HostError("引擎已停止，无法发送输入动作".to_string()))?;
        self.timer.wake();
        Ok(())
    }

    fn is_stopped(&self) -> bool {
        if self.hard_cancel.load(Ordering::SeqCst) {
            return true;
        }
        if self.in_deactivate.load(Ordering::SeqCst) {
            return false;
        }
        self.abort.load(Ordering::SeqCst) || self.fatal.lock().map(|g| g.is_some()).unwrap_or(false)
    }
}

impl RuntimeHost for AppRuntimeHost {
    fn press_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort> {
        self.send_action(InputAction::KeyDown { key })
    }
    fn release_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort> {
        self.send_action(InputAction::KeyUp { key })
    }
    fn tap_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort> {
        self.send_action(InputAction::KeyDown { key: key.clone() })?;
        if self.click_hold_ms > 0 {
            self.sleep_ms(self.click_hold_ms)?;
        }
        self.send_action(InputAction::KeyUp { key })
    }
    fn press_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        self.send_action(InputAction::MouseDown { button })
    }
    fn release_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        self.send_action(InputAction::MouseUp { button })
    }
    fn tap_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        self.send_action(InputAction::MouseDown { button })?;
        if self.click_hold_ms > 0 {
            self.sleep_ms(self.click_hold_ms)?;
        }
        self.send_action(InputAction::MouseUp { button })
    }
    fn sleep_ms(&mut self, ms: u32) -> Result<(), RuntimeAbort> {
        if self.is_stopped() {
            return Err(RuntimeAbort::Cancelled);
        }
        if self.virtual_time {
            self.now_ms = self.now_ms.saturating_add(u64::from(ms));
            if let Some(cb) = &self.on_virtual_sleep {
                cb(self.now_ms);
            }
            if self.is_stopped() {
                return Err(RuntimeAbort::Cancelled);
            }
            return Ok(());
        }
        let sleep_deadline = Instant::now() + Duration::from_millis(u64::from(ms));
        // 睡眠不得晚于引擎截止时间（到达后返回 Ok，由 Lua hook 在后续指令判定超时）。
        let deadline = sleep_deadline.min(self.deadline);
        // 经典 condvar 等待循环：必须在持锁后检查 is_stopped() 再 wait_timeout，
        // 这样 abort/hard_cancel 之后 notify_all 不可能落在「检查后、等待前」窗口里丢失唤醒。
        let mut guard = lock_or_recover(&self.wake.mutex);
        loop {
            if self.is_stopped() {
                return Err(RuntimeAbort::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            let (g, _) = self
                .wake
                .cv
                .wait_timeout(guard, deadline.saturating_duration_since(now))
                .unwrap_or_else(|p| p.into_inner());
            guard = g;
        }
    }
    fn is_mouse_button_pressed(&mut self, button: MacroMouseButton) -> bool {
        (self.physical_mouse.load(Ordering::SeqCst) & (1_u8 << button.index())) != 0
    }
    fn now_ms(&mut self) -> u64 {
        if self.virtual_time {
            self.now_ms
        } else {
            self.real_start.elapsed().as_millis() as u64
        }
    }
    fn output_log(&mut self, message: &str) {
        if self.log_count >= MAX_LOG_LINES_PER_SESSION {
            return;
        }
        self.log_count += 1;
        let trimmed = message.trim_end_matches(['\r', '\n']);
        let text: String = trimmed.chars().take(MAX_LOG_LINE_CHARS).collect();
        self.log_hub.push(
            LogLevel::Info,
            None,
            format!("[G HUB Lua {}] {text}", self.macro_name),
        );
    }
    fn unsupported_api(&mut self, name: &str) -> Result<(), RuntimeAbort> {
        let msg = format!("不支持的 G HUB API：{name}（沙箱白名单之外，已停止脚本）");
        if let Ok(mut g) = self.fatal.lock() {
            *g = Some(msg.clone());
        }
        self.log_hub
            .error(Some("LUA_RUNTIME_UNSUPPORTED_API"), msg.clone());
        Err(RuntimeAbort::HostError(msg))
    }
    fn is_cancelled(&self) -> bool {
        self.is_stopped()
    }
    fn fatal_error(&self) -> Option<String> {
        self.fatal.lock().ok().and_then(|g| g.clone())
    }
    fn update_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_for_sleep(
        abort: Arc<AtomicBool>,
        hard_cancel: Arc<AtomicBool>,
        in_deactivate: Arc<AtomicBool>,
        wake: Arc<WakeSignal>,
        deadline: Instant,
    ) -> AppRuntimeHost {
        let (runtime_tx, _rx) = crossbeam_channel::bounded(8);
        AppRuntimeHost {
            session_id: "sess-test".to_string(),
            macro_name: "测试脚本".to_string(),
            runtime_tx,
            timer: Arc::new(HighResWaitTimer::new()),
            log_hub: Arc::new(LogHub::new(None)),
            physical_mouse: Arc::new(AtomicU8::new(0)),
            abort,
            hard_cancel,
            in_deactivate,
            fatal: Arc::new(Mutex::new(None)),
            wake,
            deadline,
            virtual_time: false,
            on_virtual_sleep: None,
            now_ms: 0,
            real_start: Instant::now(),
            click_hold_ms: 10,
            log_count: 0,
        }
    }

    #[test]
    fn real_sleep_is_interrupted_immediately_by_abort_without_lost_wakeup() {
        // 反复压测：abort + notify_all 与 sleep_ms 进入等待竞争，修复后每次都必须毫秒级返回 Cancelled。
        for round in 0..40 {
            let abort = Arc::new(AtomicBool::new(false));
            let hard_cancel = Arc::new(AtomicBool::new(false));
            let in_deactivate = Arc::new(AtomicBool::new(false));
            let wake = Arc::new(WakeSignal::new());
            let mut host = host_for_sleep(
                abort.clone(),
                hard_cancel.clone(),
                in_deactivate.clone(),
                wake.clone(),
                Instant::now() + Duration::from_secs(600),
            );
            let abort_setter = abort.clone();
            let wake_notifier = wake.clone();
            let setter = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(3));
                abort_setter.store(true, Ordering::SeqCst);
                wake_notifier.notify_all();
            });
            let started = Instant::now();
            let res = host.sleep_ms(600_000);
            let elapsed = started.elapsed();
            assert_eq!(res, Err(RuntimeAbort::Cancelled), "round {round}");
            assert!(
                elapsed < Duration::from_millis(200),
                "round {round}: 取消长 Sleep 耗时过长（疑似丢失唤醒）：{elapsed:?}"
            );
            setter.join().expect("setter thread");
        }
    }

    #[test]
    fn hard_cancel_interrupts_sleep_during_deactivate_and_deadline_caps_sleep() {
        // 停用阶段（in_deactivate=true）普通 abort 不打断 Sleep，但 hard_cancel 必须立即打断。
        let abort = Arc::new(AtomicBool::new(false));
        let hard_cancel = Arc::new(AtomicBool::new(false));
        let in_deactivate = Arc::new(AtomicBool::new(true));
        let wake = Arc::new(WakeSignal::new());
        let mut host = host_for_sleep(
            abort.clone(),
            hard_cancel.clone(),
            in_deactivate.clone(),
            wake.clone(),
            Instant::now() + Duration::from_secs(600),
        );
        abort.store(true, Ordering::SeqCst);
        let hard_setter = hard_cancel.clone();
        let wake_notifier = wake.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            hard_setter.store(true, Ordering::SeqCst);
            wake_notifier.notify_all();
        });
        let started = Instant::now();
        let res = host.sleep_ms(600_000);
        let elapsed = started.elapsed();
        assert_eq!(res, Err(RuntimeAbort::Cancelled));
        assert!(
            elapsed < Duration::from_millis(300),
            "hard_cancel 未及时打断：{elapsed:?}"
        );
        setter.join().expect("setter thread");

        // 普通停用阶段无 hard_cancel 时，Sleep 最晚在引擎截止时间返回（由 Lua hook 判定超时）。
        let abort = Arc::new(AtomicBool::new(true));
        let hard_cancel = Arc::new(AtomicBool::new(false));
        let in_deactivate = Arc::new(AtomicBool::new(true));
        let wake = Arc::new(WakeSignal::new());
        let mut host = host_for_sleep(
            abort,
            hard_cancel,
            in_deactivate,
            wake,
            Instant::now() + Duration::from_millis(60),
        );
        let started = Instant::now();
        let res = host.sleep_ms(600_000);
        let elapsed = started.elapsed();
        assert_eq!(res, Ok(()), "到达截止时间应返回 Ok 交由 hook 判定超时");
        assert!(
            elapsed >= Duration::from_millis(40) && elapsed < Duration::from_millis(400),
            "Sleep 必须被引擎截止时间截断：{elapsed:?}"
        );
    }

    fn test_session_entry(session_id: &str) -> Arc<SessionEntry> {
        let (stop_tx, _stop_rx) = crossbeam_channel::bounded::<()>(1);
        let (event_tx, _event_rx) = crossbeam_channel::bounded::<(String, i64)>(1);
        Arc::new(SessionEntry {
            session_id: session_id.to_string(),
            macro_name: "测试 panic 脚本".to_string(),
            fingerprint: 7,
            abort: Arc::new(AtomicBool::new(false)),
            hard_cancel: Arc::new(AtomicBool::new(false)),
            wake: Arc::new(WakeSignal::new()),
            stop_tx,
            event_tx,
            finished: Arc::new(AtomicBool::new(false)),
            dropped_events: AtomicU64::new(0),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_test_session_args(
        session_id: &str,
        macro_id: &str,
        macro_name: &str,
        log_hub: Arc<LogHub>,
        runtime_tx: Sender<EngineControlCommand>,
        sessions: Arc<Mutex<HashMap<String, Arc<SessionEntry>>>>,
        deactivating: Arc<Mutex<Vec<Arc<SessionEntry>>>>,
    ) -> (SessionThreadArgs, Arc<AtomicBool>) {
        let (event_tx, event_rx) = crossbeam_channel::bounded::<(String, i64)>(4);
        let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(1);
        drop(event_tx);
        drop(stop_tx);
        let abort = Arc::new(AtomicBool::new(false));
        let hard_cancel = Arc::new(AtomicBool::new(false));
        let in_deactivate = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(WakeSignal::new());
        let finished = Arc::new(AtomicBool::new(false));
        let timer = Arc::new(HighResWaitTimer::new());
        let host = AppRuntimeHost {
            session_id: session_id.to_string(),
            macro_name: macro_name.to_string(),
            runtime_tx: runtime_tx.clone(),
            timer: timer.clone(),
            log_hub: log_hub.clone(),
            physical_mouse: Arc::new(AtomicU8::new(0)),
            abort: abort.clone(),
            hard_cancel: hard_cancel.clone(),
            in_deactivate: in_deactivate.clone(),
            fatal: Arc::new(Mutex::new(None)),
            wake: wake.clone(),
            deadline: Instant::now() + Duration::from_secs(600),
            virtual_time: true,
            on_virtual_sleep: None,
            now_ms: 0,
            real_start: Instant::now(),
            click_hold_ms: 0,
            log_count: 0,
        };
        let args = SessionThreadArgs {
            session_id: session_id.to_string(),
            macro_id: macro_id.to_string(),
            macro_name: macro_name.to_string(),
            source: "function OnEvent(event, arg)\nend\n".to_string(),
            runtime_config: RuntimeConfig::default(),
            host,
            event_rx,
            stop_rx,
            abort,
            hard_cancel,
            in_deactivate,
            wake,
            finished: finished.clone(),
            sessions,
            deactivating,
            log_hub,
            runtime_tx,
            timer,
            shutdown: Arc::new(AtomicBool::new(false)),
        };
        (args, finished)
    }

    struct GuardFixture {
        args: SessionThreadArgs,
        finished: Arc<AtomicBool>,
        log_hub: Arc<LogHub>,
        sessions: Arc<Mutex<HashMap<String, Arc<SessionEntry>>>>,
        deactivating: Arc<Mutex<Vec<Arc<SessionEntry>>>>,
        runtime_rx: Receiver<EngineControlCommand>,
    }

    fn guard_fixture() -> GuardFixture {
        let log_hub = Arc::new(LogHub::new(None));
        let (runtime_tx, runtime_rx) = crossbeam_channel::unbounded();
        let sessions = Arc::new(Mutex::new(HashMap::new()));
        let deactivating = Arc::new(Mutex::new(Vec::new()));
        let session_id = "sess-panic-1";
        let macro_id = "macro-panic-1";
        let entry = test_session_entry(session_id);
        sessions
            .lock()
            .unwrap()
            .insert(macro_id.to_string(), Arc::clone(&entry));
        deactivating.lock().unwrap().push(entry);
        let (args, finished) = build_test_session_args(
            session_id,
            macro_id,
            "测试 panic 脚本",
            Arc::clone(&log_hub),
            runtime_tx,
            Arc::clone(&sessions),
            Arc::clone(&deactivating),
        );
        GuardFixture {
            args,
            finished,
            log_hub,
            sessions,
            deactivating,
            runtime_rx,
        }
    }

    fn assert_end_session_once(
        runtime_rx: &Receiver<EngineControlCommand>,
        expected_outcome: RunOutcome,
    ) {
        match runtime_rx
            .try_recv()
            .expect("引擎必须收到 EndRuntimeSession")
        {
            EngineControlCommand::EndRuntimeSession {
                session_id,
                outcome,
            } => {
                assert_eq!(session_id, "sess-panic-1");
                assert_eq!(outcome, expected_outcome);
            }
            other => panic!("意外的引擎命令：{other:?}"),
        }
        assert!(
            runtime_rx.try_recv().is_err(),
            "EndRuntimeSession 不得重复发送"
        );
    }

    #[test]
    fn session_thread_panic_is_caught_and_cleans_up_with_panic_log() {
        let GuardFixture {
            args,
            finished,
            log_hub,
            sessions,
            deactivating,
            runtime_rx,
        } = guard_fixture();
        run_session_thread_guarded(args, |_args| panic!("模拟会话线程 panic"));
        assert!(
            finished.load(Ordering::SeqCst),
            "panic 后 finished 必须置位"
        );
        assert!(
            lock_or_recover(&sessions).is_empty(),
            "panic 后 sessions 必须清空"
        );
        assert!(
            lock_or_recover(&deactivating).is_empty(),
            "panic 后 deactivating 不得滞留条目"
        );
        let logs = log_hub.recent(10);
        let panic_log = logs
            .iter()
            .find(|l| l.code.as_deref() == Some("LUA_RUNTIME_PANIC"))
            .expect("panic 必须记录 LUA_RUNTIME_PANIC 日志");
        assert!(matches!(panic_log.level, LogLevel::Error));
        assert!(panic_log.message.contains("测试 panic 脚本"));
        assert!(panic_log.message.contains("模拟会话线程 panic"));
        assert_end_session_once(&runtime_rx, RunOutcome::InputSendFailed);
    }

    #[test]
    fn session_finalizer_drop_without_finish_cleans_up_and_notifies_engine_once() {
        let fixture = guard_fixture();
        let finalizer = SessionThreadFinalizer::new(&fixture.args);
        // 模拟收尾未执行（异常展开）时由 Drop 兜底完成全部清理。
        drop(finalizer);
        assert!(fixture.finished.load(Ordering::SeqCst));
        assert!(lock_or_recover(&fixture.sessions).is_empty());
        assert!(lock_or_recover(&fixture.deactivating).is_empty());
        let logs = fixture.log_hub.recent(10);
        assert!(logs
            .iter()
            .any(|l| l.code.as_deref() == Some("LUA_RUNTIME_PANIC")));
        assert_end_session_once(&fixture.runtime_rx, RunOutcome::InputSendFailed);
    }

    #[test]
    fn session_finalizer_finish_sends_end_once_and_drop_is_idempotent() {
        let fixture = guard_fixture();
        let mut finalizer = SessionThreadFinalizer::new(&fixture.args);
        finalizer.finish(SessionExit {
            outcome: RunOutcome::Completed,
            log_stopped: true,
        });
        // 正常收尾后 Drop 不得重复发送 EndRuntimeSession，也不得写入 panic 日志。
        drop(finalizer);
        assert!(fixture.finished.load(Ordering::SeqCst));
        assert!(lock_or_recover(&fixture.sessions).is_empty());
        assert!(lock_or_recover(&fixture.deactivating).is_empty());
        let logs = fixture.log_hub.recent(10);
        assert_eq!(
            logs.iter()
                .filter(|l| l.code.as_deref() == Some("LUA_RUNTIME_PANIC"))
                .count(),
            0,
            "正常收尾不得记录 panic 日志"
        );
        assert_eq!(
            logs.iter().filter(|l| l.message.contains("已停止")).count(),
            1,
            "正常收尾只记录一次已停止"
        );
        assert_end_session_once(&fixture.runtime_rx, RunOutcome::Completed);
    }

    #[test]
    fn profile_deactivated_timeout_logs_warning_but_cancel_is_silent() {
        let log_hub = LogHub::new(None);
        log_deactivate_failure(
            &log_hub,
            "超时脚本",
            &RuntimeError {
                kind: RuntimeErrorKind::TimeLimit,
                message: "脚本运行超过单次事件最大时长上限".to_string(),
            },
        );
        let logs = log_hub.recent(10);
        assert_eq!(logs.len(), 1);
        assert!(matches!(logs[0].level, LogLevel::Warning));
        assert_eq!(
            logs[0].code.as_deref(),
            Some("LUA_RUNTIME_DEACTIVATE_TIMEOUT")
        );
        assert!(logs[0].message.contains("超时脚本"));
        assert!(logs[0].message.contains("500 ms"));
        assert!(logs[0].message.contains("PROFILE_DEACTIVATED"));
        assert!(logs[0].message.contains("脚本运行超过单次事件最大时长上限"));

        // 急停硬取消保持静默，不产生误导性告警。
        log_deactivate_failure(
            &log_hub,
            "取消脚本",
            &RuntimeError {
                kind: RuntimeErrorKind::Cancelled,
                message: "脚本执行被取消".to_string(),
            },
        );
        assert_eq!(log_hub.recent(10).len(), 1, "Cancelled 不应新增日志");

        // 其他错误继续记录原有 LUA_RUNTIME_DEACTIVATE_ERROR 告警。
        log_deactivate_failure(
            &log_hub,
            "出错脚本",
            &RuntimeError {
                kind: RuntimeErrorKind::LuaError,
                message: "boom".to_string(),
            },
        );
        let logs = log_hub.recent(10);
        assert_eq!(logs.len(), 2);
        assert!(matches!(logs[0].level, LogLevel::Warning));
        assert_eq!(
            logs[0].code.as_deref(),
            Some("LUA_RUNTIME_DEACTIVATE_ERROR")
        );
    }
}
