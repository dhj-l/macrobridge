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
    EngineRunState as ERun, EngineStatusDto, InputAction, InputSink, LogLevel, MacroEngine,
    MacroRunSummary, ProfileSwitchSource, RuntimeRoutingTable, SendMeta, TasksChangedEvent,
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
    pub is_admin: bool,
    pub win_sink: Option<Arc<Mutex<WinSendInputBackend>>>,
    pub live_test: Arc<LiveTestShared>,
    pub log_hub: Arc<LogHub>,
    pub event_sink: Arc<dyn EventSink>,
    pub shell_hooks: Arc<dyn ShellHooks>,
    pub shutdown: Arc<AtomicBool>,
    pub recent_runs: Arc<Mutex<std::collections::VecDeque<MacroRunSummary>>>,
}

pub struct EngineHostChannels {
    pub ctrl_rx: Receiver<CtrlItem>,
    pub hotkey_rx: Receiver<HotkeyAction>,
    pub release_rx: Receiver<core_types::HookEvent>,
    pub normal_rx: Receiver<core_types::HookEvent>,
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
        clear_hook_suppression(&ctx.hook_handle);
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

        // 2. Release 保留队列优先排空（有界批次防极端洪峰单轮过长，剩余下轮立即继续）。
        for _ in 0..RELEASE_BATCH_LIMIT {
            match release_rx.try_recv() {
                Ok(ev) => {
                    engine.handle_hook_event(&ev, &mut notes);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        // 3. 普通事件限量批次（单轮最多 256 条）。
        for _ in 0..NORMAL_BATCH_LIMIT {
            match normal_rx.try_recv() {
                Ok(ev) => {
                    engine.handle_hook_event(&ev, &mut notes);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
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

        let status_dto = EngineStatusDto::from_runtime(
            &stats,
            hook_status_from_u8(ctx.hook_status_code.load(Ordering::Relaxed)),
            ctx.is_admin,
            ctx.live_test.dto(),
        );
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
    let final_dto = EngineStatusDto::from_runtime(
        &final_stats,
        hook_status_from_u8(ctx.hook_status_code.load(Ordering::Relaxed)),
        ctx.is_admin,
        None,
    );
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
                    format!(
                        "方案 `{}` 的一次宏任务运行结束（outcome={:?}，耗时 {} ms）",
                        summary.profile_name, summary.outcome, summary.duration_ms
                    ),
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
        }
    }
}
