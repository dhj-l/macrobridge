//! 配置 Schema 类型与规则校验（PRD 10.1–10.2 / 12.1–12.5 / 15.5 / 18.2）。

use std::collections::{BTreeMap, HashMap, HashSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::adapter::{MacroSourceKind, TriggerHint};
use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;
use crate::external_launch::{
    external_launch_path_eq, is_normalized_external_launch_path, normalize_external_launch_path,
    MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS,
};
use crate::input::KeyboardMode;
use crate::ir::{IrProgram, KeyRef, MacroMouseButton};
use crate::keys::{is_letter_or_digit_vk, resolve_key_ref, PhysicalMouseButton};
use crate::validator::ProgramValidator;
use crate::{
    DEFAULT_CLICK_HOLD_MS, IR_VERSION, MAX_BINDINGS_PER_PROFILE, MAX_MACROS, MAX_PROFILES,
};

fn default_click_hold_ms() -> u32 {
    DEFAULT_CLICK_HOLD_MS
}
fn default_repeat_interval_ms() -> u32 {
    10
}
fn default_true() -> bool {
    true
}
fn default_manual_lock_minutes() -> u32 {
    30
}
fn default_foreground_poll_ms() -> u32 {
    250
}

/// 每方案「按应用自动切换」规则（阶段 1 V1.1-2，全部 `serde(default)` 向后兼容）。
pub const MAX_AUTO_SWITCH_PATTERNS: usize = 32;
pub const MAX_AUTO_SWITCH_PATTERN_CHARS: usize = 260;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfileAutoSwitchRule {
    /// 进程名或带 `*`/`?` 通配的模式（大小写不敏感；支持用 `||` 分隔多个模式）。
    #[serde(default)]
    pub process_names: Vec<String>,
    /// 前台进程完整 exe 路径包含任一子串（大小写不敏感）则不匹配该方案。
    #[serde(default)]
    pub exclude_path_substrings: Vec<String>,
}

impl ProfileAutoSwitchRule {
    pub fn is_empty(&self) -> bool {
        self.process_names.is_empty() && self.exclude_path_substrings.is_empty()
    }

    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if self.process_names.len() > MAX_AUTO_SWITCH_PATTERNS {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "按应用自动切换进程名规则数 {} 超过上限 {MAX_AUTO_SWITCH_PATTERNS}",
                    self.process_names.len()
                ),
            ));
        }
        for (idx, raw) in self.process_names.iter().enumerate() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("按应用自动切换进程名规则第 {} 条为空字符串", idx + 1),
                ));
                continue;
            }
            if trimmed.chars().count() > MAX_AUTO_SWITCH_PATTERN_CHARS {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!(
                        "按应用自动切换进程名规则第 {} 条长度超过 {MAX_AUTO_SWITCH_PATTERN_CHARS} 字符",
                        idx + 1
                    ),
                ));
            }
            if raw.split("||").any(|part| part.trim().is_empty()) {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!(
                        "按应用自动切换进程名规则第 {} 条使用 `||` 分隔时存在空模式",
                        idx + 1
                    ),
                ));
            }
        }
        if self.exclude_path_substrings.len() > MAX_AUTO_SWITCH_PATTERNS {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "按应用自动切换排除路径子串数 {} 超过上限 {MAX_AUTO_SWITCH_PATTERNS}",
                    self.exclude_path_substrings.len()
                ),
            ));
        }
        for (idx, raw) in self.exclude_path_substrings.iter().enumerate() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("按应用自动切换排除路径子串第 {} 条为空字符串", idx + 1),
                ));
            } else if trimmed.chars().count() > MAX_AUTO_SWITCH_PATTERN_CHARS {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!(
                        "按应用自动切换排除路径子串第 {} 条长度超过 {MAX_AUTO_SWITCH_PATTERN_CHARS} 字符",
                        idx + 1
                    ),
                ));
            }
        }
        out
    }
}

/// 全局「按应用自动切换」设置（阶段 1 V1.1-2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutoSwitchSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 空 = 按 order 最小的一套方案兜底；填了但不存在时回退到 order 最小并记 Warning 日志。
    #[serde(default)]
    pub default_profile_id: String,
    /// 手动切换后的锁定分钟数（0 表示一直锁定直到用户明确解除；范围 0..=1440）。
    #[serde(default = "default_manual_lock_minutes")]
    pub manual_lock_minutes: u32,
    /// 前台窗口检测间隔（毫秒，范围 100..=2000）。
    #[serde(default = "default_foreground_poll_ms")]
    pub foreground_poll_ms: u32,
}

impl Default for AutoSwitchSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            default_profile_id: String::new(),
            manual_lock_minutes: 30,
            foreground_poll_ms: 250,
        }
    }
}

impl AutoSwitchSettings {
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if self.manual_lock_minutes > 1440 {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "autoSwitch.manualLockMinutes 必须在 0..=1440 范围内",
            ));
        }
        if !(100..=2000).contains(&self.foreground_poll_ms) {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "autoSwitch.foregroundPollMs 必须在 100..=2000 范围内",
            ));
        }
        if self.default_profile_id.chars().count() > MAX_NAME_CHARS {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!("autoSwitch.defaultProfileId 长度不能超过 {MAX_NAME_CHARS} 字符"),
            ));
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum PlaybackMode {
    #[serde(rename = "onPress")]
    OnPress,
    #[serde(rename = "holdRepeat")]
    HoldRepeat,
    #[serde(rename = "toggle")]
    Toggle,
    #[serde(rename = "pressReleasePair")]
    PressReleasePair,
}

impl PlaybackMode {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::OnPress => "单击执行",
            Self::HoldRepeat => "按住循环，松开停止",
            Self::Toggle => "开关切换",
            Self::PressReleasePair => "按下/松开成对动作",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum RetriggerPolicy {
    #[serde(rename = "ignoreIfRunning")]
    IgnoreIfRunning,
    #[serde(rename = "restart")]
    Restart,
}

/// 归一化后的键盘热键查表键（Hook 回调 O(1) 查找与冲突去重使用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyLookupKey {
    pub vk: u16,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HotkeyCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: KeyRef,
}

impl HotkeyCombo {
    pub fn new(key: KeyRef, ctrl: bool, alt: bool, shift: bool, win: bool) -> Self {
        Self {
            ctrl,
            alt,
            shift,
            win,
            key,
        }
    }

    pub fn lookup_key(&self) -> Option<HotkeyLookupKey> {
        let resolved = resolve_key_ref(&self.key)?;
        if resolved.vk == 0 {
            return None;
        }
        Some(HotkeyLookupKey {
            vk: resolved.vk,
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            win: self.win,
        })
    }

    pub fn to_trigger_spec(&self) -> TriggerSpec {
        TriggerSpec::KeyboardHotkey {
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            win: self.win,
            key: self.key.clone(),
        }
    }

