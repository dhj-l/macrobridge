//! `SendInput` 批量模拟输入后端与纯输入计划函数（ADR 0003 键盘优先级 / PRD 11.3 / 契约 6.4、7.5）。
//!
//! 本模块本身不包含 `unsafe`：所有计划函数均为纯逻辑；真实 `SendInput` 调用封装在 `win32::send`。

use std::collections::HashSet;

use core_types::error_codes as codes;
use core_types::keys::{is_extended_vk, resolve_key_ref};
use core_types::{
    display_key, BackendCapabilities, BackendError, CoordSpace, InputAction, InputSink, KeyRef,
    KeyboardMode, MacroMouseButton, SendMeta,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{XBUTTON1, XBUTTON2};

use crate::{coord, win32, EXTRA_INFO_MAGIC, WHEEL_DELTA};

/// 键盘输入计划（纯数据，`dw_flags_base` 不含 `KEYUP`，`dw_flags` 已按 `is_up` 合并 `KEYEVENTF_KEYUP`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardSendPlan {
    pub w_vk: u16,
    pub w_scan: u16,
    pub dw_flags_base: u32,
    pub dw_flags: u32,
    pub used_fallback_vk: bool,
}

impl KeyboardSendPlan {
    /// 转为 Windows `INPUT`（纯构造 union 成员，不调用 Win32 API，自动写入 `dwExtraInfo` 魔数）。
    pub fn to_input(self) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(self.w_vk),
                    wScan: self.w_scan,
                    dwFlags: KEYBD_EVENT_FLAGS(self.dw_flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO_MAGIC as usize,
                },
            },
        }
    }
}

/// 鼠标输入计划（纯数据）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseSendPlan {
    pub dx: i32,
    pub dy: i32,
    pub mouse_data: u32,
    pub dw_flags: u32,
}

impl MouseSendPlan {
    /// 转为 Windows `INPUT`（自动写入 `dwExtraInfo` 魔数）。
    pub fn to_input(self) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: self.dx,
                    dy: self.dy,
                    mouseData: self.mouse_data,
                    dwFlags: MOUSE_EVENT_FLAGS(self.dw_flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO_MAGIC as usize,
                },
            },
        }
    }
}

/// 单个 `InputAction` 计划展开后的原子 `SendInput` 单元。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedInput {
    Keyboard(KeyboardSendPlan),
    Mouse(MouseSendPlan),
}

impl PlannedInput {
    pub fn to_input(self) -> INPUT {
        match self {
            Self::Keyboard(k) => k.to_input(),
            Self::Mouse(m) => m.to_input(),
        }
    }
}

fn finish_keyboard_plan(
    w_vk: u16,
    w_scan: u16,
    dw_flags_base: u32,
    is_up: bool,
    used_fallback_vk: bool,
) -> KeyboardSendPlan {
    let mut dw_flags = dw_flags_base;
    if is_up {
        dw_flags |= KEYEVENTF_KEYUP.0;
    }
    KeyboardSendPlan {
        w_vk,
        w_scan,
        dw_flags_base,
        dw_flags,
        used_fallback_vk,
    }
}

/// 纯函数：按 ADR 0003 键盘发送优先级计算 `KEYBDINPUT` 参数（不触碰 Win32 注入）。
///
/// 1. `KeyRef::ScanCode`：`1..=255` 时永远使用 `KEYEVENTF_SCANCODE`（不受 `meta.keyboard_mode` 覆盖），
///    `wVk=0`、`wScan=code`，`extended` 加 `KEYEVENTF_EXTENDEDKEY`；非法 `code`（0 或 >255）返回 `None`。
/// 2. `Named`/`VirtualKey`：按 `meta.keyboard_mode` 走 VK 或扫描码；`ScanCode` 模式下 `scan_code == 0`
///    （`PAUSE`/`PRTSCN`/`F13..F24` 等）回退 VK（`wScan=0`）并置 `used_fallback_vk=true`。
pub fn plan_keyboard_input(key: &KeyRef, meta: SendMeta, is_up: bool) -> Option<KeyboardSendPlan> {
    match key {
        KeyRef::ScanCode { code, extended } => {
            if !(1..=255).contains(code) {
                return None;
            }
            let mut flags = KEYEVENTF_SCANCODE.0;
            if *extended {
                flags |= KEYEVENTF_EXTENDEDKEY.0;
            }
            Some(finish_keyboard_plan(0, *code, flags, is_up, false))
        }
        KeyRef::Named { .. } | KeyRef::VirtualKey { .. } => {
            let resolved = resolve_key_ref(key)?;
            if resolved.vk == 0 {
                return None;
            }
            let vk_ext = resolved.extended || is_extended_vk(resolved.vk);
            let vk_flags = if vk_ext { KEYEVENTF_EXTENDEDKEY.0 } else { 0 };
            let vk_plan = |used_fallback: bool| {
                finish_keyboard_plan(resolved.vk, 0, vk_flags, is_up, used_fallback)
            };

            match meta.keyboard_mode {
                KeyboardMode::VirtualKey => Some(vk_plan(false)),
                KeyboardMode::ScanCode => {
                    if resolved.scan_code > 0 {
                        let mut flags = KEYEVENTF_SCANCODE.0;
                        if resolved.extended {
                            flags |= KEYEVENTF_EXTENDEDKEY.0;
                        }
                        Some(finish_keyboard_plan(
                            0,
                            resolved.scan_code,
                            flags,
                            is_up,
                            false,
                        ))
                    } else {
                        Some(vk_plan(true))
                    }
                }
            }
        }
    }
}

