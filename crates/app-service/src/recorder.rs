//! 按键录制器核心（阶段 3 V1.1-4）：纯状态机，输入为归一化 `HookEvent`，不依赖 OS 钩子，便于单测。
//!
//! 规则：
//! - 忽略注入/自身注入事件（计入 `injected` 丢弃统计）；忽略滚轮（`wheel`）与未配对抬起（`unmatched_up`）；
//! - 按键/鼠标按下与抬起合并为点击并保留实测保持时长（>10s 截断为 10s 并警告）；未检测到抬起的按下
//!   在结束/停止时不生成卡键（丢弃并警告，计入 `unmatched_down`）；
//! - 内置忽略系统组合热键（Alt+Tab、Alt+F4、Alt+Esc、Ctrl+Shift+Esc、Ctrl+Alt+Del、Win 组合）以及
//!   可配置的额外忽略键名（`ignored_keys`）；
//! - 相邻相同点击且空闲间隔 ≤ `merge_gap_ms` 合并为 `RepeatTimes { count, steps: [tap] }`；
//! - 动作间空闲间隔生成 `DelayMs`（上限 600,000ms）；达到最大时长或最大动作数自动停止并标记 `truncated`；
//! - `action_count` 为原始有效点击动作数（合并仅影响 IR 节点表达，不丢次数）。

use std::collections::{BTreeMap, HashMap, HashSet};

use core_types::error_codes as codes;
use core_types::keys::{key_info_by_name, key_info_by_vk};
use core_types::{
    Diagnostic, HookEvent, HookEventKind, IrNode, IrProgram, KeyRef, MacroMouseButton,
    PhysicalMouseButton, RecordingOptionsDto, RecordingStateDto, RecordingSummaryDto,
};

pub const DEFAULT_MERGE_GAP_MS: u32 = 30;
pub const DEFAULT_MAX_DURATION_MS: u32 = 600_000;
pub const DEFAULT_MAX_ACTIONS: u32 = 5_000;
pub const MAX_MERGE_GAP_MS: u32 = 200;
pub const MIN_MAX_DURATION_MS: u32 = 1_000;
pub const MAX_MAX_DURATION_MS: u32 = 3_600_000;
pub const MAX_MAX_ACTIONS: u32 = 20_000;
const MAX_HOLD_MS: u32 = 10_000;
const MAX_DELAY_NODE_MS: u32 = 600_000;
const MAX_WARNINGS: usize = 100;

#[derive(Debug, Clone)]
pub struct RecorderOptions {
    pub merge_gap_ms: u32,
    pub max_duration_ms: u32,
    pub max_actions: u32,
    pub ignored_vks: HashSet<u16>,
}

