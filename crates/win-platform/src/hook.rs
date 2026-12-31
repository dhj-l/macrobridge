//! 专用低级钩子线程（`WH_MOUSE_LL` + `WH_KEYBOARD_LL`）、事件构造与双通道投递（PRD 6.3 / 10.4 / 11.1）。
//!
//! 回调纪律（PRD 6.3）：
//! - 回调函数全部为同一线程串行执行，状态放在钩子线程 `thread_local!` 中，绝不获取跨线程 `Mutex`；
//! - 只读 `ArcSwap` 路由快照、比对 `dwExtraInfo` 魔数、更新纯状态机、向有界队列 `try_send`（非阻塞），
//!   绝不调用 `SendInput`、不分配字符串、不写日志、不执行宏；
//! - 吞键只改变返回给系统的 `LRESULT(1)`，**被吞的 Down/Up 事件始终投递给引擎队列**（Release 走独立保留队列），
//!   保证引擎仍能收到松开事件停止 `holdRepeat` / 成对宏；
//! - 方案页按键识别模式只在「前台门控允许」时消费右键/中键/X1/X2：被消费的 Down 只进自检/高亮通道，
//!   被消费的物理 Up 仍必须投递引擎 `release_tx`（绝不投 `normal_tx` 触发新宏），用于清理物理按下集与取消 holdRepeat；
//!   前台门控为 false 时完全不进入识别路径，全部按键交回正常路由与投递。

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use arc_swap::ArcSwap;
use core_types::error_codes as codes;
use core_types::{
    ApiError, Clock, HookEvent, HookEventKind, PhysicalMouseButton, RuntimeRoutingTable,
    HOOK_FLAG_INJECTED, HOOK_FLAG_SELF_INJECTED,
};
use crossbeam_channel::Sender;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    HC_ACTION, LLKHF_EXTENDED, LLKHF_INJECTED, LLMHF_INJECTED, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

use crate::clock::QpcClock;
use crate::suppression::SuppressionState;
use crate::win32;
use crate::EXTRA_INFO_MAGIC;

/// 唤醒钩子消息泵并立即执行“清空吞键状态并放行后续物理 Release”的自定义线程消息。
pub const WM_APP_HOOK_CLEAR_SUPPRESSION: u32 = WM_APP + 11;

const HOOK_STOP_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
const HOOK_START_TIMEOUT: Duration = Duration::from_secs(5);
const HOOK_IDLE_HEARTBEAT_INTERVAL_MS: u32 = 1_000;

/// 共享给钩子热路径的「主窗口前台门控」标志：由服务层前台观察线程与壳层窗口事件更新，
/// 钩子回调只做一次原子 load，绝不调用任何可能阻塞或跨线程的 Tauri API。
#[derive(Clone, Debug, Default)]
pub struct IdentForegroundGate {
    allowed: Arc<AtomicBool>,
}

impl IdentForegroundGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_allowed(&self, allowed: bool) {
        self.allowed.store(allowed, Ordering::Release);
    }

    pub fn is_allowed(&self) -> bool {
        self.allowed.load(Ordering::Acquire)
    }
}

/// 钩子线程向宿主投递事件的发送端集合（可 Clone，供 `HookHandle` 与外部共用）。
#[derive(Debug, Clone)]
pub struct HookSenderSet {
    pub normal_tx: Sender<HookEvent>,
    pub release_tx: Sender<HookEvent>,
    pub self_test_tx: Sender<HookEvent>,
    /// 阶段 3 新增：按键录制器专用有界事件副本通道（容量 4096，仅在录制激活时投递；
    /// 满时由 `record_overflow` 计数丢弃，绝不阻塞钩子回调）。
    pub record_tx: Option<Sender<HookEvent>>,
    /// 录制通道满导致的丢弃事件计数（宿主据此写入录制 Warning）。
    pub record_overflow: Arc<AtomicU64>,
}

impl HookSenderSet {
    pub fn new(
        normal_tx: Sender<HookEvent>,
        release_tx: Sender<HookEvent>,
        self_test_tx: Sender<HookEvent>,
    ) -> Self {
        Self {
            normal_tx,
            release_tx,
            self_test_tx,
            record_tx: None,
            record_overflow: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn with_recorder(mut self, record_tx: Sender<HookEvent>) -> Self {
        self.record_tx = Some(record_tx);
        self
    }

    /// 当前累计的录制通道溢出丢弃计数。
    pub fn record_overflow_count(&self) -> u64 {
        self.record_overflow.load(Ordering::Relaxed)
    }
}

/// 纯分类后的鼠标钩子消息输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseHookInput {
    Button {
        button: PhysicalMouseButton,
        is_down: bool,
    },
    Wheel {
        delta: i32,
    },
    /// 鼠标移动及其他消息：完全不投递引擎队列（防洪峰），也不自检、不吞键。
    Ignore,
}

/// 纯函数：把 `WH_MOUSE_LL` 的 `wParam` 消息码与 `mouseData` 解析为分类输入。
pub fn classify_mouse_message(message: u32, mouse_data: u32) -> MouseHookInput {
    match message {
        WM_LBUTTONDOWN => MouseHookInput::Button {
            button: PhysicalMouseButton::Left,
            is_down: true,
        },
        WM_LBUTTONUP => MouseHookInput::Button {
            button: PhysicalMouseButton::Left,
            is_down: false,
        },
        WM_RBUTTONDOWN => MouseHookInput::Button {
            button: PhysicalMouseButton::Right,
            is_down: true,
        },
        WM_RBUTTONUP => MouseHookInput::Button {
            button: PhysicalMouseButton::Right,
            is_down: false,
        },
        WM_MBUTTONDOWN => MouseHookInput::Button {
            button: PhysicalMouseButton::Middle,
            is_down: true,
        },
        WM_MBUTTONUP => MouseHookInput::Button {
            button: PhysicalMouseButton::Middle,
            is_down: false,
        },
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            let hi = ((mouse_data >> 16) & 0xFFFF) as u16;
            let button = if hi == XBUTTON1 {
                Some(PhysicalMouseButton::X1)
            } else if hi == XBUTTON2 {
                Some(PhysicalMouseButton::X2)
            } else {
                None
            };
            match button {
                Some(b) => MouseHookInput::Button {
                    button: b,
                    is_down: message == WM_XBUTTONDOWN,
                },
                None => MouseHookInput::Ignore,
            }
        }
        WM_MOUSEWHEEL => {
            let raw_high = ((mouse_data >> 16) & 0xFFFF) as u16;
            let delta = i32::from(raw_high as i16);
            MouseHookInput::Wheel { delta }
        }
        _ => MouseHookInput::Ignore,
    }
}

/// 纯函数：键盘消息是否为按下（含 Alt 按下时的 `WM_SYSKEYDOWN` / `WM_SYSKEYUP`）或松开。
pub fn keyboard_message_is_down(message: u32) -> Option<bool> {
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
        WM_KEYUP | WM_SYSKEYUP => Some(false),
        _ => None,
    }
}

fn hook_flags(injected: bool, self_injected: bool) -> u8 {
    let mut f = 0_u8;
    if injected || self_injected {
        f |= HOOK_FLAG_INJECTED;
    }
    if self_injected {
        f |= HOOK_FLAG_SELF_INJECTED;
    }
    f
}

/// 单次事件评估结果：`should_swallow` 只决定给系统返回 1 还是调用 `CallNextHookEx`；`event` 独立投递引擎。
/// `ident_consumed` 为真表示本次物理按键事件被方案页「按键识别模式」消费：Down 只投自检/高亮通道、
/// 不投引擎；物理 Up 额外投递引擎 `release_tx`（仅清理状态/取消 holdRepeat，绝不触发新宏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookEvaluation {
    pub event: Option<HookEvent>,
    pub should_swallow: bool,
    pub ident_consumed: bool,
}

/// 纯函数：评估一次鼠标钩子输入（自有注入过滤、按键识别模式、吞键配对状态机、滚轮构造、忽略鼠标移动）。
///
/// 识别模式必须同时满足 `ident_enabled && ident_foreground_allowed`（主窗口可见、未最小化且前台聚焦）才生效；
/// 前台门控为 false 时清掉残留识别掩码并按正常路由处理，绝不吞右键/中键/X1/X2。
#[allow(clippy::too_many_arguments)]
pub fn evaluate_mouse_event(
    state: &mut SuppressionState,
    routing: &RuntimeRoutingTable,
    message: u32,
    mouse_data: u32,
    extra_info: usize,
    is_injected_flag: bool,
    timestamp_micros: u64,
    ident_enabled: bool,
    ident_foreground_allowed: bool,
) -> HookEvaluation {
    evaluate_mouse_event_ex(
        state,
        routing,
        message,
        mouse_data,
        extra_info,
        is_injected_flag,
        timestamp_micros,
        ident_enabled,
        ident_foreground_allowed,
        false,
    )
}

