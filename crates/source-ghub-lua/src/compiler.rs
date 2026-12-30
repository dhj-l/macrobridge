use std::collections::{HashMap, HashSet, VecDeque};

use core_types::encoding::check_source_text_size;
use core_types::error_codes as codes;
use core_types::keys::{resolve_ghub_key_name, resolve_ghub_scancode};
use core_types::{
    cancelled_outcome, is_parse_cancelled, map_ghub_action_button_with_map,
    map_ghub_event_arg_to_trigger_mouse, mouse_trigger_hint, DetectionResult, Diagnostic,
    ExportPreviewStatus, MacroSourceAdapter, ParseOptions, ParseOutcome, ParsedMacroCandidate,
    PlaybackMode, ProgramValidator, SkippedBranch, SourceInput, SuggestedFix, SuggestedFixKind,
    TriggerEventKind, DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT, LUA_EVENT_PRESSED,
    LUA_EVENT_PROFILE_ACTIVATED, LUA_EVENT_PROFILE_DEACTIVATED, LUA_EVENT_RELEASED,
    LUA_MAX_AST_EVAL_STEPS, LUA_MAX_FOR_ITERATIONS, LUA_MAX_FOR_TOTAL_ITERATIONS,
    LUA_MAX_INLINE_CALLS, LUA_MAX_INLINE_DEPTH, LUA_MAX_LINE_BYTES, MAX_LUA_AST_NODES,
};
use full_moon::ast::{
    BinOp, Block, Call, Expression, FunctionArgs, FunctionBody, FunctionCall, Index, LastStmt,
    Parameter, Prefix, Stmt, Suffix, UnOp, Var,
};
use full_moon::node::Node;

use crate::ast_walk::{
    collect_function_calls, lexical_structure_guard_error, loop_body_references_var, walk_block,
};
use crate::value::{
    apply_neg, apply_non_shortcircuit_binop, apply_not, as_integer, decode_string_token,
    eval_pure_const_expr, ident_name, parse_number_token, simple_const_int, ConstValue,
};
use crate::{parse_lua51_ast, span_from_positions, ADAPTER_ID, ADAPTER_VERSION, DISPLAY_NAME};

pub(crate) const PERIPHERAL_IGNORE_NOTE: &str =
    "已忽略外设灯效/LCD 指令（OutputLCDMessage/SetBacklightColor）";

#[derive(Debug, Default)]
pub struct GhubLuaAdapter;

impl GhubLuaAdapter {
    pub const fn new() -> Self {
        Self
    }
}

impl MacroSourceAdapter for GhubLuaAdapter {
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
        detect_lua_source(&input.text)
    }

    fn parse(&self, input: &SourceInput, options: &ParseOptions) -> ParseOutcome {
        parse_source_impl(&input.text, options, input.file_name.as_deref())
    }
}

/// 已知但 MVP 沙箱运行时白名单之外的 G HUB API（仅用于导入提示，不阻止运行时候选）。
const RUNTIME_UNSUPPORTED_API_HINTS: &[&str] = &[
    "PlayMacro",
    "PressMacro",
    "ReleaseMacro",
    "AbortMacro",
    "SetBacklightColor",
    "OutputLCDMessage",
    "SetMouseDPITable",
    "SetMouseDPITableIndex",
    "MoveMouseRelative",
    "MoveMouseTo",
    "MoveMouseToVirtual",
    "MoveMouseWheel",
    "GetDate",
    "GetMousePosition",
    "GetMKeyState",
    "SetMKeyState",
    "IsModifierPressed",
    "IsKeyLockOn",
    "ClearLog",
];

/// 判断静态编译失败是否应降级为「G HUB Lua 沙箱运行时候选」（ADR 0009）。
///
/// 仅在以下条件同时满足时启用，避免改变旧静态子集对简单片段的拒绝行为：
/// 1. 已通过 Lua 5.1 语法/AST/大小/行宽/词法护栏检查且存在唯一全局 `OnEvent`；
/// 2. 静态全局错误全部来自表构造与顶层循环限制（`LUA_UNSUPPORTED_TABLE` / `LUA_UNSUPPORTED_LOOP_KIND`）；
/// 3. 至少存在一处表构造错误，且源码包含至少一个键鼠动作/延时 API 调用（排除空壳 `local t = {}` 片段）。
fn runtime_fallback_eligible(source: &str, global_errors: &[Diagnostic]) -> bool {
    if global_errors.is_empty() {
        return false;
    }
    let has_table_error = global_errors
        .iter()
        .any(|d| d.code == codes::LUA_UNSUPPORTED_TABLE);
    if !has_table_error {
        return false;
    }
    let only_static_limits = global_errors.iter().all(|d| {
        matches!(
            d.code.as_str(),
            codes::LUA_UNSUPPORTED_TABLE | codes::LUA_UNSUPPORTED_LOOP_KIND
        )
    });
    if !only_static_limits {
        return false;
    }
    [
        "PressMouseButton(",
        "ReleaseMouseButton(",
        "PressAndReleaseMouseButton(",
        "PressKey(",
        "ReleaseKey(",
        "PressAndReleaseKey(",
        "Sleep(",
        "IsMouseButtonPressed(",
    ]
    .iter()
    .any(|needle| source.contains(needle))
}

fn derive_runtime_suggested_name(source: &str, file_name: Option<&str>) -> String {
    if let Some(name) = file_name {
        let trimmed = name.trim();
        let stem = trimmed
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(trimmed)
            .trim();
        if !stem.is_empty() {
            return stem.chars().take(64).collect();
        }
    }
    for line in source.lines().take(5) {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("--") {
            let rest = rest.trim().trim_start_matches('-').trim();
            if !rest.is_empty() {
                let head = rest.split('|').next().unwrap_or(rest).trim();
                let candidate: String = head.chars().take(48).collect();
                if !candidate.is_empty() {
                    return candidate;
                }
            }
        }
        if !t.is_empty() && !t.starts_with("--") {
            break;
        }
    }
    "G HUB Lua 运行时脚本".to_string()
}

fn build_runtime_candidate(source: &str, file_name: Option<&str>) -> ParsedMacroCandidate {
    let suggested_name = derive_runtime_suggested_name(source, file_name);
    let mut cand = ParsedMacroCandidate::new(
        "runtime:main",
        suggested_name,
        core_types::IrProgram::sequence(Vec::new()),
        ExportPreviewStatus {
            exportable: false,
            preview_text: None,
            message: Some(
                "沙箱运行时脚本按事件动态执行，不转换为静态 IR，不支持步骤预览与 XMBC 导出"
                    .to_string(),
            ),
            diagnostics: Vec::new(),
        },
        core_types::BindingDefaults::for_mode_and_trigger(PlaybackMode::OnPress, None),
    );
    cand.execution_mode = core_types::ExecutionMode::LuaRuntime;
    cand.diagnostics.push(Diagnostic::warning(
        "LUA_RUNTIME_MODE",
        "已识别为复杂 G HUB Lua 脚本，将使用沙箱运行时模式（Lua 5.1 隔离执行）运行；不会转换为静态 IR，不支持步骤编辑与 XMBC 导出",
    ));
    let mentions: Vec<&str> = RUNTIME_UNSUPPORTED_API_HINTS
        .iter()
        .copied()
        .filter(|name| source.contains(name))
        .collect();
    if !mentions.is_empty() {
        cand.diagnostics.push(Diagnostic::warning(
            "LUA_RUNTIME_UNSUPPORTED_API_HINT",
            format!(
                "脚本引用了沙箱白名单之外的 G HUB API：{}；运行到这些调用时会明确报错并停止（不会静默忽略）",
                mentions.join("、")
            ),
        ));
    }
    cand
}

fn detect_lua_source(text: &str) -> DetectionResult {
    let mut score: u32 = 0;
    let mut evidence: Vec<String> = Vec::new();

    if text.contains("function OnEvent") {
        score += 85;
        evidence.push("包含 G HUB 事件入口 `function OnEvent`".to_string());
    } else if text.contains("OnEvent") && text.contains("function") {
        score += 35;
        evidence.push("包含函数定义与 `OnEvent` 名称".to_string());
    } else if text.contains("OnEvent") {
        score += 15;
        evidence.push("包含 `OnEvent` 字样".to_string());
    }

    let features: [(&str, u32, &str); 8] = [
        (
            "MOUSE_BUTTON_PRESSED",
            20,
            "包含 G HUB 按下事件常量 `MOUSE_BUTTON_PRESSED`",
        ),
        (
            "MOUSE_BUTTON_RELEASED",
            15,
            "包含 G HUB 松开事件常量 `MOUSE_BUTTON_RELEASED`",
        ),
        (
            "PressMouseButton(",
            18,
            "包含罗技鼠标动作 API `PressMouseButton(`",
        ),
        (
            "PressAndReleaseMouseButton(",
            18,
            "包含罗技鼠标单击 API `PressAndReleaseMouseButton(`",
        ),
        ("PressKey(", 15, "包含罗技键盘动作 API `PressKey(`"),
        (
            "PressAndReleaseKey(",
            15,
            "包含罗技键盘点击 API `PressAndReleaseKey(`",
        ),
        ("Sleep(", 10, "包含 G HUB 延迟 API `Sleep(`"),
        ("IsMouseButtonPressed(", 10, "包含 G HUB 鼠标状态查询 API"),
    ];
    for (needle, weight, label) in features {
        if text.contains(needle) {
            score += weight;
            evidence.push(label.to_string());
        }
    }

    if text.contains("{CTRL}") || text.contains("{LMB}") || text.contains("{WAITMS:") {
        if score == 0 {
            evidence.push("文本呈 XMBC 花括号标签特征，未见 G HUB Lua 特征".to_string());
            score = 5;
        } else {
            score = score.saturating_sub(10);
            evidence.push("同时出现花括号标签片段，已略微降低 Lua 置信度".to_string());
        }
    }

    if evidence.is_empty() {
        evidence.push("未发现明显的罗技 G HUB Lua 特征".to_string());
    }
    DetectionResult {
        adapter_id: ADAPTER_ID.to_string(),
        confidence: score.min(95) as u8,
        evidence,
    }
}

fn is_action_or_delay_api(name: &str) -> bool {
    matches!(
        name,
        "PressMouseButton"
            | "ReleaseMouseButton"
            | "PressAndReleaseMouseButton"
            | "PressKey"
            | "ReleaseKey"
            | "PressAndReleaseKey"
            | "Sleep"
            | "MoveMouseRelative"
            | "MoveMouseTo"
            | "MoveMouseToVirtual"
            | "MoveMouseWheel"
    )
}

fn is_builtin_statement_api(name: &str) -> bool {
    is_action_or_delay_api(name)
        || matches!(
            name,
            "CancelDefaultEvent"
                | "EnablePrimaryMouseButtonEvents"
                | "OutputLogMessage"
                | "ClearLog"
                | "OutputLCDMessage"
                | "SetBacklightColor"
        )
}

fn is_builtin_api_name(name: &str) -> bool {
    is_builtin_statement_api(name)
        || matches!(
            name,
            "math"
                | "math.random"
                | "os"
                | "io"
                | "package"
                | "require"
                | "loadstring"
                | "load"
                | "dofile"
                | "IsMouseButtonPressed"
                | "IsModifierPressed"
                | "IsKeyLockOn"
                | "GetMKeyState"
                | "SetMKeyState"
                | "GetRunningTime"
                | "GetDate"
                | "GetMousePosition"
                | "PlayMacro"
                | "PressMacro"
                | "ReleaseMacro"
                | "AbortMacro"
                | "SetMouseDPITable"
                | "SetMouseDPITableIndex"
        )
}

