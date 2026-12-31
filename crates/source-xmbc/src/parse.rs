//! XMBC SimKeys 适配器 `XmbcAdapter`：轻量识别 `detect` 与白名单解析 `parse`（契约 7.3 / ADR 0003）。

use std::collections::HashSet;

use core_types::error_codes as codes;
use core_types::external_launch::normalize_external_launch_path;
use core_types::keys::ascii_char_to_stroke;
use core_types::{
    cancelled_outcome, is_parse_cancelled, BindingDefaults, DetectionResult, ExportPreviewStatus,
    IrNode, IrProgram, KeyRef, MacroMouseButton, MacroSourceAdapter, ParseOptions, ParseOutcome,
    ParsedMacroCandidate, PlaybackMode, ProgramValidator, SourceInput, MAX_HOLD_MS,
};

use crate::{check_input_size, export_xmbc, ADAPTER_ID, ADAPTER_VERSION, DISPLAY_NAME};

/// 待生效修饰键固定按下全序（松开按逆序；契约 7.3 第 1 条）。
pub(crate) const MODIFIER_PRESS_ORDER: [&str; 8] = [
    "LCTRL", "RCTRL", "LALT", "RALT", "LSHIFT", "RSHIFT", "LWIN", "RWIN",
];

const PARAM_TAG_HEADS: &[&str] = &[
    "WAIT", "WAITMS", "HOLD", "HOLDMS", "VKC", "EXT", "SC", "SCE", "MADD",
];

const UNSUPPORTED_TAG_HEADS: &[&str] = &[
    "BRIGHTNESS+",
    "BRIGHTNESS-",
    "MXADD",
    "MYADD",
    "MXSET",
    "MYSET",
    "NUMLOCKON",
    "NUMLOCKOFF",
    "CAPSLOCKON",
    "CAPSLOCKOFF",
    "SCROLLLOCKON",
    "SCROLLLOCKOFF",
];

const MAX_WAIT_OR_HOLD_SECONDS: i64 = 600;
const MAX_DELAY_OR_HOLD_MS: i64 = 600_000;
const MAX_RELATIVE_AXIS: i64 = 1_000_000;

fn modifier_tag_to_canonical(tag_head: &str) -> Option<&'static str> {
    match tag_head {
        "CTRL" => Some("LCTRL"),
        "RCTRL" => Some("RCTRL"),
        "ALT" => Some("LALT"),
        "RALT" => Some("RALT"),
        "SHIFT" => Some("LSHIFT"),
        "RSHIFT" => Some("RSHIFT"),
        "LWIN" => Some("LWIN"),
        "RWIN" => Some("RWIN"),
        _ => None,
    }
}

