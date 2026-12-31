//! IR → XMBC SimKeys 文本导出器（契约 7.1 / ADR 0003 修订）。
//!
//! 纯函数、无副作用；不可无损表达的节点与超展开上限的 `repeat_times` 均返回 `ok=false`
//! 与带精确 `nodePath` 的 Error 诊断，绝不截断或只导出一半。

use core_types::error_codes as codes;
use core_types::external_launch::normalize_external_launch_path;
use core_types::keys::{canonical_named_key_name, key_info_by_name, resolve_key_ref};
use core_types::{
    Diagnostic, ExportResult, IrNode, IrProgram, KeyRef, LaunchStyle, MacroMouseButton,
    DEFAULT_CLICK_HOLD_MS,
};

/// `repeat_times` 展开后的最大叶子步骤数（契约 7.1）。
pub(crate) const EXPORT_MAX_LEAF_STEPS: u64 = 20_000;
/// 导出文本最大字符数（1 MiB = 1,048,576 字符）。
pub(crate) const EXPORT_MAX_CHARS: u64 = 1_048_576;

/// 导出递归深度保护（合法 IR 经 `ProgramValidator` 限制 ≤ 64，此处只防御未经校验的手工深树）。
const MAX_EXPORT_DEPTH: u32 = 128;

/// 8 个可作为 XMBC 修饰标签状态的键盘修饰键（不含 `APPS` 菜单键）。
pub(crate) const MODIFIER_CANONICAL_NAMES: [&str; 8] = [
    "LCTRL", "RCTRL", "LALT", "RALT", "LSHIFT", "RSHIFT", "LWIN", "RWIN",
];

fn is_modifier_canonical(name: &str) -> bool {
    MODIFIER_CANONICAL_NAMES.contains(&name)
}

fn modifier_tag_for_canonical(canonical: &str) -> Option<&'static str> {
    match canonical {
        "LCTRL" => Some("{CTRL}"),
        "RCTRL" => Some("{RCTRL}"),
        "LALT" => Some("{ALT}"),
        "RALT" => Some("{RALT}"),
        "LSHIFT" => Some("{SHIFT}"),
        "RSHIFT" => Some("{RSHIFT}"),
        "LWIN" => Some("{LWIN}"),
        "RWIN" => Some("{RWIN}"),
        _ => None,
    }
}