fn attach_node_span<T: Node>(mut d: Diagnostic, source: &str, node: &T) -> Diagnostic {
    if d.span.is_none() {
        if let Some((s, e)) = node.range() {
            d = d
                .with_span(span_from_positions(source, s, e))
                .with_excerpt_from_span(source);
        }
    }
    d
}

fn cancelled_diag() -> Diagnostic {
    Diagnostic::error(codes::REQUEST_CANCELLED, "解析请求已取消")
}

#[derive(Clone)]
enum ArgRef<'e> {
    Expr(&'e Expression),
    Str(&'e full_moon::tokenizer::TokenReference),
}

fn collect_arg_refs<'e>(args: &'e FunctionArgs) -> Result<Vec<ArgRef<'e>>, Diagnostic> {
    match args {
        FunctionArgs::Parentheses { arguments, .. } => {
            Ok(arguments.iter().map(ArgRef::Expr).collect())
        }
        FunctionArgs::String(tok) => Ok(vec![ArgRef::Str(tok)]),
        FunctionArgs::TableConstructor(_) => Err(Diagnostic::error(
            codes::LUA_UNSUPPORTED_TABLE,
            "不支持以表构造器作为函数实参 `{}`",
        )),
        _ => Err(Diagnostic::error(
            codes::LUA_BAD_API_ARG,
            "不支持的函数实参形式",
        )),
    }
}

fn analyze_call<'e>(fc: &'e FunctionCall) -> Result<(String, Vec<ArgRef<'e>>, bool), Diagnostic> {
    let mut name = match fc.prefix() {
        Prefix::Name(tok) => ident_name(tok),
        Prefix::Expression(_) => {
            return Err(Diagnostic::error(
                codes::LUA_UNSUPPORTED_API,
                "不支持复杂表达式作为函数调用目标",
            ))
        }
        _ => {
            return Err(Diagnostic::error(
                codes::LUA_UNSUPPORTED_API,
                "不支持的函数调用前缀形式",
            ))
        }
    };
    let suffixes: Vec<&Suffix> = fc.suffixes().collect();
    let Some((last, init)) = suffixes.split_last() else {
        return Err(Diagnostic::error(
            codes::LUA_UNSUPPORTED_API,
            "不支持的函数调用形式",
        ));
    };
    for s in init {
        match s {
            Suffix::Index(Index::Dot { name: part, .. }) => {
                name.push('.');
                name.push_str(&ident_name(part));
            }
            Suffix::Index(Index::Brackets { .. }) => {
                return Err(Diagnostic::error(
                    codes::LUA_UNSUPPORTED_TABLE,
                    format!("不支持通过表索引调用函数（目标 `{name}[...]`）"),
                ));
            }
            _ => {
                return Err(Diagnostic::error(
                    codes::LUA_UNSUPPORTED_API,
                    format!("不支持链式返回值调用 `{name}`"),
                ));
            }
        }
    }
    match last {
        Suffix::Call(Call::AnonymousCall(fargs)) => {
            let args = collect_arg_refs(fargs)?;
            Ok((name, args, false))
        }
        Suffix::Call(Call::MethodCall(mc)) => {
            let full = format!("{}:{}", name, ident_name(mc.name()));
            let args = collect_arg_refs(mc.args())?;
            Ok((full, args, true))
        }
        Suffix::Index(_) => Err(Diagnostic::error(
            codes::LUA_UNSUPPORTED_TABLE,
            format!("不支持表索引访问 `{name}`"),
        )),
        _ => Err(Diagnostic::error(
            codes::LUA_UNSUPPORTED_API,
            format!("不支持的调用目标 `{name}`"),
        )),
    }
}

struct HelperFunc<'ast> {
    body: &'ast FunctionBody,
}

struct ProgramModel<'ast> {
    top_constants: HashMap<String, ConstValue>,
    functions: HashMap<String, HelperFunc<'ast>>,
}

struct Env {
    scopes: Vec<HashMap<String, ConstValue>>,
}

impl Env {
    fn new(base: HashMap<String, ConstValue>) -> Self {
        Self { scopes: vec![base] }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn push_existing_scope(&mut self, scope: HashMap<String, ConstValue>) {
        self.scopes.push(scope);
    }

    fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    fn lookup(&self, name: &str) -> Option<ConstValue> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    fn declare_current(&mut self, name: String, value: ConstValue) -> bool {
        if let Some(scope) = self.scopes.last_mut() {
            if scope.contains_key(&name) {
                return false;
            }
            scope.insert(name, value);
            true
        } else {
            self.scopes.push(HashMap::from([(name, value)]));
            true
        }
    }
}

#[derive(Debug)]
enum Flow {
    Continue,
    Return(Option<ConstValue>),
}

struct Evaluator<'m, 'ast> {
    source: &'m str,
    options: &'m ParseOptions,
    model: &'m ProgramModel<'ast>,
    request_id: Option<&'m str>,
    candidate_key: Option<String>,
    event_value: String,
    arg_value: ConstValue,
    steps: u32,
    inline_calls: u32,
    inline_depth: u32,
    for_total_iterations: u64,
    suggest_block_original: bool,
    log_call_count: u32,
    ignored_peripheral_count: u32,
    hold_repeat_fix_applied: bool,
    matched_conditional_branch: bool,
    branch_primary_mouse: Option<bool>,
}

impl<'m, 'ast> Evaluator<'m, 'ast> {
    fn new(
        source: &'m str,
        options: &'m ParseOptions,
        model: &'m ProgramModel<'ast>,
        request_id: Option<&'m str>,
        candidate_key: Option<String>,
        event_value: String,
        arg_value: ConstValue,
    ) -> Self {
        Self {
            source,
            options,
            model,
            request_id,
            candidate_key,
            event_value,
            arg_value,
            steps: 0,
            inline_calls: 0,
            inline_depth: 0,
            for_total_iterations: 0,
            suggest_block_original: false,
            log_call_count: 0,
            ignored_peripheral_count: 0,
            hold_repeat_fix_applied: false,
            matched_conditional_branch: false,
            branch_primary_mouse: None,
        }
    }

    fn on_event_env(&self, param_names: &[String]) -> Env {
        let mut env = Env::new(self.model.top_constants.clone());
        let mut params = HashMap::new();
        for (i, name) in param_names.iter().enumerate() {
            let value = match i {
                0 => ConstValue::String(self.event_value.clone()),
                1 => self.arg_value.clone(),
                _ => ConstValue::Nil,
            };
            params.insert(name.clone(), value);
        }
        env.push_existing_scope(params);
        env
    }

    fn check_cancel(&self) -> Result<(), Diagnostic> {
        if let Some(id) = self.request_id {
            if is_parse_cancelled(id) {
                return Err(cancelled_diag());
            }
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<(), Diagnostic> {
        self.steps = self.steps.saturating_add(1);
        if self.steps % 128 == 0 {
            self.check_cancel()?;
        }
        if self.steps > LUA_MAX_AST_EVAL_STEPS {
            return Err(Diagnostic::error(
                codes::LUA_STATIC_BUDGET_EXCEEDED,
                format!(
                    "单次候选 AST 静态求值步数超过上限 {LUA_MAX_AST_EVAL_STEPS}（疑似失控展开）"
                ),
            ));
        }
        Ok(())
    }

    fn eval_scoped_block(
        &mut self,
        block: &Block,
        env: &mut Env,
        out: &mut Vec<core_types::IrNode>,
        in_condition: bool,
        depth: u32,
    ) -> Result<Flow, Diagnostic> {
        env.push_scope();
        let r = self.eval_block_inner(block, env, out, in_condition, depth);
        env.pop_scope();
        r
    }

    fn eval_block_inner(
        &mut self,
        block: &Block,
        env: &mut Env,
        out: &mut Vec<core_types::IrNode>,
        in_condition: bool,
        depth: u32,
    ) -> Result<Flow, Diagnostic> {
        if depth > 128 {
            return Err(Diagnostic::error(
                codes::LUA_STATIC_BUDGET_EXCEEDED,
                "语句块嵌套深度超过静态求值安全上限 128",
            ));
        }
        self.check_cancel()?;
        for stmt in block.stmts() {
            self.tick()?;
            let flow = self.eval_stmt(stmt, env, out, in_condition, depth)?;
            if let Flow::Return(v) = flow {
                return Ok(Flow::Return(v));
            }
        }
        if let Some(last) = block.last_stmt() {
            self.tick()?;
            match last {
                LastStmt::Return(r) => {
                    let n = r.returns().len();
                    if n > 1 {
                        return Err(Diagnostic::error(
                            codes::LUA_BAD_API_ARG,
                            "不支持多返回值 `return a, b`（仅支持无值 return 或单值 return）",
                        ));
                    }
                    if let Some(first) = r.returns().iter().next() {
                        let v = self.eval_expr(first, env, in_condition, 0)?;
                        return Ok(Flow::Return(Some(v)));
                    }
                    return Ok(Flow::Return(None));
                }
                LastStmt::Break(_) => {
                    return Err(Diagnostic::error(
                        codes::LUA_UNSUPPORTED_LOOP_KIND,
                        "不支持 `break` 跳出语句（会破坏静态展开边界）",
                    ));
                }
                _ => {
                    return Err(Diagnostic::error(
                        codes::LUA_UNSUPPORTED_API,
                        "不支持的块尾语句类型",
                    ));
                }
            }
        }
        Ok(Flow::Continue)
    }

    fn eval_stmt(
        &mut self,
        stmt: &Stmt,
        env: &mut Env,
        out: &mut Vec<core_types::IrNode>,
        in_condition: bool,
        depth: u32,
    ) -> Result<Flow, Diagnostic> {
        let source = self.source;
        let res = self.eval_stmt_inner(stmt, env, out, in_condition, depth);
        res.map_err(|d| attach_node_span(d, source, stmt))
    }

    fn eval_stmt_inner(
        &mut self,
        stmt: &Stmt,
        env: &mut Env,
        out: &mut Vec<core_types::IrNode>,
        in_condition: bool,
        depth: u32,
    ) -> Result<Flow, Diagnostic> {
        match stmt {
            Stmt::FunctionCall(fc) => {
                self.eval_statement_call(fc, env, out)?;
                Ok(Flow::Continue)
            }
            Stmt::LocalAssignment(la) => {
                let names: Vec<String> = la.names().iter().map(ident_name).collect();
                let exprs: Vec<&Expression> = la.expressions().iter().collect();
                if exprs.len() > names.len() {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "local 初始化的右值表达式数量多于变量名（不支持丢弃多返回值）",
                    ));
                }
                let mut vals = Vec::with_capacity(exprs.len());
                for e in &exprs {
                    vals.push(self.eval_expr(e, env, in_condition, 0)?);
                }
                for (idx, name) in names.into_iter().enumerate() {
                    if is_builtin_api_name(&name) || self.model.functions.contains_key(&name) {
                        return Err(Diagnostic::error(
                            codes::LUA_BAD_API_ARG,
                            format!("局部变量名 `{name}` 不得覆盖内置 API 或辅助函数名"),
                        ));
                    }
                    let value = vals.get(idx).cloned().unwrap_or(ConstValue::Nil);
                    if !env.declare_current(name.clone(), value) {
                        return Err(Diagnostic::error(
                            codes::LUA_MUTABLE_LOCAL_UNSUPPORTED,
                            format!(
                                "同一作用域内重复声明或二次给 local 变量 `{name}` 赋值（不支持可变局部状态）"
                            ),
                        ));
                    }
                }
                Ok(Flow::Continue)
            }
            Stmt::Assignment(a) => {
                let mut target_names = Vec::new();
                for v in a.variables() {
                    match v {
                        Var::Name(tok) => target_names.push(ident_name(tok)),
                        _ => {
                            return Err(Diagnostic::error(
                                codes::LUA_UNSUPPORTED_TABLE,
                                "不支持对表字段或索引进行赋值",
                            ));
                        }
                    }
                }
                if let Some(name) = target_names.first() {
                    if env.lookup(name).is_some() {
                        return Err(Diagnostic::error(
                            codes::LUA_MUTABLE_LOCAL_UNSUPPORTED,
                            format!(
                                "禁止对已存在变量 `{name}` 进行二次赋值（仅支持不可变 local/常量绑定）"
                            ),
                        ));
                    }
                    return Err(Diagnostic::error(
                        codes::LUA_DYNAMIC_VARIABLE,
                        format!("禁止通过非 `local` 赋值写入未声明或跨事件全局变量 `{name}`"),
                    ));
                }
                Err(Diagnostic::error(
                    codes::LUA_MUTABLE_LOCAL_UNSUPPORTED,
                    "不支持的赋值语句",
                ))
            }
            Stmt::If(if_stmt) => {
                let cond = self.eval_expr(if_stmt.condition(), env, true, 0)?;
                if cond.truthy() {
                    self.matched_conditional_branch = true;
                    return self.eval_scoped_block(
                        if_stmt.block(),
                        env,
                        out,
                        in_condition,
                        depth + 1,
                    );
                }
                if let Some(eifs) = if_stmt.else_if() {
                    for eif in eifs {
                        let c = self.eval_expr(eif.condition(), env, true, 0)?;
                        if c.truthy() {
                            self.matched_conditional_branch = true;
                            return self.eval_scoped_block(
                                eif.block(),
                                env,
                                out,
                                in_condition,
                                depth + 1,
                            );
                        }
                    }
                }
                if let Some(else_b) = if_stmt.else_block() {
                    return self.eval_scoped_block(else_b, env, out, in_condition, depth + 1);
                }
                Ok(Flow::Continue)
            }
            Stmt::Do(d) => self.eval_scoped_block(d.block(), env, out, in_condition, depth + 1),
            Stmt::NumericFor(nf) => self.eval_numeric_for(nf, env, out, in_condition, depth),
            Stmt::GenericFor(_) => Err(Diagnostic::error(
                codes::LUA_UNSUPPORTED_LOOP_KIND,
                "不支持泛型 `for k, v in ...` 循环（仅支持静态整数边界的数字 `for`）",
            )),
            Stmt::While(w) => {
                self.eval_dynamic_loop(true, w.block(), w.condition(), env, out, depth + 1)
            }
            Stmt::Repeat(r) => {
                self.eval_dynamic_loop(false, r.block(), r.until(), env, out, depth + 1)
            }
            Stmt::FunctionDeclaration(_) | Stmt::LocalFunction(_) => Err(Diagnostic::error(
                codes::LUA_UNSUPPORTED_API,
                "仅支持在顶层定义辅助函数，不支持在事件分支或函数体内嵌套定义函数",
            )),
            _ => Err(Diagnostic::error(
                codes::LUA_UNSUPPORTED_API,
                "不支持的语句类型（不在 Lua 5.1 静态子集白名单内）",
            )),
        }
    }

