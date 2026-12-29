use core_types::Diagnostic;
use full_moon::ast::{BinOp, Expression, UnOp};
use full_moon::node::Node;
use full_moon::tokenizer::{StringLiteralQuoteType, Symbol, TokenReference, TokenType};

#[derive(Debug, Clone, PartialEq)]
pub enum ConstValue {
    Nil,
    Bool(bool),
    Number(f64),
    String(String),
}

impl ConstValue {
    pub fn truthy(&self) -> bool {
        match self {
            Self::Nil => false,
            Self::Bool(b) => *b,
            Self::Number(_) | Self::String(_) => true,
        }
    }
}

pub fn as_integer(v: &ConstValue) -> Option<i64> {
    match v {
        ConstValue::Number(n) => {
            if n.is_finite() && n.fract() == 0.0 && *n >= i64::MIN as f64 && *n <= i64::MAX as f64 {
                Some(*n as i64)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn ident_name(tok: &TokenReference) -> String {
    match tok.token_type() {
        TokenType::Identifier { identifier } => identifier.as_str().to_string(),
        _ => tok.token().to_string(),
    }
}

pub fn parse_number_token(tok: &TokenReference) -> Option<f64> {
    if let TokenType::Number { text } = tok.token_type() {
        let s = text.as_str();
        if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            u64::from_str_radix(hex, 16).ok().map(|v| v as f64)
        } else {
            s.parse::<f64>().ok()
        }
    } else {
        None
    }
}

pub fn decode_string_token(tok: &TokenReference) -> Result<String, Diagnostic> {
    match tok.token_type() {
        TokenType::StringLiteral {
            literal,
            quote_type,
            ..
        } => {
            if *quote_type == StringLiteralQuoteType::Brackets {
                return Ok(literal.as_str().to_string());
            }
            Ok(unescape_lua_string(literal.as_str()))
        }
        _ => Err(Diagnostic::error(
            core_types::error_codes::LUA_BAD_API_ARG,
            "预期字符串字面量参数",
        )),
    }
}

fn unescape_lua_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            None => out.push('\\'),
            Some('a') => out.push('\u{0007}'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000C}'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('v') => out.push('\u{000B}'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some('\n') => out.push('\n'),
            Some('\r') => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            Some(c @ '0'..='9') => {
                let mut value: u32 = c.to_digit(10).unwrap_or(0);
                for _ in 0..2 {
                    if let Some(next) = chars.peek().copied() {
                        if let Some(d) = next.to_digit(10) {
                            chars.next();
                            value = value.saturating_mul(10).saturating_add(d);
                            continue;
                        }
                    }
                    break;
                }
                value = value.min(255);
                if let Some(ch_v) = char::from_u32(value) {
                    out.push(ch_v);
                }
            }
            Some(other) => out.push(other),
        }
    }
    out
}

