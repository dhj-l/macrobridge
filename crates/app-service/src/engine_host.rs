//! 单引擎专用 OS 线程宿主（契约 7.7 + 阶段 2 指令）：
//!
//! - 独占 `EngineCore`（`&mut self` 无锁驱动），循环优先级固定为：
//!   控制命令与热键（含急停） → Release 保留队列 → 普通事件限量批次 → `engine.tick()`。
//! - `HookSenderSet` 在钩子回调里只做 `try_send` 不调用 `wake()`，因此由轻量桥接转发线程
//!   阻塞读取原始通道、转发进引擎内部通道后调用 `HighResWaitTimer::wake()`，杜绝空闲睡死。
//! - 处理完控制命令与 `tick` 后，把共享给钩子回调的 `ArcSwap<RuntimeRoutingTable>` 按
//!   `profile_generation` 与运行时总开关/急停/限流/故障状态重建并原子替换。
//! - 实时状态通过 `ArcSwap<EngineStatusDto>` 快照提供无锁读取；需确认的命令通过带超时的
//!   request-reply 通道等待引擎执行并刷新快照后才返回。

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use core_types::{
    ApiError, Clock, EngineControlCommand, EngineNotification, EngineRunState,
    EngineRunState as ERun, EngineStatusDto, HookEvent, HookEventKind, InputAction, InputSink,
    LogLevel, MacroEngine, MacroRunSummary, RuntimeRoutingTable, SendMeta, TasksChangedEvent,
};
use crossbeam_channel::{Receiver, Sender, TryRecvError};
use engine::EngineCore;
use win_platform::hook::HookHandle;
use win_platform::hotkey::HotkeyAction;
use win_platform::send_input_backend::WinSendInputBackend;
use win_platform::timer::HighResWaitTimer;

use crate::live_test::{live_test_status_from_outcome, LiveTestShared};
use crate::logging::{LogHub, LOG_BATCH_MAX_ITEMS};
use crate::state::{lock_or_recover, AppEvent, ConfigState, EventSink, ShellHooks};

pub const ENGINE_CTRL_CHANNEL_CAP: usize = 256;
const ENGINE_HOOK_NORMAL_CAP: usize = 16_384;
const ENGINE_HOOK_RELEASE_CAP: usize = 8_192;
const NORMAL_BATCH_LIMIT: usize = 256;
const RELEASE_BATCH_LIMIT: usize = 1_024;
const CONTROL_BATCH_LIMIT: usize = 64;
const STATUS_EMIT_MIN_INTERVAL_MS: u64 = 50;
const TASKS_EMIT_MIN_INTERVAL_MS: u64 = 100;
pub const CONTROL_REPLY_TIMEOUT: Duration = Duration::from_secs(3);

pub const RECENT_RUN_CAPACITY: usize = core_types::RECENT_RUN_RECORD_CAPACITY;

pub fn hook_status_from_u8(v: u8) -> core_types::HookStatus {
    match v {
        1 => core_types::HookStatus::PermissionLimited,
        2 => core_types::HookStatus::Reconnecting,
        3 => core_types::HookStatus::Failed,
        _ => core_types::HookStatus::Normal,
    }
}

/// 把共享 `Arc<Mutex<WinSendInputBackend>>` 包装成引擎可注入的 `InputSink`，
/// 使宿主能调用 `take_fallback_warnings()` 把扫描码回退警告转成运行日志（不丢在 Box 内）。
pub struct SharedWinSink {
    pub inner: Arc<Mutex<WinSendInputBackend>>,
}

impl InputSink for SharedWinSink {
    fn send_batch(
        &mut self,
        actions: &[InputAction],
        meta: SendMeta,
    ) -> Result<(), core_types::BackendError> {
        lock_or_recover(&self.inner).send_batch(actions, meta)
    }

    fn capabilities(&self) -> core_types::BackendCapabilities {
        lock_or_recover(&self.inner).capabilities()
    }
}

pub struct CtrlItem {
    pub cmd: EngineControlCommand,
    pub reply: Option<mpsc::SyncSender<Result<EngineStatusDto, ApiError>>>,
}

pub fn make_ctrl_channel() -> (Sender<CtrlItem>, Receiver<CtrlItem>) {
    crossbeam_channel::bounded(ENGINE_CTRL_CHANNEL_CAP)
}

type HookEventChannel = (
    Sender<core_types::HookEvent>,
    Receiver<core_types::HookEvent>,
);

pub fn make_engine_hook_channels() -> (HookEventChannel, HookEventChannel) {
    (
        crossbeam_channel::bounded(ENGINE_HOOK_NORMAL_CAP),
        crossbeam_channel::bounded(ENGINE_HOOK_RELEASE_CAP),
    )
}

/// 热键方案导航请求：由引擎宿主线程投递到独立串行工作线程执行完整切换事务
/// （与 UI/托盘/自动切换共用 `switch_profile_with_source` 的 `op_lock → eval_lock` 临界区与手动锁定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyNavRequest {
    Relative(i32),
    Direct(usize),
}

/// 非阻塞投递热键方案导航请求：队列满或工作线程已停止时绝不静默丢弃，写 Warning 日志（含动作与原因）。
/// 返回是否成功入队；从不阻塞引擎线程。
pub(crate) fn enqueue_hotkey_nav(
    tx: &Sender<HotkeyNavRequest>,
    log_hub: &LogHub,
    req: HotkeyNavRequest,
) -> bool {
    match tx.try_send(req) {
        Ok(()) => true,
        Err(crossbeam_channel::TrySendError::Full(req)) => {
            log_hub.warn(
                Some("HOTKEY_NAV_QUEUE_FULL"),
                format!(
                    "热键切换方案请求队列已满，已丢弃本次请求（动作={req:?}，原因=队列容量已满，请降低连按频率）"
                ),
            );
            false
        }
        Err(crossbeam_channel::TrySendError::Disconnected(req)) => {
            log_hub.warn(
                Some("HOTKEY_NAV_QUEUE_FULL"),
                format!(
                    "热键切换方案请求投递失败，已丢弃本次请求（动作={req:?}，原因=热键方案导航工作线程已停止或通道断开）"
                ),
            );
            false
        }
    }
}