    fn eval_expr(
        &mut self,
        expr: &Expression,
        env: &Env,
        in_condition: bool,
        depth: u32,
    ) -> Result<ConstValue, Diagnostic> {
        let source = self.source;
        let res = self.eval_expr_inner(expr, env, in_condition, depth);
        res.map_err(|d| attach_node_span(d, source, expr))
    }

    fn eval_expr_inner(
        &mut self,
        expr: &Expression,
        env: &Env,
        in_condition: bool,
        depth: u32,
    ) -> Result<ConstValue, Diagnostic> {
        if depth > 256 {
            return Err(Diagnostic::error(
                codes::LUA_STATIC_BUDGET_EXCEEDED,
                "表达式嵌套深度超过静态求值安全上限 256",
            ));
        }
        self.tick()?;
        match expr {
            Expression::Number(tok) => parse_number_token(tok)
                .map(ConstValue::Number)
                .ok_or_else(|| Diagnostic::error(codes::LUA_BAD_API_ARG, "无法解析数字字面量")),
            Expression::String(tok) => decode_string_token(tok).map(ConstValue::String),
            Expression::Symbol(tok) => {
                use full_moon::tokenizer::{Symbol, TokenType};
                match tok.token_type() {
                    TokenType::Symbol {
                        symbol: Symbol::True,
                    } => Ok(ConstValue::Bool(true)),
                    TokenType::Symbol {
                        symbol: Symbol::False,
                    } => Ok(ConstValue::Bool(false)),
                    TokenType::Symbol {
                        symbol: Symbol::Nil,
                    } => Ok(ConstValue::Nil),
                    _ => Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "不支持的符号常量",
                    )),
                }
            }
            Expression::Parentheses { expression, .. } => {
                self.eval_expr(expression, env, in_condition, depth + 1)
            }
            Expression::UnaryOperator { unop, expression } => {
                let v = self.eval_expr(expression, env, in_condition, depth + 1)?;
                match unop {
                    UnOp::Minus(_) => apply_neg(&v),
                    UnOp::Not(_) => Ok(apply_not(&v)),
                    _ => Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "不支持 `#` 等一元运算符（表长度/动态长度不属于静态子集）",
                    )),
                }
            }
            Expression::BinaryOperator { lhs, binop, rhs } => {
                let l = self.eval_expr(lhs, env, in_condition, depth + 1)?;
                if matches!(binop, BinOp::And(_)) && !l.truthy() {
                    return Ok(l);
                }
                if matches!(binop, BinOp::Or(_)) && l.truthy() {
                    return Ok(l);
                }
                if matches!(binop, BinOp::And(_) | BinOp::Or(_)) {
                    return self.eval_expr(rhs, env, in_condition, depth + 1);
                }
                let r = self.eval_expr(rhs, env, in_condition, depth + 1)?;
                apply_non_shortcircuit_binop(binop, &l, &r)
            }
            Expression::TableConstructor(_) => Err(Diagnostic::error(
                codes::LUA_UNSUPPORTED_TABLE,
                "不支持表构造器 `{}`（MVP 静态子集不支持表）",
            )),
            Expression::Var(v) => match v {
                Var::Name(tok) => {
                    let name = ident_name(tok);
                    env.lookup(&name).ok_or_else(|| {
                        Diagnostic::error(
                            codes::LUA_DYNAMIC_VARIABLE,
                            format!(
                                "变量 `{name}` 未定义为静态常量/局部变量或当前事件参数（不支持未定义或跨事件动态变量）"
                            ),
                        )
                    })
                }
                Var::Expression(_) => Err(Diagnostic::error(
                    codes::LUA_UNSUPPORTED_TABLE,
                    "不支持表字段或索引读取（如 `t.x` / `t[i]`）",
                )),
                _ => Err(Diagnostic::error(
                    codes::LUA_DYNAMIC_VARIABLE,
                    "不支持的变量引用形式",
                )),
            },
            Expression::FunctionCall(fc) => {
                self.eval_call_expression(fc, env, in_condition, depth + 1)
            }
            _ => Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                "不支持的表达式类型（不在静态子集白名单内）",
            )),
        }
    }

    fn eval_arg_ref(
        &mut self,
        arg: &ArgRef<'_>,
        env: &Env,
        in_condition: bool,
    ) -> Result<ConstValue, Diagnostic> {
        match arg {
            ArgRef::Expr(e) => self.eval_expr(e, env, in_condition, 0),
            ArgRef::Str(tok) => decode_string_token(tok).map(ConstValue::String),
        }
    }

    fn eval_call_expression(
        &mut self,
        fc: &FunctionCall,
        env: &Env,
        in_condition: bool,
        depth: u32,
    ) -> Result<ConstValue, Diagnostic> {
        let (name, args, is_method) = analyze_call(fc).map_err(|d| {
            if in_condition && d.code != codes::LUA_UNSUPPORTED_TABLE {
                Diagnostic::error(
                    codes::LUA_DYNAMIC_CONDITION,
                    format!("条件中包含不支持的函数调用：{}", d.message),
                )
            } else {
                d
            }
        })?;
        if !is_method {
            if let Some(helper) = self.model.functions.get(&name) {
                let body = helper.body;
                let mut expr_ir = Vec::new();
                let val = self.execute_inline_helper(
                    body,
                    &args,
                    env,
                    in_condition,
                    &mut expr_ir,
                    depth,
                )?;
                if !expr_ir.is_empty() {
                    return Err(Diagnostic::error(
                        if in_condition {
                            codes::LUA_DYNAMIC_CONDITION
                        } else {
                            codes::LUA_BAD_API_ARG
                        },
                        format!("在表达式位置调用的内联函数 `{name}` 包含输入动作副作用，不能作为纯值表达式使用"),
                    ));
                }
                return Ok(val.unwrap_or(ConstValue::Nil));
            }
        }
        if in_condition {
            return Err(Diagnostic::error(
                codes::LUA_DYNAMIC_CONDITION,
                format!(
                    "条件中包含依赖运行时或副作用的函数调用 `{name}`（如 IsMouseButtonPressed/IsModifierPressed/GetRunningTime 等动态 API），无法静态决定分支"
                ),
            ));
        }
        if name == "math.random" {
            return Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                "math.random 仅支持特殊形式 `Sleep(math.random(min, max))`，不能单独参与计算",
            ));
        }
        if is_builtin_statement_api(&name) {
            return Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                format!("动作/配置 API `{name}` 只能作为独立语句调用，不能作为表达式取值参与计算"),
            ));
        }
        Err(Diagnostic::error(
            codes::LUA_UNSUPPORTED_API,
            format!("不支持的函数或 G HUB 运行时 API `{name}`：不在静态子集白名单内，已拒绝执行"),
        ))
    }

    fn execute_inline_helper(
        &mut self,
        body: &FunctionBody,
        args: &[ArgRef<'_>],
        _caller_env: &Env,
        in_condition: bool,
        out: &mut Vec<core_types::IrNode>,
        depth: u32,
    ) -> Result<Option<ConstValue>, Diagnostic> {
        self.inline_calls = self.inline_calls.saturating_add(1);
        if self.inline_calls > LUA_MAX_INLINE_CALLS {
            return Err(Diagnostic::error(
                codes::LUA_STATIC_BUDGET_EXCEEDED,
                format!("单次候选内联函数调用总次数超过上限 {LUA_MAX_INLINE_CALLS}"),
            ));
        }
        let next_depth = self.inline_depth.saturating_add(1);
        if next_depth > LUA_MAX_INLINE_DEPTH {
            return Err(Diagnostic::error(
                codes::LUA_STATIC_BUDGET_EXCEEDED,
                format!("内联函数展开嵌套深度超过上限 {LUA_MAX_INLINE_DEPTH}"),
            ));
        }

        let mut params: Vec<String> = Vec::new();
        for p in body.parameters() {
            match p {
                Parameter::Name(tok) => params.push(ident_name(tok)),
                Parameter::Ellipsis(_) => {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "辅助函数不支持可变参数 `...`",
                    ));
                }
                _ => {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "不支持的函数参数形式",
                    ));
                }
            }
        }
        if args.len() > params.len() {
            return Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                format!(
                    "辅助函数实参数量 {} 多于形参数量 {}",
                    args.len(),
                    params.len()
                ),
            ));
        }

        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            vals.push(self.eval_arg_ref(a, _caller_env, in_condition)?);
        }

        self.inline_depth = next_depth;
        let mut callee_env = Env::new(self.model.top_constants.clone());
        let mut base_extra = HashMap::new();
        base_extra.insert(
            "event".to_string(),
            ConstValue::String(self.event_value.clone()),
        );
        base_extra.insert("arg".to_string(), self.arg_value.clone());
        callee_env.push_existing_scope(base_extra);
        let mut param_scope = HashMap::new();
        for (idx, pname) in params.into_iter().enumerate() {
            let val = vals.get(idx).cloned().unwrap_or(ConstValue::Nil);
            param_scope.insert(pname, val);
        }
        callee_env.push_existing_scope(param_scope);

        // 注意：调用方 out 传给辅助函数使动作顺序按内联位置拼接；
        // 表达式上下文中传入的临时 out 由调用者在外层处理语句副作用（表达式内动作 API 已被拒绝）。
        let res = self.eval_scoped_block(body.block(), &mut callee_env, out, in_condition, depth);
        self.inline_depth = self.inline_depth.saturating_sub(1);
        match res? {
            Flow::Return(v) => Ok(v),
            Flow::Continue => Ok(None),
        }
    }

    fn eval_statement_call(
        &mut self,
        fc: &FunctionCall,
        env: &mut Env,
        out: &mut Vec<core_types::IrNode>,
    ) -> Result<(), Diagnostic> {
        let (name, args, is_method) = analyze_call(fc)?;
        if is_method {
            return Err(Diagnostic::error(
                codes::LUA_UNSUPPORTED_API,
                format!("不支持方法调用 `{name}`（不在 G HUB 静态 API 白名单内）"),
            ));
        }
        if self.exec_builtin_statement(&name, &args, env, out)? {
            return Ok(());
        }
        if let Some(helper) = self.model.functions.get(&name) {
            let body = helper.body;
            let mut temp_out = Vec::new();
            let _ = self.execute_inline_helper(body, &args, env, false, &mut temp_out, 0)?;
            out.extend(temp_out);
            return Ok(());
        }
        if name == "math.random" {
            return Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                "math.random 仅支持在 `Sleep(math.random(min, max))` 中作为延迟参数使用",
            ));
        }
        Err(Diagnostic::error(
            codes::LUA_UNSUPPORTED_API,
            format!("不支持的 G HUB Lua API 或函数 `{name}`：不在白名单内，绝不静默忽略或执行"),
        ))
    }

    fn eval_values(
        &mut self,
        args: &[ArgRef<'_>],
        env: &Env,
    ) -> Result<Vec<ConstValue>, Diagnostic> {
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            out.push(self.eval_arg_ref(a, env, false)?);
        }
        Ok(out)
    }

    fn require_int_list(
        &mut self,
        args: &[ArgRef<'_>],
        env: &Env,
        api_name: &str,
        expected: usize,
    ) -> Result<Vec<i64>, Diagnostic> {
        if args.len() != expected {
            return Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                format!(
                    "{api_name} 需要 {expected} 个参数，实际收到 {} 个",
                    args.len()
                ),
            ));
        }
        let vals = self.eval_values(args, env)?;
        let mut ints = Vec::with_capacity(vals.len());
        for v in &vals {
            if let Some(n) = as_integer(v) {
                ints.push(n);
            } else {
                return Err(Diagnostic::error(
                    codes::LUA_BAD_API_ARG,
                    format!("{api_name} 的参数必须是静态整数常量（收到非整数或非数值参数）"),
                ));
            }
        }
        Ok(ints)
    }

    fn exec_builtin_statement(
        &mut self,
        name: &str,
        args: &[ArgRef<'_>],
        env: &Env,
        out: &mut Vec<core_types::IrNode>,
    ) -> Result<bool, Diagnostic> {
        use core_types::ir::{CoordSpace, IrNode};
        if !is_builtin_statement_api(name) {
            return Ok(false);
        }
        match name {
            "PressMouseButton" | "ReleaseMouseButton" => {
                let ints = self.require_int_list(args, env, name, 1)?;
                let btn = map_ghub_action_button_with_map(
                    ints[0],
                    self.options.ghub_action_button_map.as_deref(),
                )?;
                if name == "PressMouseButton" {
                    out.push(IrNode::MouseDown { button: btn });
                } else {
                    out.push(IrNode::MouseUp { button: btn });
                }
            }
            "PressAndReleaseMouseButton" => {
                let ints = self.require_int_list(args, env, name, 1)?;
                let btn = map_ghub_action_button_with_map(
                    ints[0],
                    self.options.ghub_action_button_map.as_deref(),
                )?;
                out.push(IrNode::MouseClick {
                    button: btn,
                    hold_ms: Some(self.options.click_hold_ms),
                });
            }
            "PressKey" | "ReleaseKey" | "PressAndReleaseKey" => {
                if args.len() != 1 {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!(
                            "{name} 只接受 1 个键参数（字符串键名或整数扫描码），收到 {} 个",
                            args.len()
                        ),
                    ));
                }
                let val = self.eval_arg_ref(&args[0], env, false)?;
                let key = match val {
                    ConstValue::String(s) => resolve_ghub_key_name(&s)?,
                    ConstValue::Number(_) => {
                        let code = as_integer(&val).ok_or_else(|| {
                            Diagnostic::error(
                                codes::LUA_BAD_API_ARG,
                                format!("{name} 的整数扫描码参数必须是整数"),
                            )
                        })?;
                        resolve_ghub_scancode(code)?
                    }
                    _ => {
                        return Err(Diagnostic::error(
                            codes::LUA_BAD_API_ARG,
                            format!("{name} 的键参数必须是字符串键名或整数 Set 1 扫描码"),
                        ))
                    }
                };
                match name {
                    "PressKey" => out.push(IrNode::KeyDown { key }),
                    "ReleaseKey" => out.push(IrNode::KeyUp { key }),
                    _ => out.push(IrNode::KeyTap {
                        key,
                        hold_ms: Some(self.options.click_hold_ms),
                    }),
                }
            }
            "Sleep" => {
                if args.len() != 1 {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!("Sleep 需要 1 个参数，收到 {} 个", args.len()),
                    ));
                }
                let mut random_call: Option<(usize, Vec<ArgRef<'_>>)> = None;
                if let ArgRef::Expr(expr) = &args[0] {
                    let inner = unwrap_parens(expr);
                    if let Expression::FunctionCall(rfc) = inner {
                        if let Ok((rname, rargs, false)) = analyze_call(rfc) {
                            if rname == "math.random" {
                                random_call = Some((1, rargs));
                            }
                        }
                    }
                }
                if let Some((_, rargs)) = random_call {
                    if rargs.len() != 2 {
                        return Err(Diagnostic::error(
                            codes::LUA_BAD_API_ARG,
                            "Sleep(math.random(min, max)) 需要 2 个整数边界参数",
                        ));
                    }
                    let vals = self.eval_values(&rargs, env)?;
                    let a = vals.first().and_then(as_integer);
                    let b = vals.get(1).and_then(as_integer);
                    if let (Some(a), Some(b)) = (a, b) {
                        if (0..=600_000).contains(&a) && a <= b && b <= 600_000 {
                            out.push(IrNode::RandomDelayMs {
                                min_ms: a as u32,
                                max_ms: b as u32,
                            });
                            return Ok(true);
                        }
                    }
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "Sleep(math.random(min, max)) 必须满足整数 0 <= min <= max <= 600000",
                    ));
                }
                let ints = self.require_int_list(args, env, "Sleep", 1)?;
                if !(0..=600_000).contains(&ints[0]) {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!(
                            "Sleep(ms) 的毫秒数必须在 0..=600000 内（当前 {}；或使用 Sleep(math.random(a,b))）",
                            ints[0]
                        ),
                    ));
                }
                out.push(IrNode::DelayMs { ms: ints[0] as u32 });
            }
            "MoveMouseRelative" => {
                let ints = self.require_int_list(args, env, name, 2)?;
                let dx = ints[0];
                let dy = ints[1];
                if dx.abs() > 1_000_000 || dy.abs() > 1_000_000 {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!(
                            "MoveMouseRelative(dx, dy) 单轴绝对值不能超过 1,000,000（当前 dx={dx}, dy={dy}），请拆分为多次调用"
                        ),
                    ));
                }
                out.push(IrNode::MouseMoveRelative {
                    dx: dx as i32,
                    dy: dy as i32,
                });
            }
            "MoveMouseTo" | "MoveMouseToVirtual" => {
                if args.len() != 2 {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!("{name} 需要 2 个数值参数，收到 {} 个", args.len()),
                    ));
                }
                let vals = self.eval_values(args, env)?;
                let (Some(ConstValue::Number(x)), Some(ConstValue::Number(y))) =
                    (vals.first(), vals.get(1))
                else {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!("{name} 坐标参数必须是数值常量"),
                    ));
                };
                if !x.is_finite() || !y.is_finite() {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!("{name} 坐标参数必须是有限数值"),
                    ));
                }
                if name == "MoveMouseTo" {
                    if !(0.0..=65_535.0).contains(x) || !(0.0..=65_535.0).contains(y) {
                        return Err(Diagnostic::error(
                            codes::LUA_BAD_API_ARG,
                            format!("MoveMouseTo 坐标必须在 0..=65535 内（当前 ({x}, {y})）"),
                        ));
                    }
                    out.push(IrNode::MouseMoveAbsolute {
                        x: *x,
                        y: *y,
                        space: CoordSpace::GHubNormalized65535,
                    });
                } else {
                    let min = f64::from(i32::MIN);
                    let max = f64::from(i32::MAX);
                    if *x < min || *x > max || *y < min || *y > max {
                        return Err(Diagnostic::error(
                            codes::LUA_BAD_API_ARG,
                            format!(
                                "MoveMouseToVirtual 像素坐标必须在 i32 范围内（当前 ({x}, {y})）"
                            ),
                        ));
                    }
                    out.push(IrNode::MouseMoveAbsolute {
                        x: *x,
                        y: *y,
                        space: CoordSpace::VirtualDesktopPixels,
                    });
                }
            }
            "MoveMouseWheel" => {
                let ints = self.require_int_list(args, env, name, 1)?;
                let delta = ints[0];
                if delta == 0 || delta.abs() > 120 {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!(
                            "MoveMouseWheel(delta) 要求非 0 整数且绝对值 <= 120（当前 {delta}），超范围请拆分为多次绝对值 <= 120 的调用"
                        ),
                    ));
                }
                out.push(IrNode::MouseWheelVertical {
                    clicks: delta as i32,
                });
            }
            "CancelDefaultEvent" => {
                if !args.is_empty() {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "CancelDefaultEvent() 不接受参数",
                    ));
                }
                self.suggest_block_original = true;
            }
            "EnablePrimaryMouseButtonEvents" => {
                if args.len() != 1 {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "EnablePrimaryMouseButtonEvents(b) 需要 1 个布尔常量参数",
                    ));
                }
                let val = self.eval_arg_ref(&args[0], env, false)?;
                if let ConstValue::Bool(b) = val {
                    self.branch_primary_mouse = Some(b);
                } else {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "EnablePrimaryMouseButtonEvents 的参数必须是静态布尔值 true 或 false",
                    ));
                }
            }
            "OutputLogMessage" | "ClearLog" => {
                if name == "ClearLog" && !args.is_empty() {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        "ClearLog() 不接受参数",
                    ));
                }
                check_inert_call_args(args, &self.model.functions)?;
                self.log_call_count = self.log_call_count.saturating_add(1);
            }
            "OutputLCDMessage" | "SetBacklightColor" => {
                let key_ignored = self.candidate_key.as_deref().is_some_and(|k| {
                    self.options
                        .is_fix_requested(k, SuggestedFixKind::IgnorePeripheralEffects)
                });
                if self.options.ignore_peripheral_effects || key_ignored {
                    check_inert_call_args(args, &self.model.functions)?;
                    self.ignored_peripheral_count = self.ignored_peripheral_count.saturating_add(1);
                } else {
                    return Err(Diagnostic::error(
                        codes::LUA_UNSUPPORTED_API,
                        format!(
                            "默认不支持外设灯效/LCD 指令 `{name}`（可能改变键盘灯光或屏幕显示，需用户显式选择忽略）"
                        ),
                    )
                    .with_fix(SuggestedFix::new(
                        SuggestedFixKind::IgnorePeripheralEffects,
                    ))
                    .with_suggestion("如需继续导入，请显式勾选“忽略灯效/LCD 指令并继续”或点击应用忽略外设灯效修复"));
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn eval_numeric_for(
        &mut self,
        nf: &full_moon::ast::NumericFor,
        env: &mut Env,
        out: &mut Vec<core_types::IrNode>,
        in_condition: bool,
        depth: u32,
    ) -> Result<Flow, Diagnostic> {
        let start_v = self.eval_expr(nf.start(), env, false, 0)?;
        let stop_v = self.eval_expr(nf.end(), env, false, 0)?;
        let step_v = if let Some(step) = nf.step() {
            self.eval_expr(step, env, false, 0)?
        } else {
            ConstValue::Number(1.0)
        };
        let (Some(start), Some(stop), Some(step)) = (
            as_integer(&start_v),
            as_integer(&stop_v),
            as_integer(&step_v),
        ) else {
            return Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                "数字 for 的 start/stop/step 必须是可静态求值的整数常量",
            ));
        };
        if step == 0 {
            return Err(Diagnostic::error(
                codes::LUA_BAD_API_ARG,
                "数字 for 的步长 step 不能为 0",
            ));
        }
        if step > 0 && start > stop {
            return Err(Diagnostic::error(
                codes::LUA_FOR_LOOP_TOO_LARGE,
                format!(
                    "数字 for 方向非法：正步长 step={step} 要求 start <= stop（当前 start={start}, stop={stop}）"
                ),
            ));
        }
        if step < 0 && start < stop {
            return Err(Diagnostic::error(
                codes::LUA_FOR_LOOP_TOO_LARGE,
                format!(
                    "数字 for 方向非法：负步长 step={step} 要求 start >= stop（当前 start={start}, stop={stop}）"
                ),
            ));
        }
        let (a, b, s) = (start as i128, stop as i128, step as i128);
        let count_u128: u128 = if s > 0 {
            ((b - a) / s + 1) as u128
        } else {
            ((a - b) / (-s) + 1) as u128
        };
        if count_u128 > u128::from(LUA_MAX_FOR_ITERATIONS) {
            return Err(Diagnostic::error(
                codes::LUA_FOR_LOOP_TOO_LARGE,
                format!(
                    "单次数字 for 迭代次数 {count_u128} 超过上限 {LUA_MAX_FOR_ITERATIONS}；请缩小固定范围或改用软件‘按住循环’模式"
                ),
            ));
        }
        let count = count_u128 as u32;
        let var_name = ident_name(nf.index_variable());
        let refs_var = loop_body_references_var(nf.block(), &var_name);

        if !refs_var {
            let base_for_total = self.for_total_iterations;
            env.push_scope();
            env.declare_current(var_name, ConstValue::Number(start as f64));
            let mut body_ir = Vec::new();
            let res =
                self.eval_scoped_block(nf.block(), env, &mut body_ir, in_condition, depth + 1);
            env.pop_scope();

            let body_for_iters = self.for_total_iterations.saturating_sub(base_for_total);
            let c64 = u64::from(count);
            let runtime_total = base_for_total
                .saturating_add(c64)
                .saturating_add(c64.saturating_mul(body_for_iters));
            self.for_total_iterations = runtime_total;
            self.check_for_total_budget()?;

            match res? {
                Flow::Continue => {
                    if !body_ir.is_empty() {
                        out.push(core_types::IrNode::RepeatTimes {
                            count,
                            steps: body_ir,
                        });
                    }
                    Ok(Flow::Continue)
                }
                Flow::Return(v) => {
                    out.extend(body_ir);
                    Ok(Flow::Return(v))
                }
            }
        } else {
            for k in 0..count {
                self.for_total_iterations = self.for_total_iterations.saturating_add(1);
                self.check_for_total_budget()?;
                if k % 32 == 0 {
                    self.check_cancel()?;
                }
                let cur = start as i128 + i128::from(k) * step as i128;
                env.push_scope();
                env.declare_current(var_name.clone(), ConstValue::Number(cur as f64));
                let r = self.eval_scoped_block(nf.block(), env, out, in_condition, depth + 1);
                env.pop_scope();
                if let Flow::Return(v) = r? {
                    return Ok(Flow::Return(v));
                }
            }
            Ok(Flow::Continue)
        }
    }

    fn check_for_total_budget(&self) -> Result<(), Diagnostic> {
        if self.for_total_iterations > u64::from(LUA_MAX_FOR_TOTAL_ITERATIONS) {
            Err(Diagnostic::error(
                codes::LUA_STATIC_BUDGET_EXCEEDED,
                format!(
                    "同一候选内所有 for 循环累计实际执行迭代次数超过预算 {LUA_MAX_FOR_TOTAL_ITERATIONS}（当前 {}）",
                    self.for_total_iterations
                ),
            ))
        } else {
            Ok(())
        }
    }

    fn eval_dynamic_loop(
        &mut self,
        is_while: bool,
        block: &Block,
        cond_expr: &Expression,
        env: &mut Env,
        out: &mut Vec<core_types::IrNode>,
        depth: u32,
    ) -> Result<Flow, Diagnostic> {
        let kind_desc = if is_while {
            "while"
        } else {
            "repeat ... until"
        };
        let cond_matches = if is_while {
            match_is_button_pressed_call(cond_expr, &self.model.top_constants)
        } else {
            let inner = unwrap_parens(cond_expr);
            if let Expression::UnaryOperator { unop, expression } = inner {
                if matches!(unop, UnOp::Not(_)) {
                    match_is_button_pressed_call(expression, &self.model.top_constants)
                } else {
                    false
                }
            } else {
                false
            }
        };

        let linear_ast = is_linear_loop_body_ast(block);
        let extractable = if cond_matches && linear_ast {
            self.trial_compile_loop_body(block, env)
        } else {
            false
        };

        let fix_requested = self.candidate_key.as_deref().is_some_and(|k| {
            self.options
                .is_fix_requested(k, SuggestedFixKind::ExtractLoopBodyAsHoldRepeat)
        });

        if extractable && fix_requested {
            let flow = self.eval_scoped_block(block, env, out, false, depth)?;
            self.hold_repeat_fix_applied = true;
            return match flow {
                Flow::Continue => Ok(Flow::Continue),
                Flow::Return(v) => Ok(Flow::Return(v)),
            };
        }

        let mut d = Diagnostic::error(
            codes::LUA_DYNAMIC_LOOP_UNSUPPORTED,
            format!("不支持依赖运行时状态的动态循环 `{kind_desc}`，无法保证原 G HUB 循环条件语义"),
        );
        if extractable {
            d = d
                .with_suggestion("提取循环体并设为‘按住循环’模式")
                .with_fix(SuggestedFix::new(
                    SuggestedFixKind::ExtractLoopBodyAsHoldRepeat,
                ));
        } else {
            d = d.with_suggestion(
                "仅 `until not IsMouseButtonPressed(N)` 或 `while IsMouseButtonPressed(N)`（N 为 1..=5 整数）且循环体为纯线性固定 Sleep/动作时才可提取；当前循环请手动改写为线性动作或使用软件触发模式",
            );
        }
        Err(d)
    }

    fn trial_compile_loop_body(&self, block: &Block, env: &Env) -> bool {
        let mut trial = Evaluator::new(
            self.source,
            self.options,
            self.model,
            self.request_id,
            None,
            self.event_value.clone(),
            self.arg_value.clone(),
        );
        let mut trial_env = Env::new(env.scopes.first().cloned().unwrap_or_default());
        for scope in env.scopes.iter().skip(1) {
            trial_env.push_existing_scope(scope.clone());
        }
        let mut tmp_ir = Vec::new();
        match trial.eval_scoped_block(block, &mut trial_env, &mut tmp_ir, false, 0) {
            Ok(Flow::Continue) => has_action_ir(&tmp_ir),
            _ => false,
        }
    }
}

