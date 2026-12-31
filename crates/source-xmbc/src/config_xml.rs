//! XMBC 2.20.5 完整配置文件（`XMBCSettings.xml`）安全解析与拆解规划（阶段 2 V1.1-1）。
//!
//! 安全约束：
//! - 使用 `quick-xml` 只读解析，**拒绝 DTD/DOCTYPE**（`Event::DocType` 直接报错），不解析/加载任何外部实体或资源；
//! - 输入大小 ≤ 10 MiB、元素总数 ≤ 200,000、嵌套深度 ≤ 64（防 XML 炸弹）；
//! - 仅接受 `version major == 2` 的 XMBC 配置；所有错误转为 `Diagnostic`/`ApiError`，绝不 panic。
//!
//! 映射规则（详见 `docs/api-contract.md` 阶段 2 增补）：
//! - `<Default>` 与 `<Applications>` 的模拟按键（`keys` 非空）按 `<Layers Number>` 扫描层 0..N-1，
//!   每个有内容的层拆成独立方案；应用方案自动写入阶段 1 的 `process_names` 规则；
//! - 按钮 `Left/Right/Middle/XLeft/XRight` → 触发器左/右/中/X1/X2，默认 `onPress`；`blockmouse="true"` → `blockOriginal=true`；
//! - `TiltLeft/TiltRight/WheelUp/WheelDown`、无 keys 的原生动作码（`action != 40`）、非空 `mts` 增强元素进入兼容报告；
//!   空的 `<mts keys="" action="0" .../>` 占位不计入 unsupported，只在诊断中汇总忽略条数；
//! - `<Application>` 上除 `Name`/`Description`/`Enabled` 外的全部属性（如 `MatchType`/`SwapButtons`/`InvertScrolling` 等）
//!   系统化列入 `XMBC_SETTING_UNMAPPED` 报告，绝不静默丢失；
//! - `active="false"` 按钮：保留解析与展示（不丢数据），但**默认不勾选**（`defaultSelected=false`）并附 Info 诊断
//!   `XMBC_BUTTON_DISABLED`，用户可手动勾选后导入。

use std::collections::HashMap;

use core_types::error_codes as codes;
use core_types::{
    unique_name, Diagnostic, IrProgram, MacroSourceAdapter, ParseOptions, PhysicalMouseButton,
    PlaybackMode, Severity, SourceInput, XmbcUnsupportedEntryDto,
};
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::XmbcAdapter;

/// XMBC 配置文件大小上限（10 MiB）。
pub const MAX_XMBC_CONFIG_BYTES: usize = 10 * 1024 * 1024;
const MAX_XML_ELEMENTS: usize = 200_000;
const MAX_XML_DEPTH: usize = 64;

const BASE_BUTTONS: [&str; 9] = [
    "Left",
    "Right",
    "Middle",
    "XLeft",
    "XRight",
    "TiltLeft",
    "TiltRight",
    "WheelUp",
    "WheelDown",
];

const TILT_WHEEL_BUTTONS: [&str; 4] = ["TiltLeft", "TiltRight", "WheelUp", "WheelDown"];

/// `<Application>` 上真正被映射到 MacroBridge 配置的属性白名单；其余全部进入 `XMBC_SETTING_UNMAPPED` 报告。
const MAPPED_APP_ATTRS: &[&str] = &["Name", "Description", "Enabled"];

const UNMAPPED_APP_CHILD_TAGS: [&str; 5] = [
    "LayerNames",
    "AutoSwitch",
    "RevertLayer1",
    "DisableNextPrev",
    "Disable",
];

#[derive(Debug, Clone)]
pub struct XmbcPlanBinding {
    pub key: String,
    pub button: String,
    pub action_code: i32,
    pub desc: String,
    pub keys_source: String,
    pub trigger: Option<PhysicalMouseButton>,
    pub playback_mode: PlaybackMode,
    pub block_original: bool,
    pub macro_name: String,
    pub disabled_in_xmbc: bool,
    pub program: Option<IrProgram>,
    pub diagnostics: Vec<Diagnostic>,
}

impl XmbcPlanBinding {
    pub fn importable(&self) -> bool {
        self.program.is_some() && !self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

#[derive(Debug, Clone)]
pub struct XmbcPlanProfile {
    pub key: String,
    pub name: String,
    pub notes: String,
    pub source_layer: u32,
    pub source_application: Option<String>,
    pub process_rule: Vec<String>,
    pub bindings: Vec<XmbcPlanBinding>,
    pub diagnostics: Vec<Diagnostic>,
}

impl XmbcPlanProfile {
    pub fn importable(&self) -> bool {
        self.bindings.iter().any(XmbcPlanBinding::importable)
    }
}

#[derive(Debug, Clone)]
pub struct XmbcConfigImportPlan {
    pub xmbc_version: String,
    pub profiles: Vec<XmbcPlanProfile>,
    pub unsupported: Vec<XmbcUnsupportedEntryDto>,
    pub diagnostics: Vec<Diagnostic>,
}

struct RawButton {
    tag: String,
    base: &'static str,
    layer: u32,
    attrs: HashMap<String, String>,
    mts: Vec<HashMap<String, String>>,
}

struct RawApplication {
    name: String,
    description: String,
    enabled: bool,
    attrs: HashMap<String, String>,
    buttons: Vec<RawButton>,
    unmapped_children: Vec<String>,
}

#[derive(Clone, Copy)]
enum ButtonOwner {
    Default,
    App(usize),
}

enum Ctx {
    Root,
    Default,
    Applications,
    Application(usize),
    Button(ButtonOwner, usize),
    Ignored,
}

fn xml_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::error(codes::XMBC_CONFIG_XML_INVALID, message)
}

fn parse_bool_attr(attrs: &HashMap<String, String>, key: &str, default: bool) -> bool {
    match attrs.get(key).map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if v == "true" || v == "1" => true,
        Some(v) if v == "false" || v == "0" => false,
        _ => default,
    }
}