/// 运行时同步异步执行器（P2.3）：引擎线程只做非阻塞投递，专用单线程按 FIFO 顺序执行
/// `RuntimeManager::sync_active_profile()`（其 `sync_lock` 与切方案/restart_all 共用，极端情况
/// 等待不超过 `DEACTIVATE_WAIT_TIMEOUT=800ms`，绝不能在引擎线程上同步等待）。
///
/// 顺序与竞态证明（与 `stop_missing_from_engine` 配合）：
/// - `pending` 在投递前 +1，worker 执行完 `sync_active_profile()`（内部已把 `StartRuntimeSession`
///   发送进 `runtime_rx`）后先 `completed += 1` 再 `pending -= 1`（Drop guard 保证 panic 也归还计数）；
/// - 引擎主循环在 `stop_missing_from_engine` 前按固定顺序读取 `pending` 再读取 `completed`：
///   `pending == 0` 意味着所有已投递请求都已完成，由 `completed` 的 SeqCst 递增先于 `pending` 归零，
///   因此随后读到的 `completed` 必然已包含对应完成事件；
/// - 若 `pending > 0`（请求排队中/执行中）或 `completed` 较上一轮发生变化，本轮跳过
///   `stop_missing_from_engine`；下一轮主循环先排空 `runtime_rx`（登记新 `StartRuntimeSession`），
///   之后 `active_ids` 已包含新会话才恢复调用，故不会误杀刚启动的会话。
/// - 队列容量 1 且满时合并（coalesce）请求：队列中已有一条待执行同步，它执行时会读取最新配置。
struct RuntimeSyncDispatcher {
    tx: Option<Sender<()>>,
    pending: Arc<AtomicUsize>,
    completed: Arc<AtomicU64>,
    log_hub: Arc<LogHub>,
}

struct RuntimeSyncPendingGuard {
    pending: Arc<AtomicUsize>,
    completed: Arc<AtomicU64>,
}

impl RuntimeSyncPendingGuard {
    fn commit(self) {
        // 顺序关键：先递增 completed，再在 drop 中递减 pending（见 RuntimeSyncDispatcher 顺序证明）。
        self.completed.fetch_add(1, Ordering::SeqCst);
    }
}

impl Drop for RuntimeSyncPendingGuard {
    fn drop(&mut self) {
        self.pending.fetch_sub(1, Ordering::SeqCst);
    }
}

impl RuntimeSyncDispatcher {
    fn spawn(
        manager: &Arc<crate::runtime_manager::RuntimeManager>,
        timer: Arc<HighResWaitTimer>,
        log_hub: &Arc<LogHub>,
    ) -> Self {
        let (tx, rx) = crossbeam_channel::bounded::<()>(1);
        let pending = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicU64::new(0));
        let weak = Arc::downgrade(manager);
        let worker_weak: Weak<crate::runtime_manager::RuntimeManager> = weak.clone();
        let worker_pending = Arc::clone(&pending);
        let worker_completed = Arc::clone(&completed);
        let spawned = std::thread::Builder::new()
            .name("macrobridge-runtime-sync".to_string())
            .spawn(move || {
                while rx.recv().is_ok() {
                    let guard = RuntimeSyncPendingGuard {
                        pending: Arc::clone(&worker_pending),
                        completed: Arc::clone(&worker_completed),
                    };
                    let Some(manager) = worker_weak.upgrade() else {
                        // RuntimeManager 已销毁：guard drop 归还 pending，线程自然退出，不泄漏。
                        break;
                    };
                    manager.sync_active_profile();
                    guard.commit();
                    timer.wake();
                }
            });
        match spawned {
            Ok(_) => Self {
                tx: Some(tx),
                pending,
                completed,
                log_hub: Arc::clone(log_hub),
            },
            Err(err) => {
                log_hub.warn(
                    Some("RUNTIME_SYNC_WORKER_FALLBACK"),
                    format!("创建运行时同步工作线程失败，退回引擎线程同步调用（极端降级）：{err}"),
                );
                Self {
                    tx: None,
                    pending,
                    completed,
                    log_hub: Arc::clone(log_hub),
                }
            }
        }
    }

    /// 非阻塞请求一次 `sync_active_profile`。队列满时合并（已有请求会读取最新配置）。
    fn request_sync(&self, manager: &Arc<crate::runtime_manager::RuntimeManager>) {
        let Some(tx) = &self.tx else {
            manager.sync_active_profile();
            return;
        };
        // 先登记 pending 再投递：保证 worker 完成递减时不会早于本次递增（计数不会下溢）。
        self.pending.fetch_add(1, Ordering::SeqCst);
        match tx.try_send(()) {
            Ok(()) => {}
            Err(crossbeam_channel::TrySendError::Full(())) => {
                // 队列中已有待执行请求，合并即可（它执行时会读取最新配置）。
                self.pending.fetch_sub(1, Ordering::SeqCst);
            }
            Err(crossbeam_channel::TrySendError::Disconnected(())) => {
                self.pending.fetch_sub(1, Ordering::SeqCst);
                self.log_hub.warn(
                    Some("RUNTIME_SYNC_DISPATCH_FAILED"),
                    "运行时同步工作线程通道已断开，本次运行时同步请求未执行",
                );
            }
        }
    }

    /// 读取 (pending, completed)：必须先读 pending 再读 completed（顺序证明见类型注释）。
    fn snapshot(&self) -> (usize, u64) {
        let pending = self.pending.load(Ordering::SeqCst);
        let completed = self.completed.load(Ordering::SeqCst);
        (pending, completed)
    }

    fn completed(&self) -> u64 {
        self.completed.load(Ordering::SeqCst)
    }
}

pub struct EngineHostContext {
    pub clock: Arc<dyn Clock>,
    pub shared_config: Arc<Mutex<ConfigState>>,
    pub flush_tx: Sender<()>,
    pub routing_arcswap: Arc<ArcSwap<RuntimeRoutingTable>>,
    pub status_arcswap: Arc<ArcSwap<EngineStatusDto>>,
    pub tasks_arcswap: Arc<ArcSwap<Vec<core_types::RunningTaskDto>>>,
    pub timer: Arc<HighResWaitTimer>,
    pub hook_handle: Arc<Mutex<Option<HookHandle>>>,
    pub hook_status_code: Arc<AtomicU8>,
    pub input_switches: Arc<crate::service::InputEventSwitches>,
    pub is_admin: bool,
    pub ui_access: bool,
    pub win_sink: Option<Arc<Mutex<WinSendInputBackend>>>,
    pub live_test: Arc<LiveTestShared>,
    pub log_hub: Arc<LogHub>,
    pub event_sink: Arc<dyn EventSink>,
    pub shell_hooks: Arc<dyn ShellHooks>,
    pub shutdown: Arc<AtomicBool>,
    pub recent_runs: Arc<Mutex<std::collections::VecDeque<MacroRunSummary>>>,
    /// 物理鼠标按下位掩码（阶段 0 沙箱运行时 `IsMouseButtonPressed` 数据源；排除注入事件）。
    pub physical_mouse: Arc<AtomicU8>,
    /// 沙箱运行时会话管理器（阶段 0）。
    pub runtime_manager: Arc<crate::runtime_manager::RuntimeManager>,
    /// 按应用自动切换共享状态（阶段 1）。
    pub auto_switch: Arc<crate::auto_switch::AutoSwitchShared>,
    /// 热键方案切换请求通道（单一串行工作线程消费，FIFO 顺序保证）。
    pub hotkey_nav_tx: Sender<HotkeyNavRequest>,
    /// 取消进行中的按键录制（急停/关闭总开关等热键路径共用）。
    pub cancel_recording: Arc<dyn Fn(&str) + Send + Sync>,
    /// V1.2：`launch_app` 请求的非阻塞队列（后台 `macrobridge-ext-launch` 线程 fail-closed 复核后启动）。
    pub external_launch_queue: crate::external_launch::LaunchQueue,
}