fn named_key_tag(canonical: &str) -> Option<&'static str> {
    match canonical {
        "SPACE" => Some("{SPACE}"),
        "RETURN" => Some("{RETURN}"),
        "ESCAPE" => Some("{ESCAPE}"),
        "TAB" => Some("{TAB}"),
        "BACKSPACE" => Some("{BACKSPACE}"),
        "DEL" => Some("{DEL}"),
        "INS" => Some("{INS}"),
        "PGUP" => Some("{PGUP}"),
        "PGDN" => Some("{PGDN}"),
        "HOME" => Some("{HOME}"),
        "END" => Some("{END}"),
        "UP" => Some("{UP}"),
        "DOWN" => Some("{DOWN}"),
        "LEFT" => Some("{LEFT}"),
        "RIGHT" => Some("{RIGHT}"),
        "CAPSLOCK" => Some("{CAPSLOCK}"),
        "NUMLOCK" => Some("{NUMLOCK}"),
        "SCROLLLOCK" => Some("{SCROLLLOCK}"),
        "BREAK" => Some("{BREAK}"),
        "CTRLBREAK" => Some("{CTRLBREAK}"),
        "PRTSCN" => Some("{PRTSCN}"),
        "PAUSE" => Some("{PAUSE}"),
        "APPS" => Some("{APPS}"),
        "NUM0" => Some("{NUM0}"),
        "NUM1" => Some("{NUM1}"),
        "NUM2" => Some("{NUM2}"),
        "NUM3" => Some("{NUM3}"),
        "NUM4" => Some("{NUM4}"),
        "NUM5" => Some("{NUM5}"),
        "NUM6" => Some("{NUM6}"),
        "NUM7" => Some("{NUM7}"),
        "NUM8" => Some("{NUM8}"),
        "NUM9" => Some("{NUM9}"),
        "NUMADD" => Some("{NUM+}"),
        "NUMSUB" => Some("{NUM-}"),
        "NUMMUL" => Some("{NUM*}"),
        "NUMDEC" => Some("{NUM.}"),
        "NUMDIV" => Some("{NUM/}"),
        "NUMENTER" => Some("{NUMENTER}"),
        "F1" => Some("{F1}"),
        "F2" => Some("{F2}"),
        "F3" => Some("{F3}"),
        "F4" => Some("{F4}"),
        "F5" => Some("{F5}"),
        "F6" => Some("{F6}"),
        "F7" => Some("{F7}"),
        "F8" => Some("{F8}"),
        "F9" => Some("{F9}"),
        "F10" => Some("{F10}"),
        "F11" => Some("{F11}"),
        "F12" => Some("{F12}"),
        "F13" => Some("{F13}"),
        "F14" => Some("{F14}"),
        "F15" => Some("{F15}"),
        "F16" => Some("{F16}"),
        "F17" => Some("{F17}"),
        "F18" => Some("{F18}"),
        "F19" => Some("{F19}"),
        "F20" => Some("{F20}"),
        "F21" => Some("{F21}"),
        "F22" => Some("{F22}"),
        "F23" => Some("{F23}"),
        "F24" => Some("{F24}"),
        // 媒体键 / 音量键 / 浏览器键（V1.2）
        "MEDIAPLAY" => Some("{MEDIAPLAY}"),
        "MEDIASTOP" => Some("{MEDIASTOP}"),
        "MEDIANEXT" => Some("{MEDIANEXT}"),
        "MEDIAPREV" => Some("{MEDIAPREV}"),
        "VOLUMEUP" => Some("{VOL+}"),
        "VOLUMEDOWN" => Some("{VOL-}"),
        "VOLUMEMUTE" => Some("{MUTE}"),
        "BROWSERBACK" => Some("{BACK}"),
        "BROWSERFORWARD" => Some("{FORWARD}"),
        "BROWSERSTOP" => Some("{STOP}"),
        "BROWSERREFRESH" => Some("{REFRESH}"),
        "BROWSERHOME" => Some("{WEBHOME}"),
        "BROWSERSEARCH" => Some("{SEARCH}"),
        "BROWSERFAVORITES" => Some("{FAVORITES}"),
        _ => None,
    }
}

/// 把 `KeyRef` 映射为**可点击目标**片段（绝不返回裸修饰标签）。
/// 无法解析为合法可点击键（未知键名、VK/扫描码越界）时返回 `None`。
pub(crate) fn key_label(key: &KeyRef) -> Option<String> {
    match key {
        KeyRef::Named { name } => {
            let canonical = canonical_named_key_name(name)?;
            if let Some(tag) = named_key_tag(canonical) {
                return Some(tag.to_string());
            }
            let bytes = canonical.as_bytes();
            if bytes.len() == 1 && (bytes[0].is_ascii_uppercase() || bytes[0].is_ascii_digit()) {
                return Some(canonical.to_string());
            }
            let info = key_info_by_name(canonical)?;
            Some(format!("{{VKC:{}}}", info.vk))
        }
        KeyRef::VirtualKey { code } => {
            if (1..=254).contains(code) {
                Some(format!("{{VKC:{code}}}"))
            } else {
                None
            }
        }
        KeyRef::ScanCode { code, extended } => {
            if !(1..=255).contains(code) {
                return None;
            }
            if *extended {
                Some(format!("{{SCE:{code}}}"))
            } else {
                Some(format!("{{SC:{code}}}"))
            }
        }
    }
}

fn mouse_down_tag(button: MacroMouseButton) -> &'static str {
    match button {
        MacroMouseButton::Left => "{LMBD}",
        MacroMouseButton::Right => "{RMBD}",
        MacroMouseButton::Middle => "{MMBD}",
        MacroMouseButton::X1 => "{MB4D}",
        MacroMouseButton::X2 => "{MB5D}",
    }
}

fn mouse_up_tag(button: MacroMouseButton) -> &'static str {
    match button {
        MacroMouseButton::Left => "{LMBU}",
        MacroMouseButton::Right => "{RMBU}",
        MacroMouseButton::Middle => "{MMBU}",
        MacroMouseButton::X1 => "{MB4U}",
        MacroMouseButton::X2 => "{MB5U}",
    }
}