/// 严格 XMBC 可点击具名标签白名单（不含 `{ENTER}`/`{ESC}`/`{LCTRL}`/`{F01}` 等非官方写法）。
fn named_target_tag(tag_head: &str) -> Option<&'static str> {
    match tag_head {
        "APPS" => Some("APPS"),
        "DEL" => Some("DEL"),
        "INS" => Some("INS"),
        "PGUP" => Some("PGUP"),
        "PGDN" => Some("PGDN"),
        "HOME" => Some("HOME"),
        "END" => Some("END"),
        "RETURN" => Some("RETURN"),
        "ESCAPE" => Some("ESCAPE"),
        "BACKSPACE" => Some("BACKSPACE"),
        "TAB" => Some("TAB"),
        "SPACE" => Some("SPACE"),
        "CAPSLOCK" => Some("CAPSLOCK"),
        "NUMLOCK" => Some("NUMLOCK"),
        "SCROLLLOCK" => Some("SCROLLLOCK"),
        "BREAK" => Some("BREAK"),
        "CTRLBREAK" => Some("CTRLBREAK"),
        "PRTSCN" => Some("PRTSCN"),
        "PAUSE" => Some("PAUSE"),
        "UP" => Some("UP"),
        "DOWN" => Some("DOWN"),
        "LEFT" => Some("LEFT"),
        "RIGHT" => Some("RIGHT"),
        "F1" => Some("F1"),
        "F2" => Some("F2"),
        "F3" => Some("F3"),
        "F4" => Some("F4"),
        "F5" => Some("F5"),
        "F6" => Some("F6"),
        "F7" => Some("F7"),
        "F8" => Some("F8"),
        "F9" => Some("F9"),
        "F10" => Some("F10"),
        "F11" => Some("F11"),
        "F12" => Some("F12"),
        "F13" => Some("F13"),
        "F14" => Some("F14"),
        "F15" => Some("F15"),
        "F16" => Some("F16"),
        "F17" => Some("F17"),
        "F18" => Some("F18"),
        "F19" => Some("F19"),
        "F20" => Some("F20"),
        "F21" => Some("F21"),
        "F22" => Some("F22"),
        "F23" => Some("F23"),
        "F24" => Some("F24"),
        "NUM0" => Some("NUM0"),
        "NUM1" => Some("NUM1"),
        "NUM2" => Some("NUM2"),
        "NUM3" => Some("NUM3"),
        "NUM4" => Some("NUM4"),
        "NUM5" => Some("NUM5"),
        "NUM6" => Some("NUM6"),
        "NUM7" => Some("NUM7"),
        "NUM8" => Some("NUM8"),
        "NUM9" => Some("NUM9"),
        "NUM+" => Some("NUMADD"),
        "NUM-" => Some("NUMSUB"),
        "NUM*" => Some("NUMMUL"),
        "NUM." => Some("NUMDEC"),
        "NUM/" => Some("NUMDIV"),
        "NUMENTER" => Some("NUMENTER"),
        // 媒体键（官方 2.20.5）：{MEDIAPLAY}/{MEDIASTOP}/{MEDIANEXT}/{MEDIAPREV}
        "MEDIAPLAY" => Some("MEDIAPLAY"),
        "MEDIASTOP" => Some("MEDIASTOP"),
        "MEDIANEXT" => Some("MEDIANEXT"),
        "MEDIAPREV" => Some("MEDIAPREV"),
        // 音量键：{VOL+}/{VOL-}/{MUTE}
        "VOL+" => Some("VOLUMEUP"),
        "VOL-" => Some("VOLUMEDOWN"),
        "MUTE" => Some("VOLUMEMUTE"),
        // 浏览器键：{BACK}/{FORWARD}/{STOP}/{REFRESH}/{WEBHOME}/{SEARCH}/{FAVORITES}
        "BACK" => Some("BROWSERBACK"),
        "FORWARD" => Some("BROWSERFORWARD"),
        "STOP" => Some("BROWSERSTOP"),
        "REFRESH" => Some("BROWSERREFRESH"),
        "WEBHOME" => Some("BROWSERHOME"),
        "SEARCH" => Some("BROWSERSEARCH"),
        "FAVORITES" => Some("BROWSERFAVORITES"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MouseTagAction {
    Click(MacroMouseButton),
    Down(MacroMouseButton),
    Up(MacroMouseButton),
    WheelVertical(i32),
    WheelHorizontal(i32),
}

/// 返回 `(鼠标动作, 兼容别名建议对应的规范标签)`；非兼容别名时第二项为 `None`。
fn mouse_tag_action(tag_head: &str) -> Option<(MouseTagAction, Option<&'static str>)> {
    let (action, alias_for) = match tag_head {
        "LMB" => (MouseTagAction::Click(MacroMouseButton::Left), None),
        "RMB" => (MouseTagAction::Click(MacroMouseButton::Right), None),
        "MMB" => (MouseTagAction::Click(MacroMouseButton::Middle), None),
        "MB4" => (MouseTagAction::Click(MacroMouseButton::X1), None),
        "MB5" => (MouseTagAction::Click(MacroMouseButton::X2), None),
        "LMBD" => (MouseTagAction::Down(MacroMouseButton::Left), None),
        "LMBU" => (MouseTagAction::Up(MacroMouseButton::Left), None),
        "RMBD" => (MouseTagAction::Down(MacroMouseButton::Right), None),
        "RMBU" => (MouseTagAction::Up(MacroMouseButton::Right), None),
        "MMBD" => (MouseTagAction::Down(MacroMouseButton::Middle), None),
        "MMBU" => (MouseTagAction::Up(MacroMouseButton::Middle), None),
        "MB4D" => (MouseTagAction::Down(MacroMouseButton::X1), None),
        "MB4U" => (MouseTagAction::Up(MacroMouseButton::X1), None),
        "MB5D" => (MouseTagAction::Down(MacroMouseButton::X2), None),
        "MB5U" => (MouseTagAction::Up(MacroMouseButton::X2), None),
        "XMB1" => (MouseTagAction::Click(MacroMouseButton::X1), Some("{MB4}")),
        "XMB2" => (MouseTagAction::Click(MacroMouseButton::X2), Some("{MB5}")),
        "XMB1D" => (MouseTagAction::Down(MacroMouseButton::X1), Some("{MB4}")),
        "XMB1U" => (MouseTagAction::Up(MacroMouseButton::X1), Some("{MB4}")),
        "XMB2D" => (MouseTagAction::Down(MacroMouseButton::X2), Some("{MB5}")),
        "XMB2U" => (MouseTagAction::Up(MacroMouseButton::X2), Some("{MB5}")),
        "MWUP" => (MouseTagAction::WheelVertical(1), None),
        "MWDN" => (MouseTagAction::WheelVertical(-1), None),
        "TILTL" => (MouseTagAction::WheelHorizontal(-1), None),
        "TILTR" => (MouseTagAction::WheelHorizontal(1), None),
        _ => return None,
    };
    Some((action, alias_for))
}

fn is_known_xmbc_tag_head(tag_head: &str) -> bool {
    tag_head == "CLEAR"
        || launch_style_for_tag_head(tag_head).is_some()
        || tag_head == "RUNADM"
        || tag_head == "PRESS"
        || tag_head == "RELEASE"
        || modifier_tag_to_canonical(tag_head).is_some()
        || named_target_tag(tag_head).is_some()
        || mouse_tag_action(tag_head).is_some()
        || PARAM_TAG_HEADS.contains(&tag_head)
}

/// `{RUN*:...}` 标签头到窗口样式的映射（`{RUNADM}` 永远拒绝，不在其中）。
fn launch_style_for_tag_head(tag_head: &str) -> Option<core_types::LaunchStyle> {
    match tag_head {
        "RUN" => Some(core_types::LaunchStyle::Normal),
        "RUNHID" => Some(core_types::LaunchStyle::Hidden),
        "RUNMAX" => Some(core_types::LaunchStyle::Maximized),
        "RUNMIN" => Some(core_types::LaunchStyle::Minimized),
        "RUNINA" => Some(core_types::LaunchStyle::NoActivate),
        _ => None,
    }
}

enum AbortReason {
    Cancelled,
    Failed(Box<core_types::Diagnostic>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyRunKind {
    Press,
    Release,
}

struct TagParser<'a> {
    source: &'a str,
    text: &'a str,
    base_byte: usize,
    options: &'a ParseOptions,
    pos: usize,
    steps: Vec<IrNode>,
    pending_modifiers: HashSet<&'static str>,
    pending_hold_ms: Option<u32>,
    last_modifier_span: Option<(usize, usize)>,
    has_non_ascii_text: bool,
    alias_mb4_used: bool,
    alias_mb5_used: bool,
    chars_since_cancel_check: u32,
    cancel_hook: Option<&'a mut (dyn FnMut() + 'a)>,
    /// 当前处于 `{PRESS}` / `{RELEASE}` run 模式时的种类；普通模式为 `None`。
    key_run: Option<KeyRunKind>,
    /// 本轮 run 是否已经产出至少一个键盘按键。
    key_run_produced: bool,
    /// 开启本轮 run 的标签名与 span（用于“后必须紧跟至少一个键盘按键”诊断）。
    key_run_tag: (&'static str, (usize, usize)),
    /// 由 `{PRESS}` 按下且尚未被 `{RELEASE}` 松开的按键（按按下顺序保存）及其 `{PRESS}` 标签 span。
    pressed_keys: Vec<(KeyRef, (usize, usize))>,
    /// 本次解析遇到的合法 `{RUN*:...}` 外部程序路径（用于追加一条授权提示 Warning）。
    launch_app_paths: Vec<String>,
}

impl<'a> TagParser<'a> {
    /// 构造 `Diagnostic`：`start`/`end` 为 `self.text` 内的相对 UTF-8 字节半开区间。
    fn error(
        &self,
        code: &str,
        message: impl Into<String>,
        start: usize,
        end: usize,
        suggestion: &str,
    ) -> core_types::Diagnostic {
        let s = (self.base_byte + start).min(self.source.len());
        let e = (self.base_byte + end).min(self.source.len()).max(s);
        core_types::Diagnostic::error(code, message)
            .with_source(self.source, s, e)
            .with_suggestion(suggestion)
    }

    fn fail(
        &self,
        code: &str,
        message: impl Into<String>,
        start: usize,
        end: usize,
        suggestion: &str,
    ) -> AbortReason {
        AbortReason::Failed(Box::new(self.error(code, message, start, end, suggestion)))
    }

    fn check_cancel_point(&mut self, force: bool) -> bool {
        if !force && self.chars_since_cancel_check < 1024 {
            return false;
        }
        self.chars_since_cancel_check = 0;
        if let Some(hook) = self.cancel_hook.as_deref_mut() {
            hook();
        }
        if let Some(id) = self.options.request_id.as_deref() {
            return is_parse_cancelled(id);
        }
        false
    }

    fn emit_key_tap(&mut self, key: KeyRef, extra_shift: bool) {
        let hold_ms = self
            .pending_hold_ms
            .take()
            .unwrap_or(self.options.click_hold_ms);
        let mut pressed: Vec<&'static str> = Vec::with_capacity(8);
        for m in MODIFIER_PRESS_ORDER {
            if self.pending_modifiers.contains(m) || (extra_shift && m == "LSHIFT") {
                pressed.push(m);
            }
        }
        for &m in &pressed {
            self.steps.push(IrNode::KeyDown {
                key: KeyRef::named(m),
            });
        }
        self.steps.push(IrNode::KeyTap {
            key,
            hold_ms: Some(hold_ms),
        });
        for &m in pressed.iter().rev() {
            self.steps.push(IrNode::KeyUp {
                key: KeyRef::named(m),
            });
        }
        self.pending_modifiers.clear();
        self.last_modifier_span = None;
    }

    fn end_key_run(&mut self) {
        self.key_run = None;
        self.key_run_produced = false;
    }

    /// `{PRESS}` / `{RELEASE}` 后还没有产出任何键盘按键就遇到非按键标签或文本结束。
    fn run_needs_key_error(&self, span: (usize, usize)) -> AbortReason {
        let (tag_name, _) = self.key_run_tag;
        self.fail(
            codes::XMBC_BAD_PARAM,
            format!("{tag_name} 后必须紧跟至少一个键盘按键"),
            span.0,
            span.1,
            "请紧跟在 {PRESS}/{RELEASE} 后写普通字母（如 {PRESS}e...{RELEASE}e）、{SPACE} 等按键标签或 {VKC:n}/{SC:n}/{SCE:n}；鼠标按住/松开请改用 {LMBD}/{LMBU}、{RMBD}/{RMBU} 等标签",
        )
    }

    /// 在 run 模式下产出 KeyDown 或 KeyUp，并维护“已按住键”配对集合。
    fn record_run_key(
        &mut self,
        key: KeyRef,
        key_span: (usize, usize),
        kind: KeyRunKind,
    ) -> Result<(), AbortReason> {
        match kind {
            KeyRunKind::Press => {
                if self.pressed_keys.iter().any(|(k, _)| *k == key) {
                    return Err(self.fail(
                        codes::XMBC_BAD_PARAM,
                        format!(
                            "键 {} 已由之前的 {{PRESS}} 按住，不能重复按下同一键",
                            core_types::display_key(&key)
                        ),
                        key_span.0,
                        key_span.1,
                        "请先使用 {RELEASE} 松开该键后再重新按下（如 {PRESS}e...{RELEASE}e），避免按键卡住",
                    ));
                }
                let origin = self.key_run_tag.1;
                self.steps.push(IrNode::KeyDown { key: key.clone() });
                self.pressed_keys.push((key, origin));
            }
            KeyRunKind::Release => {
                let Some(pos) = self.pressed_keys.iter().position(|(k, _)| *k == key) else {
                    return Err(self.fail(
                        codes::XMBC_BAD_PARAM,
                        format!(
                            "{{RELEASE}} 释放了未由 {{PRESS}} 按住的键 {}",
                            core_types::display_key(&key)
                        ),
                        key_span.0,
                        key_span.1,
                        "请检查 {PRESS} 与 {RELEASE} 是否成对：同一序列内必须先 {PRESS} 同一个按键，再 {RELEASE}",
                    ));
                };
                self.pressed_keys.remove(pos);
                self.steps.push(IrNode::KeyUp { key });
            }
        }
        self.key_run_produced = true;
        Ok(())
    }

    /// 单个键盘按键标签（具名或码值）的统一出口：run 中产出 KeyDown/KeyUp 并结束 run，否则普通 KeyTap。
    fn emit_key_target(&mut self, key: KeyRef, span: (usize, usize)) -> Result<(), AbortReason> {
        if let Some(kind) = self.key_run {
            self.record_run_key(key, span, kind)?;
            self.end_key_run();
        } else {
            self.emit_key_tap(key, false);
        }
        Ok(())
    }

    fn run(&mut self) -> Result<(), AbortReason> {
        if self.check_cancel_point(true) {
            return Err(AbortReason::Cancelled);
        }
        while self.pos < self.text.len() {
            let b = self.text.as_bytes()[self.pos];
            if b == b'{' {
                if self.check_cancel_point(true) {
                    return Err(AbortReason::Cancelled);
                }
                self.parse_brace_tag()?;
                continue;
            }
            self.chars_since_cancel_check = self.chars_since_cancel_check.saturating_add(1);
            if self.check_cancel_point(false) {
                return Err(AbortReason::Cancelled);
            }
            if b == b'}' {
                let p = self.pos;
                return Err(self.fail(
                    codes::XMBC_MALFORMED_BRACE,
                    "文本中存在未属于任何标签的孤立右花括号 `}`",
                    p,
                    p + 1,
                    "请删除多余的 `}`；当前版本不支持花括号转义字面量，文本中不能直接包含裸 `{` 或 `}`",
                ));
            }
            let Some(ch) = self.text[self.pos..].chars().next() else {
                break;
            };
            self.handle_plain_char(ch)?;
        }

        if self.check_cancel_point(true) {
            return Err(AbortReason::Cancelled);
        }
        if self.key_run.is_some() {
            if !self.key_run_produced {
                let (_, span) = self.key_run_tag;
                return Err(self.run_needs_key_error(span));
            }
            self.end_key_run();
        }
        if !self.pressed_keys.is_empty() {
            let names: Vec<String> = self
                .pressed_keys
                .iter()
                .map(|(k, _)| core_types::display_key(k))
                .collect();
            let (s, e) = self
                .pressed_keys
                .last()
                .map(|(_, span)| *span)
                .unwrap_or((0, 0));
            return Err(self.fail(
                codes::XMBC_BAD_PARAM,
                format!(
                    "文本结束时仍有未 {{RELEASE}} 的按键：{}；官方要求同一序列内必须 {{RELEASE}} 你 {{PRESS}} 的每个键",
                    names.join("、")
                ),
                s,
                e,
                "请在文本结束前为每个 {PRESS} 的按键补上对应的 {RELEASE}（如 {PRESS}e{WAITMS:100}{RELEASE}e），避免按键卡住",
            ));
        }
        if !self.pending_modifiers.is_empty() {
            let pending_names: Vec<&str> = MODIFIER_PRESS_ORDER
                .iter()
                .copied()
                .filter(|m| self.pending_modifiers.contains(m))
                .collect();
            let (s, e) = self
                .last_modifier_span
                .unwrap_or((self.text.len().saturating_sub(1), self.text.len()));
            return Err(self.fail(
                codes::XMBC_DANGLING_MODIFIER,
                format!(
                    "文本结束时仍有未消费的待生效修饰键（{}），修饰标签仅作用于下一个键盘按键",
                    pending_names.join("、")
                ),
                s,
                e,
                "请在修饰标签后补充目标按键（如 {CTRL}C），或添加 {CLEAR} 清除未使用的修饰状态",
            ));
        }
        Ok(())
    }

    fn handle_plain_char(&mut self, ch: char) -> Result<(), AbortReason> {
        let p = self.pos;
        match ch {
            '\r' | '\n' => {
                self.pos += ch.len_utf8();
            }
            'a'..='z' | 'A'..='Z' => {
                let end = p + ch.len_utf8();
                let upper = ch.to_ascii_uppercase().to_string();
                if let Some(kind) = self.key_run {
                    self.record_run_key(KeyRef::named(&upper), (p, end), kind)?;
                } else {
                    self.emit_key_tap(KeyRef::named(&upper), false);
                }
                self.pos = end;
            }
            '0'..='9' => {
                let end = p + ch.len_utf8();
                if let Some(kind) = self.key_run {
                    self.record_run_key(KeyRef::named(&ch.to_string()), (p, end), kind)?;
                } else {
                    self.emit_key_tap(KeyRef::named(&ch.to_string()), false);
                }
                self.pos = end;
            }
            ' ' => {
                if let Some(kind) = self.key_run {
                    self.record_run_key(KeyRef::named("SPACE"), (p, p + 1), kind)?;
                } else {
                    self.emit_key_tap(KeyRef::named("SPACE"), false);
                }
                self.pos += 1;
            }
            '\t' => {
                if let Some(kind) = self.key_run {
                    self.record_run_key(KeyRef::named("TAB"), (p, p + 1), kind)?;
                } else {
                    self.emit_key_tap(KeyRef::named("TAB"), false);
                }
                self.pos += 1;
            }
            c if c.is_ascii() => match ascii_char_to_stroke(c) {
                Some(stroke) => {
                    if let Some(kind) = self.key_run {
                        self.record_run_key(stroke.key, (p, p + 1), kind)?;
                    } else {
                        self.emit_key_tap(stroke.key, stroke.shift);
                    }
                    self.pos += 1;
                }
                None => {
                    let code_u32 = ch as u32;
                    return Err(self.fail(
                        codes::XMBC_BAD_PARAM,
                        format!(
                            "文本含不支持的 ASCII 控制字符 U+{code_u32:04X}（字节偏移 {p}），无法映射为合法按键"
                        ),
                        p,
                        p + ch.len_utf8(),
                        "请删除不可见控制字符，或改用明确标签（如回车 {RETURN}、退格 {BACKSPACE}、制表 {TAB}）",
                    ));
                }
            },
            _ => {
                let end = self.text[p..]
                    .find(|c: char| c.is_ascii())
                    .map_or(self.text.len(), |rel| p + rel);
                if self.key_run.is_some() {
                    if !self.key_run_produced {
                        return Err(self.run_needs_key_error((p, end)));
                    }
                    self.end_key_run();
                }
                self.steps.push(IrNode::TypeText {
                    text: self.text[p..end].to_string(),
                });
                self.has_non_ascii_text = true;
                self.pos = end;
            }
        }
        Ok(())
    }

    fn parse_brace_tag(&mut self) -> Result<(), AbortReason> {
        let open_pos = self.pos;
        let bytes = self.text.as_bytes();
        let mut i = open_pos + 1;
        let mut close_idx: Option<usize> = None;
        while i < bytes.len() {
            match bytes[i] {
                b'{' => {
                    return Err(self.fail(
                        codes::XMBC_MALFORMED_BRACE,
                        "花括号标签内部出现嵌套的 `{`，XMBC 标签不支持嵌套花括号",
                        open_pos,
                        i + 1,
                        "请检查是否多写了 `{`；组合修饰键应写成相邻标签（如 {CTRL}{ALT}A），而不是 {{CTRL}{ALT}}",
                    ));
                }
                b'}' => {
                    close_idx = Some(i);
                    break;
                }
                _ => i += 1,
            }
        }
        let Some(close_idx) = close_idx else {
            let end = self.text.len();
            return Err(self.fail(
                codes::XMBC_MALFORMED_BRACE,
                "花括号标签未闭合：未找到匹配的右花括号 `}`",
                open_pos,
                end,
                "请为该标签补上 `}`，或删除多余的 `{`",
            ));
        };

        let inner = &self.text[open_pos + 1..close_idx];
        self.pos = close_idx + 1;
        let (head_part, arg_opt) = match inner.split_once(':') {
            Some((h, a)) => (h, Some(a)),
            None => (inner, None),
        };
        let tag_head = head_part.trim().to_ascii_uppercase();
        let has_colon = arg_opt.is_some();
        let arg_raw = arg_opt.unwrap_or("").trim();
        let start = open_pos;
        let end = close_idx + 1;

        self.dispatch_tag(&tag_head, has_colon, arg_raw, inner, start, end)
    }

    fn dispatch_tag(
        &mut self,
        tag_head: &str,
        has_colon: bool,
        arg_raw: &str,
        inner: &str,
        start: usize,
        end: usize,
    ) -> Result<(), AbortReason> {
        let is_press_release = matches!(tag_head, "PRESS" | "RELEASE");
        let is_keyboard_key_tag = named_target_tag(tag_head).is_some()
            || matches!(tag_head, "VKC" | "EXT" | "SC" | "SCE");
        let is_modifier_tag = modifier_tag_to_canonical(tag_head).is_some();

        // `{PRESS}` / `{RELEASE}`：不带参数，切换 run 模式；与待生效修饰键互斥。
        if is_press_release {
            if has_colon {
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!("{{{tag_head}}} 标签不接受参数"),
                    start,
                    end,
                    "请写成不带冒号的 {PRESS} 或 {RELEASE}，后紧接要按住/松开的键盘按键（如 {PRESS}e{WAITMS:100}{RELEASE}e）",
                ));
            }
            if self.key_run.is_some() {
                if !self.key_run_produced {
                    let (_, span) = self.key_run_tag;
                    return Err(self.run_needs_key_error(span));
                }
                self.end_key_run();
            }
            if !self.pending_modifiers.is_empty() {
                let pending_names: Vec<&str> = MODIFIER_PRESS_ORDER
                    .iter()
                    .copied()
                    .filter(|m| self.pending_modifiers.contains(m))
                    .collect();
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!(
                        "出现 {{{tag_head}}} 时仍有未消费的待生效修饰键（{}），不支持把修饰键与 {{PRESS}}/{{RELEASE}} 混用",
                        pending_names.join("、")
                    ),
                    start,
                    end,
                    "请先让修饰键作用于下一个按键（如 {CTRL}C），或添加 {CLEAR} 清除修饰状态后再使用 {PRESS}/{RELEASE}；不支持 {CTRL}{PRESS} 这类按住修饰键的写法",
                ));
            }
            let kind = if tag_head == "PRESS" {
                self.key_run_tag = ("{PRESS}", (start, end));
                KeyRunKind::Press
            } else {
                self.key_run_tag = ("{RELEASE}", (start, end));
                KeyRunKind::Release
            };
            self.key_run = Some(kind);
            self.key_run_produced = false;
            return Ok(());
        }

        // run 模式中遇到非键盘按键标签：已产出按键则先结束 run 再按原规则处理；否则报错。
        if self.key_run.is_some() && !is_keyboard_key_tag {
            if !self.key_run_produced {
                if is_modifier_tag {
                    return Err(self.fail(
                        codes::XMBC_BAD_PARAM,
                        format!(
                            "不支持在 {{PRESS}}/{{RELEASE}} 后直接按修饰键标签 {{{tag_head}}}（不猜测修饰键按住语义）"
                        ),
                        start,
                        end,
                        "请改用 {CTRL}x 组合、{CLEAR} 清除修饰状态，或直接对普通字母/按键标签使用 {PRESS}/{RELEASE}（如 {PRESS}e...{RELEASE}e）",
                    ));
                }
                if mouse_tag_action(tag_head).is_some() {
                    return Err(self.fail(
                        codes::XMBC_BAD_PARAM,
                        format!(
                            "{{PRESS}}/{{RELEASE}} 后必须紧跟至少一个键盘按键，鼠标标签 {{{inner}}} 不能用于 PRESS/RELEASE"
                        ),
                        start,
                        end,
                        "鼠标按住/松开请改用 {LMBD}/{LMBU}、{RMBD}/{RMBU}、{MMBD}/{MMBU}、{MB4D}/{MB4U}、{MB5D}/{MB5U} 等标签；{PRESS}/{RELEASE} 仅作用于键盘按键",
                    ));
                }
                return Err(self.run_needs_key_error((start, end)));
            }
            self.end_key_run();
        }

        // 规则 5：特殊错误码标签优先于普通参数校验匹配。
        if tag_head == "RUNADM" {
            return Err(self.fail(
                codes::XMBC_RUNADM_UNSUPPORTED,
                "管理员启动标签 {RUNADM:...} 永远不支持（无法在不提权的前提下安全约束管理员进程）",
                start,
                end,
                "请删除 {RUNADM:...}；如需以普通权限启动程序可改用 {RUN:完整绝对路径.exe} 并在设置中显式授权",
            ));
        }
        if let Some(style) = launch_style_for_tag_head(tag_head) {
            if !has_colon || arg_raw.is_empty() {
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!("启动外部程序标签 {{{tag_head}}} 缺少可执行文件完整绝对路径参数"),
                    start,
                    end,
                    "请写成带盘符的绝对路径形式，例如 {RUN:C://Tools//App.exe}（不支持相对路径、裸 exe 名、命令行参数或 UNC 路径）",
                ));
            }
            return match normalize_external_launch_path(arg_raw) {
                Ok(path) => {
                    self.steps.push(IrNode::LaunchApp {
                        path: path.clone(),
                        style,
                    });
                    self.launch_app_paths.push(path);
                    Ok(())
                }
                Err(reason) => Err(self.fail(
                    codes::XMBC_RUN_PATH_INVALID,
                    format!("启动外部程序标签 {{{tag_head}:{arg_raw}}} 路径非法：{reason}"),
                    start,
                    end,
                    "请填写带盘符的本地绝对 .exe 路径（如 {RUN:C://Tools//App.exe}），大小写不敏感、不支持命令行参数、相对路径、裸 exe 名或 UNC/设备路径",
                )),
            };
        }
        if tag_head == "CB" {
            return Err(self.fail(
                codes::XMBC_UNSUPPORTED_TAG,
                "官方剪贴板标签 {CB:...} 会修改并可能覆盖系统剪贴板，当前版本不支持",
                start,
                end,
                "请移除 {CB:...} 剪贴板标签，改为手动准备剪贴板内容",
            ));
        }
        if UNSUPPORTED_TAG_HEADS.contains(&tag_head) {
            return Err(self.fail(
                codes::XMBC_UNSUPPORTED_TAG,
                format!(
                    "官方 XMBC 2.20.5 存在标签 {{{tag_head}}}（亮度/分轴移动/锁定开关类），但超出当前支持范围，绝不静默忽略"
                ),
                start,
                end,
                "请删除该标签，或改用已支持的鼠标点击、滚轮、移动 {MADD:x,y} 与键盘按键标签替代",
            ));
        }

        // 规则 6 前半：已知参数标签头缺冒号 → XMBC_BAD_PARAM。
        if !has_colon && PARAM_TAG_HEADS.contains(&tag_head) {
            return Err(self.fail(
                codes::XMBC_BAD_PARAM,
                format!("参数标签 {{{tag_head}}} 缺少参数与冒号 `:`"),
                start,
                end,
                "请使用带冒号的规范写法，如 {WAITMS:100}、{HOLDMS:20}、{VKC:65}、{SC:30}、{MADD:10,20}（不支持漏冒号的 {WAITMS100}）",
            ));
        }

        // 规则 1：修饰标签。
        if let Some(m_name) = modifier_tag_to_canonical(tag_head) {
            if has_colon {
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!("修饰标签 {{{tag_head}}} 不接受参数"),
                    start,
                    end,
                    "请写成不带参数的形式，如 {CTRL}、{SHIFT}，后接目标按键",
                ));
            }
            self.pending_modifiers.insert(m_name);
            self.last_modifier_span = Some((start, end));
            return Ok(());
        }

        // 规则 4 中的 {CLEAR}：只清待生效修饰状态，不生成 IR、不清除 pending_hold_ms。
        if tag_head == "CLEAR" {
            if has_colon {
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    "{CLEAR} 标签不接受参数",
                    start,
                    end,
                    "请直接写 {CLEAR} 清除待生效的修饰标签状态",
                ));
            }
            self.pending_modifiers.clear();
            self.last_modifier_span = None;
            return Ok(());
        }

        // 规则 2：具名可点击键盘标签。
        if let Some(name) = named_target_tag(tag_head) {
            if has_colon {
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!("按键标签 {{{tag_head}}} 不接受参数"),
                    start,
                    end,
                    "请直接写不带冒号的按键标签；如需指定保持时间请前置 {HOLDMS:毫秒}",
                ));
            }
            self.emit_key_target(KeyRef::named(name), (start, end))?;
            return Ok(());
        }

        // 规则 2：码值参数标签。
        if matches!(tag_head, "VKC" | "EXT" | "SC" | "SCE") {
            let parsed = arg_raw.parse::<i64>();
            let key = match (tag_head, parsed) {
                ("VKC" | "EXT", Ok(n)) if (1..=254).contains(&n) => {
                    Some(KeyRef::virtual_key(n as u16))
                }
                ("SC", Ok(n)) if (1..=255).contains(&n) => Some(KeyRef::scan_code(n as u16, false)),
                ("SCE", Ok(n)) if (1..=255).contains(&n) => Some(KeyRef::scan_code(n as u16, true)),
                _ => None,
            };
            let Some(key) = key else {
                let range_hint = match tag_head {
                    "SC" | "SCE" => "1..=255 的整数扫描码（0 与 >255 均非法）",
                    _ => "1..=254 的整数虚拟键码",
                };
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!(
                        "标签 {{{tag_head}:{arg_raw}}} 参数非法：{arg_raw:?} 不是合法的 {range_hint}"
                    ),
                    start,
                    end,
                    "请填写范围内十进制整数（不要带单位、字母或小数点），如 {VKC:65}、{SC:30}、{SCE:29}",
                ));
            };
            self.emit_key_target(key, (start, end))?;
            return Ok(());
        }

        // 规则 3：鼠标标签。
        if let Some((action, alias_for)) = mouse_tag_action(tag_head) {
            if has_colon {
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!("鼠标标签 {{{tag_head}}} 不接受参数"),
                    start,
                    end,
                    "请直接写鼠标标签（如 {LMB}）；如需指定单击保持时间请前置 {HOLDMS:毫秒}",
                ));
            }
            if alias_for == Some("{MB4}") {
                self.alias_mb4_used = true;
            } else if alias_for == Some("{MB5}") {
                self.alias_mb5_used = true;
            }
            match action {
                MouseTagAction::Click(button) => {
                    let h = self
                        .pending_hold_ms
                        .take()
                        .unwrap_or(self.options.click_hold_ms);
                    self.steps.push(IrNode::MouseClick {
                        button,
                        hold_ms: Some(h),
                    });
                }
                MouseTagAction::Down(button) => {
                    self.steps.push(IrNode::MouseDown { button });
                }
                MouseTagAction::Up(button) => {
                    self.steps.push(IrNode::MouseUp { button });
                }
                MouseTagAction::WheelVertical(clicks) => {
                    self.steps.push(IrNode::MouseWheelVertical { clicks });
                }
                MouseTagAction::WheelHorizontal(clicks) => {
                    self.steps.push(IrNode::MouseWheelHorizontal { clicks });
                }
            }
            return Ok(());
        }

        // 规则 4：延迟、保持与相对移动标签。
        match tag_head {
            "WAIT" => {
                if let Ok(n) = arg_raw.parse::<i64>() {
                    if (0..=MAX_WAIT_OR_HOLD_SECONDS).contains(&n) {
                        self.steps.push(IrNode::DelayMs {
                            ms: (n * 1000) as u32,
                        });
                        return Ok(());
                    }
                }
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!(
                        "{{WAIT:{arg_raw}}} 参数非法：{{WAIT:n}} 仅接受 0..=600 的非负整数秒（不支持小数秒与负数）"
                    ),
                    start,
                    end,
                    "请改为如 {WAIT:2}（2 秒）或改用毫秒标签 {WAITMS:2500}（毫秒级整数精度）",
                ));
            }
            "WAITMS" => {
                if let Ok(n) = arg_raw.parse::<i64>() {
                    if (0..=MAX_DELAY_OR_HOLD_MS).contains(&n) {
                        self.steps.push(IrNode::DelayMs { ms: n as u32 });
                        return Ok(());
                    }
                    return Err(self.fail(
                        codes::XMBC_BAD_PARAM,
                        format!(
                            "{{WAITMS:{arg_raw}}} 参数超出范围：{{WAITMS:n}} 整数必须在 0..=600000 毫秒之间"
                        ),
                        start,
                        end,
                        "请将等待毫秒数调整到 0..=600000 之间（更长等待可拆成多个 {WAITMS:...} 串联）",
                    ));
                }
                let range_parts: Vec<&str> = arg_raw.split('-').collect();
                if range_parts.len() == 2 {
                    let x_str = range_parts[0].trim();
                    let y_str = range_parts[1].trim();
                    if let (Ok(x), Ok(y)) = (x_str.parse::<i64>(), y_str.parse::<i64>()) {
                        if (0..=MAX_DELAY_OR_HOLD_MS).contains(&x)
                            && (0..=MAX_DELAY_OR_HOLD_MS).contains(&y)
                            && x <= y
                        {
                            self.steps.push(IrNode::RandomDelayMs {
                                min_ms: x as u32,
                                max_ms: y as u32,
                            });
                            return Ok(());
                        }
                    }
                }
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!(
                        "{{WAITMS:{arg_raw}}} 随机延迟区间非法：须形如 {{WAITMS:x-y}}，满足 0 <= x <= y <= 600000 且只允许一个 `-` 分隔符"
                    ),
                    start,
                    end,
                    "请使用如 {WAITMS:50-150} 的区间写法（负数和 x > y 均不支持）",
                ));
            }
            "HOLD" => {
                if let Ok(n) = arg_raw.parse::<i64>() {
                    if (0..=MAX_WAIT_OR_HOLD_SECONDS).contains(&n) {
                        self.pending_hold_ms = Some((n * 1000) as u32);
                        return Ok(());
                    }
                }
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!("{{HOLD:{arg_raw}}} 参数非法：{{HOLD:n}} 仅接受 0..=600 的非负整数秒"),
                    start,
                    end,
                    "请填写 0..=600 的整数秒（如 {HOLD:1}），或改用毫秒标签 {HOLDMS:500}",
                ));
            }
            "HOLDMS" => {
                if let Ok(n) = arg_raw.parse::<i64>() {
                    if (0..=MAX_DELAY_OR_HOLD_MS).contains(&n) {
                        self.pending_hold_ms = Some(n as u32);
                        return Ok(());
                    }
                }
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!(
                        "{{HOLDMS:{arg_raw}}} 参数非法：{{HOLDMS:n}} 仅接受 0..=600000 的整数毫秒"
                    ),
                    start,
                    end,
                    "请填写 0..=600000 的整数毫秒（如 {HOLDMS:80}）",
                ));
            }
            "MADD" => {
                let parts: Vec<&str> = arg_raw.split(',').collect();
                if parts.len() == 2 {
                    let xs = parts[0].trim();
                    let ys = parts[1].trim();
                    if let (Ok(x), Ok(y)) = (xs.parse::<i64>(), ys.parse::<i64>()) {
                        if (-MAX_RELATIVE_AXIS..=MAX_RELATIVE_AXIS).contains(&x)
                            && (-MAX_RELATIVE_AXIS..=MAX_RELATIVE_AXIS).contains(&y)
                        {
                            self.steps.push(IrNode::MouseMoveRelative {
                                dx: x as i32,
                                dy: y as i32,
                            });
                            return Ok(());
                        }
                    }
                }
                return Err(self.fail(
                    codes::XMBC_BAD_PARAM,
                    format!(
                        "{{MADD:{arg_raw}}} 参数非法：{{MADD:x,y}} 必须用英文逗号恰好分隔 2 个整数，且单轴绝对值 ≤ 1,000,000"
                    ),
                    start,
                    end,
                    "请写成如 {MADD:10,-20} 的形式（dx 向右为正、dy 向下为正，可为负或 0）",
                ));
            }
            _ => {}
        }

        let message = if tag_head.is_empty() {
            format!("空的 XMBC 花括号标签（原文 `{{{inner}}}`，缺少标签名）")
        } else {
            format!("未知的 XMBC 标签 `{{{inner}}}`（不在官方已核验支持白名单内）")
        };
        Err(self.fail(
            codes::XMBC_UNKNOWN_TAG,
            message,
            start,
            end,
            "请核对官方 2.20.5 标签白名单：支持 {RETURN}/{ESCAPE}/{CTRL}，不支持 {ENTER}/{ESC}/{LCTRL}；功能键仅 {F1}..{F24}（不含 {F01}/{F25}）；无冒号标签如 {WAITMS100} 请写成 {WAITMS:100}",
        ))
    }
}

