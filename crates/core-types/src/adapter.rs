//! 适配器与输入/时钟/后端 Trait 契约（PRD 14.1 / 14.2 / 15.3）。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::{Binding, PlaybackMode, RetriggerPolicy, TriggerSpec};
use crate::diagnostic::{Diagnostic, Severity, SuggestedFixKind};
use crate::input::{display_key, InputAction};
use crate::ir::{CoordSpace, IrNode, IrProgram, KeyRef, MacroMouseButton};
use crate::keys::PhysicalMouseButton;
use crate::validator::estimate_leaf_actions;
use crate::DEFAULT_CLICK_HOLD_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum MacroSourceKind {
    #[serde(rename = "xmbc")]
    Xmbc,
    #[serde(rename = "ghubLua")]
    GhubLua,
    #[serde(rename = "manual")]
    Manual,
    /// 阶段 3 V1.1-4：按键录制器保存的宏。
    #[serde(rename = "recorded")]
    Recorded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceInput {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_source_app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_source_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DetectionResult {
    pub adapter_id: String,
    pub confidence: u8,
    pub evidence: Vec<String>,
}

/// PRD 14.2 自动识别分流规则：最高分 >= 60 且领先次高分 >= 25 时预选，否则返回 `None` 让用户手选。
pub fn choose_auto_adapter_id(detections: &[DetectionResult]) -> Option<String> {
    let mut sorted: Vec<&DetectionResult> = detections.iter().collect();
    sorted.sort_by(|a, b| {
        b.confidence
            .cmp(&a.confidence)
            .then_with(|| a.adapter_id.cmp(&b.adapter_id))
    });
    let top = sorted.first()?;
    if top.confidence < 60 {
        return None;
    }
    let second_score = sorted.get(1).map(|d| d.confidence).unwrap_or(0);
    if top.confidence.saturating_sub(second_score) >= 25 {
        Some(top.adapter_id.clone())
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TriggerEventKind {
    #[serde(rename = "pressed")]
    Pressed,
    #[serde(rename = "released")]
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TriggerHint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_button: Option<PhysicalMouseButton>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<TriggerEventKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_mode: Option<PlaybackMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BindingDefaults {
    pub mode: PlaybackMode,
    pub block_original: bool,
    pub retrigger_policy: RetriggerPolicy,
    pub repeat_interval_ms: u32,
    pub interval_includes_body_delay: bool,
}

impl BindingDefaults {
    /// 按 PRD 10.2 默认值生成：X1/X2/Middle 默认拦截，Left/Right 默认不拦截；带修饰键盘热键默认拦截。
    pub fn for_mode_and_trigger(mode: PlaybackMode, mouse: Option<PhysicalMouseButton>) -> Self {
        let block_original = match mouse {
            Some(
                PhysicalMouseButton::X1 | PhysicalMouseButton::X2 | PhysicalMouseButton::Middle,
            ) => true,
            Some(PhysicalMouseButton::Left | PhysicalMouseButton::Right) | None => false,
        };
        Self {
            mode,
            block_original,
            retrigger_policy: RetriggerPolicy::IgnoreIfRunning,
            repeat_interval_ms: 10,
            interval_includes_body_delay: true,
        }
    }

    pub fn apply_to(&self, binding: &mut Binding) {
        binding.mode = self.mode;
        binding.block_original = self.block_original;
        binding.retrigger_policy = self.retrigger_policy;
        binding.repeat_interval_ms = self.repeat_interval_ms;
        binding.interval_includes_body_delay = self.interval_includes_body_delay;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StepSummary {
    pub path: String,
    pub depth: u32,
    pub label: String,
    pub node_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_line: Option<u32>,
}

/// 全项目共享的人类可读 IR 步骤摘要（XMBC、Lua 与手动编辑步骤统一文案，保证 PRD 15.3 展示一致）。
pub fn summarize_program(program: &IrProgram) -> Vec<StepSummary> {
    let mut out = Vec::new();
    let mut stack: Vec<(&IrNode, String, u32)> = Vec::new();
    match &program.root {
        IrNode::Sequence { steps } => {
            for (i, s) in steps.iter().enumerate().rev() {
                stack.push((s, i.to_string(), 0));
            }
        }
        other => {
            stack.push((other, String::new(), 0));
        }
    }

    while let Some((node, path, depth)) = stack.pop() {
        out.push(StepSummary {
            path: path.clone(),
            depth,
            label: node_label_zh(node),
            node_kind: node.kind_str().to_string(),
            source_line: None,
        });
        if let Some(steps) = node.steps() {
            for (i, s) in steps.iter().enumerate().rev() {
                let child_path = if path.is_empty() {
                    i.to_string()
                } else {
                    format!("{path}.{i}")
                };
                stack.push((s, child_path, depth.saturating_add(1)));
            }
        }
    }
    out
}

pub fn node_label_zh(node: &IrNode) -> String {
    match node {
        IrNode::Sequence { steps } => format!("顺序块（{} 步）", steps.len()),
        IrNode::KeyDown { key } => format!("键盘按下 {}", display_key(key)),
        IrNode::KeyUp { key } => format!("键盘松开 {}", display_key(key)),
        IrNode::KeyTap { key, hold_ms } => {
            let hold = hold_ms.unwrap_or(DEFAULT_CLICK_HOLD_MS);
            format!("键盘点击 {}（保持 {} ms）", display_key(key), hold)
        }
        IrNode::TypeText { text } => {
            format!("输入文本（{} 字符）", text.chars().count())
        }
        IrNode::MouseDown { button } => format!("{}按下", button.label_zh()),
        IrNode::MouseUp { button } => format!("{}松开", button.label_zh()),
        IrNode::MouseClick { button, hold_ms } => {
            let hold = hold_ms.unwrap_or(DEFAULT_CLICK_HOLD_MS);
            format!("{}单击（保持 {} ms）", button.label_zh(), hold)
        }
        IrNode::MouseMoveRelative { dx, dy } => format!("鼠标相对移动 ({dx}, {dy})"),
        IrNode::MouseMoveAbsolute { x, y, space } => match space {
            CoordSpace::GHubNormalized65535 => format!("鼠标移动到 G HUB 归一化坐标 ({x}, {y})"),
            CoordSpace::VirtualDesktopPixels => format!("鼠标移动到虚拟桌面坐标 ({x}, {y})"),
        },
        IrNode::MouseWheelVertical { clicks } => {
            if *clicks > 0 {
                format!("向上滚动滚轮 {clicks} 格")
            } else {
                format!("向下滚动滚轮 {} 格", clicks.unsigned_abs())
            }
        }
        IrNode::MouseWheelHorizontal { clicks } => {
            if *clicks > 0 {
                format!("向右横向滚轮 {clicks} 格")
            } else {
                format!("向左横向滚轮 {} 格", clicks.unsigned_abs())
            }
        }
        IrNode::DelayMs { ms } => format!("等待 {ms} ms"),
        IrNode::RandomDelayMs { min_ms, max_ms } => format!("随机等待 {min_ms}～{max_ms} ms"),
        IrNode::RepeatTimes { count, .. } => format!("有限循环 × {count}"),
        IrNode::LaunchApp { path, style } => {
            let style_label = match style {
                crate::LaunchStyle::Normal => "普通窗口",
                crate::LaunchStyle::Hidden => "隐藏窗口",
                crate::LaunchStyle::Maximized => "最大化",
                crate::LaunchStyle::Minimized => "最小化",
                crate::LaunchStyle::NoActivate => "不激活窗口",
            };
            format!("启动外部程序 {path}（{style_label}，需显式授权）")
        }
        IrNode::ReleaseModifiers => "释放当前持有的修饰键".to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

impl ExportResult {
    pub fn ok_text(text: String) -> Self {
        Self {
            ok: true,
            text: Some(text),
            diagnostics: Vec::new(),
        }
    }

    pub fn failure(diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            ok: false,
            text: None,
            diagnostics,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreviewStatus {
    pub exportable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

/// 候选卡片预览文本最多字符数（防多候选预览撑爆 IPC），完整文本通过 `export_macro_xmbc` 获取。
pub const EXPORT_PREVIEW_MAX_CHARS: usize = 4_096;

impl ExportPreviewStatus {
    pub fn from_export(result: &ExportResult) -> Self {
        match (result.ok, &result.text) {
            (true, Some(text)) => {
                let total_chars = text.chars().count();
                let preview: String = text.chars().take(EXPORT_PREVIEW_MAX_CHARS).collect();
                let message = if total_chars > EXPORT_PREVIEW_MAX_CHARS {
                    Some(format!(
                        "预览已截断至前 {EXPORT_PREVIEW_MAX_CHARS} 字符（完整长度 {total_chars} 字符），完整内容请使用 XMBC 导出"
                    ))
                } else {
                    None
                };
                Self {
                    exportable: true,
                    preview_text: Some(preview),
                    message,
                    diagnostics: result.diagnostics.clone(),
                }
            }
            _ => {
                let message = result
                    .diagnostics
                    .iter()
                    .find(|d| d.severity == Severity::Error)
                    .map(|d| d.message.clone())
                    .or_else(|| {
                        Some(
                            "当前 IR 无法无损导出为纯 XMBC 文本（不影响本软件直接执行）"
                                .to_string(),
                        )
                    });
                Self {
                    exportable: false,
                    preview_text: None,
                    message,
                    diagnostics: result.diagnostics.clone(),
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppliedFix {
    /// 仅对指定 `candidate_key` 生效；为 `None` 或 `"*"` 时对所有匹配候选生效。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_key: Option<String>,
    pub kind: SuggestedFixKind,
}

fn default_click_hold() -> u32 {
    DEFAULT_CLICK_HOLD_MS
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParseOptions {
    /// “去除首尾空白”复选框（PRD 8.1，默认 `false`；默认仅忽略首尾 `\r`/`\n` 换行，普通空格保留）。
    #[serde(default)]
    pub trim_whitespace: bool,
    #[serde(default = "default_click_hold")]
    pub click_hold_ms: u32,
    /// 用户显式勾选“忽略灯效/LCD 指令并继续”（PRD 9.7，默认 `false`）。
    #[serde(default)]
    pub ignore_peripheral_effects: bool,
    /// 罗技动作按钮编号 1..=5 映射覆盖（默认 `None` 使用官方动作表，PRD 9.2）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ghub_action_button_map: Option<Vec<MacroMouseButton>>,
    /// 用户在预览报告上主动点击 SuggestedFix 后重新解析时传入（PRD 15.3 Tab A）。
    #[serde(default)]
    pub applied_fixes: Vec<AppliedFix>,
    /// 长耗时取消请求 ID（PRD 16.1）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            trim_whitespace: false,
            click_hold_ms: DEFAULT_CLICK_HOLD_MS,
            ignore_peripheral_effects: false,
            ghub_action_button_map: None,
            applied_fixes: Vec::new(),
            request_id: None,
        }
    }
}

impl ParseOptions {
    pub fn is_fix_requested(&self, candidate_key: &str, kind: SuggestedFixKind) -> bool {
        self.applied_fixes.iter().any(|f| {
            f.kind == kind
                && match f.candidate_key.as_deref() {
                    None | Some("*") => true,
                    Some(key) => key == candidate_key,
                }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkippedBranch {
    pub candidate_key: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParsedMacroCandidate {
    pub candidate_key: String,
    pub suggested_name: String,
    #[serde(default)]
    pub trigger_hint: Option<TriggerHint>,
    pub default_binding_suggestion: BindingDefaults,
    /// Lua `CancelDefaultEvent()` 解析结果（PRD 5.1 / 9.7）。
    #[serde(default)]
    pub suggest_block_original: bool,
    pub program: IrProgram,
    pub preview_steps: Vec<StepSummary>,
    pub estimated_leaf_actions: u64,
    pub xmbc_preview: ExportPreviewStatus,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(default)]
    pub downgrade_notes: Vec<String>,
    /// 候选执行模式（阶段 0 新增，缺省 `staticIr` 保证旧 JSON 兼容）。
    #[serde(default)]
    pub execution_mode: crate::config::ExecutionMode,
}

impl ParsedMacroCandidate {
    pub fn new(
        candidate_key: impl Into<String>,
        suggested_name: impl Into<String>,
        program: IrProgram,
        xmbc_preview: ExportPreviewStatus,
        default_binding_suggestion: BindingDefaults,
    ) -> Self {
        let preview_steps = summarize_program(&program);
        let estimated_leaf_actions = estimate_leaf_actions(&program);
        Self {
            candidate_key: candidate_key.into(),
            suggested_name: suggested_name.into(),
            trigger_hint: None,
            default_binding_suggestion,
            suggest_block_original: false,
            program,
            preview_steps,
            estimated_leaf_actions,
            xmbc_preview,
            diagnostics: Vec::new(),
            downgrade_notes: Vec::new(),
            execution_mode: crate::config::ExecutionMode::StaticIr,
        }
    }

    pub fn with_trigger_hint(mut self, hint: TriggerHint) -> Self {
        self.trigger_hint = Some(hint);
        self
    }

    pub fn with_suggest_block_original(mut self, suggest: bool) -> Self {
        self.suggest_block_original = suggest;
        self.default_binding_suggestion.block_original = suggest;
        self
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }

    /// 将候选标记为“受阻不可导入”的契约形态（ADR 0003）：
    /// `program` 强制为空 `sequence`、`preview_steps` 为空、`estimated_leaf_actions = 0`、
    /// `xmbc_preview` 标为不可导出。候选已有的 `diagnostics`（含具体 Error 与 `suggestedFix`）保持不变。
    pub fn mark_blocked(&mut self) {
        self.program = IrProgram::sequence(Vec::new());
        self.preview_steps.clear();
        self.estimated_leaf_actions = 0;
        self.xmbc_preview = ExportPreviewStatus {
            exportable: false,
            preview_text: None,
            message: Some("候选存在阻塞错误，不生成可执行预览或 XMBC 导出预览".to_string()),
            diagnostics: Vec::new(),
        };
    }

    pub fn error_diagnostics(&self) -> Vec<&Diagnostic> {
        self.diagnostics.iter().filter(|d| d.is_error()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParseOutcome {
    pub adapter_id: String,
    pub adapter_version: String,
    pub candidates: Vec<ParsedMacroCandidate>,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_primary_mouse_button_events: Option<bool>,
    #[serde(default)]
    pub skipped_branches: Vec<SkippedBranch>,
}

impl ParseOutcome {
    pub fn new(adapter_id: impl Into<String>, adapter_version: impl Into<String>) -> Self {
        Self {
            adapter_id: adapter_id.into(),
            adapter_version: adapter_version.into(),
            candidates: Vec::new(),
            diagnostics: Vec::new(),
            enable_primary_mouse_button_events: None,
            skipped_branches: Vec::new(),
        }
    }

    pub fn has_global_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

/// 编译期内置适配器接口（PRD 14.1）。实现必须纯函数、无副作用、不执行外部代码。
pub trait MacroSourceAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;

    fn version(&self) -> &'static str {
        "1.0.0"
    }

    fn detect(&self, input: &SourceInput) -> DetectionResult;

    /// 解析源文本为候选列表（纯函数、不持久化、不执行外部代码）。
    ///
    /// 取消协议（冻结，ADR 0003）：若 `options.request_id` 为 `Some(id)`，实现方必须在开始解析时、
    /// 每个候选分支之间以及长循环内定期调用 `core_types::is_parse_cancelled(id)`；一旦命中立即返回
    /// `core_types::cancelled_outcome(self.id(), self.version())`（`candidates` 为空、`diagnostics` 含
    /// `Severity::Error` `code = "REQUEST_CANCELLED"`）。取消标记的清理由调用方（`app-service`）负责。
    fn parse(&self, input: &SourceInput, options: &ParseOptions) -> ParseOutcome;
}

/// 便捷构造函数：`trigger_hint` 由物理鼠标与事件生成。
pub fn mouse_trigger_hint(
    button: PhysicalMouseButton,
    event: TriggerEventKind,
    mode: PlaybackMode,
) -> TriggerHint {
    TriggerHint {
        mouse_button: Some(button),
        event: Some(event),
        playback_mode: Some(mode),
    }
}

/// 辅助：从触发提示构造默认绑定草稿。
pub fn binding_from_suggestion(
    id: impl Into<String>,
    suggestion: &BindingDefaults,
    hint: Option<&TriggerHint>,
) -> Binding {
    let trigger = match &hint.and_then(|h| h.mouse_button) {
        Some(b) => TriggerSpec::mouse(*b),
        None => TriggerSpec::KeyboardHotkey {
            ctrl: true,
            alt: true,
            shift: false,
            win: false,
            key: KeyRef::named("F9"),
        },
    };
    let mut binding = Binding::new(id, trigger, suggestion.mode);
    suggestion.apply_to(&mut binding);
    binding
}

/// 把 `InputAction` 转为可读标签的公开转发（供 DryRun/自检使用）。
pub fn action_summary_zh(action: &InputAction) -> String {
    action.label_zh()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrNode, MacroMouseButton};

    #[test]
    fn auto_adapter_rule_pr_d_14_2() {
        let d1 = DetectionResult {
            adapter_id: "a".into(),
            confidence: 80,
            evidence: vec![],
        };
        let d2 = DetectionResult {
            adapter_id: "b".into(),
            confidence: 50,
            evidence: vec![],
        };
        assert_eq!(
            choose_auto_adapter_id(&[d1.clone(), d2.clone()]),
            Some("a".to_string())
        );

        // 差距 < 25 不自动预选
        let d2_close = DetectionResult {
            adapter_id: "b".into(),
            confidence: 60,
            evidence: vec![],
        };
        assert_eq!(choose_auto_adapter_id(&[d1.clone(), d2_close]), None);

        // 最高分 < 60 不自动预选
        let low1 = DetectionResult {
            adapter_id: "a".into(),
            confidence: 55,
            evidence: vec![],
        };
        let low2 = DetectionResult {
            adapter_id: "b".into(),
            confidence: 10,
            evidence: vec![],
        };
        assert_eq!(choose_auto_adapter_id(&[low1, low2]), None);

        // 仅一个 >=60 的识别器
        assert_eq!(choose_auto_adapter_id(&[d1]), Some("a".to_string()));
    }

    #[test]
    fn summarize_labels_and_paths() {
        let p = IrProgram::sequence(vec![
            IrNode::MouseClick {
                button: MacroMouseButton::Left,
                hold_ms: Some(80),
            },
            IrNode::DelayMs { ms: 80 },
            IrNode::RepeatTimes {
                count: 10,
                steps: vec![IrNode::KeyTap {
                    key: KeyRef::named("C"),
                    hold_ms: None,
                }],
            },
        ]);
        let steps = summarize_program(&p);
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[1].label, "等待 80 ms");
        assert_eq!(steps[2].label, "有限循环 × 10");
        assert_eq!(steps[3].path, "2.0");
        assert_eq!(steps[3].depth, 1);
        assert!(p.node_at_path("2.0").is_some());
    }

    #[test]
    fn suggest_block_original_syncs_binding_default() {
        let prog = IrProgram::sequence(vec![]);
        let exp = ExportPreviewStatus::from_export(&ExportResult::ok_text("{LMB}".into()));
        let cand = ParsedMacroCandidate::new(
            "pressed:4",
            "测试",
            prog,
            exp,
            BindingDefaults::for_mode_and_trigger(
                PlaybackMode::OnPress,
                Some(PhysicalMouseButton::X1),
            ),
        )
        .with_suggest_block_original(true);
        assert!(cand.suggest_block_original);
        assert!(cand.default_binding_suggestion.block_original);
    }

    #[test]
    fn mark_blocked_produces_empty_program_and_preview_only_diagnostics() {
        let prog = IrProgram::sequence(vec![IrNode::KeyTap {
            key: KeyRef::named("A"),
            hold_ms: Some(10),
        }]);
        let exp = ExportPreviewStatus::from_export(&ExportResult::ok_text("A".into()));
        let mut cand = ParsedMacroCandidate::new(
            "pressed:4",
            "受阻候选",
            prog,
            exp,
            BindingDefaults::for_mode_and_trigger(
                PlaybackMode::OnPress,
                Some(PhysicalMouseButton::X1),
            ),
        );
        cand.diagnostics.push(
            Diagnostic::error("LUA_DYNAMIC_LOOP_UNSUPPORTED", "动态循环不支持").with_fix(
                crate::diagnostic::SuggestedFix::new(
                    crate::diagnostic::SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
                ),
            ),
        );
        cand.mark_blocked();
        assert!(cand.has_errors());
        assert_eq!(cand.program, IrProgram::sequence(vec![]));
        assert!(cand.preview_steps.is_empty());
        assert_eq!(cand.estimated_leaf_actions, 0);
        assert!(!cand.xmbc_preview.exportable);
        assert!(cand.xmbc_preview.preview_text.is_none());
        assert_eq!(cand.diagnostics.len(), 1);
        assert!(cand.diagnostics[0].suggested_fix.is_some());
    }
}