impl Default for RecorderOptions {
    fn default() -> Self {
        Self {
            merge_gap_ms: DEFAULT_MERGE_GAP_MS,
            max_duration_ms: DEFAULT_MAX_DURATION_MS,
            max_actions: DEFAULT_MAX_ACTIONS,
            ignored_vks: HashSet::new(),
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
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Target {
    Key(KeyRef),
    Mouse(MacroMouseButton),
}

#[derive(Debug, Clone)]
struct CompletedTap {
    target: Target,
    start_ms: u64,
    end_ms: u64,
    hold_ms: u32,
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
    Recording,
    Stopped,
}

pub struct Recorder {
    phase: Phase,
    options: RecorderOptions,
    start_ms: u64,
    last_event_ms: u64,
    pending: HashMap<PendingId, u64>,
    pressed_vks: HashSet<u16>,
    ignored_down: HashSet<u16>,
    taps: Vec<CompletedTap>,
    ignored_breakdown: BTreeMap<String, u32>,
    ignored_keys: Vec<KeyRef>,
    ignored_mouse_buttons: Vec<MacroMouseButton>,
    warnings: Vec<String>,
    truncated: bool,
    program: Option<IrProgram>,
    summary: Option<RecordingSummaryDto>,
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
            taps: Vec::new(),
            ignored_breakdown: BTreeMap::new(),
            ignored_keys: Vec::new(),
            ignored_mouse_buttons: Vec::new(),
            warnings: Vec::new(),
            truncated: false,
            program: None,
            summary: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.phase == Phase::Recording
    }

    pub fn has_savable_recording(&self) -> bool {
        self.phase == Phase::Stopped
            && self
                .summary
                .as_ref()
                .map(|s| s.action_count > 0)
                .unwrap_or(false)
    }

    pub fn start(&mut self, now_ms: u64, options: RecorderOptions) {
        self.phase = Phase::Recording;
        self.options = options;
        self.start_ms = now_ms;
        self.last_event_ms = now_ms;
        self.pending.clear();
        self.pressed_vks.clear();
        self.ignored_down.clear();
        self.taps.clear();
        self.ignored_breakdown.clear();
        self.ignored_keys.clear();
        self.ignored_mouse_buttons.clear();
        self.warnings.clear();
        self.truncated = false;
        self.program = None;
        self.summary = None;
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

    fn add_completed_tap(&mut self, tap: CompletedTap, ts_ms: u64) {
        self.taps.push(tap);
        if self.taps.len() as u32 >= self.options.max_actions {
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

    /// 输入一个钩子事件（由引擎宿主线程按实际事件流调用；自动过滤注入事件）。
    pub fn on_hook_event(&mut self, ev: &HookEvent) {
        if self.phase != Phase::Recording {
            return;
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
            self.finalize(
                self.start_ms
                    .saturating_add(u64::from(self.options.max_duration_ms)),
                true,
            );
            return;
        }
        self.last_event_ms = self.last_event_ms.max(ts_ms);

        match ev.kind {
            HookEventKind::KeyDown => {
                let vk = ev.code;
                self.pressed_vks.insert(vk);
                if self.options.ignored_vks.contains(&vk) {
                    self.ignored_down.insert(vk);
                    let key = recorded_key_ref(vk, ev.scan_code, ev.is_extended());
                    self.record_ignored_key(key);
                    self.bump_ignored("ignored_key", 1);
                    return;
                }
                if let Some(category) = system_hotkey_category(vk, &self.pressed_vks) {
                    self.ignored_down.insert(vk);
                    let key = recorded_key_ref(vk, ev.scan_code, ev.is_extended());
                    self.record_ignored_key(key.clone());
                    self.bump_ignored(category, 1);
                    // 同时丢弃本次组合中按下的修饰键（如 Alt+Tab 的 Alt、Win+组合的 Win），避免残留单键
                    let modifiers: Vec<u16> = self
                        .pressed_vks
                        .iter()
                        .copied()
                        .filter(|v| is_modifier_vk(*v))
                        .collect();
                    for mvk in modifiers {
                        self.ignored_down.insert(mvk);
                        self.pending.remove(&PendingId::Key {
                            vk: mvk,
                            scan_code: ev.scan_code,
                            extended: ev.is_extended(),
                        });
                        // pending 的键可能带不同 scan_code，按 vk 扫描移除
                        self.pending.retain(
                            |id, _| !matches!(id, PendingId::Key { vk: k, .. } if *k == mvk),
                        );
                        if mvk != vk {
                            self.record_ignored_key(KeyRef::virtual_key(mvk));
                            self.bump_ignored(category, 1);
                        }
                    }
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
                self.add_completed_tap(
                    CompletedTap {
                        target: Target::Key(key),
                        start_ms: press_ms,
                        end_ms: ts_ms.max(press_ms),
                        hold_ms,
                    },
                    ts_ms,
                );
            }
            HookEventKind::MouseDown => {
                if let Some(button) = ev.mouse_button_from_code() {
                    let button = mouse_button_to_macro(button);
                    self.pending
                        .entry(PendingId::Mouse(button))
                        .or_insert(ts_ms);
                }
            }
            HookEventKind::MouseUp => {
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
                    self.add_completed_tap(
                        CompletedTap {
                            target: Target::Mouse(button),
                            start_ms: press_ms,
                            end_ms: ts_ms.max(press_ms),
                            hold_ms,
                        },
                        ts_ms,
                    );
                }
            }
            HookEventKind::Wheel => {
                self.bump_ignored("wheel", 1);
            }
        }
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
        let mut taps = self.taps.clone();
        taps.sort_by_key(|t| (t.start_ms, t.end_ms));

        let mut steps: Vec<IrNode> = Vec::new();
        let mut have_prev = false;
        let mut prev_end_ms = 0u64;
        let mut idx = 0usize;
        while idx < taps.len() {
            let first = &taps[idx];
            let mut count: u32 = 1;
            let mut group_last_end = first.end_ms;
            let mut j = idx + 1;
            while j < taps.len() {
                let next = &taps[j];
                let gap = next.start_ms.saturating_sub(group_last_end);
                if next.target == first.target && gap <= u64::from(self.options.merge_gap_ms) {
                    count = count.saturating_add(1);
                    group_last_end = group_last_end.max(next.end_ms);
                    j += 1;
                } else {
                    break;
                }
            }
            if have_prev {
                let delay = first.start_ms.saturating_sub(prev_end_ms);
                if delay > 0 {
                    steps.push(IrNode::DelayMs {
                        ms: delay.min(u64::from(MAX_DELAY_NODE_MS)) as u32,
                    });
                }
            }
            let tap_node = match &first.target {
                Target::Key(key) => IrNode::KeyTap {
                    key: key.clone(),
                    hold_ms: Some(first.hold_ms),
                },
                Target::Mouse(button) => IrNode::MouseClick {
                    button: *button,
                    hold_ms: Some(first.hold_ms),
                },
            };
            if count > 1 {
                steps.push(IrNode::RepeatTimes {
                    count,
                    steps: vec![tap_node],
                });
            } else {
                steps.push(tap_node);
            }
            have_prev = true;
            prev_end_ms = group_last_end;
            idx = j;
        }

        let action_count = taps.len() as u32;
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

    /// 停止录制并返回摘要；未开始录制返回 `CONFIG_SCHEMA_INVALID`。
    pub fn stop(&mut self, now_ms: u64) -> Result<RecordingSummaryDto, Diagnostic> {
        match self.phase {
            Phase::Idle => Err(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "当前没有进行中的按键录制",
            )),
            Phase::Recording => {
                self.finalize(now_ms.max(self.last_event_ms), false);
                Ok(self.summary.clone().unwrap_or_else(|| RecordingSummaryDto {
                    duration_ms: 0,
                    action_count: 0,
                    ignored_count: 0,
                    ignored_breakdown: BTreeMap::new(),
                    ignored_keys: Vec::new(),
                    ignored_mouse_buttons: Vec::new(),
                    warnings: Vec::new(),
                    truncated: false,
                    merge_gap_ms: self.options.merge_gap_ms,
                    max_duration_ms: self.options.max_duration_ms,
                    max_actions: self.options.max_actions,
                }))
            }
            Phase::Stopped => Ok(self.summary.clone().unwrap_or_else(|| RecordingSummaryDto {
                duration_ms: 0,
                action_count: 0,
                ignored_count: 0,
                ignored_breakdown: BTreeMap::new(),
                ignored_keys: Vec::new(),
                ignored_mouse_buttons: Vec::new(),
                warnings: Vec::new(),
                truncated: false,
                merge_gap_ms: self.options.merge_gap_ms,
                max_duration_ms: self.options.max_duration_ms,
                max_actions: self.options.max_actions,
            })),
        }
    }

    /// 实时状态快照。
    pub fn state(&self, now_ms: u64) -> RecordingStateDto {
        let recording = self.phase == Phase::Recording;
        let summary = self.summary.as_ref();
        let elapsed_ms = if recording {
            now_ms.max(self.last_event_ms).saturating_sub(self.start_ms)
        } else {
            summary.map(|s| s.duration_ms).unwrap_or(0)
        };
        let action_count = if recording {
            self.taps.len() as u32
        } else {
            summary.map(|s| s.action_count).unwrap_or(0)
        };
        let ignored_breakdown = if recording {
            self.ignored_breakdown.clone()
        } else {
            summary
                .map(|s| s.ignored_breakdown.clone())
                .unwrap_or_default()
        };
        let ignored_count: u32 = ignored_breakdown.values().sum();
        RecordingStateDto {
            recording,
            has_recording: self.has_savable_recording(),
            elapsed_ms,
            action_count,
            ignored_count,
            ignored_breakdown,
            ignored_keys: if recording {
                self.ignored_keys.clone()
            } else {
                summary.map(|s| s.ignored_keys.clone()).unwrap_or_default()
            },
            ignored_mouse_buttons: if recording {
                self.ignored_mouse_buttons.clone()
            } else {
                summary
                    .map(|s| s.ignored_mouse_buttons.clone())
                    .unwrap_or_default()
            },
            warnings: if recording {
                self.warnings.clone()
            } else {
                summary.map(|s| s.warnings.clone()).unwrap_or_default()
            },
            truncated: if recording {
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
        let options = self.options.clone();
        self.start(0, options);
        self.phase = Phase::Idle;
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

    #[test]
    fn merges_same_adjacent_clicks_into_repeat_times_and_keeps_delays() {
        let mut r = Recorder::new();
        r.start(1_000, RecorderOptions::default());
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
        let (program, _) = r.take_savable().expect("savable");
        let steps = match &program.root {
            IrNode::Sequence { steps } => steps.clone(),
            _ => panic!("root must be sequence"),
        };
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
    fn ignores_system_hotkeys_config_ignored_keys_injected_and_wheel() {
        let opts = RecorderOptions::from_dto(Some(&RecordingOptionsDto {
            merge_gap_ms: Some(30),
            max_duration_ms: None,
            max_actions: None,
            ignored_keys: Some(vec!["F8".to_string()]),
        }))
        .unwrap();
        assert!(opts.ignored_vks.contains(&0x77));
        let mut r = Recorder::new();
        r.start(0, opts);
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
        // 滚轮
        let mut wheel =
            HookEvent::mouse_button(PhysicalMouseButton::Left, true, false, false, 400_000);
        wheel.kind = HookEventKind::Wheel;
        r.on_hook_event(&wheel);
        // 有效按键 B
        r.on_hook_event(&key_down(0x42, 0x30, 500));
        r.on_hook_event(&key_up(0x42, 0x30, 540));
        let summary = r.stop(540).unwrap();
        assert_eq!(summary.action_count, 1);
        let breakdown = &summary.ignored_breakdown;
        assert_eq!(breakdown.get("alt_combo").copied(), Some(2)); // Tab + Alt
        assert_eq!(breakdown.get("ignored_key").copied(), Some(1)); // F8
        assert_eq!(breakdown.get("injected").copied(), Some(2));
        assert_eq!(breakdown.get("wheel").copied(), Some(1));
        assert_eq!(summary.ignored_count, 6);
        assert!(summary.ignored_keys.contains(&KeyRef::named("F8")));
        let (program, _) = r.take_savable().unwrap();
        assert!(matches!(
            &program.root,
            IrNode::Sequence { steps } if steps == &vec![IrNode::KeyTap { key: KeyRef::named("B"), hold_ms: Some(40) }]
        ));
    }

    #[test]
    fn unmatched_down_is_dropped_with_warning_and_no_stuck_key() {
        let mut r = Recorder::new();
        r.start(0, RecorderOptions::default());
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
        let (program, _) = r.take_savable().unwrap();
        assert!(matches!(&program.root, IrNode::Sequence { steps } if steps.len() == 1));
    }

    #[test]
    fn max_actions_and_max_duration_auto_stop_with_truncated_flag() {
        let opts = RecorderOptions::from_dto(Some(&RecordingOptionsDto {
            merge_gap_ms: None,
            max_duration_ms: Some(5_000),
            max_actions: Some(2),
            ignored_keys: None,
        }))
        .unwrap();
        let mut r = Recorder::new();
        r.start(0, opts);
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

        let opts = RecorderOptions::from_dto(Some(&RecordingOptionsDto {
            merge_gap_ms: None,
            max_duration_ms: Some(1_000),
            max_actions: None,
            ignored_keys: None,
        }))
        .unwrap();
        let mut r2 = Recorder::new();
        r2.start(1_000, opts);
        r2.on_hook_event(&key_down(0x41, 0x1E, 1_100));
        r2.on_hook_event(&key_up(0x41, 0x1E, 1_150));
        r2.on_hook_event(&key_down(0x42, 0x30, 2_100)); // 超过 1000ms 上限
        assert!(!r2.is_recording());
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
        r.start(0, RecorderOptions::default());
        let s = r.stop(50).unwrap();
        assert_eq!(s.action_count, 0);
        assert!(r.take_savable().is_none(), "空录制不可保存");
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
    }

    #[test]
    fn overlapping_holds_are_ordered_by_press_time_and_hold_clamped() {
        let mut r = Recorder::new();
        r.start(0, RecorderOptions::default());
        // 先按 W，再按左键；先松开左键再松开 W
        r.on_hook_event(&key_down(0x57, 0x11, 100));
        r.on_hook_event(&mouse_down(PhysicalMouseButton::Left, 120));
        r.on_hook_event(&mouse_up(PhysicalMouseButton::Left, 150));
        r.on_hook_event(&key_up(0x57, 0x11, 200));
        let summary = r.stop(200).unwrap();
        assert_eq!(summary.action_count, 2);
        let (program, _) = r.take_savable().unwrap();
        let steps = match &program.root {
            IrNode::Sequence { steps } => steps.clone(),
            _ => panic!(),
        };
        // 重叠按住时按按下时间排序，下一次按下早于上一次松开则无空闲延迟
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

        // 按住超过 10s 截断
        let mut r2 = Recorder::new();
        r2.start(0, RecorderOptions::default());
        r2.on_hook_event(&key_down(0x41, 0x1E, 100));
        r2.on_hook_event(&key_up(0x41, 0x1E, 20_000));
        let s2 = r2.stop(20_000).unwrap();
        assert!(s2.warnings.iter().any(|w| w.contains("已截断")));
        let (p2, _) = r2.take_savable().unwrap();
        assert!(matches!(
            &p2.root,
            IrNode::Sequence { steps } if steps == &vec![IrNode::KeyTap { key: KeyRef::named("A"), hold_ms: Some(10_000) }]
        ));
    }
}
