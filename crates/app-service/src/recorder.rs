//! 按键录制器核心（阶段 3 V1.1-4 + 验收修复）：纯状态机，输入为归一化 `HookEvent`，不依赖 OS 钩子，便于单测。
//!
//! 规则：
//! - 开始录制先进入 3 秒可取消倒计时（`COUNTDOWN_MS`），倒计时期间不录制任何普通事件，但仍跟踪
//!   修饰键按下/抬起状态并识别全局停止/急停热键（倒计时中按停止/急停热键直接结束倒计时且无可保存结果）；
//! - 忽略注入/自身注入事件（计入 `injected`）；忽略未配对抬起（`unmatched_up`）；本软件自身窗口处于前台时
//!   的点击（如点击「停止录制」按钮）计入 `self_window` 不录入（切到目标应用后正常录制）；
//! - 键盘：短按且无按键重叠 → `key_tap`；按住超过 500ms 或与其它按键重叠（组合键如 Shift+A、Ctrl+C）→
//!   按真实时间顺序生成 `key_down` / 延迟 / `key_up`，回放时修饰键效果保持；
//! - 鼠标：短按（≤500ms）→ `mouse_click { hold_ms }` 且 holdMs 钳制到 `[10, 500]`；长按（>500ms）→
//!   `mouse_down` + 延迟 + `mouse_up`（左右中/X1/X2 同理）；
//! - 滚轮：生成 `mouse_wheel_vertical { clicks: ±N }`（横向滚轮当前版本未采集，见文档说明）；
//! - 全局停止热键 `Ctrl+Alt+Shift+F11`（`RecorderHotkeyAction::Stop`）与急停热键 `Ctrl+Alt+Shift+F12`
//!   （`Cancel`）以及总开关 `Ctrl+Alt+M` 不进入录制结果；前两者通过 `take_hotkey_action` 通知宿主；
//! - 内置忽略系统组合热键（Alt+Tab、Alt+F4、Alt+Esc、Ctrl+Shift+Esc、Ctrl+Alt+Del、Win 组合）以及
//!   可配置的额外忽略键名（`ignored_keys`）；
//! - 相邻相同短按且空闲间隔 ≤ `merge_gap_ms` 合并为 `RepeatTimes { count, steps: [tap] }`（仅限短按
//!   且无按键重叠的连击；存在重叠或长按的按键不合并，按各自真实时间生成 `key_down`/延迟/`key_up`）；
//! - 动作间空闲间隔生成 `DelayMs`（上限 600,000ms，截断时写入 Warning）；达到最大时长或最大动作数自动停止并
//!   标记 `truncated`（最大时长由 `tick`/`state(now)` 驱动，即使没有新事件也会自动停止）；
//! - 未检测到抬起的按下在结束/停止时不生成卡键（丢弃并警告，计入 `unmatched_down`）。

use std::collections::{BTreeMap, HashMap, HashSet};

use core_types::error_codes as codes;
use core_types::keys::{key_info_by_name, key_info_by_vk};
use core_types::{
    Diagnostic, HookEvent, HookEventKind, IrNode, IrProgram, KeyRef, MacroMouseButton,
    PhysicalMouseButton, RecordingOptionsDto, RecordingPhaseDto, RecordingStateDto,
    RecordingSummaryDto,
};

pub const DEFAULT_MERGE_GAP_MS: u32 = 30;
pub const DEFAULT_MAX_DURATION_MS: u32 = 600_000;
pub const DEFAULT_MAX_ACTIONS: u32 = 5_000;
pub const MAX_MERGE_GAP_MS: u32 = 200;
pub const MIN_MAX_DURATION_MS: u32 = 1_000;
pub const MAX_MAX_DURATION_MS: u32 = 3_600_000;
pub const MAX_MAX_ACTIONS: u32 = 20_000;
/// 开始录制前的可取消倒计时（毫秒）。
pub const COUNTDOWN_MS: u32 = 3_000;
/// 全局停止录制热键展示文本（默认 `Ctrl+Alt+Shift+F11`，不与急停 `Ctrl+Alt+Shift+F12`/总开关 `Ctrl+Alt+M` 冲突）。
pub const STOP_HOTKEY_LABEL: &str = "Ctrl+Alt+Shift+F11";
/// 长按阈值：超过该时长（或存在按键重叠）的键盘按下/抬起生成 `key_down`/`key_up`。
pub const LONG_PRESS_THRESHOLD_MS: u32 = 500;
/// 鼠标短按 `holdMs` 允许范围（短按 `mouse_click` 钳制到该区间；超过上限走 `mouse_down`/`mouse_up`）。
pub const MOUSE_SHORT_HOLD_MIN_MS: u32 = 10;
pub const MOUSE_SHORT_HOLD_MAX_MS: u32 = 500;
const MAX_HOLD_MS: u32 = 10_000;
const MAX_DELAY_NODE_MS: u32 = 600_000;
const MAX_WARNINGS: usize = 100;

const VK_F11: u16 = 0x7A;
const VK_F12: u16 = 0x7B;
const VK_M: u16 = 0x4D;

/// 录制期间由热键触发的控制动作（宿主据此停止或取消录制）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderHotkeyAction {
    /// 全局停止热键（默认 `Ctrl+Alt+Shift+F11`）：停止录制并保留当前结果供保存。
    Stop,
    /// 急停热键（`Ctrl+Alt+Shift+F12`）：取消录制并丢弃半截结果。
    Cancel,
}

#[derive(Debug, Clone)]
pub struct RecorderOptions {
    pub merge_gap_ms: u32,
    pub max_duration_ms: u32,
    pub max_actions: u32,
    pub ignored_vks: HashSet<u16>,
    /// 开始前倒计时毫秒数（生产固定 3000；单测可设 0 跳过倒计时）。
    pub countdown_ms: u32,
}

impl Default for RecorderOptions {
    fn default() -> Self {
        Self {
            merge_gap_ms: DEFAULT_MERGE_GAP_MS,
            max_duration_ms: DEFAULT_MAX_DURATION_MS,
            max_actions: DEFAULT_MAX_ACTIONS,
            ignored_vks: HashSet::new(),
            countdown_ms: COUNTDOWN_MS,
        }
    }
}