/// 与 `evaluate_mouse_event` 相同，额外带 `recording_active` 录制门控：
/// 录制进行中不吞原键、不进入识别模式、不更新吞键/层状态（系统与目标应用照常收到按键）。
#[allow(clippy::too_many_arguments)]
pub fn evaluate_mouse_event_ex(
    state: &mut SuppressionState,
    routing: &RuntimeRoutingTable,
    message: u32,
    mouse_data: u32,
    extra_info: usize,
    is_injected_flag: bool,
    timestamp_micros: u64,
    ident_enabled: bool,
    ident_foreground_allowed: bool,
    recording_active: bool,
) -> HookEvaluation {
    match classify_mouse_message(message, mouse_data) {
        MouseHookInput::Ignore => HookEvaluation {
            event: None,
            should_swallow: false,
            ident_consumed: false,
        },
        MouseHookInput::Button { button, is_down } => {
            let is_self = (extra_info as u64) == EXTRA_INFO_MAGIC;
            if is_self {
                // 自有注入绝不进入吞键/识别状态机（不置掩码、不改状态），直接放行并投递引擎统计。
                return HookEvaluation {
                    event: Some(HookEvent::mouse_button(
                        button,
                        is_down,
                        true,
                        true,
                        timestamp_micros,
                    )),
                    should_swallow: false,
                    ident_consumed: false,
                };
            }
            if recording_active {
                // 录制门控：不吞原键、不进入识别/层状态机；事件副本由投递层送往录制通道。
                state.clear_ident_suppression();
                return HookEvaluation {
                    event: Some(HookEvent::mouse_button(
                        button,
                        is_down,
                        is_injected_flag,
                        false,
                        timestamp_micros,
                    )),
                    should_swallow: false,
                    ident_consumed: false,
                };
            }
            let ident_active = ident_enabled && ident_foreground_allowed;
            if !ident_active {
                // 前台门控丢失或识别关闭：清掉之前残留的识别吞键位，避免半配对或后续物理 Up 被误吞。
                state.clear_ident_suppression();
            } else {
                // 识别模式期间强制清空钩子层触发键状态：识别消费分支不会把层触发键 Up 交给 on_mouse_button，
                // 若不清空会残留“无层触发键按住但钩子以为在层内”的状态（引擎侧已在 Up 时清层）。
                state.clear_layer_trigger();
            }
            if ident_active && button != PhysicalMouseButton::Left {
                // 按键识别模式：右键/中键/X1/X2 只高亮、屏蔽系统默认行为；Down 不投引擎、Up 只走 release 清理。
                let should_swallow = state.on_mouse_button_ident(button, is_down);
                return HookEvaluation {
                    event: Some(HookEvent::mouse_button(
                        button,
                        is_down,
                        is_injected_flag,
                        false,
                        timestamp_micros,
                    )),
                    should_swallow,
                    ident_consumed: true,
                };
            }
            let should_swallow = state.on_mouse_button(button, is_down, routing);
            HookEvaluation {
                event: Some(HookEvent::mouse_button(
                    button,
                    is_down,
                    is_injected_flag,
                    false,
                    timestamp_micros,
                )),
                should_swallow,
                ident_consumed: false,
            }
        }
        MouseHookInput::Wheel { delta } => {
            let is_self = (extra_info as u64) == EXTRA_INFO_MAGIC;
            HookEvaluation {
                event: Some(HookEvent {
                    timestamp_micros,
                    code: 0,
                    scan_code: 0,
                    kind: HookEventKind::Wheel,
                    flags: hook_flags(is_injected_flag, is_self),
                    extra_data: delta,
                }),
                should_swallow: false,
                ident_consumed: false,
            }
        }
    }
}

/// 纯函数：评估一次键盘钩子输入（含 `WM_SYSKEY*`、修饰键状态隔离、256 位吞键配对掩码）。
pub fn evaluate_keyboard_event(
    state: &mut SuppressionState,
    routing: &RuntimeRoutingTable,
    message: u32,
    vk: u16,
    scan_code: u16,
    kb_flags: u32,
    extra_info: usize,
    timestamp_micros: u64,
) -> HookEvaluation {
    evaluate_keyboard_event_ex(
        state,
        routing,
        message,
        vk,
        scan_code,
        kb_flags,
        extra_info,
        timestamp_micros,
        false,
    )
}

/// 与 `evaluate_keyboard_event` 相同，额外带 `recording_active` 录制门控：
/// 录制进行中不吞原键、不写入吞键掩码，仅继续跟踪物理修饰键状态。
#[allow(clippy::too_many_arguments)]
pub fn evaluate_keyboard_event_ex(
    state: &mut SuppressionState,
    routing: &RuntimeRoutingTable,
    message: u32,
    vk: u16,
    scan_code: u16,
    kb_flags: u32,
    extra_info: usize,
    timestamp_micros: u64,
    recording_active: bool,
) -> HookEvaluation {
    let Some(is_down) = keyboard_message_is_down(message) else {
        return HookEvaluation {
            event: None,
            should_swallow: false,
            ident_consumed: false,
        };
    };
    let extended = (kb_flags & LLKHF_EXTENDED.0) != 0;
    let is_injected_flag = (kb_flags & LLKHF_INJECTED.0) != 0;
    let is_self = (extra_info as u64) == EXTRA_INFO_MAGIC;

    if is_self {
        // 自有注入既不吞也不进入修饰键/吞键状态机（避免自有 Ctrl down/up 污染物理修饰跟踪）。
        return HookEvaluation {
            event: Some(HookEvent::keyboard(
                vk,
                scan_code,
                is_down,
                extended,
                true,
                true,
                timestamp_micros,
            )),
            should_swallow: false,
            ident_consumed: false,
        };
    }

    if recording_active {
        // 录制门控：只跟踪修饰键物理状态（录制结束后热键匹配仍准确），不吞任何按键。
        state.track_modifier_only(vk, is_down);
        return HookEvaluation {
            event: Some(HookEvent::keyboard(
                vk,
                scan_code,
                is_down,
                extended,
                is_injected_flag,
                false,
                timestamp_micros,
            )),
            should_swallow: false,
            ident_consumed: false,
        };
    }

    let should_swallow = state.on_keyboard(vk, is_down, routing);
    HookEvaluation {
        event: Some(HookEvent::keyboard(
            vk,
            scan_code,
            is_down,
            extended,
            is_injected_flag,
            false,
            timestamp_micros,
        )),
        should_swallow,
        ident_consumed: false,
    }
}

/// 纯投递策略（全部 `try_send` 非阻塞）：
/// - 自有注入只投 `normal_tx`（引擎只累计 `self_injected_filtered_count`）；
/// - Release 优先 `release_tx`，满则兜底 `normal_tx`；非 Release 投 `normal_tx`；
/// - 自检开启且非自有注入时，仅离散按键/鼠标 down/up 额外 `try_send` 到 `self_test_tx`（滚轮与移动绝不进自检）。
pub fn deliver_hook_event(event: HookEvent, senders: &HookSenderSet, self_test_enabled: bool) {
    deliver_hook_event_ex(event, senders, self_test_enabled, false);
}

/// 带识别模式分流标记的投递策略：
/// - `ident_consumed=true` 且为 Down：只投 `self_test_tx`（高亮/自检），绝不投引擎；
/// - `ident_consumed=true` 且为物理 Up：仍投 `self_test_tx`，并额外投引擎 `release_tx`（满则按普通 Release 兜底 `normal_tx`），
///   让引擎清理 `physically_pressed_mouse` / `release_barrier` 并取消 `holdRepeat`，但绝不走会触发新宏的 Down 路径；
/// - 其余行为与 `deliver_hook_event` 完全一致。
pub fn deliver_hook_event_ex(
    event: HookEvent,
    senders: &HookSenderSet,
    self_test_enabled: bool,
    ident_consumed: bool,
) {
    deliver_hook_event_full(event, senders, self_test_enabled, ident_consumed, false);
}

