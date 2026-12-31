use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use core_types::error_codes as codes;
use core_types::keys::resolve_key_ref;
use core_types::{
    AppSettings, Binding, Clock, CompiledProgram, EngineControlCommand, EngineHeldInputs,
    EngineNotification, EngineRunState, EngineRuntimeStats, HookEvent, HookEventKind, InputAction,
    InputSink, KeyRef, LaunchStyle, LogLevel, MacroEngine, MacroMouseButton, MacroRunSummary,
    PhysicalMouseButton, PhysicalTriggerKey, PlaybackMode, ProfileSwitchSource, RetriggerPolicy,
    RunOutcome, RuntimeRoute, RuntimeRoutingTable, SendMeta, TaskRunState, TriggerSpec,
};

use crate::interpreter::{frames_for_root, step_work_unit, Frame, StepPause};
use crate::ledger::{key_ledger_eq, Ledger, LedgerEntry};
use crate::prng::SplitMix64;

const SLICE_MAX_WORK_UNITS: usize = 512;
const SLICE_MAX_MICROS: u64 = 2_000;
const MAX_CONCURRENCY_WARN_INTERVAL_MICROS: u64 = 1_000_000;
const BACKEND_FAILURE_WINDOW_MICROS: u64 = 3_000_000;
const BACKEND_FAILURE_THRESHOLD: usize = 10;
const MAX_TICK_HEAP_POPS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Once,
    Repeating,
    PairPressed {
        press_running: bool,
    },
    PairReleasing,
    /// 沙箱运行时会话（阶段 0，ADR 0009）：不调度 IR 帧，仅托管输入账本并接收动作批次。
    Runtime,
}

struct Task {
    handle: u64,
    task_id: String,
    macro_id: Option<String>,
    macro_name: String,
    profile_id: String,
    profile_name: String,
    trigger: Option<TriggerSpec>,
    /// 阶段 4：层内任务所属临时层 id（基础层任务为 None）。
    layer_id: Option<String>,
    mode: PlaybackMode,
    is_live_test: bool,
    generation: u64,
    started_at_micros: u64,
    round_start_micros: u64,
    round_count: u64,
    step_count: u64,
    program: Option<Arc<CompiledProgram>>,
    release_program: Option<Arc<CompiledProgram>>,
    frames: Vec<Frame>,
    ledger: Ledger,
    phase: Phase,
    repeat_interval_ms: u32,
    interval_includes_body_delay: bool,
    next_wake: Option<u64>,
    epoch: u64,
}

