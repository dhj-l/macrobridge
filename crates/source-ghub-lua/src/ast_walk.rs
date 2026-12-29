use full_moon::ast::{
    Block, Call, Expression, FunctionArgs, FunctionBody, FunctionCall, Index, LastStmt, Prefix,
    Stmt, Suffix, TableConstructor, Var,
};
use full_moon::tokenizer::{Lexer, LexerResult, Symbol, TokenType};

use crate::value::ident_name;

enum Item<'a> {
    Block(&'a Block),
    Stmt(&'a Stmt),
    Last(&'a LastStmt),
    Expr(&'a Expression),
    Call(&'a FunctionCall),
    Args(&'a FunctionArgs),
    Var(&'a Var),
    Suffix(&'a Suffix),
    Token,
}

fn push_table_exprs<'a>(tc: &'a TableConstructor, stack: &mut Vec<Item<'a>>) {
    for field in tc.fields() {
        match field {
            full_moon::ast::Field::ExpressionKey { key, value, .. } => {
                stack.push(Item::Expr(key));
                stack.push(Item::Expr(value));
            }
            full_moon::ast::Field::NameKey { value, .. } => stack.push(Item::Expr(value)),
            full_moon::ast::Field::NoKey(e) => stack.push(Item::Expr(e)),
            _ => {}
        }
    }
}

fn expand_expr<'a>(e: &'a Expression, stack: &mut Vec<Item<'a>>) {
    match e {
        Expression::BinaryOperator { lhs, rhs, .. } => {
            stack.push(Item::Expr(lhs));
            stack.push(Item::Expr(rhs));
        }
        Expression::Parentheses { expression, .. }
        | Expression::UnaryOperator { expression, .. } => {
            stack.push(Item::Expr(expression));
        }
        Expression::Function(af) => stack.push(Item::Block(af.body().block())),
        Expression::FunctionCall(fc) => stack.push(Item::Call(fc)),
        Expression::TableConstructor(tc) => push_table_exprs(tc, stack),
        Expression::Var(v) => stack.push(Item::Var(v)),
        Expression::Number(_) | Expression::String(_) | Expression::Symbol(_) => {
            stack.push(Item::Token);
        }
        _ => {}
    }
}

fn expand_var<'a>(v: &'a Var, stack: &mut Vec<Item<'a>>) {
    if let Var::Name(_) = v {
        stack.push(Item::Token);
    } else if let Var::Expression(ve) = v {
        if let Prefix::Expression(e) = ve.prefix() {
            stack.push(Item::Expr(e));
        }
        for s in ve.suffixes() {
            stack.push(Item::Suffix(s));
        }
    }
}

fn expand_args<'a>(args: &'a FunctionArgs, stack: &mut Vec<Item<'a>>) {
    match args {
        FunctionArgs::Parentheses { arguments, .. } => {
            for e in arguments.iter() {
                stack.push(Item::Expr(e));
            }
        }
        FunctionArgs::TableConstructor(tc) => push_table_exprs(tc, stack),
        FunctionArgs::String(_) => stack.push(Item::Token),
        _ => {}
    }
}

fn expand_suffix<'a>(s: &'a Suffix, stack: &mut Vec<Item<'a>>) {
    match s {
        Suffix::Call(Call::AnonymousCall(args)) => stack.push(Item::Args(args)),
        Suffix::Call(Call::MethodCall(mc)) => stack.push(Item::Args(mc.args())),
        Suffix::Index(Index::Brackets { expression, .. }) => {
            stack.push(Item::Expr(expression));
        }
        _ => {}
    }
}

fn expand_call<'a>(fc: &'a FunctionCall, stack: &mut Vec<Item<'a>>) {
    if let Prefix::Expression(e) = fc.prefix() {
        stack.push(Item::Expr(e));
    } else if let Prefix::Name(_) = fc.prefix() {
        stack.push(Item::Token);
    }
    for s in fc.suffixes() {
        stack.push(Item::Suffix(s));
    }
}

/// 迭代遍历 AST（显式栈，不消耗 Rust 调用栈），统计节点规模并在需要时收集函数调用节点。
pub fn walk_block<'a>(
    block: &'a Block,
    limit: usize,
    collect_calls: bool,
) -> (usize, Vec<&'a FunctionCall>) {
    let mut stack = vec![Item::Block(block)];
    let mut count = 0usize;
    let mut calls: Vec<&'a FunctionCall> = Vec::new();
    while let Some(item) = stack.pop() {
        count = count.saturating_add(1);
        if count > limit {
            return (count, calls);
        }
        match item {
            Item::Block(b) => {
                for s in b.stmts() {
                    stack.push(Item::Stmt(s));
                }
                if let Some(last) = b.last_stmt() {
                    stack.push(Item::Last(last));
                }
            }
            Item::Stmt(s) => match s {
                Stmt::Assignment(a) => {
                    for v in a.variables() {
                        stack.push(Item::Var(v));
                    }
                    for e in a.expressions() {
                        stack.push(Item::Expr(e));
                    }
                }
                Stmt::Do(d) => stack.push(Item::Block(d.block())),
                Stmt::FunctionCall(fc) => {
                    if collect_calls {
                        calls.push(fc);
                    }
                    stack.push(Item::Call(fc));
                }
                Stmt::FunctionDeclaration(fd) => stack.push(Item::Block(fd.body().block())),
                Stmt::GenericFor(g) => {
                    for e in g.expressions() {
                        stack.push(Item::Expr(e));
                    }
                    stack.push(Item::Block(g.block()));
                }
                Stmt::If(i) => {
                    stack.push(Item::Expr(i.condition()));
                    stack.push(Item::Block(i.block()));
                    if let Some(eifs) = i.else_if() {
                        for eif in eifs {
                            stack.push(Item::Expr(eif.condition()));
                            stack.push(Item::Block(eif.block()));
                        }
                    }
                    if let Some(eb) = i.else_block() {
                        stack.push(Item::Block(eb));
                    }
                }
                Stmt::LocalAssignment(la) => {
                    for _ in la.names() {
                        stack.push(Item::Token);
                    }
                    for e in la.expressions() {
                        stack.push(Item::Expr(e));
                    }
                }
                Stmt::LocalFunction(lf) => stack.push(Item::Block(lf.body().block())),
                Stmt::NumericFor(nf) => {
                    stack.push(Item::Expr(nf.start()));
                    stack.push(Item::Expr(nf.end()));
                    if let Some(step) = nf.step() {
                        stack.push(Item::Expr(step));
                    }
                    stack.push(Item::Block(nf.block()));
                }
                Stmt::Repeat(r) => {
                    stack.push(Item::Block(r.block()));
                    stack.push(Item::Expr(r.until()));
                }
                Stmt::While(w) => {
                    stack.push(Item::Expr(w.condition()));
                    stack.push(Item::Block(w.block()));
                }
                _ => {}
            },
            Item::Last(last) => {
                if let LastStmt::Return(r) = last {
                    for e in r.returns() {
                        stack.push(Item::Expr(e));
                    }
                }
            }
            Item::Expr(e) => {
                if let Expression::FunctionCall(fc) = e {
                    if collect_calls {
                        calls.push(fc);
                    }
                }
                expand_expr(e, &mut stack);
            }
            Item::Call(fc) => expand_call(fc, &mut stack),
            Item::Args(a) => expand_args(a, &mut stack),
            Item::Var(v) => expand_var(v, &mut stack),
            Item::Suffix(s) => expand_suffix(s, &mut stack),
            Item::Token => {}
        }
    }
    (count, calls)
}