fn mouse_click_tag(button: MacroMouseButton) -> &'static str {
    match button {
        MacroMouseButton::Left => "{LMB}",
        MacroMouseButton::Right => "{RMB}",
        MacroMouseButton::Middle => "{MMB}",
        MacroMouseButton::X1 => "{MB4}",
        MacroMouseButton::X2 => "{MB5}",
    }
}

fn unsupported_diag(
    message: impl Into<String>,
    suggestion: impl Into<String>,
    path: &str,
) -> Diagnostic {
    Diagnostic::error(codes::XMBC_EXPORT_UNSUPPORTED, message)
        .with_suggestion(suggestion)
        .with_node_path(path)
}

fn expand_limit_diag(message: impl Into<String>, path: &str) -> Diagnostic {
    Diagnostic::error(codes::XMBC_EXPORT_EXPAND_LIMIT, message)
        .with_suggestion(
            "纯 XMBC 文本没有循环标签，请减少 repeat_times 次数/嵌套层数或精简步骤后重试导出（本软件直接执行 IR 不受此文本展开上限限制）",
        )
        .with_node_path(path)
}

fn child_path(parent: &str, index: usize) -> String {
    if parent.is_empty() {
        index.to_string()
    } else {
        format!("{parent}.{index}")
    }
}

/// 精确 peephole：`key_down(M)` + `key_tap(K, h)` + `key_up(M)` → `{M标签}{HOLDMS:h}key_label(K)`。
fn try_peephole(m: &KeyRef, k: &KeyRef, hold_ms: Option<u32>, m2: &KeyRef) -> Option<String> {
    let rm = resolve_key_ref(m)?;
    let rm2 = resolve_key_ref(m2)?;
    if m != m2 && rm.vk != rm2.vk {
        return None;
    }
    let m_canonical = rm.canonical_name?;
    let m_tag = modifier_tag_for_canonical(m_canonical)?;

    let k_is_modifier = resolve_key_ref(k)
        .and_then(|r| r.canonical_name)
        .is_some_and(is_modifier_canonical);
    if k_is_modifier {
        return None;
    }

    let label = key_label(k)?;
    let h = hold_ms.unwrap_or(DEFAULT_CLICK_HOLD_MS);
    Some(format!("{m_tag}{{HOLDMS:{h}}}{label}"))
}

fn wheel_fragment(tag: &str, clicks: i32, path: &str) -> Result<String, Vec<Diagnostic>> {
    if clicks == 0 {
        return Err(vec![unsupported_diag(
            "滚轮动作 clicks 为 0，无实际滚动效果，无法导出为 XMBC 滚轮标签",
            "请将滚轮 clicks 改为非 0 整数，或删除该滚轮步骤",
            path,
        )]);
    }
    let n = u64::from(clicks.unsigned_abs());
    let chars = n.saturating_mul(tag.chars().count() as u64);
    if n > EXPORT_MAX_LEAF_STEPS || chars > EXPORT_MAX_CHARS {
        return Err(vec![expand_limit_diag(
            format!("单个滚轮节点展开 |clicks|={n} 格超出文本导出安全上限"),
            path,
        )]);
    }
    Ok(tag.repeat(n as usize))
}