pub struct EngineHostChannels {
    pub ctrl_rx: Receiver<CtrlItem>,
    pub hotkey_rx: Receiver<HotkeyAction>,
    pub release_rx: Receiver<core_types::HookEvent>,
    pub normal_rx: Receiver<core_types::HookEvent>,
    /// 沙箱运行时控制/动作通道（Start/Actions/End 有序处理）。
    pub runtime_rx: Receiver<EngineControlCommand>,
}

const RUNTIME_BATCH_LIMIT: usize = 512;

fn update_physical_mouse_mask(mask: &AtomicU8, ev: &HookEvent) {
    if ev.is_injected() || ev.is_self_injected() {
        return;
    }
    match ev.kind {
        HookEventKind::MouseDown => {
            if let Some(b) = ev.mouse_button_from_code() {
                mask.fetch_or(1_u8 << b.index(), Ordering::SeqCst);
            }
        }
        HookEventKind::MouseUp => {
            if let Some(b) = ev.mouse_button_from_code() {
                mask.fetch_and(!(1_u8 << b.index()), Ordering::SeqCst);
            }
        }
        _ => {}
    }
}

fn clear_hook_suppression(hook_handle: &Mutex<Option<HookHandle>>) {
    let guard = lock_or_recover(hook_handle);
    if let Some(h) = guard.as_ref() {
        h.clear_suppression();
    }
}

pub fn send_ctrl_and_wait(
    ctrl_tx: &Sender<CtrlItem>,
    timer: &HighResWaitTimer,
    cmd: EngineControlCommand,
    reply_required: bool,
) -> Result<EngineStatusDto, ApiError> {
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    ctrl_tx
        .send(CtrlItem {
            cmd,
            reply: if reply_required { Some(reply_tx) } else { None },
        })
        .map_err(|_| ApiError::new("ENGINE_STOPPED", "引擎线程已停止，无法接受控制命令"))?;
    timer.wake();
    reply_rx.recv_timeout(CONTROL_REPLY_TIMEOUT).map_err(|_| {
        ApiError::new(
            "ENGINE_TIMEOUT",
            "等待引擎线程确认控制命令超时（引擎仍在后台执行）",
        )
    })?
}

pub fn send_ctrl_no_wait(
    ctrl_tx: &Sender<CtrlItem>,
    timer: &HighResWaitTimer,
    cmd: EngineControlCommand,
) -> Result<(), ApiError> {
    ctrl_tx
        .send(CtrlItem { cmd, reply: None })
        .map_err(|_| ApiError::new("ENGINE_STOPPED", "引擎线程已停止，无法接受控制命令"))?;
    timer.wake();
    Ok(())
}

fn handle_hotkey_action(
    engine: &mut EngineCore,
    ctx: &EngineHostContext,
    runtime_sync: &RuntimeSyncDispatcher,
    action: HotkeyAction,
    notes: &mut Vec<EngineNotification>,
) {
    let stats = engine.runtime_stats();
    match action {
        HotkeyAction::PrevProfile | HotkeyAction::NextProfile => {
            let delta: i32 = if action == HotkeyAction::PrevProfile {
                -1
            } else {
                1
            };
            // 热键切方案交给单一串行工作线程执行完整切换事务（持 op_lock → eval_lock、切引擎、
            // 写 active_profile_id、手动锁定、运行时同步），既避免在引擎线程持锁等待回包死锁，
            // 又保证与自动切换评估互斥、快速连按按 FIFO 顺序生效。
            enqueue_hotkey_nav(
                &ctx.hotkey_nav_tx,
                &ctx.log_hub,
                HotkeyNavRequest::Relative(delta),
            );
        }
        HotkeyAction::DirectProfile(slot) => {
            enqueue_hotkey_nav(
                &ctx.hotkey_nav_tx,
                &ctx.log_hub,
                HotkeyNavRequest::Direct(slot),
            );
        }
        HotkeyAction::ToggleMaster => {
            let next = !stats.master_enabled;
            engine.handle_control(
                EngineControlCommand::SetMasterEnabled { enabled: next },
                notes,
            );
            if !next {
                if let Some(sid) = ctx.live_test.cancel_active("总开关关闭取消了真实测试")
                {
                    engine.handle_control(EngineControlCommand::StopTask { task_id: sid }, notes);
                }
                (ctx.cancel_recording)("关闭总开关");
            }
            {
                let mut cfg = lock_or_recover(&ctx.shared_config);
                cfg.config.master_enabled = next;
            }
            let _ = ctx.flush_tx.try_send(());
            crate::service::disable_identification_now(
                &ctx.input_switches,
                &ctx.hook_handle,
                &ctx.log_hub,
                "热键切换总开关",
            );
            clear_hook_suppression(&ctx.hook_handle);
            // 重新开启总开关后异步重建运行时会话（投递到同步工作线程，引擎线程绝不等候 sync_lock）。
            if next {
                runtime_sync.request_sync(&ctx.runtime_manager);
            }
        }
        HotkeyAction::EmergencyStop => {
            // 急停：先硬停止全部沙箱运行时会话（置位 hard_cancel、打断 Sleep、跳过 PROFILE_DEACTIVATED）。
            ctx.runtime_manager.hard_stop_all("急停");
            (ctx.cancel_recording)("急停");
            engine.handle_control(EngineControlCommand::EmergencyStop, notes);
            let _ = ctx.live_test.cancel_active("急停取消了真实测试");
            {
                let mut cfg = lock_or_recover(&ctx.shared_config);
                cfg.config.master_enabled = false;
            }
            let _ = ctx.flush_tx.try_send(());
            crate::service::disable_identification_now(
                &ctx.input_switches,
                &ctx.hook_handle,
                &ctx.log_hub,
                "热键急停",
            );
            clear_hook_suppression(&ctx.hook_handle);
        }
    }
}