pub fn lua_number_to_string(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

pub fn values_equal(a: &ConstValue, b: &ConstValue) -> bool {
    match (a, b) {
        (ConstValue::Nil, ConstValue::Nil) => true,
        (ConstValue::Bool(x), ConstValue::Bool(y)) => x == y,
        (ConstValue::Number(x), ConstValue::Number(y)) => x == y,
        (ConstValue::String(x), ConstValue::String(y)) => x == y,
        _ => false,
    }
}

fn bad_arg(message: impl Into<String>) -> Diagnostic {
    Diagnostic::error(core_types::error_codes::LUA_BAD_API_ARG, message)
}

pub fn apply_not(v: &ConstValue) -> ConstValue {
    ConstValue::Bool(!v.truthy())
}

pub fn apply_neg(v: &ConstValue) -> Result<ConstValue, Diagnostic> {
    match v {
        ConstValue::Number(n) if n.is_finite() => Ok(ConstValue::Number(-n)),
        _ => Err(bad_arg("一元负号 `-` 的操作数必须是有限数值常量")),
    }
}

pub fn apply_non_shortcircuit_binop(
    binop: &BinOp,
    lhs: &ConstValue,
    rhs: &ConstValue,
) -> Result<ConstValue, Diagnostic> {
    match binop {
        BinOp::TwoEqual(_) => Ok(ConstValue::Bool(values_equal(lhs, rhs))),
        BinOp::TildeEqual(_) => Ok(ConstValue::Bool(!values_equal(lhs, rhs))),
        BinOp::LessThan(_)
        | BinOp::LessThanEqual(_)
        | BinOp::GreaterThan(_)
        | BinOp::GreaterThanEqual(_) => {
            if let (ConstValue::Number(a), ConstValue::Number(b)) = (lhs, rhs) {
                let ok = match binop {
                    BinOp::LessThan(_) => a < b,
                    BinOp::LessThanEqual(_) => a <= b,
                    BinOp::GreaterThan(_) => a > b,
                    BinOp::GreaterThanEqual(_) => a >= b,
                    _ => false,
                };
                Ok(ConstValue::Bool(ok))
            } else {
                Err(bad_arg("关系比较 `<`/`<=`/`>`/`>=` 两侧必须是静态数值常量"))
            }
        }
        BinOp::Plus(_) | BinOp::Minus(_) | BinOp::Star(_) | BinOp::Slash(_) | BinOp::Percent(_) => {
            if let (ConstValue::Number(a), ConstValue::Number(b)) = (lhs, rhs) {
                if matches!(binop, BinOp::Slash(_) | BinOp::Percent(_)) && *b == 0.0 {
                    return Err(bad_arg("常量算术的除数不能为 0"));
                }
                let v = if matches!(binop, BinOp::Plus(_)) {
                    a + b
                } else if matches!(binop, BinOp::Minus(_)) {
                    a - b
                } else if matches!(binop, BinOp::Star(_)) {
                    a * b
                } else if matches!(binop, BinOp::Slash(_)) {
                    a / b
                } else {
                    a - (a / b).floor() * b
                };
                if v.is_finite() {
                    Ok(ConstValue::Number(v))
                } else {
                    Err(bad_arg("常量算术结果超出有限数值范围"))
                }
            } else {
                Err(bad_arg("算术运算 `+ - * / %` 的操作数必须是数值常量"))
            }
        }
        BinOp::TwoDots(_) => {
            let l = match lhs {
                ConstValue::String(s) => s.clone(),
                ConstValue::Number(n) => lua_number_to_string(*n),
                _ => return Err(bad_arg("`..` 字符串拼接只支持字符串或数值常量")),
            };
            let r = match rhs {
                ConstValue::String(s) => s.clone(),
                ConstValue::Number(n) => lua_number_to_string(*n),
                _ => return Err(bad_arg("`..` 字符串拼接只支持字符串或数值常量")),
            };
            Ok(ConstValue::String(format!("{l}{r}")))
        }
        _ => Err(bad_arg(format!(
            "不支持的运算符 `{}`（仅允许常量算术与比较/逻辑运算）",
            binop.token().token()
        ))),
    }
}

pub fn eval_pure_const_expr(
    expr: &Expression,
    consts: &std::collections::HashMap<String, ConstValue>,
    depth: u32,
) -> Result<ConstValue, Diagnostic> {
    if depth > 256 {
        return Err(Diagnostic::error(
            core_types::error_codes::LUA_STATIC_BUDGET_EXCEEDED,
            "常量表达式嵌套深度超过安全上限",
        ));
    }
    match expr {
        Expression::Number(tok) => parse_number_token(tok)
            .map(ConstValue::Number)
            .ok_or_else(|| bad_arg("无法解析数字字面量")),
        Expression::String(tok) => decode_string_token(tok).map(ConstValue::String),
        Expression::Symbol(tok) => match tok.token_type() {
            TokenType::Symbol {
                symbol: Symbol::True,
            } => Ok(ConstValue::Bool(true)),
            TokenType::Symbol {
                symbol: Symbol::False,
            } => Ok(ConstValue::Bool(false)),
            TokenType::Symbol {
                symbol: Symbol::Nil,
            } => Ok(ConstValue::Nil),
            _ => Err(bad_arg("不支持的符号常量")),
        },
        Expression::Parentheses { expression, .. } => {
            eval_pure_const_expr(expression, consts, depth + 1)
        }
        Expression::UnaryOperator { unop, expression } => {
            let v = eval_pure_const_expr(expression, consts, depth + 1)?;
            match unop {
                UnOp::Minus(_) => apply_neg(&v),
                UnOp::Not(_) => Ok(apply_not(&v)),
                _ => Err(bad_arg("常量表达式中不支持该一元运算符")),
            }
        }
        Expression::BinaryOperator { lhs, binop, rhs } => {
            let l = eval_pure_const_expr(lhs, consts, depth + 1)?;
            if matches!(binop, BinOp::And(_)) && !l.truthy() {
                return Ok(l);
            }
            if matches!(binop, BinOp::Or(_)) && l.truthy() {
                return Ok(l);
            }
            if matches!(binop, BinOp::And(_) | BinOp::Or(_)) {
                return eval_pure_const_expr(rhs, consts, depth + 1);
            }
            let r = eval_pure_const_expr(rhs, consts, depth + 1)?;
            apply_non_shortcircuit_binop(binop, &l, &r)
        }
        Expression::Var(full_moon::ast::Var::Name(tok)) => {
            let name = ident_name(tok);
            consts.get(&name).cloned().ok_or_else(|| {
                Diagnostic::error(
                    core_types::error_codes::LUA_DYNAMIC_VARIABLE,
                    format!("常量 `{name}` 未在之前声明或不是已知的静态常量"),
                )
            })
        }
        Expression::TableConstructor(_) => Err(Diagnostic::error(
            core_types::error_codes::LUA_UNSUPPORTED_TABLE,
            "静态子集不支持表构造器 `{}`",
        )),
        Expression::FunctionCall(fc) => {
            let name = fc
                .range()
                .map(|(s, _)| format!("函数调用（第 {} 行）", s.line()))
                .unwrap_or_else(|| "函数调用".to_string());
            Err(Diagnostic::error(
                core_types::error_codes::LUA_DYNAMIC_VARIABLE,
                format!("顶层常量表达式必须是纯常量，不能依赖运行时{name}"),
            ))
        }
        _ => Err(bad_arg("不支持的顶层常量表达式形式")),
    }
}

pub fn simple_const_int(
    expr: &Expression,
    consts: &std::collections::HashMap<String, ConstValue>,
) -> Option<i64> {
    match expr {
        Expression::Number(tok) => {
            parse_number_token(tok).and_then(|n| as_integer(&ConstValue::Number(n)))
        }
        Expression::Parentheses { expression, .. } => simple_const_int(expression, consts),
        Expression::Var(full_moon::ast::Var::Name(tok)) => {
            let name = ident_name(tok);
            consts.get(&name).and_then(as_integer)
        }
        Expression::UnaryOperator {
            unop: UnOp::Minus(_),
            expression,
        } => simple_const_int(expression, consts).and_then(|n| n.checked_neg()),
        _ => None,
    }
}
