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

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use core_types::{
    ApiError, Clock, EngineControlCommand, EngineNotification, EngineRunState,
    EngineRunState as ERun, EngineStatusDto, HookEvent, HookEventKind, InputAction, InputSink,
    LogLevel, MacroEngine, MacroRunSummary, ProfileSwitchSource, RuntimeRoutingTable, SendMeta,
    TasksChangedEvent,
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
    pub auto_switch_lock_override: Option<Duration>,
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

fn schedule_hotkey_profile_switch(
    engine: &mut EngineCore,
    ctx: &EngineHostContext,
    target_id: &str,
    notes: &mut Vec<EngineNotification>,
) {
    let built = {
        let cfg = lock_or_recover(&ctx.shared_config);
        cfg.profile_by_id(target_id).map(|p| {
            let master_on = engine.runtime_stats().master_enabled;
            let (routing, _w) = cfg.build_routing(p, 0, master_on);
            (p.id.clone(), routing)
        })
    };
    if let Some((id, routing)) = built {
        engine.handle_control(
            EngineControlCommand::ApplyProfileSwitch {
                routing,
                source: ProfileSwitchSource::Hotkey,
            },
            notes,
        );
        {
            let mut cfg = lock_or_recover(&ctx.shared_config);
            cfg.config.active_profile_id = id;
        }
        let _ = ctx.flush_tx.try_send(());
        crate::service::disable_identification_now(
            &ctx.input_switches,
            &ctx.hook_handle,
            &ctx.log_hub,
            "热键切换方案",
        );
        clear_hook_suppression(&ctx.hook_handle);
        // 热键切方案属于手动切换：设置手动锁定截止时间，阻止按应用自动切换立刻切回。
        {
            let minutes = lock_or_recover(&ctx.shared_config)
                .config
                .settings
                .auto_switch
                .manual_lock_minutes;
            ctx.auto_switch
                .lock_manual(minutes, ctx.auto_switch_lock_override);
            ctx.auto_switch.notify();
        }
        // 运行时会话切换在独立线程执行（避免引擎宿主线程内等待会话线程退出造成阻塞）。
        let rm = ctx.runtime_manager.clone();
        let _ = std::thread::Builder::new()
            .name("macrobridge-runtime-sync".to_string())
            .spawn(move || rm.on_profile_switched());
    }
}

fn handle_hotkey_action(
    engine: &mut EngineCore,
    ctx: &EngineHostContext,
    action: HotkeyAction,
    notes: &mut Vec<EngineNotification>,
) {
    let stats = engine.runtime_stats();
    match action {
        HotkeyAction::PrevProfile | HotkeyAction::NextProfile => {
            let delta: i64 = if action == HotkeyAction::PrevProfile {
                -1
            } else {
                1
            };
            let target = {
                let cfg = lock_or_recover(&ctx.shared_config);
                let sorted = cfg.sorted_profiles();
                if sorted.is_empty() {
                    None
                } else {
                    let idx = sorted
                        .iter()
                        .position(|p| p.id == stats.active_profile_id)
                        .unwrap_or(0) as i64;
                    let len = sorted.len() as i64;
                    let next = ((idx + delta) % len + len) % len;
                    sorted.get(next as usize).map(|p| p.id.clone())
                }
            };
            if let Some(id) = target {
                schedule_hotkey_profile_switch(engine, ctx, &id, notes);
            }
        }
        HotkeyAction::DirectProfile(slot) => {
            let target = {
                let cfg = lock_or_recover(&ctx.shared_config);
                cfg.sorted_profiles().get(slot).map(|p| p.id.clone())
            };
            match target {
                Some(id) => schedule_hotkey_profile_switch(engine, ctx, &id, notes),
                None => {
                    notes.push(EngineNotification::Log {
                        level: LogLevel::Debug,
                        code: None,
                        message: format!(
                            "直达方案热键槽位 {}（第 {} 套）越界或不存在方案，已忽略",
                            slot,
                            slot + 1
                        ),
                    });
                }
            }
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
        }
        HotkeyAction::EmergencyStop => {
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
    // 真实物理触发宏任务启动日志：按任务/绑定 ID 记录已见集合与 500ms 节流时间戳。
    let mut seen_task_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut start_log_at: std::collections::HashMap<String, Instant> =
        std::collections::HashMap::new();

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
                    handle_hotkey_action(&mut engine, &ctx, action, &mut notes);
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
            ctx.runtime_manager.stop_missing_from_engine(&active_ids);
        }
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