fn export_leaf(node: &IrNode, path: &str) -> Result<(String, u64), Vec<Diagnostic>> {
    match node {
        IrNode::KeyTap { key, hold_ms } => {
            let label = key_label(key).ok_or_else(|| {
                vec![unsupported_diag(
                    format!("键盘点击的 KeyRef 无法解析为合法 XMBC 可点击目标：{key:?}"),
                    "请检查键名拼写，或将 VK 限制在 1..=254、扫描码限制在 1..=255",
                    path,
                )]
            })?;
            let h = hold_ms.unwrap_or(DEFAULT_CLICK_HOLD_MS);
            Ok((format!("{{HOLDMS:{h}}}{label}"), 1))
        }
        IrNode::MouseDown { button } => Ok((mouse_down_tag(*button).to_string(), 1)),
        IrNode::MouseUp { button } => Ok((mouse_up_tag(*button).to_string(), 1)),
        IrNode::MouseClick { button, hold_ms } => {
            let h = hold_ms.unwrap_or(DEFAULT_CLICK_HOLD_MS);
            Ok((format!("{{HOLDMS:{h}}}{}", mouse_click_tag(*button)), 1))
        }
        IrNode::MouseMoveRelative { dx, dy } => Ok((format!("{{MADD:{dx},{dy}}}"), 1)),
        IrNode::DelayMs { ms } => Ok((format!("{{WAITMS:{ms}}}"), 1)),
        IrNode::RandomDelayMs { min_ms, max_ms } => Ok((format!("{{WAITMS:{min_ms}-{max_ms}}}"), 1)),
        IrNode::MouseWheelVertical { clicks } => {
            let tag = if *clicks > 0 { "{MWUP}" } else { "{MWDN}" };
            wheel_fragment(tag, *clicks, path).map(|s| (s, 1))
        }
        IrNode::MouseWheelHorizontal { clicks } => {
            let tag = if *clicks > 0 { "{TILTR}" } else { "{TILTL}" };
            wheel_fragment(tag, *clicks, path).map(|s| (s, 1))
        }
        IrNode::TypeText { text } => {
            if !text.is_empty() && text.chars().all(|c| !c.is_ascii()) {
                Ok((text.clone(), 1))
            } else {
                Err(vec![unsupported_diag(
                    "type_text 含 ASCII 字符、花括号或为空，直接导出会被 XMBC 当作按键标签或裸键敲击",
                    "含英文/标点/花括号的文本请改用 key_tap 或显式键标签表达，纯非 ASCII 文本（如中文）可直接导出",
                    path,
                )])
            }
        }
        IrNode::MouseMoveAbsolute { .. } => Err(vec![unsupported_diag(
            "mouse_move_absolute（绝对坐标移动）无纯 XMBC 等价标签，拒绝导出",
            "如需导出为 XMBC 文本，请将绝对移动改为 mouse_move_relative 相对移动（{MADD:x,y}）",
            path,
        )]),
        IrNode::LaunchApp { path, style } => {
            // 路径在进入 IR 前已经过同一规则校验；这里再防御性校验一次，绝不导出非法字符。
            if let Err(reason) = normalize_external_launch_path(path) {
                return Err(vec![unsupported_diag(
                    format!("launch_app 路径非法，拒绝导出为 XMBC 文本：{reason}"),
                    "请将 path 改为带盘符的本地绝对 .exe 路径（不拼命令行参数）后重试",
                    path,
                )]);
            }
            let tag = match style {
                LaunchStyle::Normal => "RUN",
                LaunchStyle::Hidden => "RUNHID",
                LaunchStyle::Maximized => "RUNMAX",
                LaunchStyle::Minimized => "RUNMIN",
                LaunchStyle::NoActivate => "RUNINA",
            };
            Ok((format!("{{{tag}:{path}}}"), 1))
        }
        IrNode::ReleaseModifiers => Err(vec![unsupported_diag(
            "release_modifiers（释放修饰键账本）无纯 XMBC 等价标签，拒绝导出",
            "XMBC {CLEAR} 仅清除解析器待生效修饰状态、不能释放物理按住键，请移除该步骤或改用明确键标签",
            path,
        )]),
        IrNode::KeyDown { .. } | IrNode::KeyUp { .. } => Err(vec![unsupported_diag(
            format!(
                "裸 {} 既未构成合法 {{PRESS}}/{{RELEASE}} 配对，也未满足紧邻 `修饰键 key_down + key_tap + 同修饰键 key_up` 精确三元组配对条件，纯 XMBC 文本无法无损表达",
                node.kind_str()
            ),
            "若需表达按住/松开键盘按键，请成对提供同键 key_down 与 key_up（可跨其他步骤）；若需表达组合键，请将目标键点击紧邻放在对应修饰键 key_down 与 key_up 之间（如 key_down(LCTRL)、key_tap(C)、key_up(LCTRL)）",
            path,
        )]),
        IrNode::Sequence { .. } | IrNode::RepeatTimes { .. } => Err(vec![unsupported_diag(
            "内部导出状态错误：容器节点被当作叶子处理",
            "请重试导出；若持续出现请反馈该 IR 结构",
            path,
        )]),
    }
}