struct RoutingKey {
    generation: u64,
    master_enabled: bool,
    emergency_stopped: bool,
    run_state: EngineRunState,
    active_profile_id: String,
    routing_epoch: u64,
}

impl PartialEq for RoutingKey {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation
            && self.master_enabled == other.master_enabled
            && self.emergency_stopped == other.emergency_stopped
            && self.run_state == other.run_state
            && self.active_profile_id == other.active_profile_id
            && self.routing_epoch == other.routing_epoch
    }
}

pub fn run_engine_host(
    ctx: EngineHostContext,
    mut engine: EngineCore,
    ch: EngineHostChannels,
    ready_tx: mpsc::SyncSender<()>,
) {
    let EngineHostChannels {
        ctrl_rx,
        hotkey_rx,
        release_rx,
        normal_rx,
        runtime_rx,
    } = ch;

    let mut notes: Vec<EngineNotification> = Vec::with_capacity(128);
    let mut status_dirty = true;
    let mut tasks_dirty = true;
    let mut force_status_emit = true;
    let mut last_status_emit = Instant::now() - Duration::from_millis(STATUS_EMIT_MIN_INTERVAL_MS);
    let mut last_tasks_emit = Instant::now() - Duration::from_millis(TASKS_EMIT_MIN_INTERVAL_MS);
    let mut last_routing_key: Option<RoutingKey> = None;
    let mut last_status_dto: Option<EngineStatusDto> = None;
    let mut last_live_rev = ctx.live_test.revision();
    let mut ready_tx = Some(ready_tx);
    let mut pending_profile_events: Vec<core_types::ProfileChangedEvent> = Vec::new();
    // 引擎是否处于「可接受运行时会话」状态（总开关开启、未急停、Running）：从 false→true 时重建运行时会话。
    let mut last_runtime_accepting = false;
    // 真实物理触发宏任务启动日志：按任务/绑定 ID 记录已见集合与 500ms 节流时间戳。
    let mut seen_task_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut start_log_at: std::collections::HashMap<String, Instant> =
        std::collections::HashMap::new();
    // 运行时同步异步工作线程（P2.3）：Weak 持有 RuntimeManager，引擎线程只非阻塞投递。
    let runtime_sync =
        RuntimeSyncDispatcher::spawn(&ctx.runtime_manager, ctx.timer.clone(), &ctx.log_hub);
    // 引擎主循环观察到的最近一次异步同步完成计数（与 pending 配合防止误杀刚启动的会话）。
    let mut last_sync_completed = runtime_sync.completed();

    loop {
        if ctx.shutdown.load(Ordering::Acquire) {
            break;
        }
        notes.clear();
        pending_profile_events.clear();
        let mut pending_replies: Vec<mpsc::SyncSender<Result<EngineStatusDto, ApiError>>> =
            Vec::new();

        // 1. 高优先级：热键与引擎控制命令（含急停）先排空。
        for _ in 0..CONTROL_BATCH_LIMIT {
            match hotkey_rx.try_recv() {
                Ok(action) => {
                    handle_hotkey_action(&mut engine, &ctx, &runtime_sync, action, &mut notes);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        for _ in 0..CONTROL_BATCH_LIMIT {
            match ctrl_rx.try_recv() {
                Ok(item) => {
                    let is_master_off_or_stop = matches!(
                        &item.cmd,
                        EngineControlCommand::EmergencyStop
                            | EngineControlCommand::SetMasterEnabled { enabled: false }
                    );
                    let is_emergency = matches!(&item.cmd, EngineControlCommand::EmergencyStop);
                    if is_emergency {
                        // 急停硬取消：置位 hard_cancel 立即打断 Sleep/死循环并跳过 PROFILE_DEACTIVATED。
                        ctx.runtime_manager.hard_stop_all("急停");
                    }
                    engine.handle_control(item.cmd, &mut notes);
                    if is_master_off_or_stop {
                        let reason = if is_emergency {
                            "急停取消了真实测试"
                        } else {
                            "总开关关闭取消了真实测试"
                        };
                        if let Some(sid) = ctx.live_test.cancel_active(reason) {
                            engine.handle_control(
                                EngineControlCommand::StopTask { task_id: sid },
                                &mut notes,
                            );
                        }
                    }
                    if is_master_off_or_stop {
                        force_status_emit = true;
                    }
                    if let Some(reply) = item.reply {
                        pending_replies.push(reply);
                    }
                    clear_hook_suppression(&ctx.hook_handle);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // 控制通道全部断开属于异常停机信号，Fail-Closed 释放全部输入后退出。
                    engine.handle_control(EngineControlCommand::EmergencyStop, &mut notes);
                    engine.tick(&mut notes);
                    ctx.shutdown.store(true, Ordering::Release);
                    break;
                }
            }
        }
        if ctx.shutdown.load(Ordering::Acquire) {
            break;
        }

        // 倒计时到期的真实测试：在排空取消/急停之后触发，防止同批取消后仍发 RunMacroOnce。
        fire_due_live_test(&mut engine, &ctx, &mut notes);

        // 1.5 沙箱运行时控制/动作批次（在控制命令之后、钩子事件之前处理）。
        for _ in 0..RUNTIME_BATCH_LIMIT {
            match runtime_rx.try_recv() {
                Ok(cmd) => {
                    engine.handle_control(cmd, &mut notes);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }

        // 2. Release 保留队列优先排空（有界批次防极端洪峰单轮过长，剩余下轮立即继续）。
        let mut release_events: Vec<HookEvent> = Vec::new();
        for _ in 0..RELEASE_BATCH_LIMIT {
            match release_rx.try_recv() {
                Ok(ev) => release_events.push(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        // 3. 普通事件限量批次（单轮最多 256 条）。
        let mut normal_events: Vec<HookEvent> = Vec::new();
        for _ in 0..NORMAL_BATCH_LIMIT {
            match normal_rx.try_recv() {
                Ok(ev) => normal_events.push(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        // 录制门控（倒计时 + 录制）：每轮在处理 hook 事件前刷新，暂停运行时事件转发/脚本触发；
        // 停止录制后下一轮自动恢复。Release 事件仍进入引擎清理静态物理状态/取消 holdRepeat。
        // 说明：仅暂停「由 hook 事件派发的脚本触发」；录制开始前已在执行中的运行时脚本经
        // runtime_rx 送来的 RuntimeSessionActions 仍按原路径记账本/发送——若在录制期间丢弃这些
        // 动作，会破坏脚本侧与引擎账本一致性并可能丢失松键导致卡键，因此不在此处截断。
        engine.set_runtime_events_paused(ctx.input_switches.recording_active());

        // 引擎按 Release 优先、普通事件次之的既有顺序处理。
        for ev in &release_events {
            update_physical_mouse_mask(&ctx.physical_mouse, ev);
            engine.handle_hook_event(ev, &mut notes);
        }
        for ev in &normal_events {
            update_physical_mouse_mask(&ctx.physical_mouse, ev);
            engine.handle_hook_event(ev, &mut notes);
        }

        // 4. 驱动引擎状态机。
        engine.tick(&mut notes);

        process_notifications(
            &ctx,
            &notes,
            &mut status_dirty,
            &mut tasks_dirty,
            &mut force_status_emit,
            &mut pending_profile_events,
        );

        // 同步钩子路由快照与实时状态快照。
        let stats = engine.runtime_stats();
        let tasks = engine.running_tasks();
        {
            let active_ids: std::collections::HashSet<String> =
                tasks.iter().map(|t| t.task_id.clone()).collect();
            // 异步同步竞态防护（顺序证明见 RuntimeSyncDispatcher 注释）：
            // 先读 pending 再读 completed；若仍有未完成同步，或自上一轮后有 sync 新完成
            // （其 StartRuntimeSession 可能在本轮 runtime_rx 排空之后才入队），本轮跳过
            // stop_missing_from_engine，下一轮已先排空 runtime_rx 登记新会话后再检查。
            let (sync_pending, sync_completed) = runtime_sync.snapshot();
            let sync_settling = sync_pending > 0 || sync_completed != last_sync_completed;
            last_sync_completed = sync_completed;
            if !sync_settling {
                ctx.runtime_manager.stop_missing_from_engine(&active_ids);
            }
        }
        // 总开关重新开启 / 急停恢复后重建运行时会话：引擎从不可接受→可接受状态时异步同步一次。
        // 投递到同步工作线程（引擎线程不阻塞）；新会话的 StartRuntimeSession 入队后由
        // timer.wake 唤醒下一轮主循环在 1.5 步登记，期间的 stop_missing 由上面的 pending/epoch
        // 检查保守跳过，绝不会误杀刚启动的会话。
        let runtime_accepting = stats.master_enabled
            && !stats.emergency_stopped
            && stats.run_state == EngineRunState::Running;
        if runtime_accepting && !last_runtime_accepting {
            runtime_sync.request_sync(&ctx.runtime_manager);
        }
        last_runtime_accepting = runtime_accepting;
        log_macro_task_starts(&ctx, &tasks, &mut seen_task_ids, &mut start_log_at);
        let (sync_key, routing_table) = {
            let cfg = lock_or_recover(&ctx.shared_config);
            let profile = cfg
                .profile_by_id(&stats.active_profile_id)
                .or_else(|| cfg.profile_by_id(&cfg.config.active_profile_id))
                .or_else(|| cfg.sorted_profiles_refs().into_iter().next());
            let key = RoutingKey {
                generation: stats.profile_generation,
                master_enabled: stats.master_enabled,
                emergency_stopped: stats.emergency_stopped,
                run_state: stats.run_state,
                active_profile_id: stats.active_profile_id.clone(),
                routing_epoch: cfg.routing_epoch,
            };
            if last_routing_key.as_ref() != Some(&key) {
                let built = profile.map(|p| {
                    let master_on = stats.master_enabled
                        && !stats.emergency_stopped
                        && stats.run_state == ERun::Running;
                    cfg.build_routing(p, stats.profile_generation, master_on).0
                });
                (key, built)
            } else {
                (key, None)
            }
        };
        if let Some(table) = routing_table {
            ctx.routing_arcswap.store(table);
        }
        last_routing_key = Some(sync_key);

        if let Some(win_sink) = &ctx.win_sink {
            let warnings = lock_or_recover(win_sink).take_fallback_warnings();
            for w in warnings {
                ctx.log_hub.warn(Some("INPUT_SCANCODE_FALLBACK_VK"), w);
            }
        }

        // 兜底：若任务已从 running_tasks 消失但本轮未匹配到 MacroRunFinished 终态通知，
        // 不得盲目标 Completed（只有 RunOutcome::Completed 才能标 Completed）。
        let live_rev_before = ctx.live_test.revision();
        {
            let mut inner = lock_or_recover(&ctx.live_test.inner);
            let mut fallback_changed = false;
            if let Some(rec) = inner.current.as_mut() {
                if rec.status == core_types::TestSessionStatus::Running
                    && !tasks.iter().any(|t| t.task_id == rec.session_id)
                {
                    if stats.run_state == EngineRunState::Faulted {
                        rec.status = core_types::TestSessionStatus::Failed;
                        rec.message = Some(
                            stats
                                .status_message
                                .clone()
                                .unwrap_or_else(|| "后端故障保护触发，真实测试已终止".to_string()),
                        );
                    } else {
                        rec.status = core_types::TestSessionStatus::Cancelled;
                        rec.message =
                            Some("真实测试运行已提前结束（未收到 Completed 回报）".to_string());
                    }
                    fallback_changed = true;
                }
            }
            drop(inner);
            if fallback_changed {
                ctx.live_test.bump_revision();
                tasks_dirty = true;
            }
        }

        if tasks_dirty {
            ctx.tasks_arcswap.store(Arc::new(tasks.clone()));
        }
        if tasks_dirty
            && (force_status_emit
                || last_tasks_emit.elapsed() >= Duration::from_millis(TASKS_EMIT_MIN_INTERVAL_MS))
        {
            ctx.event_sink
                .emit_event(AppEvent::TasksChanged(TasksChangedEvent {
                    tasks: tasks.clone(),
                    active_count: stats.active_task_count,
                    max_concurrent_tasks: stats.max_concurrent_tasks,
                }));
            tasks_dirty = false;
            last_tasks_emit = Instant::now();
        }

        let live_rev_now = ctx.live_test.revision();
        let live_changed = live_rev_now != last_live_rev || live_rev_before != live_rev_now;
        last_live_rev = live_rev_now;

        let mut status_dto = EngineStatusDto::from_runtime(
            &stats,
            hook_status_from_u8(ctx.hook_status_code.load(Ordering::Relaxed)),
            ctx.is_admin,
            ctx.live_test.dto(),
        );
        status_dto.ui_access = ctx.ui_access;
        status_dto.auto_switch_locked = ctx.auto_switch.is_locked_now();
        let prev_status = last_status_dto.as_ref();
        let state_critical_change = prev_status
            .map(|p| {
                p.master_enabled != status_dto.master_enabled
                    || p.emergency_stopped != status_dto.emergency_stopped
                    || p.run_state != status_dto.run_state
                    || p.active_profile_id != status_dto.active_profile_id
                    || p.hook_status != status_dto.hook_status
            })
            .unwrap_or(true);
        if prev_status != Some(&status_dto) || live_changed {
            ctx.status_arcswap.store(Arc::new(status_dto.clone()));
            last_status_dto = Some(status_dto.clone());
            status_dirty = true;
        }
        if state_critical_change || live_changed {
            force_status_emit = true;
        }
        let emit_status_now = status_dirty
            && (force_status_emit
                || last_status_emit.elapsed()
                    >= Duration::from_millis(STATUS_EMIT_MIN_INTERVAL_MS));
        if emit_status_now {
            ctx.event_sink
                .emit_event(AppEvent::Status(status_dto.clone()));
            status_dirty = false;
            force_status_emit = false;
            last_status_emit = Instant::now();
        }

        let pending_logs = ctx.log_hub.pending_count();
        if pending_logs >= LOG_BATCH_MAX_ITEMS
            || (pending_logs > 0 && ctx.log_hub.batch_interval_elapsed())
        {
            let entries = ctx.log_hub.drain_batch();
            ctx.event_sink
                .emit_event(AppEvent::Logs(core_types::LogsBatchEvent { entries }));
        }

        if let Some(tx) = ready_tx.take() {
            let _ = tx.send(());
        }

        // 控制回包必须在任何 shell_hooks 调用之前发出：回包时控制/tick、路由与状态快照均已同步完成，
        // 且引擎线程绝不因壳层（托盘/toast）处理而延迟控制确认。
        for reply in pending_replies.drain(..) {
            let _ = reply.send(Ok(status_dto.clone()));
        }
        for ev in pending_profile_events.drain(..) {
            ctx.shell_hooks.on_profile_changed(&ev);
        }
        if emit_status_now {
            ctx.shell_hooks.on_status_changed(&status_dto);
        }

        // 计算挂起超时：若通道仍有未处理批次则立即继续下一轮（Some(0)），否则高精度定时器挂起零忙轮询。
        let timeout = if !ctrl_rx.is_empty()
            || !hotkey_rx.is_empty()
            || !release_rx.is_empty()
            || !normal_rx.is_empty()
            || !runtime_rx.is_empty()
        {
            Some(0)
        } else {
            let now_us = ctx.clock.now_micros();
            let mut candidates: Vec<u64> = Vec::new();
            if let Some(d) = engine.next_deadline_micros() {
                candidates.push(d.saturating_sub(now_us));
            }
            if let Some(rem) = ctx.live_test.next_deadline_micros(now_us) {
                candidates.push(rem);
            }
            if status_dirty {
                let elapsed_ms = last_status_emit.elapsed().as_millis() as u64;
                let rem_ms = STATUS_EMIT_MIN_INTERVAL_MS.saturating_sub(elapsed_ms);
                candidates.push(rem_ms.saturating_mul(1_000));
            }
            if tasks_dirty {
                let elapsed_ms = last_tasks_emit.elapsed().as_millis() as u64;
                let rem_ms = TASKS_EMIT_MIN_INTERVAL_MS.saturating_sub(elapsed_ms);
                candidates.push(rem_ms.saturating_mul(1_000));
            }
            if let Some(rem) = ctx.log_hub.next_batch_due_in_micros() {
                candidates.push(rem);
            }
            candidates.into_iter().min()
        };
        let _ = ctx.timer.wait_until(timeout);
    }

    // 结束即释放投递端：同步工作线程处理完当前请求后会因通道断开而自然退出，不泄漏线程。
    drop(runtime_sync);
    // 线程退出兜底：确保所有账本释放（正常停机外层已先发送 SetMasterEnabled(false)/EmergencyStop）。
    let mut final_notes = Vec::new();
    engine.handle_control(EngineControlCommand::EmergencyStop, &mut final_notes);
    engine.tick(&mut final_notes);
    let final_tasks = engine.running_tasks();
    ctx.tasks_arcswap.store(Arc::new(final_tasks));
    let final_stats = engine.runtime_stats();
    let mut final_dto = EngineStatusDto::from_runtime(
        &final_stats,
        hook_status_from_u8(ctx.hook_status_code.load(Ordering::Relaxed)),
        ctx.is_admin,
        None,
    );
    final_dto.ui_access = ctx.ui_access;
    final_dto.auto_switch_locked = ctx.auto_switch.is_locked_now();
    ctx.status_arcswap.store(Arc::new(final_dto));
    ctx.event_sink
        .emit_event(AppEvent::Logs(core_types::LogsBatchEvent {
            entries: ctx.log_hub.drain_batch(),
        }));
}

fn fire_due_live_test(
    engine: &mut EngineCore,
    ctx: &EngineHostContext,
    notes: &mut Vec<EngineNotification>,
) {
    let now_us = ctx.clock.now_micros();
    let due = {
        let inner = lock_or_recover(&ctx.live_test.inner);
        inner.current.as_ref().and_then(|r| {
            if r.status == core_types::TestSessionStatus::CountingDown && now_us >= r.due_micros {
                Some((
                    r.session_id.clone(),
                    r.macro_id.clone(),
                    r.macro_name.clone(),
                    r.program.clone(),
                ))
            } else {
                None
            }
        })
    };
    let Some((session_id, macro_id, macro_name, program)) = due else {
        return;
    };
    engine.handle_control(
        EngineControlCommand::RunMacroOnce {
            macro_id,
            macro_name,
            program,
            session_id: session_id.clone(),
        },
        notes,
    );
    // 关键：在 tick() 前检查 running_tasks()，确认任务确实进入引擎而非被保护态拒绝（避免极短宏一轮跑完误判）。
    let started = engine
        .running_tasks()
        .iter()
        .any(|t| t.task_id == session_id);
    let mut changed = false;
    {
        let mut inner = lock_or_recover(&ctx.live_test.inner);
        if let Some(rec) = inner
            .current
            .as_mut()
            .filter(|r| r.session_id == session_id)
        {
            if started {
                rec.status = core_types::TestSessionStatus::Running;
                rec.message = None;
            } else {
                let st = engine.runtime_stats();
                if st.emergency_stopped || st.run_state == EngineRunState::EmergencyStopped {
                    rec.status = core_types::TestSessionStatus::Cancelled;
                    rec.message = Some("引擎处于急停保护状态，测试未启动".to_string());
                } else if st.run_state == EngineRunState::RateLimited {
                    rec.status = core_types::TestSessionStatus::Failed;
                    rec.message = Some("引擎处于限流熔断保护状态，测试未启动".to_string());
                } else {
                    rec.status = core_types::TestSessionStatus::Failed;
                    rec.message =
                        Some(st.status_message.clone().unwrap_or_else(|| {
                            "并发任务已满或引擎保护态拒绝，测试未启动".to_string()
                        }));
                }
                ctx.log_hub.warn(
                    Some("ENGINE_LIVE_TEST_REJECTED"),
                    rec.message
                        .clone()
                        .unwrap_or_else(|| "真实测试未启动".to_string()),
                );
            }
            changed = true;
        }
    }
    if changed {
        ctx.live_test.bump_revision();
    }
}

/// 当前运行权限中文标签（写入宏启动日志）：管理员优先，其次 UIAccess 豁免，最后普通权限。
pub(crate) fn runtime_permission_label(is_admin: bool, ui_access: bool) -> &'static str {
    if is_admin {
        "管理员"
    } else if ui_access {
        "UIAccess豁免"
    } else {
        "普通权限"
    }
}

/// 播放模式中文全名（用于宏启动日志，含英文枚举名便于对照界面设置）。
pub(crate) fn playback_mode_label_zh(mode: core_types::PlaybackMode) -> &'static str {
    use core_types::PlaybackMode;
    match mode {
        PlaybackMode::OnPress => "单击执行一次 onPress",
        PlaybackMode::HoldRepeat => "按住循环 holdRepeat",
        PlaybackMode::Toggle => "开关切换 toggle",
        PlaybackMode::PressReleasePair => "按下/松开成对 pressReleasePair",
    }
}

/// 结束日志用中文结果解释；`CancelledByRelease` 且为 `HoldRepeat` 时追加改为一次性连招的建议。
pub(crate) fn macro_run_finished_message(summary: &MacroRunSummary) -> String {
    let outcome_zh = match summary.outcome {
        core_types::RunOutcome::Completed => "完整执行完毕",
        core_types::RunOutcome::CancelledByRelease => "触发键松开停止",
        core_types::RunOutcome::CancelledByProfileSwitch => "切换方案取消",
        core_types::RunOutcome::EmergencyStopped => "急停取消",
        core_types::RunOutcome::MasterDisabled => "总开关关闭取消",
        core_types::RunOutcome::InputSendFailed => "输入发送失败",
        core_types::RunOutcome::RateLimitTripped => "超速率保护停机",
        core_types::RunOutcome::StoppedByUser => "用户手动停止",
    };
    let mut msg = format!(
        "方案 `{}` 的一次宏任务运行结束（outcome={:?}，结果={}，耗时 {} ms）",
        summary.profile_name, summary.outcome, outcome_zh, summary.duration_ms
    );
    if summary.outcome == core_types::RunOutcome::CancelledByRelease
        && summary.mode == core_types::PlaybackMode::HoldRepeat
    {
        msg.push_str(
            "。若这是一套一次性连招而非循环动作，建议把触发模式改为「单击执行一次 onPress」，按一下即可完整执行。",
        );
    }
    msg
}

/// 真实物理触发启动非 LiveTest 宏任务时写 Info 日志（同一绑定/任务 500ms 内合并节流防刷爆）。
fn log_macro_task_starts(
    ctx: &EngineHostContext,
    tasks: &[core_types::RunningTaskDto],
    seen_task_ids: &mut std::collections::HashSet<String>,
    start_log_at: &mut std::collections::HashMap<String, Instant>,
) {
    let mut still_running: std::collections::HashSet<&str> =
        std::collections::HashSet::with_capacity(tasks.len());
    for task in tasks {
        still_running.insert(task.task_id.as_str());
        if task.is_live_test {
            continue;
        }
        if task.macro_id.is_none() {
            continue;
        }
        if !seen_task_ids.insert(task.task_id.clone()) {
            continue;
        }
        let now = Instant::now();
        if let Some(last) = start_log_at.get(&task.task_id) {
            if now.duration_since(*last) < Duration::from_millis(500) {
                continue;
            }
        }
        start_log_at.insert(task.task_id.clone(), now);
        let trigger_label = task
            .trigger
            .as_ref()
            .map(|t| t.display_label())
            .unwrap_or_else(|| "未知触发键".to_string());
        ctx.log_hub.info(format!(
            "宏任务已启动：宏「{}」由 {} 触发（模式={}），当前运行权限={}",
            task.macro_name,
            trigger_label,
            playback_mode_label_zh(task.mode),
            runtime_permission_label(ctx.is_admin, ctx.ui_access)
        ));
    }
    seen_task_ids.retain(|id| still_running.contains(id.as_str()));
}

fn process_notifications(
    ctx: &EngineHostContext,
    notes: &[EngineNotification],
    status_dirty: &mut bool,
    tasks_dirty: &mut bool,
    force_status_emit: &mut bool,
    profile_events_for_hooks: &mut Vec<core_types::ProfileChangedEvent>,
) {
    for n in notes {
        match n {
            EngineNotification::StatusDirty => *status_dirty = true,
            EngineNotification::TasksDirty => {
                *tasks_dirty = true;
                *status_dirty = true;
            }
            EngineNotification::Log {
                level,
                code,
                message,
            } => {
                ctx.log_hub.push(*level, code.clone(), message.clone());
            }
            EngineNotification::MacroRunFinished { summary } => {
                let mut live_finished = false;
                {
                    let mut inner = lock_or_recover(&ctx.live_test.inner);
                    if let Some(rec) = inner.current.as_mut().filter(|r| {
                        r.status == core_types::TestSessionStatus::Running
                            && summary.macro_id.as_deref() == Some(r.macro_id.as_str())
                    }) {
                        let (terminal_status, msg) = live_test_status_from_outcome(summary.outcome);
                        rec.status = terminal_status;
                        rec.message = msg;
                        live_finished = true;
                    }
                }
                if live_finished {
                    ctx.live_test.bump_revision();
                    *status_dirty = true;
                    *tasks_dirty = true;
                }
                {
                    let mut runs = lock_or_recover(&ctx.recent_runs);
                    runs.push_front(summary.clone());
                    while runs.len() > RECENT_RUN_CAPACITY {
                        runs.pop_back();
                    }
                }
                ctx.log_hub.push(
                    LogLevel::Info,
                    Some("MACRO_RUN_FINISHED".to_string()),
                    macro_run_finished_message(summary),
                );
            }
            EngineNotification::ProfileChanged {
                profile_id,
                name,
                generation,
                source,
            } => {
                let ev = core_types::ProfileChangedEvent {
                    profile_id: profile_id.clone(),
                    name: name.clone(),
                    generation: *generation,
                    source: *source,
                };
                ctx.event_sink
                    .emit_event(AppEvent::ProfileChanged(ev.clone()));
                profile_events_for_hooks.push(ev);
                *status_dirty = true;
                *force_status_emit = true;
            }
            EngineNotification::RuntimeEvent {
                macro_id,
                event,
                arg,
            } => {
                ctx.runtime_manager
                    .dispatch_engine_event(macro_id, event.clone(), *arg);
            }
            EngineNotification::RuntimeSessionRejected {
                session_id,
                message,
            } => {
                ctx.runtime_manager
                    .reject_session(session_id, message.as_str());
            }
            EngineNotification::LaunchAppRequested {
                task_id,
                macro_id,
                path,
                style,
            } => {
                // 引擎宿主线程绝不同步启动进程：只非阻塞投递到外部启动工作线程队列，
                // 队列满/断开由 LaunchQueue 记录 Error，绝不静默丢弃或 panic。
                ctx.external_launch_queue
                    .enqueue(crate::external_launch::LaunchRequest {
                        task_id: task_id.clone(),
                        macro_id: macro_id.clone(),
                        path: path.clone(),
                        style: *style,
                        generation: 0,
                    });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::{PlaybackMode, RunOutcome};

    #[test]
    fn runtime_permission_label_prefers_admin_then_uiaccess_then_normal() {
        assert_eq!(runtime_permission_label(true, false), "管理员");
        assert_eq!(runtime_permission_label(true, true), "管理员");
        assert_eq!(runtime_permission_label(false, true), "UIAccess豁免");
        assert_eq!(runtime_permission_label(false, false), "普通权限");
    }

    #[test]
    fn playback_mode_labels_cover_all_four_modes() {
        assert_eq!(
            playback_mode_label_zh(PlaybackMode::OnPress),
            "单击执行一次 onPress"
        );
        assert_eq!(
            playback_mode_label_zh(PlaybackMode::HoldRepeat),
            "按住循环 holdRepeat"
        );
        assert_eq!(
            playback_mode_label_zh(PlaybackMode::Toggle),
            "开关切换 toggle"
        );
        assert_eq!(
            playback_mode_label_zh(PlaybackMode::PressReleasePair),
            "按下/松开成对 pressReleasePair"
        );
    }

    fn summary(outcome: RunOutcome, mode: PlaybackMode) -> MacroRunSummary {
        MacroRunSummary {
            macro_id: Some("m1".to_string()),
            profile_id: "p1".to_string(),
            profile_name: "办公方案".to_string(),
            mode,
            outcome,
            duration_ms: 123,
        }
    }

    #[test]
    fn hotkey_nav_queue_full_logs_warning_with_action_and_reason() {
        let hub = LogHub::new(None);
        let (tx, rx) = crossbeam_channel::bounded::<HotkeyNavRequest>(1);
        assert!(enqueue_hotkey_nav(
            &tx,
            &hub,
            HotkeyNavRequest::Relative(-1)
        ));
        // 队列已满（容量 1）：不得静默丢弃，必须写 Warning 且保留既有请求 FIFO 顺序。
        assert!(!enqueue_hotkey_nav(&tx, &hub, HotkeyNavRequest::Direct(3)));
        let logs = hub.recent(20);
        let warn = logs
            .iter()
            .find(|l| l.code.as_deref() == Some("HOTKEY_NAV_QUEUE_FULL"))
            .expect("队列满必须记录 HOTKEY_NAV_QUEUE_FULL Warning");
        assert_eq!(warn.level, LogLevel::Warning);
        assert!(warn.message.contains("Direct(3)"), "{}", warn.message);
        assert!(warn.message.contains("队列"), "{}", warn.message);
        assert!(warn.message.contains("原因"), "{}", warn.message);
        assert_eq!(rx.try_recv().unwrap(), HotkeyNavRequest::Relative(-1));
        assert!(rx.try_recv().is_err(), "被丢弃的请求不得入队");
    }

    #[test]
    fn hotkey_nav_disconnected_logs_warning_instead_of_masking() {
        let hub = LogHub::new(None);
        let (tx, rx) = crossbeam_channel::bounded::<HotkeyNavRequest>(1);
        drop(rx);
        assert!(!enqueue_hotkey_nav(
            &tx,
            &hub,
            HotkeyNavRequest::Relative(1)
        ));
        let logs = hub.recent(20);
        let warn = logs
            .iter()
            .find(|l| l.code.as_deref() == Some("HOTKEY_NAV_QUEUE_FULL"))
            .expect("通道断开必须记录 Warning 不得静默");
        assert_eq!(warn.level, LogLevel::Warning);
        assert!(warn.message.contains("Relative(1)"), "{}", warn.message);
        assert!(warn.message.contains("断开"), "{}", warn.message);
    }

    #[test]
    fn finished_message_explains_completed_and_hold_repeat_release_suggestion() {
        let done =
            macro_run_finished_message(&summary(RunOutcome::Completed, PlaybackMode::OnPress));
        assert!(done.contains("完整执行完毕"), "{done}");
        assert!(!done.contains("单击执行一次 onPress"), "{done}");

        let hold_released = macro_run_finished_message(&summary(
            RunOutcome::CancelledByRelease,
            PlaybackMode::HoldRepeat,
        ));
        assert!(hold_released.contains("触发键松开停止"), "{hold_released}");
        assert!(
            hold_released.contains("若这是一套一次性连招而非循环动作"),
            "{hold_released}"
        );

        // 非 HoldRepeat 模式的松开取消不追加一次性连招建议。
        let on_press_released = macro_run_finished_message(&summary(
            RunOutcome::CancelledByRelease,
            PlaybackMode::OnPress,
        ));
        assert!(on_press_released.contains("触发键松开停止"));
        assert!(!on_press_released.contains("单击执行一次 onPress"));
    }
}