/// 完整投递策略（含录制门控）：
/// - `recording_active=true`：事件副本 `try_send` 到有界录制通道（满则累加 `record_overflow` 计数丢弃）；
///   绝不投递会触发宏的 `normal_tx`（Down 被拦截），物理 Release 仍投 `release_tx` 供引擎清理状态/取消 holdRepeat；
///   自有注入事件仍只进 `normal_tx` 计数；
/// - `recording_active=false`：行为与原 `deliver_hook_event_ex` 完全一致（不再向录制通道投递，空闲零唤醒）。
pub fn deliver_hook_event_full(
    event: HookEvent,
    senders: &HookSenderSet,
    self_test_enabled: bool,
    ident_consumed: bool,
    recording_active: bool,
) {
    if recording_active {
        if let Some(tx) = &senders.record_tx {
            if tx.try_send(event).is_err() {
                senders.record_overflow.fetch_add(1, Ordering::Relaxed);
            }
        }
        if event.is_self_injected() {
            let _ = senders.normal_tx.try_send(event);
            return;
        }
        // 录制中：Down 不投 normal（不触发任何宏），Release 仍走 release 队列让引擎清理物理状态/取消 holdRepeat。
        if event.is_release() && senders.release_tx.try_send(event).is_err() {
            let _ = senders.normal_tx.try_send(event);
        }
        return;
    }
    if event.is_self_injected() {
        let _ = senders.normal_tx.try_send(event);
        return;
    }

    if ident_consumed {
        // 先保证高亮/自检不因引擎队列拥塞而丢失。
        let _ = senders.self_test_tx.try_send(event);
        if event.is_release() && senders.release_tx.try_send(event).is_err() {
            let _ = senders.normal_tx.try_send(event);
        }
        return;
    }

    if event.is_release() {
        if senders.release_tx.try_send(event).is_err() {
            let _ = senders.normal_tx.try_send(event);
        }
    } else {
        let _ = senders.normal_tx.try_send(event);
    }

    if self_test_enabled
        && matches!(
            event.kind,
            HookEventKind::MouseDown
                | HookEventKind::MouseUp
                | HookEventKind::KeyDown
                | HookEventKind::KeyUp
        )
    {
        let _ = senders.self_test_tx.try_send(event);
    }
}

struct HookShared {
    routing: Arc<ArcSwap<RuntimeRoutingTable>>,
    senders: HookSenderSet,
    clock: QpcClock,
    self_test_enabled: AtomicBool,
    mouse_identification_enabled: AtomicBool,
    /// 录制门控：录制进行中不吞原键、不投递会触发宏的 normal 路由，只把事件副本送往录制通道。
    recording_active: AtomicBool,
    ident_foreground_gate: IdentForegroundGate,
    alive: AtomicBool,
    stop_requested: AtomicBool,
    clear_requested: AtomicBool,
    heartbeat_micros: AtomicU64,
    callback_count: AtomicU64,
    max_callback_micros: AtomicU64,
}

struct HookThreadContext {
    shared: Arc<HookShared>,
    suppression: SuppressionState,
}

thread_local! {
    /// 所有低级钩子回调与消息泵都在同一个钩子线程执行；`RefCell` 无跨线程锁，绝不阻塞。
    static HOOK_TLS: RefCell<Option<HookThreadContext>> = const { RefCell::new(None) };
}

fn clear_tls_suppression() {
    let _ = HOOK_TLS.try_with(|cell| {
        if let Ok(mut borrow) = cell.try_borrow_mut() {
            if let Some(ctx) = borrow.as_mut() {
                ctx.suppression.clear_all_suppression();
            }
        }
    });
}

fn apply_pending_clear_flag(shared: &HookShared, state: &mut SuppressionState) {
    if shared.clear_requested.swap(false, Ordering::AcqRel) {
        state.clear_all_suppression();
    }
}

extern "system" fn mouse_ll_hook_proc(code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    if code != HC_ACTION as i32 {
        return win32::hooks::call_next(code, w_param, l_param);
    }

    let should_swallow = HOOK_TLS
        .try_with(|cell| {
            let mut borrow = cell.try_borrow_mut().ok()?;
            let ctx = borrow.as_mut()?;
            apply_pending_clear_flag(&ctx.shared, &mut ctx.suppression);
            let raw = win32::hooks::read_mouse_raw(l_param)?;
            let start_us = ctx.shared.clock.now_micros();
            let routing = ctx.shared.routing.load_full();
            let recording = ctx.shared.recording_active.load(Ordering::Relaxed);
            let eval = evaluate_mouse_event_ex(
                &mut ctx.suppression,
                routing.as_ref(),
                w_param.0 as u32,
                raw.mouse_data,
                raw.extra_info,
                (raw.flags & LLMHF_INJECTED) != 0,
                start_us,
                ctx.shared
                    .mouse_identification_enabled
                    .load(Ordering::Relaxed),
                ctx.shared.ident_foreground_gate.is_allowed(),
                recording,
            );
            if let Some(ev) = eval.event {
                deliver_hook_event_full(
                    ev,
                    &ctx.shared.senders,
                    ctx.shared.self_test_enabled.load(Ordering::Relaxed),
                    eval.ident_consumed,
                    recording,
                );
            }
            let end_us = ctx.shared.clock.now_micros();
            ctx.shared.callback_count.fetch_add(1, Ordering::Relaxed);
            ctx.shared
                .max_callback_micros
                .fetch_max(end_us.saturating_sub(start_us), Ordering::Relaxed);
            ctx.shared.heartbeat_micros.store(end_us, Ordering::Relaxed);
            Some(eval.should_swallow)
        })
        .ok()
        .flatten()
        .unwrap_or(false);

    if should_swallow {
        LRESULT(1)
    } else {
        win32::hooks::call_next(code, w_param, l_param)
    }
}

extern "system" fn keyboard_ll_hook_proc(code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    if code != HC_ACTION as i32 {
        return win32::hooks::call_next(code, w_param, l_param);
    }

    let should_swallow = HOOK_TLS
        .try_with(|cell| {
            let mut borrow = cell.try_borrow_mut().ok()?;
            let ctx = borrow.as_mut()?;
            apply_pending_clear_flag(&ctx.shared, &mut ctx.suppression);
            let raw = win32::hooks::read_keyboard_raw(l_param)?;
            let start_us = ctx.shared.clock.now_micros();
            let routing = ctx.shared.routing.load_full();
            let recording = ctx.shared.recording_active.load(Ordering::Relaxed);
            let eval = evaluate_keyboard_event_ex(
                &mut ctx.suppression,
                routing.as_ref(),
                w_param.0 as u32,
                raw.vk_code as u16,
                raw.scan_code as u16,
                raw.flags,
                raw.extra_info,
                start_us,
                recording,
            );
            if let Some(ev) = eval.event {
                deliver_hook_event_full(
                    ev,
                    &ctx.shared.senders,
                    ctx.shared.self_test_enabled.load(Ordering::Relaxed),
                    eval.ident_consumed,
                    recording,
                );
            }
            let end_us = ctx.shared.clock.now_micros();
            ctx.shared.callback_count.fetch_add(1, Ordering::Relaxed);
            ctx.shared
                .max_callback_micros
                .fetch_max(end_us.saturating_sub(start_us), Ordering::Relaxed);
            ctx.shared.heartbeat_micros.store(end_us, Ordering::Relaxed);
            Some(eval.should_swallow)
        })
        .ok()
        .flatten()
        .unwrap_or(false);

    if should_swallow {
        LRESULT(1)
    } else {
        win32::hooks::call_next(code, w_param, l_param)
    }
}

struct HookHandlesGuard {
    mouse_hook: usize,
    keyboard_hook: usize,
}

impl Drop for HookHandlesGuard {
    fn drop(&mut self) {
        if self.keyboard_hook != 0 {
            win32::hooks::unhook(self.keyboard_hook);
            self.keyboard_hook = 0;
        }
        if self.mouse_hook != 0 {
            win32::hooks::unhook(self.mouse_hook);
            self.mouse_hook = 0;
        }
    }
}