    pub fn is_bare_letter_or_digit(&self) -> bool {
        if self.ctrl || self.alt || self.shift || self.win {
            return false;
        }
        resolve_key_ref(&self.key)
            .map(|r| is_letter_or_digit_vk(r.vk))
            .unwrap_or(false)
    }

    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        parts.push(crate::input::display_key(&self.key));
        parts.join("+")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriggerEquivalenceKey {
    Mouse(PhysicalMouseButton),
    Keyboard(HotkeyLookupKey),
}

impl TriggerEquivalenceKey {
    pub fn display_label(&self) -> String {
        match self {
            Self::Mouse(button) => format!("鼠标 {}", button.label_zh()),
            Self::Keyboard(k) => {
                let mut parts = Vec::new();
                if k.ctrl {
                    parts.push("Ctrl".to_string());
                }
                if k.alt {
                    parts.push("Alt".to_string());
                }
                if k.shift {
                    parts.push("Shift".to_string());
                }
                if k.win {
                    parts.push("Win".to_string());
                }
                parts.push(format!("VK 0x{:02X}", k.vk));
                parts.join("+")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TriggerSpec {
    MouseButton {
        button: PhysicalMouseButton,
    },
    KeyboardHotkey {
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
        key: KeyRef,
    },
}

impl TriggerSpec {
    pub fn mouse(button: PhysicalMouseButton) -> Self {
        Self::MouseButton { button }
    }

    pub fn equivalence_key(&self) -> Option<TriggerEquivalenceKey> {
        match self {
            Self::MouseButton { button } => Some(TriggerEquivalenceKey::Mouse(*button)),
            Self::KeyboardHotkey {
                ctrl,
                alt,
                shift,
                win,
                key,
            } => {
                let r = resolve_key_ref(key)?;
                if r.vk == 0 {
                    return None;
                }
                Some(TriggerEquivalenceKey::Keyboard(HotkeyLookupKey {
                    vk: r.vk,
                    ctrl: *ctrl,
                    alt: *alt,
                    shift: *shift,
                    win: *win,
                }))
            }
        }
    }

    pub fn is_modifier_hotkey(&self) -> bool {
        match self {
            Self::MouseButton { .. } => false,
            Self::KeyboardHotkey {
                ctrl,
                alt,
                shift,
                win,
                ..
            } => *ctrl || *alt || *shift || *win,
        }
    }

    pub fn default_block_original(&self) -> bool {
        match self {
            Self::MouseButton { button } => matches!(
                button,
                PhysicalMouseButton::X1 | PhysicalMouseButton::X2 | PhysicalMouseButton::Middle
            ),
            Self::KeyboardHotkey { .. } => self.is_modifier_hotkey(),
        }
    }

    pub fn display_label(&self) -> String {
        match self {
            Self::MouseButton { button } => format!("鼠标 {}", button.label_zh()),
            Self::KeyboardHotkey {
                ctrl,
                alt,
                shift,
                win,
                key,
            } => HotkeyCombo::new(key.clone(), *ctrl, *alt, *shift, *win).display_label(),
        }
    }

    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if let Self::KeyboardHotkey {
            ctrl,
            alt,
            shift,
            win,
            key,
        } = self
        {
            match resolve_key_ref(key) {
                Some(r) if r.vk == 0 => {
                    out.push(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        format!(
                            "键盘热键触发器主键必须解析出非 0 VK（当前扫描码无对应 VK 映射：{key:?}）"
                        ),
                    ));
                }
                Some(r) if is_letter_or_digit_vk(r.vk) && !(*ctrl || *alt || *shift || *win) => {
                    out.push(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        "普通字母/数字作为键盘触发器必须至少包含一个修饰键（Ctrl/Alt/Shift/Win）",
                    ));
                }
                None => {
                    out.push(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        format!("键盘触发器主键 KeyRef 非法：{key:?}"),
                    ));
                }
                _ => {}
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub id: String,
    pub trigger: TriggerSpec,
    pub mode: PlaybackMode,
    pub block_original: bool,
    pub retrigger_policy: RetriggerPolicy,
    #[serde(default = "default_repeat_interval_ms")]
    pub repeat_interval_ms: u32,
    #[serde(default = "default_true")]
    pub interval_includes_body_delay: bool,
    /// 序列化为 `null` 或字符串（与 PRD 10.2 JSON 示例一致），不加 skip_serializing_if。
    #[serde(default)]
    pub macro_id: Option<String>,
    #[serde(default)]
    pub on_press_macro_id: Option<String>,
    #[serde(default)]
    pub on_release_macro_id: Option<String>,
}

impl Binding {
    pub fn new(id: impl Into<String>, trigger: TriggerSpec, mode: PlaybackMode) -> Self {
        let block_original = trigger.default_block_original();
        Self {
            id: id.into(),
            trigger,
            mode,
            block_original,
            retrigger_policy: RetriggerPolicy::IgnoreIfRunning,
            repeat_interval_ms: 10,
            interval_includes_body_delay: true,
            macro_id: None,
            on_press_macro_id: None,
            on_release_macro_id: None,
        }
    }

    fn is_non_empty_opt(v: &Option<String>) -> bool {
        v.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false)
    }

    pub fn required_macro_ids(&self) -> Vec<&str> {
        let mut out = Vec::new();
        match self.mode {
            PlaybackMode::PressReleasePair => {
                if let Some(id) = &self.on_press_macro_id {
                    if !id.trim().is_empty() {
                        out.push(id.as_str());
                    }
                }
                if let Some(id) = &self.on_release_macro_id {
                    if !id.trim().is_empty() {
                        out.push(id.as_str());
                    }
                }
            }
            PlaybackMode::OnPress | PlaybackMode::HoldRepeat | PlaybackMode::Toggle => {
                if let Some(id) = &self.macro_id {
                    if !id.trim().is_empty() {
                        out.push(id.as_str());
                    }
                }
            }
        }
        out
    }

    pub fn needs_left_right_confirmation(&self) -> bool {
        self.block_original
            && matches!(
                self.trigger,
                TriggerSpec::MouseButton {
                    button: PhysicalMouseButton::Left | PhysicalMouseButton::Right
                }
            )
    }

    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if self.id.trim().is_empty() {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "绑定 id 不能为空",
            ));
        }
        out.extend(self.trigger.validate());

        let macro_some = self.macro_id.is_some();
        let press_some = self.on_press_macro_id.is_some();
        let release_some = self.on_release_macro_id.is_some();
        let macro_ok = Self::is_non_empty_opt(&self.macro_id);
        let press_ok = Self::is_non_empty_opt(&self.on_press_macro_id);
        let release_ok = Self::is_non_empty_opt(&self.on_release_macro_id);