pub fn collect_function_calls(block: &Block) -> Vec<&FunctionCall> {
    walk_block(block, usize::MAX, true).1
}

fn drain_expr_refs(stack: &mut Vec<Item<'_>>, shadowed: &[String], target: &str) -> bool {
    while let Some(item) = stack.pop() {
        match item {
            Item::Expr(e) => match e {
                Expression::Var(v) => {
                    if let Var::Name(tok) = v {
                        if ident_name(tok) == target && !shadowed.iter().any(|s| s == target) {
                            return true;
                        }
                    } else {
                        stack.push(Item::Var(v));
                    }
                }
                Expression::Function(_) => {}
                Expression::FunctionCall(fc) => expand_call(fc, stack),
                _ => expand_expr(e, stack),
            },
            Item::Var(v) => {
                if let Var::Name(tok) = v {
                    if ident_name(tok) == target && !shadowed.iter().any(|s| s == target) {
                        return true;
                    }
                } else {
                    expand_var(v, stack);
                }
            }
            Item::Call(fc) => expand_call(fc, stack),
            Item::Args(a) => expand_args(a, stack),
            Item::Suffix(s) => expand_suffix(s, stack),
            Item::Block(_) | Item::Stmt(_) | Item::Last(_) | Item::Token => {}
        }
    }
    false
}