fn run_hook_message_pump(shared: &Arc<HookShared>) {
    loop {
        if shared.stop_requested.load(Ordering::Acquire) {
            return;
        }
        if shared.clear_requested.swap(false, Ordering::AcqRel) {
            clear_tls_suppression();
        }

        while let Some(pm) = win32::msg::peek_next_message() {
            let msg = pm.message();
            if msg == WM_QUIT || shared.stop_requested.load(Ordering::Acquire) {
                return;
            }
            if msg == WM_APP_HOOK_CLEAR_SUPPRESSION {
                shared.clear_requested.swap(false, Ordering::AcqRel);
                clear_tls_suppression();
                continue;
            }
            win32::msg::translate_and_dispatch(&pm);
        }

        shared
            .heartbeat_micros
            .store(shared.clock.now_micros(), Ordering::Relaxed);
        // 事件驱动等待：有任何线程消息/输入立即唤醒；完全空闲时最多 1s 唤醒一次刷新心跳，不形成忙循环。
        win32::msg::wait_message_or_timeout(HOOK_IDLE_HEARTBEAT_INTERVAL_MS);
    }
}

fn hook_install_error(os_error: u32) -> ApiError {
    ApiError::new(
        codes::HOOK_INSTALL_FAILED,
        format!(
            "安装低级键鼠钩子失败（系统错误码 {os_error}），请检查桌面会话权限或以管理员身份重启"
        ),
    )
}

/// 钩子线程生命周期与无锁控制句柄。
pub struct HookHandle {
    thread_id: u32,
    shared: Arc<HookShared>,
    join_handle: Option<std::thread::JoinHandle<()>>,
    done_rx: mpsc::Receiver<()>,
}

impl std::fmt::Debug for HookHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookHandle")
            .field("thread_id", &self.thread_id)
            .field("is_alive", &self.is_alive())
            .finish()
    }
}

impl HookHandle {
    /// 启动专用 OS 钩子线程：线程内先创建消息队列，再安装 `WH_MOUSE_LL` 与 `WH_KEYBOARD_LL`。
    ///
    /// 两个钩子均安装成功后才向调用方返回 `Ok(Self)`；任一步失败均卸载已安装钩子并返回
    /// `ApiError(code = "HOOK_INSTALL_FAILED", ...)`（含 `GetLastError` 错误码）。
    pub fn start(
        routing: Arc<ArcSwap<RuntimeRoutingTable>>,
        senders: HookSenderSet,
        ident_foreground_gate: IdentForegroundGate,
    ) -> Result<Self, ApiError> {
        let now = QpcClock::new().now_micros();
        let shared = Arc::new(HookShared {
            routing,
            senders,
            clock: QpcClock::new(),
            self_test_enabled: AtomicBool::new(false),
            mouse_identification_enabled: AtomicBool::new(false),
            recording_active: AtomicBool::new(false),
            ident_foreground_gate,
            alive: AtomicBool::new(false),
            stop_requested: AtomicBool::new(false),
            clear_requested: AtomicBool::new(false),
            heartbeat_micros: AtomicU64::new(now),
            callback_count: AtomicU64::new(0),
            max_callback_micros: AtomicU64::new(0),
        });
        let thread_shared = Arc::clone(&shared);
        let tid_slot = Arc::new(AtomicU64::new(0));
        let tid_slot_thread = Arc::clone(&tid_slot);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, ApiError>>(1);
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);

        let join_handle = std::thread::Builder::new()
            .name("macrobridge-hooks".to_string())
            .spawn(move || {
                let tid = win32::msg::current_thread_id();
                tid_slot_thread.store(u64::from(tid), Ordering::Release);
                // 关键 Win32 顺序：先 PeekMessage 强制创建本线程消息队列，再安装全局低级钩子。
                win32::msg::force_create_message_queue();

                let mouse_hook =
                    match win32::hooks::install_ll_hook(WH_MOUSE_LL, Some(mouse_ll_hook_proc)) {
                        Ok(h) => h,
                        Err(code) => {
                            let _ = ready_tx.send(Err(hook_install_error(code)));
                            return;
                        }
                    };
                let keyboard_hook = match win32::hooks::install_ll_hook(
                    WH_KEYBOARD_LL,
                    Some(keyboard_ll_hook_proc),
                ) {
                    Ok(h) => h,
                    Err(code) => {
                        win32::hooks::unhook(mouse_hook);
                        let _ = ready_tx.send(Err(hook_install_error(code)));
                        return;
                    }
                };

                let hook_guard = HookHandlesGuard {
                    mouse_hook,
                    keyboard_hook,
                };
                let install_tls = HOOK_TLS.try_with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        *borrow = Some(HookThreadContext {
                            shared: Arc::clone(&thread_shared),
                            suppression: SuppressionState::new(),
                        });
                        true
                    } else {
                        false
                    }
                });
                if !install_tls.unwrap_or(false) {
                    drop(hook_guard);
                    let _ = ready_tx.send(Err(ApiError::new(
                        codes::HOOK_INSTALL_FAILED,
                        "初始化钩子线程局部状态失败",
                    )));
                    return;
                }

                thread_shared.alive.store(true, Ordering::Release);
                thread_shared
                    .heartbeat_micros
                    .store(thread_shared.clock.now_micros(), Ordering::Release);

                if ready_tx.send(Ok(tid)).is_err() {
                    drop(hook_guard);
                    clear_tls_drop_context();
                    thread_shared.alive.store(false, Ordering::Release);
                    let _ = done_tx.send(());
                    return;
                }

                run_hook_message_pump(&thread_shared);

                // 卸载全部钩子并清理 TLS，再通知外部可安全 join。
                drop(hook_guard);
                clear_tls_drop_context();
                thread_shared.alive.store(false, Ordering::Release);
                thread_shared
                    .heartbeat_micros
                    .store(thread_shared.clock.now_micros(), Ordering::Release);
                let _ = done_tx.send(());
            })
            .map_err(|e| {
                ApiError::new(
                    codes::HOOK_INSTALL_FAILED,
                    format!("无法创建专用钩子线程：{e}"),
                )
            })?;

        match ready_rx.recv_timeout(HOOK_START_TIMEOUT) {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                shared,
                join_handle: Some(join_handle),
                done_rx,
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let tid = u32::try_from(tid_slot.load(Ordering::Acquire)).unwrap_or(0);
                if tid != 0 {
                    let _ = win32::msg::post_thread_message(tid, WM_QUIT, 0, 0);
                }
                drop(join_handle);
                Err(ApiError::new(
                    codes::HOOK_INSTALL_FAILED,
                    "等待钩子线程安装就绪超时",
                ))
            }
        }
    }

    /// 请求钩子线程清空空吞键位掩码并放行后续物理 Release（切方案/关总开关/急停时由 `app-service` 调用）。
    pub fn clear_suppression(&self) {
        self.shared.clear_requested.store(true, Ordering::Release);
        if self.thread_id != 0 {
            let _ = win32::msg::post_thread_message(
                self.thread_id,
                WM_APP_HOOK_CLEAR_SUPPRESSION,
                0,
                0,
            );
        }
    }

    pub fn set_self_test_enabled(&self, enabled: bool) {
        self.shared
            .self_test_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn is_self_test_enabled(&self) -> bool {
        self.shared.self_test_enabled.load(Ordering::Relaxed)
    }

    /// 开启/关闭方案页「按键识别模式」（右键/中键/X1/X2 只识别高亮，屏蔽系统默认行为且不投递引擎）。
    pub fn set_mouse_identification_enabled(&self, enabled: bool) {
        self.shared
            .mouse_identification_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn is_mouse_identification_enabled(&self) -> bool {
        self.shared
            .mouse_identification_enabled
            .load(Ordering::Relaxed)
    }

    /// 开启/关闭录制门控：录制进行中不吞原键、不触发任何宏，只把事件副本送往有界录制通道。
    pub fn set_recording_active(&self, enabled: bool) {
        self.shared
            .recording_active
            .store(enabled, Ordering::Relaxed);
    }

    pub fn is_recording_active(&self) -> bool {
        self.shared.recording_active.load(Ordering::Relaxed)
    }

    pub fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }

    /// 最近一次消息泵循环或回调心跳（QPC 单调微秒，空闲时约每秒刷新一次）。
    pub fn last_heartbeat_micros(&self) -> u64 {
        self.shared.heartbeat_micros.load(Ordering::Relaxed)
    }

    /// 累计已处理的 HC_ACTION 离散/移动/滚轮回调次数（不含非 HC_ACTION）。
    pub fn callback_count(&self) -> u64 {
        self.shared.callback_count.load(Ordering::Relaxed)
    }

    /// 单次回调体最大耗时（微秒），供监控钩子耗时是否逼近 0.2ms 目标。
    pub fn max_callback_micros(&self) -> u64 {
        self.shared.max_callback_micros.load(Ordering::Relaxed)
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(join) = self.join_handle.take() {
            self.shared.stop_requested.store(true, Ordering::Release);
            if self.thread_id != 0 {
                let _ = win32::msg::post_thread_message(self.thread_id, WM_QUIT, 0, 0);
            }
            if self.done_rx.recv_timeout(HOOK_STOP_JOIN_TIMEOUT).is_ok() {
                let _ = join.join();
            } else {
                // 超时保护：不永久卡死调用线程；再次投递 WM_QUIT 后 detach，由线程自行卸载退出。
                if self.thread_id != 0 {
                    let _ = win32::msg::post_thread_message(self.thread_id, WM_QUIT, 0, 0);
                }
                drop(join);
            }
        }
        self.thread_id = 0;
    }
}