        match self.mode {
            PlaybackMode::OnPress | PlaybackMode::HoldRepeat | PlaybackMode::Toggle => {
                if !macro_ok || press_some || release_some {
                    out.push(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        "onPress/holdRepeat/toggle 模式必须设置非空 macroId，且 onPressMacroId、onReleaseMacroId 必须为 null",
                    ));
                }
            }
            PlaybackMode::PressReleasePair => {
                if macro_some
                    || (!press_ok && !release_ok)
                    || (press_some && !press_ok)
                    || (release_some && !release_ok)
                {
                    out.push(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        "pressReleasePair 模式 macroId 必须为 null，onPressMacroId 与 onReleaseMacroId 至少一个为非空字符串（不允许空字符串）",
                    ));
                }
            }
        }

        if !(1..=5_000).contains(&self.repeat_interval_ms) {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "repeatIntervalMs={} 超出合法范围 1..=5000",
                    self.repeat_interval_ms
                ),
            ));
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum PrecisionMode {
    #[serde(rename = "balanced")]
    Balanced,
    #[serde(rename = "extreme")]
    Extreme,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HotkeySettings {
    pub prev_profile: HotkeyCombo,
    pub next_profile: HotkeyCombo,
    pub direct_profiles: Vec<Option<HotkeyCombo>>,
    pub master_toggle: HotkeyCombo,
    pub emergency_stop: HotkeyCombo,
}

impl Default for HotkeySettings {
    fn default() -> Self {
        let ctrl_alt = |name: &str| HotkeyCombo::new(KeyRef::named(name), true, true, false, false);
        Self {
            prev_profile: ctrl_alt("P"),
            next_profile: ctrl_alt("N"),
            direct_profiles: vec![
                Some(ctrl_alt("1")),
                Some(ctrl_alt("2")),
                Some(ctrl_alt("3")),
                None,
                None,
                None,
                None,
                None,
                None,
            ],
            // PRD 12.5 阶段 0 选定：默认 Ctrl+Alt+M，避免 ScrollLock 硬件指示灯副作用
            master_toggle: ctrl_alt("M"),
            emergency_stop: HotkeyCombo::new(KeyRef::named("F12"), true, true, true, false),
        }
    }
}

impl HotkeySettings {
    pub fn direct_at(&self, zero_based_slot: usize) -> Option<&HotkeyCombo> {
        self.direct_profiles
            .get(zero_based_slot)
            .and_then(|c| c.as_ref())
    }

    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        match self.emergency_stop.lookup_key() {
            Some(_) if !self.emergency_stop.is_bare_letter_or_digit() => {}
            _ => out.push(Diagnostic::error(
                codes::EMERGENCY_HOTKEY_REQUIRED,
                "急停热键必须保留一个有效组合（且不能是无修饰裸字母/数字）",
            )),
        }

        let entries: Vec<(&str, &HotkeyCombo)> = {
            let mut v = vec![
                ("上一方案热键", &self.prev_profile),
                ("下一方案热键", &self.next_profile),
                ("总开关热键", &self.master_toggle),
                ("急停热键", &self.emergency_stop),
            ];
            for (idx, item) in self.direct_profiles.iter().enumerate() {
                if let Some(h) = item {
                    let label: &'static str = match idx {
                        0 => "直达方案 1 热键",
                        1 => "直达方案 2 热键",
                        2 => "直达方案 3 热键",
                        3 => "直达方案 4 热键",
                        4 => "直达方案 5 热键",
                        5 => "直达方案 6 热键",
                        6 => "直达方案 7 热键",
                        7 => "直达方案 8 热键",
                        _ => "直达方案 9 热键",
                    };
                    v.push((label, h));
                }
            }
            v
        };

        let mut seen: HashMap<HotkeyLookupKey, &str> = HashMap::new();
        for (label, combo) in entries {
            if combo.is_bare_letter_or_digit() {
                out.push(Diagnostic::error(
                    codes::HOTKEY_CONFLICT,
                    format!(
                        "{label}（{}）不能是无修饰的裸字母/数字",
                        combo.display_label()
                    ),
                ));
            }
            if let Some(key) = combo.lookup_key() {
                if let Some(prev_label) = seen.get(&key) {
                    out.push(Diagnostic::error(
                        codes::HOTKEY_CONFLICT,
                        format!("{label}（{}）与{prev_label}冲突", combo.display_label()),
                    ));
                } else {
                    seen.insert(key, label);
                }
            } else {
                out.push(Diagnostic::error(
                    codes::HOTKEY_CONFLICT,
                    format!("{label} 的按键无法映射到有效 VK"),
                ));
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub keyboard_mode: KeyboardMode,
    pub click_hold_ms: u32,
    pub max_concurrent_tasks: u32,
    pub max_input_events_per_second: u32,
    pub ignore_third_party_injected_triggers: bool,
    pub precision_mode: PrecisionMode,
    pub launch_at_startup: bool,
    pub restore_master_state_on_launch: bool,
    pub hotkeys: HotkeySettings,
    /// 罗技动作编号 1..=5 对应宏鼠标键（默认 `[Left, Middle, Right, X1, X2]`，高级覆盖）。
    pub ghub_action_button_map: Vec<MacroMouseButton>,
    /// 按应用自动切换方案设置（阶段 1 新增；缺省默认值保证旧配置兼容）。
    #[serde(default)]
    pub auto_switch: AutoSwitchSettings,
    /// V1.2 外部程序启动总开关（高风险，默认关闭；缺省 `false` 保证旧配置兼容）。
    #[serde(default)]
    pub external_launch_enabled: bool,
    /// V1.2 已显式授权允许启动的外部程序绝对 `.exe` 路径（默认空，最多 32 条；缺省空保证旧配置兼容）。
    #[serde(default)]
    pub external_launch_allowed_paths: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            keyboard_mode: KeyboardMode::VirtualKey,
            click_hold_ms: DEFAULT_CLICK_HOLD_MS,
            max_concurrent_tasks: 8,
            max_input_events_per_second: 2_000,
            ignore_third_party_injected_triggers: false,
            precision_mode: PrecisionMode::Balanced,
            launch_at_startup: false,
            restore_master_state_on_launch: false,
            hotkeys: HotkeySettings::default(),
            ghub_action_button_map: vec![
                MacroMouseButton::Left,
                MacroMouseButton::Middle,
                MacroMouseButton::Right,
                MacroMouseButton::X1,
                MacroMouseButton::X2,
            ],
            auto_switch: AutoSwitchSettings::default(),
            external_launch_enabled: false,
            external_launch_allowed_paths: Vec::new(),
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if self.click_hold_ms > 600_000 {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "clickHoldMs 必须在 0..=600000 范围内",
            ));
        }
        if !(1..=32).contains(&self.max_concurrent_tasks) {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "maxConcurrentTasks 必须在 1..=32 范围内",
            ));
        }
        if !(1..=100_000).contains(&self.max_input_events_per_second) {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "maxInputEventsPerSecond 必须在 1..=100000 范围内",
            ));
        }
        if self.ghub_action_button_map.len() != 5 {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "ghubActionButtonMap 必须包含 5 个鼠标键（对应动作编号 1..=5）",
            ));
        }
        out.extend(self.hotkeys.validate());
        out.extend(self.auto_switch.validate());
        // V1.2 外部程序启动授权列表：仅接受已规范化绝对 .exe 路径、最多 32 条且大小写不敏感去重。
        if self.external_launch_allowed_paths.len() > MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "externalLaunchAllowedPaths 最多允许 {MAX_EXTERNAL_LAUNCH_ALLOWED_PATHS} 条（当前 {} 条）",
                    self.external_launch_allowed_paths.len()
                ),
            ));
        }
        for (idx, path) in self.external_launch_allowed_paths.iter().enumerate() {
            if !is_normalized_external_launch_path(path) {
                let detail = normalize_external_launch_path(path)
                    .err()
                    .unwrap_or_else(|| "路径未规范化为反斜杠形式".to_string());
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!(
                        "externalLaunchAllowedPaths[{idx}] 不是已规范化的绝对 .exe 路径（{path}）：{detail}"
                    ),
                ));
            }
            if self
                .external_launch_allowed_paths
                .iter()
                .take(idx)
                .any(|prev| external_launch_path_eq(prev, path))
            {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("externalLaunchAllowedPaths[{idx}] 与前面的路径重复（大小写不敏感）：{path}"),
                ));
            }
        }
        out
    }
}