fn parse_i32_attr(attrs: &HashMap<String, String>, key: &str, default: i32) -> i32 {
    attrs
        .get(key)
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or(default)
}

fn parse_button_tag(tag: &str) -> Option<(&'static str, u32)> {
    if let Some(base) = BASE_BUTTONS.iter().copied().find(|b| *b == tag) {
        return Some((base, 0));
    }
    let (base, suffix) = tag.rsplit_once("_Layer")?;
    let base = BASE_BUTTONS.iter().copied().find(|b| *b == base)?;
    let layer: u32 = suffix.trim().parse().ok()?;
    if (1..=9).contains(&layer) {
        Some((base, layer))
    } else {
        None
    }
}

fn is_tilt_wheel(base: &str) -> bool {
    TILT_WHEEL_BUTTONS.contains(&base)
}

fn trigger_for_button(base: &str) -> Option<PhysicalMouseButton> {
    match base {
        "Left" => Some(PhysicalMouseButton::Left),
        "Right" => Some(PhysicalMouseButton::Right),
        "Middle" => Some(PhysicalMouseButton::Middle),
        "XLeft" => Some(PhysicalMouseButton::X1),
        "XRight" => Some(PhysicalMouseButton::X2),
        _ => None,
    }
}

fn decode_attrs(
    e: &quick_xml::events::BytesStart<'_>,
) -> Result<HashMap<String, String>, Diagnostic> {
    let mut out = HashMap::new();
    for attr in e.attributes() {
        let attr = attr.map_err(|err| xml_error(format!("XML 属性解析失败：{err}")))?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).to_string();
        let value = attr
            .unescape_value()
            .map_err(|err| xml_error(format!("XML 属性值转义解析失败：{err}")))?
            .into_owned();
        out.insert(key, value);
    }
    Ok(out)
}

struct RawConfig {
    version: (u32, u32, u32, u32),
    layers_number: u32,
    default_buttons: Vec<RawButton>,
    applications: Vec<RawApplication>,
}