/// 导出任意节点，返回 `(导出文本, 展开的 IR 叶子节点数)`。
fn export_node(node: &IrNode, path: &str, depth: u32) -> Result<(String, u64), Vec<Diagnostic>> {
    if depth > MAX_EXPORT_DEPTH {
        return Err(vec![unsupported_diag(
            format!("IR 嵌套深度超过导出器安全上限 {MAX_EXPORT_DEPTH}"),
            "请减少 sequence/repeat_times 的嵌套层数",
            path,
        )]);
    }
    match node {
        IrNode::Sequence { steps } => export_steps(steps, path, depth + 1),
        IrNode::RepeatTimes { count, steps } => {
            let (body, one_leaves) = export_steps(steps, path, depth + 1)?;
            if body.is_empty() || *count == 0 {
                return Ok((String::new(), 0));
            }
            let one_chars = body.chars().count() as u64;
            let total_leaves = one_leaves.saturating_mul(u64::from(*count));
            let total_chars = one_chars.saturating_mul(u64::from(*count));
            if total_leaves > EXPORT_MAX_LEAF_STEPS || total_chars > EXPORT_MAX_CHARS {
                return Err(vec![expand_limit_diag(
                    format!(
                        "repeat_times（count={count}）展开后叶子步骤数 {total_leaves} / 文本字符数 {total_chars} 超出上限（叶子 ≤ {EXPORT_MAX_LEAF_STEPS}、字符 ≤ {EXPORT_MAX_CHARS}），已拒绝整段导出以防截断"
                    ),
                    path,
                )]);
            }
            Ok((body.repeat(*count as usize), total_leaves))
        }
        leaf => export_leaf(leaf, path),
    }
}

fn is_modifier_keyref(key: &KeyRef) -> bool {
    resolve_key_ref(key)
        .and_then(|r| r.canonical_name)
        .is_some_and(is_modifier_canonical)
}

/// `{PRESS}` / `{RELEASE}` 后携带的键标签；拒绝修饰键与无法解析的 KeyRef。
fn press_release_key_label(
    key: &KeyRef,
    path: &str,
    node_kind: &str,
) -> Result<String, Diagnostic> {
    if is_modifier_keyref(key) {
        return Err(unsupported_diag(
            format!(
                "修饰键 {node_kind}({}) 未满足紧邻 `修饰键 key_down + key_tap + 同修饰键 key_up` 精确三元组配对条件，纯 XMBC 文本无法无损表达",
                core_types::display_key(key)
            ),
            "若需表达组合键，请将目标键点击紧邻放在对应修饰键 key_down 与 key_up 之间（如 key_down(LCTRL)、key_tap(C)、key_up(LCTRL)）；{PRESS}/{RELEASE} 仅用于非修饰键盘按键",
            path,
        ));
    }
    key_label(key).ok_or_else(|| {
        unsupported_diag(
            format!("键盘动作的 KeyRef 无法解析为合法 XMBC 导出目标：{key:?}"),
            "请检查键名拼写，或将 VK 限制在 1..=254、扫描码限制在 1..=255",
            path,
        )
    })
}

fn export_press_key(
    key: &KeyRef,
    path: &str,
    held: &mut Vec<(KeyRef, String)>,
) -> Result<String, Diagnostic> {
    let label = press_release_key_label(key, path, "key_down")?;
    if held.iter().any(|(k, _)| k == key) {
        return Err(unsupported_diag(
            format!(
                "key_down({}) 重复按住尚未松开的同一按键，无法导出合法的 {{PRESS}}/{{RELEASE}} 配对",
                core_types::display_key(key)
            ),
            "请先为已按住的键补上 key_up 再重新按下，或删除重复的 key_down",
            path,
        ));
    }
    held.push((key.clone(), path.to_string()));
    // 追加 {CLEAR} 结束 press run，防止后续普通字符按键被卷入按住 run。
    Ok(format!("{{PRESS}}{label}{{CLEAR}}"))
}