fn unicode_unit_plan(unit: u16, is_up: bool) -> KeyboardSendPlan {
    finish_keyboard_plan(0, unit, KEYEVENTF_UNICODE.0, is_up, false)
}

/// 纯函数：`TypeChar` → UTF-16 `KEYEVENTF_UNICODE` down/up 序列。
/// BMP 字符生成 2 条（down+up）；非 BMP 字符拆为两个 UTF-16 代理项单元，每个单元各发一对 down+up（共 4 条）。
pub fn plan_type_char(ch: char) -> Vec<KeyboardSendPlan> {
    let mut buf = [0_u16; 2];
    let encoded = ch.encode_utf16(&mut buf);
    let mut out = Vec::with_capacity(encoded.len() * 2);
    for &unit in encoded.iter() {
        out.push(unicode_unit_plan(unit, false));
        out.push(unicode_unit_plan(unit, true));
    }
    out
}

/// 纯函数：鼠标按键 down/up 计划。X1/X2 的 `mouseData` 使用 `XBUTTON1=1`/`XBUTTON2=2`（非 VK 5/6）。
pub fn plan_mouse_button(button: MacroMouseButton, down: bool) -> MouseSendPlan {
    let (flags, data) = match (button, down) {
        (MacroMouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN.0, 0),
        (MacroMouseButton::Left, false) => (MOUSEEVENTF_LEFTUP.0, 0),
        (MacroMouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN.0, 0),
        (MacroMouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP.0, 0),
        (MacroMouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN.0, 0),
        (MacroMouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP.0, 0),
        (MacroMouseButton::X1, true) => (MOUSEEVENTF_XDOWN.0, u32::from(XBUTTON1)),
        (MacroMouseButton::X1, false) => (MOUSEEVENTF_XUP.0, u32::from(XBUTTON1)),
        (MacroMouseButton::X2, true) => (MOUSEEVENTF_XDOWN.0, u32::from(XBUTTON2)),
        (MacroMouseButton::X2, false) => (MOUSEEVENTF_XUP.0, u32::from(XBUTTON2)),
    };
    MouseSendPlan {
        dx: 0,
        dy: 0,
        mouse_data: data,
        dw_flags: flags,
    }
}

/// 纯函数：鼠标相对位移计划（`MOUSEEVENTF_MOVE` 不带 ABSOLUTE）。
pub fn plan_mouse_relative(dx: i32, dy: i32) -> MouseSendPlan {
    MouseSendPlan {
        dx,
        dy,
        mouse_data: 0,
        dw_flags: MOUSEEVENTF_MOVE.0,
    }
}

/// 纯函数：绝对坐标移动计划（`MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`）。
pub fn plan_mouse_absolute(
    x: f64,
    y: f64,
    space: CoordSpace,
    virtual_screen: (i32, i32, i32, i32),
) -> MouseSendPlan {
    let (nx, ny) = match space {
        CoordSpace::GHubNormalized65535 => coord::ghub_normalized_to_sendinput(x, y),
        CoordSpace::VirtualDesktopPixels => coord::virtual_pixels_to_normalized(
            x,
            y,
            virtual_screen.0,
            virtual_screen.1,
            virtual_screen.2,
            virtual_screen.3,
        ),
    };
    MouseSendPlan {
        dx: i32::from(nx),
        dy: i32::from(ny),
        mouse_data: 0,
        dw_flags: MOUSEEVENTF_MOVE.0 | MOUSEEVENTF_ABSOLUTE.0 | MOUSEEVENTF_VIRTUALDESK.0,
    }
}

/// 纯函数：滚轮计划（`clicks` 单位格，乘 `WHEEL_DELTA=120`，负数以 `wrapping_mul` 后 `as u32` 补码写入）。
pub fn plan_mouse_wheel(horizontal: bool, clicks: i32) -> MouseSendPlan {
    let flags = if horizontal {
        MOUSEEVENTF_HWHEEL.0
    } else {
        MOUSEEVENTF_WHEEL.0
    };
    MouseSendPlan {
        dx: 0,
        dy: 0,
        mouse_data: clicks.wrapping_mul(WHEEL_DELTA) as u32,
        dw_flags: flags,
    }
}