fn parse_raw_xml(xml_text: &str) -> Result<RawConfig, Diagnostic> {
    if xml_text.len() > MAX_XMBC_CONFIG_BYTES {
        return Err(Diagnostic::error(
            codes::XMBC_CONFIG_TOO_LARGE,
            format!(
                "XMBC 配置文件大小 {} 字节超过上限 {MAX_XMBC_CONFIG_BYTES}（10 MiB）",
                xml_text.len()
            ),
        ));
    }
    if xml_text.trim().is_empty() {
        return Err(xml_error("XMBC 配置文件为空"));
    }
    let mut reader = Reader::from_str(xml_text);
    let mut version: Option<(u32, u32, u32, u32)> = None;
    let mut layers_number: Option<u32> = None;
    let mut default_buttons: Vec<RawButton> = Vec::new();
    let mut applications: Vec<RawApplication> = Vec::new();
    let mut stack: Vec<Ctx> = Vec::new();
    let mut element_count = 0usize;
    let mut root_seen = false;

    loop {
        let event = reader
            .read_event()
            .map_err(|err| xml_error(format!("XML 语法错误：{err}")))?;
        match event {
            Event::Start(e) => {
                element_count += 1;
                if element_count > MAX_XML_ELEMENTS {
                    return Err(Diagnostic::error(
                        codes::XMBC_CONFIG_LIMIT_EXCEEDED,
                        format!("XML 元素数量超过上限 {MAX_XML_ELEMENTS}"),
                    ));
                }
                if stack.len() + 1 > MAX_XML_DEPTH {
                    return Err(Diagnostic::error(
                        codes::XMBC_CONFIG_LIMIT_EXCEEDED,
                        format!("XML 嵌套深度超过上限 {MAX_XML_DEPTH}"),
                    ));
                }
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let attrs = decode_attrs(&e)?;
                let ctx = handle_start(
                    &tag,
                    attrs,
                    &mut stack,
                    &mut root_seen,
                    &mut version,
                    &mut layers_number,
                    &mut default_buttons,
                    &mut applications,
                )?;
                stack.push(ctx);
            }
            Event::Empty(e) => {
                element_count += 1;
                if element_count > MAX_XML_ELEMENTS {
                    return Err(Diagnostic::error(
                        codes::XMBC_CONFIG_LIMIT_EXCEEDED,
                        format!("XML 元素数量超过上限 {MAX_XML_ELEMENTS}"),
                    ));
                }
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let attrs = decode_attrs(&e)?;
                let _ctx = handle_start(
                    &tag,
                    attrs,
                    &mut stack,
                    &mut root_seen,
                    &mut version,
                    &mut layers_number,
                    &mut default_buttons,
                    &mut applications,
                )?;
            }
            Event::End(_) => {
                stack.pop();
            }
            Event::DocType(_) => {
                return Err(xml_error(
                    "安全限制：XMBC 配置文件包含 DTD/DOCTYPE，已拒绝解析（不处理 DTD 与外部实体）",
                ));
            }
            Event::Eof => break,
            _ => {}
        }
    }

    if !root_seen {
        return Err(xml_error("XML 缺少根元素 <root>"));
    }
    if stack.len() > 1 {
        return Err(xml_error("XML 存在未闭合的元素"));
    }
    let Some((major, minor, revision, build)) = version else {
        return Err(Diagnostic::error(
            codes::XMBC_CONFIG_VERSION_UNSUPPORTED,
            "XMBC 配置缺少 <version major=... minor=... revision=... /> 版本声明",
        ));
    };
    if major != 2 {
        return Err(Diagnostic::error(
            codes::XMBC_CONFIG_VERSION_UNSUPPORTED,
            format!(
                "不支持的 XMBC 配置版本 {major}.{minor}.{revision}.{build}（仅支持 2.x 版本，如 2.20.5）"
            ),
        ));
    }
    let layers = layers_number.unwrap_or(1).clamp(1, 10);
    Ok(RawConfig {
        version: (major, minor, revision, build),
        layers_number: layers,
        default_buttons,
        applications,
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_start(
    tag: &str,
    attrs: HashMap<String, String>,
    stack: &mut [Ctx],
    root_seen: &mut bool,
    version: &mut Option<(u32, u32, u32, u32)>,
    layers_number: &mut Option<u32>,
    default_buttons: &mut Vec<RawButton>,
    applications: &mut Vec<RawApplication>,
) -> Result<Ctx, Diagnostic> {
    let parent = stack.last();
    if parent.is_none() {
        if tag != "root" {
            return Err(xml_error(format!(
                "XMBC 配置根元素必须为 <root>，实际为 <{tag}>"
            )));
        }
        *root_seen = true;
        return Ok(Ctx::Root);
    }
    match (tag, parent) {
        ("version", Some(Ctx::Root)) => {
            let major = attrs
                .get("major")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .ok_or_else(|| {
                    Diagnostic::error(
                        codes::XMBC_CONFIG_VERSION_UNSUPPORTED,
                        "<version> 缺少合法整数 major 属性",
                    )
                })?;
            let minor = attrs
                .get("minor")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(0);
            let revision = attrs
                .get("revision")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(0);
            let build = attrs
                .get("build")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(0);
            *version = Some((major, minor, revision, build));
            Ok(Ctx::Ignored)
        }
        ("Layers", Some(Ctx::Root)) => {
            if let Some(n) = attrs
                .get("Number")
                .and_then(|v| v.trim().parse::<u32>().ok())
            {
                *layers_number = Some(n);
            }
            Ok(Ctx::Ignored)
        }
        ("Default", Some(Ctx::Root)) => Ok(Ctx::Default),
        ("Applications", Some(Ctx::Root)) => Ok(Ctx::Applications),
        ("Application", Some(Ctx::Applications)) => {
            let name = attrs.get("Name").cloned().unwrap_or_default();
            let description = attrs.get("Description").cloned().unwrap_or_default();
            let enabled = parse_bool_attr(&attrs, "Enabled", true);
            applications.push(RawApplication {
                name,
                description,
                enabled,
                attrs,
                buttons: Vec::new(),
                unmapped_children: Vec::new(),
            });
            Ok(Ctx::Application(applications.len() - 1))
        }
        (_, Some(Ctx::Application(app_idx))) => {
            if let Some((base, layer)) = parse_button_tag(tag) {
                let idx = applications[*app_idx].buttons.len();
                applications[*app_idx].buttons.push(RawButton {
                    tag: tag.to_string(),
                    base,
                    layer,
                    attrs,
                    mts: Vec::new(),
                });
                return Ok(Ctx::Button(ButtonOwner::App(*app_idx), idx));
            }
            if UNMAPPED_APP_CHILD_TAGS.contains(&tag) {
                let list = &mut applications[*app_idx].unmapped_children;
                if !list.iter().any(|t| t == tag) {
                    list.push(tag.to_string());
                }
            }
            Ok(Ctx::Ignored)
        }
        ("mts", Some(Ctx::Button(owner, idx))) => {
            let (owner, idx) = (*owner, *idx);
            match owner {
                ButtonOwner::Default => {
                    if let Some(b) = default_buttons.get_mut(idx) {
                        b.mts.push(attrs);
                    }
                }
                ButtonOwner::App(app_idx) => {
                    if let Some(b) = applications
                        .get_mut(app_idx)
                        .and_then(|a| a.buttons.get_mut(idx))
                    {
                        b.mts.push(attrs);
                    }
                }
            }
            Ok(Ctx::Ignored)
        }
        (_, Some(Ctx::Default)) => {
            if let Some((base, layer)) = parse_button_tag(tag) {
                let idx = default_buttons.len();
                default_buttons.push(RawButton {
                    tag: tag.to_string(),
                    base,
                    layer,
                    attrs,
                    mts: Vec::new(),
                });
                return Ok(Ctx::Button(ButtonOwner::Default, idx));
            }
            Ok(Ctx::Ignored)
        }
        _ => Ok(Ctx::Ignored),
    }
}

fn push_unsupported(
    out: &mut Vec<XmbcUnsupportedEntryDto>,
    profile_name: &str,
    layer: u32,
    button: &RawButton,
    category: &str,
    reason: String,
) {
    out.push(XmbcUnsupportedEntryDto {
        profile_name: profile_name.to_string(),
        source_layer: layer,
        button: button.tag.clone(),
        action_code: button
            .attrs
            .get("action")
            .and_then(|v| v.trim().parse::<i32>().ok()),
        desc: button.attrs.get("desc").cloned().unwrap_or_default(),
        keys_source: button.attrs.get("keys").cloned().unwrap_or_default(),
        category: category.to_string(),
        reason,
    });
}

/// 空 `<mts keys="" action="0" .../>` 占位（无实际动作）判定：不进入 unsupported 噪音报告。
fn is_empty_mts_placeholder(mts: &HashMap<String, String>) -> bool {
    let keys = mts.get("keys").map(|s| s.trim()).unwrap_or("");
    let action = mts
        .get("action")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or(0);
    keys.is_empty() && action == 0
}

fn push_mts_unsupported(
    out: &mut Vec<XmbcUnsupportedEntryDto>,
    ignored_placeholders: &mut u32,
    profile_name: &str,
    layer: u32,
    button: &RawButton,
) {
    for mts in &button.mts {
        if is_empty_mts_placeholder(mts) {
            *ignored_placeholders = ignored_placeholders.saturating_add(1);
            continue;
        }
        out.push(XmbcUnsupportedEntryDto {
            profile_name: profile_name.to_string(),
            source_layer: layer,
            button: button.tag.clone(),
            action_code: mts.get("action").and_then(|v| v.parse().ok()),
            desc: String::new(),
            keys_source: mts.get("keys").cloned().unwrap_or_default(),
            category: "mts".to_string(),
            reason: "mts 鼠标移动/滚轮增强元素不在 MVP 映射范围，未导入".to_string(),
        });
    }
}

fn profile_display_name(app_label: Option<&str>, layer: u32) -> String {
    match (app_label, layer) {
        (None, 0) => "默认方案（XMBC）".to_string(),
        (None, n) => format!("默认方案 · 第 {} 层（XMBC）", n + 1),
        (Some(label), 0) => format!("{label}（XMBC）"),
        (Some(label), n) => format!("{label} · 第 {} 层（XMBC）", n + 1),
    }
}

fn build_plan(raw: RawConfig, options: &ParseOptions) -> XmbcConfigImportPlan {
    let adapter = XmbcAdapter::new();
    let mut profiles: Vec<XmbcPlanProfile> = Vec::new();
    let mut unsupported: Vec<XmbcUnsupportedEntryDto> = Vec::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut used_macro_names: Vec<String> = Vec::new();
    let mut mts_placeholders_ignored: u32 = 0;
    let xmbc_version = format!("{}.{}.{}", raw.version.0, raw.version.1, raw.version.2);
    let layers_count = raw.layers_number;

    // ===== <Default> =====
    for layer in 0..layers_count {
        let profile_name = profile_display_name(None, layer);
        let profile_key = format!("default:layer{layer}");
        let mut bindings: Vec<XmbcPlanBinding> = Vec::new();
        for button in raw.default_buttons.iter().filter(|b| b.layer == layer) {
            push_mts_unsupported(
                &mut unsupported,
                &mut mts_placeholders_ignored,
                &profile_name,
                layer,
                button,
            );
            if is_tilt_wheel(button.base) {
                push_unsupported(
                    &mut unsupported,
                    &profile_name,
                    layer,
                    button,
                    "tiltWheel",
                    "TiltLeft/TiltRight/WheelUp/WheelDown 按钮在当前版本无对应触发器，未导入"
                        .to_string(),
                );
                continue;
            }
            let keys = button.attrs.get("keys").cloned().unwrap_or_default();
            let action_code = parse_i32_attr(&button.attrs, "action", 40);
            if keys.trim().is_empty() {
                if action_code != 40 {
                    push_unsupported(
                        &mut unsupported,
                        &profile_name,
                        layer,
                        button,
                        "nativeAction",
                        format!("原生动作码 action={action_code} 无法映射为模拟按键，未导入"),
                    );
                }
                continue;
            }
            bindings.push(build_binding(
                &adapter,
                &profile_key,
                &profile_name,
                button,
                &keys,
                action_code,
                options,
                &mut used_macro_names,
            ));
        }
        if layer == 0 || bindings.iter().any(XmbcPlanBinding::importable) {
            let mut profile_diags = Vec::new();
            if bindings.is_empty() && layer == 0 {
                profile_diags.push(Diagnostic::info(
                    "XMBC_DEFAULT_EMPTY",
                    "<Default> 全局默认配置未包含模拟按键映射（保留默认方案占位）",
                ));
            }
            profiles.push(XmbcPlanProfile {
                key: profile_key,
                name: profile_name,
                notes: "来源 XMBC 配置：<Default> 全局默认配置".to_string(),
                source_layer: layer,
                source_application: None,
                process_rule: Vec::new(),
                bindings,
                diagnostics: profile_diags,
            });
        }
    }

    // ===== <Applications> =====
    for app in &raw.applications {
        if !app.enabled {
            diagnostics.push(Diagnostic::info(
                "XMBC_APP_DISABLED",
                format!(
                    "应用 `{}`（{}）Enabled=\"false\"，已跳过不导入",
                    app.name, app.description
                ),
            ));
            continue;
        }
        let app_label = if app.description.trim().is_empty() {
            app.name.trim().to_string()
        } else {
            app.description.trim().to_string()
        };
        let app_label = if app_label.is_empty() {
            app.name.clone()
        } else {
            app_label
        };
        // 白名单之外的应用属性全部系统化列入报告（不再只报 5 个固定键，避免其余属性静默丢失）。
        let mut unmapped_attrs: Vec<String> = app
            .attrs
            .iter()
            .filter(|(k, _)| !MAPPED_APP_ATTRS.contains(&k.as_str()))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        unmapped_attrs.sort();
        if !unmapped_attrs.is_empty() {
            diagnostics.push(Diagnostic::info(
                "XMBC_SETTING_UNMAPPED",
                format!(
                    "应用「{}」以下属性无法映射为 MacroBridge 配置，未导入：{}",
                    app.name,
                    unmapped_attrs.join("、")
                ),
            ));
        }
        if !app.unmapped_children.is_empty() {
            diagnostics.push(Diagnostic::info(
                "XMBC_LAYER_SETTINGS_UNMAPPED",
                format!(
                    "应用「{}」的层切换/自动层设置（{}）未映射（各层模拟按键按层拆分为独立方案，不自动切换层）",
                    app.name,
                    app.unmapped_children.join("/")
                ),
            ));
        }
        let process_rule: Vec<String> = app
            .name
            .split("||")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        for layer in 0..layers_count {
            let profile_name = profile_display_name(Some(&app_label), layer);
            let profile_key = format!("app:{}:layer{layer}", app.name);
            let mut bindings: Vec<XmbcPlanBinding> = Vec::new();
            for button in app.buttons.iter().filter(|b| b.layer == layer) {
                push_mts_unsupported(
                    &mut unsupported,
                    &mut mts_placeholders_ignored,
                    &profile_name,
                    layer,
                    button,
                );
                if is_tilt_wheel(button.base) {
                    push_unsupported(
                        &mut unsupported,
                        &profile_name,
                        layer,
                        button,
                        "tiltWheel",
                        "TiltLeft/TiltRight/WheelUp/WheelDown 按钮在当前版本无对应触发器，未导入"
                            .to_string(),
                    );
                    continue;
                }
                let keys = button.attrs.get("keys").cloned().unwrap_or_default();
                let action_code = parse_i32_attr(&button.attrs, "action", 40);
                if keys.trim().is_empty() {
                    if action_code != 40 {
                        push_unsupported(
                            &mut unsupported,
                            &profile_name,
                            layer,
                            button,
                            "nativeAction",
                            format!("原生动作码 action={action_code} 无法映射为模拟按键，未导入"),
                        );
                    }
                    continue;
                }
                bindings.push(build_binding(
                    &adapter,
                    &profile_key,
                    &profile_name,
                    button,
                    &keys,
                    action_code,
                    options,
                    &mut used_macro_names,
                ));
            }
            if bindings.is_empty() {
                continue;
            }
            profiles.push(XmbcPlanProfile {
                key: profile_key,
                name: profile_name,
                notes: format!(
                    "来源 XMBC 配置：应用 `{}`（{}），进程规则：{}；层：{}",
                    app.name,
                    app.description,
                    if process_rule.is_empty() {
                        "（无）".to_string()
                    } else {
                        process_rule.join(" / ")
                    },
                    if layer == 0 {
                        "基础层（Layer0）".to_string()
                    } else {
                        format!("第 {} 层（Layer{}）", layer + 1, layer)
                    }
                ),
                source_layer: layer,
                source_application: Some(app.name.clone()),
                process_rule: process_rule.clone(),
                bindings,
                diagnostics: Vec::new(),
            });
        }
    }

    if mts_placeholders_ignored > 0 {
        diagnostics.push(Diagnostic::info(
            "XMBC_EMPTY_MTS_IGNORED",
            format!(
                "已忽略 {mts_placeholders_ignored} 条空 mts 占位（keys 为空且 action=0，无实际动作），不计入不支持报告"
            ),
        ));
    }

    XmbcConfigImportPlan {
        xmbc_version,
        profiles,
        unsupported,
        diagnostics,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_binding(
    adapter: &XmbcAdapter,
    profile_key: &str,
    profile_name: &str,
    button: &RawButton,
    keys: &str,
    action_code: i32,
    options: &ParseOptions,
    used_macro_names: &mut Vec<String>,
) -> XmbcPlanBinding {
    let key = format!("{profile_key}:{}", button.tag);
    let desc = button.attrs.get("desc").cloned().unwrap_or_default();
    let desired_name = if desc.trim().is_empty() {
        format!("{}（{}）", button.tag, profile_name)
    } else {
        desc.trim().to_string()
    };
    let macro_name = unique_name(used_macro_names, &desired_name, "XMBC 宏");
    used_macro_names.push(macro_name.clone());

    let trigger = trigger_for_button(button.base);
    let block_original = parse_bool_attr(&button.attrs, "blockmouse", false);
    let active = parse_bool_attr(&button.attrs, "active", true);
    let disabled_in_xmbc = !active;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    if disabled_in_xmbc {
        diagnostics.push(Diagnostic::info(
            "XMBC_BUTTON_DISABLED",
            format!(
                "按钮 {} 在 XMBC 配置中 active=\"false\"（已禁用）；已保留解析展示但默认不勾选，需手动勾选后才导入",
                button.tag
            ),
        ));
    }
    if block_original
        && matches!(
            trigger,
            Some(PhysicalMouseButton::Left) | Some(PhysicalMouseButton::Right)
        )
    {
        diagnostics.push(Diagnostic::info(
            "XMBC_LEFT_RIGHT_BLOCK",
            format!(
                "按钮 {} 设置 blockmouse=\"true\"：导入后左/右键将拦截原键，请在方案页确认",
                button.tag
            ),
        ));
    }
    let unmapped_attrs: Vec<String> = ["keyaction", "keyrepeat", "randomisedelay"]
        .iter()
        .filter_map(|k| button.attrs.get(*k).map(|v| format!("{k}={v}")))
        .collect();
    if !unmapped_attrs.is_empty() {
        diagnostics.push(Diagnostic::info(
            "XMBC_BUTTON_ATTR_UNMAPPED",
            format!(
                "按钮 {} 的 XMBC 属性（{}）语义未确认，未映射（默认按 onPress 单击执行一次）",
                button.tag,
                unmapped_attrs.join("、")
            ),
        ));
    }

    let outcome = adapter.parse(
        &SourceInput {
            text: keys.to_string(),
            file_name: None,
            declared_source_app: None,
            declared_source_version: None,
        },
        options,
    );
    let mut program: Option<IrProgram> = None;
    if outcome.has_global_errors() {
        let mut errs: Vec<Diagnostic> = outcome
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .cloned()
            .collect();
        if errs.is_empty() {
            errs.push(Diagnostic::error(
                codes::XMBC_CONFIG_XML_INVALID,
                format!("按钮 {} 的 keys 解析失败（无具体诊断）", button.tag),
            ));
        }
        diagnostics.extend(errs);
    } else if let Some(cand) = outcome.candidates.first() {
        // V1.2 验收修复（P1）：候选的非 Error 诊断（至少 Warning，含 `XMBC_RUN_REQUIRES_AUTHORIZATION`）
        // 必须并入绑定诊断，让预览页能看到 `{RUN*}` 外部程序启动警告；Warning 不影响 `importable()`，
        // 真正的写入拦截由 `commit_xmbc_config_import` 事务内的 `ensure_external_launch_authorized` 负责。
        let mut non_error: Vec<Diagnostic> = cand
            .diagnostics
            .iter()
            .filter(|d| !d.is_error())
            .cloned()
            .collect();
        diagnostics.append(&mut non_error);
        if cand.has_errors() {
            diagnostics.extend(cand.error_diagnostics().into_iter().cloned());
        } else {
            program = Some(cand.program.clone());
        }
    } else {
        diagnostics.push(Diagnostic::error(
            codes::XMBC_CONFIG_XML_INVALID,
            format!("按钮 {} 的 keys 未产生可导入宏候选", button.tag),
        ));
    }

    XmbcPlanBinding {
        key,
        button: button.tag.clone(),
        action_code,
        desc,
        keys_source: keys.to_string(),
        trigger,
        playback_mode: PlaybackMode::OnPress,
        block_original,
        macro_name,
        disabled_in_xmbc,
        program,
        diagnostics,
    }
}

/// 解析 XMBC 2.20.5 完整配置文件文本并生成导入规划（纯函数，不读盘、不修改任何状态）。
pub fn parse_xmbc_config_xml(
    xml_text: &str,
    options: &ParseOptions,
) -> Result<XmbcConfigImportPlan, Diagnostic> {
    let raw = parse_raw_xml(xml_text)?;
    Ok(build_plan(raw, options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_button_tag_accepts_base_and_layer_suffixes() {
        assert_eq!(parse_button_tag("XLeft"), Some(("XLeft", 0)));
        assert_eq!(parse_button_tag("WheelDown"), Some(("WheelDown", 0)));
        assert_eq!(parse_button_tag("XLeft_Layer1"), Some(("XLeft", 1)));
        assert_eq!(parse_button_tag("Left_Layer9"), Some(("Left", 9)));
        assert_eq!(parse_button_tag("Left_Layer10"), None);
        assert_eq!(parse_button_tag("Layer1"), None);
        assert_eq!(parse_button_tag("Unknown"), None);
    }

    #[test]
    fn rejects_dtd_and_external_entity_and_malformed_xml() {
        let dtd = r#"<?xml version="1.0"?><!DOCTYPE root [<!ENTITY xxe SYSTEM "file:///c:/windows/win.ini">]><root><version major="2" minor="20" revision="5" build="0"/></root>"#;
        let err = parse_raw_xml(dtd).err().expect("dtd must fail");
        assert_eq!(err.code, codes::XMBC_CONFIG_XML_INVALID);
        assert!(err.message.contains("DTD"));

        let malformed = "<root><version major=\"2\"";
        let err = parse_raw_xml(malformed).err().expect("malformed must fail");
        assert_eq!(err.code, codes::XMBC_CONFIG_XML_INVALID);

        let empty = "   ";
        assert_eq!(
            parse_raw_xml(empty).err().unwrap().code,
            codes::XMBC_CONFIG_XML_INVALID
        );
        let wrong_root = "<config><version major=\"2\"/></config>";
        assert_eq!(
            parse_raw_xml(wrong_root).err().unwrap().code,
            codes::XMBC_CONFIG_XML_INVALID
        );
        let no_version = "<root></root>";
        assert_eq!(
            parse_raw_xml(no_version).err().unwrap().code,
            codes::XMBC_CONFIG_VERSION_UNSUPPORTED
        );
        let v3 = "<root><version major=\"3\" minor=\"0\" revision=\"0\" build=\"0\"/></root>";
        assert_eq!(
            parse_raw_xml(v3).err().unwrap().code,
            codes::XMBC_CONFIG_VERSION_UNSUPPORTED
        );
    }

    #[test]
    fn rejects_oversized_and_too_deep_xml() {
        let big = "a".repeat(MAX_XMBC_CONFIG_BYTES + 1);
        assert_eq!(
            parse_raw_xml(&big).err().unwrap().code,
            codes::XMBC_CONFIG_TOO_LARGE
        );
        let deep = format!(
            "<root><version major=\"2\" minor=\"20\" revision=\"5\" build=\"0\"/>{}{}</root>",
            "<a>".repeat(80),
            "</a>".repeat(80)
        );
        assert_eq!(
            parse_raw_xml(&deep).err().unwrap().code,
            codes::XMBC_CONFIG_LIMIT_EXCEEDED
        );
    }

    #[test]
    fn minimal_xml_builds_default_profile_and_application_rule() {
        let xml = r#"<root>
          <version major="2" minor="20" revision="5" build="0" />
          <Layers Number="2" />
          <Default>
            <Layer name="" />
            <XLeft action="28" keys="{LMB}" keyaction="2" keyrepeat="0" active="true" blockmouse="true" desc="左点">
              <mts Lock="0" keys="" action="0" />
              <mts Lock="0" keys="{LMB}" action="1" />
            </XLeft>
            <Layer1 />
          </Default>
          <Applications>
            <Application Name="game.exe||game2.exe" Description="测试游戏" Enabled="true" MatchType="1" EnableScript="false">
              <LayerNames layer1="" />
              <XRight action="28" keys="{RMB}" active="false" blockmouse="false" desc="右点">
                <mts Lock="0" keys="" action="0" />
              </XRight>
              <XRight_Layer1 action="28" keys="{LMB}" active="true" blockmouse="true" desc="层一点击">
                <mts Lock="0" keys="" action="0" />
              </XRight_Layer1>
              <TiltLeft action="40" keys="" active="true">
                <mts Lock="0" keys="" action="0" />
              </TiltLeft>
              <WheelUp action="74" keys="" active="true">
                <mts Lock="0" keys="" action="0" />
              </WheelUp>
              <Left_Layer1 action="74" keys="" active="true">
                <mts Lock="0" keys="" action="0" />
              </Left_Layer1>
            </Application>
          </Applications>
        </root>"#;
        let plan = parse_xmbc_config_xml(xml, &ParseOptions::default()).expect("plan");
        assert_eq!(plan.xmbc_version, "2.20.5");
        let names: Vec<&str> = plan.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "默认方案（XMBC）",
                "测试游戏（XMBC）",
                "测试游戏 · 第 2 层（XMBC）"
            ]
        );
        let def = &plan.profiles[0];
        assert_eq!(def.bindings.len(), 1);
        assert_eq!(def.bindings[0].macro_name, "左点");
        assert_eq!(def.bindings[0].trigger, Some(PhysicalMouseButton::X1));
        assert!(def.bindings[0].block_original);
        assert!(def.bindings[0].importable());
        let app = &plan.profiles[1];
        assert_eq!(app.process_rule, vec!["game.exe", "game2.exe"]);
        assert_eq!(app.bindings[0].macro_name, "右点");
        assert_eq!(app.bindings[0].trigger, Some(PhysicalMouseButton::X2));
        assert!(app.bindings[0].disabled_in_xmbc);
        assert!(!app.bindings[0].block_original);
        assert!(app.bindings[0]
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_BUTTON_DISABLED"));
        let layer1 = &plan.profiles[2];
        assert_eq!(layer1.source_layer, 1);
        assert_eq!(layer1.bindings[0].macro_name, "层一点击");
        assert!(plan
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_SETTING_UNMAPPED" && d.message.contains("MatchType")));
        assert!(plan
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_SETTING_UNMAPPED" && d.message.contains("EnableScript")));
        assert!(plan
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_LAYER_SETTINGS_UNMAPPED"));
        // 不支持条目：tilt/wheel 2 个；native action 1 个；非空 mts 1 个（空 mts 占位被过滤不计入）
        assert_eq!(
            plan.unsupported
                .iter()
                .filter(|u| u.category == "tiltWheel")
                .count(),
            2
        );
        assert_eq!(
            plan.unsupported
                .iter()
                .filter(|u| u.category == "nativeAction")
                .count(),
            1
        );
        assert_eq!(
            plan.unsupported
                .iter()
                .filter(|u| u.category == "mts")
                .count(),
            1
        );
        // 6 个空 `<mts keys="" action="0"/>` 占位被过滤，并给出汇总诊断而非噪音条目
        assert!(plan
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_EMPTY_MTS_IGNORED" && d.message.contains('6')));
        // 应用属性白名单之外的全部属性都进入报告（包括此前未列入的其它属性）
        let app_unmapped = plan
            .diagnostics
            .iter()
            .find(|d| d.code == "XMBC_SETTING_UNMAPPED")
            .expect("unmapped app attrs report");
        assert!(app_unmapped.message.contains("MatchType=1"));
        assert!(app_unmapped.message.contains("EnableScript=false"));
    }

    #[test]
    fn disabled_application_is_skipped_with_info() {
        let xml = r#"<root><version major="2" minor="20" revision="5" build="0"/><Layers Number="1"/><Default/><Applications><Application Name="a.exe" Description="A" Enabled="false"><XLeft action="28" keys="{LMB}" active="true" blockmouse="true"/></Application></Applications></root>"#;
        let plan = parse_xmbc_config_xml(xml, &ParseOptions::default()).expect("plan");
        assert_eq!(plan.profiles.len(), 1); // 仅 Default
        assert!(plan
            .diagnostics
            .iter()
            .any(|d| d.code == "XMBC_APP_DISABLED" && d.message.contains("a.exe")));
    }

    #[test]
    fn invalid_keys_marks_binding_blocked_without_failing_plan() {
        let xml = r#"<root><version major="2" minor="20" revision="5" build="0"/><Layers Number="1"/><Default/><Applications><Application Name="a.exe" Description="A" Enabled="true"><XLeft action="28" keys="{FOO}" active="true" blockmouse="true" desc="坏"/><XRight action="28" keys="{LMB}" active="true" blockmouse="true" desc="好"/></Application></Applications></root>"#;
        let plan = parse_xmbc_config_xml(xml, &ParseOptions::default()).expect("plan");
        let app = plan
            .profiles
            .iter()
            .find(|p| p.source_application.is_some())
            .unwrap();
        assert_eq!(app.bindings.len(), 2);
        assert!(!app.bindings[0].importable());
        assert!(app.bindings[0].program.is_none());
        assert!(app.bindings[0].diagnostics.iter().any(|d| d.is_error()));
        assert!(app.bindings[1].importable());
    }

    #[test]
    fn duplicate_macro_names_get_suffixes() {
        let xml = r#"<root><version major="2" minor="20" revision="5" build="0"/><Layers Number="1"/><Default/><Applications><Application Name="a.exe" Description="A" Enabled="true"><XLeft action="28" keys="{LMB}" active="true" blockmouse="true" desc="同名"/><XRight action="28" keys="{RMB}" active="true" blockmouse="true" desc="同名"/></Application></Applications></root>"#;
        let plan = parse_xmbc_config_xml(xml, &ParseOptions::default()).expect("plan");
        let app = plan
            .profiles
            .iter()
            .find(|p| p.source_application.is_some())
            .unwrap();
        assert_eq!(app.bindings[0].macro_name, "同名");
        assert_eq!(app.bindings[1].macro_name, "同名 (2)");
    }
}