fn export_release_key(
    key: &KeyRef,
    path: &str,
    held: &mut Vec<(KeyRef, String)>,
) -> Result<String, Diagnostic> {
    let label = press_release_key_label(key, path, "key_up")?;
    let Some(pos) = held.iter().position(|(k, _)| k == key) else {
        return Err(unsupported_diag(
            format!(
                "key_up({}) 释放了未由前面 key_down 按住的键，无法导出合法的 {{PRESS}}/{{RELEASE}} 配对",
                core_types::display_key(key)
            ),
            "请确保同一序列内先有同键 key_down 再出现 key_up",
            path,
        ));
    };
    held.remove(pos);
    // 追加 {CLEAR} 结束 release run，防止后续普通字符按键被卷入松开 run。
    Ok(format!("{{RELEASE}}{label}{{CLEAR}}"))
}

fn export_steps(
    steps: &[IrNode],
    parent_path: &str,
    child_depth: u32,
) -> Result<(String, u64), Vec<Diagnostic>> {
    if child_depth > MAX_EXPORT_DEPTH {
        return Err(vec![unsupported_diag(
            format!("IR 嵌套深度超过导出器安全上限 {MAX_EXPORT_DEPTH}"),
            "请减少 sequence/repeat_times 的嵌套层数",
            parent_path,
        )]);
    }
    let mut out = String::new();
    let mut leaves: u64 = 0;
    let mut errors: Vec<Diagnostic> = Vec::new();
    let mut held: Vec<(KeyRef, String)> = Vec::new();
    let mut i = 0usize;
    while i < steps.len() {
        let path_i = child_path(parent_path, i);
        if let [IrNode::KeyDown { key: m }, IrNode::KeyTap { key: k, hold_ms }, IrNode::KeyUp { key: m2 }, ..] =
            &steps[i..]
        {
            if let Some(frag) = try_peephole(m, k, *hold_ms, m2) {
                out.push_str(&frag);
                leaves = leaves.saturating_add(3);
                i += 3;
                continue;
            }
        }
        match &steps[i] {
            IrNode::KeyDown { key } => match export_press_key(key, &path_i, &mut held) {
                Ok(frag) => {
                    out.push_str(&frag);
                    leaves = leaves.saturating_add(1);
                }
                Err(d) => errors.push(d),
            },
            IrNode::KeyUp { key } => match export_release_key(key, &path_i, &mut held) {
                Ok(frag) => {
                    out.push_str(&frag);
                    leaves = leaves.saturating_add(1);
                }
                Err(d) => errors.push(d),
            },
            _ => match export_node(&steps[i], &path_i, child_depth) {
                Ok((frag, child_leaves)) => {
                    out.push_str(&frag);
                    leaves = leaves.saturating_add(child_leaves);
                }
                Err(mut errs) => errors.append(&mut errs),
            },
        }
        i += 1;
    }
    for (key, press_path) in held {
        errors.push(unsupported_diag(
            format!(
                "key_down({}) 在序列结束前没有配对的 key_up，纯 XMBC 文本无法导出会导致卡键的 {{PRESS}}",
                core_types::display_key(&key)
            ),
            "请为每个 key_down 补充同一按键的 key_up（如 {PRESS}e{WAITMS:100}{RELEASE}e），或删除该 key_down",
            &press_path,
        ));
    }
    if errors.is_empty() {
        Ok((out, leaves))
    } else {
        Err(errors)
    }
}

/// 将 IR 导出为 XMBC SimKeys 文本（PRD 8.4 / 契约 7.1 / ADR 0003）。
///
/// 导出失败时 `ok = false`、`text = None`，`diagnostics` 含带 `nodePath` 的 Error 诊断，绝不截断输出。
pub fn export_xmbc(ir: &IrProgram) -> ExportResult {
    match export_node(&ir.root, "", 1) {
        Ok((text, _)) => {
            let total_chars = text.chars().count() as u64;
            if total_chars > EXPORT_MAX_CHARS {
                ExportResult::failure(vec![expand_limit_diag(
                    format!(
                        "导出文本总字符数 {total_chars} 超出 1 MiB（{EXPORT_MAX_CHARS} 字符）上限，已拒绝截断导出"
                    ),
                    "",
                )])
            } else {
                ExportResult::ok_text(text)
            }
        }
        Err(diags) => ExportResult::failure(diags),
    }
}
