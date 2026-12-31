//! IR v1 类型定义、JSON 反序列化严格校验与树路径工具（PRD 7.1–7.3）。

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;
use crate::validator::ProgramValidator;
use crate::IR_VERSION;

pub const KNOWN_IR_NODE_TYPES: [&str; 17] = [
    "sequence",
    "launch_app",
    "key_down",
    "key_up",
    "key_tap",
    "type_text",
    "mouse_down",
    "mouse_up",
    "mouse_click",
    "mouse_move_relative",
    "mouse_move_absolute",
    "mouse_wheel_vertical",
    "mouse_wheel_horizontal",
    "delay_ms",
    "random_delay_ms",
    "repeat_times",
    "release_modifiers",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IrProgram {
    pub ir_version: u32,
    pub root: IrNode,
}

impl IrProgram {
    pub fn new(root: IrNode) -> Self {
        Self {
            ir_version: IR_VERSION,
            root,
        }
    }

    pub fn sequence(steps: Vec<IrNode>) -> Self {
        Self::new(IrNode::Sequence { steps })
    }

    /// 严格解析外部 JSON IR：未知 `type` 返回 `IR_UNKNOWN_NODE_TYPE`，绝不跳过未知节点。
    pub fn from_json_value(value: serde_json::Value) -> Result<Self, Diagnostic> {
        if let Some(obj) = value.as_object() {
            if let Some(ver) = obj.get("irVersion") {
                let valid = ver.as_u64() == Some(u64::from(IR_VERSION));
                if !valid {
                    return Err(Diagnostic::error(
                        codes::IR_VALIDATION_FAILED,
                        format!("不支持的 irVersion：{ver}（当前仅支持 {IR_VERSION}）"),
                    ));
                }
            }
        }
        check_known_node_types(&value, "", 0)?;
        serde_json::from_value::<Self>(value).map_err(|e| {
            Diagnostic::error(
                codes::IR_VALIDATION_FAILED,
                format!("IR JSON 结构不合法：{e}"),
            )
        })
    }

    pub fn from_json_str(text: &str) -> Result<Self, Diagnostic> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| {
            Diagnostic::error(
                codes::IR_VALIDATION_FAILED,
                format!("IR JSON 语法错误：{e}"),
            )
        })?;
        Self::from_json_value(value)
    }

    /// 按点分隔子索引路径定位节点：根节点路径为 `""`，根序列第 0 个子节点路径为 `"0"`。
    pub fn node_at_path(&self, path: &str) -> Option<&IrNode> {
        if path.is_empty() {
            return Some(&self.root);
        }
        let mut cur = &self.root;
        for seg in path.split('.') {
            let idx: usize = seg.parse().ok()?;
            cur = match cur {
                IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => steps.get(idx)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    pub fn node_at_path_mut(&mut self, path: &str) -> Option<&mut IrNode> {
        if path.is_empty() {
            return Some(&mut self.root);
        }
        let mut cur = &mut self.root;
        for seg in path.split('.') {
            let idx: usize = seg.parse().ok()?;
            cur = match cur {
                IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                    steps.get_mut(idx)?
                }
                _ => return None,
            };
        }
        Some(cur)
    }

    pub fn replace_at_path(&mut self, path: &str, replacement: IrNode) -> bool {
        if let Some(slot) = self.node_at_path_mut(path) {
            *slot = replacement;
            true
        } else {
            false
        }
    }

    /// 在 `path` 所在容器的同级之后插入新节点；若 `path` 为根 `""`，将根包装为 sequence。
    pub fn insert_after_at_path(&mut self, path: &str, new_node: IrNode) -> bool {
        if path.is_empty() {
            let old_root =
                std::mem::replace(&mut self.root, IrNode::Sequence { steps: Vec::new() });
            self.root = IrNode::Sequence {
                steps: vec![old_root, new_node],
            };
            return true;
        }
        let (parent_path, idx_str) = match path.rsplit_once('.') {
            Some((p, s)) => (p, s),
            None => ("", path),
        };
        let Ok(idx) = idx_str.parse::<usize>() else {
            return false;
        };
        match self.node_at_path_mut(parent_path) {
            Some(IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. })
                if idx < steps.len() =>
            {
                steps.insert(idx + 1, new_node);
                true
            }
            _ => false,
        }
    }

    /// 收集树中全部 `launch_app` 节点路径（按深度优先顺序，保留重复；供授权校验与导出器准备）。
    pub fn launch_app_paths(&self) -> Vec<&str> {
        let mut out = Vec::new();
        let mut stack: Vec<&IrNode> = vec![&self.root];
        while let Some(node) = stack.pop() {
            match node {
                IrNode::LaunchApp { path, .. } => out.push(path.as_str()),
                IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                    for s in steps.iter().rev() {
                        stack.push(s);
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// 收集树中全部 `launch_app` 节点的 `(nodePath, path, style)`（供播放前授权校验诊断定位）。
    pub fn launch_app_nodes(&self) -> Vec<(String, &str, LaunchStyle)> {
        let mut out = Vec::new();
        let mut stack: Vec<(String, &IrNode)> = vec![(String::new(), &self.root)];
        while let Some((path, node)) = stack.pop() {
            match node {
                IrNode::LaunchApp { path: p, style } => out.push((path, p.as_str(), *style)),
                IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                    for (idx, child) in steps.iter().enumerate().rev() {
                        let child_path = if path.is_empty() {
                            idx.to_string()
                        } else {
                            format!("{path}.{idx}")
                        };
                        stack.push((child_path, child));
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn remove_at_path(&mut self, path: &str) -> Option<IrNode> {
        if path.is_empty() {
            let old = std::mem::replace(&mut self.root, IrNode::Sequence { steps: Vec::new() });
            return Some(old);
        }
        let (parent_path, idx_str) = match path.rsplit_once('.') {
            Some((p, s)) => (p, s),
            None => ("", path),
        };
        let idx: usize = idx_str.parse().ok()?;
        match self.node_at_path_mut(parent_path) {
            Some(IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. }) => {
                if idx < steps.len() {
                    Some(steps.remove(idx))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// 上移（delta = -1）或下移（delta = +1）同级节点；越界返回 false。
    pub fn move_at_path(&mut self, path: &str, delta: i32) -> bool {
        if path.is_empty() || (delta != -1 && delta != 1) {
            return false;
        }
        let (parent_path, idx_str) = match path.rsplit_once('.') {
            Some((p, s)) => (p, s),
            None => ("", path),
        };
        let Ok(idx) = idx_str.parse::<usize>() else {
            return false;
        };
        let target = if delta < 0 {
            idx.checked_sub(1)
        } else {
            Some(idx + 1)
        };
        let Some(target_idx) = target else {
            return false;
        };
        match self.node_at_path_mut(parent_path) {
            Some(IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. })
                if idx < steps.len() && target_idx < steps.len() =>
            {
                steps.swap(idx, target_idx);
                true
            }
            _ => false,
        }
    }
}

fn check_known_node_types(
    value: &serde_json::Value,
    path: &str,
    depth: usize,
) -> Result<(), Diagnostic> {
    if depth > 256 {
        return Err(Diagnostic::error(
            codes::IR_NODE_LIMIT_EXCEEDED,
            "IR JSON 嵌套深度异常（超过 256）",
        )
        .with_node_path(path));
    }
    let Some(obj) = value.as_object() else {
        return Ok(());
    };
    if let Some(root_obj) = obj.get("root").filter(|v| v.is_object()) {
        check_known_node_types(root_obj, path, depth + 1)?;
    }
    if let Some(type_val) = obj.get("type") {
        match type_val.as_str() {
            Some(tag) if KNOWN_IR_NODE_TYPES.contains(&tag) => {}
            Some(tag) => {
                return Err(Diagnostic::error(
                    codes::IR_UNKNOWN_NODE_TYPE,
                    format!("未知的 IR 节点类型 `{tag}`（v1 执行器拒绝跳过未知节点）"),
                )
                .with_node_path(path));
            }
            None => {
                return Err(Diagnostic::error(
                    codes::IR_VALIDATION_FAILED,
                    "IR 节点的 `type` 字段必须是字符串",
                )
                .with_node_path(path));
            }
        }
        if let Some(steps) = obj.get("steps").and_then(|s| s.as_array()) {
            for (idx, child) in steps.iter().enumerate() {
                let child_path = if path.is_empty() {
                    idx.to_string()
                } else {
                    format!("{path}.{idx}")
                };
                check_known_node_types(child, &child_path, depth + 1)?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum IrNode {
    Sequence {
        steps: Vec<IrNode>,
    },
    KeyDown {
        key: KeyRef,
    },
    KeyUp {
        key: KeyRef,
    },
    KeyTap {
        key: KeyRef,
        #[serde(default, rename = "holdMs", skip_serializing_if = "Option::is_none")]
        hold_ms: Option<u32>,
    },
    TypeText {
        text: String,
    },
    MouseDown {
        button: MacroMouseButton,
    },
    MouseUp {
        button: MacroMouseButton,
    },
    MouseClick {
        button: MacroMouseButton,
        #[serde(default, rename = "holdMs", skip_serializing_if = "Option::is_none")]
        hold_ms: Option<u32>,
    },
    MouseMoveRelative {
        dx: i32,
        dy: i32,
    },
    MouseMoveAbsolute {
        x: f64,
        y: f64,
        space: CoordSpace,
    },
    MouseWheelVertical {
        clicks: i32,
    },
    MouseWheelHorizontal {
        clicks: i32,
    },
    DelayMs {
        ms: u32,
    },
    RandomDelayMs {
        #[serde(rename = "minMs")]
        min_ms: u32,
        #[serde(rename = "maxMs")]
        max_ms: u32,
    },
    RepeatTimes {
        count: u32,
        steps: Vec<IrNode>,
    },
    /// V1.2：请求宿主启动外部程序（默认关闭 + 显式授权 + 运行时 fail-closed 复核）。
    /// **增量兼容**：旧程序无需迁移；旧版本加载含 `launch_app` 的配置会因未知节点类型
    /// `IR_UNKNOWN_NODE_TYPE` 明确报错（见 ADR 0010），绝不静默跳过。
    LaunchApp {
        path: String,
        style: LaunchStyle,
    },
    ReleaseModifiers,
}

impl IrNode {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Sequence { .. } => "sequence",
            Self::KeyDown { .. } => "key_down",
            Self::KeyUp { .. } => "key_up",
            Self::KeyTap { .. } => "key_tap",
            Self::TypeText { .. } => "type_text",
            Self::MouseDown { .. } => "mouse_down",
            Self::MouseUp { .. } => "mouse_up",
            Self::MouseClick { .. } => "mouse_click",
            Self::MouseMoveRelative { .. } => "mouse_move_relative",
            Self::MouseMoveAbsolute { .. } => "mouse_move_absolute",
            Self::MouseWheelVertical { .. } => "mouse_wheel_vertical",
            Self::MouseWheelHorizontal { .. } => "mouse_wheel_horizontal",
            Self::DelayMs { .. } => "delay_ms",
            Self::RandomDelayMs { .. } => "random_delay_ms",
            Self::RepeatTimes { .. } => "repeat_times",
            Self::LaunchApp { .. } => "launch_app",
            Self::ReleaseModifiers => "release_modifiers",
        }
    }

    pub fn steps(&self) -> Option<&[IrNode]> {
        match self {
            Self::Sequence { steps } | Self::RepeatTimes { steps, .. } => Some(steps),
            _ => None,
        }
    }
}

/// 外部程序启动窗口样式（对应 XMBC `{RUN}`/`{RUNHID}`/`{RUNMAX}`/`{RUNMIN}`/`{RUNINA}`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
pub enum LaunchStyle {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "hidden")]
    Hidden,
    #[serde(rename = "maximized")]
    Maximized,
    #[serde(rename = "minimized")]
    Minimized,
    #[serde(rename = "noActivate")]
    NoActivate,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum KeyRef {
    Named { name: String },
    VirtualKey { code: u16 },
    ScanCode { code: u16, extended: bool },
}

impl KeyRef {
    /// 通过统一键名表规范化（大小写与常见别名归一，如 `lctrl` -> `LCTRL`、`ctrl` -> `LCTRL`）。
    pub fn named(name: &str) -> Self {
        let canonical = crate::keys::canonical_named_key_name(name)
            .map(str::to_owned)
            .unwrap_or_else(|| name.trim().to_ascii_uppercase());
        Self::Named { name: canonical }
    }

    pub fn virtual_key(code: u16) -> Self {
        Self::VirtualKey { code }
    }

    pub fn scan_code(code: u16, extended: bool) -> Self {
        Self::ScanCode { code, extended }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum MacroMouseButton {
    #[serde(rename = "Left")]
    Left,
    #[serde(rename = "Middle")]
    Middle,
    #[serde(rename = "Right")]
    Right,
    #[serde(rename = "X1")]
    X1,
    #[serde(rename = "X2")]
    X2,
}

impl MacroMouseButton {
    pub const ALL: [Self; 5] = [Self::Left, Self::Middle, Self::Right, Self::X1, Self::X2];

    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Middle => 1,
            Self::Right => 2,
            Self::X1 => 3,
            Self::X2 => 4,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Middle => "Middle",
            Self::Right => "Right",
            Self::X1 => "X1",
            Self::X2 => "X2",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Left => "鼠标左键",
            Self::Middle => "鼠标中键",
            Self::Right => "鼠标右键",
            Self::X1 => "鼠标 X1（后退）",
            Self::X2 => "鼠标 X2（前进）",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum CoordSpace {
    #[serde(rename = "gHubNormalized65535")]
    GHubNormalized65535,
    #[serde(rename = "virtualDesktopPixels")]
    VirtualDesktopPixels,
}

/// 通过 `ProgramValidator` 校验后的不可变编译产物；任务启动时持有 `Arc` 快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompiledProgram {
    pub program: IrProgram,
    pub node_count: u32,
    pub expanded_leaf_count: u64,
}

impl CompiledProgram {
    pub fn compile(program: IrProgram) -> Result<Arc<Self>, Vec<Diagnostic>> {
        let stats = ProgramValidator::validate_with_stats(&program)?;
        Ok(Arc::new(Self {
            program,
            node_count: stats.node_count,
            expanded_leaf_count: stats.expanded_leaf_count,
        }))
    }

    pub fn compile_value(value: serde_json::Value) -> Result<Arc<Self>, Vec<Diagnostic>> {
        let program = IrProgram::from_json_value(value).map_err(|d| vec![d])?;
        Self::compile(program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prd_ir_json_examples_match_exactly() {
        let k1: KeyRef = serde_json::from_str(r#"{"kind":"named","name":"LCTRL"}"#).unwrap();
        assert_eq!(
            k1,
            KeyRef::Named {
                name: "LCTRL".into()
            }
        );
        let k2: KeyRef = serde_json::from_str(r#"{"kind":"virtualKey","code":65}"#).unwrap();
        assert_eq!(k2, KeyRef::VirtualKey { code: 65 });
        let k3: KeyRef =
            serde_json::from_str(r#"{"kind":"scanCode","code":30,"extended":false}"#).unwrap();
        assert_eq!(
            k3,
            KeyRef::ScanCode {
                code: 30,
                extended: false
            }
        );

        let prog = IrProgram::new(IrNode::Sequence {
            steps: vec![
                IrNode::KeyDown {
                    key: KeyRef::named("lctrl"),
                },
                IrNode::KeyTap {
                    key: KeyRef::named("c"),
                    hold_ms: Some(10),
                },
                IrNode::KeyUp {
                    key: KeyRef::named("LCTRL"),
                },
                IrNode::RandomDelayMs {
                    min_ms: 10,
                    max_ms: 50,
                },
                IrNode::MouseMoveAbsolute {
                    x: 100.0,
                    y: 200.0,
                    space: CoordSpace::GHubNormalized65535,
                },
                IrNode::ReleaseModifiers,
            ],
        });
        let v = serde_json::to_value(&prog).unwrap();
        assert_eq!(v["irVersion"], 1);
        assert_eq!(v["root"]["type"], "sequence");
        assert_eq!(v["root"]["steps"][1]["type"], "key_tap");
        assert_eq!(v["root"]["steps"][1]["holdMs"], 10);
        assert_eq!(v["root"]["steps"][3]["minMs"], 10);
        assert_eq!(v["root"]["steps"][4]["space"], "gHubNormalized65535");
        assert_eq!(
            v["root"]["steps"][5],
            serde_json::json!({"type":"release_modifiers"})
        );

        // 不带 holdMs 时不序列化该字段
        let tap_no_hold = serde_json::to_value(IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: None,
        })
        .unwrap();
        assert!(tap_no_hold.get("holdMs").is_none());
    }

    #[test]
    fn unknown_node_type_is_rejected_with_dedicated_code() {
        let raw = serde_json::json!({
            "irVersion": 1,
            "root": {
                "type": "sequence",
                "steps": [
                    { "type": "delay_ms", "ms": 10 },
                    { "type": "run_shell", "cmd": "calc.exe" }
                ]
            }
        });
        let err = IrProgram::from_json_value(raw).unwrap_err();
        assert_eq!(err.code, codes::IR_UNKNOWN_NODE_TYPE);
        assert_eq!(err.node_path.as_deref(), Some("1"));

        let no_type = serde_json::json!({
            "irVersion": 1,
            "root": { "steps": [] }
        });
        assert!(IrProgram::from_json_value(no_type).is_err());
    }

    #[test]
    fn launch_app_ir_json_fields_are_exact() {
        let node = IrNode::LaunchApp {
            path: r"C:\Tools\App.exe".to_string(),
            style: LaunchStyle::Hidden,
        };
        let v = serde_json::to_value(&node).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "type": "launch_app",
                "path": "C:\\Tools\\App.exe",
                "style": "hidden"
            })
        );
        // 所有样式序列化名固定（camelCase）
        for (style, expected) in [
            (LaunchStyle::Normal, "normal"),
            (LaunchStyle::Hidden, "hidden"),
            (LaunchStyle::Maximized, "maximized"),
            (LaunchStyle::Minimized, "minimized"),
            (LaunchStyle::NoActivate, "noActivate"),
        ] {
            assert_eq!(
                serde_json::to_value(style).unwrap(),
                serde_json::json!(expected)
            );
            let parsed: LaunchStyle = serde_json::from_value(serde_json::json!(expected)).unwrap();
            assert_eq!(parsed, style);
        }
        // 反序列化严格拒绝未知字段/非法样式
        let ok: IrNode = serde_json::from_str(
            r#"{"type":"launch_app","path":"C:\\App.exe","style":"noActivate"}"#,
        )
        .unwrap();
        assert!(matches!(ok, IrNode::LaunchApp { .. }));
        assert!(serde_json::from_str::<IrNode>(
            r#"{"type":"launch_app","path":"C:\\App.exe","style":"noActivate","extra":1}"#
        )
        .is_err());
        assert!(serde_json::from_str::<IrNode>(
            r#"{"type":"launch_app","path":"C:\\App.exe","style":"bogus"}"#
        )
        .is_err());
        // 从 JSON 严格解析并收集路径
        let program = IrProgram::from_json_value(serde_json::json!({
            "irVersion": 1,
            "root": {
                "type": "sequence",
                "steps": [
                    { "type": "delay_ms", "ms": 10 },
                    {
                        "type": "repeat_times",
                        "count": 2,
                        "steps": [
                            { "type": "launch_app", "path": "C:\\Tools\\A.exe", "style": "normal" },
                            { "type": "launch_app", "path": "D:\\Tools\\B.exe", "style": "maximized" }
                        ]
                    }
                ]
            }
        }))
        .unwrap();
        assert_eq!(
            program.launch_app_paths(),
            vec![r"C:\Tools\A.exe", r"D:\Tools\B.exe"]
        );
        let nodes = program.launch_app_nodes();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].0, "1.0");
        assert_eq!(nodes[0].1, r"C:\Tools\A.exe");
        assert_eq!(nodes[0].2, LaunchStyle::Normal);
        assert_eq!(nodes[1].0, "1.1");
        assert_eq!(nodes[1].2, LaunchStyle::Maximized);
    }

    #[test]
    fn tree_path_operations_work() {
        let mut p = IrProgram::sequence(vec![
            IrNode::DelayMs { ms: 10 },
            IrNode::RepeatTimes {
                count: 3,
                steps: vec![IrNode::MouseClick {
                    button: MacroMouseButton::Left,
                    hold_ms: None,
                }],
            },
        ]);
        assert_eq!(
            p.node_at_path("1.0").map(IrNode::kind_str),
            Some("mouse_click")
        );
        assert_eq!(p.node_at_path("").map(IrNode::kind_str), Some("sequence"));
        assert!(p.insert_after_at_path("1.0", IrNode::DelayMs { ms: 5 }));
        assert_eq!(
            p.node_at_path("1.1").map(IrNode::kind_str),
            Some("delay_ms")
        );
        assert!(p.move_at_path("1.1", -1));
        assert_eq!(
            p.node_at_path("1.0").map(IrNode::kind_str),
            Some("delay_ms")
        );
        assert!(p.remove_at_path("1.0").is_some());
        assert_eq!(
            p.node_at_path("1").map(IrNode::kind_str),
            Some("repeat_times")
        );
        assert!(p.node_at_path("1.5").is_none());
        assert!(p.node_at_path("0.foo").is_none());
    }
}