/// 纯函数：按输入动作原始顺序把整批 `InputAction` 展开为 `PlannedInput` 序列（键盘与鼠标严格保持相对顺序）。
pub fn plan_batch(
    actions: &[InputAction],
    meta: SendMeta,
    virtual_screen: (i32, i32, i32, i32),
) -> Result<Vec<PlannedInput>, BackendError> {
    let mut out = Vec::new();
    for action in actions {
        match action {
            InputAction::KeyDown { key } => {
                let plan = plan_keyboard_input(key, meta, false).ok_or_else(|| {
                    BackendError::new(
                        codes::IR_VALIDATION_FAILED,
                        format!("键盘按下动作的 KeyRef 非法：{}", display_key(key)),
                    )
                })?;
                out.push(PlannedInput::Keyboard(plan));
            }
            InputAction::KeyUp { key } => {
                let plan = plan_keyboard_input(key, meta, true).ok_or_else(|| {
                    BackendError::new(
                        codes::IR_VALIDATION_FAILED,
                        format!("键盘松开动作的 KeyRef 非法：{}", display_key(key)),
                    )
                })?;
                out.push(PlannedInput::Keyboard(plan));
            }
            InputAction::MouseDown { button } => {
                out.push(PlannedInput::Mouse(plan_mouse_button(*button, true)));
            }
            InputAction::MouseUp { button } => {
                out.push(PlannedInput::Mouse(plan_mouse_button(*button, false)));
            }
            InputAction::MouseMoveRelative { dx, dy } => {
                out.push(PlannedInput::Mouse(plan_mouse_relative(*dx, *dy)));
            }
            InputAction::MouseMoveAbsolute { x, y, space } => {
                out.push(PlannedInput::Mouse(plan_mouse_absolute(
                    *x,
                    *y,
                    *space,
                    virtual_screen,
                )));
            }
            InputAction::MouseWheelVertical { clicks } => {
                out.push(PlannedInput::Mouse(plan_mouse_wheel(false, *clicks)));
            }
            InputAction::MouseWheelHorizontal { clicks } => {
                out.push(PlannedInput::Mouse(plan_mouse_wheel(true, *clicks)));
            }
            InputAction::TypeChar { ch } => {
                for unit in plan_type_char(*ch) {
                    out.push(PlannedInput::Keyboard(unit));
                }
            }
        }
    }
    Ok(out)
}

fn needs_virtual_screen_rect(actions: &[InputAction]) -> bool {
    actions.iter().any(|a| {
        matches!(
            a,
            InputAction::MouseMoveAbsolute {
                space: CoordSpace::VirtualDesktopPixels,
                ..
            }
        )
    })
}

fn release_common_input_plans() -> Vec<PlannedInput> {
    // 常见修饰键 VK（包含左右 CTRL/SHIFT/ALT/WIN），仅以松开（KEYUP）发送，绝不产生新按下。
    const MODIFIER_VKS: [u16; 8] = [0xA2, 0xA3, 0xA0, 0xA1, 0xA4, 0xA5, 0x5B, 0x5C];
    let mut out = Vec::with_capacity(13);
    for vk in MODIFIER_VKS {
        let base = if is_extended_vk(vk) {
            KEYEVENTF_EXTENDEDKEY.0
        } else {
            0
        };
        out.push(PlannedInput::Keyboard(finish_keyboard_plan(
            vk, 0, base, true, false,
        )));
    }
    for button in MacroMouseButton::ALL {
        out.push(PlannedInput::Mouse(plan_mouse_button(button, false)));
    }
    out
}

/// 兜底“解除按键卡死”：批量发送 L/R Ctrl、Shift、Alt、Win 与左/右/中/X1/X2 鼠标键的松开输入。
///
/// 仅发送松开事件（不带 KEYDOWN），所有项 `dwExtraInfo = EXTRA_INFO_MAGIC`；失败返回 `BackendError`。
pub fn release_stuck_common_inputs() -> Result<(), BackendError> {
    let inputs: Vec<INPUT> = release_common_input_plans()
        .iter()
        .map(|p| p.to_input())
        .collect();
    win32::send::send_inputs(&inputs)
}

/// 基于 Windows `SendInput` 的 `InputSink` 实现（全部输入带 `EXTRA_INFO_MAGIC` 防自触发）。
#[derive(Debug, Default)]
pub struct WinSendInputBackend {
    warned_fallback_keys: HashSet<String>,
    pending_warnings: Vec<String>,
}

impl WinSendInputBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// 后端能力（全部支持）。
    pub fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            relative_move: true,
            absolute_move: true,
            scan_code: true,
            unicode_text: true,
            horizontal_wheel: true,
        }
    }

    /// 取出并清空自上次查询以来新产生的扫描码回退 VK 一次性 Warning 文案（供 `app-service` 低频写日志）。
    pub fn take_fallback_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_warnings)
    }

    /// 关联函数形式的“解除按键卡死”入口。
    pub fn release_stuck_common_inputs() -> Result<(), BackendError> {
        release_stuck_common_inputs()
    }

    fn record_fallback_warnings_once(&mut self, actions: &[InputAction], meta: SendMeta) {
        for action in actions {
            let key = match action {
                InputAction::KeyDown { key } | InputAction::KeyUp { key } => key,
                _ => continue,
            };
            let uses_fallback = plan_keyboard_input(key, meta, true)
                .map(|p| p.used_fallback_vk)
                .unwrap_or(false);
            if uses_fallback {
                let label = resolve_key_ref(key)
                    .and_then(|r| r.canonical_name)
                    .unwrap_or("");
                let label = if label.is_empty() {
                    display_key(key)
                } else {
                    label.to_string()
                };
                if self.warned_fallback_keys.insert(label.clone()) {
                    self.pending_warnings.push(format!(
                        "键盘按键 {label} 无有效单字节扫描码（scan_code=0），已按规则回退虚拟键码（VK）发送"
                    ));
                }
            }
        }
    }
}