fn unwrap_parens(mut e: &Expression) -> &Expression {
    while let Expression::Parentheses { expression, .. } = e {
        e = expression;
    }
    e
}

fn match_is_button_pressed_call(expr: &Expression, consts: &HashMap<String, ConstValue>) -> bool {
    let inner = unwrap_parens(expr);
    if let Expression::FunctionCall(fc) = inner {
        if let Ok((name, args, false)) = analyze_call(fc) {
            if name == "IsMouseButtonPressed" && args.len() == 1 {
                if let Some(ArgRef::Expr(a)) = args.first() {
                    if let Some(n) = simple_const_int(a, consts) {
                        return (1..=5).contains(&n);
                    }
                }
            }
        }
    }
    false
}

fn expr_has_function_call(expr: &Expression) -> bool {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        match cur {
            Expression::FunctionCall(_) => return true,
            Expression::BinaryOperator { lhs, rhs, .. } => {
                stack.push(lhs);
                stack.push(rhs);
            }
            Expression::Parentheses { expression, .. }
            | Expression::UnaryOperator { expression, .. } => stack.push(expression),
            Expression::TableConstructor(tc) => {
                for f in tc.fields() {
                    match f {
                        full_moon::ast::Field::ExpressionKey { key, value, .. } => {
                            stack.push(key);
                            stack.push(value);
                        }
                        full_moon::ast::Field::NameKey { value, .. } => stack.push(value),
                        full_moon::ast::Field::NoKey(e) => stack.push(e),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn is_linear_loop_body_ast(block: &Block) -> bool {
    if block.last_stmt().is_some() {
        return false;
    }
    let stmts: Vec<&Stmt> = block.stmts().collect();
    if stmts.is_empty() {
        return false;
    }
    for s in stmts {
        let Stmt::FunctionCall(fc) = s else {
            return false;
        };
        let Ok((name, args, is_method)) = analyze_call(fc) else {
            return false;
        };
        if is_method {
            return false;
        }
        if name == "Sleep" {
            if args.len() != 1 {
                return false;
            }
            if let Some(ArgRef::Expr(e)) = args.first() {
                if expr_has_function_call(e) {
                    return false;
                }
            } else {
                return false;
            }
            continue;
        }
        if !is_action_or_delay_api(&name) || name == "Sleep" {
            return false;
        }
    }
    true
}

fn check_top_const_expr_allowed(expr: &Expression) -> Result<(), Diagnostic> {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        match cur {
            Expression::TableConstructor(_) => {
                return Err(Diagnostic::error(
                    codes::LUA_UNSUPPORTED_TABLE,
                    "顶层不允许表构造器 `{}`（静态子集不支持表）",
                ));
            }
            Expression::FunctionCall(fc) => {
                let name = analyze_call(fc)
                    .map(|(n, _, _)| n)
                    .unwrap_or_else(|_| "未知函数".to_string());
                if is_action_or_delay_api(&name) {
                    return Err(Diagnostic::error(
                        codes::LUA_TOP_LEVEL_ACTION,
                        format!("动作/延迟 API `{name}` 只能在 OnEvent 事件上下文中调用，不允许出现在顶层常量初始化中"),
                    ));
                }
                return Err(Diagnostic::error(
                    codes::LUA_UNSUPPORTED_API,
                    format!("顶层常量表达式不允许调用函数或外部 API `{name}`（禁止 require/loadstring/os/io 等）"),
                ));
            }
            Expression::BinaryOperator { lhs, rhs, .. } => {
                stack.push(lhs);
                stack.push(rhs);
            }
            Expression::Parentheses { expression, .. }
            | Expression::UnaryOperator { expression, .. } => stack.push(expression),
            _ => {}
        }
    }
    Ok(())
}

fn check_inert_call_args(
    args: &[ArgRef<'_>],
    functions: &HashMap<String, HelperFunc<'_>>,
) -> Result<(), Diagnostic> {
    let mut stack: Vec<&Expression> = Vec::new();
    for a in args {
        if let ArgRef::Expr(e) = a {
            stack.push(e);
        }
    }
    while let Some(cur) = stack.pop() {
        match cur {
            Expression::TableConstructor(_) => {
                return Err(Diagnostic::error(
                    codes::LUA_UNSUPPORTED_TABLE,
                    "日志/灯效调用参数中不支持表构造器 `{}`",
                ));
            }
            Expression::FunctionCall(fc) => {
                let name = analyze_call(fc)
                    .map(|(n, _, _)| n)
                    .unwrap_or_else(|_| "未知函数".to_string());
                if is_builtin_statement_api(&name) || functions.contains_key(&name) {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!("日志/灯效参数中不得嵌套调用动作或辅助函数 `{name}`（避免静默丢弃副作用）"),
                    ));
                }
                return Err(Diagnostic::error(
                    codes::LUA_UNSUPPORTED_API,
                    format!("日志/灯效参数中不允许调用运行时或外部函数 `{name}`"),
                ));
            }
            Expression::BinaryOperator { lhs, rhs, .. } => {
                stack.push(lhs);
                stack.push(rhs);
            }
            Expression::Parentheses { expression, .. }
            | Expression::UnaryOperator { expression, .. } => stack.push(expression),
            _ => {}
        }
    }
    Ok(())
}

fn has_action_ir(nodes: &[core_types::IrNode]) -> bool {
    use core_types::ir::IrNode;
    let mut stack: Vec<&IrNode> = nodes.iter().collect();
    while let Some(n) = stack.pop() {
        match n {
            IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                for s in steps {
                    stack.push(s);
                }
            }
            IrNode::ReleaseModifiers => {}
            _ => return true,
        }
    }
    false
}

fn placeholder_xmbc_preview() -> ExportPreviewStatus {
    ExportPreviewStatus {
        exportable: false,
        preview_text: None,
        message: Some("XMBC 预览将在后端汇总时由导出器生成".to_string()),
        diagnostics: Vec::new(),
    }
}

fn parse_formal_params(body: &FunctionBody) -> Result<Vec<String>, Diagnostic> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for p in body.parameters() {
        match p {
            Parameter::Name(tok) => {
                let name = ident_name(tok);
                if !seen.insert(name.clone()) {
                    return Err(Diagnostic::error(
                        codes::LUA_BAD_API_ARG,
                        format!("函数形参名 `{name}` 重复定义"),
                    ));
                }
                out.push(name);
            }
            Parameter::Ellipsis(_) => {
                return Err(Diagnostic::error(
                    codes::LUA_BAD_API_ARG,
                    "函数不支持可变参数 `...`（静态子集仅支持固定形参）",
                ));
            }
            _ => {
                return Err(Diagnostic::error(
                    codes::LUA_BAD_API_ARG,
                    "不支持的函数参数声明形式",
                ));
            }
        }
    }
    Ok(out)
}

fn collect_helper<'ast>(
    name: String,
    body: &'ast FunctionBody,
    range: Option<(
        full_moon::tokenizer::Position,
        full_moon::tokenizer::Position,
    )>,
    source: &str,
    functions: &mut HashMap<String, HelperFunc<'ast>>,
    global_errors: &mut Vec<Diagnostic>,
) {
    if is_builtin_api_name(&name) {
        let mut d = Diagnostic::error(
            codes::LUA_UNSUPPORTED_API,
            format!("辅助函数名 `{name}` 不得覆盖内置 G HUB API 或模块名"),
        );
        if let Some((s, e)) = range {
            d = d
                .with_span(span_from_positions(source, s, e))
                .with_excerpt_from_span(source);
        }
        global_errors.push(d);
        return;
    }
    if functions.contains_key(&name) {
        let mut d = Diagnostic::error(
            codes::LUA_UNSUPPORTED_API,
            format!("辅助函数 `{name}` 被重复定义（禁止二次覆盖同名函数）"),
        );
        if let Some((s, e)) = range {
            d = d
                .with_span(span_from_positions(source, s, e))
                .with_excerpt_from_span(source);
        }
        global_errors.push(d);
        return;
    }
    if let Err(d) = parse_formal_params(body) {
        let d = if let Some((s, e)) = range {
            d.with_span(span_from_positions(source, s, e))
                .with_excerpt_from_span(source)
        } else {
            d
        };
        global_errors.push(d);
        return;
    }
    functions.insert(name, HelperFunc { body });
}