fn default_binding_suggestion() -> BindingDefaults {
    BindingDefaults::for_mode_and_trigger(PlaybackMode::OnPress, None)
}

fn failure_outcome(diags: Vec<core_types::Diagnostic>) -> ParseOutcome {
    let mut outcome = ParseOutcome::new(ADAPTER_ID, ADAPTER_VERSION);
    outcome.candidates = Vec::new();
    outcome.diagnostics = diags;
    outcome.enable_primary_mouse_button_events = None;
    outcome.skipped_branches = Vec::new();
    outcome
}

fn is_cancelled_now(options: &ParseOptions) -> bool {
    options
        .request_id
        .as_deref()
        .is_some_and(is_parse_cancelled)
}

/// XMBC SimKeys 适配器（PRD 8 / 14 / 契约 7.1、7.3）。
#[derive(Debug, Default, Clone, Copy)]
pub struct XmbcAdapter;

impl XmbcAdapter {
    pub const fn new() -> Self {
        Self
    }

    fn parse_impl<'a>(
        &self,
        input: &'a SourceInput,
        options: &'a ParseOptions,
        cancel_hook: Option<&'a mut (dyn FnMut() + 'a)>,
    ) -> ParseOutcome {
        // 协议 2.2：开始解析时先检查取消标记。
        if is_cancelled_now(options) {
            return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
        }
        if let Err(d) = check_input_size(&input.text) {
            return failure_outcome(vec![d.with_suggestion(
                "请缩短 SimKeys 源文本至 2 MiB（UTF-16 码元）以内后重试，或拆分为多个宏导入",
            )]);
        }
        if options.click_hold_ms > MAX_HOLD_MS {
            return failure_outcome(vec![core_types::Diagnostic::error(
                codes::XMBC_BAD_PARAM,
                format!(
                    "解析选项 clickHoldMs={} 超过单步保持时间上限 {MAX_HOLD_MS}ms",
                    options.click_hold_ms
                ),
            )
            .with_source(&input.text, 0, input.text.len().min(64))
            .with_suggestion(
                "请将默认点击/按键保持时间（clickHoldMs）调整为 0..=600000 毫秒后重新解析",
            )]);
        }

        let full = input.text.as_str();
        let trimmed = if options.trim_whitespace {
            full.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\r' | '\n'))
        } else {
            full.trim_matches(|c: char| matches!(c, '\r' | '\n'))
        };
        let base_byte = trimmed.as_ptr() as usize - full.as_ptr() as usize;

        let mut parser = TagParser {
            source: full,
            text: trimmed,
            base_byte,
            options,
            pos: 0,
            steps: Vec::new(),
            pending_modifiers: HashSet::new(),
            pending_hold_ms: None,
            last_modifier_span: None,
            has_non_ascii_text: false,
            alias_mb4_used: false,
            alias_mb5_used: false,
            chars_since_cancel_check: 0,
            cancel_hook,
            key_run: None,
            key_run_produced: false,
            key_run_tag: ("{PRESS}", (0, 0)),
            pressed_keys: Vec::new(),
            launch_app_paths: Vec::new(),
        };

        match parser.run() {
            Err(AbortReason::Cancelled) => {
                return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
            }
            Err(AbortReason::Failed(d)) => return failure_outcome(vec![*d]),
            Ok(()) => {}
        }

        let program = IrProgram::sequence(parser.steps);
        if let Err(diags) = ProgramValidator::validate(&program) {
            let span_end = (base_byte + trimmed.len()).min(full.len());
            let enriched: Vec<core_types::Diagnostic> = diags
                .into_iter()
                .map(|d| {
                    let mut d = if d.span.is_none() {
                        d.with_source(full, base_byte.min(span_end), span_end)
                    } else {
                        d
                    };
                    if d.suggestion.is_none() {
                        d = d.with_suggestion(
                            "请缩短宏内容或减少 IR 步骤数，使其满足静态校验上限后重新解析",
                        );
                    }
                    d
                })
                .collect();
            return failure_outcome(enriched);
        }

        let mut global_diags: Vec<core_types::Diagnostic> = Vec::new();
        if parser.has_non_ascii_text {
            global_diags.push(
                core_types::Diagnostic::info(
                    "XMBC_NON_ASCII_TEXT",
                    "文本中的非 ASCII 内容已合并为 Unicode 文本输入（type_text）步骤，且不消费前置修饰键",
                )
                .with_suggestion(
                    "type_text 按 Unicode 字符直接注入文本、不受输入法中英文状态影响；组合修饰键请放在 ASCII 按键标签上",
                ),
            );
        }
        if parser.alias_mb4_used || parser.alias_mb5_used {
            let canonical_names = match (parser.alias_mb4_used, parser.alias_mb5_used) {
                (true, true) => "{MB4} 和 {MB5}",
                (true, false) => "{MB4}",
                (false, true) => "{MB5}",
                (false, false) => "{MB4} 或 {MB5}",
            };
            global_diags.push(
                core_types::Diagnostic::info(
                    "XMBC_COMPAT_ALIAS",
                    format!(
                        "检测到 XMB1/XMB2 兼容别名标签（源自官方 {{MB4/XMB1}}、{{MB5/XMB2}} 并列写法），已支持解析；建议改用规范标签 {canonical_names}"
                    ),
                )
                .with_suggestion(format!("建议将 XMB1/XMB2 别名替换为规范标签 {canonical_names}")),
            );
        }

        let export_result = export_xmbc(&program);
        let xmbc_preview = ExportPreviewStatus::from_export(&export_result);
        let mut candidate = ParsedMacroCandidate::new(
            "xmbc:main",
            "XMBC 导入宏",
            program,
            xmbc_preview,
            default_binding_suggestion(),
        );
        if !parser.launch_app_paths.is_empty() {
            let paths_preview = parser
                .launch_app_paths
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join("、");
            let extra = if parser.launch_app_paths.len() > 4 {
                format!(" 等共 {} 个", parser.launch_app_paths.len())
            } else {
                String::new()
            };
            candidate.diagnostics.push(
                core_types::Diagnostic::warning(
                    codes::XMBC_RUN_REQUIRES_AUTHORIZATION,
                    format!(
                        "该宏包含 {} 个启动外部程序的标签（{paths_preview}{extra}）；保存/导入前需在「设置 → 外部程序启动（高风险）」中显式授权该路径并开启总开关",
                        parser.launch_app_paths.len()
                    ),
                )
                .with_suggestion(
                    "请核对每个 .exe 绝对路径确属你信任的程序；未授权时保存会被拒绝，运行时会再次 fail-closed 复核",
                ),
            );
        }

        let mut outcome = ParseOutcome::new(ADAPTER_ID, ADAPTER_VERSION);
        outcome.candidates = vec![candidate];
        outcome.diagnostics = global_diags;
        outcome
    }
}