impl Drop for HookHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn clear_tls_drop_context() {
    let _ = HOOK_TLS.try_with(|cell| {
        if let Ok(mut borrow) = cell.try_borrow_mut() {
            *borrow = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suppression::test_support::{base_routing, make_route};
    use core_types::{HotkeyLookupKey, KeyRef, TriggerSpec};
    use crossbeam_channel::bounded;
    use windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE;

    fn eval_pair(
        state: &mut SuppressionState,
        routing: &RuntimeRoutingTable,
        down_msg: u32,
        up_msg: u32,
        vk: u16,
        extra: usize,
    ) -> (HookEvaluation, HookEvaluation) {
        let d = evaluate_keyboard_event(state, routing, down_msg, vk, 0x44, 0, extra, 100);
        let u = evaluate_keyboard_event(state, routing, up_msg, vk, 0x44, 0, extra, 200);
        (d, u)
    }

    #[test]
    fn mouse_move_and_unknown_messages_are_ignored() {
        let mut state = SuppressionState::new();
        let routing = base_routing(true);
        assert_eq!(
            classify_mouse_message(WM_MOUSEMOVE, 0),
            MouseHookInput::Ignore
        );
        let ev = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_MOUSEMOVE,
            0,
            0,
            false,
            1,
            false,
            true,
        );
        assert!(ev.event.is_none());
        assert!(!ev.should_swallow);
        assert!(!ev.ident_consumed);

        let unknown =
            evaluate_mouse_event(&mut state, &routing, 0x7FFF, 0, 0, false, 2, false, true);
        assert!(unknown.event.is_none());
        assert!(!unknown.should_swallow);
        assert_eq!(state.suppressed_mouse_mask(), 0);
    }

    #[test]
    fn mouse_message_classification_covers_all_buttons_and_xbutton() {
        assert_eq!(
            classify_mouse_message(WM_LBUTTONDOWN, 0),
            MouseHookInput::Button {
                button: PhysicalMouseButton::Left,
                is_down: true
            }
        );
        assert_eq!(
            classify_mouse_message(WM_RBUTTONUP, 0),
            MouseHookInput::Button {
                button: PhysicalMouseButton::Right,
                is_down: false
            }
        );
        assert_eq!(
            classify_mouse_message(WM_MBUTTONDOWN, 0),
            MouseHookInput::Button {
                button: PhysicalMouseButton::Middle,
                is_down: true
            }
        );
        assert_eq!(
            classify_mouse_message(WM_XBUTTONDOWN, u32::from(XBUTTON1) << 16),
            MouseHookInput::Button {
                button: PhysicalMouseButton::X1,
                is_down: true
            }
        );
        assert_eq!(
            classify_mouse_message(WM_XBUTTONUP, u32::from(XBUTTON2) << 16),
            MouseHookInput::Button {
                button: PhysicalMouseButton::X2,
                is_down: false
            }
        );
        assert_eq!(
            classify_mouse_message(WM_XBUTTONDOWN, 3 << 16),
            MouseHookInput::Ignore
        );
    }

    #[test]
    fn wheel_event_has_signed_delta_and_never_swallows_or_enters_self_test() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.mouse_routes[PhysicalMouseButton::Left.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::Left),
            true,
        ));
        let neg_data = ((-120_i16 as u16) as u32) << 16;
        let neg = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_MOUSEWHEEL,
            neg_data,
            0,
            false,
            9,
            false,
            true,
        );
        assert!(!neg.should_swallow);
        let ev = neg.event.unwrap();
        assert_eq!(ev.kind, HookEventKind::Wheel);
        assert_eq!(ev.code, 0);
        assert_eq!(ev.extra_data, -120);
        assert!(!ev.is_release());

        let pos_data = (240_u32) << 16;
        let pos = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_MOUSEWHEEL,
            pos_data,
            0,
            false,
            10,
            false,
            true,
        );
        assert_eq!(pos.event.unwrap().extra_data, 240);
        assert_eq!(state.suppressed_mouse_mask(), 0);

        // 滚轮不进自检队列。
        let (ntx, nrx) = bounded(4);
        let (rtx, _rrx) = bounded(4);
        let (stx, st_rx) = bounded(4);
        let senders = HookSenderSet::new(ntx, rtx, stx);
        deliver_hook_event(ev, &senders, true);
        assert_eq!(nrx.try_recv().unwrap().kind, HookEventKind::Wheel);
        assert!(st_rx.try_recv().is_err());
    }

    #[test]
    fn self_injected_mouse_is_never_swallowed_and_has_both_flags() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        let down = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON1) << 16,
            EXTRA_INFO_MAGIC as usize,
            true,
            11,
            false,
            true,
        );
        assert!(!down.should_swallow);
        assert!(!down.ident_consumed);
        let d_ev = down.event.unwrap();
        assert!(d_ev.is_self_injected() && d_ev.is_injected());
        assert_eq!(
            d_ev.flags & (HOOK_FLAG_SELF_INJECTED | HOOK_FLAG_INJECTED),
            HOOK_FLAG_SELF_INJECTED | HOOK_FLAG_INJECTED
        );
        assert_eq!(state.suppressed_mouse_mask(), 0);
    }

    #[test]
    fn self_injected_keyboard_never_pollutes_modifiers_or_swallowed_mask() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x77,
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F8"),
                },
                true,
            ),
        );
        let magic = EXTRA_INFO_MAGIC as usize;
        // 自有注入 Ctrl Down：不污染物理修饰状态。
        let self_ctrl_down =
            evaluate_keyboard_event(&mut state, &routing, WM_KEYDOWN, 0xA2, 0x1D, 0, magic, 1);
        assert!(!self_ctrl_down.should_swallow);
        assert!(!state.modifier_snapshot().ctrl);

        // 物理 Ctrl+F8 此时无物理 Ctrl 按下，不吞。
        assert!(
            !evaluate_keyboard_event(&mut state, &routing, WM_KEYDOWN, 0x77, 0x42, 0, 0, 2)
                .should_swallow
        );
        // 物理 Ctrl Down + F8 Down 正常吞。
        assert!(
            !evaluate_keyboard_event(&mut state, &routing, WM_KEYDOWN, 0xA2, 0x1D, 0, 0, 3)
                .should_swallow
        );
        assert!(state.modifier_snapshot().ctrl);
        assert!(
            evaluate_keyboard_event(&mut state, &routing, WM_KEYDOWN, 0x77, 0x42, 0, 0, 4)
                .should_swallow
        );

        // 自有注入 Ctrl Up 与 F8 Up 均不能清理物理状态或被吞掩码。
        assert!(
            !evaluate_keyboard_event(&mut state, &routing, WM_KEYUP, 0xA2, 0x1D, 0, magic, 5)
                .should_swallow
        );
        assert!(state.modifier_snapshot().ctrl);
        assert!(
            !evaluate_keyboard_event(&mut state, &routing, WM_KEYUP, 0x77, 0x42, 0, magic, 6)
                .should_swallow
        );
        assert!(state.is_key_suppressed(0x77));

        // 真正的物理 F8 Up 闭合吞掉。
        assert!(
            evaluate_keyboard_event(&mut state, &routing, WM_KEYUP, 0x77, 0x42, 0, 0, 7)
                .should_swallow
        );
        assert!(!state.is_key_suppressed(0x77));
    }

    #[test]
    fn alt_syskey_messages_are_handled_for_hotkey_matching_and_pairing() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x77,
                ctrl: false,
                alt: true,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: false,
                    alt: true,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F8"),
                },
                true,
            ),
        );
        assert!(keyboard_message_is_down(WM_SYSKEYDOWN).unwrap());
        assert!(!keyboard_message_is_down(WM_SYSKEYUP).unwrap());
        assert!(keyboard_message_is_down(WM_MOUSEMOVE).is_none());

        assert!(
            !evaluate_keyboard_event(&mut state, &routing, WM_SYSKEYDOWN, 0xA4, 0x38, 0, 0, 1)
                .should_swallow
        );
        assert!(state.modifier_snapshot().alt);
        let (d, u) = eval_pair(&mut state, &routing, WM_SYSKEYDOWN, WM_SYSKEYUP, 0x77, 0);
        assert!(d.should_swallow && u.should_swallow);
        assert!(d.event.unwrap().is_press() && u.event.unwrap().is_release());
        assert!(
            !evaluate_keyboard_event(&mut state, &routing, WM_SYSKEYUP, 0xA4, 0x38, 0, 0, 2)
                .should_swallow
        );
        assert!(!state.modifier_snapshot().alt);
    }

    #[test]
    fn keyboard_event_flags_and_fields_are_exact() {
        let mut state = SuppressionState::new();
        let routing = base_routing(true);
        let flags = LLKHF_EXTENDED.0 | LLKHF_INJECTED.0;
        let ev =
            evaluate_keyboard_event(&mut state, &routing, WM_KEYDOWN, 0xA3, 0x1D, flags, 0, 123)
                .event
                .unwrap();
        assert_eq!(ev.code, 0xA3);
        assert_eq!(ev.scan_code, 0x1D);
        assert_eq!(ev.timestamp_micros, 123);
        assert_eq!(ev.kind, HookEventKind::KeyDown);
        assert!(ev.is_extended());
        assert!(ev.is_injected());
        assert!(!ev.is_self_injected());
        assert_eq!(ev.extra_data, 0);
    }

    #[test]
    fn release_goes_release_queue_and_falls_back_to_normal_when_full() {
        let (ntx, nrx) = bounded::<HookEvent>(4);
        let (rtx, rrx) = bounded::<HookEvent>(1);
        let (stx, _srx) = bounded::<HookEvent>(4);
        let senders = HookSenderSet::new(ntx, rtx, stx);

        let fill = HookEvent::mouse_button(PhysicalMouseButton::X1, false, false, false, 1);
        senders.release_tx.try_send(fill).unwrap();

        let release = HookEvent::keyboard(0x77, 0x42, false, false, false, false, 2);
        deliver_hook_event(release, &senders, false);
        assert_eq!(
            nrx.try_recv().ok(),
            Some(release),
            "Release 队列满时应兜底投 normal_tx"
        );
        assert_eq!(rrx.try_recv().ok(), Some(fill));

        // 释放槽空出后 Release 重新进入 release_rx。
        let second = HookEvent::keyboard(0x78, 0x43, false, false, false, false, 3);
        deliver_hook_event(second, &senders, false);
        assert_eq!(rrx.try_recv().ok(), Some(second));
        assert_eq!(nrx.len(), 0);
    }

    #[test]
    fn normal_queue_flood_never_blocks_release_delivery() {
        let (ntx, nrx) = bounded::<HookEvent>(4);
        let (rtx, rrx) = bounded::<HookEvent>(4);
        let (stx, _srx) = bounded::<HookEvent>(4);
        let senders = HookSenderSet::new(ntx, rtx, stx);

        for i in 0..64 {
            deliver_hook_event(
                HookEvent::mouse_button(PhysicalMouseButton::X1, true, false, false, i),
                &senders,
                false,
            );
        }
        assert_eq!(nrx.len(), 4, "普通队列达到容量后 try_send 直接丢弃而不阻塞");
        for i in 0..4_u16 {
            deliver_hook_event(
                HookEvent::keyboard(
                    0x77 + i,
                    0x42,
                    false,
                    false,
                    false,
                    false,
                    100 + u64::from(i),
                ),
                &senders,
                false,
            );
        }
        assert_eq!(rrx.len(), 4, "普通队列洪峰不能挤占 Release 专用队列槽位");
    }

    #[test]
    fn deliver_self_injected_only_goes_to_normal_queue() {
        let (ntx, nrx) = bounded::<HookEvent>(8);
        let (rtx, rrx) = bounded::<HookEvent>(8);
        let (stx, st_rx) = bounded::<HookEvent>(8);
        let senders = HookSenderSet::new(ntx, rtx, stx);

        let self_up = HookEvent::keyboard(0x41, 0x1E, false, false, true, true, 50);
        assert!(self_up.is_release() && self_up.is_self_injected());
        deliver_hook_event(self_up, &senders, true);
        assert_eq!(nrx.try_recv().ok(), Some(self_up));
        assert!(rrx.try_recv().is_err());
        assert!(st_rx.try_recv().is_err(), "自有注入不进自检队列");
    }

    #[test]
    fn deliver_self_test_enabled_filters_wheel_and_can_be_toggled_off() {
        let (ntx, _nrx) = bounded::<HookEvent>(32);
        let (rtx, _rrx) = bounded::<HookEvent>(32);
        let (stx, st_rx) = bounded::<HookEvent>(32);
        let senders = HookSenderSet::new(ntx, rtx, stx);

        deliver_hook_event(
            HookEvent::mouse_button(PhysicalMouseButton::X2, true, false, false, 1),
            &senders,
            false,
        );
        assert_eq!(st_rx.len(), 0);

        deliver_hook_event(
            HookEvent::mouse_button(PhysicalMouseButton::X2, true, false, false, 2),
            &senders,
            true,
        );
        deliver_hook_event(
            HookEvent::mouse_button(PhysicalMouseButton::X2, false, false, false, 3),
            &senders,
            true,
        );
        deliver_hook_event(
            HookEvent::keyboard(0x41, 0x1E, true, false, false, false, 4),
            &senders,
            true,
        );
        deliver_hook_event(
            HookEvent::keyboard(0x41, 0x1E, false, false, false, false, 5),
            &senders,
            true,
        );
        assert_eq!(st_rx.len(), 4);

        let kinds: Vec<HookEventKind> = (0..4).map(|_| st_rx.try_recv().unwrap().kind).collect();
        assert_eq!(
            kinds,
            vec![
                HookEventKind::MouseDown,
                HookEventKind::MouseUp,
                HookEventKind::KeyDown,
                HookEventKind::KeyUp
            ]
        );
    }

    #[test]
    fn swallowed_events_still_deliver_to_engine_and_up_releases_loop() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        let d = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            10,
            false,
            true,
        );
        let u = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONUP,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            20,
            false,
            true,
        );
        assert!(d.should_swallow && u.should_swallow);
        assert!(d.event.is_some() && u.event.as_ref().is_some_and(HookEvent::is_release));

        let (ntx, _nrx) = bounded(8);
        let (rtx, rrx) = bounded(8);
        let (stx, _srx) = bounded(8);
        let senders = HookSenderSet::new(ntx, rtx, stx);
        deliver_hook_event(u.event.unwrap(), &senders, false);
        assert!(
            rrx.try_recv().is_ok(),
            "被吞的 Up 也必须投递给引擎以停止循环"
        );
    }

    #[test]
    fn clear_suppression_after_down_allows_physical_up_to_pass_but_still_reports_to_engine() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.mouse_routes[PhysicalMouseButton::Middle.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
            true,
        ));
        assert!(
            evaluate_mouse_event(
                &mut state,
                &routing,
                WM_MBUTTONDOWN,
                0,
                0,
                false,
                1,
                false,
                true,
            )
            .should_swallow
        );

        // 模拟总开关关闭 + clear_suppression
        routing.triggers_enabled = false;
        state.clear_all_suppression();
        let up = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_MBUTTONUP,
            0,
            0,
            false,
            2,
            false,
            true,
        );
        assert!(!up.should_swallow, "显式清空后物理 Up 放行给系统防卡键");
        assert!(up.event.as_ref().is_some_and(HookEvent::is_release));

        // 键盘同理
        routing.triggers_enabled = true;
        routing.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x78,
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: false,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F9"),
                },
                true,
            ),
        );
        assert!(
            evaluate_keyboard_event(&mut state, &routing, WM_KEYDOWN, 0x78, 0x43, 0, 0, 3)
                .should_swallow
        );
        state.clear_all_suppression();
        let kup = evaluate_keyboard_event(&mut state, &routing, WM_KEYUP, 0x78, 0x43, 0, 0, 4);
        assert!(!kup.should_swallow);
        assert!(kup.event.is_some());
    }

    #[test]
    fn unpaired_physical_keyup_is_not_swallowed_but_still_reaches_engine() {
        let mut state = SuppressionState::new();
        let routing = base_routing(true);
        let u = evaluate_keyboard_event(&mut state, &routing, WM_KEYUP, 0x41, 0x1E, 0, 0, 1);
        assert!(!u.should_swallow);
        assert!(u.event.is_some_and(|e| e.is_release()));
    }

    #[test]
    fn third_party_injected_events_carry_flag_and_follow_block_original() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.ignore_third_party_injected_triggers = true;
        routing.mouse_routes[PhysicalMouseButton::X2.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X2),
            true,
        ));
        let d = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON2) << 16,
            0x9999, // 非本软件魔数（第三方注入）
            true,
            10,
            false,
            true,
        );
        assert!(
            d.should_swallow,
            "钩子吞键按 blockOriginal 配对安全执行，第三方触发过滤由引擎处理"
        );
        let ev = d.event.unwrap();
        assert!(ev.is_injected() && !ev.is_self_injected());
        assert!(state.is_mouse_suppressed(PhysicalMouseButton::X2));
    }

    #[test]
    fn ident_mode_consumes_right_middle_x1_x2_only_for_self_test_and_never_engine() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        // 总开关开启且 X1 绑定 blockOriginal=true：识别模式下也绝不投递引擎/不触发。
        routing.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        let down = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            10,
            true,
            true,
        );
        let up = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONUP,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            20,
            true,
            true,
        );
        assert!(down.should_swallow && down.ident_consumed);
        assert!(up.should_swallow && up.ident_consumed);
        assert!(down.event.is_some() && up.event.is_some());
        assert_eq!(state.suppressed_mouse_mask(), 0, "不得写入正常吞键掩码");
        assert_eq!(state.ident_suppressed_mouse_mask(), 0);

        // 左键永不屏蔽，仍走正常逻辑（未绑定 → 放行，不标记 ident_consumed）。
        let left = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_LBUTTONDOWN,
            0,
            0,
            false,
            30,
            true,
            true,
        );
        assert!(!left.should_swallow && !left.ident_consumed);

        // 投递分流：识别消费 Down 只进 self_test_rx；识别消费 Up 进 self_test_rx + release_rx（绝不进 normal_rx）。
        let (ntx, nrx) = bounded(8);
        let (rtx, rrx) = bounded(8);
        let (stx, srx) = bounded(8);
        let senders = HookSenderSet::new(ntx, rtx, stx);
        deliver_hook_event_ex(down.event.unwrap(), &senders, true, down.ident_consumed);
        deliver_hook_event_ex(up.event.unwrap(), &senders, true, up.ident_consumed);
        assert!(nrx.try_recv().is_err(), "识别消费 Up/Down 绝不进 normal_tx");
        assert_eq!(
            rrx.try_recv().unwrap().kind,
            HookEventKind::MouseUp,
            "识别消费的物理 Up 必须进 release_tx 供引擎清理物理状态/取消 holdRepeat"
        );
        assert_eq!(srx.try_recv().unwrap().kind, HookEventKind::MouseDown);
        assert_eq!(srx.try_recv().unwrap().kind, HookEventKind::MouseUp);
    }

    #[test]
    fn ident_mode_requires_foreground_gate_and_clears_stale_ident_mask_when_lost() {
        let mut state = SuppressionState::new();
        // 无绑定/未启用触发：正常路由下右键/X1/X2 都不应被吞。
        let routing = base_routing(false);
        for (message, button, mouse_data) in [
            (WM_RBUTTONDOWN, PhysicalMouseButton::Right, 0u32),
            (WM_MBUTTONDOWN, PhysicalMouseButton::Middle, 0u32),
            (
                WM_XBUTTONDOWN,
                PhysicalMouseButton::X1,
                u32::from(XBUTTON1) << 16,
            ),
            (
                WM_XBUTTONDOWN,
                PhysicalMouseButton::X2,
                u32::from(XBUTTON2) << 16,
            ),
        ] {
            let ev = evaluate_mouse_event(
                &mut state, &routing, message, mouse_data, 0, false, 10,
                true,  // ident_enabled=true
                false, // 但前台门控为 false
            );
            assert!(!ev.should_swallow, "{button:?} 前台门控 false 时不得吞");
            assert!(!ev.ident_consumed, "{button:?} 不得进入识别消费路径");
            assert_eq!(state.ident_suppressed_mouse_mask(), 0);
            // 正常路由 Down 进 normal_tx（绝不进 release，也不因 ident 被丢弃）。
            let (ntx, nrx) = bounded(8);
            let (rtx, rrx) = bounded(8);
            let (stx, _srx) = bounded(8);
            let senders = HookSenderSet::new(ntx, rtx, stx);
            deliver_hook_event_ex(ev.event.unwrap(), &senders, false, ev.ident_consumed);
            assert!(nrx.try_recv().is_ok(), "{button:?} 应正常投递 normal_tx");
            assert!(rrx.try_recv().is_err());
        }
        // 左键无论前台门控如何都永不屏蔽。
        for fg in [true, false] {
            let left = evaluate_mouse_event(
                &mut state,
                &routing,
                WM_LBUTTONDOWN,
                0,
                0,
                false,
                20,
                true,
                fg,
            );
            assert!(!left.should_swallow && !left.ident_consumed);
        }

        // 识别模式期间按下置位；随后前台门控丢失，物理 Up 必须清掉残留识别掩码并走正常路由。
        let down = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_RBUTTONDOWN,
            0,
            0,
            false,
            30,
            true,
            true,
        );
        assert!(down.ident_consumed && state.is_mouse_ident_suppressed(PhysicalMouseButton::Right));
        let up = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_RBUTTONUP,
            0,
            0,
            false,
            40,
            true,
            false,
        );
        assert!(!up.should_swallow);
        assert!(!up.ident_consumed);
        assert_eq!(
            state.ident_suppressed_mouse_mask(),
            0,
            "前台丢失必须清掉识别吞键掩码，避免半配对卡键"
        );
        assert!(up.event.as_ref().is_some_and(HookEvent::is_release));
    }

    #[test]
    fn ident_mode_takes_precedence_even_when_master_triggers_are_disabled() {
        let mut state = SuppressionState::new();
        // 总开关关闭（triggers_enabled=false）但识别模式开启：识别分支必须独立生效。
        let mut routing = base_routing(false);
        routing.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        let (ntx, nrx) = bounded(8);
        let (rtx, rrx) = bounded(8);
        let (stx, srx) = bounded(8);
        let senders = HookSenderSet::new(ntx, rtx, stx);

        let down = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            10,
            true,
            true,
        );
        assert!(down.should_swallow, "总开关关闭时识别模式仍须吞掉 X1");
        assert!(down.ident_consumed);
        assert_eq!(state.suppressed_mouse_mask(), 0, "不得写入正常吞键掩码");
        deliver_hook_event_ex(down.event.unwrap(), &senders, true, down.ident_consumed);
        assert!(
            nrx.try_recv().is_err(),
            "识别消费 Down 不得进 normal_tx 触发宏"
        );
        assert!(rrx.try_recv().is_err());
        assert_eq!(srx.try_recv().unwrap().kind, HookEventKind::MouseDown);

        let up = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONUP,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            20,
            true,
            true,
        );
        assert!(up.should_swallow);
        assert!(up.ident_consumed);
        deliver_hook_event_ex(up.event.unwrap(), &senders, true, up.ident_consumed);
        assert!(nrx.try_recv().is_err());
        assert_eq!(rrx.try_recv().unwrap().kind, HookEventKind::MouseUp);
        assert_eq!(srx.try_recv().unwrap().kind, HookEventKind::MouseUp);

        // 右键同理：识别模式仍吞掉默认右键菜单行为且只进自检/高亮。
        let right = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_RBUTTONDOWN,
            0,
            0,
            false,
            30,
            true,
            true,
        );
        assert!(right.should_swallow && right.ident_consumed);
        assert_eq!(state.suppressed_mouse_mask(), 0);
    }

    #[test]
    fn ident_consumed_up_still_reaches_self_test_when_release_queue_full() {
        let (ntx, nrx) = bounded(4);
        let (rtx, rrx) = bounded(1);
        let (stx, srx) = bounded(4);
        let senders = HookSenderSet::new(ntx, rtx, stx);
        let fill = HookEvent::mouse_button(PhysicalMouseButton::X1, false, false, false, 1);
        senders.release_tx.try_send(fill).unwrap();
        let up = HookEvent::mouse_button(PhysicalMouseButton::X2, false, false, false, 2);
        deliver_hook_event_ex(up, &senders, true, true);
        assert_eq!(
            srx.try_recv().ok(),
            Some(up),
            "释放队列拥塞也不得丢失高亮/自检 Up"
        );
        assert_eq!(
            nrx.try_recv().ok(),
            Some(up),
            "release_tx 满时按普通 Release 兜底投 normal_tx 供引擎清理"
        );
        assert_eq!(rrx.try_recv().ok(), Some(fill));
    }

    #[test]
    fn ident_mode_unpaired_up_passes_through_system_but_still_not_to_engine() {
        let mut state = SuppressionState::new();
        let routing = base_routing(true);
        let up = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_RBUTTONUP,
            0,
            0,
            false,
            5,
            true,
            true,
        );
        assert!(!up.should_swallow, "未置位 Up 放行给系统");
        assert!(
            up.ident_consumed,
            "识别模式期间右键事件不投 normal 触发路径"
        );
        let down = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_RBUTTONDOWN,
            0,
            0,
            false,
            6,
            true,
            true,
        );
        assert!(down.should_swallow);
        assert!(state.is_mouse_ident_suppressed(PhysicalMouseButton::Right));
        state.clear_all_suppression();
        assert_eq!(state.ident_suppressed_mouse_mask(), 0);
    }

    #[test]
    fn ident_mode_self_injected_still_passes_to_engine_count_only() {
        let mut state = SuppressionState::new();
        let routing = base_routing(true);
        let down = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_RBUTTONDOWN,
            0,
            EXTRA_INFO_MAGIC as usize,
            true,
            7,
            true,
            true,
        );
        assert!(!down.should_swallow && !down.ident_consumed);
        let ev = down.event.unwrap();
        assert!(ev.is_self_injected());
        assert_eq!(state.ident_suppressed_mouse_mask(), 0);
        let (ntx, nrx) = bounded(4);
        let (rtx, _rrx) = bounded(4);
        let (stx, srx) = bounded(4);
        let senders = HookSenderSet::new(ntx, rtx, stx);
        deliver_hook_event_ex(ev, &senders, true, down.ident_consumed);
        assert!(
            nrx.try_recv().is_ok(),
            "自有注入照旧进 normal_tx 供引擎计数"
        );
        assert!(srx.try_recv().is_err());
    }

    #[test]
    fn hook_event_size_is_compact_24_or_at_most_32() {
        assert!(std::mem::size_of::<HookEvent>() <= 32);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<HookEvent>(), 24);
    }

    #[test]
    fn ident_mode_clears_stale_layer_trigger_when_layer_hold_up_is_consumed() {
        use core_types::RuntimeLayerRoute;
        use std::collections::HashMap;
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.layers.push(RuntimeLayerRoute {
            layer_id: "layer-1".to_string(),
            layer_name: "Fn 层".to_string(),
            hold_button: PhysicalMouseButton::X1,
            mouse_routes: [None, None, None, None, None],
            keyboard_routes: HashMap::new(),
        });
        // 正常按住层触发键：进入层状态
        let down = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            10,
            false,
            false,
        );
        assert!(down.should_swallow);
        assert_eq!(state.active_layer_trigger(), Some(PhysicalMouseButton::X1));

        // 此时开启按键识别模式：层触发键 Up 被识别分支消费，钩子层状态必须清空不残留
        let up = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONUP,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            20,
            true,
            true,
        );
        assert!(up.ident_consumed);
        assert_eq!(
            state.active_layer_trigger(),
            None,
            "识别消费分支吞掉层触发键 Up 后不得残留 active_layer_trigger"
        );
        // 关闭识别后再次正常按住层触发键仍能正确激活
        let down2 = evaluate_mouse_event(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            30,
            false,
            false,
        );
        assert!(down2.should_swallow);
        assert_eq!(state.active_layer_trigger(), Some(PhysicalMouseButton::X1));
    }

    #[test]
    fn recording_gate_never_swallows_or_triggers_macros_and_uses_bounded_record_channel() {
        let mut state = SuppressionState::new();
        let mut routing = base_routing(true);
        routing.mouse_routes[PhysicalMouseButton::X1.index()] = Some(make_route(
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            true,
        ));
        routing.keyboard_routes.insert(
            HotkeyLookupKey {
                vk: 0x77,
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
            },
            make_route(
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    win: false,
                    key: KeyRef::named("F8"),
                },
                true,
            ),
        );
        // 录制门控：鼠标绑定 blockOriginal=true 也不吞、不置掩码、不进入识别路径
        let down = evaluate_mouse_event_ex(
            &mut state,
            &routing,
            WM_XBUTTONDOWN,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            10,
            true,
            true,
            true,
        );
        assert!(!down.should_swallow && !down.ident_consumed);
        assert_eq!(state.suppressed_mouse_mask(), 0);
        assert_eq!(state.ident_suppressed_mouse_mask(), 0);
        let up = evaluate_mouse_event_ex(
            &mut state,
            &routing,
            WM_XBUTTONUP,
            u32::from(XBUTTON1) << 16,
            0,
            false,
            20,
            true,
            true,
            true,
        );
        assert!(!up.should_swallow && !up.ident_consumed);

        // 键盘录制门控：Ctrl+F8 不吞、不写吞键掩码，但修饰键状态仍被跟踪
        let ctrl = evaluate_keyboard_event_ex(
            &mut state, &routing, WM_KEYDOWN, 0xA2, 0x1D, 0, 0, 30, true,
        );
        assert!(!ctrl.should_swallow);
        assert!(state.modifier_snapshot().ctrl);
        let f8 = evaluate_keyboard_event_ex(
            &mut state, &routing, WM_KEYDOWN, 0x77, 0x42, 0, 0, 40, true,
        );
        assert!(!f8.should_swallow);
        assert_eq!(state.swallowed_keyboard_count(), 0);

        // 投递：录制中 Down 只进 record_tx（绝不进 normal_tx）；Release 同时进 record_tx 与 release_tx
        let (ntx, nrx) = bounded(8);
        let (rtx, rrx) = bounded(8);
        let (stx, _srx) = bounded(8);
        let (rec_tx, rec_rx) = bounded::<HookEvent>(1);
        let senders = HookSenderSet::new(ntx, rtx, stx).with_recorder(rec_tx);
        deliver_hook_event_full(down.event.unwrap(), &senders, true, false, true);
        assert!(nrx.try_recv().is_err(), "录制中 Down 不得触发宏");
        assert!(rrx.try_recv().is_err());
        assert_eq!(rec_rx.try_recv().unwrap().kind, HookEventKind::MouseDown);

        deliver_hook_event_full(up.event.unwrap(), &senders, true, false, true);
        assert!(nrx.try_recv().is_err());
        assert_eq!(rrx.try_recv().unwrap().kind, HookEventKind::MouseUp);
        assert_eq!(rec_rx.try_recv().unwrap().kind, HookEventKind::MouseUp);

        // 有界录制通道满：try_send 失败不阻塞，累加溢出计数
        deliver_hook_event_full(down.event.unwrap(), &senders, true, false, true);
        deliver_hook_event_full(down.event.unwrap(), &senders, true, false, true);
        assert_eq!(senders.record_overflow_count(), 1);
        assert_eq!(rec_rx.try_recv().unwrap().kind, HookEventKind::MouseDown);

        // 未录制（recording_active=false）时不向录制通道投递（空闲零唤醒）
        deliver_hook_event_full(down.event.unwrap(), &senders, false, false, false);
        assert!(rec_rx.try_recv().is_err());
        assert!(nrx.try_recv().is_ok(), "非录制时恢复正常 normal 路由");
    }

    #[test]
    #[ignore = "真机交互测试：需阶段 3 人工 UAT 手动执行"]
    fn manual_hook_install_and_immediate_clean_stop() {
        let routing = Arc::new(ArcSwap::from(Arc::new(base_routing(false))));
        let (ntx, _nrx) = bounded(64);
        let (rtx, _rrx) = bounded(64);
        let (stx, _srx) = bounded(64);
        let senders = HookSenderSet::new(ntx, rtx, stx);
        let handle = HookHandle::start(routing, senders, IdentForegroundGate::new()).unwrap();
        assert!(handle.is_alive());
        assert!(handle.last_heartbeat_micros() > 0);
        std::thread::sleep(Duration::from_millis(50));
        let heartbeat_after = handle.last_heartbeat_micros();
        handle.clear_suppression();
        handle.set_self_test_enabled(false);
        handle.stop();
        assert!(heartbeat_after > 0);
    }
}