/// 宏执行模式（ADR 0009）：默认 `staticIr`（旧配置/旧 JSON 缺省值），`luaRuntime` 为沙箱运行时脚本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
pub enum ExecutionMode {
    #[default]
    #[serde(rename = "staticIr")]
    StaticIr,
    #[serde(rename = "luaRuntime")]
    LuaRuntime,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MacroDefaults {
    #[serde(default = "default_click_hold_ms")]
    pub click_hold_ms: u32,
}

impl Default for MacroDefaults {
    fn default() -> Self {
        Self {
            click_hold_ms: DEFAULT_CLICK_HOLD_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OriginMetadata {
    pub adapter_id: String,
    pub adapter_version: String,
    pub source_kind: MacroSourceKind,
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default)]
    pub source_app_version: Option<String>,
    pub source_hash: String,
    pub imported_at: String,
    #[serde(default)]
    pub downgrade_notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ghub_action_map: Option<Vec<MacroMouseButton>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MacroDefinition {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub revision: u64,
    pub ir_version: u32,
    pub origin: OriginMetadata,
    #[serde(default)]
    pub trigger_hint: Option<TriggerHint>,
    pub defaults: MacroDefaults,
    pub program: IrProgram,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
    /// 执行模式（阶段 0 新增，缺省 `staticIr` 保证旧配置与旧 JSON 兼容）。
    #[serde(default)]
    pub execution_mode: ExecutionMode,
    /// 按键录制元数据（阶段 3 新增；仅 `sourceKind = recorded` 的宏携带）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<crate::dto::RecordingSummaryDto>,
}

impl MacroDefinition {
    pub fn is_lua_runtime(&self) -> bool {
        self.execution_mode == ExecutionMode::LuaRuntime
    }

    pub fn validate(&self, check_program: bool) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if self.id.trim().is_empty() {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "宏 id 不能为空",
            ));
        }
        if self.name.trim().is_empty() {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!("宏 {} 的名称不能为空", self.id),
            ));
        }
        if self.ir_version != IR_VERSION {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!("宏 {} 的 irVersion={} 不受支持", self.id, self.ir_version),
            ));
        }
        if self.is_lua_runtime() {
            // 沙箱运行时宏：原文必须存在且不超限；program 仅作空 sequence 占位，禁止静态步骤。
            match self.source_text.as_deref() {
                Some(src) if !src.trim().is_empty() => {
                    if src.len() > crate::MAX_SOURCE_BYTES {
                        out.push(Diagnostic::error(
                            codes::CONFIG_SCHEMA_INVALID,
                            format!(
                                "运行时宏 {} 的脚本原文字节数 {} 超过上限 {}",
                                self.id,
                                src.len(),
                                crate::MAX_SOURCE_BYTES
                            ),
                        ));
                    }
                }
                _ => out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("运行时宏 {} 必须保留非空脚本原文 sourceText", self.id),
                )),
            }
            let program_empty = matches!(
                &self.program.root,
                crate::ir::IrNode::Sequence { steps } if steps.is_empty()
            );
            if !program_empty {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!(
                        "运行时宏 {} 的 program 必须为空 sequence 占位（不得混入静态 IR）",
                        self.id
                    ),
                ));
            }
            return out;
        }
        if check_program {
            if let Err(errs) = ProgramValidator::validate(&self.program) {
                out.extend(errs);
            }
        }
        out
    }
}

/// 阶段 4：每方案最多临时层数（不含基础层）。
pub const MAX_LAYERS_PER_PROFILE: usize = 5;
/// 阶段 4：层名称最大字符数。
pub const MAX_LAYER_NAME_CHARS: usize = 40;

/// 阶段 4：按住临时层（Fn 层）。`hold_trigger` 仅允许鼠标中键/X1/X2。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLayer {
    pub id: String,
    pub name: String,
    pub hold_trigger: TriggerSpec,
    #[serde(default)]
    pub bindings: Vec<Binding>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

impl ProfileLayer {
    /// 层触发键必须是鼠标 Middle/X1/X2（禁止 Left/Right 与键盘组合）。
    pub fn hold_mouse_button(&self) -> Option<PhysicalMouseButton> {
        match &self.hold_trigger {
            TriggerSpec::MouseButton { button }
                if matches!(
                    button,
                    PhysicalMouseButton::Middle | PhysicalMouseButton::X1 | PhysicalMouseButton::X2
                ) =>
            {
                Some(*button)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub order: i32,
    pub bindings: Vec<Binding>,
    pub created_at: String,
    pub updated_at: String,
    /// 按应用自动切换规则（阶段 1 新增；缺省空规则保证旧配置兼容）。
    #[serde(default)]
    pub auto_switch_rule: ProfileAutoSwitchRule,
    /// 按住临时层（阶段 4 新增；缺省空列表保证旧配置兼容）。
    #[serde(default)]
    pub layers: Vec<ProfileLayer>,
}

fn validate_binding_scope(
    profile_name: &str,
    scope: &str,
    bindings: &[Binding],
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if bindings.len() > MAX_BINDINGS_PER_PROFILE {
        out.push(Diagnostic::error(
            codes::BINDING_LIMIT_EXCEEDED,
            format!(
                "{scope} `{profile_name}` 绑定数 {} 超过上限 {MAX_BINDINGS_PER_PROFILE}",
                bindings.len()
            ),
        ));
    }
    let mut seen: HashSet<TriggerEquivalenceKey> = HashSet::new();
    for b in bindings {
        out.extend(b.validate());
        if let Some(k) = b.trigger.equivalence_key() {
            if !seen.insert(k) {
                out.push(Diagnostic::error(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!(
                        "{scope} `{profile_name}` 中触发器 `{}` 与绑定 `{}` 重复",
                        b.trigger.display_label(),
                        b.id
                    ),
                ));
            }
        }
    }
    out
}

impl Profile {
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                "方案 id 与名称不能为空",
            ));
        }
        out.extend(self.auto_switch_rule.validate());
        out.extend(validate_binding_scope(&self.name, "方案", &self.bindings));