impl Task {
    fn physical_main_trigger(&self) -> Option<PhysicalTriggerKey> {
        match self.trigger.as_ref()? {
            TriggerSpec::MouseButton { button } => {
                Some(PhysicalTriggerKey::Mouse { button: *button })
            }
            TriggerSpec::KeyboardHotkey { key, .. } => {
                let vk = resolve_key_ref(key)?.vk;
                if vk == 0 {
                    None
                } else {
                    Some(PhysicalTriggerKey::Key { vk })
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeapEntry {
    deadline_micros: u64,
    tie_break_seq: u64,
    handle: u64,
    epoch: u64,
}

impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .deadline_micros
            .cmp(&self.deadline_micros)
            .then_with(|| other.tie_break_seq.cmp(&self.tie_break_seq))
            .then_with(|| other.handle.cmp(&self.handle))
            .then_with(|| other.epoch.cmp(&self.epoch))
    }
}

impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

enum SliceCompletion {
    Removed {
        outcome: RunOutcome,
        warn_unclosed: bool,
    },
    RepeatingNextRound {
        deadline: u64,
    },
    PairPressIdle,
    Scheduled {
        deadline: u64,
    },
}

/// 阶段 4：引擎侧当前激活的临时层状态（按 `profile_generation` 归属）。
#[derive(Debug, Clone)]
struct ActiveLayerState {
    layer_id: String,
    layer_name: String,
    hold_button: PhysicalMouseButton,
    generation: u64,
}

/// IR 执行引擎与四种播放模式调度状态机。纯内存实现，全部调度只读注入的 `Clock`。
pub struct EngineCore {
    clock: Arc<dyn Clock>,
    sink: Box<dyn InputSink>,
    settings: AppSettings,
    routing: Arc<RuntimeRoutingTable>,
    master_enabled: bool,
    emergency_stopped: bool,
    run_state: EngineRunState,
    status_message: Option<String>,
    profile_generation: u64,
    physically_pressed_keys: HashSet<u16>,
    physically_pressed_mouse: HashSet<PhysicalMouseButton>,
    release_barrier: HashSet<PhysicalTriggerKey>,
    active_layer: Option<ActiveLayerState>,
    tasks: BTreeMap<u64, Task>,
    next_handle: u64,
    heap: std::collections::BinaryHeap<HeapEntry>,
    next_tie_seq: u64,
    rng: SplitMix64,
    tokens: f64,
    last_refill_micros: u64,
    last_max_tasks_warn_micros: Option<u64>,
    /// 运行时迟到动作告警节流时间戳（500ms）。
    last_runtime_missing_warn_micros: Option<u64>,
    /// 阶段 3 录制门控：录制（含倒计时）期间暂停向运行时会话转发事件/触发脚本动作。
    /// 由引擎宿主线程每轮按 `InputEventSwitches::recording_active` 刷新；只影响事件转发，
    /// 不影响物理 Release 的静态清理/取消 holdRepeat/成对释放逻辑。
    runtime_events_paused: bool,
    backend_failure_times: VecDeque<u64>,
    today_trigger_count: u64,
    rate_limited_count: u64,
    self_injected_filtered_count: u64,
}

impl EngineCore {
    pub fn new(
        clock: Arc<dyn Clock>,
        sink: Box<dyn InputSink>,
        initial_routing: Arc<RuntimeRoutingTable>,
        settings: AppSettings,
        master_enabled: bool,
        rng_seed: u64,
    ) -> Self {
        let now = clock.now_micros();
        let run_state = if master_enabled {
            EngineRunState::Running
        } else {
            EngineRunState::Paused
        };
        let mut routing = (*initial_routing).clone();
        routing.triggers_enabled = master_enabled && run_state == EngineRunState::Running;
        let rate = f64::from(settings.max_input_events_per_second.max(1));
        // 令牌桶规则：容量 = 2 * max_input_events_per_second（允许最高 2 倍短时突发额度），
        // 平滑补充公式：tokens = min(cap, tokens + elapsed_micros * rate / 1_000_000)。
        let cap = rate * 2.0;
        Self {
            clock,
            sink,
            settings,
            routing: Arc::new(routing),
            master_enabled,
            emergency_stopped: false,
            run_state,
            status_message: None,
            profile_generation: initial_routing.generation,
            physically_pressed_keys: HashSet::new(),
            physically_pressed_mouse: HashSet::new(),
            release_barrier: HashSet::new(),
            active_layer: None,
            tasks: BTreeMap::new(),
            next_handle: 1,
            heap: std::collections::BinaryHeap::new(),
            next_tie_seq: 0,
            rng: SplitMix64::new(rng_seed),
            tokens: cap,
            last_refill_micros: now,
            last_max_tasks_warn_micros: None,
            last_runtime_missing_warn_micros: None,
            runtime_events_paused: false,
            backend_failure_times: VecDeque::new(),
            today_trigger_count: 0,
            rate_limited_count: 0,
            self_injected_filtered_count: 0,
        }
    }

    /// 暂停/恢复运行时事件转发（录制倒计时与录制期间为 true）。
    /// 仅屏蔽由事件触发的脚本派发；引擎仍正常维护物理按下集、释放屏障与静态任务取消。
    pub fn set_runtime_events_paused(&mut self, paused: bool) {
        self.runtime_events_paused = paused;
    }

    fn send_meta(&self) -> SendMeta {
        SendMeta {
            keyboard_mode: self.settings.keyboard_mode,
        }
    }

    fn compute_triggers_enabled(&self) -> bool {
        self.master_enabled && !self.emergency_stopped && self.run_state == EngineRunState::Running
    }

    fn sync_routing_flags(&mut self) {
        let enabled = self.compute_triggers_enabled();
        if self.routing.triggers_enabled != enabled {
            Arc::make_mut(&mut self.routing).triggers_enabled = enabled;
        }
    }

    fn summary_for(task: &Task, outcome: RunOutcome, now_micros: u64) -> MacroRunSummary {
        MacroRunSummary {
            macro_id: task.macro_id.clone(),
            profile_id: task.profile_id.clone(),
            profile_name: task.profile_name.clone(),
            mode: task.mode,
            outcome,
            duration_ms: now_micros.saturating_sub(task.started_at_micros) / 1_000,
        }
    }

    fn push_log(
        out: &mut Vec<EngineNotification>,
        level: LogLevel,
        code: Option<&str>,
        message: impl Into<String>,
    ) {
        out.push(EngineNotification::Log {
            level,
            code: code.map(str::to_string),
            message: message.into(),
        });
    }

    fn push_run_finished(&self, out: &mut Vec<EngineNotification>, summary: MacroRunSummary) {
        out.push(EngineNotification::MacroRunFinished { summary });
    }

    fn push_dirty(&self, out: &mut Vec<EngineNotification>) {
        out.push(EngineNotification::StatusDirty);
        out.push(EngineNotification::TasksDirty);
    }

    fn release_batch_bypass_bucket(
        &mut self,
        actions: Vec<InputAction>,
        out: &mut Vec<EngineNotification>,
    ) {
        if actions.is_empty() {
            return;
        }
        let cost = actions.len() as f64;
        match self.sink.send_batch(&actions, self.send_meta()) {
            Ok(()) => {
                self.tokens = (self.tokens - cost).max(0.0);
            }
            Err(err) => {
                // 释放失败绝不反复重试卡死调度循环：记录日志并把账本视为已清理。
                Self::push_log(
                    out,
                    LogLevel::Error,
                    Some(if err.code.is_empty() {
                        codes::INPUT_SEND_PARTIAL
                    } else {
                        err.code.as_str()
                    }),
                    format!(
                        "释放持有输入时后端返回错误（账本已清理防死循环）：{}",
                        err.message
                    ),
                );
            }
        }
    }

    fn cancel_matching_tasks(
        &mut self,
        pred: impl Fn(&Task) -> bool,
        outcome: RunOutcome,
        extra_releases: Vec<InputAction>,
        out: &mut Vec<EngineNotification>,
    ) -> usize {
        let handles: Vec<u64> = self
            .tasks
            .iter()
            .filter(|(_, t)| pred(t))
            .map(|(h, _)| *h)
            .collect();
        let count = handles.len();
        let mut releases = extra_releases;
        let now = self.clock.now_micros();
        let mut summaries = Vec::with_capacity(count);
        for h in handles.into_iter().rev() {
            if let Some(t) = self.tasks.remove(&h) {
                releases.extend(t.ledger.release_actions_reverse());
                summaries.push(Self::summary_for(&t, outcome, now));
            }
        }
        self.release_batch_bypass_bucket(releases, out);
        for summary in summaries {
            self.push_run_finished(out, summary);
        }
        count
    }

    fn cancel_all_tasks(&mut self, outcome: RunOutcome, out: &mut Vec<EngineNotification>) {
        self.cancel_matching_tasks(|_| true, outcome, Vec::new(), out);
        self.heap.clear();
        // 阶段 4：切方案/急停/总开关关闭/限流熔断/故障保护等全量取消时同步清空层状态。
        self.active_layer = None;
    }

    fn refill_tokens(&mut self, now: u64) {
        let rate = f64::from(self.settings.max_input_events_per_second.max(1));
        let cap = rate * 2.0;
        let elapsed = now.saturating_sub(self.last_refill_micros) as f64;
        self.tokens = (self.tokens + elapsed * rate / 1_000_000.0)
            .min(cap)
            .max(0.0);
        self.last_refill_micros = now;
    }

    fn trip_rate_limit(&mut self, out: &mut Vec<EngineNotification>) {
        // 先把所有任务移出调度并逆序释放账本（释放批次走 release_batch_bypass_bucket，确保尽力发出防卡键）。
        self.cancel_all_tasks(RunOutcome::RateLimitTripped, out);
        self.active_layer = None;
        self.master_enabled = false;
        self.run_state = EngineRunState::RateLimited;
        self.rate_limited_count = self.rate_limited_count.saturating_add(1);
        self.tokens = 0.0;
        self.last_refill_micros = self.clock.now_micros();
        self.status_message =
            Some("输入事件速率超过令牌桶上限，已进入限流熔断保护；请手动恢复总开关".to_string());
        self.sync_routing_flags();
        Self::push_log(
            out,
            LogLevel::Error,
            Some(codes::ENGINE_RATE_LIMIT_TRIPPED),
            "模拟输入事件速率超限，已触发令牌桶熔断：停止全部宏并释放持有输入、关闭总开关；必须手动恢复总开关才能重新触发",
        );
        self.push_dirty(out);
    }

    fn on_task_batch_failed(
        &mut self,
        handle: u64,
        failed_batch: &[InputAction],
        err: core_types::BackendError,
        out: &mut Vec<EngineNotification>,
    ) {
        let now = self.clock.now_micros();
        self.backend_failure_times.push_back(now);
        while let Some(front) = self.backend_failure_times.front() {
            if now.saturating_sub(*front) > BACKEND_FAILURE_WINDOW_MICROS {
                self.backend_failure_times.pop_front();
            } else {
                break;
            }
        }

        // 合并“已确认账本”与“本次失败批次中的按下动作”，覆盖部分 SendInput 已生效的情况。
        let mut cleanup_ledger = self
            .tasks
            .get(&handle)
            .map(|t| t.ledger.clone())
            .unwrap_or_default();
        for action in failed_batch {
            match action {
                InputAction::KeyDown { key } => cleanup_ledger.press_key(key),
                InputAction::MouseDown { button } => cleanup_ledger.press_mouse(*button),
                _ => {}
            }
        }
        let releases = cleanup_ledger.release_actions_reverse();

        let summary = self
            .tasks
            .remove(&handle)
            .map(|t| Self::summary_for(&t, RunOutcome::InputSendFailed, self.clock.now_micros()));
        self.release_batch_bypass_bucket(releases, out);
        if let Some(summary) = summary {
            self.push_run_finished(out, summary);
        }
        let code = if err.code.is_empty() {
            codes::INPUT_SEND_PARTIAL
        } else {
            err.code.as_str()
        };
        Self::push_log(
            out,
            LogLevel::Error,
            Some(code),
            format!(
                "模拟输入发送失败，已取消当前任务并清理账本（模拟输入被系统拦截，目标程序可能以更高权限运行）：{}",
                err.message
            ),
        );
        self.push_dirty(out);

        if self.backend_failure_times.len() >= BACKEND_FAILURE_THRESHOLD {
            self.enter_fault_protection(out);
        }
    }

    fn enter_fault_protection(&mut self, out: &mut Vec<EngineNotification>) {
        self.cancel_all_tasks(RunOutcome::InputSendFailed, out);
        self.active_layer = None;
        self.master_enabled = false;
        self.run_state = EngineRunState::Faulted;
        self.backend_failure_times.clear();
        self.status_message = Some(
            "模拟输入连续失败，已自动关闭总开关进入保护状态，目标程序可能以更高权限运行"
                .to_string(),
        );
        self.sync_routing_flags();
        Self::push_log(
            out,
            LogLevel::Error,
            Some(codes::INPUT_SEND_PARTIAL),
            "模拟输入连续失败，已自动关闭总开关进入保护状态，目标程序可能以更高权限运行；请确认权限后手动恢复总开关",
        );
        self.push_dirty(out);
    }

    fn concurrency_available(&mut self, out: &mut Vec<EngineNotification>) -> bool {
        let max = self.settings.max_concurrent_tasks.clamp(1, 32) as usize;
        if self.tasks.len() < max {
            return true;
        }
        let now = self.clock.now_micros();
        let should_warn = match self.last_max_tasks_warn_micros {
            None => true,
            Some(last) => now.saturating_sub(last) >= MAX_CONCURRENCY_WARN_INTERVAL_MICROS,
        };
        if should_warn {
            self.last_max_tasks_warn_micros = Some(now);
            Self::push_log(
                out,
                LogLevel::Warning,
                Some(codes::ENGINE_MAX_TASKS_REACHED),
                format!("当前并发宏任务/会话数已达上限 {max}，已忽略新触发"),
            );
        }
        false
    }

    fn is_entry_live(&self, entry: &HeapEntry) -> bool {
        self.tasks
            .get(&entry.handle)
            .map(|t| {
                t.epoch == entry.epoch
                    && t.next_wake.is_some()
                    && t.generation == self.profile_generation
            })
            .unwrap_or(false)
    }

    fn schedule_task(&mut self, handle: u64, deadline: u64) {
        self.next_tie_seq = self.next_tie_seq.wrapping_add(1);
        let tie = self.next_tie_seq;
        if let Some(task) = self.tasks.get_mut(&handle) {
            task.epoch = task.epoch.wrapping_add(1);
            task.next_wake = Some(deadline);
            self.heap.push(HeapEntry {
                deadline_micros: deadline,
                tie_break_seq: tie,
                handle,
                epoch: task.epoch,
            });
        }
    }

    fn allocate_handle(&mut self) -> u64 {
        let h = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1).max(1);
        h
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_binding_task(
        &mut self,
        route: &RuntimeRoute,
        task_id: String,
        macro_id: Option<String>,
        mode: PlaybackMode,
        program: Option<Arc<CompiledProgram>>,
        release_program: Option<Arc<CompiledProgram>>,
        phase: Phase,
        now: u64,
    ) -> u64 {
        let handle = self.allocate_handle();
        let frames = program
            .as_ref()
            .map(|p| frames_for_root(&p.program.root))
            .unwrap_or_default();
        let schedule_immediately = task_should_schedule_initial(&phase, &frames);
        let task = Task {
            handle,
            task_id,
            macro_id,
            macro_name: route.macro_name.clone(),
            profile_id: self.routing.profile_id.clone(),
            profile_name: self.routing.profile_name.clone(),
            trigger: Some(route.binding.trigger.clone()),
            layer_id: route.layer_id.clone(),
            mode,
            is_live_test: false,
            generation: self.profile_generation,
            started_at_micros: now,
            round_start_micros: now,
            round_count: 0,
            step_count: 0,
            program,
            release_program,
            frames,
            ledger: Ledger::default(),
            phase,
            repeat_interval_ms: route.binding.repeat_interval_ms.max(1),
            interval_includes_body_delay: route.binding.interval_includes_body_delay,
            next_wake: None,
            epoch: 0,
        };
        self.tasks.insert(handle, task);
        if schedule_immediately {
            self.schedule_task(handle, now);
        }
        handle
    }

    fn run_task_slice(&mut self, handle: u64, now: u64, out: &mut Vec<EngineNotification>) {
        let default_hold = self.settings.click_hold_ms;
        let slice_start_clock = self.clock.now_micros();
        // 引擎不执行任何外部启动：只在本切片内收集 launch_app 请求，切片结束后统一发宿主通知。
        let (launch_task_id, launch_macro_id) = match self.tasks.get(&handle) {
            Some(t) => (t.task_id.clone(), t.macro_id.clone()),
            None => (String::new(), None),
        };
        let mut launches: Vec<(String, LaunchStyle)> = Vec::new();

        let Some((batch, next_ledger, completion, pause_unclosed)) = (|| {
            let task = self.tasks.get_mut(&handle)?;
            let program = task.program.clone()?;
            let mut work_ledger = task.ledger.clone();
            let mut batch = Vec::new();
            let rng = &mut self.rng;
            let mut rand_range = |min: u32, max: u32| rng.range_inclusive(min, max);
            let mut work_units = 0usize;
            let mut on_launch = |path: &str, style: LaunchStyle| {
                launches.push((path.to_string(), style));
            };

            let pause = loop {
                if work_units >= SLICE_MAX_WORK_UNITS {
                    break StepPause::SliceBudget;
                }
                if self.clock.now_micros().saturating_sub(slice_start_clock) >= SLICE_MAX_MICROS {
                    break StepPause::SliceBudget;
                }
                let (p, consumed) = step_work_unit(
                    &program.program.root,
                    &mut task.frames,
                    &mut work_ledger,
                    &mut batch,
                    &mut task.step_count,
                    default_hold,
                    &mut rand_range,
                    &mut on_launch,
                );
                if consumed {
                    work_units += 1;
                }
                if p != StepPause::None {
                    break p;
                }
            };

            let (completion, unclosed_warn) = match pause {
                StepPause::BodyFinished => match task.phase {
                    Phase::Once => {
                        let warn = !work_ledger.is_empty();
                        if warn {
                            batch.extend(work_ledger.release_actions_reverse());
                        }
                        work_ledger = Ledger::default();
                        (
                            SliceCompletion::Removed {
                                outcome: RunOutcome::Completed,
                                warn_unclosed: warn,
                            },
                            warn,
                        )
                    }
                    Phase::Repeating => {
                        let interval_micros =
                            u64::from(task.repeat_interval_ms.max(1)).saturating_mul(1_000);
                        // intervalIncludesBodyDelay=true：max(本轮开始+间隔, now)（正文超时立即衔接但由调度让出一次 tick）。
                        let deadline = if task.interval_includes_body_delay {
                            now.max(task.round_start_micros.saturating_add(interval_micros))
                        } else {
                            now.saturating_add(interval_micros)
                        };
                        (SliceCompletion::RepeatingNextRound { deadline }, false)
                    }
                    Phase::PairPressed { .. } => (SliceCompletion::PairPressIdle, false),
                    Phase::PairReleasing => {
                        // 松开宏完成（或空松开宏）后无条件逆序释放 PairSession 剩余账本。
                        batch.extend(work_ledger.release_actions_reverse());
                        work_ledger = Ledger::default();
                        // PairSession 因物理松开而终止：采用 CancelledByRelease 作为汇总结果码。
                        (
                            SliceCompletion::Removed {
                                outcome: RunOutcome::CancelledByRelease,
                                warn_unclosed: false,
                            },
                            false,
                        )
                    }
                    Phase::Runtime => (SliceCompletion::PairPressIdle, false),
                },
                StepPause::YieldNow | StepPause::SliceBudget | StepPause::None => {
                    (SliceCompletion::Scheduled { deadline: now }, false)
                }
                StepPause::SleepMs(ms) => (
                    SliceCompletion::Scheduled {
                        deadline: now.saturating_add(u64::from(ms).saturating_mul(1_000)),
                    },
                    false,
                ),
            };

            Some((batch, work_ledger, completion, unclosed_warn))
        })() else {
            // 没有可执行正文的任务不应留在调度堆中反复唤醒。
            if let Some(task) = self.tasks.get(&handle) {
                if matches!(task.phase, Phase::PairPressed { .. }) {
                    if let Some(t) = self.tasks.get_mut(&handle) {
                        t.phase = Phase::PairPressed {
                            press_running: false,
                        };
                        t.next_wake = None;
                    }
                    return;
                }
            }
            let _ = self.cancel_matching_tasks(
                |t| t.handle == handle,
                RunOutcome::Completed,
                Vec::new(),
                out,
            );
            self.push_dirty(out);
            return;
        };

        // `launch_app` 仅发出通知（引擎不阻塞、不调用任何 OS API）；通知顺序与节点顺序一致。
        for (path, style) in launches {
            out.push(EngineNotification::LaunchAppRequested {
                task_id: launch_task_id.clone(),
                macro_id: launch_macro_id.clone(),
                path,
                style,
            });
        }

        if !batch.is_empty() {
            self.refill_tokens(now);
            let cost: f64 = batch.iter().map(|a| f64::from(a.rate_limit_tokens())).sum();
            if self.tokens < cost {
                self.trip_rate_limit(out);
                return;
            }
            if let Err(err) = self.sink.send_batch(&batch, self.send_meta()) {
                self.on_task_batch_failed(handle, &batch, err, out);
                return;
            }
            self.tokens = (self.tokens - cost).max(0.0);
        }

        if let Some(task) = self.tasks.get_mut(&handle) {
            task.ledger = next_ledger;
        }

        match completion {
            SliceCompletion::Removed {
                outcome,
                warn_unclosed,
            } => {
                if pause_unclosed || warn_unclosed {
                    Self::push_log(
                        out,
                        LogLevel::Warning,
                        Some(codes::IR_VALIDATION_FAILED),
                        "宏结束时存在未松开输入，已自动兜底释放",
                    );
                }
                let summary = self
                    .tasks
                    .remove(&handle)
                    .map(|t| Self::summary_for(&t, outcome, self.clock.now_micros()));
                if let Some(summary) = summary {
                    self.push_run_finished(out, summary);
                }
                self.push_dirty(out);
            }
            SliceCompletion::RepeatingNextRound { deadline } => {
                if let Some(task) = self.tasks.get_mut(&handle) {
                    task.round_count = task.round_count.saturating_add(1);
                    task.round_start_micros = deadline;
                    if let Some(p) = &task.program {
                        task.frames = frames_for_root(&p.program.root);
                    }
                }
                self.schedule_task(handle, deadline);
            }
            SliceCompletion::PairPressIdle => {
                if let Some(task) = self.tasks.get_mut(&handle) {
                    task.phase = Phase::PairPressed {
                        press_running: false,
                    };
                    task.next_wake = None;
                    task.epoch = task.epoch.wrapping_add(1);
                }
            }
            SliceCompletion::Scheduled { deadline } => {
                self.schedule_task(handle, deadline);
            }
        }
    }

    fn current_physical_barrier(&self) -> HashSet<PhysicalTriggerKey> {
        let mut set = HashSet::new();
        for vk in &self.physically_pressed_keys {
            if *vk != 0 {
                set.insert(PhysicalTriggerKey::Key { vk: *vk });
            }
        }
        for button in &self.physically_pressed_mouse {
            set.insert(PhysicalTriggerKey::Mouse { button: *button });
        }
        set
    }

    fn modifier_flags(&self, exclude_vk: u16) -> (bool, bool, bool, bool) {
        let pressed_any = |vks: &[u16]| -> bool {
            vks.iter()
                .any(|vk| *vk != exclude_vk && self.physically_pressed_keys.contains(vk))
        };
        // VK_SHIFT=0x10, VK_CONTROL=0x11, VK_MENU=0x12；L/R 具体 VK 0xA0..=0xA5；L/R WIN 0x5B/0x5C。
        let ctrl = pressed_any(&[0x11, 0xA2, 0xA3]);
        let alt = pressed_any(&[0x12, 0xA4, 0xA5]);
        let shift = pressed_any(&[0x10, 0xA0, 0xA1]);
        let win = pressed_any(&[0x5B, 0x5C]);
        (ctrl, alt, shift, win)
    }

    /// 阶段 4：当前生效的临时层路由（需与当前世代一致）。
    fn active_layer_route(&self) -> Option<&core_types::RuntimeLayerRoute> {
        let active = self.active_layer.as_ref()?;
        if active.generation != self.profile_generation {
            return None;
        }
        self.routing
            .layer_for_hold_button(active.hold_button)
            .filter(|layer| layer.layer_id == active.layer_id)
    }

    fn lookup_route(&self, event: &HookEvent) -> Option<RuntimeRoute> {
        match event.kind {
            HookEventKind::MouseDown | HookEventKind::MouseUp => {
                let button = event.mouse_button_from_code()?;
                if let Some(layer) = self.active_layer_route() {
                    if let Some(route) = layer.lookup_mouse(button) {
                        return Some(route.clone());
                    }
                }
                self.routing.lookup_mouse(button).cloned()
            }
            HookEventKind::KeyDown | HookEventKind::KeyUp => {
                let (ctrl, alt, shift, win) = self.modifier_flags(event.code);
                if let Some(layer) = self.active_layer_route() {
                    if let Some(route) = layer.lookup_keyboard(event.code, ctrl, alt, shift, win) {
                        return Some(route.clone());
                    }
                }
                self.routing
                    .lookup_keyboard(event.code, ctrl, alt, shift, win)
                    .cloned()
            }
            HookEventKind::Wheel => None,
        }
    }

    fn handle_hold_release_for_trigger(
        &mut self,
        trigger: &PhysicalTriggerKey,
        out: &mut Vec<EngineNotification>,
    ) -> usize {
        let n = self.cancel_matching_tasks(
            |t| {
                t.mode == PlaybackMode::HoldRepeat
                    && t.physical_main_trigger().as_ref() == Some(trigger)
            },
            RunOutcome::CancelledByRelease,
            Vec::new(),
            out,
        );
        if n > 0 {
            self.push_dirty(out);
        }
        n
    }

    fn start_pair_release_for_trigger(
        &mut self,
        trigger: &PhysicalTriggerKey,
        out: &mut Vec<EngineNotification>,
    ) -> usize {
        let handles: Vec<u64> = self
            .tasks
            .iter()
            .filter(|(_, t)| {
                t.mode == PlaybackMode::PressReleasePair
                    && matches!(t.phase, Phase::PairPressed { .. })
                    && t.physical_main_trigger().as_ref() == Some(trigger)
            })
            .map(|(h, _)| *h)
            .collect();
        let count = handles.len();
        let now = self.clock.now_micros();
        for handle in handles {
            self.heap.retain(|e| e.handle != handle);
            let release_program = self
                .tasks
                .get(&handle)
                .and_then(|t| t.release_program.clone());
            match release_program {
                Some(prog) => {
                    if let Some(t) = self.tasks.get_mut(&handle) {
                        t.frames = frames_for_root(&prog.program.root);
                        t.program = Some(prog);
                        t.phase = Phase::PairReleasing;
                        t.next_wake = None;
                        t.epoch = t.epoch.wrapping_add(1);
                    }
                    // 松开阶段立即同步执行一个时间片（无 Delay 的松开宏当场完成并释放账本；
                    // 含长 Sleep 的松开宏挂起到期后继续，完成前会话仍计 1 个活动会话）。
                    self.run_task_slice(handle, now, out);
                }
                None => {
                    let removed = self.tasks.remove(&handle);
                    if let Some(t) = removed {
                        let releases = t.ledger.release_actions_reverse();
                        let summary = Self::summary_for(&t, RunOutcome::CancelledByRelease, now);
                        self.release_batch_bypass_bucket(releases, out);
                        self.push_run_finished(out, summary);
                    }
                    self.push_dirty(out);
                }
            }
        }
        count
    }

    /// 鼠标物理键 -> G HUB 事件 arg 编号（1 左 / 2 右 / 3 中 / 4 X1 / 5 X2，与动作函数编号不同）。
    fn ghub_event_arg_for_button(button: PhysicalMouseButton) -> i64 {
        match button {
            PhysicalMouseButton::Left => 1,
            PhysicalMouseButton::Right => 2,
            PhysicalMouseButton::Middle => 3,
            PhysicalMouseButton::X1 => 4,
            PhysicalMouseButton::X2 => 5,
        }
    }

    /// 若命中的路由是沙箱运行时宏，则转发触发事件给宿主并返回 true（不生成静态 IR 任务）。
    fn forward_runtime_event_if_any(
        &mut self,
        event: &HookEvent,
        out: &mut Vec<EngineNotification>,
    ) -> bool {
        if self.runtime_events_paused {
            // 录制门控：录制/倒计时期间不向运行时会话派发任何事件（含 Release）。
            // 调用方（Release 路径）仍继续执行静态状态清理/holdRepeat 取消/成对释放。
            return false;
        }
        let Some(route) = self.lookup_route(event) else {
            return false;
        };
        let Some(macro_id) = route.runtime_macro_id.clone() else {
            return false;
        };
        let (name, arg) = match event.kind {
            HookEventKind::MouseDown => match event.mouse_button_from_code() {
                Some(b) => ("MOUSE_BUTTON_PRESSED", Self::ghub_event_arg_for_button(b)),
                None => return false,
            },
            HookEventKind::MouseUp => match event.mouse_button_from_code() {
                Some(b) => ("MOUSE_BUTTON_RELEASED", Self::ghub_event_arg_for_button(b)),
                None => return false,
            },
            HookEventKind::KeyDown => ("KEY_PRESSED", i64::from(event.code)),
            HookEventKind::KeyUp => ("KEY_RELEASED", i64::from(event.code)),
            HookEventKind::Wheel => return false,
        };
        if event.is_press() {
            self.today_trigger_count = self.today_trigger_count.saturating_add(1);
        }
        out.push(EngineNotification::RuntimeEvent {
            macro_id,
            event: name.to_string(),
            arg,
        });
        if event.is_press() {
            self.push_dirty(out);
        }
        true
    }

    /// 成对绑定的任务摘要/通知应归属的宏 ID：优先取实际产生静态 program 的那一侧，
    /// 避免「运行时 onPress + 静态 onRelease」混用场景误取运行时侧宏 ID。
    /// 纯静态时两侧 program 均存在，按 onPress 侧优先保持既有行为。
    fn static_side_macro_id(
        binding: &Binding,
        press_program: Option<&Arc<CompiledProgram>>,
        release_program: Option<&Arc<CompiledProgram>>,
    ) -> Option<String> {
        if press_program.is_some() {
            if let Some(id) = binding.on_press_macro_id.clone() {
                return Some(id);
            }
        }
        if release_program.is_some() {
            if let Some(id) = binding.on_release_macro_id.clone() {
                return Some(id);
            }
        }
        binding
            .on_press_macro_id
            .clone()
            .or_else(|| binding.on_release_macro_id.clone())
    }

    /// 混用绑定的静态侧处理：`PressReleasePair` 绑定一侧是运行时宏、另一侧仍有静态 program 时，
    /// 为静态侧建立成对任务（按下静态宏立即运行；松开静态宏在物理松开时运行），避免静态宏被静默吞掉。
    fn spawn_static_pair_side_if_any(
        &mut self,
        event: &HookEvent,
        out: &mut Vec<EngineNotification>,
    ) {
        let Some(route) = self.lookup_route(event) else {
            return;
        };
        if route.binding.mode != PlaybackMode::PressReleasePair || route.runtime_macro_id.is_none()
        {
            return;
        }
        let press_program = route.on_press_program.clone();
        let release_program = route.on_release_program.clone();
        if press_program.is_none() && release_program.is_none() {
            return;
        }
        let equiv = route.binding.trigger.equivalence_key();
        let old: HashSet<u64> = self
            .tasks
            .values()
            .filter(|t| {
                t.mode == PlaybackMode::PressReleasePair
                    && t.layer_id == route.layer_id
                    && t.trigger.as_ref().and_then(TriggerSpec::equivalence_key) == equiv
            })
            .map(|t| t.handle)
            .collect();
        if !old.is_empty() {
            self.cancel_matching_tasks(
                |t| old.contains(&t.handle),
                RunOutcome::CancelledByRelease,
                Vec::new(),
                out,
            );
        }
        if !self.concurrency_available(out) {
            self.push_dirty(out);
            return;
        }
        let now = self.clock.now_micros();
        self.today_trigger_count = self.today_trigger_count.saturating_add(1);
        let phase = Phase::PairPressed {
            press_running: press_program.is_some(),
        };
        let task_id = route.binding.id.clone();
        let macro_id = Self::static_side_macro_id(
            &route.binding,
            press_program.as_ref(),
            release_program.as_ref(),
        );
        self.spawn_binding_task(
            &route,
            task_id,
            macro_id,
            PlaybackMode::PressReleasePair,
            press_program,
            release_program,
            phase,
            now,
        );
        self.push_dirty(out);
    }

    fn spawn_runtime_session(
        &mut self,
        session_id: String,
        macro_id: String,
        macro_name: String,
        out: &mut Vec<EngineNotification>,
    ) {
        if self
            .tasks
            .values()
            .any(|t| t.phase == Phase::Runtime && t.task_id == session_id)
        {
            return;
        }
        if !self.concurrency_available(out) {
            // 并发已满：在宿主启动脚本线程前就拒绝会话并明确通知宿主结束它，
            // 绝不允许脚本继续运行后把动作静默丢弃。
            let message = format!(
                "并发宏任务/会话数已达上限，拒绝启动沙箱运行时会话（宏「{macro_name}」）：不会运行脚本或静默丢弃动作"
            );
            Self::push_log(
                out,
                LogLevel::Warning,
                Some("LUA_RUNTIME_CONCURRENCY_FULL"),
                message.clone(),
            );
            out.push(EngineNotification::RuntimeSessionRejected {
                session_id,
                message,
            });
            return;
        }
        let now = self.clock.now_micros();
        let handle = self.allocate_handle();
        let task = Task {
            handle,
            task_id: session_id,
            macro_id: Some(macro_id),
            macro_name,
            profile_id: self.routing.profile_id.clone(),
            profile_name: self.routing.profile_name.clone(),
            trigger: None,
            layer_id: None,
            mode: PlaybackMode::OnPress,
            is_live_test: false,
            generation: self.profile_generation,
            started_at_micros: now,
            round_start_micros: now,
            round_count: 0,
            step_count: 0,
            program: None,
            release_program: None,
            frames: Vec::new(),
            ledger: Ledger::default(),
            phase: Phase::Runtime,
            repeat_interval_ms: 10,
            interval_includes_body_delay: true,
            next_wake: None,
            epoch: 0,
        };
        self.tasks.insert(handle, task);
        self.push_dirty(out);
    }

    fn apply_runtime_actions(
        &mut self,
        session_id: &str,
        actions: Vec<InputAction>,
        out: &mut Vec<EngineNotification>,
    ) {
        let Some(handle) = self
            .tasks
            .iter()
            .find(|(_, t)| t.phase == Phase::Runtime && t.task_id == session_id)
            .map(|(h, _)| *h)
        else {
            // 会话已被取消/切换方案/急停/拒绝启动：迟到动作不静默丢弃，节流记录 Warning 供排查。
            if !actions.is_empty() {
                let now = self.clock.now_micros();
                let should_warn = self
                    .last_runtime_missing_warn_micros
                    .map(|last| now.saturating_sub(last) >= 500_000)
                    .unwrap_or(true);
                if should_warn {
                    self.last_runtime_missing_warn_micros = Some(now);
                    Self::push_log(
                        out,
                        LogLevel::Warning,
                        Some("LUA_RUNTIME_SESSION_MISSING"),
                        format!(
                            "运行时会话 `{session_id}` 已结束或未启动，丢弃 {} 个迟到动作（宿主账本已兜底释放）",
                            actions.len()
                        ),
                    );
                }
            }
            return;
        };
        if actions.is_empty() {
            return;
        }
        let now = self.clock.now_micros();
        self.refill_tokens(now);
        let cost: f64 = actions
            .iter()
            .map(|a| f64::from(a.rate_limit_tokens()))
            .sum();
        if self.tokens < cost {
            self.trip_rate_limit(out);
            return;
        }
        let mut work_ledger = match self.tasks.get(&handle) {
            Some(t) => t.ledger.clone(),
            None => return,
        };
        for action in &actions {
            match action {
                InputAction::KeyDown { key } => {
                    work_ledger.press_key(key);
                }
                InputAction::KeyUp { key } => {
                    work_ledger.release_key(key);
                }
                InputAction::MouseDown { button } => {
                    work_ledger.press_mouse(*button);
                }
                InputAction::MouseUp { button } => {
                    work_ledger.release_mouse(*button);
                }
                _ => {}
            }
        }
        if let Err(err) = self.sink.send_batch(&actions, self.send_meta()) {
            self.on_task_batch_failed(handle, &actions, err, out);
            return;
        }
        self.tokens = (self.tokens - cost).max(0.0);
        if let Some(task) = self.tasks.get_mut(&handle) {
            task.ledger = work_ledger;
            task.step_count = task.step_count.saturating_add(actions.len() as u64);
        }
    }

    fn handle_trigger_press(
        &mut self,
        event: &HookEvent,
        trigger_key: PhysicalTriggerKey,
        out: &mut Vec<EngineNotification>,
    ) {
        if self.runtime_events_paused {
            // 录制/倒计时期间暂停所有宏触发（含录制开始瞬间已入队但尚未处理的 Down 沿）：
            // 钩子层已在录制门控下拦截 Down；此处兜底防止 forward 返回 false 后误走静态任务生成。
            return;
        }
        // 沙箱运行时宏：仅转发事件给宿主，绝不生成静态 IR 任务（也不当作空宏重复执行）。
        if self.forward_runtime_event_if_any(event, out) {
            // 混用绑定（同一成对绑定一侧运行时、另一侧静态）：运行时侧已转发事件，仍需为静态侧建立成对任务。
            self.spawn_static_pair_side_if_any(event, out);
            return;
        }
        let Some(route) = self.lookup_route(event) else {
            return;
        };
        let equiv = route.binding.trigger.equivalence_key();
        let now = self.clock.now_micros();

        match route.binding.mode {
            PlaybackMode::OnPress => {
                let existing: Vec<u64> = self
                    .tasks
                    .values()
                    .filter(|t| {
                        !t.is_live_test
                            && t.mode == PlaybackMode::OnPress
                            && t.layer_id == route.layer_id
                            && t.trigger.as_ref().and_then(TriggerSpec::equivalence_key) == equiv
                    })
                    .map(|t| t.handle)
                    .collect();
                if !existing.is_empty() {
                    match route.binding.retrigger_policy {
                        RetriggerPolicy::IgnoreIfRunning => return,
                        RetriggerPolicy::Restart => {
                            let set: HashSet<u64> = existing.into_iter().collect();
                            self.cancel_matching_tasks(
                                |t| set.contains(&t.handle),
                                RunOutcome::StoppedByUser,
                                Vec::new(),
                                out,
                            );
                        }
                    }
                }
                if !self.concurrency_available(out) {
                    return;
                }
                self.today_trigger_count = self.today_trigger_count.saturating_add(1);
                let task_id = route.binding.id.clone();
                self.spawn_binding_task(
                    &route,
                    task_id,
                    route.binding.macro_id.clone(),
                    PlaybackMode::OnPress,
                    route.program.clone(),
                    None,
                    Phase::Once,
                    now,
                );
                self.push_dirty(out);
            }
            PlaybackMode::HoldRepeat => {
                let already = self.tasks.values().any(|t| {
                    t.mode == PlaybackMode::HoldRepeat
                        && t.layer_id == route.layer_id
                        && t.trigger.as_ref().and_then(TriggerSpec::equivalence_key) == equiv
                });
                if already {
                    return;
                }
                if !self.concurrency_available(out) {
                    return;
                }
                self.today_trigger_count = self.today_trigger_count.saturating_add(1);
                let task_id = route.binding.id.clone();
                self.spawn_binding_task(
                    &route,
                    task_id,
                    route.binding.macro_id.clone(),
                    PlaybackMode::HoldRepeat,
                    route.program.clone(),
                    None,
                    Phase::Repeating,
                    now,
                );
                self.push_dirty(out);
            }
            PlaybackMode::Toggle => {
                let existing: Vec<u64> = self
                    .tasks
                    .values()
                    .filter(|t| {
                        t.mode == PlaybackMode::Toggle
                            && t.layer_id == route.layer_id
                            && t.trigger.as_ref().and_then(TriggerSpec::equivalence_key) == equiv
                    })
                    .map(|t| t.handle)
                    .collect();
                if !existing.is_empty() {
                    let set: HashSet<u64> = existing.into_iter().collect();
                    let n = self.cancel_matching_tasks(
                        |t| set.contains(&t.handle),
                        RunOutcome::StoppedByUser,
                        Vec::new(),
                        out,
                    );
                    if n > 0 {
                        self.push_dirty(out);
                    }
                    self.today_trigger_count = self.today_trigger_count.saturating_add(1);
                    return;
                }
                if !self.concurrency_available(out) {
                    return;
                }
                self.today_trigger_count = self.today_trigger_count.saturating_add(1);
                let task_id = route.binding.id.clone();
                self.spawn_binding_task(
                    &route,
                    task_id,
                    route.binding.macro_id.clone(),
                    PlaybackMode::Toggle,
                    route.program.clone(),
                    None,
                    Phase::Repeating,
                    now,
                );
                self.push_dirty(out);
            }
            PlaybackMode::PressReleasePair => {
                let old: HashSet<u64> = self
                    .tasks
                    .values()
                    .filter(|t| {
                        t.mode == PlaybackMode::PressReleasePair
                            && t.layer_id == route.layer_id
                            && t.trigger.as_ref().and_then(TriggerSpec::equivalence_key) == equiv
                    })
                    .map(|t| t.handle)
                    .collect();
                if !old.is_empty() {
                    self.cancel_matching_tasks(
                        |t| old.contains(&t.handle),
                        RunOutcome::CancelledByRelease,
                        Vec::new(),
                        out,
                    );
                }
                if !self.concurrency_available(out) {
                    self.push_dirty(out);
                    return;
                }
                self.today_trigger_count = self.today_trigger_count.saturating_add(1);
                let press_program = route.on_press_program.clone();
                let phase = Phase::PairPressed {
                    press_running: press_program.is_some(),
                };
                let task_id = route.binding.id.clone();
                let macro_id = Self::static_side_macro_id(
                    &route.binding,
                    press_program.as_ref(),
                    route.on_release_program.as_ref(),
                );
                self.spawn_binding_task(
                    &route,
                    task_id,
                    macro_id,
                    PlaybackMode::PressReleasePair,
                    press_program,
                    route.on_release_program.clone(),
                    phase,
                    now,
                );
                self.push_dirty(out);
            }
        }
        let _ = trigger_key;
    }

    fn apply_profile_switch(
        &mut self,
        routing: Arc<RuntimeRoutingTable>,
        source: ProfileSwitchSource,
        out: &mut Vec<EngineNotification>,
    ) {
        // PRD 12.3 原子切换严格顺序：世代+1 → 取消旧世代任务 → 逆序批量释放 → 屏障 → 换路由 → 通知。
        self.profile_generation = self.profile_generation.wrapping_add(1);
        self.active_layer = None;
        self.cancel_all_tasks(RunOutcome::CancelledByProfileSwitch, out);

        self.release_barrier = self.current_physical_barrier();

        let mut new_routing = (*routing).clone();
        new_routing.generation = self.profile_generation;
        new_routing.triggers_enabled = self.compute_triggers_enabled();
        self.routing = Arc::new(new_routing);

        out.push(EngineNotification::ProfileChanged {
            profile_id: self.routing.profile_id.clone(),
            name: self.routing.profile_name.clone(),
            generation: self.profile_generation,
            source,
        });
        self.push_dirty(out);
    }

    fn reload_routing(
        &mut self,
        routing: Arc<RuntimeRoutingTable>,
        out: &mut Vec<EngineNotification>,
    ) {
        let old_profile_id = self.routing.profile_id.clone();
        type ScopedKey = (Option<String>, core_types::config::TriggerEquivalenceKey);
        let mut old_bindings: HashMap<ScopedKey, Binding> = HashMap::new();
        for r in self.routing.mouse_routes.iter().flatten() {
            if let Some(k) = r.binding.trigger.equivalence_key() {
                old_bindings.insert((None, k), r.binding.clone());
            }
        }
        for r in self.routing.keyboard_routes.values() {
            if let Some(k) = r.binding.trigger.equivalence_key() {
                old_bindings
                    .entry((None, k))
                    .or_insert_with(|| r.binding.clone());
            }
        }
        for layer in &self.routing.layers {
            for r in layer.mouse_routes.iter().flatten() {
                if let Some(k) = r.binding.trigger.equivalence_key() {
                    old_bindings.insert((Some(layer.layer_id.clone()), k), r.binding.clone());
                }
            }
            for r in layer.keyboard_routes.values() {
                if let Some(k) = r.binding.trigger.equivalence_key() {
                    old_bindings
                        .entry((Some(layer.layer_id.clone()), k))
                        .or_insert_with(|| r.binding.clone());
                }
            }
        }
        let mut new_bindings: HashMap<ScopedKey, Binding> = HashMap::new();
        for r in routing.mouse_routes.iter().flatten() {
            if let Some(k) = r.binding.trigger.equivalence_key() {
                new_bindings
                    .entry((None, k))
                    .or_insert_with(|| r.binding.clone());
            }
        }
        for r in routing.keyboard_routes.values() {
            if let Some(k) = r.binding.trigger.equivalence_key() {
                new_bindings
                    .entry((None, k))
                    .or_insert_with(|| r.binding.clone());
            }
        }
        for layer in &routing.layers {
            for r in layer.mouse_routes.iter().flatten() {
                if let Some(k) = r.binding.trigger.equivalence_key() {
                    new_bindings
                        .entry((Some(layer.layer_id.clone()), k))
                        .or_insert_with(|| r.binding.clone());
                }
            }
            for r in layer.keyboard_routes.values() {
                if let Some(k) = r.binding.trigger.equivalence_key() {
                    new_bindings
                        .entry((Some(layer.layer_id.clone()), k))
                        .or_insert_with(|| r.binding.clone());
                }
            }
        }

        let profile_changed = old_profile_id != routing.profile_id;
        let to_cancel: HashSet<u64> = self
            .tasks
            .values()
            .filter(|t| {
                if t.is_live_test {
                    return false;
                }
                let Some(equiv) = t.trigger.as_ref().and_then(TriggerSpec::equivalence_key) else {
                    return false;
                };
                if profile_changed {
                    return true;
                }
                let key = (t.layer_id.clone(), equiv);
                let Some(new_b) = new_bindings.get(&key) else {
                    return true; // 解绑/层被删除：取消对应运行中任务并释放账本。
                };
                match old_bindings.get(&key) {
                    Some(old_b) => !binding_allows_task_continuation(old_b, new_b),
                    None => false,
                }
            })
            .map(|t| t.handle)
            .collect();

        if !to_cancel.is_empty() {
            self.cancel_matching_tasks(
                |t| to_cancel.contains(&t.handle),
                RunOutcome::StoppedByUser,
                Vec::new(),
                out,
            );
            let tasks = &self.tasks;
            self.heap.retain(|e| tasks.contains_key(&e.handle));
        }

        let mut new_routing = (*routing).clone();
        // 热替换不增加世代号。
        new_routing.generation = self.routing.generation;
        new_routing.triggers_enabled = self.compute_triggers_enabled();
        self.routing = Arc::new(new_routing);
        // 路由变更（层增删/改绑）后清空层状态，避免指向已失效层。
        self.active_layer = None;
        self.push_dirty(out);
    }

    fn set_master_enabled(&mut self, enabled: bool, out: &mut Vec<EngineNotification>) {
        let now = self.clock.now_micros();
        self.active_layer = None;
        if enabled {
            if self.run_state == EngineRunState::Faulted {
                Self::push_log(
                    out,
                    LogLevel::Warning,
                    Some(codes::INPUT_SEND_PARTIAL),
                    "用户手动清除后端故障保护状态并恢复总开关",
                );
            }
            self.emergency_stopped = false;
            self.master_enabled = true;
            self.run_state = EngineRunState::Running;
            self.status_message = None;
            self.backend_failure_times.clear();
            self.last_max_tasks_warn_micros = None;
            self.refill_tokens_reset(now);
            // 总开关从 false→true / 急停恢复：按当前物理按下快照建立 Release Barrier。
            self.release_barrier = self.current_physical_barrier();
        } else {
            self.cancel_all_tasks(RunOutcome::MasterDisabled, out);
            self.master_enabled = false;
            self.release_barrier.clear();
            self.run_state = if self.emergency_stopped {
                EngineRunState::EmergencyStopped
            } else {
                EngineRunState::Paused
            };
            self.status_message = None;
        }
        self.sync_routing_flags();
        self.push_dirty(out);
    }

    fn refill_tokens_reset(&mut self, now: u64) {
        let cap = f64::from(self.settings.max_input_events_per_second.max(1)) * 2.0;
        self.tokens = cap;
        self.last_refill_micros = now;
    }

    fn emergency_stop(&mut self, out: &mut Vec<EngineNotification>) {
        self.cancel_all_tasks(RunOutcome::EmergencyStopped, out);
        self.active_layer = None;
        self.release_barrier.clear();
        self.master_enabled = false;
        self.emergency_stopped = true;
        self.run_state = EngineRunState::EmergencyStopped;
        self.tokens = 0.0;
        self.last_refill_micros = self.clock.now_micros();
        self.backend_failure_times.clear();
        self.status_message = Some("已触发全局急停（Fail-Closed），需显式恢复总开关".to_string());
        self.sync_routing_flags();
        Self::push_log(
            out,
            LogLevel::Warning,
            Some(codes::ENGINE_EMERGENCY_STOPPED),
            "已执行全局急停：所有宏已取消并批量释放持有输入，总开关已关闭；必须手动恢复总开关",
        );
        self.push_dirty(out);
    }

    fn update_settings(&mut self, settings: AppSettings, out: &mut Vec<EngineNotification>) {
        let now = self.clock.now_micros();
        // 先按旧速率结算到当前时刻，再按新速率容量截断令牌，避免通过反复改设置刷满令牌。
        self.refill_tokens(now);
        let new_cap = f64::from(settings.max_input_events_per_second.max(1)) * 2.0;
        self.tokens = self.tokens.min(new_cap);
        self.last_refill_micros = now;
        self.settings = settings;
        Arc::make_mut(&mut self.routing).ignore_third_party_injected_triggers =
            self.settings.ignore_third_party_injected_triggers;
        // 设置变更后 service 会清空钩子吞键状态：引擎侧同步清空临时层状态，避免“钩子按基础路由、引擎仍走层路由”错位。
        self.active_layer = None;
        // 若新并发上限调小，不强杀正在运行的超额任务，只拒绝后续新触发直到活跃数低于上限。
        out.push(EngineNotification::StatusDirty);
    }

    fn run_macro_once(
        &mut self,
        macro_id: String,
        macro_name: String,
        program: Arc<CompiledProgram>,
        session_id: String,
        out: &mut Vec<EngineNotification>,
    ) {
        let now = self.clock.now_micros();
        // 显式真实测试（RunMacroOnce）不检查普通 master_enabled 暂停（PRD 10.5 / 7.4：仅禁止急停/熔断未恢复时执行，
        // 否则默认启动 masterEnabled=false 时用户永远无法使用真实测试按钮）；但仍严格检查急停、限流熔断与故障保护。
        if self.emergency_stopped || self.run_state == EngineRunState::EmergencyStopped {
            Self::push_log(
                out,
                LogLevel::Warning,
                Some(codes::ENGINE_EMERGENCY_STOPPED),
                "急停保护未恢复，拒绝执行真实宏测试",
            );
            out.push(EngineNotification::StatusDirty);
            return;
        }
        if self.run_state == EngineRunState::RateLimited {
            Self::push_log(
                out,
                LogLevel::Warning,
                Some(codes::ENGINE_RATE_LIMIT_TRIPPED),
                "限流熔断未恢复，拒绝执行真实宏测试",
            );
            out.push(EngineNotification::StatusDirty);
            return;
        }
        if self.run_state == EngineRunState::Faulted {
            Self::push_log(
                out,
                LogLevel::Error,
                Some(codes::INPUT_SEND_PARTIAL),
                "后端故障保护状态未恢复，拒绝执行真实宏测试",
            );
            out.push(EngineNotification::StatusDirty);
            return;
        }
        if !self.concurrency_available(out) {
            out.push(EngineNotification::StatusDirty);
            return;
        }
        let handle = self.allocate_handle();
        let frames = frames_for_root(&program.program.root);
        let task = Task {
            handle,
            task_id: session_id,
            macro_id: Some(macro_id),
            macro_name,
            profile_id: self.routing.profile_id.clone(),
            profile_name: self.routing.profile_name.clone(),
            trigger: None,
            layer_id: None,
            mode: PlaybackMode::OnPress,
            is_live_test: true,
            generation: self.profile_generation,
            started_at_micros: now,
            round_start_micros: now,
            round_count: 0,
            step_count: 0,
            program: Some(program),
            release_program: None,
            frames,
            ledger: Ledger::default(),
            phase: Phase::Once,
            repeat_interval_ms: 10,
            interval_includes_body_delay: true,
            next_wake: None,
            epoch: 0,
        };
        self.tasks.insert(handle, task);
        self.schedule_task(handle, now);
        self.push_dirty(out);
    }
}

fn task_should_schedule_initial(phase: &Phase, frames: &[Frame]) -> bool {
    match phase {
        Phase::PairPressed { press_running } => *press_running && !frames.is_empty(),
        Phase::Runtime => false,
        _ => true,
    }
}

fn binding_allows_task_continuation(old_b: &Binding, new_b: &Binding) -> bool {
    // 绑定本身的宏引用/模式/循环参数未变时，即使宏 IR 内容更新（Arc 更换），旧任务仍继续跑启动时的旧 Arc 快照；
    // 若解绑或修改了绑定引用的宏 ID / 模式 / 循环间隔等配置，则取消旧任务并释放账本。
    old_b.mode == new_b.mode
        && old_b.macro_id == new_b.macro_id
        && old_b.on_press_macro_id == new_b.on_press_macro_id
        && old_b.on_release_macro_id == new_b.on_release_macro_id
        && old_b.retrigger_policy == new_b.retrigger_policy
        && old_b.repeat_interval_ms == new_b.repeat_interval_ms
        && old_b.interval_includes_body_delay == new_b.interval_includes_body_delay
}

impl MacroEngine for EngineCore {
    fn handle_hook_event(&mut self, event: &HookEvent, out: &mut Vec<EngineNotification>) {
        // a) 自有注入只计数并立即返回：不更新物理按下集、不清屏障、不触发宏。
        if event.is_self_injected() {
            self.self_injected_filtered_count = self.self_injected_filtered_count.saturating_add(1);
            return;
        }

        match event.kind {
            HookEventKind::KeyDown => {
                let vk = event.code;
                if vk == 0 {
                    return;
                }
                let already_down = !self.physically_pressed_keys.insert(vk);
                if already_down {
                    // 键盘系统自动重复不触发新宏。
                    return;
                }
                if self
                    .release_barrier
                    .contains(&PhysicalTriggerKey::Key { vk })
                {
                    // 屏障中的键保持拦截直到物理 Release。
                    return;
                }
                if event.is_injected()
                    && (self.settings.ignore_third_party_injected_triggers
                        || self.routing.ignore_third_party_injected_triggers)
                {
                    return;
                }
                if !self.master_enabled
                    || self.emergency_stopped
                    || self.run_state != EngineRunState::Running
                {
                    return;
                }
                self.handle_trigger_press(event, PhysicalTriggerKey::Key { vk }, out);
            }
            HookEventKind::KeyUp => {
                let vk = event.code;
                self.physically_pressed_keys.remove(&vk);
                let ptk = PhysicalTriggerKey::Key { vk };
                // PRD 12.4：物理 Release 在总开关关闭/急停状态下也必须清理物理快照与屏障。
                self.release_barrier.remove(&ptk);
                if event.is_injected()
                    && (self.settings.ignore_third_party_injected_triggers
                        || self.routing.ignore_third_party_injected_triggers)
                {
                    // 第三方注入过滤对称性：忽略第三方注入触发时，其假松开不得打断物理按住的 holdRepeat/成对宏。
                    return;
                }
                self.forward_runtime_event_if_any(event, out);
                self.handle_hold_release_for_trigger(&ptk, out);
                self.start_pair_release_for_trigger(&ptk, out);
            }
            HookEventKind::MouseDown => {
                let Some(button) = event.mouse_button_from_code() else {
                    return;
                };
                let already_down = !self.physically_pressed_mouse.insert(button);
                if already_down {
                    // 已处于物理按住状态的重复 ButtonDown 不是新的按下沿，防止异常重报打断 toggle 会话。
                    return;
                }
                let ptk = PhysicalTriggerKey::Mouse { button };
                if self.release_barrier.contains(&ptk) {
                    // 屏障只由物理 Release 清除，未松开前的任何重复 Down 不触发（PRD 12.4）。
                    return;
                }
                if event.is_injected()
                    && (self.settings.ignore_third_party_injected_triggers
                        || self.routing.ignore_third_party_injected_triggers)
                {
                    return;
                }
                if !self.master_enabled
                    || self.emergency_stopped
                    || self.run_state != EngineRunState::Running
                {
                    return;
                }
                // 阶段 4：层触发鼠标键（Middle/X1/X2）仅激活/忽略临时层，不触发任何宏。
                if self.routing.is_layer_hold_button(button) {
                    if self.active_layer.is_none() {
                        if let Some(layer) = self.routing.layer_for_hold_button(button) {
                            let layer_id = layer.layer_id.clone();
                            let layer_name = layer.layer_name.clone();
                            self.active_layer = Some(ActiveLayerState {
                                layer_id,
                                layer_name,
                                hold_button: button,
                                generation: self.profile_generation,
                            });
                            self.push_dirty(out);
                        }
                    }
                    return;
                }
                self.handle_trigger_press(event, ptk, out);
            }
            HookEventKind::MouseUp => {
                let Some(button) = event.mouse_button_from_code() else {
                    return;
                };
                self.physically_pressed_mouse.remove(&button);
                let ptk = PhysicalTriggerKey::Mouse { button };
                self.release_barrier.remove(&ptk);
                if event.is_injected()
                    && (self.settings.ignore_third_party_injected_triggers
                        || self.routing.ignore_third_party_injected_triggers)
                {
                    // 第三方注入过滤对称性：忽略第三方注入触发时，其假松开不得打断物理按住的 holdRepeat/成对宏。
                    return;
                }
                // 阶段 4：松开层触发键 → 清空层状态、取消该层发起的 holdRepeat/toggle 并释放账本，
                // 随后建立释放屏障直到其它仍按住的键松开，防止切回基础层后残留按键触发。
                if self
                    .active_layer
                    .as_ref()
                    .map(|al| al.hold_button == button)
                    .unwrap_or(false)
                {
                    let layer_id = self
                        .active_layer
                        .take()
                        .map(|al| al.layer_id)
                        .unwrap_or_default();
                    let _ = self.cancel_matching_tasks(
                        |t| {
                            t.layer_id.as_deref() == Some(layer_id.as_str())
                                && matches!(t.mode, PlaybackMode::HoldRepeat | PlaybackMode::Toggle)
                        },
                        RunOutcome::CancelledByRelease,
                        Vec::new(),
                        out,
                    );
                    let live: HashSet<u64> = self.tasks.keys().copied().collect();
                    self.heap.retain(|e| live.contains(&e.handle));
                    self.release_barrier.extend(self.current_physical_barrier());
                    self.push_dirty(out);
                    return;
                }
                self.forward_runtime_event_if_any(event, out);
                self.handle_hold_release_for_trigger(&ptk, out);
                self.start_pair_release_for_trigger(&ptk, out);
            }
            HookEventKind::Wheel => {}
        }
    }

    fn handle_control(&mut self, cmd: EngineControlCommand, out: &mut Vec<EngineNotification>) {
        match cmd {
            EngineControlCommand::ApplyProfileSwitch { routing, source } => {
                self.apply_profile_switch(routing, source, out);
            }
            EngineControlCommand::ReloadRouting { routing } => {
                self.reload_routing(routing, out);
            }
            EngineControlCommand::SetMasterEnabled { enabled } => {
                self.set_master_enabled(enabled, out);
            }
            EngineControlCommand::EmergencyStop => {
                self.emergency_stop(out);
            }
            EngineControlCommand::StopTask { task_id } => {
                let n = self.cancel_matching_tasks(
                    |t| t.task_id == task_id,
                    RunOutcome::StoppedByUser,
                    Vec::new(),
                    out,
                );
                if n > 0 {
                    self.push_dirty(out);
                }
                out.push(EngineNotification::TasksDirty);
            }
            EngineControlCommand::UpdateSettings { settings } => {
                self.update_settings(settings, out);
            }
            EngineControlCommand::RunMacroOnce {
                macro_id,
                macro_name,
                program,
                session_id,
            } => {
                self.run_macro_once(macro_id, macro_name, program, session_id, out);
            }
            EngineControlCommand::StartRuntimeSession {
                session_id,
                macro_id,
                macro_name,
            } => {
                self.spawn_runtime_session(session_id, macro_id, macro_name, out);
            }
            EngineControlCommand::RuntimeSessionActions {
                session_id,
                actions,
            } => {
                self.apply_runtime_actions(&session_id, actions, out);
            }
            EngineControlCommand::EndRuntimeSession {
                session_id,
                outcome,
            } => {
                let n = self.cancel_matching_tasks(
                    |t| t.phase == Phase::Runtime && t.task_id == session_id,
                    outcome,
                    Vec::new(),
                    out,
                );
                if n > 0 {
                    self.push_dirty(out);
                }
            }
        }
    }

    fn tick(&mut self, out: &mut Vec<EngineNotification>) {
        let now = self.clock.now_micros();
        let mut processed_this_tick: HashSet<u64> = HashSet::new();
        let mut deferred: Vec<u64> = Vec::new();
        let mut pops = 0usize;

        loop {
            pops += 1;
            if pops > MAX_TICK_HEAP_POPS {
                break;
            }
            let Some(entry) = self.heap.peek().copied() else {
                break;
            };
            if entry.deadline_micros > now {
                break;
            }
            self.heap.pop();
            if !self.is_entry_live(&entry) {
                // 惰性删除：已取消/世代过期/epoch 不匹配的堆项直接丢弃。
                continue;
            }
            if processed_this_tick.contains(&entry.handle) {
                // 本 tick 已让出过的任务延后到下一次 tick，防止 delay_ms(0) 或 0 间隔空转。
                deferred.push(entry.handle);
                continue;
            }
            if let Some(task) = self.tasks.get_mut(&entry.handle) {
                task.next_wake = None;
            }
            processed_this_tick.insert(entry.handle);
            self.run_task_slice(entry.handle, now, out);
        }

        for handle in deferred {
            if self.tasks.contains_key(&handle) {
                self.schedule_task(handle, now);
            }
        }
    }

    fn next_deadline_micros(&self) -> Option<u64> {
        self.heap
            .iter()
            .filter(|e| self.is_entry_live(e))
            .map(|e| e.deadline_micros)
            .min()
    }

    fn runtime_stats(&self) -> EngineRuntimeStats {
        EngineRuntimeStats {
            master_enabled: self.master_enabled,
            emergency_stopped: self.emergency_stopped,
            run_state: self.run_state,
            status_message: self.status_message.clone(),
            active_profile_id: self.routing.profile_id.clone(),
            active_profile_name: self.routing.profile_name.clone(),
            profile_generation: self.profile_generation,
            active_task_count: self.tasks.len() as u32,
            max_concurrent_tasks: self.settings.max_concurrent_tasks,
            today_trigger_count: self.today_trigger_count,
            rate_limited_count: self.rate_limited_count,
            self_injected_filtered_count: self.self_injected_filtered_count,
            active_layer_id: self.active_layer.as_ref().map(|l| l.layer_id.clone()),
            active_layer_name: self.active_layer.as_ref().map(|l| l.layer_name.clone()),
        }
    }

    fn running_tasks(&self) -> Vec<core_types::RunningTaskDto> {
        let now = self.clock.now_micros();
        self.tasks
            .values()
            .map(|t| core_types::RunningTaskDto {
                task_id: t.task_id.clone(),
                macro_id: t.macro_id.clone(),
                macro_name: t.macro_name.clone(),
                profile_id: t.profile_id.clone(),
                profile_name: t.profile_name.clone(),
                trigger: t.trigger.clone(),
                layer_id: t.layer_id.clone(),
                mode: t.mode,
                elapsed_ms: now.saturating_sub(t.started_at_micros) / 1_000,
                round_count: t.round_count,
                step_count: t.step_count,
                state: TaskRunState::Running,
                is_live_test: t.is_live_test,
            })
            .collect()
    }

    fn held_inputs(&self) -> EngineHeldInputs {
        let mut keys: Vec<KeyRef> = Vec::new();
        let mut mouse_buttons: Vec<MacroMouseButton> = Vec::new();
        for task in self.tasks.values() {
            for entry in &task.ledger.entries {
                match entry {
                    LedgerEntry::Key(k) => {
                        if !keys.iter().any(|existing| key_ledger_eq(existing, k)) {
                            keys.push(k.clone());
                        }
                    }
                    LedgerEntry::Mouse(b) => {
                        if !mouse_buttons.contains(b) {
                            mouse_buttons.push(*b);
                        }
                    }
                }
            }
        }
        EngineHeldInputs {
            keys,
            mouse_buttons,
        }
    }

    fn release_barrier(&self) -> Vec<PhysicalTriggerKey> {
        let mut items: Vec<PhysicalTriggerKey> = self.release_barrier.iter().cloned().collect();
        items.sort_by_key(|k| match k {
            PhysicalTriggerKey::Key { vk } => (0u8, *vk),
            PhysicalTriggerKey::Mouse { button } => (1u8, button.index() as u16),
        });
        items
    }
}