impl InputSink for WinSendInputBackend {
    fn send_batch(&mut self, actions: &[InputAction], meta: SendMeta) -> Result<(), BackendError> {
        if actions.is_empty() {
            return Ok(());
        }
        let screen = if needs_virtual_screen_rect(actions) {
            crate::dpi::virtual_screen_rect()
        } else {
            (0, 0, 1, 1)
        };
        let planned = plan_batch(actions, meta, screen)?;
        self.record_fallback_warnings_once(actions, meta);
        // 键盘/鼠标/Unicode 全部放进同一个有序 INPUT 数组一次 SendInput 发送，减少事件被物理输入穿插的概率。
        let inputs: Vec<INPUT> = planned
            .iter()
            .copied()
            .map(PlannedInput::to_input)
            .collect();
        win32::send::send_inputs(&inputs)
    }

    fn capabilities(&self) -> BackendCapabilities {
        WinSendInputBackend::capabilities(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT_KEYBOARD, INPUT_MOUSE};

    fn vk_meta() -> SendMeta {
        SendMeta {
            keyboard_mode: KeyboardMode::VirtualKey,
        }
    }

    fn scan_meta() -> SendMeta {
        SendMeta {
            keyboard_mode: KeyboardMode::ScanCode,
        }
    }

    #[test]
    fn explicit_scancode_stays_scancode_in_virtual_key_mode() {
        let p = plan_keyboard_input(&KeyRef::scan_code(0x1E, false), vk_meta(), false).unwrap();
        assert_eq!(p.w_vk, 0);
        assert_eq!(p.w_scan, 0x1E);
        assert_eq!(p.dw_flags_base, KEYEVENTF_SCANCODE.0);
        assert_eq!(p.dw_flags, KEYEVENTF_SCANCODE.0);
        assert!(!p.used_fallback_vk);

        let up = plan_keyboard_input(&KeyRef::scan_code(0x1E, false), vk_meta(), true).unwrap();
        assert_eq!(up.dw_flags, KEYEVENTF_SCANCODE.0 | KEYEVENTF_KEYUP.0);
    }

    #[test]
    fn explicit_extended_scancode_has_extended_and_keyup_flags() {
        let down = plan_keyboard_input(&KeyRef::scan_code(0x48, true), vk_meta(), false).unwrap();
        assert_eq!(down.w_scan, 0x48);
        assert_eq!(
            down.dw_flags,
            KEYEVENTF_SCANCODE.0 | KEYEVENTF_EXTENDEDKEY.0
        );
        let up = plan_keyboard_input(&KeyRef::scan_code(0x48, true), scan_meta(), true).unwrap();
        assert_eq!(
            up.dw_flags,
            KEYEVENTF_SCANCODE.0 | KEYEVENTF_EXTENDEDKEY.0 | KEYEVENTF_KEYUP.0
        );
    }

    #[test]
    fn explicit_scancode_ignores_reverse_lookup_scan_rewrite() {
        // 0x76 不在键名表中，resolve_key_ref 原样返回 0x76；即使测试表内 code 也直接使用 key 自带 code。
        let unknown =
            plan_keyboard_input(&KeyRef::scan_code(0x76, false), vk_meta(), false).unwrap();
        assert_eq!(unknown.w_scan, 0x76);
        assert_eq!(unknown.w_vk, 0);

        // code=0x1C extended=true 对应 NUMENTER，但显式传 extended=false 时必须尊重入参。
        let raw = plan_keyboard_input(&KeyRef::scan_code(0x1C, false), vk_meta(), false).unwrap();
        assert_eq!(raw.w_scan, 0x1C);
        assert_eq!(raw.dw_flags, KEYEVENTF_SCANCODE.0);
    }

    #[test]
    fn scancode_zero_and_above_255_return_none_and_batch_error() {
        for code in [0_u16, 256, 65535] {
            assert!(
                plan_keyboard_input(&KeyRef::scan_code(code, false), vk_meta(), false).is_none()
            );
            assert!(
                plan_keyboard_input(&KeyRef::scan_code(code, true), scan_meta(), true).is_none()
            );
        }
        let err = plan_batch(
            &[InputAction::KeyDown {
                key: KeyRef::scan_code(0, false),
            }],
            vk_meta(),
            (0, 0, 1920, 1080),
        )
        .unwrap_err();
        assert_eq!(err.code, codes::IR_VALIDATION_FAILED);
    }

    #[test]
    fn named_virtual_key_mode_uses_vk_and_respects_extended() {
        let a = plan_keyboard_input(&KeyRef::named("A"), vk_meta(), false).unwrap();
        assert_eq!(a.w_vk, 0x41);
        assert_eq!(a.w_scan, 0);
        assert_eq!(a.dw_flags, 0);
        assert!(!a.used_fallback_vk);

        let numenter = plan_keyboard_input(&KeyRef::named("NUMENTER"), vk_meta(), false).unwrap();
        assert_eq!(numenter.w_vk, 0x0D);
        assert_eq!(numenter.dw_flags, KEYEVENTF_EXTENDEDKEY.0);

        let right = plan_keyboard_input(&KeyRef::named("RIGHT"), vk_meta(), true).unwrap();
        assert_eq!(right.w_vk, 0x27);
        assert_eq!(right.dw_flags, KEYEVENTF_EXTENDEDKEY.0 | KEYEVENTF_KEYUP.0);
    }

    #[test]
    fn virtual_key_ref_uses_vk_and_extended_rules() {
        // ADR 0003：VirtualKey(0x0D) 默认普通回车（非扩展），而命名 NUMENTER 才是扩展。
        let ret = plan_keyboard_input(&KeyRef::virtual_key(0x0D), vk_meta(), false).unwrap();
        assert_eq!(ret.w_vk, 0x0D);
        assert_eq!(ret.dw_flags, 0);

        let rctrl = plan_keyboard_input(&KeyRef::virtual_key(0xA3), vk_meta(), true).unwrap();
        assert_eq!(rctrl.w_vk, 0xA3);
        assert_eq!(rctrl.dw_flags, KEYEVENTF_EXTENDEDKEY.0 | KEYEVENTF_KEYUP.0);
        assert!(plan_keyboard_input(&KeyRef::virtual_key(0), vk_meta(), false).is_none());
    }

    #[test]
    fn scancode_mode_named_uses_scancode_and_scan_flag() {
        let a = plan_keyboard_input(&KeyRef::named("A"), scan_meta(), false).unwrap();
        assert_eq!(a.w_vk, 0);
        assert_eq!(a.w_scan, 0x1E);
        assert_eq!(a.dw_flags, KEYEVENTF_SCANCODE.0);
        assert!(!a.used_fallback_vk);

        let rctrl = plan_keyboard_input(&KeyRef::named("RCTRL"), scan_meta(), true).unwrap();
        assert_eq!(rctrl.w_scan, 0x1D);
        assert_eq!(
            rctrl.dw_flags,
            KEYEVENTF_SCANCODE.0 | KEYEVENTF_EXTENDEDKEY.0 | KEYEVENTF_KEYUP.0
        );
    }

    #[test]
    fn scancode_mode_pause_prtscn_f13_fallback_to_vk_never_0x45() {
        let pause = plan_keyboard_input(&KeyRef::named("PAUSE"), scan_meta(), false).unwrap();
        assert!(pause.used_fallback_vk);
        assert_eq!(pause.w_vk, 0x13);
        assert_eq!(pause.w_scan, 0);
        assert_ne!(pause.w_scan, 0x45);
        assert_eq!(pause.dw_flags & KEYEVENTF_SCANCODE.0, 0);

        let prtscn = plan_keyboard_input(&KeyRef::named("PRTSCN"), scan_meta(), true).unwrap();
        assert!(prtscn.used_fallback_vk);
        assert_eq!(prtscn.w_vk, 0x2C);
        assert_eq!(prtscn.w_scan, 0);
        assert_eq!(prtscn.dw_flags, KEYEVENTF_EXTENDEDKEY.0 | KEYEVENTF_KEYUP.0);

        let f13 = plan_keyboard_input(&KeyRef::named("F13"), scan_meta(), false).unwrap();
        assert!(f13.used_fallback_vk);
        assert_eq!(f13.w_vk, 0x7C);
        assert_eq!(f13.w_scan, 0);
    }

    #[test]
    fn scancode_mode_media_volume_browser_keys_fallback_to_vk() {
        // V1.2 新增 14 个媒体/音量/浏览器规范键：scan_code=0、extended=true，ScanCode 模式必须回退 VK。
        let cases: [(&str, u16); 14] = [
            ("MEDIANEXT", 0xB0),
            ("MEDIAPREV", 0xB1),
            ("MEDIASTOP", 0xB2),
            ("MEDIAPLAY", 0xB3),
            ("VOLUMEMUTE", 0xAD),
            ("VOLUMEDOWN", 0xAE),
            ("VOLUMEUP", 0xAF),
            ("BROWSERBACK", 0xA6),
            ("BROWSERFORWARD", 0xA7),
            ("BROWSERREFRESH", 0xA8),
            ("BROWSERSTOP", 0xA9),
            ("BROWSERSEARCH", 0xAA),
            ("BROWSERFAVORITES", 0xAB),
            ("BROWSERHOME", 0xAC),
        ];
        for (name, expected_vk) in cases {
            let down = plan_keyboard_input(&KeyRef::named(name), scan_meta(), false)
                .unwrap_or_else(|| panic!("{name} down plan missing"));
            assert!(down.used_fallback_vk, "{name} down must fallback to VK");
            assert_eq!(down.w_vk, expected_vk, "{name} down vk");
            assert_eq!(down.w_scan, 0, "{name} down w_scan");
            assert_eq!(down.dw_flags & KEYEVENTF_SCANCODE.0, 0, "{name} down flags");
            assert_eq!(
                down.dw_flags & KEYEVENTF_EXTENDEDKEY.0,
                KEYEVENTF_EXTENDEDKEY.0,
                "{name} down extended"
            );

            let up = plan_keyboard_input(&KeyRef::named(name), scan_meta(), true)
                .unwrap_or_else(|| panic!("{name} up plan missing"));
            assert!(up.used_fallback_vk, "{name} up must fallback to VK");
            assert_eq!(up.w_vk, expected_vk, "{name} up vk");
            assert_eq!(up.w_scan, 0, "{name} up w_scan");
            assert_eq!(
                up.dw_flags,
                KEYEVENTF_EXTENDEDKEY.0 | KEYEVENTF_KEYUP.0,
                "{name} up flags"
            );

            // VK 模式下同样是 extended VK 且不算回退
            let vk = plan_keyboard_input(&KeyRef::named(name), vk_meta(), false).unwrap();
            assert_eq!(vk.w_vk, expected_vk, "{name} vk mode");
            assert_eq!(vk.w_scan, 0, "{name} vk mode w_scan");
            assert_eq!(
                vk.dw_flags & KEYEVENTF_EXTENDEDKEY.0,
                KEYEVENTF_EXTENDEDKEY.0,
                "{name} vk mode extended"
            );
            assert!(
                !vk.used_fallback_vk,
                "{name} vk mode must not mark fallback"
            );
        }
    }

    #[test]
    fn virtual_key_mode_pause_does_not_mark_fallback() {
        let pause = plan_keyboard_input(&KeyRef::named("PAUSE"), vk_meta(), false).unwrap();
        assert_eq!(pause.w_vk, 0x13);
        assert_eq!(pause.w_scan, 0);
        assert!(!pause.used_fallback_vk);
    }

    #[test]
    fn type_char_ascii_emits_single_down_up_pair() {
        let plans = plan_type_char('A');
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].w_vk, 0);
        assert_eq!(plans[0].w_scan, u16::from(b'A'));
        assert_eq!(plans[0].dw_flags, KEYEVENTF_UNICODE.0);
        assert_eq!(plans[1].dw_flags, KEYEVENTF_UNICODE.0 | KEYEVENTF_KEYUP.0);
    }

    #[test]
    fn type_char_chinese_bmp_emits_one_pair() {
        let plans = plan_type_char('中');
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].w_scan, '中' as u16);
        assert_eq!(plans[0].dw_flags, KEYEVENTF_UNICODE.0);
        assert_eq!(plans[1].dw_flags, KEYEVENTF_UNICODE.0 | KEYEVENTF_KEYUP.0);
    }

    #[test]
    fn type_char_non_bmp_emoji_splits_surrogates_into_two_pairs() {
        let ch = '🚀'; // U+1F680 -> 代理对 0xD83D, 0xDE80
        let mut buf = [0_u16; 2];
        let units = ch.encode_utf16(&mut buf);
        assert_eq!(units.len(), 2);

        let plans = plan_type_char(ch);
        assert_eq!(plans.len(), 4);
        for p in &plans {
            assert_eq!(p.w_vk, 0);
            assert_eq!(p.dw_flags & KEYEVENTF_UNICODE.0, KEYEVENTF_UNICODE.0);
            assert_eq!(p.dw_flags & KEYEVENTF_SCANCODE.0, 0);
        }
        assert_eq!(plans[0].w_scan, units[0]);
        assert_eq!(plans[0].dw_flags, KEYEVENTF_UNICODE.0);
        assert_eq!(plans[1].w_scan, units[0]);
        assert_eq!(plans[1].dw_flags, KEYEVENTF_UNICODE.0 | KEYEVENTF_KEYUP.0);
        assert_eq!(plans[2].w_scan, units[1]);
        assert_eq!(plans[2].dw_flags, KEYEVENTF_UNICODE.0);
        assert_eq!(plans[3].w_scan, units[1]);
        assert_eq!(plans[3].dw_flags, KEYEVENTF_UNICODE.0 | KEYEVENTF_KEYUP.0);
    }

    #[test]
    fn mouse_left_right_middle_flags_are_distinct_and_zero_data() {
        let cases = [
            (
                MacroMouseButton::Left,
                MOUSEEVENTF_LEFTDOWN.0,
                MOUSEEVENTF_LEFTUP.0,
            ),
            (
                MacroMouseButton::Right,
                MOUSEEVENTF_RIGHTDOWN.0,
                MOUSEEVENTF_RIGHTUP.0,
            ),
            (
                MacroMouseButton::Middle,
                MOUSEEVENTF_MIDDLEDOWN.0,
                MOUSEEVENTF_MIDDLEUP.0,
            ),
        ];
        for (btn, down_flag, up_flag) in cases {
            let d = plan_mouse_button(btn, true);
            assert_eq!(d.dw_flags, down_flag);
            assert_eq!(d.mouse_data, 0);
            assert_eq!((d.dx, d.dy), (0, 0));
            let u = plan_mouse_button(btn, false);
            assert_eq!(u.dw_flags, up_flag);
        }
    }

    #[test]
    fn mouse_x1_x2_use_xbutton_data_one_and_two_not_vk() {
        let x1_down = plan_mouse_button(MacroMouseButton::X1, true);
        assert_eq!(x1_down.dw_flags, MOUSEEVENTF_XDOWN.0);
        assert_eq!(x1_down.mouse_data, 1);
        assert_ne!(
            x1_down.mouse_data,
            u32::from(windows::Win32::UI::Input::KeyboardAndMouse::VK_XBUTTON1.0)
        );

        let x1_up = plan_mouse_button(MacroMouseButton::X1, false);
        assert_eq!(x1_up.dw_flags, MOUSEEVENTF_XUP.0);
        assert_eq!(x1_up.mouse_data, 1);

        let x2_down = plan_mouse_button(MacroMouseButton::X2, true);
        assert_eq!(x2_down.dw_flags, MOUSEEVENTF_XDOWN.0);
        assert_eq!(x2_down.mouse_data, 2);

        let x2_up = plan_mouse_button(MacroMouseButton::X2, false);
        assert_eq!(x2_up.dw_flags, MOUSEEVENTF_XUP.0);
        assert_eq!(x2_up.mouse_data, 2);
    }

    #[test]
    fn mouse_relative_move_has_move_without_absolute() {
        let m = plan_mouse_relative(-250, 75);
        assert_eq!(m.dx, -250);
        assert_eq!(m.dy, 75);
        assert_eq!(m.dw_flags, MOUSEEVENTF_MOVE.0);
        assert_eq!(m.dw_flags & MOUSEEVENTF_ABSOLUTE.0, 0);
        assert_eq!(m.mouse_data, 0);
    }

    #[test]
    fn mouse_wheel_vertical_horizontal_and_twos_complement() {
        let pos = plan_mouse_wheel(false, 2);
        assert_eq!(pos.dw_flags, MOUSEEVENTF_WHEEL.0);
        assert_eq!(pos.mouse_data, 240);

        let neg = plan_mouse_wheel(false, -1);
        assert_eq!(neg.mouse_data, (-120_i32) as u32);
        assert_eq!(neg.mouse_data as i32, -120);

        let horiz = plan_mouse_wheel(true, -3);
        assert_eq!(horiz.dw_flags, MOUSEEVENTF_HWHEEL.0);
        assert_eq!(horiz.mouse_data as i32, -360);
    }

    #[test]
    fn mouse_absolute_ghub_and_virtual_desktop_conversion() {
        let ghub = plan_mouse_absolute(
            10_000.0,
            50_000.0,
            CoordSpace::GHubNormalized65535,
            (-1920, 0, 3840, 1080),
        );
        assert_eq!((ghub.dx, ghub.dy), (10_000, 50_000));
        assert_eq!(
            ghub.dw_flags,
            MOUSEEVENTF_MOVE.0 | MOUSEEVENTF_ABSOLUTE.0 | MOUSEEVENTF_VIRTUALDESK.0
        );

        let corner = plan_mouse_absolute(
            1919.0,
            1079.0,
            CoordSpace::VirtualDesktopPixels,
            (-1920, 0, 3840, 1080),
        );
        assert_eq!((corner.dx, corner.dy), (65_535, 65_535));
        let left_top = plan_mouse_absolute(
            -1920.0,
            0.0,
            CoordSpace::VirtualDesktopPixels,
            (-1920, 0, 3840, 1080),
        );
        assert_eq!((left_top.dx, left_top.dy), (0, 0));
    }

    #[test]
    fn batch_preserves_exact_action_order_and_extra_info_magic() {
        let actions = vec![
            InputAction::KeyDown {
                key: KeyRef::named("LCTRL"),
            },
            InputAction::KeyDown {
                key: KeyRef::named("A"),
            },
            InputAction::TypeChar { ch: '中' },
            InputAction::MouseDown {
                button: MacroMouseButton::X1,
            },
            InputAction::MouseWheelVertical { clicks: -1 },
            InputAction::KeyUp {
                key: KeyRef::named("A"),
            },
            InputAction::KeyUp {
                key: KeyRef::named("LCTRL"),
            },
            InputAction::MouseUp {
                button: MacroMouseButton::X1,
            },
        ];
        let planned = plan_batch(&actions, scan_meta(), (0, 0, 1920, 1080)).unwrap();
        // LCTRL down, A down (扫描码), 中 down/up, X1 down, 滚轮, A up, LCTRL up, X1 up => 9 个原子输入
        assert_eq!(planned.len(), 9);
        let inputs: Vec<INPUT> = planned
            .iter()
            .copied()
            .map(PlannedInput::to_input)
            .collect();

        let (vk0, sc0, fl0, ex0) = crate::win32::send::keyboard_fields(&inputs[0]).unwrap();
        assert_eq!((vk0, sc0), (0, 0x1D));
        assert_eq!(fl0, KEYEVENTF_SCANCODE.0);
        assert_eq!(ex0, EXTRA_INFO_MAGIC as usize);

        let (_, sc1, fl1, _) = crate::win32::send::keyboard_fields(&inputs[1]).unwrap();
        assert_eq!(sc1, 0x1E);
        assert_eq!(fl1, KEYEVENTF_SCANCODE.0);

        assert_eq!(
            crate::win32::send::keyboard_fields(&inputs[2]).unwrap().1,
            '中' as u16
        );
        assert_eq!(
            crate::win32::send::keyboard_fields(&inputs[3]).unwrap().2,
            KEYEVENTF_UNICODE.0 | KEYEVENTF_KEYUP.0
        );

        assert_eq!(inputs[4].r#type, INPUT_MOUSE);
        let (xdx, xdy, xdata, xflags, xextra) =
            crate::win32::send::mouse_fields(&inputs[4]).unwrap();
        assert_eq!((xdx, xdy, xdata, xflags), (0, 0, 1, MOUSEEVENTF_XDOWN.0));
        assert_eq!(xextra, EXTRA_INFO_MAGIC as usize);

        assert_eq!(inputs[5].r#type, INPUT_MOUSE);
        let (_, _, wdata, wflags, _) = crate::win32::send::mouse_fields(&inputs[5]).unwrap();
        assert_eq!(wflags, MOUSEEVENTF_WHEEL.0);
        assert_eq!(wdata as i32, -120);

        assert_eq!(
            crate::win32::send::keyboard_fields(&inputs[6]).unwrap().2,
            KEYEVENTF_SCANCODE.0 | KEYEVENTF_KEYUP.0
        );
        assert_eq!(
            crate::win32::send::keyboard_fields(&inputs[7]).unwrap().2,
            KEYEVENTF_SCANCODE.0 | KEYEVENTF_KEYUP.0
        );
        assert_eq!(
            crate::win32::send::mouse_fields(&inputs[8]).unwrap().3,
            MOUSEEVENTF_XUP.0
        );
        assert_eq!(crate::win32_info::input_struct_size(), 40);
        assert_eq!(std::mem::size_of::<INPUT>(), 40);
    }

    #[test]
    fn release_stuck_plans_contain_only_release_events_with_magic() {
        let plans = release_common_input_plans();
        assert_eq!(plans.len(), 13); // 8 键盘修饰键 + 5 鼠标键
        for p in &plans {
            let input = p.to_input();
            match p {
                PlannedInput::Keyboard(_) => {
                    assert_eq!(input.r#type, INPUT_KEYBOARD);
                    let (_, _, flags, extra) = crate::win32::send::keyboard_fields(&input).unwrap();
                    assert_ne!(flags & KEYEVENTF_KEYUP.0, 0);
                    assert_eq!(extra, EXTRA_INFO_MAGIC as usize);
                }
                PlannedInput::Mouse(_) => {
                    assert_eq!(input.r#type, INPUT_MOUSE);
                    let (_, _, _, flags, extra) = crate::win32::send::mouse_fields(&input).unwrap();
                    assert!(
                        flags & MOUSEEVENTF_LEFTUP.0 != 0
                            || flags & MOUSEEVENTF_RIGHTUP.0 != 0
                            || flags & MOUSEEVENTF_MIDDLEUP.0 != 0
                            || flags & MOUSEEVENTF_XUP.0 != 0
                    );
                    assert_eq!(extra, EXTRA_INFO_MAGIC as usize);
                }
            }
        }
    }

    #[test]
    fn capabilities_are_all_enabled() {
        let backend = WinSendInputBackend::new();
        let cap = backend.capabilities();
        assert!(cap.relative_move);
        assert!(cap.absolute_move);
        assert!(cap.scan_code);
        assert!(cap.unicode_text);
        assert!(cap.horizontal_wheel);
        let cap_trait = <WinSendInputBackend as InputSink>::capabilities(&backend);
        assert_eq!(cap, cap_trait);
        assert_eq!(
            WinSendInputBackend::default().take_fallback_warnings(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn fallback_warning_dedup_and_take_clears_without_sending_os_input() {
        let mut backend = WinSendInputBackend::new();
        let actions = vec![
            InputAction::KeyDown {
                key: KeyRef::named("PAUSE"),
            },
            InputAction::KeyUp {
                key: KeyRef::named("PAUSE"),
            },
            InputAction::KeyDown {
                key: KeyRef::named("PRTSCN"),
            },
            InputAction::KeyDown {
                key: KeyRef::named("F13"),
            },
            InputAction::KeyDown {
                key: KeyRef::named("A"), // 有扫描码，不警告
            },
        ];
        // 直接测试纯记录逻辑，不调用 send_batch / SendInput。
        backend.record_fallback_warnings_once(&actions, scan_meta());
        let first = backend.take_fallback_warnings();
        assert_eq!(first.len(), 3, "PAUSE/PRTSCN/F13 各产生一次 Warning");
        assert!(
            backend.take_fallback_warnings().is_empty(),
            "take 后应清空待取队列"
        );

        // 再次发送同键也不重复产生一次性 Warning。
        backend.record_fallback_warnings_once(&actions, scan_meta());
        assert!(backend.take_fallback_warnings().is_empty());

        // VirtualKey 模式没有扫描码回退，不产生 Warning。
        backend.record_fallback_warnings_once(&actions, vk_meta());
        assert!(backend.take_fallback_warnings().is_empty());
    }

    #[test]
    fn unresolvable_named_key_and_empty_batch_plan() {
        assert!(
            plan_keyboard_input(&KeyRef::named("DEFINITELY_UNKNOWN_KEY"), vk_meta(), false)
                .is_none()
        );
        let empty = plan_batch(&[], vk_meta(), (0, 0, 1920, 1080)).unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    #[ignore = "真机交互测试：需阶段 3 人工 UAT 手动执行"]
    fn manual_zero_displacement_send_input_smoke() {
        assert_eq!(
            std::env::var("MACROBRIDGE_MANUAL_INPUT_UAT").as_deref(),
            Ok("1"),
            "需显式设置 MACROBRIDGE_MANUAL_INPUT_UAT=1 才允许运行真实 SendInput 冒烟测试"
        );
        let mut backend = WinSendInputBackend::new();
        backend
            .send_batch(
                &[InputAction::MouseMoveRelative { dx: 0, dy: 0 }],
                vk_meta(),
            )
            .unwrap();
        release_stuck_common_inputs().unwrap();
    }
}