        // ===== 阶段 4：临时层校验 =====
        if self.layers.len() > MAX_LAYERS_PER_PROFILE {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "方案 `{}` 临时层数 {} 超过上限 {MAX_LAYERS_PER_PROFILE}",
                    self.name,
                    self.layers.len()
                ),
            ));
        }
        let base_trigger_keys: HashSet<TriggerEquivalenceKey> = self
            .bindings
            .iter()
            .filter_map(|b| b.trigger.equivalence_key())
            .collect();
        let mut all_layer_binding_keys: HashSet<TriggerEquivalenceKey> = HashSet::new();
        let mut layer_ids: HashSet<String> = HashSet::new();
        let mut layer_hold_keys: Vec<(String, TriggerEquivalenceKey)> = Vec::new();
        for (idx, layer) in self.layers.iter().enumerate() {
            if layer.id.trim().is_empty() {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("方案 `{}` 第 {} 个临时层 id 不能为空", self.name, idx + 1),
                ));
            } else if !layer_ids.insert(layer.id.clone()) {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("方案 `{}` 临时层 id 重复：{}", self.name, layer.id),
                ));
            }
            let layer_name = layer.name.trim();
            if layer_name.is_empty() {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("方案 `{}` 第 {} 个临时层名称不能为空", self.name, idx + 1),
                ));
            } else if layer_name.chars().count() > MAX_LAYER_NAME_CHARS {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!(
                        "方案 `{}` 临时层名称长度超过 {MAX_LAYER_NAME_CHARS} 字符",
                        self.name
                    ),
                ));
            }
            match layer.hold_mouse_button() {
                Some(button) => {
                    let key = TriggerEquivalenceKey::Mouse(button);
                    layer_hold_keys.push((layer.id.clone(), key));
                }
                None => {
                    out.push(Diagnostic::error(
                        codes::CONFIG_SCHEMA_INVALID,
                        format!(
                            "方案 `{}` 临时层 `{}` 的 holdTrigger 仅允许鼠标中键/X1/X2（禁止左/右键与键盘组合）",
                            self.name, layer.name
                        ),
                    ));
                }
            }
            out.extend(validate_binding_scope(
                &self.name,
                &format!("临时层「{}」", layer.name),
                &layer.bindings,
            ));
            for b in &layer.bindings {
                if let Some(k) = b.trigger.equivalence_key() {
                    all_layer_binding_keys.insert(k);
                }
            }
        }
        // 层触发键不得出现在基础绑定、任意层内绑定或其他层的触发键中（避免歧义）。
        let mut seen_hold: HashSet<TriggerEquivalenceKey> = HashSet::new();
        for (layer_id, key) in &layer_hold_keys {
            if !seen_hold.insert(*key) {
                out.push(Diagnostic::error(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!(
                        "方案 `{}` 多个临时层使用了相同的层触发键 `{}`",
                        self.name,
                        key.display_label()
                    ),
                ));
            }
            if base_trigger_keys.contains(key) {
                out.push(Diagnostic::error(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!(
                        "方案 `{}` 临时层 `{layer_id}` 的层触发键 `{}` 与基础绑定触发器冲突",
                        self.name,
                        key.display_label()
                    ),
                ));
            }
            if all_layer_binding_keys.contains(key) {
                out.push(Diagnostic::error(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!(
                        "方案 `{}` 临时层 `{layer_id}` 的层触发键 `{}` 不得同时作为任意层的绑定触发器",
                        self.name,
                        key.display_label()
                    ),
                ));
            }
        }
        out
    }

    /// 深拷贝绑定/层并重新生成 ID；不复制宏本体（仍引用同一批 macroId）。
    #[allow(clippy::too_many_arguments)]
    pub fn duplicated(
        &self,
        new_id: String,
        new_name: String,
        new_binding_ids: Vec<String>,
        new_layer_ids: Vec<String>,
        now_iso: &str,
        order: i32,
    ) -> Self {
        let mut binding_cursor = 0usize;
        let mut next_binding_id = |src: &Binding| -> String {
            let id = new_binding_ids
                .get(binding_cursor)
                .cloned()
                .unwrap_or_else(|| src.id.clone());
            binding_cursor += 1;
            id
        };
        let bindings: Vec<Binding> = self
            .bindings
            .iter()
            .map(|b| {
                let mut cloned = b.clone();
                cloned.id = next_binding_id(b);
                cloned
            })
            .collect();
        let layers: Vec<ProfileLayer> = self
            .layers
            .iter()
            .enumerate()
            .map(|(i, layer)| ProfileLayer {
                id: new_layer_ids
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| layer.id.clone()),
                name: layer.name.clone(),
                hold_trigger: layer.hold_trigger.clone(),
                bindings: layer
                    .bindings
                    .iter()
                    .map(|b| {
                        let mut cloned = b.clone();
                        cloned.id = next_binding_id(b);
                        cloned
                    })
                    .collect(),
                created_at: now_iso.to_string(),
                updated_at: now_iso.to_string(),
            })
            .collect();
        Self {
            id: new_id,
            name: new_name,
            notes: self.notes.clone(),
            order,
            bindings,
            created_at: now_iso.to_string(),
            updated_at: now_iso.to_string(),
            auto_switch_rule: self.auto_switch_rule.clone(),
            layers,
        }
    }
}

/// 在现有名称集合中为 `desired` 生成不重名的名称（重名自动追加 ` (2)`、` (3)`…）。
pub fn unique_name(existing: &[String], desired: &str, fallback_prefix: &str) -> String {
    let base = if desired.trim().is_empty() {
        fallback_prefix
    } else {
        desired.trim()
    };
    if !existing.iter().any(|n| n == base) {
        return base.to_string();
    }
    for n in 2u32..=10_000 {
        let candidate = format!("{base} ({n})");
        if !existing.iter().any(|x| x == &candidate) {
            return candidate;
        }
    }
    format!("{base} ({})", now_suffix())
}