impl MacroSourceAdapter for XmbcAdapter {
    fn id(&self) -> &'static str {
        ADAPTER_ID
    }

    fn display_name(&self) -> &'static str {
        DISPLAY_NAME
    }

    fn version(&self) -> &'static str {
        ADAPTER_VERSION
    }

    fn detect(&self, input: &SourceInput) -> DetectionResult {
        let text = input.text.as_str();
        let mut scan_end = text.len().min(65_536);
        while scan_end > 0 && !text.is_char_boundary(scan_end) {
            scan_end -= 1;
        }
        let slice = &text[..scan_end];
        let has_on_event = text.contains("function OnEvent");
        let has_lua_api = text.contains("PressMouseButton(")
            || text.contains("PressKey(")
            || text.contains("Sleep(")
            || text.contains("MOUSE_BUTTON_PRESSED");

        let mut offset = 0usize;
        let mut known_tags = 0usize;
        let mut unknown_brace_shapes = 0usize;
        let mut samples: Vec<String> = Vec::new();
        while offset < slice.len() {
            let Some(rel_open) = slice[offset..].find('{') else {
                break;
            };
            let open = offset + rel_open;
            let mut window_end = open.saturating_add(130).min(slice.len());
            while window_end > open && !slice.is_char_boundary(window_end) {
                window_end -= 1;
            }
            let close_opt = slice[open + 1..window_end]
                .find('}')
                .map(|rel| open + 1 + rel);
            let Some(close) = close_opt else {
                offset = open + 1;
                continue;
            };
            let inner = slice[open + 1..close].trim();
            let head_raw = inner.split(':').next().unwrap_or("");
            let head = head_raw.trim().to_ascii_uppercase();
            if is_known_xmbc_tag_head(&head) {
                known_tags += 1;
                if samples.len() < 4 {
                    let sample = slice[open..close + 1].to_string();
                    if !samples.contains(&sample) {
                        samples.push(sample);
                    }
                }
            } else if !head.is_empty() {
                unknown_brace_shapes += 1;
            }
            offset = close + 1;
            if known_tags >= 16 && samples.len() >= 4 {
                break;
            }
        }

        let mut evidence: Vec<String> = Vec::new();
        if !samples.is_empty() {
            evidence.push(format!(
                "发现典型 XMBC 标签（共扫描到 {known_tags} 处白名单标签），例如 {}",
                samples.join("、")
            ));
        }

        let confidence: u8 = if has_on_event && known_tags == 0 {
            evidence.push("检测到罗技 G HUB Lua 入口特征 `function OnEvent`，无 XMBC 标签，降权交由 Lua 适配器".to_string());
            5
        } else if has_on_event {
            evidence.push(
                "同时存在 `function OnEvent` Lua 特征与花括号标签，按混合文本降权（不抢 Lua 自动预选）"
                    .to_string(),
            );
            40
        } else if known_tags > 0 && has_lua_api {
            evidence.push("同时检测到 Lua API 调用特征，置信度降权为混合区间".to_string());
            45
        } else if known_tags > 0 {
            evidence.push("未发现 Lua OnEvent 入口特征，符合 XMBC SimKeys 文本特征".to_string());
            85
        } else if has_lua_api {
            evidence.push("检测到 Lua 动作函数调用特征（如 PressKey/PressMouseButton/Sleep），无典型 XMBC 标签".to_string());
            10
        } else if unknown_brace_shapes > 0 {
            evidence.push(format!(
                "存在 {unknown_brace_shapes} 处花括号形态但未命中已知 XMBC 标签白名单，低置信度交由用户确认"
            ));
            50
        } else {
            evidence.push("未发现典型 XMBC 花括号标签特征".to_string());
            10
        };

        DetectionResult {
            adapter_id: ADAPTER_ID.to_string(),
            confidence,
            evidence,
        }
    }

    fn parse(&self, input: &SourceInput, options: &ParseOptions) -> ParseOutcome {
        self.parse_impl(input, options, None)
    }
}

#[cfg(test)]
pub(crate) fn parse_with_cancel_hook_for_test<'a>(
    adapter: &XmbcAdapter,
    input: &'a SourceInput,
    options: &'a ParseOptions,
    hook: &'a mut (dyn FnMut() + 'a),
) -> ParseOutcome {
    adapter.parse_impl(input, options, Some(hook))
}