impl RecorderOptions {
    /// 校验并解析录制选项（缺省使用默认值；非法范围/未知忽略键名报 `CONFIG_SCHEMA_INVALID`）。
    pub fn from_dto(dto: Option<&RecordingOptionsDto>) -> Result<Self, Diagnostic> {
        let merge_gap_ms = dto
            .and_then(|d| d.merge_gap_ms)
            .unwrap_or(DEFAULT_MERGE_GAP_MS);
        if merge_gap_ms > MAX_MERGE_GAP_MS {
            return Err(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!("录制合并间隔 mergeGapMs 必须在 0..={MAX_MERGE_GAP_MS} 范围内"),
            ));
        }
        let max_duration_ms = dto
            .and_then(|d| d.max_duration_ms)
            .unwrap_or(DEFAULT_MAX_DURATION_MS);
        if !(MIN_MAX_DURATION_MS..=MAX_MAX_DURATION_MS).contains(&max_duration_ms) {
            return Err(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "最大录制时长 maxDurationMs 必须在 {MIN_MAX_DURATION_MS}..={MAX_MAX_DURATION_MS} 范围内"
                ),
            ));
        }
        let max_actions = dto
            .and_then(|d| d.max_actions)
            .unwrap_or(DEFAULT_MAX_ACTIONS);
        if !(1..=MAX_MAX_ACTIONS).contains(&max_actions) {
            return Err(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!("最大动作数 maxActions 必须在 1..={MAX_MAX_ACTIONS} 范围内"),
            ));
        }
        let mut ignored_vks = HashSet::new();
        if let Some(names) = dto.and_then(|d| d.ignored_keys.as_ref()) {
            for raw in names {
                let name = raw.trim();
                if name.is_empty() {
                    return Err(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        "ignoredKeys 不能包含空字符串",
                    ));
                }
                let Some(info) = key_info_by_name(name) else {
                    return Err(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        format!("ignoredKeys 包含未知按键名 `{name}`"),
                    ));
                };
                ignored_vks.insert(info.vk);
            }
        }
        Ok(Self {
            merge_gap_ms,
            max_duration_ms,
            max_actions,
            ignored_vks,
            countdown_ms: COUNTDOWN_MS,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Target {
    Key(KeyRef),
    Mouse(MacroMouseButton),
}

#[derive(Debug, Clone)]
enum RecordedAction {
    Key {
        key: KeyRef,
        start_ms: u64,
        end_ms: u64,
        hold_ms: u32,
    },
    Mouse {
        button: MacroMouseButton,
        start_ms: u64,
        end_ms: u64,
        hold_ms: u32,
    },
    Wheel {
        clicks: i32,
        start_ms: u64,
    },
}

impl RecordedAction {
    fn start_ms(&self) -> u64 {
        match self {
            Self::Key { start_ms, .. }
            | Self::Mouse { start_ms, .. }
            | Self::Wheel { start_ms, .. } => *start_ms,
        }
    }

    fn end_ms(&self) -> u64 {
        match self {
            Self::Key { end_ms, .. } | Self::Mouse { end_ms, .. } => *end_ms,
            Self::Wheel { start_ms, .. } => *start_ms,
        }
    }

    /// 短按（可用单个 tap 节点表达）：键盘短按且无重叠 / 鼠标 ≤ 500ms。
    fn is_short_tap(&self) -> bool {
        match self {
            Self::Key { hold_ms, .. } => *hold_ms <= LONG_PRESS_THRESHOLD_MS,
            Self::Mouse { hold_ms, .. } => *hold_ms <= MOUSE_SHORT_HOLD_MAX_MS,
            Self::Wheel { .. } => false,
        }
    }

    fn tap_target(&self) -> Option<Target> {
        match self {
            Self::Key { key, .. } => Some(Target::Key(key.clone())),
            Self::Mouse { button, .. } => Some(Target::Mouse(*button)),
            Self::Wheel { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PendingId {
    Key {
        vk: u16,
        scan_code: u16,
        extended: bool,
    },
    Mouse(MacroMouseButton),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    CountingDown { end_ms: u64 },
    Recording,
    Stopped,
}

struct TimedNode {
    time_ms: u64,
    end_ms: u64,
    /// 同一毫秒内的排序优先级：0 = 抬起（release），1 = 按下/tap/滚轮。
    priority: u8,
    seq: usize,
    node: IrNode,
}

pub struct Recorder {
    phase: Phase,
    options: RecorderOptions,
    start_ms: u64,
    last_event_ms: u64,
    pending: HashMap<PendingId, u64>,
    pressed_vks: HashSet<u16>,
    ignored_down: HashSet<u16>,
    actions: Vec<RecordedAction>,
    ignored_breakdown: BTreeMap<String, u32>,
    ignored_keys: Vec<KeyRef>,
    ignored_mouse_buttons: Vec<MacroMouseButton>,
    warnings: Vec<String>,
    truncated: bool,
    program: Option<IrProgram>,
    summary: Option<RecordingSummaryDto>,
    hotkey_action: Option<RecorderHotkeyAction>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

fn is_modifier_vk(vk: u16) -> bool {
    matches!(vk, 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5 | 0x5B | 0x5C)
}

fn is_win_vk(vk: u16) -> bool {
    matches!(vk, 0x5B | 0x5C)
}

fn recorded_key_ref(vk: u16, scan_code: u16, extended: bool) -> KeyRef {
    if let Some(info) = key_info_by_vk(vk) {
        if info.scan_code == scan_code || scan_code == 0 {
            return KeyRef::Named {
                name: info.canonical.to_string(),
            };
        }
    }
    if (1..=255).contains(&scan_code) {
        KeyRef::ScanCode {
            code: scan_code,
            extended,
        }
    } else {
        KeyRef::VirtualKey { code: vk }
    }
}

fn mouse_button_to_macro(button: PhysicalMouseButton) -> MacroMouseButton {
    match button {
        PhysicalMouseButton::Left => MacroMouseButton::Left,
        PhysicalMouseButton::Middle => MacroMouseButton::Middle,
        PhysicalMouseButton::Right => MacroMouseButton::Right,
        PhysicalMouseButton::X1 => MacroMouseButton::X1,
        PhysicalMouseButton::X2 => MacroMouseButton::X2,
    }
}

fn empty_summary(options: &RecorderOptions) -> RecordingSummaryDto {
    RecordingSummaryDto {
        duration_ms: 0,
        action_count: 0,
        ignored_count: 0,
        ignored_breakdown: BTreeMap::new(),
        ignored_keys: Vec::new(),
        ignored_mouse_buttons: Vec::new(),
        warnings: Vec::new(),
        truncated: false,
        merge_gap_ms: options.merge_gap_ms,
        max_duration_ms: options.max_duration_ms,
        max_actions: options.max_actions,
    }
}

/// 判断是否命中内置忽略的系统组合热键；返回 Some(分类名) 表示忽略。
fn system_hotkey_category(vk: u16, pressed: &HashSet<u16>) -> Option<&'static str> {
    let alt = pressed.contains(&0xA4) || pressed.contains(&0xA5);
    let ctrl = pressed.contains(&0xA2) || pressed.contains(&0xA3);
    let shift = pressed.contains(&0xA0) || pressed.contains(&0xA1);
    let win = pressed.contains(&0x5B) || pressed.contains(&0x5C);
    if is_win_vk(vk) || win {
        return Some("win_combo");
    }
    if alt && matches!(vk, 0x09 | 0x73 | 0x1B) {
        return Some("alt_combo");
    }
    if ctrl && shift && vk == 0x1B {
        return Some("ctrl_shift_esc");
    }
    if ctrl && alt && vk == 0x2E {
        return Some("ctrl_alt_del");
    }
    None
}

/// 录制器自身使用的全局热键（停止/急停/总开关）：命中时忽略整个组合且不进入录制结果。
/// 返回 `Some(Some(action))` 表示需要通知宿主停止/取消录制；`Some(None)` 表示仅忽略不通知。
fn control_hotkey(vk: u16, pressed: &HashSet<u16>) -> Option<Option<RecorderHotkeyAction>> {
    let ctrl = pressed.contains(&0xA2) || pressed.contains(&0xA3);
    let alt = pressed.contains(&0xA4) || pressed.contains(&0xA5);
    let shift = pressed.contains(&0xA0) || pressed.contains(&0xA1);
    if ctrl && alt && shift && vk == VK_F11 {
        return Some(Some(RecorderHotkeyAction::Stop));
    }
    if ctrl && alt && shift && vk == VK_F12 {
        return Some(Some(RecorderHotkeyAction::Cancel));
    }
    if ctrl && alt && !shift && vk == VK_M {
        return Some(None);
    }
    None
}

/// 滚轮增量（Windows 每格 ±120）换算为垂直滚轮格数（至少 1 格，符号保留）。
fn wheel_clicks(delta: i32) -> i32 {
    if delta == 0 {
        return 0;
    }
    let notches = ((delta.abs() + 60) / 120).max(1);
    if delta > 0 {
        notches
    } else {
        -notches
    }
}

impl Recorder {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            options: RecorderOptions::default(),
            start_ms: 0,
            last_event_ms: 0,
            pending: HashMap::new(),
            pressed_vks: HashSet::new(),
            ignored_down: HashSet::new(),
            actions: Vec::new(),
            ignored_breakdown: BTreeMap::new(),
            ignored_keys: Vec::new(),
            ignored_mouse_buttons: Vec::new(),
            warnings: Vec::new(),
            truncated: false,
            program: None,
            summary: None,
            hotkey_action: None,
        }
    }

    /// 当前是否处于录制阶段（`phase == recording`；倒计时期间为 false）。
    #[cfg(test)]
    pub fn is_recording(&self) -> bool {
        self.phase == Phase::Recording
    }

    /// 是否处于倒计时或录制中（此时禁止再次开始录制）。
    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::CountingDown { .. } | Phase::Recording)
    }

    pub fn has_savable_recording(&self) -> bool {
        self.phase == Phase::Stopped
            && self
                .summary
                .as_ref()
                .map(|s| s.action_count > 0)
                .unwrap_or(false)
    }

    /// 当前阶段 DTO。
    pub fn phase_dto(&self) -> RecordingPhaseDto {
        match self.phase {
            Phase::Idle => RecordingPhaseDto::Idle,
            Phase::CountingDown { .. } => RecordingPhaseDto::CountingDown,
            Phase::Recording => RecordingPhaseDto::Recording,
            Phase::Stopped => RecordingPhaseDto::Stopped,
        }
    }

    fn reset_buffers(&mut self) {
        self.start_ms = 0;
        self.last_event_ms = 0;
        self.pending.clear();
        self.pressed_vks.clear();
        self.ignored_down.clear();
        self.actions.clear();
        self.ignored_breakdown.clear();
        self.ignored_keys.clear();
        self.ignored_mouse_buttons.clear();
        self.warnings.clear();
        self.truncated = false;
        self.program = None;
        self.summary = None;
        self.hotkey_action = None;
    }

    /// 开始录制：进入可取消倒计时（`countdown_ms`，默认 3000ms），倒计时结束后才真正采集事件。
    pub fn start(&mut self, now_ms: u64, options: RecorderOptions) {
        self.options = options;
        self.reset_buffers();
        let countdown = u64::from(self.options.countdown_ms);
        self.phase = Phase::CountingDown {
            end_ms: now_ms.saturating_add(countdown),
        };
    }

    /// 时间推进：倒计时结束自动进入录制阶段；录制达到最大时长自动停止（无需等待新事件）。
    pub fn tick(&mut self, now_ms: u64) {
        if let Phase::CountingDown { end_ms } = self.phase {
            if now_ms >= end_ms {
                self.phase = Phase::Recording;
                self.start_ms = end_ms;
                self.last_event_ms = end_ms;
            }
        }
        if self.phase == Phase::Recording {
            let elapsed = now_ms.saturating_sub(self.start_ms);
            if elapsed >= u64::from(self.options.max_duration_ms) {
                self.push_warning(format!(
                    "达到最大录制时长上限 {} ms，已自动停止录制",
                    self.options.max_duration_ms
                ));
                let end = self
                    .start_ms
                    .saturating_add(u64::from(self.options.max_duration_ms));
                self.finalize(end, true);
            }
        }
    }

    fn bump_ignored(&mut self, category: &str, count: u32) {
        let entry = self
            .ignored_breakdown
            .entry(category.to_string())
            .or_insert(0);
        *entry = entry.saturating_add(count);
    }

    fn push_warning(&mut self, message: String) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(message);
        }
    }

    fn record_ignored_key(&mut self, key: KeyRef) {
        if !self.ignored_keys.contains(&key) {
            self.ignored_keys.push(key);
        }
    }

    fn record_ignored_button(&mut self, button: MacroMouseButton) {
        if !self.ignored_mouse_buttons.contains(&button) {
            self.ignored_mouse_buttons.push(button);
        }
    }

    /// 通道溢出通知（由宿主在读取钩子溢出计数后调用）：记录丢弃计数与 Warning。
    pub fn note_channel_overflow(&mut self, dropped: u32) {
        if dropped == 0 {
            return;
        }
        if self.is_active() {
            self.bump_ignored("overflow", dropped);
            self.push_warning(format!(
                "录制事件通道已满，丢弃 {dropped} 个事件（录制仍在继续，结果可能缺少部分动作）"
            ));
        }
    }

    fn add_action(&mut self, action: RecordedAction, ts_ms: u64) {
        self.actions.push(action);
        if self.actions.len() as u32 >= self.options.max_actions {
            self.push_warning(format!(
                "达到最大动作数上限 {}，已自动停止录制",
                self.options.max_actions
            ));
            self.finalize(ts_ms, true);
        }
    }

    fn clamp_hold(&mut self, raw_ms: u64, label: &str) -> u32 {
        if raw_ms > u64::from(MAX_HOLD_MS) {
            self.push_warning(format!(
                "{label} 按住时长 {raw_ms} ms 超过 {MAX_HOLD_MS} ms，已截断为 {MAX_HOLD_MS} ms"
            ));
            MAX_HOLD_MS
        } else {
            raw_ms as u32
        }
    }

    /// 忽略一个组合热键：主键与当前按下的修饰键都记入 ignored_down 并从 pending 移除，避免残留单键。
    fn discard_combo(&mut self, vk: u16, scan_code: u16, extended: bool, category: &str) {
        self.ignored_down.insert(vk);
        let key = recorded_key_ref(vk, scan_code, extended);
        self.record_ignored_key(key);
        self.bump_ignored(category, 1);
        let modifiers: Vec<u16> = self
            .pressed_vks
            .iter()
            .copied()
            .filter(|v| is_modifier_vk(*v))
            .collect();
        for mvk in modifiers {
            self.ignored_down.insert(mvk);
            self.pending
                .retain(|id, _| !matches!(id, PendingId::Key { vk: k, .. } if *k == mvk));
            if mvk != vk {
                self.record_ignored_key(KeyRef::virtual_key(mvk));
                self.bump_ignored(category, 1);
            }
        }
    }

    /// 取出并清除宿主热键动作（停止/急停），由录制线程在每批事件后检查。
    pub fn take_hotkey_action(&mut self) -> Option<RecorderHotkeyAction> {
        self.hotkey_action.take()
    }

    /// 输入一个钩子事件（测试入口：不区分自身窗口）。
    #[cfg(test)]
    pub fn on_hook_event(&mut self, ev: &HookEvent) {
        self.on_hook_event_ex(ev, false);
    }

    /// 倒计时阶段事件处理：普通事件一律不录入（也不计入 ignored 统计），但跟踪修饰键按下/抬起
    /// 状态（供进入 Recording 后识别「先按住修饰键、后按 F11/F12」的热键顺序），并识别停止/急停热键。
    fn on_countdown_event(&mut self, ev: &HookEvent, _own_window: bool) {
        if ev.is_injected() || ev.is_self_injected() {
            return;
        }
        match ev.kind {
            HookEventKind::KeyDown => {
                let vk = ev.code;
                if let Some(control) = control_hotkey(vk, &self.pressed_vks) {
                    if let Some(action) = control {
                        match action {
                            RecorderHotkeyAction::Stop => {
                                // 倒计时中按停止热键：结束倒计时为「已停止且无可保存结果」，不进入 Recording。
                                self.finish_countdown_without_result();
                            }
                            RecorderHotkeyAction::Cancel => {
                                // 倒计时中按急停热键：取消倒计时回到空闲。
                                self.cancel();
                            }
                        }
                        self.hotkey_action = Some(action);
                    }
                    return;
                }
                if is_modifier_vk(vk) {
                    self.pressed_vks.insert(vk);
                }
            }
            HookEventKind::KeyUp => {
                let vk = ev.code;
                if is_modifier_vk(vk) {
                    self.pressed_vks.remove(&vk);
                }
            }
            _ => {}
        }
    }

    /// 输入一个钩子事件。`own_window=true` 表示本软件自身窗口当前处于前台：
    /// 普通点击/按键不录入（避免「停止录制」按钮点击进入结果），但全局停止/急停热键仍会被识别。
    /// 倒计时阶段通过 `on_countdown_event` 仅处理修饰键跟踪与停止/急停热键。
    pub fn on_hook_event_ex(&mut self, ev: &HookEvent, own_window: bool) {
        match self.phase {
            Phase::Recording => {}
            Phase::CountingDown { .. } => {
                self.on_countdown_event(ev, own_window);
                return;
            }
            Phase::Idle | Phase::Stopped => return,
        }
        if ev.is_injected() || ev.is_self_injected() {
            self.bump_ignored("injected", 1);
            return;
        }
        let ts_ms = ev.timestamp_micros / 1_000;
        let elapsed = ts_ms.saturating_sub(self.start_ms);
        if elapsed > u64::from(self.options.max_duration_ms) {
            self.push_warning(format!(
                "达到最大录制时长上限 {} ms，已自动停止录制",
                self.options.max_duration_ms
            ));
            let end = self
                .start_ms
                .saturating_add(u64::from(self.options.max_duration_ms));
            self.finalize(end, true);
            return;
        }
        self.last_event_ms = self.last_event_ms.max(ts_ms);

        match ev.kind {
            HookEventKind::KeyDown => {
                let vk = ev.code;
                self.pressed_vks.insert(vk);
                if let Some(control) = control_hotkey(vk, &self.pressed_vks) {
                    self.discard_combo(vk, ev.scan_code, ev.is_extended(), "app_hotkey");
                    if let Some(action) = control {
                        self.hotkey_action = Some(action);
                    }
                    return;
                }
                if own_window {
                    self.ignored_down.insert(vk);
                    self.bump_ignored("self_window", 1);
                    return;
                }
                if self.options.ignored_vks.contains(&vk) {
                    self.ignored_down.insert(vk);
                    let key = recorded_key_ref(vk, ev.scan_code, ev.is_extended());
                    self.record_ignored_key(key);
                    self.bump_ignored("ignored_key", 1);
                    return;
                }
                if let Some(category) = system_hotkey_category(vk, &self.pressed_vks) {
                    self.discard_combo(vk, ev.scan_code, ev.is_extended(), category);
                    return;
                }
                let id = PendingId::Key {
                    vk,
                    scan_code: ev.scan_code,
                    extended: ev.is_extended(),
                };
                self.pending.entry(id).or_insert(ts_ms);
            }
            HookEventKind::KeyUp => {
                let vk = ev.code;
                self.pressed_vks.remove(&vk);
                if self.ignored_down.remove(&vk) {
                    return;
                }
                if own_window {
                    self.bump_ignored("self_window", 1);
                    return;
                }
                let key_id = PendingId::Key {
                    vk,
                    scan_code: ev.scan_code,
                    extended: ev.is_extended(),
                };
                let found = if self.pending.contains_key(&key_id) {
                    self.pending.remove(&key_id).map(|t| (key_id, t))
                } else {
                    let alt = self
                        .pending
                        .keys()
                        .find(|id| matches!(id, PendingId::Key { vk: k, .. } if *k == vk))
                        .copied();
                    alt.and_then(|id| self.pending.remove(&id).map(|t| (id, t)))
                };
                let Some((id, press_ms)) = found else {
                    self.bump_ignored("unmatched_up", 1);
                    let key = recorded_key_ref(vk, ev.scan_code, ev.is_extended());
                    self.record_ignored_key(key.clone());
                    self.push_warning(format!(
                        "检测到未配对的抬起事件（{}），已忽略",
                        core_types::display_key(&key)
                    ));
                    return;
                };
                let PendingId::Key {
                    vk,
                    scan_code,
                    extended,
                } = id
                else {
                    return;
                };
                let key = recorded_key_ref(vk, scan_code, extended);
                let label = format!("按键 {}", core_types::display_key(&key));
                let hold_ms = self.clamp_hold(ts_ms.saturating_sub(press_ms), &label);
                self.add_action(
                    RecordedAction::Key {
                        key,
                        start_ms: press_ms,
                        end_ms: press_ms.saturating_add(u64::from(hold_ms)),
                        hold_ms,
                    },
                    ts_ms,
                );
            }
            HookEventKind::MouseDown => {
                if own_window {
                    self.bump_ignored("self_window", 1);
                    return;
                }
                if let Some(button) = ev.mouse_button_from_code() {
                    let button = mouse_button_to_macro(button);
                    self.pending
                        .entry(PendingId::Mouse(button))
                        .or_insert(ts_ms);
                }
            }
            HookEventKind::MouseUp => {
                if own_window {
                    self.bump_ignored("self_window", 1);
                    return;
                }
                if let Some(button) = ev.mouse_button_from_code() {
                    let button = mouse_button_to_macro(button);
                    let Some(press_ms) = self.pending.remove(&PendingId::Mouse(button)) else {
                        self.bump_ignored("unmatched_up", 1);
                        self.record_ignored_button(button);
                        self.push_warning(format!(
                            "检测到未配对的鼠标抬起事件（{}），已忽略",
                            button.as_str()
                        ));
                        return;
                    };
                    let hold_ms = self.clamp_hold(ts_ms.saturating_sub(press_ms), button.as_str());
                    self.add_action(
                        RecordedAction::Mouse {
                            button,
                            start_ms: press_ms,
                            end_ms: press_ms.saturating_add(u64::from(hold_ms)),
                            hold_ms,
                        },
                        ts_ms,
                    );
                }
            }
            HookEventKind::Wheel => {
                if own_window {
                    self.bump_ignored("self_window", 1);
                    return;
                }
                let clicks = wheel_clicks(ev.extra_data);
                if clicks != 0 {
                    self.add_action(
                        RecordedAction::Wheel {
                            clicks,
                            start_ms: ts_ms,
                        },
                        ts_ms,
                    );
                }
            }
        }
    }

    /// 键盘按键区间是否与其它按键重叠（组合键判定；只比较键盘动作）。
    fn key_overlaps(actions: &[RecordedAction], index: usize) -> bool {
        let RecordedAction::Key {
            start_ms: a_start,
            end_ms: a_end,
            ..
        } = &actions[index]
        else {
            return false;
        };
        actions.iter().enumerate().any(|(j, other)| {
            if j == index {
                return false;
            }
            match other {
                RecordedAction::Key {
                    start_ms: b_start,
                    end_ms: b_end,
                    ..
                } => *a_start < *b_end && *b_start < *a_end,
                _ => false,
            }
        })
    }

    fn finalize(&mut self, end_ms: u64, truncated: bool) {
        self.truncated = truncated;
        let pending_keys: Vec<PendingId> = self.pending.keys().copied().collect();
        for id in pending_keys {
            let (label, ignored_key, ignored_button) = match id {
                PendingId::Key {
                    vk,
                    scan_code,
                    extended,
                } => {
                    let k = recorded_key_ref(vk, scan_code, extended);
                    (
                        format!("按键 {}", core_types::display_key(&k)),
                        Some(k),
                        None,
                    )
                }
                PendingId::Mouse(b) => (format!("鼠标 {}", b.as_str()), None, Some(b)),
            };
            self.bump_ignored("unmatched_down", 1);
            if let Some(k) = ignored_key {
                self.record_ignored_key(k);
            }
            if let Some(b) = ignored_button {
                self.record_ignored_button(b);
            }
            self.push_warning(format!(
                "{label} 在录制结束前未检测到抬起，已忽略（不生成卡键）"
            ));
        }
        self.pending.clear();
        self.pressed_vks.clear();
        self.ignored_down.clear();

        let end_ms = end_ms.max(self.last_event_ms);
        let duration_ms = end_ms.saturating_sub(self.start_ms);

        let mut actions = self.actions.clone();
        actions.sort_by_key(|a| (a.start_ms(), a.end_ms()));
        let key_overlap: Vec<bool> = (0..actions.len())
            .map(|i| Recorder::key_overlaps(&actions, i))
            .collect();

        // 相邻同目标短按（间隔 ≤ merge_gap_ms）合并为 RepeatTimes；仅限组内所有动作都是
        // 短按且无按键重叠（`!key_overlap`），存在重叠/长按的按键不合并以保留全部动作与时间。
        let mut units: Vec<(usize, u32, u64)> = Vec::new();
        let mut idx = 0usize;
        while idx < actions.len() {
            let first = &actions[idx];
            let mut count: u32 = 1;
            let mut group_last_end = first.end_ms();
            if first.is_short_tap() && !key_overlap[idx] {
                let target = first.tap_target();
                let mut j = idx + 1;
                while j < actions.len() {
                    let next = &actions[j];
                    if !next.is_short_tap() || next.tap_target() != target || key_overlap[j] {
                        break;
                    }
                    let gap = next.start_ms().saturating_sub(group_last_end);
                    if gap <= u64::from(self.options.merge_gap_ms) {
                        count = count.saturating_add(1);
                        group_last_end = group_last_end.max(next.end_ms());
                        j += 1;
                    } else {
                        break;
                    }
                }
                units.push((idx, count, group_last_end));
                idx = j;
            } else {
                units.push((idx, 1, group_last_end));
                idx += 1;
            }
        }

        let mut items: Vec<TimedNode> = Vec::new();
        let mut seq = 0usize;
        let mut push_item = |time_ms: u64, end_ms: u64, priority: u8, node: IrNode| {
            items.push(TimedNode {
                time_ms,
                end_ms,
                priority,
                seq,
                node,
            });
            seq += 1;
        };
        for (action_idx, count, group_end) in units {
            let action = &actions[action_idx];
            match action {
                RecordedAction::Wheel { clicks, start_ms } => {
                    push_item(
                        *start_ms,
                        *start_ms,
                        1,
                        IrNode::MouseWheelVertical { clicks: *clicks },
                    );
                }
                RecordedAction::Mouse {
                    button,
                    start_ms,
                    end_ms,
                    hold_ms,
                } => {
                    if *hold_ms > MOUSE_SHORT_HOLD_MAX_MS {
                        push_item(
                            *start_ms,
                            *start_ms,
                            1,
                            IrNode::MouseDown { button: *button },
                        );
                        push_item(*end_ms, *end_ms, 0, IrNode::MouseUp { button: *button });
                    } else {
                        let clamped =
                            (*hold_ms).clamp(MOUSE_SHORT_HOLD_MIN_MS, MOUSE_SHORT_HOLD_MAX_MS);
                        let node = IrNode::MouseClick {
                            button: *button,
                            hold_ms: Some(clamped),
                        };
                        if count > 1 {
                            push_item(
                                *start_ms,
                                group_end,
                                1,
                                IrNode::RepeatTimes {
                                    count,
                                    steps: vec![node],
                                },
                            );
                        } else {
                            push_item(
                                *start_ms,
                                start_ms.saturating_add(u64::from(clamped)),
                                1,
                                node,
                            );
                        }
                    }
                }
                RecordedAction::Key {
                    key,
                    start_ms,
                    end_ms,
                    hold_ms,
                } => {
                    let long_or_overlap =
                        *hold_ms > LONG_PRESS_THRESHOLD_MS || key_overlap[action_idx];
                    if long_or_overlap {
                        push_item(
                            *start_ms,
                            *start_ms,
                            1,
                            IrNode::KeyDown { key: key.clone() },
                        );
                        push_item(*end_ms, *end_ms, 0, IrNode::KeyUp { key: key.clone() });
                    } else {
                        let node = IrNode::KeyTap {
                            key: key.clone(),
                            hold_ms: Some(*hold_ms),
                        };
                        if count > 1 {
                            push_item(
                                *start_ms,
                                group_end,
                                1,
                                IrNode::RepeatTimes {
                                    count,
                                    steps: vec![node],
                                },
                            );
                        } else {
                            push_item(
                                *start_ms,
                                start_ms.saturating_add(u64::from(*hold_ms)),
                                1,
                                node,
                            );
                        }
                    }
                }
            }
        }
        items.sort_by_key(|i| (i.time_ms, i.priority, i.seq));

        let mut steps: Vec<IrNode> = Vec::new();
        if let Some(first) = items.first() {
            let mut cursor = first.time_ms;
            let mut delay_truncated = false;
            for item in &items {
                if item.time_ms > cursor {
                    let delay = item.time_ms - cursor;
                    if delay > u64::from(MAX_DELAY_NODE_MS) {
                        if !delay_truncated {
                            delay_truncated = true;
                            self.push_warning(format!(
                                "动作间空闲延迟 {delay} ms 超过 {MAX_DELAY_NODE_MS} ms 上限，已截断"
                            ));
                        }
                        steps.push(IrNode::DelayMs {
                            ms: MAX_DELAY_NODE_MS,
                        });
                    } else {
                        steps.push(IrNode::DelayMs { ms: delay as u32 });
                    }
                }
                steps.push(item.node.clone());
                cursor = cursor.max(item.end_ms).max(item.time_ms);
            }
        }

        let action_count = actions.len() as u32;
        let ignored_count: u32 = self.ignored_breakdown.values().sum();
        let summary = RecordingSummaryDto {
            duration_ms,
            action_count,
            ignored_count,
            ignored_breakdown: self.ignored_breakdown.clone(),
            ignored_keys: self.ignored_keys.clone(),
            ignored_mouse_buttons: self.ignored_mouse_buttons.clone(),
            warnings: self.warnings.clone(),
            truncated: self.truncated,
            merge_gap_ms: self.options.merge_gap_ms,
            max_duration_ms: self.options.max_duration_ms,
            max_actions: self.options.max_actions,
        };
        self.program = Some(IrProgram::sequence(steps));
        self.summary = Some(summary);
        self.last_event_ms = end_ms;
        self.phase = Phase::Stopped;
    }

    /// 倒计时阶段结束且不产生可保存结果：清空缓冲并进入 `Stopped`（空摘要、空 IR）。
    fn finish_countdown_without_result(&mut self) {
        self.reset_buffers();
        let summary = empty_summary(&self.options);
        self.summary = Some(summary);
        self.program = Some(IrProgram::sequence(Vec::new()));
        self.phase = Phase::Stopped;
    }

    /// 停止录制并返回摘要；未开始录制返回 `CONFIG_SCHEMA_INVALID`。
    /// 倒计时阶段停止视为取消倒计时：不产生可保存的录制结果（返回 0 动作摘要）。
    pub fn stop(&mut self, now_ms: u64) -> Result<RecordingSummaryDto, Diagnostic> {
        match self.phase {
            Phase::Idle => Err(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "当前没有进行中的按键录制",
            )),
            Phase::CountingDown { .. } => {
                self.finish_countdown_without_result();
                Ok(self
                    .summary
                    .clone()
                    .unwrap_or_else(|| empty_summary(&self.options)))
            }
            Phase::Recording => {
                self.finalize(now_ms.max(self.last_event_ms), false);
                Ok(self
                    .summary
                    .clone()
                    .unwrap_or_else(|| empty_summary(&self.options)))
            }
            Phase::Stopped => Ok(self
                .summary
                .clone()
                .unwrap_or_else(|| empty_summary(&self.options))),
        }
    }

    /// 取消录制/倒计时：丢弃全部缓冲与结果并回到空闲（不产生可保存录制）。
    pub fn cancel(&mut self) {
        self.reset_buffers();
        self.phase = Phase::Idle;
    }

    /// 实时状态快照（内部推进倒计时/最大时长自动停止，确保无事件也能自动转换阶段）。
    pub fn state(&mut self, now_ms: u64) -> RecordingStateDto {
        self.tick(now_ms);
        let recording = self.phase == Phase::Recording;
        let counting_down = matches!(self.phase, Phase::CountingDown { .. });
        let countdown_remaining_ms = match self.phase {
            Phase::CountingDown { end_ms } => {
                end_ms.saturating_sub(now_ms).min(u64::from(u32::MAX)) as u32
            }
            _ => 0,
        };
        let summary = self.summary.as_ref();
        let live = recording || counting_down;
        let elapsed_ms = if recording {
            now_ms.max(self.last_event_ms).saturating_sub(self.start_ms)
        } else if counting_down {
            0
        } else {
            summary.map(|s| s.duration_ms).unwrap_or(0)
        };
        let action_count = if live {
            self.actions.len() as u32
        } else {
            summary.map(|s| s.action_count).unwrap_or(0)
        };
        let ignored_breakdown = if live {
            self.ignored_breakdown.clone()
        } else {
            summary
                .map(|s| s.ignored_breakdown.clone())
                .unwrap_or_default()
        };
        let ignored_count: u32 = ignored_breakdown.values().sum();
        RecordingStateDto {
            phase: self.phase_dto(),
            recording,
            countdown_remaining_ms,
            stop_hotkey: STOP_HOTKEY_LABEL.to_string(),
            has_recording: self.has_savable_recording(),
            elapsed_ms,
            action_count,
            ignored_count,
            ignored_breakdown,
            ignored_keys: if live {
                self.ignored_keys.clone()
            } else {
                summary.map(|s| s.ignored_keys.clone()).unwrap_or_default()
            },
            ignored_mouse_buttons: if live {
                self.ignored_mouse_buttons.clone()
            } else {
                summary
                    .map(|s| s.ignored_mouse_buttons.clone())
                    .unwrap_or_default()
            },
            warnings: if live {
                self.warnings.clone()
            } else {
                summary.map(|s| s.warnings.clone()).unwrap_or_default()
            },
            truncated: if live {
                self.truncated
            } else {
                summary.map(|s| s.truncated).unwrap_or(false)
            },
            merge_gap_ms: self.options.merge_gap_ms,
            max_duration_ms: self.options.max_duration_ms,
            max_actions: self.options.max_actions,
        }
    }

    /// 取出可保存的 IR 与摘要（仅 Stopped 且至少 1 个动作）。
    pub fn take_savable(&self) -> Option<(IrProgram, RecordingSummaryDto)> {
        if !self.has_savable_recording() {
            return None;
        }
        Some((self.program.clone()?, self.summary.clone()?))
    }

    /// 保存成功后清空录制缓冲（回到 Idle）。
    pub fn clear_after_save(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::PhysicalMouseButton;

    fn key_down(vk: u16, scan: u16, ts_ms: u64) -> HookEvent {
        HookEvent::keyboard(vk, scan, true, false, false, false, ts_ms * 1_000)
    }
    fn key_up(vk: u16, scan: u16, ts_ms: u64) -> HookEvent {
        HookEvent::keyboard(vk, scan, false, false, false, false, ts_ms * 1_000)
    }
    fn mouse_down(b: PhysicalMouseButton, ts_ms: u64) -> HookEvent {
        HookEvent::mouse_button(b, true, false, false, ts_ms * 1_000)
    }
    fn mouse_up(b: PhysicalMouseButton, ts_ms: u64) -> HookEvent {
        HookEvent::mouse_button(b, false, false, false, ts_ms * 1_000)
    }
    fn wheel(delta: i32, ts_ms: u64) -> HookEvent {
        HookEvent {
            timestamp_micros: ts_ms * 1_000,
            code: 0,
            scan_code: 0,
            kind: HookEventKind::Wheel,
            flags: 0,
            extra_data: delta,
        }
    }

    /// 测试用：无倒计时选项（倒计时行为由专门测试覆盖）。
    fn fast_options() -> RecorderOptions {
        RecorderOptions {
            countdown_ms: 0,
            ..RecorderOptions::default()
        }
    }

    fn begin(r: &mut Recorder, options: RecorderOptions) {
        begin_at(r, options, 0);
    }

    fn begin_at(r: &mut Recorder, options: RecorderOptions, start_ms: u64) {
        let countdown = u64::from(options.countdown_ms);
        r.start(start_ms, options);
        r.tick(start_ms + countdown);
        assert!(r.is_recording());
    }

    fn steps_of(r: &Recorder) -> Vec<IrNode> {
        let (program, _) = r.take_savable().expect("savable");
        match program.root {
            IrNode::Sequence { steps } => steps,
            other => panic!("root must be sequence: {other:?}"),
        }
    }

    #[test]
    fn countdown_blocks_events_then_auto_records_and_can_be_stopped_or_cancelled() {
        let mut r = Recorder::new();
        r.start(1_000, RecorderOptions::default());
        let st = r.state(1_500);
        assert_eq!(st.phase, RecordingPhaseDto::CountingDown);
        assert!(!st.recording);
        assert_eq!(st.countdown_remaining_ms, 2_500);
        assert_eq!(st.stop_hotkey, "Ctrl+Alt+Shift+F11");

        // 倒计时期间注入事件不得被录制
        r.on_hook_event(&key_down(0x41, 0x1E, 1_600));
        r.on_hook_event(&key_up(0x41, 0x1E, 1_650));
        assert_eq!(r.actions.len(), 0);
        assert_eq!(r.state(1_700).action_count, 0);

        // 倒计时结束自动进入录制
        let st = r.state(4_100);
        assert_eq!(st.phase, RecordingPhaseDto::Recording);
        assert!(st.recording);
        assert_eq!(st.countdown_remaining_ms, 0);
        // 录制开始时刻 = 倒计时结束时刻（4_000）
        r.on_hook_event(&key_down(0x41, 0x1E, 4_100));
        r.on_hook_event(&key_up(0x41, 0x1E, 4_150));
        let summary = r.stop(4_200).unwrap();
        assert_eq!(summary.action_count, 1);
        assert_eq!(summary.duration_ms, 200);

        // 倒计时中停止：取消倒计时，不产生可保存结果
        let mut r2 = Recorder::new();
        r2.start(10_000, RecorderOptions::default());
        let summary = r2.stop(10_500).unwrap();
        assert_eq!(summary.action_count, 0);
        assert!(!r2.has_savable_recording());
        assert!(r2.take_savable().is_none());
        assert_eq!(r2.state(10_600).phase, RecordingPhaseDto::Stopped);
    }

    #[test]
    fn merges_same_adjacent_clicks_into_repeat_times_and_keeps_delays() {
        let mut r = Recorder::new();
        begin_at(&mut r, fast_options(), 1_000);
        // 三次左键快速连点（间隔 10ms ≤ 30ms），随后 200ms 后一次 A 键
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 1_010));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 1_050));
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 1_060));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 1_100));
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 1_110));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 1_150));
        r.on_hook_event(&key_down(0x41, 0x1E, 1_350));
        r.on_hook_event(&key_up(0x41, 0x1E, 1_400));
        let summary = r.stop(1_400).expect("summary");
        assert_eq!(summary.action_count, 4);
        assert_eq!(summary.duration_ms, 400);
        assert_eq!(summary.ignored_count, 0);
        assert!(!summary.truncated);
        let steps = steps_of(&r);
        assert_eq!(steps.len(), 3, "steps={steps:?}");
        assert!(matches!(
            &steps[0],
            IrNode::RepeatTimes { count: 3, steps } if matches!(steps[0], IrNode::MouseClick { button: MacroMouseButton::Left, hold_ms: Some(40) })
        ));
        assert_eq!(steps[1], IrNode::DelayMs { ms: 200 });
        assert_eq!(
            steps[2],
            IrNode::KeyTap {
                key: KeyRef::named("A"),
                hold_ms: Some(50)
            }
        );
    }

    #[test]
    fn ignores_system_hotkeys_config_ignored_keys_injected_and_records_wheel() {
        let opts = RecorderOptions {
            ignored_vks: RecorderOptions::from_dto(Some(&RecordingOptionsDto {
                merge_gap_ms: Some(30),
                max_duration_ms: None,
                max_actions: None,
                ignored_keys: Some(vec!["F8".to_string()]),
            }))
            .unwrap()
            .ignored_vks,
            countdown_ms: 0,
            ..RecorderOptions::default()
        };
        assert!(opts.ignored_vks.contains(&0x77));
        let mut r = Recorder::new();
        begin(&mut r, opts);
        // Alt+Tab 组合：Alt 按下 + Tab 按下/抬起 + Alt 抬起 → 全部忽略且不留 Alt 点击
        r.on_hook_event(&key_down(0xA4, 0x38, 100));
        r.on_hook_event(&key_down(0x09, 0x0F, 110));
        r.on_hook_event(&key_up(0x09, 0x0F, 120));
        r.on_hook_event(&key_up(0xA4, 0x38, 130));
        // 配置忽略的 F8
        r.on_hook_event(&key_down(0x77, 0x42, 200));
        r.on_hook_event(&key_up(0x77, 0x42, 210));
        // 自身注入事件
        let injected = HookEvent::keyboard(0x42, 0x30, true, false, true, false, 300_000);
        r.on_hook_event(&injected);
        r.on_hook_event(&HookEvent::mouse_button(
            PhysicalMouseButton::Left,
            true,
            false,
            true,
            310_000,
        ));
        // 滚轮（不再静默忽略，生成 mouse_wheel_vertical）
        r.on_hook_event(&wheel(-120, 400));
        // 有效按键 B
        r.on_hook_event(&key_down(0x42, 0x30, 500));
        r.on_hook_event(&key_up(0x42, 0x30, 540));
        let summary = r.stop(540).unwrap();
        assert_eq!(summary.action_count, 2);
        let breakdown = &summary.ignored_breakdown;
        assert_eq!(breakdown.get("alt_combo").copied(), Some(2)); // Tab + Alt
        assert_eq!(breakdown.get("ignored_key").copied(), Some(1)); // F8
        assert_eq!(breakdown.get("injected").copied(), Some(2));
        assert_eq!(breakdown.get("wheel").copied(), None);
        assert_eq!(summary.ignored_count, 5);
        assert!(summary.ignored_keys.contains(&KeyRef::named("F8")));
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![
                IrNode::MouseWheelVertical { clicks: -1 },
                IrNode::DelayMs { ms: 100 },
                IrNode::KeyTap {
                    key: KeyRef::named("B"),
                    hold_ms: Some(40)
                },
            ]
        );
    }

    #[test]
    fn unmatched_down_is_dropped_with_warning_and_no_stuck_key() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        r.on_hook_event(&key_down(0x41, 0x1E, 100));
        r.on_hook_event(&key_up(0x41, 0x1E, 150));
        r.on_hook_event(&key_down(0x42, 0x30, 200)); // 未抬起
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Right, 220)); // 未抬起
        let summary = r.stop(300).unwrap();
        assert_eq!(summary.action_count, 1);
        assert_eq!(
            summary.ignored_breakdown.get("unmatched_down").copied(),
            Some(2)
        );
        assert_eq!(summary.warnings.len(), 2);
        assert!(summary.warnings.iter().all(|w| w.contains("未检测到抬起")));
        assert!(summary.ignored_keys.contains(&KeyRef::named("B")));
        assert!(summary
            .ignored_mouse_buttons
            .contains(&MacroMouseButton::Right));
        let steps = steps_of(&r);
        assert_eq!(steps.len(), 1);
    }

    #[test]
    fn max_actions_and_max_duration_auto_stop_with_truncated_flag() {
        let opts = RecorderOptions {
            countdown_ms: 0,
            ..RecorderOptions::from_dto(Some(&RecordingOptionsDto {
                merge_gap_ms: None,
                max_duration_ms: Some(5_000),
                max_actions: Some(2),
                ignored_keys: None,
            }))
            .unwrap()
        };
        let mut r = Recorder::new();
        begin(&mut r, opts);
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 10));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 40));
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 100));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 130));
        assert!(!r.is_recording(), "达到最大动作数应自动停止");
        let state = r.state(200);
        assert!(!state.recording);
        assert!(state.truncated);
        assert!(state.has_recording);
        let summary = r.stop(500).unwrap();
        assert!(summary.truncated);
        assert_eq!(summary.action_count, 2);
        assert!(summary
            .warnings
            .iter()
            .any(|w| w.contains("最大动作数上限")));

        // 最大时长：即使没有任何新事件，仅靠 tick/state(now) 也必须自动停止。
        let opts = RecorderOptions {
            countdown_ms: 0,
            ..RecorderOptions::from_dto(Some(&RecordingOptionsDto {
                merge_gap_ms: None,
                max_duration_ms: Some(1_000),
                max_actions: None,
                ignored_keys: None,
            }))
            .unwrap()
        };
        let mut r2 = Recorder::new();
        begin_at(&mut r2, opts, 1_000);
        r2.on_hook_event(&key_down(0x41, 0x1E, 1_100));
        r2.on_hook_event(&key_up(0x41, 0x1E, 1_150));
        assert!(r2.is_recording(), "尚未到达时长上限");
        // 没有新事件到来，仅推进可控时钟
        let state = r2.state(2_000);
        assert!(!state.recording, "到达最大时长应自动停止（无需新事件）");
        assert!(state.truncated);
        assert!(state.has_recording);
        let summary2 = r2.stop(2_500).unwrap();
        assert!(summary2.truncated);
        assert_eq!(summary2.action_count, 1);
        assert_eq!(summary2.duration_ms, 1_000);
        assert!(summary2
            .warnings
            .iter()
            .any(|w| w.contains("最大录制时长上限")));
    }

    #[test]
    fn stop_without_recording_and_empty_recording_are_rejected() {
        let mut r = Recorder::new();
        assert_eq!(r.stop(100).unwrap_err().code, codes::CONFIG_SCHEMA_INVALID);
        r.start(0, fast_options());
        r.tick(0);
        let s = r.stop(50).unwrap();
        assert_eq!(s.action_count, 0);
        assert!(r.take_savable().is_none());
    }

    #[test]
    fn options_validation_ranges_and_unknown_ignored_key() {
        let bad = RecordingOptionsDto {
            merge_gap_ms: Some(201),
            ..Default::default()
        };
        assert_eq!(
            RecorderOptions::from_dto(Some(&bad)).unwrap_err().code,
            codes::CONFIG_SCHEMA_INVALID
        );
        let bad = RecordingOptionsDto {
            max_duration_ms: Some(999),
            ..Default::default()
        };
        assert!(RecorderOptions::from_dto(Some(&bad)).is_err());
        let bad = RecordingOptionsDto {
            max_actions: Some(0),
            ..Default::default()
        };
        assert!(RecorderOptions::from_dto(Some(&bad)).is_err());
        let bad = RecordingOptionsDto {
            ignored_keys: Some(vec!["NotARealKey".to_string()]),
            ..Default::default()
        };
        assert!(RecorderOptions::from_dto(Some(&bad)).is_err());
        let ok = RecorderOptions::from_dto(None).unwrap();
        assert_eq!(ok.merge_gap_ms, 30);
        assert_eq!(ok.max_duration_ms, 600_000);
        assert_eq!(ok.max_actions, 5_000);
        assert_eq!(ok.countdown_ms, 3_000);
    }

    #[test]
    fn overlapping_holds_are_ordered_by_press_time_and_hold_clamped() {
        // 先按 W（短按），再按左键（短按）；重叠按住时按按下时间排序
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        r.on_hook_event(&key_down(0x57, 0x11, 100));
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 120));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 150));
        r.on_hook_event(&key_up(0x57, 0x11, 200));
        let summary = r.stop(200).unwrap();
        assert_eq!(summary.action_count, 2);
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![
                IrNode::KeyTap {
                    key: KeyRef::named("W"),
                    hold_ms: Some(100)
                },
                IrNode::MouseClick {
                    button: MacroMouseButton::Left,
                    hold_ms: Some(30)
                },
            ]
        );

        // 按住超过 10s 截断为 10s（长按走 key_down/key_up）
        let mut r2 = Recorder::new();
        begin(&mut r2, fast_options());
        r2.on_hook_event(&key_down(0x41, 0x1E, 100));
        r2.on_hook_event(&key_up(0x41, 0x1E, 20_000));
        let s2 = r2.stop(20_000).unwrap();
        assert!(s2.warnings.iter().any(|w| w.contains("已截断")));
        assert_eq!(
            steps_of(&r2),
            vec![
                IrNode::KeyDown {
                    key: KeyRef::named("A")
                },
                IrNode::DelayMs { ms: 10_000 },
                IrNode::KeyUp {
                    key: KeyRef::named("A")
                },
            ]
        );
    }

    #[test]
    fn combos_and_long_presses_generate_down_delay_up_while_short_taps_stay_taps() {
        // Shift+A 组合：Shift 先按下、A 按下/抬起、Shift 后抬起 → key_down/delay/key_up 保真
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        r.on_hook_event(&key_down(0xA0, 0x2A, 100)); // LShift
        r.on_hook_event(&key_down(0x41, 0x1E, 120)); // A
        r.on_hook_event(&key_up(0x41, 0x1E, 180));
        r.on_hook_event(&key_up(0xA0, 0x2A, 220));
        let summary = r.stop(220).unwrap();
        assert_eq!(summary.action_count, 2);
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![
                IrNode::KeyDown {
                    key: KeyRef::named("LSHIFT")
                },
                IrNode::DelayMs { ms: 20 },
                IrNode::KeyDown {
                    key: KeyRef::named("A")
                },
                IrNode::DelayMs { ms: 60 },
                IrNode::KeyUp {
                    key: KeyRef::named("A")
                },
                IrNode::DelayMs { ms: 40 },
                IrNode::KeyUp {
                    key: KeyRef::named("LSHIFT")
                },
            ]
        );

        // Ctrl+C 同理
        let mut r2 = Recorder::new();
        begin(&mut r2, fast_options());
        r2.on_hook_event(&key_down(0xA2, 0x1D, 1_000)); // LCtrl
        r2.on_hook_event(&key_down(0x43, 0x2E, 1_010)); // C
        r2.on_hook_event(&key_up(0x43, 0x2E, 1_060));
        r2.on_hook_event(&key_up(0xA2, 0x1D, 1_080));
        r2.stop(1_080).unwrap();
        let steps2 = steps_of(&r2);
        assert_eq!(
            steps2,
            vec![
                IrNode::KeyDown {
                    key: KeyRef::named("LCTRL")
                },
                IrNode::DelayMs { ms: 10 },
                IrNode::KeyDown {
                    key: KeyRef::named("C")
                },
                IrNode::DelayMs { ms: 50 },
                IrNode::KeyUp {
                    key: KeyRef::named("C")
                },
                IrNode::DelayMs { ms: 20 },
                IrNode::KeyUp {
                    key: KeyRef::named("LCTRL")
                },
            ]
        );

        // 长按 A（>500ms）→ key_down + delay + key_up
        let mut r3 = Recorder::new();
        begin(&mut r3, fast_options());
        r3.on_hook_event(&key_down(0x41, 0x1E, 100));
        r3.on_hook_event(&key_up(0x41, 0x1E, 800));
        r3.stop(800).unwrap();
        assert_eq!(
            steps_of(&r3),
            vec![
                IrNode::KeyDown {
                    key: KeyRef::named("A")
                },
                IrNode::DelayMs { ms: 700 },
                IrNode::KeyUp {
                    key: KeyRef::named("A")
                },
            ]
        );

        // 单独短按 A → 仍为 key_tap
        let mut r4 = Recorder::new();
        begin(&mut r4, fast_options());
        r4.on_hook_event(&key_down(0x41, 0x1E, 100));
        r4.on_hook_event(&key_up(0x41, 0x1E, 140));
        r4.stop(140).unwrap();
        assert_eq!(
            steps_of(&r4),
            vec![IrNode::KeyTap {
                key: KeyRef::named("A"),
                hold_ms: Some(40)
            }]
        );
    }

    #[test]
    fn mouse_short_click_clamps_hold_and_long_press_uses_down_delay_up() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        // 极短点击 3ms → holdMs 钳制到 10
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 100));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 103));
        // 短按 80ms → holdMs 80
        r.on_hook_event(&mouse_down(PhysicalMouseButton::X1, 200));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::X1, 280));
        // 长按 700ms → mouse_down + delay + mouse_up
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Right, 400));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Right, 1_100));
        let summary = r.stop(1_100).unwrap();
        assert_eq!(summary.action_count, 3);
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![
                IrNode::MouseClick {
                    button: MacroMouseButton::Left,
                    hold_ms: Some(10)
                },
                IrNode::DelayMs { ms: 90 },
                IrNode::MouseClick {
                    button: MacroMouseButton::X1,
                    hold_ms: Some(80)
                },
                IrNode::DelayMs { ms: 120 },
                IrNode::MouseDown {
                    button: MacroMouseButton::Right
                },
                IrNode::DelayMs { ms: 700 },
                IrNode::MouseUp {
                    button: MacroMouseButton::Right
                },
            ]
        );
    }

    #[test]
    fn wheel_events_record_mouse_wheel_vertical_with_clicks() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        r.on_hook_event(&wheel(120, 100));
        r.on_hook_event(&wheel(240, 130));
        r.on_hook_event(&wheel(-120, 200));
        let summary = r.stop(200).unwrap();
        assert_eq!(summary.action_count, 3);
        assert_eq!(summary.ignored_count, 0);
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![
                IrNode::MouseWheelVertical { clicks: 1 },
                IrNode::DelayMs { ms: 30 },
                IrNode::MouseWheelVertical { clicks: 2 },
                IrNode::DelayMs { ms: 70 },
                IrNode::MouseWheelVertical { clicks: -1 },
            ]
        );
    }

    #[test]
    fn stop_hotkey_stops_recording_and_leaves_no_hotkey_keys_in_result() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        // 先记录一次普通短按 A
        r.on_hook_event(&key_down(0x41, 0x1E, 100));
        r.on_hook_event(&key_up(0x41, 0x1E, 140));
        // 注入 Ctrl+Alt+Shift+F11 序列
        r.on_hook_event(&key_down(0xA2, 0x1D, 200));
        r.on_hook_event(&key_down(0xA4, 0x38, 210));
        r.on_hook_event(&key_down(0xA0, 0x2A, 220));
        r.on_hook_event(&key_down(VK_F11, 0x57, 230));
        r.on_hook_event(&key_up(VK_F11, 0x57, 250));
        r.on_hook_event(&key_up(0xA0, 0x2A, 260));
        r.on_hook_event(&key_up(0xA4, 0x38, 270));
        r.on_hook_event(&key_up(0xA2, 0x1D, 280));
        assert_eq!(r.take_hotkey_action(), Some(RecorderHotkeyAction::Stop));
        let summary = r.stop(300).unwrap();
        assert_eq!(
            summary.action_count, 1,
            "热键及其修饰键不得残留：{summary:?}"
        );
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![IrNode::KeyTap {
                key: KeyRef::named("A"),
                hold_ms: Some(40)
            }]
        );
        // 被忽略热键只进入 ignored_keys 元数据（供界面展示），绝不生成任何按键动作节点。
        assert!(summary
            .ignored_keys
            .iter()
            .any(|k| *k == KeyRef::named("F11")));
        assert_eq!(
            summary.ignored_breakdown.get("app_hotkey").copied(),
            Some(4)
        );
    }

    #[test]
    fn emergency_hotkey_cancels_recording_and_leaves_no_residue() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        r.on_hook_event(&key_down(0x42, 0x30, 100));
        r.on_hook_event(&key_up(0x42, 0x30, 140));
        r.on_hook_event(&key_down(0xA2, 0x1D, 200));
        r.on_hook_event(&key_down(0xA4, 0x38, 210));
        r.on_hook_event(&key_down(0xA0, 0x2A, 220));
        r.on_hook_event(&key_down(VK_F12, 0x58, 230));
        r.on_hook_event(&key_up(VK_F12, 0x58, 250));
        r.on_hook_event(&key_up(0xA0, 0x2A, 260));
        r.on_hook_event(&key_up(0xA4, 0x38, 270));
        r.on_hook_event(&key_up(0xA2, 0x1D, 280));
        assert_eq!(r.take_hotkey_action(), Some(RecorderHotkeyAction::Cancel));
        // 宿主收到 Cancel 后调用 cancel：丢弃半截结果并回到空闲
        r.cancel();
        assert!(!r.is_active());
        assert!(!r.has_savable_recording());
        assert_eq!(r.state(300).phase, RecordingPhaseDto::Idle);
        assert!(r.take_savable().is_none());
    }

    #[test]
    fn normal_combo_like_ctrl_c_is_recorded_while_toggle_master_hotkey_is_ignored() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        r.on_hook_event(&key_down(0xA2, 0x1D, 100));
        r.on_hook_event(&key_down(0x43, 0x2E, 110));
        r.on_hook_event(&key_up(0x43, 0x2E, 160));
        r.on_hook_event(&key_up(0xA2, 0x1D, 180));
        // Ctrl+Alt+M（总开关热键）不进入录制结果
        r.on_hook_event(&key_down(0xA2, 0x1D, 300));
        r.on_hook_event(&key_down(0xA4, 0x38, 310));
        r.on_hook_event(&key_down(VK_M, 0x32, 320));
        r.on_hook_event(&key_up(VK_M, 0x32, 330));
        r.on_hook_event(&key_up(0xA4, 0x38, 340));
        r.on_hook_event(&key_up(0xA2, 0x1D, 350));
        assert_eq!(r.take_hotkey_action(), None);
        let summary = r.stop(360).unwrap();
        assert_eq!(summary.action_count, 2, "仅 Ctrl+C 两个按键进入结果");
        let steps = steps_of(&r);
        assert!(steps
            .iter()
            .any(|n| matches!(n, IrNode::KeyDown { key } if *key == KeyRef::named("C"))));
        assert!(steps
            .iter()
            .any(|n| matches!(n, IrNode::KeyUp { key } if *key == KeyRef::named("C"))));
    }

    #[test]
    fn own_window_events_are_not_recorded_but_hotkey_still_detected() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        // 本软件窗口前台：点击停止按钮不录入
        r.on_hook_event_ex(&mouse_down(PhysicalMouseButton::Left, 100), true);
        r.on_hook_event_ex(&mouse_up(PhysicalMouseButton::Left, 130), true);
        r.on_hook_event_ex(&key_down(0x41, 0x1E, 150), true);
        r.on_hook_event_ex(&key_up(0x41, 0x1E, 180), true);
        assert_eq!(r.actions.len(), 0);
        // 切到目标应用（own_window=false）后正常录制
        r.on_hook_event_ex(&key_down(0x42, 0x30, 300), false);
        r.on_hook_event_ex(&key_up(0x42, 0x30, 340), false);
        // 即使本软件窗口在前台，停止热键仍被识别
        r.on_hook_event_ex(&key_down(0xA2, 0x1D, 400), true);
        r.on_hook_event_ex(&key_down(0xA4, 0x38, 410), true);
        r.on_hook_event_ex(&key_down(0xA0, 0x2A, 420), true);
        r.on_hook_event_ex(&key_down(VK_F11, 0x57, 430), true);
        assert_eq!(r.take_hotkey_action(), Some(RecorderHotkeyAction::Stop));
        r.on_hook_event_ex(&key_up(VK_F11, 0x57, 440), true);
        r.on_hook_event_ex(&key_up(0xA0, 0x2A, 450), true);
        r.on_hook_event_ex(&key_up(0xA4, 0x38, 460), true);
        r.on_hook_event_ex(&key_up(0xA2, 0x1D, 470), true);
        let summary = r.stop(480).unwrap();
        assert_eq!(summary.action_count, 1);
        assert!(
            summary
                .ignored_breakdown
                .get("self_window")
                .copied()
                .unwrap_or(0)
                >= 3
        );
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![IrNode::KeyTap {
                key: KeyRef::named("B"),
                hold_ms: Some(40)
            }]
        );
    }

    #[test]
    fn delay_over_600000ms_is_clamped_with_warning() {
        let mut r = Recorder::new();
        begin(
            &mut r,
            RecorderOptions {
                max_duration_ms: 1_000_000,
                countdown_ms: 0,
                ..RecorderOptions::default()
            },
        );
        r.on_hook_event(&key_down(0x41, 0x1E, 100));
        r.on_hook_event(&key_up(0x41, 0x1E, 140));
        // 空闲 700,000ms（超过单节点 600,000ms 上限但未超最大录制时长）
        r.on_hook_event(&key_down(0x42, 0x30, 700_100));
        r.on_hook_event(&key_up(0x42, 0x30, 700_140));
        let summary = r.stop(700_200).unwrap();
        assert_eq!(summary.action_count, 2);
        assert!(
            summary
                .warnings
                .iter()
                .any(|w| w.contains("超过 600000 ms 上限") && w.contains("已截断")),
            "warnings={:?}",
            summary.warnings
        );
        let steps = steps_of(&r);
        assert!(
            steps.contains(&IrNode::DelayMs { ms: 600_000 }),
            "steps={steps:?}"
        );
    }

    #[test]
    fn channel_overflow_is_counted_with_warning() {
        let mut r = Recorder::new();
        begin(&mut r, fast_options());
        r.note_channel_overflow(7);
        let summary = r.stop(100).unwrap();
        assert_eq!(summary.ignored_breakdown.get("overflow").copied(), Some(7));
        assert!(summary.warnings.iter().any(|w| w.contains("通道已满")));
    }

    // ===== 复核修复：倒计时热键/修饰键跟踪 + 重叠连按合并丢动作 =====

    #[test]
    fn countdown_stop_hotkey_ends_countdown_without_recording_or_result() {
        for options in [
            RecorderOptions::default(),
            RecorderOptions {
                countdown_ms: 1_500,
                ..RecorderOptions::default()
            },
        ] {
            let mut r = Recorder::new();
            r.start(1_000, options);
            assert_eq!(r.state(1_100).phase, RecordingPhaseDto::CountingDown);
            // 倒计时中注入 Ctrl/Alt/Shift/F11
            r.on_hook_event(&key_down(0xA2, 0x1D, 1_200));
            r.on_hook_event(&key_down(0xA4, 0x38, 1_210));
            r.on_hook_event(&key_down(0xA0, 0x2A, 1_220));
            r.on_hook_event(&key_down(VK_F11, 0x57, 1_230));
            assert_eq!(r.take_hotkey_action(), Some(RecorderHotkeyAction::Stop));
            assert!(!r.is_recording(), "倒计时中按停止热键不得进入 Recording");
            assert!(!r.is_active());
            let st = r.state(1_250);
            assert_eq!(st.phase, RecordingPhaseDto::Stopped);
            assert!(!st.recording);
            assert!(!st.has_recording);
            assert_eq!(st.action_count, 0);
            assert!(!r.has_savable_recording());
            assert!(r.take_savable().is_none());
            // 热键抬起事件及后续时间推进都不会进入 Recording 或产生可保存结果
            r.on_hook_event(&key_up(VK_F11, 0x57, 1_240));
            r.on_hook_event(&key_up(0xA0, 0x2A, 1_250));
            r.on_hook_event(&key_up(0xA4, 0x38, 1_260));
            r.on_hook_event(&key_up(0xA2, 0x1D, 1_270));
            let st = r.state(60_000);
            assert_eq!(st.phase, RecordingPhaseDto::Stopped);
            assert!(!st.recording);
            assert!(!st.has_recording);
            assert_eq!(st.action_count, 0);
            assert!(r.take_savable().is_none());
            // 宿主按既有约定收到 Stop 后调用 stop：仍为 0 动作空摘要且不可保存
            let summary = r.stop(60_100).expect("stop in stopped");
            assert_eq!(summary.action_count, 0);
            assert!(!r.has_savable_recording());
            assert!(r.take_savable().is_none());
        }
    }

    #[test]
    fn countdown_cancel_hotkey_cancels_without_recording_or_result() {
        let mut r = Recorder::new();
        r.start(1_000, RecorderOptions::default());
        assert_eq!(r.state(1_050).phase, RecordingPhaseDto::CountingDown);
        // 倒计时中注入 Ctrl/Alt/Shift/F12
        r.on_hook_event(&key_down(0xA2, 0x1D, 1_100));
        r.on_hook_event(&key_down(0xA4, 0x38, 1_110));
        r.on_hook_event(&key_down(0xA0, 0x2A, 1_120));
        r.on_hook_event(&key_down(VK_F12, 0x58, 1_130));
        // 与 take_hotkey_action 约定一致：返回 Cancel；录制器已取消倒计时（Idle，无可保存结果）
        assert_eq!(r.take_hotkey_action(), Some(RecorderHotkeyAction::Cancel));
        assert!(!r.is_active());
        assert!(!r.is_recording());
        assert!(!r.has_savable_recording());
        assert!(r.take_savable().is_none());
        let st = r.state(1_150);
        assert_eq!(st.phase, RecordingPhaseDto::Idle);
        assert!(!st.recording);
        assert!(!st.has_recording);
        // 宿主收到 Cancel 后调用 cancel()（幂等），仍回到空闲且无可保存结果
        r.cancel();
        assert!(!r.is_active());
        assert!(!r.has_savable_recording());
        assert!(r.take_savable().is_none());
        // 热键抬起与后续时间推进都不会再进入 Recording
        r.on_hook_event(&key_up(VK_F12, 0x58, 1_140));
        r.on_hook_event(&key_up(0xA0, 0x2A, 1_150));
        r.on_hook_event(&key_up(0xA4, 0x38, 1_160));
        r.on_hook_event(&key_up(0xA2, 0x1D, 1_170));
        let st = r.state(10_000);
        assert_eq!(st.phase, RecordingPhaseDto::Idle);
        assert!(!st.recording);
        assert_eq!(st.action_count, 0);
        assert_eq!(st.ignored_count, 0);
        assert!(r.take_savable().is_none());
    }

    #[test]
    fn modifiers_held_during_countdown_then_f11_after_recording_stops_without_residue() {
        let mut r = Recorder::new();
        r.start(1_000, RecorderOptions::default()); // 倒计时至 4_000
        assert_eq!(r.state(1_100).phase, RecordingPhaseDto::CountingDown);
        // 倒计时期间先按住 Ctrl/Alt/Shift：不录入、无可保存结果
        r.on_hook_event(&key_down(0xA2, 0x1D, 1_500));
        r.on_hook_event(&key_down(0xA4, 0x38, 1_510));
        r.on_hook_event(&key_down(0xA0, 0x2A, 1_520));
        assert_eq!(r.take_hotkey_action(), None);
        assert_eq!(r.state(1_600).phase, RecordingPhaseDto::CountingDown);
        assert_eq!(r.actions.len(), 0);
        assert!(!r.has_savable_recording());
        // 倒计时结束进入 Recording：之前按住的修饰键仍被跟踪
        assert_eq!(r.state(4_000).phase, RecordingPhaseDto::Recording);
        assert!(r.is_recording());
        // 录制中正常短按 A（修饰键保持按住）
        r.on_hook_event(&key_down(0x41, 0x1E, 4_100));
        r.on_hook_event(&key_up(0x41, 0x1E, 4_140));
        // 再按 F11：结合倒计时期间已按住的 Ctrl/Alt/Shift，仍识别为停止热键
        r.on_hook_event(&key_down(VK_F11, 0x57, 4_200));
        assert_eq!(r.take_hotkey_action(), Some(RecorderHotkeyAction::Stop));
        r.on_hook_event(&key_up(VK_F11, 0x57, 4_210));
        r.on_hook_event(&key_up(0xA0, 0x2A, 4_220));
        r.on_hook_event(&key_up(0xA4, 0x38, 4_230));
        r.on_hook_event(&key_up(0xA2, 0x1D, 4_240));
        let summary = r.stop(4_300).expect("summary");
        assert_eq!(
            summary.action_count, 1,
            "热键及倒计时中按住的修饰键不得残留：{summary:?}"
        );
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![IrNode::KeyTap {
                key: KeyRef::named("A"),
                hold_ms: Some(40)
            }]
        );
        assert!(r.has_savable_recording());
    }

    #[test]
    fn normal_ctrl_c_and_shift_a_combos_still_record_as_down_delay_up() {
        let mut r = Recorder::new();
        begin_at(&mut r, fast_options(), 1_000);
        // Ctrl+C
        r.on_hook_event(&key_down(0xA2, 0x1D, 1_100));
        r.on_hook_event(&key_down(0x43, 0x2E, 1_110));
        r.on_hook_event(&key_up(0x43, 0x2E, 1_160));
        r.on_hook_event(&key_up(0xA2, 0x1D, 1_180));
        // Shift+A
        r.on_hook_event(&key_down(0xA0, 0x2A, 1_300));
        r.on_hook_event(&key_down(0x41, 0x1E, 1_320));
        r.on_hook_event(&key_up(0x41, 0x1E, 1_380));
        r.on_hook_event(&key_up(0xA0, 0x2A, 1_420));
        assert_eq!(r.take_hotkey_action(), None);
        let summary = r.stop(1_420).expect("summary");
        assert_eq!(summary.action_count, 4);
        let steps = steps_of(&r);
        assert_eq!(
            steps,
            vec![
                IrNode::KeyDown {
                    key: KeyRef::named("LCTRL")
                },
                IrNode::DelayMs { ms: 10 },
                IrNode::KeyDown {
                    key: KeyRef::named("C")
                },
                IrNode::DelayMs { ms: 50 },
                IrNode::KeyUp {
                    key: KeyRef::named("C")
                },
                IrNode::DelayMs { ms: 20 },
                IrNode::KeyUp {
                    key: KeyRef::named("LCTRL")
                },
                IrNode::DelayMs { ms: 120 },
                IrNode::KeyDown {
                    key: KeyRef::named("LSHIFT")
                },
                IrNode::DelayMs { ms: 20 },
                IrNode::KeyDown {
                    key: KeyRef::named("A")
                },
                IrNode::DelayMs { ms: 60 },
                IrNode::KeyUp {
                    key: KeyRef::named("A")
                },
                IrNode::DelayMs { ms: 40 },
                IrNode::KeyUp {
                    key: KeyRef::named("LSHIFT")
                },
            ]
        );
    }

    #[test]
    fn held_shift_rapid_taps_keep_every_action_with_real_timing() {
        for taps in [2u64, 3u64] {
            let mut r = Recorder::new();
            begin_at(&mut r, fast_options(), 1_000);
            r.on_hook_event(&key_down(0xA0, 0x2A, 1_100)); // LShift 按住
                                                           // 快速连按 taps 次 A：每次 hold 20ms，相邻间隔 10ms（均 ≤ merge_gap_ms=30）
            let mut t = 1_120u64;
            for _ in 0..taps {
                r.on_hook_event(&key_down(0x41, 0x1E, t));
                r.on_hook_event(&key_up(0x41, 0x1E, t + 20));
                t += 30;
            }
            let shift_up = t + 10;
            r.on_hook_event(&key_up(0xA0, 0x2A, shift_up));
            let summary = r.stop(shift_up).expect("summary");
            assert_eq!(
                summary.action_count,
                1 + taps as u32,
                "动作不得丢失：{summary:?}"
            );
            let steps = steps_of(&r);
            let mut expected = vec![IrNode::KeyDown {
                key: KeyRef::named("LSHIFT"),
            }];
            let mut cursor = 1_100u64;
            let mut tap_start = 1_120u64;
            for _ in 0..taps {
                expected.push(IrNode::DelayMs {
                    ms: (tap_start - cursor) as u32,
                });
                expected.push(IrNode::KeyDown {
                    key: KeyRef::named("A"),
                });
                expected.push(IrNode::DelayMs { ms: 20 });
                expected.push(IrNode::KeyUp {
                    key: KeyRef::named("A"),
                });
                cursor = tap_start + 20;
                tap_start += 30;
            }
            expected.push(IrNode::DelayMs {
                ms: (shift_up - cursor) as u32,
            });
            expected.push(IrNode::KeyUp {
                key: KeyRef::named("LSHIFT"),
            });
            assert_eq!(steps, expected);
            let down_a = steps
                .iter()
                .filter(|n| matches!(n, IrNode::KeyDown { key } if *key == KeyRef::named("A")))
                .count();
            let up_a = steps
                .iter()
                .filter(|n| matches!(n, IrNode::KeyUp { key } if *key == KeyRef::named("A")))
                .count();
            assert_eq!(down_a, taps as usize);
            assert_eq!(up_a, taps as usize);
        }
    }

    #[test]
    fn non_overlapping_short_taps_still_merge_into_repeat_times() {
        let mut r = Recorder::new();
        begin_at(&mut r, fast_options(), 1_000);
        r.on_hook_event(&key_down(0x41, 0x1E, 1_100));
        r.on_hook_event(&key_up(0x41, 0x1E, 1_120));
        r.on_hook_event(&key_down(0x41, 0x1E, 1_130));
        r.on_hook_event(&key_up(0x41, 0x1E, 1_150));
        r.on_hook_event(&key_down(0x41, 0x1E, 1_160));
        r.on_hook_event(&key_up(0x41, 0x1E, 1_180));
        let summary = r.stop(1_180).expect("summary");
        assert_eq!(summary.action_count, 3);
        let steps = steps_of(&r);
        assert_eq!(steps.len(), 1, "steps={steps:?}");
        assert!(matches!(
            &steps[0],
            IrNode::RepeatTimes { count: 3, steps }
                if steps.len() == 1
                    && steps[0]
                        == IrNode::KeyTap {
                            key: KeyRef::named("A"),
                            hold_ms: Some(20)
                        }
        ));
    }
}