fn now_suffix() -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{n}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MacroReference {
    pub profile_id: String,
    pub profile_name: String,
    pub binding_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DanglingReference {
    pub profile_id: String,
    pub binding_id: String,
    pub macro_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub schema_version: u32,
    pub active_profile_id: String,
    pub master_enabled: bool,
    pub macros: BTreeMap<String, MacroDefinition>,
    pub profiles: Vec<Profile>,
    pub settings: AppSettings,
}

impl AppConfig {
    pub fn new_default(now_iso: &str, default_profile_id: &str) -> Self {
        let profile = Profile {
            id: default_profile_id.to_string(),
            name: "默认方案".to_string(),
            notes: String::new(),
            order: 0,
            bindings: Vec::new(),
            created_at: now_iso.to_string(),
            updated_at: now_iso.to_string(),
            auto_switch_rule: ProfileAutoSwitchRule::default(),
            layers: Vec::new(),
        };
        Self {
            schema_version: crate::CONFIG_SCHEMA_VERSION,
            active_profile_id: default_profile_id.to_string(),
            // PRD 12.1 持久化默认 masterEnabled=true；运行时启动是否启用由 restore_master_state_on_launch 控制
            master_enabled: true,
            macros: BTreeMap::new(),
            profiles: vec![profile],
            settings: AppSettings::default(),
        }
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn profile_mut(&mut self, id: &str) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    pub fn sorted_profiles(&self) -> Vec<&Profile> {
        let mut list: Vec<&Profile> = self.profiles.iter().collect();
        list.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    pub fn validate(&self, check_programs: bool) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        if self.schema_version > crate::CONFIG_SCHEMA_VERSION {
            out.push(Diagnostic::error(
                codes::CONFIG_VERSION_TOO_NEW,
                format!(
                    "配置 schemaVersion={} 高于当前软件支持的版本 {}，拒绝写入覆盖",
                    self.schema_version,
                    crate::CONFIG_SCHEMA_VERSION
                ),
            ));
            return out;
        }
        if self.schema_version != crate::CONFIG_SCHEMA_VERSION {
            out.push(Diagnostic::error(
                codes::CONFIG_SCHEMA_INVALID,
                format!(
                    "配置 schemaVersion={} 非法（当前版本 {}）",
                    self.schema_version,
                    crate::CONFIG_SCHEMA_VERSION
                ),
            ));
        }
        if self.profiles.is_empty() {
            out.push(Diagnostic::error(
                codes::PROFILE_MIN_REQUIRED,
                "至少需要保留 1 套方案",
            ));
        }
        if self.profiles.len() > MAX_PROFILES {
            out.push(Diagnostic::error(
                codes::PROFILE_LIMIT_EXCEEDED,
                format!("方案数量超过上限 {MAX_PROFILES}"),
            ));
        }
        if self.macros.len() > MAX_MACROS {
            out.push(Diagnostic::error(
                codes::MACRO_LIMIT_EXCEEDED,
                format!("宏库数量超过上限 {MAX_MACROS}"),
            ));
        }
        if self.profile(&self.active_profile_id).is_none() {
            out.push(Diagnostic::error(
                codes::PROFILE_NOT_FOUND,
                format!(
                    "activeProfileId `{}` 不存在于方案列表中",
                    self.active_profile_id
                ),
            ));
        }

        out.extend(self.settings.validate());

        let mut pids = HashSet::new();
        for p in &self.profiles {
            if !pids.insert(p.id.as_str()) {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("方案 id 重复：{}", p.id),
                ));
            }
            out.extend(p.validate());
        }

        for (key, m) in &self.macros {
            if key != &m.id {
                out.push(Diagnostic::error(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("宏 map 键 `{key}` 与宏自身 id `{}` 不一致", m.id),
                ));
            }
            out.extend(m.validate(check_programs));
        }
        let default_pid = self.settings.auto_switch.default_profile_id.trim();
        if !default_pid.is_empty() && self.profile(default_pid).is_none() {
            out.push(Diagnostic::warning(
                codes::PROFILE_NOT_FOUND,
                format!(
                    "autoSwitch.defaultProfileId `{default_pid}` 不存在，自动切换将回退到 order 最小的一套方案"
                ),
            ));
        }
        out
    }

    pub fn macro_references(&self, macro_id: &str) -> Vec<MacroReference> {
        let mut refs = Vec::new();
        for p in &self.profiles {
            for b in &p.bindings {
                if b.required_macro_ids().contains(&macro_id) {
                    refs.push(MacroReference {
                        profile_id: p.id.clone(),
                        profile_name: p.name.clone(),
                        binding_id: b.id.clone(),
                    });
                }
            }
            for layer in &p.layers {
                for b in &layer.bindings {
                    if b.required_macro_ids().contains(&macro_id) {
                        refs.push(MacroReference {
                            profile_id: p.id.clone(),
                            profile_name: format!("{} · {}", p.name, layer.name),
                            binding_id: b.id.clone(),
                        });
                    }
                }
            }
        }
        refs
    }

    pub fn dangling_references(&self) -> Vec<DanglingReference> {
        let mut out = Vec::new();
        for p in &self.profiles {
            for b in &p.bindings {
                for mid in b.required_macro_ids() {
                    if !self.macros.contains_key(mid) {
                        out.push(DanglingReference {
                            profile_id: p.id.clone(),
                            binding_id: b.id.clone(),
                            macro_id: mid.to_string(),
                        });
                    }
                }
            }
            for layer in &p.layers {
                for b in &layer.bindings {
                    for mid in b.required_macro_ids() {
                        if !self.macros.contains_key(mid) {
                            out.push(DanglingReference {
                                profile_id: p.id.clone(),
                                binding_id: b.id.clone(),
                                macro_id: mid.to_string(),
                            });
                        }
                    }
                }
            }
        }
        out
    }

    /// 删除绑定中所有引用 `macro_id` 的绑定或移除成对分支（含临时层，供 `delete_macro(unbindReferences=true)` 使用）。
    pub fn remove_macro_references(&mut self, macro_id: &str) {
        fn clean_bindings(bindings: Vec<Binding>, macro_id: &str) -> Vec<Binding> {
            let mut kept = Vec::with_capacity(bindings.len());
            for mut b in bindings {
                let mut drop_binding = false;
                if b.macro_id.as_deref() == Some(macro_id) {
                    drop_binding = true;
                }
                if b.on_press_macro_id.as_deref() == Some(macro_id) {
                    b.on_press_macro_id = None;
                }
                if b.on_release_macro_id.as_deref() == Some(macro_id) {
                    b.on_release_macro_id = None;
                }
                if b.mode == PlaybackMode::PressReleasePair
                    && b.on_press_macro_id.is_none()
                    && b.on_release_macro_id.is_none()
                {
                    drop_binding = true;
                }
                if !drop_binding {
                    kept.push(b);
                }
            }
            kept
        }
        for p in &mut self.profiles {
            let base = std::mem::take(&mut p.bindings);
            p.bindings = clean_bindings(base, macro_id);
            for layer in &mut p.layers {
                let lb = std::mem::take(&mut layer.bindings);
                layer.bindings = clean_bindings(lb, macro_id);
            }
        }
    }
}