fn call_graph_has_cycle(functions: &HashMap<String, HelperFunc<'_>>) -> Option<Vec<String>> {
    let mut edges: HashMap<String, Vec<String>> = HashMap::new();
    let mut in_degree: HashMap<String, usize> = HashMap::new();
    for name in functions.keys() {
        in_degree.insert(name.clone(), 0);
        edges.insert(name.clone(), Vec::new());
    }
    for (name, helper) in functions {
        let calls = collect_function_calls(helper.body.block());
        for fc in calls {
            if let Ok((callee, _, false)) = analyze_call(fc) {
                if functions.contains_key(&callee) {
                    if let Some(list) = edges.get_mut(name) {
                        list.push(callee.clone());
                    }
                    if let Some(deg) = in_degree.get_mut(&callee) {
                        *deg = deg.saturating_add(1);
                    }
                }
            }
        }
    }
    let mut queue: VecDeque<String> = in_degree
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut processed = 0usize;
    while let Some(n) = queue.pop_front() {
        processed += 1;
        if let Some(neighbors) = edges.get(&n) {
            for nb in neighbors {
                if let Some(d) = in_degree.get_mut(nb) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        queue.push_back(nb.clone());
                    }
                }
            }
        }
    }
    if processed < functions.len() {
        let mut cycle_nodes: Vec<String> = in_degree
            .into_iter()
            .filter(|(_, d)| *d > 0)
            .map(|(k, _)| k)
            .collect();
        cycle_nodes.sort();
        Some(cycle_nodes)
    } else {
        None
    }
}

