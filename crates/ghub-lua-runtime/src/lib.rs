//! G HUB Lua 5.1 沙箱运行时（阶段 0 新增，ADR 0009）。
//!
//! 本 crate 在受控的 Lua 5.1（`mlua` lua51 + vendored）沙箱中真正执行复杂 G HUB Lua 脚本：
//! - 仅暴露白名单安全标准库（`pcall`/`xpcall`/`error`/`assert`/`type`/`tostring`/`tonumber`/
//!   `select`/`pairs`/`ipairs`/`next`/`unpack` + `string`/`table`/`math`），绝不暴露
//!   `io`/`os`/`package`/`debug`/`require`/`load*`/`dofile`/`collectgarbage` 等危险能力；
//! - 提供 G HUB API 白名单兼容层（未列出的 API 产生明确 Lua 错误并记录致命错误）；
//! - 所有键鼠动作与延时通过注入的 [`RuntimeHost`] 完成（生产环境由 `app-service` 转发到引擎
//!   输入账本/限流/`InputSink`），本 crate 不直接调用任何系统 API、不 `unsafe`；
//! - 指令计数 hook 检查取消标志与单次 `OnEvent` 截止时间，确保 `while true do end` 可在毫秒级打断；
//! - 本类型 `!Send`，必须在专用 OS 线程内创建、运行与销毁（由 `app-service` 保证）。

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use core_types::keys::{resolve_ghub_key_name, resolve_ghub_scancode};
use core_types::{
    map_ghub_action_button_with_map, map_ghub_event_arg_to_trigger_mouse, Diagnostic, KeyRef,
    MacroMouseButton, PhysicalMouseButton, LUA_MAX_LINE_BYTES, MAX_SOURCE_BYTES,
};
use mlua::{Debug, Function, HookTriggers, Lua, LuaOptions, StdLib, Value, Variadic, VmState};

/// 默认 Lua 沙箱内存上限：32 MiB（含 Lua VM 与脚本表/字符串分配）。
pub const DEFAULT_MEMORY_LIMIT_BYTES: usize = 32 * 1024 * 1024;
/// 默认单次 `OnEvent` 最大执行时长：10 分钟（正常 16 秒脚本远低于此值）。
pub const DEFAULT_MAX_EVENT_DURATION_MS: u64 = 600_000;
/// 默认指令计数 hook 触发间隔（每 1000 条 Lua 指令检查一次取消/截止时间）。
pub const DEFAULT_INSTRUCTION_HOOK_EVERY: u32 = 1_000;
/// `Sleep(ms)` 参数上限（与 IR 最大延时一致）。
pub const MAX_SLEEP_MS: u32 = 600_000;

/// 运行时配置（由宿主构造）。
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub memory_limit_bytes: usize,
    pub max_event_duration_ms: u64,
    pub instruction_hook_every: u32,
    pub max_source_bytes: usize,
    pub max_line_bytes: usize,
    /// G HUB 动作函数参数 1..=5 对应的鼠标键（默认官方 1左/2中/3右/4X1/5X2）。
    pub action_button_map: [MacroMouseButton; 5],
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
            max_event_duration_ms: DEFAULT_MAX_EVENT_DURATION_MS,
            instruction_hook_every: DEFAULT_INSTRUCTION_HOOK_EVERY,
            max_source_bytes: MAX_SOURCE_BYTES,
            max_line_bytes: LUA_MAX_LINE_BYTES,
            action_button_map: [
                MacroMouseButton::Left,
                MacroMouseButton::Middle,
                MacroMouseButton::Right,
                MacroMouseButton::X1,
                MacroMouseButton::X2,
            ],
        }
    }
}

/// 宿主中止原因：取消/致命错误/宿主发送失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeAbort {
    Cancelled,
    HostError(String),
}

impl RuntimeAbort {
    pub fn message(&self) -> String {
        match self {
            Self::Cancelled => "脚本已被取消".to_string(),
            Self::HostError(m) => m.clone(),
        }
    }
}