/// 由 `MAX_SOURCE_UTF16_UNITS` 相关的文本长度上限检查接口（供名称长度防御使用）。
pub const MAX_NAME_CHARS: usize = 128;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn binding_rules_and_serde_null_shape() {
        let mut b = Binding::new(
            "b1",
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            PlaybackMode::OnPress,
        );
        b.macro_id = Some("m1".into());
        assert!(b.validate().is_empty());
        assert!(b.block_original);
        assert!(b.repeat_interval_ms >= 1);
        let v = serde_json::to_value(&b).unwrap();
        assert_eq!(v["macroId"], "m1");
        assert_eq!(v["onPressMacroId"], serde_json::Value::Null);
        assert_eq!(v["onReleaseMacroId"], serde_json::Value::Null);

        // PRD 10.2 JSON 直接反序列化（示例含 mode=holdRepeat, repeatIntervalMs=10）
        let raw = json!({
            "id": "binding-uuid",
            "trigger": { "type": "mouse_button", "button": "X1" },
            "mode": "holdRepeat",
            "blockOriginal": true,
            "retriggerPolicy": "ignoreIfRunning",
            "repeatIntervalMs": 10,
            "macroId": "macro-uuid",
            "onPressMacroId": null,
            "onReleaseMacroId": null
        });
        let parsed: Binding = serde_json::from_value(raw).unwrap();
        assert!(parsed.interval_includes_body_delay);
        assert!(parsed.validate().is_empty());

        // Pair 规则
        let mut pair = Binding::new(
            "p1",
            TriggerSpec::mouse(PhysicalMouseButton::X2),
            PlaybackMode::PressReleasePair,
        );
        assert!(!pair.validate().is_empty()); // 两个都空 -> 非法
        pair.on_press_macro_id = Some("mp".into());
        assert!(pair.validate().is_empty());
        pair.macro_id = Some("should-be-null".into());
        assert!(!pair.validate().is_empty());

        // 裸字母键盘触发器禁止
        let bare = Binding::new(
            "b2",
            TriggerSpec::KeyboardHotkey {
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
                key: KeyRef::named("A"),
            },
            PlaybackMode::OnPress,
        );
        assert!(bare
            .validate()
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));
    }

    #[test]
    fn left_right_and_defaults() {
        let left = TriggerSpec::mouse(PhysicalMouseButton::Left);
        let b = Binding::new("x", left, PlaybackMode::OnPress);
        assert!(!b.block_original);
        let x1 = Binding::new(
            "y",
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            PlaybackMode::HoldRepeat,
        );
        assert!(x1.block_original);
        let mut fk = Binding::new(
            "fk",
            TriggerSpec::KeyboardHotkey {
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
                key: KeyRef::named("F8"),
            },
            PlaybackMode::OnPress,
        );
        fk.macro_id = Some("m1".into());
        assert!(fk.validate().is_empty());
        assert!(!fk.block_original);
    }

    #[test]
    fn keyboard_trigger_requires_non_zero_vk_even_for_valid_scancode_keyref() {
        // 未命中键名表的扫描码（0x76 非扩展，或 0x01 extended=true）允许用于 IR 动作，但 vk=0 不可作触发器
        for key in [
            KeyRef::scan_code(0x76, false),
            KeyRef::scan_code(0x01, true),
        ] {
            let t = TriggerSpec::KeyboardHotkey {
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
                key: key.clone(),
            };
            assert!(t
                .validate()
                .iter()
                .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));
            assert!(t.equivalence_key().is_none());
            assert!(t.keyboard_lookup_key().is_none());
            let combo = HotkeyCombo::new(key, true, false, false, false);
            assert!(combo.lookup_key().is_none());
        }

        // 已知扫描码（30 -> A, vk=0x41）带 Ctrl 可正常作为键盘触发器
        let known_sc = TriggerSpec::KeyboardHotkey {
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
            key: KeyRef::scan_code(30, false),
        };
        assert!(known_sc.validate().is_empty());
        assert_eq!(known_sc.keyboard_lookup_key().map(|k| k.vk), Some(0x41));

        // PAUSE 命名键 vk=0x13 非 0，仍可正常作为键盘触发器
        let pause_t = TriggerSpec::KeyboardHotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            key: KeyRef::named("PAUSE"),
        };
        assert!(pause_t.validate().is_empty());
    }

    #[test]
    fn settings_hotkey_conflicts_and_emergency_required() {
        let mut s = AppSettings::default();
        assert!(s.validate().is_empty());
        assert_eq!(s.hotkeys.master_toggle.display_label(), "Ctrl+Alt+M");
        assert_eq!(
            s.hotkeys.emergency_stop.display_label(),
            "Ctrl+Alt+Shift+F12"
        );

        // 冲突：把总开关改成和下一方案一样
        s.hotkeys.master_toggle = s.hotkeys.next_profile.clone();
        assert!(s
            .hotkeys
            .validate()
            .iter()
            .any(|d| d.code == codes::HOTKEY_CONFLICT));

        // 急停改成裸字母 -> 拒绝
        s.hotkeys.emergency_stop = HotkeyCombo::new(KeyRef::named("K"), false, false, false, false);
        assert!(s
            .hotkeys
            .validate()
            .iter()
            .any(|d| d.code == codes::EMERGENCY_HOTKEY_REQUIRED));
    }

    #[test]
    fn profile_conflict_and_config_dangling_and_refs() {
        let mut cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p-default");
        assert!(cfg.validate(true).is_empty());

        let b1 = {
            let mut b = Binding::new(
                "b1",
                TriggerSpec::mouse(PhysicalMouseButton::X1),
                PlaybackMode::OnPress,
            );
            b.macro_id = Some("missing-macro".into());
            b
        };
        let b2 = {
            let mut b = Binding::new(
                "b2",
                TriggerSpec::mouse(PhysicalMouseButton::X1),
                PlaybackMode::Toggle,
            );
            b.macro_id = Some("other".into());
            b
        };
        cfg.profiles[0].bindings = vec![b1, b2];
        let errs = cfg.validate(false);
        assert!(errs
            .iter()
            .any(|d| d.code == codes::BINDING_TRIGGER_CONFLICT));
        assert_eq!(cfg.dangling_references().len(), 2);

        cfg.profiles[0].bindings.pop();
        assert_eq!(cfg.dangling_references().len(), 1);
        cfg.remove_macro_references("missing-macro");
        assert!(cfg.profiles[0].bindings.is_empty());
    }

    #[test]
    fn unique_name_appends_suffix() {
        let existing = vec!["方案".to_string(), "方案 (2)".to_string()];
        assert_eq!(unique_name(&existing, "方案", "未命名"), "方案 (3)");
        assert_eq!(unique_name(&existing, "", "未命名"), "未命名");
    }

    #[test]
    fn execution_mode_defaults_to_static_ir_and_runtime_validation_rules() {
        // 旧 JSON 缺少 executionMode 字段时按 staticIr 加载（向后兼容）
        let legacy = json!({
            "id": "m-old",
            "name": "旧宏",
            "notes": "",
            "revision": 1,
            "irVersion": 1,
            "origin": {
                "adapterId": "xmbc.simkeys",
                "adapterVersion": "1.0.0",
                "sourceKind": "xmbc",
                "sourceHash": "a".repeat(64),
                "importedAt": "2026-12-29T00:00:00Z"
            },
            "defaults": { "clickHoldMs": 10 },
            "program": { "irVersion": 1, "root": { "type": "sequence", "steps": [] } }
        });
        let parsed: MacroDefinition = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.execution_mode, ExecutionMode::StaticIr);
        let value = serde_json::to_value(&parsed).unwrap();
        assert_eq!(value["executionMode"], "staticIr");

        // 运行时宏：必须保留非空 sourceText 且 program 必须为空 sequence 占位
        let mut runtime = parsed.clone();
        runtime.execution_mode = ExecutionMode::LuaRuntime;
        assert!(runtime
            .validate(true)
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));
        runtime.source_text = Some("function OnEvent(e, a) end".to_string());
        assert!(
            runtime.validate(true).is_empty(),
            "{:?}",
            runtime.validate(true)
        );
        runtime.program = IrProgram::sequence(vec![crate::ir::IrNode::DelayMs { ms: 1 }]);
        assert!(runtime
            .validate(true)
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));
        let v = serde_json::to_value(&runtime).unwrap();
        assert_eq!(v["executionMode"], "luaRuntime");
        let round: MacroDefinition = serde_json::from_value(v).unwrap();
        assert_eq!(round.execution_mode, ExecutionMode::LuaRuntime);
    }

    #[test]
    fn duplicate_single_macro_rules_rejected_cleanly() {
        let mut b = Binding::new(
            "b",
            TriggerSpec::mouse(PhysicalMouseButton::X1),
            PlaybackMode::OnPress,
        );
        b.macro_id = Some("m".into());
        assert!(b.validate().is_empty());
        b.on_press_macro_id = Some("bad".into());
        assert_eq!(b.validate().len(), 1);
    }

    fn layer_binding(id: &str, trigger: TriggerSpec) -> Binding {
        let mut b = Binding::new(id, trigger, PlaybackMode::OnPress);
        b.macro_id = Some("m1".into());
        b
    }

    fn sample_layer(
        id: &str,
        name: &str,
        button: PhysicalMouseButton,
        bindings: Vec<Binding>,
    ) -> ProfileLayer {
        ProfileLayer {
            id: id.to_string(),
            name: name.to_string(),
            hold_trigger: TriggerSpec::mouse(button),
            bindings,
            created_at: "2026-12-30T00:00:00Z".to_string(),
            updated_at: "2026-12-30T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn profile_layers_validation_and_legacy_compat() {
        // 旧 JSON 缺少 layers 字段时按空列表加载，并序列化往返保持空层
        let legacy = json!({
            "id": "p-old",
            "name": "旧方案",
            "notes": "",
            "order": 0,
            "bindings": [],
            "createdAt": "2026-12-29T00:00:00Z",
            "updatedAt": "2026-12-29T00:00:00Z"
        });
        let mut p: Profile = serde_json::from_value(legacy).unwrap();
        assert!(p.layers.is_empty());
        assert!(p.validate().is_empty());
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["layers"], json!([]));
        let round: Profile = serde_json::from_value(v).unwrap();
        assert!(round.layers.is_empty());

        // 合法层配置：层触发 X1，层内 Middle 覆盖，基础 X2
        p.bindings = vec![layer_binding(
            "b-base",
            TriggerSpec::mouse(PhysicalMouseButton::X2),
        )];
        p.layers = vec![sample_layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_binding(
                "b-l1",
                TriggerSpec::mouse(PhysicalMouseButton::Middle),
            )],
        )];
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        let v = serde_json::to_value(&p).unwrap();
        let round: Profile = serde_json::from_value(v).unwrap();
        assert_eq!(round.layers.len(), 1);
        assert_eq!(round.layers[0].bindings[0].id, "b-l1");
        assert_eq!(
            round.layers[0].hold_trigger,
            TriggerSpec::mouse(PhysicalMouseButton::X1)
        );

        // 非法层触发键：左键/右键/键盘组合
        for bad in [
            TriggerSpec::mouse(PhysicalMouseButton::Left),
            TriggerSpec::mouse(PhysicalMouseButton::Right),
            TriggerSpec::KeyboardHotkey {
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
                key: KeyRef::named("F8"),
            },
        ] {
            let mut bad_p = p.clone();
            bad_p.layers[0].hold_trigger = bad;
            assert!(bad_p
                .validate()
                .iter()
                .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID && d.is_error()));
        }

        // 层触发键与基础绑定冲突
        let mut c1 = p.clone();
        c1.bindings.push(layer_binding(
            "b-x1",
            TriggerSpec::mouse(PhysicalMouseButton::X1),
        ));
        assert!(c1
            .validate()
            .iter()
            .any(|d| d.code == codes::BINDING_TRIGGER_CONFLICT));

        // 两个层使用相同层触发键
        let mut c2 = p.clone();
        c2.layers.push(sample_layer(
            "l2",
            "第二层",
            PhysicalMouseButton::X1,
            Vec::new(),
        ));
        assert!(c2
            .validate()
            .iter()
            .any(|d| d.code == codes::BINDING_TRIGGER_CONFLICT));

        // 层内绑定使用层触发键（任意层）
        let mut c3 = p.clone();
        c3.layers[0].bindings.push(layer_binding(
            "b-bad",
            TriggerSpec::mouse(PhysicalMouseButton::X1),
        ));
        assert!(c3
            .validate()
            .iter()
            .any(|d| d.code == codes::BINDING_TRIGGER_CONFLICT));

        // 层内绑定触发器重复
        let mut c4 = p.clone();
        c4.layers[0].bindings.push(layer_binding(
            "b-dup",
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
        ));
        assert!(c4
            .validate()
            .iter()
            .any(|d| d.code == codes::BINDING_TRIGGER_CONFLICT));

        // 层名空/超长/层 id 重复
        let mut c5 = p.clone();
        c5.layers[0].name = "  ".into();
        assert!(c5
            .validate()
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));
        let mut c6 = p.clone();
        c6.layers[0].name = "名".repeat(MAX_LAYER_NAME_CHARS + 1);
        assert!(c6
            .validate()
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));
        let mut c7 = p.clone();
        c7.layers.push(sample_layer(
            "l1",
            "重复 id",
            PhysicalMouseButton::X2,
            Vec::new(),
        ));
        assert!(c7
            .validate()
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));

        // 层内绑定自身校验沿用基础规则（成对模式两支全空非法）
        let mut c8 = p.clone();
        let mut bad_pair = Binding::new(
            "b-pair",
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
            PlaybackMode::PressReleasePair,
        );
        bad_pair.on_press_macro_id = None;
        bad_pair.on_release_macro_id = None;
        c8.layers[0].bindings = vec![bad_pair];
        assert!(c8
            .validate()
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID));

        // 层数超过上限
        let mut c9 = p.clone();
        for i in 0..MAX_LAYERS_PER_PROFILE {
            c9.layers.push(sample_layer(
                &format!("lx-{i}"),
                &format!("层{i}"),
                PhysicalMouseButton::Middle,
                Vec::new(),
            ));
        }
        assert!(c9
            .validate()
            .iter()
            .any(|d| d.code == codes::CONFIG_SCHEMA_INVALID && d.message.contains("超过上限")));
    }

    #[test]
    fn profile_layer_duplicate_and_macro_reference_cleanup() {
        let mut cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p-default");
        cfg.profiles[0].bindings = vec![layer_binding(
            "b-base",
            TriggerSpec::mouse(PhysicalMouseButton::X2),
        )];
        cfg.profiles[0].layers = vec![sample_layer(
            "l1",
            "Fn 层",
            PhysicalMouseButton::X1,
            vec![layer_binding(
                "b-layer",
                TriggerSpec::mouse(PhysicalMouseButton::Middle),
            )],
        )];
        // 层内绑定宏引用计入悬空引用与引用列表
        let dangling = cfg.dangling_references();
        assert_eq!(dangling.len(), 2);
        let refs = cfg.macro_references("m1");
        assert_eq!(refs.len(), 2);
        assert!(refs
            .iter()
            .any(|r| r.binding_id == "b-layer" && r.profile_name.contains("Fn 层")));

        // 删除宏引用会清理层内绑定但保留层本体
        cfg.remove_macro_references("m1");
        assert!(cfg.profiles[0].bindings.is_empty());
        assert_eq!(cfg.profiles[0].layers.len(), 1);
        assert!(cfg.profiles[0].layers[0].bindings.is_empty());

        // 复制方案重新生成层 id 与层内绑定 id（仍共享宏引用）
        let src = Profile {
            id: "p-src".into(),
            name: "源".into(),
            notes: String::new(),
            order: 0,
            bindings: vec![layer_binding(
                "b-base",
                TriggerSpec::mouse(PhysicalMouseButton::X2),
            )],
            created_at: String::new(),
            updated_at: String::new(),
            auto_switch_rule: ProfileAutoSwitchRule::default(),
            layers: vec![sample_layer(
                "l-src",
                "Fn 层",
                PhysicalMouseButton::X1,
                vec![layer_binding(
                    "b-layer",
                    TriggerSpec::mouse(PhysicalMouseButton::Middle),
                )],
            )],
        };
        let dup = src.duplicated(
            "p-new".into(),
            "副本".into(),
            vec!["b-new-base".into(), "b-new-layer".into()],
            vec!["l-new".into()],
            "2026-12-30T00:00:00Z",
            1,
        );
        assert_eq!(dup.bindings[0].id, "b-new-base");
        assert_eq!(dup.layers[0].id, "l-new");
        assert_eq!(dup.layers[0].bindings[0].id, "b-new-layer");
        assert_eq!(dup.layers[0].bindings[0].macro_id.as_deref(), Some("m1"));
        assert_eq!(
            dup.layers[0].hold_trigger,
            TriggerSpec::mouse(PhysicalMouseButton::X1)
        );
    }
}