fn collect_release_pairs(
    nodes: &[core_types::IrNode],
) -> (Vec<core_types::KeyRef>, Vec<core_types::MacroMouseButton>) {
    use core_types::ir::IrNode;
    let mut keys = Vec::new();
    let mut buttons = Vec::new();
    let mut stack: Vec<&IrNode> = nodes.iter().collect();
    while let Some(n) = stack.pop() {
        match n {
            IrNode::KeyUp { key } => keys.push(key.clone()),
            IrNode::MouseUp { button } => buttons.push(*button),
            IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                for s in steps {
                    stack.push(s);
                }
            }
            _ => {}
        }
    }
    (keys, buttons)
}

fn program_has_matching_press(
    nodes: &[core_types::IrNode],
    keys: &[core_types::KeyRef],
    buttons: &[core_types::MacroMouseButton],
) -> bool {
    use core_types::ir::IrNode;
    let mut stack: Vec<&IrNode> = nodes.iter().collect();
    while let Some(n) = stack.pop() {
        match n {
            IrNode::KeyDown { key } if keys.contains(key) => return true,
            IrNode::MouseDown { button } if buttons.contains(button) => return true,
            IrNode::Sequence { steps } | IrNode::RepeatTimes { steps, .. } => {
                for s in steps {
                    stack.push(s);
                }
            }
            _ => {}
        }
    }
    false
}