/// 运行时脚本向宿主请求的动作/查询接口。生产实现见 `app-service::runtime_manager`。
pub trait RuntimeHost {
    fn press_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort>;
    fn release_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort>;
    fn tap_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort>;
    fn press_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort>;
    fn release_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort>;
    fn tap_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort>;
    /// 可中断等待：取消时必须尽快返回 `Err(RuntimeAbort::Cancelled)`。
    fn sleep_ms(&mut self, ms: u32) -> Result<(), RuntimeAbort>;
    /// 读取当前物理鼠标按键状态（不含本软件或第三方注入事件）。
    fn is_mouse_button_pressed(&mut self, button: MacroMouseButton) -> bool;
    /// 单调毫秒时间（`GetRunningTime`）。
    fn now_ms(&mut self) -> u64;
    fn output_log(&mut self, message: &str);
    fn cancel_default_event(&mut self);
    /// 调用了不在白名单内的已知 G HUB API：记录致命错误并返回错误。
    fn unsupported_api(&mut self, name: &str) -> Result<(), RuntimeAbort>;
    /// 是否应立即中断 Lua 执行（急停/切方案/关闭/致命错误/超时由 hook 单独判断）。
    fn is_cancelled(&self) -> bool;
    /// 是否存在需要终止会话的致命错误（如调用了不支持的 API）。
    fn fatal_error(&self) -> Option<String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeErrorKind {
    LoadError,
    LuaError,
    Cancelled,
    TimeLimit,
    MemoryLimit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError {
    pub kind: RuntimeErrorKind,
    pub message: String,
}

impl RuntimeError {
    fn new(kind: RuntimeErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// 已知但 MVP 不支持/不在白名单的 G HUB API 名称：安装为显式报错桩，避免只得到晦涩的 nil 调用错误。
const UNSUPPORTED_API_STUBS: &[&str] = &[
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
    "EnablePrimaryMouseButtonEvents",
];

/// 沙箱危险全局名（加载基础库后显式置 nil 并测试）。
const FORBIDDEN_GLOBALS: &[&str] = &[
    "io",
    "os",
    "package",
    "debug",
    "require",
    "dofile",
    "loadfile",
    "load",
    "loadstring",
    "collectgarbage",
    "module",
    "newproxy",
    "getfenv",
    "setfenv",
    "coroutine",
    "print",
];

fn lua_err(message: impl Into<String>) -> mlua::Error {
    mlua::Error::RuntimeError(message.into())
}

fn expect_int(value: &Value, api: &str) -> mlua::Result<i64> {
    match value {
        Value::Integer(i) => Ok(*i),
        Value::Number(f) if f.is_finite() && f.fract() == 0.0 => {
            if *f >= i64::MIN as f64 && *f <= i64::MAX as f64 {
                Ok(*f as i64)
            } else {
                Err(lua_err(format!("{api} 的整数参数超出范围")))
            }
        }
        other => Err(lua_err(format!(
            "{api} 需要整数参数，实际收到 {}",
            other.type_name()
        ))),
    }
}

fn map_abort(abort: RuntimeAbort) -> mlua::Error {
    lua_err(abort.message())
}

fn resolve_key_arg(value: &Value, api: &str) -> mlua::Result<KeyRef> {
    let result = match value {
        Value::String(s) => resolve_ghub_key_name(&s.to_string_lossy()),
        Value::Integer(i) => resolve_ghub_scancode(*i),
        Value::Number(f) if f.is_finite() && f.fract() == 0.0 => {
            if *f >= i64::MIN as f64 && *f <= i64::MAX as f64 {
                resolve_ghub_scancode(*f as i64)
            } else {
                Err(Diagnostic::error(
                    core_types::error_codes::LUA_UNKNOWN_SCANCODE,
                    format!("{api} 的扫描码超出范围"),
                ))
            }
        }
        other => {
            return Err(lua_err(format!(
                "{api} 的按键参数必须是字符串键名或整数扫描码，实际收到 {}",
                other.type_name()
            )))
        }
    };
    result.map_err(|d| lua_err(format!("{}: {}", d.code, d.message)))
}

fn physical_to_macro(button: PhysicalMouseButton) -> MacroMouseButton {
    match button {
        PhysicalMouseButton::Left => MacroMouseButton::Left,
        PhysicalMouseButton::Middle => MacroMouseButton::Middle,
        PhysicalMouseButton::Right => MacroMouseButton::Right,
        PhysicalMouseButton::X1 => MacroMouseButton::X1,
        PhysicalMouseButton::X2 => MacroMouseButton::X2,
    }
}

/// G HUB Lua 5.1 沙箱运行时实例（`!Send`，只能在所属线程内使用）。
pub struct RuntimeEngine {
    lua: Lua,
    host: Rc<RefCell<Box<dyn RuntimeHost>>>,
    deadline: Rc<Cell<Instant>>,
    max_event_duration_ms: u64,
}

impl RuntimeEngine {
    /// 加载并校验脚本：仅接受合法 Lua 5.1 且定义了全局 `OnEvent` 的脚本。
    pub fn load(
        source: &str,
        config: RuntimeConfig,
        host: Box<dyn RuntimeHost>,
    ) -> Result<Self, RuntimeError> {
        if source.len() > config.max_source_bytes {
            return Err(RuntimeError::new(
                RuntimeErrorKind::LoadError,
                format!(
                    "脚本字节数 {} 超过上限 {}（2 MiB）",
                    source.len(),
                    config.max_source_bytes
                ),
            ));
        }
        for line in source.split('\n') {
            if line.len() > config.max_line_bytes {
                return Err(RuntimeError::new(
                    RuntimeErrorKind::LoadError,
                    format!(
                        "脚本单行字节数 {} 超过上限 {}（32 KiB）",
                        line.len(),
                        config.max_line_bytes
                    ),
                ));
            }
        }

        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH,
            LuaOptions::new(),
        )
        .map_err(|e| {
            RuntimeError::new(
                RuntimeErrorKind::LoadError,
                format!("创建 Lua 沙箱失败：{e}"),
            )
        })?;
        lua.set_memory_limit(config.memory_limit_bytes.max(1024 * 1024))
            .map_err(|e| {
                RuntimeError::new(
                    RuntimeErrorKind::LoadError,
                    format!("设置 Lua 内存上限失败：{e}"),
                )
            })?;

        {
            let globals = lua.globals();
            for name in FORBIDDEN_GLOBALS {
                globals.set(*name, Value::Nil).map_err(|e| {
                    RuntimeError::new(
                        RuntimeErrorKind::LoadError,
                        format!("清理沙箱全局 {name} 失败：{e}"),
                    )
                })?;
            }
        }

        let host_rc: Rc<RefCell<Box<dyn RuntimeHost>>> = Rc::new(RefCell::new(host));
        let deadline: Rc<Cell<Instant>> = Rc::new(Cell::new(
            Instant::now() + Duration::from_millis(config.max_event_duration_ms),
        ));
        install_ghub_api(&lua, &host_rc, &config)?;

        lua.load(source)
            .set_name("=ghub_lua_runtime")
            .exec()
            .map_err(|e| {
                RuntimeError::new(
                    RuntimeErrorKind::LoadError,
                    format!("Lua 脚本加载/执行顶层代码失败：{e}"),
                )
            })?;

        let on_event_ok = matches!(
            lua.globals().get::<Value>("OnEvent"),
            Ok(Value::Function(_))
        );
        if !on_event_ok {
            return Err(RuntimeError::new(
                RuntimeErrorKind::LoadError,
                "脚本未定义全局函数 OnEvent(event, arg)",
            ));
        }

        // 指令计数 hook：每 N 条指令检查取消标志与当前事件截止时间，毫秒级打断死循环。
        let hook_host = Rc::clone(&host_rc);
        let hook_deadline = Rc::clone(&deadline);
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(config.instruction_hook_every.max(1)),
            move |_lua: &Lua, _debug: &Debug| {
                let cancelled = hook_host
                    .try_borrow()
                    .map(|h| h.is_cancelled())
                    .unwrap_or(false);
                if cancelled {
                    return Err(lua_err("RUNTIME_CANCELLED: 脚本已被取消"));
                }
                if Instant::now() > hook_deadline.get() {
                    return Err(lua_err(
                        "RUNTIME_TIME_LIMIT: 脚本运行超过单次事件最大时长上限",
                    ));
                }
                Ok(VmState::Continue)
            },
        )
        .map_err(|e| {
            RuntimeError::new(
                RuntimeErrorKind::LoadError,
                format!("设置指令计数 hook 失败：{e}"),
            )
        })?;

        Ok(Self {
            lua,
            host: host_rc,
            deadline,
            max_event_duration_ms: config.max_event_duration_ms,
        })
    }

    /// 当前是否暴露某个全局名（测试沙箱隔离用）。
    pub fn has_global(&self, name: &str) -> bool {
        matches!(self.lua.globals().get::<Value>(name), Ok(v) if !v.is_nil())
    }

    /// 向脚本 `OnEvent(event, arg)` 派发一个事件（同步执行，直到脚本返回或出错/被取消）。
    pub fn dispatch_event(&mut self, event: &str, arg: i64) -> Result<(), RuntimeError> {
        self.deadline
            .set(Instant::now() + Duration::from_millis(self.max_event_duration_ms));
        let handler: Function = match self.lua.globals().get::<Value>("OnEvent") {
            Ok(Value::Function(f)) => f,
            _ => {
                return Err(RuntimeError::new(
                    RuntimeErrorKind::LoadError,
                    "全局 OnEvent 不是函数",
                ))
            }
        };
        let call_result = handler.call::<()>((event.to_string(), arg));

        if let Some(fatal) = self.host.try_borrow().ok().and_then(|h| h.fatal_error()) {
            return Err(RuntimeError::new(RuntimeErrorKind::LuaError, fatal));
        }
        let cancelled = self
            .host
            .try_borrow()
            .map(|h| h.is_cancelled())
            .unwrap_or(false);

        match call_result {
            Ok(()) => {
                if cancelled {
                    return Err(RuntimeError::new(
                        RuntimeErrorKind::Cancelled,
                        "脚本执行被取消",
                    ));
                }
                if Instant::now() > self.deadline.get() {
                    return Err(RuntimeError::new(
                        RuntimeErrorKind::TimeLimit,
                        "脚本运行超过单次事件最大时长上限",
                    ));
                }
                Ok(())
            }
            Err(err) => {
                let message = err.to_string();
                if message.contains("RUNTIME_CANCELLED") || cancelled {
                    return Err(RuntimeError::new(
                        RuntimeErrorKind::Cancelled,
                        "脚本执行被取消",
                    ));
                }
                if message.contains("RUNTIME_TIME_LIMIT") {
                    return Err(RuntimeError::new(
                        RuntimeErrorKind::TimeLimit,
                        "脚本运行超过单次事件最大时长上限",
                    ));
                }
                if message.to_ascii_lowercase().contains("not enough memory")
                    || message.to_ascii_lowercase().contains("memory allocation")
                {
                    return Err(RuntimeError::new(
                        RuntimeErrorKind::MemoryLimit,
                        format!("脚本触发 Lua 内存上限：{message}"),
                    ));
                }
                Err(RuntimeError::new(RuntimeErrorKind::LuaError, message))
            }
        }
    }
}

fn install_ghub_api(
    lua: &Lua,
    host: &Rc<RefCell<Box<dyn RuntimeHost>>>,
    config: &RuntimeConfig,
) -> Result<(), RuntimeError> {
    let globals = lua.globals();
    let action_map = config.action_button_map;

    let map_action = move |n: i64| -> mlua::Result<MacroMouseButton> {
        map_ghub_action_button_with_map(n, Some(&action_map))
            .map_err(|d| lua_err(format!("{}: {}", d.code, d.message)))
    };

    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, n: Value| -> mlua::Result<()> {
                let n = expect_int(&n, "PressMouseButton")?;
                let button = map_action(n)?;
                h.borrow_mut().press_mouse(button).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("PressMouseButton", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, n: Value| -> mlua::Result<()> {
                let n = expect_int(&n, "ReleaseMouseButton")?;
                let button = map_action(n)?;
                h.borrow_mut().release_mouse(button).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("ReleaseMouseButton", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, n: Value| -> mlua::Result<()> {
                let n = expect_int(&n, "PressAndReleaseMouseButton")?;
                let button = map_action(n)?;
                h.borrow_mut().tap_mouse(button).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("PressAndReleaseMouseButton", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, key: Value| -> mlua::Result<()> {
                let key = resolve_key_arg(&key, "PressKey")?;
                h.borrow_mut().press_key(key).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("PressKey", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, key: Value| -> mlua::Result<()> {
                let key = resolve_key_arg(&key, "ReleaseKey")?;
                h.borrow_mut().release_key(key).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("ReleaseKey", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, key: Value| -> mlua::Result<()> {
                let key = resolve_key_arg(&key, "PressAndReleaseKey")?;
                h.borrow_mut().tap_key(key).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("PressAndReleaseKey", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, ms: Value| -> mlua::Result<()> {
                let ms = expect_int(&ms, "Sleep")?;
                if !(0..=i64::from(MAX_SLEEP_MS)).contains(&ms) {
                    return Err(lua_err(format!(
                        "Sleep(ms) 参数必须在 0..={MAX_SLEEP_MS} 范围内（当前 {ms}）"
                    )));
                }
                h.borrow_mut().sleep_ms(ms as u32).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("Sleep", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, ()| -> mlua::Result<f64> {
                Ok(h.borrow_mut().now_ms() as f64)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("GetRunningTime", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, button: Value| -> mlua::Result<bool> {
                let n = expect_int(&button, "IsMouseButtonPressed")?;
                let physical = map_ghub_event_arg_to_trigger_mouse(n)
                    .map_err(|d| lua_err(format!("{}: {}", d.code, d.message)))?;
                Ok(h.borrow_mut()
                    .is_mouse_button_pressed(physical_to_macro(physical)))
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("IsMouseButtonPressed", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |_lua, ()| -> mlua::Result<()> {
                h.borrow_mut().cancel_default_event();
                Ok(())
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("CancelDefaultEvent", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    {
        let h = Rc::clone(host);
        let f = lua
            .create_function(move |lua, args: Variadic<Value>| -> mlua::Result<()> {
                let text = format_log_args(lua, &args);
                h.borrow_mut().output_log(&text);
                Ok(())
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set("OutputLogMessage", f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    for name in UNSUPPORTED_API_STUBS {
        let h = Rc::clone(host);
        let api_name = (*name).to_string();
        let f = lua
            .create_function(move |_lua, _args: Variadic<Value>| -> mlua::Result<()> {
                h.borrow_mut().unsupported_api(&api_name).map_err(map_abort)
            })
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
        globals
            .set(*name, f)
            .map_err(|e| RuntimeError::new(RuntimeErrorKind::LoadError, e.to_string()))?;
    }
    Ok(())
}

fn value_to_display(lua: &Lua, value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        Value::Nil => "nil".to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Number(f) => {
            if f.fract() == 0.0 && f.is_finite() {
                format!("{}", *f as i64)
            } else {
                f.to_string()
            }
        }
        other => {
            let tostring: Option<Function> =
                lua.globals()
                    .get::<Value>("tostring")
                    .ok()
                    .and_then(|v| match v {
                        Value::Function(f) => Some(f),
                        _ => None,
                    });
            match tostring.and_then(|f| f.call::<String>(other.clone()).ok()) {
                Some(s) => s,
                None => format!("<{}>", other.type_name()),
            }
        }
    }
}

/// 模拟 G HUB `OutputLogMessage(fmt, ...)`：首参为字符串且带格式化参数时优先使用 Lua `string.format`，
/// 格式化失败时退化为按制表符拼接。
fn format_log_args(lua: &Lua, args: &Variadic<Value>) -> String {
    if args.is_empty() {
        return String::new();
    }
    if args.len() > 1 && args[0].as_string().and_then(|s| s.to_str().ok()).is_some() {
        let format_fn: Option<Function> = lua
            .globals()
            .get::<Value>("string")
            .ok()
            .and_then(|v| match v {
                Value::Table(t) => t.get::<Value>("format").ok(),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Function(f) => Some(f),
                _ => None,
            });
        if let Some(f) = format_fn {
            if let Ok(text) = f.call::<String>(args.clone()) {
                return text;
            }
        }
    }
    args.iter()
        .map(|v| value_to_display(lua, v))
        .collect::<Vec<_>>()
        .join("\t")
}

/// 供导入阶段扫描：脚本中出现的已知不支持 API 名称（仅提示用，不阻止导入）。
pub fn scan_unsupported_api_mentions(source: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for name in UNSUPPORTED_API_STUBS {
        if source.contains(name) && !found.contains(name) {
            found.push(name);
        }
    }
    found
}