pub fn loop_body_references_var(block: &Block, target: &str) -> bool {
    block_refs(block, target, &mut Vec::new(), 0)
}

fn body_refs_with_params(
    body: &FunctionBody,
    target: &str,
    shadowed: &mut Vec<String>,
    depth: u32,
) -> bool {
    let base = shadowed.len();
    for p in body.parameters() {
        if let full_moon::ast::Parameter::Name(tok) = p {
            shadowed.push(ident_name(tok));
        }
    }
    let r = block_refs(body.block(), target, shadowed, depth + 1);
    shadowed.truncate(base);
    r
}

fn block_refs(block: &Block, target: &str, shadowed: &mut Vec<String>, depth: u32) -> bool {
    if depth > 600 {
        return true;
    }
    let base_len = shadowed.len();
    let result = (|| -> bool {
        for stmt in block.stmts() {
            match stmt {
                Stmt::LocalAssignment(la) => {
                    let mut stack = Vec::new();
                    for e in la.expressions() {
                        stack.push(Item::Expr(e));
                    }
                    if drain_expr_refs(&mut stack, shadowed, target) {
                        return true;
                    }
                    for tok in la.names() {
                        shadowed.push(ident_name(tok));
                    }
                }
                Stmt::Assignment(a) => {
                    let mut stack = Vec::new();
                    for v in a.variables() {
                        stack.push(Item::Var(v));
                    }
                    for e in a.expressions() {
                        stack.push(Item::Expr(e));
                    }
                    if drain_expr_refs(&mut stack, shadowed, target) {
                        return true;
                    }
                }
                Stmt::FunctionCall(fc) => {
                    let mut stack = vec![Item::Call(fc)];
                    if drain_expr_refs(&mut stack, shadowed, target) {
                        return true;
                    }
                }
                Stmt::If(i) => {
                    let mut stack = vec![Item::Expr(i.condition())];
                    if drain_expr_refs(&mut stack, shadowed, target)
                        || block_refs(i.block(), target, shadowed, depth + 1)
                    {
                        return true;
                    }
                    if let Some(eifs) = i.else_if() {
                        for eif in eifs {
                            let mut st = vec![Item::Expr(eif.condition())];
                            if drain_expr_refs(&mut st, shadowed, target)
                                || block_refs(eif.block(), target, shadowed, depth + 1)
                            {
                                return true;
                            }
                        }
                    }
                    if let Some(eb) = i.else_block() {
                        if block_refs(eb, target, shadowed, depth + 1) {
                            return true;
                        }
                    }
                }
                Stmt::Do(d) => {
                    if block_refs(d.block(), target, shadowed, depth + 1) {
                        return true;
                    }
                }
                Stmt::NumericFor(nf) => {
                    let mut stack = vec![Item::Expr(nf.start()), Item::Expr(nf.end())];
                    if let Some(step) = nf.step() {
                        stack.push(Item::Expr(step));
                    }
                    if drain_expr_refs(&mut stack, shadowed, target) {
                        return true;
                    }
                    let idx_name = ident_name(nf.index_variable());
                    let saved = shadowed.len();
                    shadowed.push(idx_name);
                    let r = block_refs(nf.block(), target, shadowed, depth + 1);
                    shadowed.truncate(saved);
                    if r {
                        return true;
                    }
                }
                Stmt::GenericFor(g) => {
                    let mut stack = Vec::new();
                    for e in g.expressions() {
                        stack.push(Item::Expr(e));
                    }
                    if drain_expr_refs(&mut stack, shadowed, target) {
                        return true;
                    }
                    let saved = shadowed.len();
                    for n in g.names() {
                        shadowed.push(ident_name(n));
                    }
                    let r = block_refs(g.block(), target, shadowed, depth + 1);
                    shadowed.truncate(saved);
                    if r {
                        return true;
                    }
                }
                Stmt::While(w) => {
                    let mut stack = vec![Item::Expr(w.condition())];
                    if drain_expr_refs(&mut stack, shadowed, target)
                        || block_refs(w.block(), target, shadowed, depth + 1)
                    {
                        return true;
                    }
                }
                Stmt::Repeat(r) => {
                    if block_refs(r.block(), target, shadowed, depth + 1) {
                        return true;
                    }
                    let mut stack = vec![Item::Expr(r.until())];
                    if drain_expr_refs(&mut stack, shadowed, target) {
                        return true;
                    }
                }
                Stmt::FunctionDeclaration(fd) => {
                    if body_refs_with_params(fd.body(), target, shadowed, depth + 1) {
                        return true;
                    }
                }
                Stmt::LocalFunction(lf) => {
                    shadowed.push(ident_name(lf.name()));
                    if body_refs_with_params(lf.body(), target, shadowed, depth + 1) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        if let Some(LastStmt::Return(r)) = block.last_stmt() {
            let mut stack = Vec::new();
            for e in r.returns() {
                stack.push(Item::Expr(e));
            }
            if drain_expr_refs(&mut stack, shadowed, target) {
                return true;
            }
        }
        false
    })();
    shadowed.truncate(base_len);
    result
}

/// 在 full_moon 递归下降 AST 构建之前做非递归词法嵌套护栏，防止深括号/深关键字/长一元链打爆调用栈。
pub fn lexical_structure_guard_error(source: &str) -> Option<&'static str> {
    use core_types::error_codes as codes;
    let mut lexer = Lexer::new(source, full_moon::LuaVersion::lua51());
    let mut token_count: usize = 0;
    let mut delim_depth: usize = 0;
    let mut block_depth: usize = 0;
    let mut unary_run: usize = 0;
    let mut caret_run: usize = 0;
    let mut binop_chain: usize = 0;

    while let Some(item) = lexer.consume() {
        let token_ref = match item {
            LexerResult::Ok(t) | LexerResult::Recovered(t, _) => t,
            LexerResult::Fatal(_) => break,
        };
        let tt = token_ref.token_type();
        if matches!(tt, TokenType::Eof) {
            break;
        }
        token_count = token_count.saturating_add(1);
        if token_count > 250_000 {
            return Some(codes::LUA_AST_NODE_LIMIT_EXCEEDED);
        }
        match tt {
            TokenType::Symbol { symbol } => match symbol {
                Symbol::LeftParen | Symbol::LeftBracket | Symbol::LeftBrace => {
                    delim_depth = delim_depth.saturating_add(1);
                    binop_chain = 0;
                    unary_run = 0;
                    caret_run = 0;
                }
                Symbol::RightParen | Symbol::RightBracket | Symbol::RightBrace => {
                    delim_depth = delim_depth.saturating_sub(1);
                    binop_chain = 0;
                    unary_run = 0;
                    caret_run = 0;
                }
                Symbol::Function
                | Symbol::If
                | Symbol::While
                | Symbol::For
                | Symbol::Repeat
                | Symbol::Do => {
                    block_depth = block_depth.saturating_add(1);
                    binop_chain = 0;
                    unary_run = 0;
                    caret_run = 0;
                }
                Symbol::End
                | Symbol::Until
                | Symbol::Local
                | Symbol::Return
                | Symbol::Break
                | Symbol::Then
                | Symbol::Else
                | Symbol::ElseIf
                | Symbol::Equal
                | Symbol::Semicolon => {
                    if matches!(symbol, Symbol::End | Symbol::Until) {
                        block_depth = block_depth.saturating_sub(1);
                    }
                    binop_chain = 0;
                    unary_run = 0;
                    caret_run = 0;
                }
                Symbol::Minus | Symbol::Not => {
                    unary_run = unary_run.saturating_add(1);
                    caret_run = 0;
                    binop_chain = binop_chain.saturating_add(1);
                }
                Symbol::Caret => {
                    caret_run = caret_run.saturating_add(1);
                    unary_run = 0;
                    binop_chain = binop_chain.saturating_add(1);
                }
                Symbol::Plus
                | Symbol::Star
                | Symbol::Slash
                | Symbol::Percent
                | Symbol::TwoDots
                | Symbol::TwoEqual
                | Symbol::TildeEqual
                | Symbol::LessThan
                | Symbol::LessThanEqual
                | Symbol::GreaterThan
                | Symbol::GreaterThanEqual
                | Symbol::And
                | Symbol::Or => {
                    binop_chain = binop_chain.saturating_add(1);
                    unary_run = 0;
                    caret_run = 0;
                }
                _ => {
                    unary_run = 0;
                    caret_run = 0;
                }
            },
            TokenType::Number { .. } | TokenType::Identifier { .. } => {
                unary_run = 0;
            }
            _ => {
                unary_run = 0;
                caret_run = 0;
                binop_chain = 0;
            }
        }
        if delim_depth > 512 || block_depth > 1024 || unary_run > 512 || caret_run > 512 {
            return Some(codes::LUA_AST_NODE_LIMIT_EXCEEDED);
        }
        if binop_chain > 1024 {
            return Some(codes::LUA_STATIC_BUDGET_EXCEEDED);
        }
    }
    None
}