fn parse_source_impl(
    source: &str,
    options: &ParseOptions,
    file_name: Option<&str>,
) -> ParseOutcome {
    let base_outcome = || ParseOutcome::new(ADAPTER_ID, ADAPTER_VERSION);
    let request_id = options.request_id.as_deref();
    if let Some(id) = request_id {
        if is_parse_cancelled(id) {
            return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
        }
    }

    if let Err(d) = check_source_text_size(source) {
        let mut out = base_outcome();
        out.diagnostics.push(d);
        return out;
    }

    let mut line_start = 0usize;
    for line in source.split('\n') {
        let line_end = line_start + line.len();
        if line.len() > LUA_MAX_LINE_BYTES {
            let mut out = base_outcome();
            out.diagnostics.push(
                Diagnostic::error(
                    codes::LUA_LINE_TOO_LONG,
                    format!(
                        "单行 UTF-8 字节数 {} 超过上限 {}（32 KiB），请格式化换行后重试",
                        line.len(),
                        LUA_MAX_LINE_BYTES
                    ),
                )
                .with_source(source, line_start, line_end),
            );
            return out;
        }
        line_start = line_end.saturating_add(1);
    }

    if let Some(guard_code) = lexical_structure_guard_error(source) {
        let mut out = base_outcome();
        let msg = if guard_code == codes::LUA_STATIC_BUDGET_EXCEEDED {
            "单条语句的连续运算符链过长，超出静态表达式求值预算，已拒绝解析"
        } else {
            "源码词法嵌套深度或符号链过长（超过静态解析安全护栏），已拒绝解析"
        };
        out.diagnostics.push(Diagnostic::error(guard_code, msg));
        return out;
    }

    let ast = match parse_lua51_ast(source) {
        Ok(ast) => ast,
        Err(errors) => {
            let mut out = base_outcome();
            for err in errors.into_iter().take(20) {
                let (s, e) = err.range();
                let span = span_from_positions(source, s, e);
                out.diagnostics.push(
                    Diagnostic::error(
                        codes::LUA_SYNTAX_ERROR,
                        format!("Lua 5.1 语法错误：{}", err.error_message()),
                    )
                    .with_span(span)
                    .with_excerpt_from_span(source)
                    .with_suggestion("请检查括号、end 配对、引号闭合，并确保使用纯 Lua 5.1 语法"),
                );
            }
            if out.diagnostics.is_empty() {
                out.diagnostics.push(Diagnostic::error(
                    codes::LUA_SYNTAX_ERROR,
                    "Lua 5.1 语法解析失败",
                ));
            }
            return out;
        }
    };

    if let Some(id) = request_id {
        if is_parse_cancelled(id) {
            return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
        }
    }

    let (node_count, _) = walk_block(ast.nodes(), MAX_LUA_AST_NODES, false);
    if node_count > MAX_LUA_AST_NODES {
        let mut out = base_outcome();
        out.diagnostics.push(Diagnostic::error(
            codes::LUA_AST_NODE_LIMIT_EXCEEDED,
            format!(
                "AST 节点数超过上限 {MAX_LUA_AST_NODES}（至少发现 {} 个节点），为防止资源耗尽已拒绝解析",
                node_count
            ),
        ));
        return out;
    }

    let mut global_errors: Vec<Diagnostic> = Vec::new();
    let mut on_event_decls: Vec<&full_moon::ast::FunctionDeclaration> = Vec::new();
    let mut local_onevent_count = 0usize;
    let mut functions: HashMap<String, HelperFunc<'_>> = HashMap::new();

    for stmt in ast.nodes().stmts() {
        match stmt {
            Stmt::FunctionDeclaration(fd) => {
                let simple_name =
                    if fd.name().method_name().is_none() && fd.name().names().len() == 1 {
                        fd.name().names().iter().next().map(ident_name)
                    } else {
                        None
                    };
                if simple_name.as_deref() == Some("OnEvent") {
                    on_event_decls.push(fd);
                } else if let Some(name) = simple_name {
                    collect_helper(
                        name,
                        fd.body(),
                        fd.range(),
                        source,
                        &mut functions,
                        &mut global_errors,
                    );
                } else {
                    global_errors.push(attach_node_span(
                        Diagnostic::error(
                            codes::LUA_UNSUPPORTED_API,
                            "辅助函数仅支持简单函数名 `function name(...)`，不支持点号或冒号命名空间定义",
                        ),
                        source,
                        fd,
                    ));
                }
            }
            Stmt::LocalFunction(lf) => {
                let name = ident_name(lf.name());
                if name == "OnEvent" {
                    local_onevent_count += 1;
                } else {
                    collect_helper(
                        name,
                        lf.body(),
                        lf.range(),
                        source,
                        &mut functions,
                        &mut global_errors,
                    );
                }
            }
            _ => {}
        }
    }

    if on_event_decls.is_empty() {
        global_errors.push(Diagnostic::error(
            codes::LUA_NO_ON_EVENT,
            "未找到 G HUB 事件入口 `function OnEvent(event, arg)` 定义",
        ));
    }
    if on_event_decls.len() > 1
        || (on_event_decls.len() == 1 && local_onevent_count > 0)
        || (on_event_decls.is_empty() && local_onevent_count > 1)
    {
        global_errors.push(Diagnostic::error(
            codes::LUA_DUPLICATE_ON_EVENT,
            "OnEvent 被重复定义（必须且只能定义一次全局 function OnEvent）",
        ));
    }
    let mut on_event_param_names: Vec<String> = Vec::new();
    if let Some(first) = on_event_decls.first() {
        match parse_formal_params(first.body()) {
            Ok(names) => on_event_param_names = names,
            Err(d) => global_errors.push(attach_node_span(d, source, *first)),
        }
    }

    let mut top_constants: HashMap<String, ConstValue> = HashMap::new();
    let mut top_primary_mouse: Option<bool> = None;
    let mut top_log_count: u32 = 0;
    let mut top_clear_count: u32 = 0;

    for stmt in ast.nodes().stmts() {
        match stmt {
            Stmt::FunctionDeclaration(_) | Stmt::LocalFunction(_) => {}
            Stmt::LocalAssignment(la) => {
                let names: Vec<String> = la.names().iter().map(ident_name).collect();
                let exprs: Vec<&Expression> = la.expressions().iter().collect();
                if exprs.len() > names.len() {
                    global_errors.push(attach_node_span(
                        Diagnostic::error(
                            codes::LUA_BAD_API_ARG,
                            "顶层 local 初始化右值表达式数量多于变量名",
                        ),
                        source,
                        la,
                    ));
                }
                for (idx, name) in names.iter().enumerate() {
                    if is_builtin_api_name(name) || functions.contains_key(name) {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_UNSUPPORTED_API,
                                format!("顶层常量名 `{name}` 不得覆盖内置 API 或辅助函数名"),
                            ),
                            source,
                            la,
                        ));
                        continue;
                    }
                    if top_constants.contains_key(name) {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_MUTABLE_LOCAL_UNSUPPORTED,
                                format!("顶层常量 `{name}` 重复声明/二次赋值"),
                            ),
                            source,
                            la,
                        ));
                        continue;
                    }
                    let val_res = match exprs.get(idx) {
                        Some(expr) => check_top_const_expr_allowed(expr)
                            .and_then(|_| eval_pure_const_expr(expr, &top_constants, 0)),
                        None => Ok(ConstValue::Nil),
                    };
                    match val_res {
                        Ok(v) => {
                            top_constants.insert(name.clone(), v);
                        }
                        Err(d) => global_errors.push(attach_node_span(d, source, la)),
                    }
                }
            }
            Stmt::Assignment(a) => {
                let vars: Vec<&Var> = a.variables().iter().collect();
                let exprs: Vec<&Expression> = a.expressions().iter().collect();
                for (idx, var) in vars.into_iter().enumerate() {
                    let Var::Name(tok) = var else {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_UNSUPPORTED_TABLE,
                                "顶层不允许对表字段或索引赋值",
                            ),
                            source,
                            a,
                        ));
                        continue;
                    };
                    let name = ident_name(tok);
                    if is_builtin_api_name(&name) || functions.contains_key(&name) {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_UNSUPPORTED_API,
                                format!("顶层变量名 `{name}` 不得覆盖内置 API 或辅助函数名"),
                            ),
                            source,
                            a,
                        ));
                        continue;
                    }
                    if top_constants.contains_key(&name) {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_MUTABLE_LOCAL_UNSUPPORTED,
                                format!("顶层常量 `{name}` 不允许二次赋值（可变全局状态不支持）"),
                            ),
                            source,
                            a,
                        ));
                        continue;
                    }
                    let val_res = match exprs.get(idx) {
                        Some(expr) => check_top_const_expr_allowed(expr)
                            .and_then(|_| eval_pure_const_expr(expr, &top_constants, 0)),
                        None => Ok(ConstValue::Nil),
                    };
                    match val_res {
                        Ok(v) => {
                            top_constants.insert(name, v);
                        }
                        Err(d) => global_errors.push(attach_node_span(d, source, a)),
                    }
                }
            }
            Stmt::FunctionCall(fc) => match analyze_call(fc) {
                Ok((name, args, is_method)) => {
                    if is_method {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_UNSUPPORTED_API,
                                format!("顶层不允许方法调用 `{name}`"),
                            ),
                            source,
                            fc,
                        ));
                    } else if name == "EnablePrimaryMouseButtonEvents" {
                        if args.len() != 1 {
                            global_errors.push(attach_node_span(
                                Diagnostic::error(
                                    codes::LUA_BAD_API_ARG,
                                    "EnablePrimaryMouseButtonEvents 需要 1 个布尔参数",
                                ),
                                source,
                                fc,
                            ));
                        } else {
                            let val = match &args[0] {
                                ArgRef::Expr(e) => check_top_const_expr_allowed(e)
                                    .and_then(|_| eval_pure_const_expr(e, &top_constants, 0)),
                                ArgRef::Str(tok) => {
                                    decode_string_token(tok).map(ConstValue::String)
                                }
                            };
                            match val {
                                Ok(ConstValue::Bool(b)) => top_primary_mouse = Some(b),
                                Ok(_) => global_errors.push(attach_node_span(
                                    Diagnostic::error(
                                        codes::LUA_BAD_API_ARG,
                                        "EnablePrimaryMouseButtonEvents 参数必须是布尔常量 true/false",
                                    ),
                                    source,
                                    fc,
                                )),
                                Err(d) => global_errors
                                    .push(attach_node_span(d, source, fc)),
                            }
                        }
                    } else if name == "OutputLogMessage" {
                        match check_inert_call_args(&args, &functions) {
                            Ok(()) => top_log_count = top_log_count.saturating_add(1),
                            Err(d) => global_errors.push(attach_node_span(d, source, fc)),
                        }
                    } else if name == "ClearLog" {
                        if !args.is_empty() {
                            global_errors.push(attach_node_span(
                                Diagnostic::error(codes::LUA_BAD_API_ARG, "ClearLog() 不接受参数"),
                                source,
                                fc,
                            ));
                        } else {
                            top_clear_count = top_clear_count.saturating_add(1);
                        }
                    } else if is_action_or_delay_api(&name) || functions.contains_key(&name) {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_TOP_LEVEL_ACTION,
                                format!(
                                    "顶层不允许直接调用动作/辅助函数 `{name}()`（动作 API 必须位于 OnEvent 事件上下文内）"
                                ),
                            ),
                            source,
                            fc,
                        ));
                    } else {
                        global_errors.push(attach_node_span(
                            Diagnostic::error(
                                codes::LUA_UNSUPPORTED_API,
                                format!(
                                    "顶层不允许调用非法函数/API `{name}`（禁止 require/loadstring/load/dofile/os.*/io.*/package.* 及未白名单函数）"
                                ),
                            ),
                            source,
                            fc,
                        ));
                    }
                }
                Err(d) => global_errors.push(attach_node_span(d, source, fc)),
            },
            Stmt::If(_) | Stmt::Do(_) => {
                global_errors.push(attach_node_span(
                    Diagnostic::error(
                        codes::LUA_TOP_LEVEL_ACTION,
                        "顶层不允许直接编写 `if`/`do` 语句（请放入 `function OnEvent` 内求值）",
                    ),
                    source,
                    stmt,
                ));
            }
            Stmt::While(_) | Stmt::Repeat(_) | Stmt::NumericFor(_) | Stmt::GenericFor(_) => {
                global_errors.push(attach_node_span(
                    Diagnostic::error(
                        codes::LUA_UNSUPPORTED_LOOP_KIND,
                        "顶层不允许循环语句（请放入 OnEvent 的静态数字 for 子集内）",
                    ),
                    source,
                    stmt,
                ));
            }
            _ => {
                global_errors.push(attach_node_span(
                    Diagnostic::error(
                        codes::LUA_TOP_LEVEL_ACTION,
                        "顶层包含不支持的语句类型（仅允许常量声明、辅助函数与指定配置调用）",
                    ),
                    source,
                    stmt,
                ));
            }
        }
    }

    if let Some(last) = ast.nodes().last_stmt() {
        match last {
            LastStmt::Break(_) => global_errors.push(Diagnostic::error(
                codes::LUA_UNSUPPORTED_LOOP_KIND,
                "顶层不允许 `break` 语句",
            )),
            _ => global_errors.push(Diagnostic::error(
                codes::LUA_TOP_LEVEL_ACTION,
                "顶层不允许 `return` 语句",
            )),
        }
    }

    if let Some(cycle_nodes) = call_graph_has_cycle(&functions) {
        global_errors.push(Diagnostic::error(
            codes::LUA_RECURSION_UNSUPPORTED,
            format!(
                "检测到辅助函数直接/间接递归调用环（涉及函数：{}），MVP 不支持递归内联",
                cycle_nodes.join(", ")
            ),
        ));
    }

    if !global_errors.is_empty() {
        let on_event_ok = on_event_decls.len() == 1 && local_onevent_count == 0;
        if on_event_ok && runtime_fallback_eligible(source, &global_errors) {
            let mut out = ParseOutcome::new(ADAPTER_ID, ADAPTER_VERSION);
            let cand = build_runtime_candidate(source, file_name);
            out.diagnostics.push(Diagnostic::info(
                "LUA_RUNTIME_MODE",
                "复杂 G HUB Lua 脚本（含表/状态机/动态循环等）已降级为沙箱运行时候选；运行行为由隔离的 Lua 5.1 运行时执行",
            ));
            out.candidates.push(cand);
            out.enable_primary_mouse_button_events = top_primary_mouse;
            return out;
        }
        let mut out = ParseOutcome::new(ADAPTER_ID, ADAPTER_VERSION);
        out.diagnostics = global_errors;
        out.enable_primary_mouse_button_events = top_primary_mouse;
        return out;
    }

    let Some(on_event) = on_event_decls.first().copied() else {
        let mut out = ParseOutcome::new(ADAPTER_ID, ADAPTER_VERSION);
        out.diagnostics.push(Diagnostic::error(
            codes::LUA_NO_ON_EVENT,
            "未找到 function OnEvent 定义",
        ));
        return out;
    };

    let model = ProgramModel {
        top_constants,
        functions,
    };

    let mut outcome = ParseOutcome::new(ADAPTER_ID, ADAPTER_VERSION);
    outcome.enable_primary_mouse_button_events = top_primary_mouse;
    if top_log_count > 0 {
        outcome.diagnostics.push(Diagnostic::warning(
            "LUA_LOG_IGNORED",
            format!(
                "已忽略 {top_log_count} 次顶层 OutputLogMessage 日志输出调用（不会在运行时执行）"
            ),
        ));
    }
    if top_clear_count > 0 {
        outcome.diagnostics.push(Diagnostic::info(
            "LUA_CLEAR_LOG_IGNORED",
            format!("已忽略 {top_clear_count} 次顶层 ClearLog() 调用"),
        ));
    }

    for profile_event in [LUA_EVENT_PROFILE_ACTIVATED, LUA_EVENT_PROFILE_DEACTIVATED] {
        if let Some(id) = request_id {
            if is_parse_cancelled(id) {
                return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
            }
        }
        let mut ev = Evaluator::new(
            source,
            options,
            &model,
            request_id,
            None,
            profile_event.to_string(),
            ConstValue::Nil,
        );
        let mut env = ev.on_event_env(&on_event_param_names);
        let mut steps = Vec::new();
        let res = ev.eval_scoped_block(on_event.body().block(), &mut env, &mut steps, false, 0);
        match res {
            Ok(_) => {
                if let Some(b) = ev.branch_primary_mouse {
                    outcome.enable_primary_mouse_button_events = Some(b);
                }
                if has_action_ir(&steps) {
                    outcome.diagnostics.push(Diagnostic::warning(
                        "LUA_PROFILE_BRANCH_ACTION",
                        format!(
                            "{profile_event} 配置激活/停用分支包含输入动作 API 调用，这些动作不会自动生成宏（仅提取配置元数据）"
                        ),
                    ));
                }
            }
            Err(d) if d.code == codes::REQUEST_CANCELLED => {
                return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
            }
            Err(d) => {
                outcome.diagnostics.push(Diagnostic::warning(
                    "LUA_PROFILE_BRANCH_IGNORED",
                    format!(
                        "{profile_event} 配置分支未通过静态求值，已忽略该配置分支（{}: {}），不影响鼠标按键宏候选",
                        d.code, d.message
                    ),
                ));
            }
        }
    }

    let combos: [(TriggerEventKind, &str, &str); 2] = [
        (TriggerEventKind::Pressed, LUA_EVENT_PRESSED, "pressed"),
        (TriggerEventKind::Released, LUA_EVENT_RELEASED, "released"),
    ];
    let mut any_blocked = false;

    for (kind, event_str, prefix) in combos {
        for arg in 1i64..=5 {
            if let Some(id) = request_id {
                if is_parse_cancelled(id) {
                    return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
                }
            }
            let key = format!("{prefix}:{arg}");
            let mut ev = Evaluator::new(
                source,
                options,
                &model,
                request_id,
                Some(key.clone()),
                event_str.to_string(),
                ConstValue::Number(arg as f64),
            );
            let mut env = ev.on_event_env(&on_event_param_names);
            let mut steps = Vec::new();
            let eval_res =
                ev.eval_scoped_block(on_event.body().block(), &mut env, &mut steps, false, 0);

            let Some(physical) = map_ghub_event_arg_to_trigger_mouse(arg).ok() else {
                continue;
            };
            let event_zh = match kind {
                TriggerEventKind::Pressed => "按下",
                TriggerEventKind::Released => "松开",
            };
            let suggested_name = format!("鼠标{} {event_zh}宏（arg={arg}）", physical.label_zh());

            let mut program_ir = Vec::new();
            let mut candidate_errors: Vec<Diagnostic> = Vec::new();
            let mut has_error = false;

            match eval_res {
                Ok(_) => {
                    if !has_action_ir(&steps) {
                        if ev.matched_conditional_branch {
                            outcome.skipped_branches.push(SkippedBranch {
                                candidate_key: key,
                                reason: "该分支仅包含配置/日志，已跳过（未生成输入动作或延迟 IR）"
                                    .to_string(),
                            });
                        }
                        continue;
                    }
                    program_ir = steps;
                }
                Err(d) if d.code == codes::REQUEST_CANCELLED => {
                    return cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION);
                }
                Err(d) => {
                    has_error = true;
                    candidate_errors.push(d);
                }
            }

            let mode = if !has_error && ev.hold_repeat_fix_applied {
                PlaybackMode::HoldRepeat
            } else {
                PlaybackMode::OnPress
            };
            let defaults = core_types::BindingDefaults::for_mode_and_trigger(mode, Some(physical));
            let mut cand = ParsedMacroCandidate::new(
                key,
                suggested_name,
                core_types::IrProgram::sequence(program_ir),
                placeholder_xmbc_preview(),
                defaults,
            )
            .with_trigger_hint(mouse_trigger_hint(physical, kind, mode));
            if ev.suggest_block_original {
                cand = cand.with_suggest_block_original(true);
            }

            if ev.suggest_block_original {
                cand.diagnostics.push(Diagnostic::info(
                    "LUA_CANCEL_DEFAULT_EVENT",
                    "原脚本请求屏蔽原按键，已转为建议拦截配置（CancelDefaultEvent 不生成 IR 动作）",
                ));
            }

            if !has_error {
                if let Err(diags) = ProgramValidator::validate(&cand.program) {
                    has_error = true;
                    candidate_errors.extend(diags);
                }
            }

            if arg == 1
                && outcome.enable_primary_mouse_button_events != Some(true)
                && ev.branch_primary_mouse != Some(true)
            {
                cand.diagnostics.push(Diagnostic::warning(
                    "LUA_PRIMARY_MOUSE_DISABLED",
                    "左键（arg=1）候选警告：原 G HUB 默认可能不上报左键事件（未启用 EnablePrimaryMouseButtonEvents(true)）；在本软件中绑定左键触发请谨慎确认",
                ));
            }

            if has_error {
                cand.diagnostics.extend(candidate_errors);
                cand.mark_blocked();
                any_blocked = true;
                outcome.candidates.push(cand);
                continue;
            }

            if ev.log_call_count > 0 {
                cand.diagnostics.push(Diagnostic::warning(
                    "LUA_LOG_IGNORED",
                    format!(
                        "已忽略 {} 次日志输出调用（OutputLogMessage/ClearLog 不会在运行时执行）",
                        ev.log_call_count
                    ),
                ));
            }
            if ev.ignored_peripheral_count > 0 {
                cand.diagnostics.push(Diagnostic::warning(
                    "LUA_PERIPHERAL_IGNORED",
                    format!(
                        "已按用户显式选择忽略 {} 次外设灯效/LCD 指令（OutputLCDMessage/SetBacklightColor）",
                        ev.ignored_peripheral_count
                    ),
                ));
                cand.downgrade_notes
                    .push(PERIPHERAL_IGNORE_NOTE.to_string());
            }
            if ev.hold_repeat_fix_applied {
                cand.downgrade_notes
                    .push(DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT.to_string());
                cand.diagnostics.push(Diagnostic::warning(
                    "LUA_LOOP_FIX_APPLIED",
                    "已按用户显式请求移除原始动态循环条件并提取循环体，播放模式设为‘按住循环’",
                ));
            }
            outcome.candidates.push(cand);
        }
    }

    if any_blocked {
        outcome.diagnostics.push(Diagnostic::warning(
            codes::LUA_PARTIAL_BRANCH_BLOCKED,
            "部分事件分支未通过静态编译（已标记为受阻不可导入），其余通过的分支仍可独立导入；请查看各受阻候选卡片内的具体错误与修复建议",
        ));
    }

    // 成对模式启发式建议（保持独立候选与 onPress 默认建议不变）
    for idx in 0..outcome.candidates.len() {
        if outcome.candidates[idx].has_errors() {
            continue;
        }
        let Some(num_str) = outcome.candidates[idx]
            .candidate_key
            .strip_prefix("released:")
            .map(str::to_string)
        else {
            continue;
        };
        let released_nodes = match &outcome.candidates[idx].program.root {
            core_types::IrNode::Sequence { steps } => steps.clone(),
            other => vec![other.clone()],
        };
        let (keys, buttons) = collect_release_pairs(&released_nodes);
        if keys.is_empty() && buttons.is_empty() {
            continue;
        }
        let pressed_key = format!("pressed:{num_str}");
        let has_pair = outcome.candidates.iter().any(|pc| {
            if pc.candidate_key != pressed_key || pc.has_errors() {
                return false;
            }
            let pnodes = match &pc.program.root {
                core_types::IrNode::Sequence { steps } => steps.as_slice(),
                other => std::slice::from_ref(other),
            };
            program_has_matching_press(pnodes, &keys, &buttons)
        });
        if has_pair {
            outcome.candidates[idx].diagnostics.push(Diagnostic::info(
                "LUA_PAIR_MERGE_HINT",
                "检测到同按键对应的按下与松开宏，建议用户在绑定时选用“按下/松开成对（pressReleasePair）”模式分别绑定这两个宏（当前默认仍为 onPress）",
            ));
        }
    }

    outcome
}
