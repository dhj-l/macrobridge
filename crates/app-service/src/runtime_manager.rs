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
use ghub_lua_runtime::{RuntimeAbort, RuntimeConfig, RuntimeEngine, RuntimeErrorKind, RuntimeHost};

use win_platform::timer::HighResWaitTimer;

use crate::logging::LogHub;
use crate::state::{lock_or_recover, ConfigState};

const SESSION_EVENT_QUEUE_CAPACITY: usize = 64;
const MAX_LOG_LINES_PER_SESSION: u32 = 400;
const MAX_LOG_LINE_CHARS: usize = 500;
const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_millis(1_500);
const DEACTIVATE_WAIT_TIMEOUT: Duration = Duration::from_millis(800);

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
}

struct SessionEntry {
    session_id: String,
    macro_name: String,
    fingerprint: u64,
    abort: Arc<AtomicBool>,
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
        self.deactivate_all("切换方案");
        self.sync_active_profile();
    }

    /// 按当前配置/激活方案对齐运行时会话：多余的停止、指纹变化的重启、缺失的启动。
    pub fn sync_active_profile(&self) {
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
        self.deactivate_all("全局设置变更");
        self.sync_active_profile();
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
        entries
    }

    pub fn active_session_count(&self) -> usize {
        lock_or_recover(&self.sessions).len()
    }

    /// 当前物理鼠标按键位掩码（测试/诊断用）。
    pub fn physical_mouse_mask(&self) -> u8 {
        self.physical_mouse.load(Ordering::SeqCst)
    }

    fn signal_stop(&self, entry: &SessionEntry, reason: &str) {
        entry.abort.store(true, Ordering::SeqCst);
        let _ = entry.stop_tx.try_send(());
        entry.wake.notify_all();
        self.log_hub.info(format!(
            "正在停用沙箱运行时脚本「{}」（{reason}）",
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
        let cancel_default = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(WakeSignal::new());
        let finished = Arc::new(AtomicBool::new(false));

        let entry = Arc::new(SessionEntry {
            session_id: session_id.clone(),
            macro_name: spec.macro_name.clone(),
            fingerprint: spec.fingerprint,
            abort: abort.clone(),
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
            cancel_default,
            wake: wake.clone(),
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
    log_hub: Arc<LogHub>,
    runtime_tx: Sender<EngineControlCommand>,
    timer: Arc<HighResWaitTimer>,
    shutdown: Arc<AtomicBool>,
}

fn remove_session_entry(
    sessions: &Arc<Mutex<HashMap<String, Arc<SessionEntry>>>>,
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
}

fn run_session_thread(args: SessionThreadArgs) {
    let SessionThreadArgs {
        session_id,
        macro_id,
        macro_name,
        source,
        runtime_config,
        host,
        event_rx,
        stop_rx,
        abort,
        hard_cancel,
        in_deactivate,
        wake,
        finished,
        sessions,
        log_hub,
        runtime_tx,
        timer,
        shutdown,
    } = args;

    let mut engine = match RuntimeEngine::load(&source, runtime_config, Box::new(host)) {
        Ok(e) => e,
        Err(err) => {
            log_hub.error(
                Some("LUA_RUNTIME_LOAD_FAILED"),
                format!(
                    "沙箱运行时脚本「{macro_name}」加载失败（不会运行任何动作）：{}",
                    err.message
                ),
            );
            let _ = runtime_tx.send(EngineControlCommand::EndRuntimeSession {
                session_id: session_id.clone(),
                outcome: RunOutcome::InputSendFailed,
            });
            timer.wake();
            finished.store(true, Ordering::SeqCst);
            remove_session_entry(&sessions, &macro_id, &session_id);
            return;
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
    if !hard_cancel.load(Ordering::SeqCst) {
        in_deactivate.store(true, Ordering::SeqCst);
        if let Err(err) = engine.dispatch_event("PROFILE_DEACTIVATED", 0) {
            if err.kind != RuntimeErrorKind::Cancelled {
                log_hub.warn(
                    Some("LUA_RUNTIME_DEACTIVATE_ERROR"),
                    format!(
                        "沙箱运行时脚本「{macro_name}」处理 PROFILE_DEACTIVATED 时出错（宿主账本仍会兜底释放）：{}",
                        err.message
                    ),
                );
            }
        }
        in_deactivate.store(false, Ordering::SeqCst);
    }

    let _ = runtime_tx.send(EngineControlCommand::EndRuntimeSession {
        session_id: session_id.clone(),
        outcome,
    });
    timer.wake();
    log_hub.info(format!("沙箱运行时脚本「{macro_name}」已停止"));
    finished.store(true, Ordering::SeqCst);
    wake.notify_all();
    remove_session_entry(&sessions, &macro_id, &session_id);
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
    cancel_default: Arc<AtomicBool>,
    wake: Arc<WakeSignal>,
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
        let deadline = Instant::now() + Duration::from_millis(u64::from(ms));
        loop {
            if self.is_stopped() {
                return Err(RuntimeAbort::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            let guard = lock_or_recover(&self.wake.mutex);
            let _ = self
                .wake
                .cv
                .wait_timeout(guard, deadline.saturating_duration_since(now));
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
    fn cancel_default_event(&mut self) {
        if !self.cancel_default.swap(true, Ordering::SeqCst) {
            self.log_hub.info(format!(
                "[G HUB Lua {}] 脚本调用 CancelDefaultEvent（原键是否拦截仍由绑定 blockOriginal 配置决定）",
                self.macro_name
            ));
        }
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
}
