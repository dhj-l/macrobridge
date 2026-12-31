use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_types::{display_key, KeyRef, MacroMouseButton};
use ghub_lua_runtime::{
    scan_unsupported_api_mentions, RuntimeAbort, RuntimeConfig, RuntimeEngine, RuntimeErrorKind,
    RuntimeHost,
};

const G102_SOURCE: &str = include_str!("../../../fixtures/ghub-lua/runtime/G102_Standard_113.lua");

const BIT_LEFT: u8 = 1 << 0;
const BIT_MIDDLE: u8 = 1 << 1;
const BIT_RIGHT: u8 = 1 << 2;
const BIT_X1: u8 = 1 << 3;
const BIT_X2: u8 = 1 << 4;

fn bit_for(button: MacroMouseButton) -> u8 {
    1 << button.index()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    PressKey(KeyRef),
    ReleaseKey(KeyRef),
    TapKey(KeyRef),
    PressMouse(MacroMouseButton),
    ReleaseMouse(MacroMouseButton),
    TapMouse(MacroMouseButton),
}

impl Action {
    fn label(&self) -> String {
        match self {
            Self::PressKey(k) => format!("PressKey({})", display_key(k)),
            Self::ReleaseKey(k) => format!("ReleaseKey({})", display_key(k)),
            Self::TapKey(k) => format!("TapKey({})", display_key(k)),
            Self::PressMouse(b) => format!("PressMouse({})", b.as_str()),
            Self::ReleaseMouse(b) => format!("ReleaseMouse({})", b.as_str()),
            Self::TapMouse(b) => format!("TapMouse({})", b.as_str()),
        }
    }
}

fn held_after(actions: &[Action]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut buttons: Vec<MacroMouseButton> = Vec::new();
    for action in actions {
        match action {
            Action::PressKey(k) => {
                let l = display_key(k);
                if !keys.contains(&l) {
                    keys.push(l);
                }
            }
            Action::ReleaseKey(k) => {
                let l = display_key(k);
                keys.retain(|x| x != &l);
            }
            Action::PressMouse(b) => {
                if !buttons.contains(b) {
                    buttons.push(*b);
                }
            }
            Action::ReleaseMouse(b) => buttons.retain(|x| x != b),
            Action::TapKey(_) | Action::TapMouse(_) => {}
        }
    }
    let mut out: Vec<String> = keys.into_iter().map(|k| format!("key:{k}")).collect();
    out.extend(buttons.into_iter().map(|b| format!("mouse:{}", b.as_str())));
    out
}

#[derive(Default)]
struct SharedLog {
    actions: Vec<Action>,
    explicit_sleep_ms: u64,
    logs: Vec<String>,
    queries: Vec<MacroMouseButton>,
    fatal: Option<String>,
}

struct SharedHost {
    state: Arc<Mutex<SharedLog>>,
    now_ms: u64,
    pressed_mask: Arc<AtomicU8>,
    cancel: Arc<AtomicBool>,
    cancel_after: Option<Instant>,
    on_sleep: Option<Box<dyn FnMut(u64)>>,
}

impl SharedHost {
    fn new(pressed_mask: Arc<AtomicU8>, cancel: Arc<AtomicBool>) -> (Self, Arc<Mutex<SharedLog>>) {
        let state = Arc::new(Mutex::new(SharedLog::default()));
        (
            Self {
                state: state.clone(),
                now_ms: 0,
                pressed_mask,
                cancel,
                cancel_after: None,
                on_sleep: None,
            },
            state,
        )
    }
}

impl RuntimeHost for SharedHost {
    fn press_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::PressKey(key));
        Ok(())
    }
    fn release_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::ReleaseKey(key));
        Ok(())
    }
    fn tap_key(&mut self, key: KeyRef) -> Result<(), RuntimeAbort> {
        self.state.lock().unwrap().actions.push(Action::TapKey(key));
        Ok(())
    }
    fn press_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::PressMouse(button));
        Ok(())
    }
    fn release_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::ReleaseMouse(button));
        Ok(())
    }
    fn tap_mouse(&mut self, button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::TapMouse(button));
        Ok(())
    }
    fn sleep_ms(&mut self, ms: u32) -> Result<(), RuntimeAbort> {
        if self.is_cancelled() {
            return Err(RuntimeAbort::Cancelled);
        }
        self.now_ms = self.now_ms.saturating_add(u64::from(ms));
        self.state.lock().unwrap().explicit_sleep_ms += u64::from(ms);
        if let Some(cb) = self.on_sleep.as_mut() {
            cb(self.now_ms);
        }
        if self.is_cancelled() {
            return Err(RuntimeAbort::Cancelled);
        }
        Ok(())
    }
    fn is_mouse_button_pressed(&mut self, button: MacroMouseButton) -> bool {
        self.state.lock().unwrap().queries.push(button);
        (self.pressed_mask.load(Ordering::SeqCst) & bit_for(button)) != 0
    }
    fn now_ms(&mut self) -> u64 {
        self.now_ms
    }
    fn output_log(&mut self, message: &str) {
        self.state.lock().unwrap().logs.push(message.to_string());
    }
    fn unsupported_api(&mut self, name: &str) -> Result<(), RuntimeAbort> {
        let msg = format!("不支持的 G HUB API：{name}（MVP 白名单之外）");
        {
            let mut st = self.state.lock().unwrap();
            st.fatal = Some(msg.clone());
            st.logs.push(msg.clone());
        }
        Err(RuntimeAbort::HostError(msg))
    }
    fn is_cancelled(&self) -> bool {
        if self.cancel.load(Ordering::SeqCst) {
            return true;
        }
        self.cancel_after
            .map(|t| Instant::now() >= t)
            .unwrap_or(false)
    }
    fn fatal_error(&self) -> Option<String> {
        self.state.lock().unwrap().fatal.clone()
    }
}

fn load_with_host(
    source: &str,
    config: RuntimeConfig,
    host: SharedHost,
) -> Result<RuntimeEngine, ghub_lua_runtime::RuntimeError> {
    RuntimeEngine::load(source, config, Box::new(host))
}

fn run_g102(arg: i64) -> SharedLog {
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let button = if arg == 5 {
        MacroMouseButton::X2
    } else {
        MacroMouseButton::X1
    };
    mask.fetch_or(bit_for(button), Ordering::SeqCst);
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine =
        load_with_host(G102_SOURCE, RuntimeConfig::default(), host).expect("load g102");
    engine
        .dispatch_event("PROFILE_ACTIVATED", 0)
        .expect("profile activated");
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", arg)
        .expect("trigger run ok");
    let guard = state.lock().unwrap();
    SharedLog {
        actions: guard.actions.clone(),
        explicit_sleep_ms: guard.explicit_sleep_ms,
        logs: guard.logs.clone(),
        queries: guard.queries.clone(),
        fatal: guard.fatal.clone(),
    }
}

#[test]
fn g102_fixture_sha_and_size_sanity() {
    assert_eq!(G102_SOURCE.len(), 8007);
    assert!(G102_SOURCE.contains("local BINDINGS = { [5] = \"e3aq\", [4] = \"eq\" }"));
    assert!(G102_SOURCE.contains("function OnEvent(event, arg)"));
}

#[test]
fn g102_arg5_e3aq_exact_action_count_left_clicks_and_delays() {
    let log = run_g102(5);
    assert_eq!(
        log.actions.len(),
        70,
        "actions: {:?}",
        log.actions.iter().map(Action::label).collect::<Vec<_>>()
    );
    let left_presses = log
        .actions
        .iter()
        .filter(|a| {
            matches!(
                a,
                Action::PressMouse(MacroMouseButton::Left)
                    | Action::TapMouse(MacroMouseButton::Left)
            )
        })
        .count();
    assert_eq!(left_presses, 31);
    assert_eq!(log.explicit_sleep_ms, 15_885);
    assert!(
        held_after(&log.actions).is_empty(),
        "残留输入：{:?}",
        held_after(&log.actions)
    );

    // 首部：长 E（按下 E → 310ms → 松开 E → 610ms）→ 3A（三次左键）→ Q
    assert_eq!(
        &log.actions[..6],
        &[
            Action::PressKey(KeyRef::named("E")),
            Action::ReleaseKey(KeyRef::named("E")),
            Action::TapMouse(MacroMouseButton::Left),
            Action::TapMouse(MacroMouseButton::Left),
            Action::TapMouse(MacroMouseButton::Left),
            Action::TapKey(KeyRef::named("Q")),
        ]
    );
    // 末段：3AS 收尾（LD/LU 三组 + RD/RU）
    assert_eq!(
        &log.actions[log.actions.len() - 4..],
        &[
            Action::PressMouse(MacroMouseButton::Left),
            Action::ReleaseMouse(MacroMouseButton::Left),
            Action::PressMouse(MacroMouseButton::Right),
            Action::ReleaseMouse(MacroMouseButton::Right),
        ]
    );
    assert!(
        log.logs
            .iter()
            .any(|l| l.contains("[女皇 113] 5 = e3aq, 4 = eq, hold")),
        "logs: {:?}",
        log.logs
    );
    assert!(
        log.logs
            .iter()
            .any(|l| l.contains("[113-1200 e3aq] 侧键 5 启动")),
        "logs: {:?}",
        log.logs
    );
    assert!(
        log.logs.iter().any(|l| l.contains("[113-1200 e3aq] 完成")),
        "logs: {:?}",
        log.logs
    );
    assert!(log.fatal.is_none());
}

#[test]
fn g102_arg4_eq_exact_action_count_left_clicks_and_delays() {
    let log = run_g102(4);
    assert_eq!(log.actions.len(), 67);
    let left_presses = log
        .actions
        .iter()
        .filter(|a| {
            matches!(
                a,
                Action::PressMouse(MacroMouseButton::Left)
                    | Action::TapMouse(MacroMouseButton::Left)
            )
        })
        .count();
    assert_eq!(left_presses, 28);
    assert_eq!(log.explicit_sleep_ms, 14_830);
    assert!(held_after(&log.actions).is_empty());
    // eq 不含 3A：首部为 E 按下/松开后直接 Q
    assert_eq!(
        &log.actions[..4],
        &[
            Action::PressKey(KeyRef::named("E")),
            Action::ReleaseKey(KeyRef::named("E")),
            Action::TapKey(KeyRef::named("Q")),
            Action::TapMouse(MacroMouseButton::Left),
        ]
    );
    assert!(log
        .logs
        .iter()
        .any(|l| l.contains("[113-1200 eq] 侧键 4 启动")));
}

#[test]
fn g102_hold_release_stops_and_releases_held_key() {
    let mask = Arc::new(AtomicU8::new(BIT_X2));
    let cancel = Arc::new(AtomicBool::new(false));
    let (mut host, state) = SharedHost::new(mask.clone(), cancel);
    let mask_for_sleep = mask.clone();
    host.on_sleep = Some(Box::new(move |now| {
        if now >= 100 {
            mask_for_sleep.fetch_and(!BIT_X2, Ordering::SeqCst);
        }
    }));
    let mut engine = load_with_host(G102_SOURCE, RuntimeConfig::default(), host).expect("load");
    engine.dispatch_event("PROFILE_ACTIVATED", 0).unwrap();
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 5)
        .expect("run stops cleanly");
    {
        let st = state.lock().unwrap();
        // 100ms 时仍在长 E 按住阶段（310ms 后才松开），应只出现 E 按下 + 停止释放 E。
        assert_eq!(
            st.actions,
            vec![
                Action::PressKey(KeyRef::named("E")),
                Action::ReleaseKey(KeyRef::named("E")),
            ],
            "actions={:?}",
            st.actions.iter().map(Action::label).collect::<Vec<_>>()
        );
        assert!(held_after(&st.actions).is_empty());
        assert!(
            st.logs.iter().any(|l| l.contains("第 1 步停止")),
            "logs={:?}",
            st.logs
        );
    }

    // 脚本回到 running=false，下一次按下可重新启动（不并行第二份）。
    mask.fetch_or(BIT_X2, Ordering::SeqCst);
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 5)
        .expect("restart ok");
    let st = state.lock().unwrap();
    let press_count = st
        .actions
        .iter()
        .filter(|a| matches!(a, Action::PressKey(_)))
        .count();
    assert_eq!(
        press_count,
        2,
        "restart should press E once more: {:?}",
        st.actions.iter().map(Action::label).collect::<Vec<_>>()
    );
    assert!(held_after(&st.actions).is_empty());
}

#[test]
fn g102_toggle_variant_second_press_stops_and_waits_release() {
    let toggle_src = G102_SOURCE.replace(
        "local TRIGGER_MODE = \"hold\"",
        "local TRIGGER_MODE = \"toggle\"",
    );
    assert_ne!(toggle_src, G102_SOURCE);
    let mask = Arc::new(AtomicU8::new(BIT_X2));
    let cancel = Arc::new(AtomicBool::new(false));
    let (mut host, state) = SharedHost::new(mask.clone(), cancel);
    let mask_for_sleep = mask.clone();
    let mut phase = 0u8;
    host.on_sleep = Some(Box::new(move |now| {
        if phase == 0 && now >= 50 {
            mask_for_sleep.fetch_and(!BIT_X2, Ordering::SeqCst); // 第一次松开 → armed
            phase = 1;
        } else if phase == 1 && now >= 200 {
            mask_for_sleep.fetch_or(BIT_X2, Ordering::SeqCst); // 再次按下 → 停止
            phase = 2;
        } else if phase == 2 && now >= 230 {
            mask_for_sleep.fetch_and(!BIT_X2, Ordering::SeqCst); // 松开以结束 while 等待
            phase = 3;
        }
    }));
    let mut engine =
        load_with_host(&toggle_src, RuntimeConfig::default(), host).expect("load toggle");
    engine.dispatch_event("PROFILE_ACTIVATED", 0).unwrap();
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 5)
        .expect("toggle run ok");
    let st = state.lock().unwrap();
    assert!(
        st.actions.len() < 70,
        "toggle 应在中途停止，实际 {} 动作",
        st.actions.len()
    );
    assert!(st.actions.len() >= 2);
    assert!(held_after(&st.actions).is_empty());
    assert!(
        st.logs
            .iter()
            .any(|l| l.contains("第") && l.contains("步停止")),
        "logs={:?}",
        st.logs
    );
}

#[test]
fn pcall_error_still_releases_held_inputs_and_logs() {
    let src = r#"
local held = false
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" then
    PressKey("e")
    held = true
    local ok, err = pcall(function() error("boom-error") end)
    OutputLogMessage("caught=%s ok=%s", tostring(err), tostring(ok))
    if held then
      ReleaseKey("e")
      held = false
    end
  end
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .expect("pcall caught error keeps running");
    let st = state.lock().unwrap();
    assert_eq!(
        st.actions,
        vec![
            Action::PressKey(KeyRef::named("E")),
            Action::ReleaseKey(KeyRef::named("E")),
        ]
    );
    assert!(
        st.logs
            .iter()
            .any(|l| l.contains("caught=") && l.contains("boom-error")),
        "logs={:?}",
        st.logs
    );
    assert!(held_after(&st.actions).is_empty());
}

#[test]
fn profile_deactivated_releases_held_inputs() {
    let src = r#"
local held = false
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" then
    PressMouseButton(1)
    PressKey("w")
    held = true
  elseif event == "PROFILE_DEACTIVATED" then
    if held then
      ReleaseMouseButton(1)
      ReleaseKey("w")
      held = false
    end
  end
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    engine.dispatch_event("MOUSE_BUTTON_PRESSED", 1).unwrap();
    assert!(!held_after(&state.lock().unwrap().actions).is_empty());
    engine.dispatch_event("PROFILE_DEACTIVATED", 0).unwrap();
    let st = state.lock().unwrap();
    assert!(
        held_after(&st.actions).is_empty(),
        "actions={:?}",
        st.actions.iter().map(Action::label).collect::<Vec<_>>()
    );
    assert_eq!(st.actions.len(), 4);
}

#[test]
fn sandbox_hides_dangerous_globals_and_exposes_safe_ones() {
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, _state) = SharedHost::new(mask, cancel);
    let engine =
        load_with_host("function OnEvent(e, a) end", RuntimeConfig::default(), host).expect("load");
    for forbidden in [
        "os",
        "io",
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
    ] {
        assert!(
            !engine.has_global(forbidden),
            "危险全局 `{forbidden}` 不得暴露"
        );
    }
    for safe in [
        "pcall",
        "xpcall",
        "error",
        "assert",
        "type",
        "tostring",
        "tonumber",
        "select",
        "pairs",
        "ipairs",
        "next",
        "unpack",
        "string",
        "table",
        "math",
        "OnEvent",
        "PressKey",
        "IsMouseButtonPressed",
        "Sleep",
        "OutputLogMessage",
        "CancelDefaultEvent",
    ] {
        assert!(engine.has_global(safe), "安全能力 `{safe}` 应可用");
    }
}

#[test]
fn sandbox_escape_attempts_error_without_side_effects() {
    let marker =
        std::env::temp_dir().join(format!("mb_lua_runtime_escape_{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let p = marker.to_string_lossy().replace('\\', "/");
    let cases = [
        format!("function OnEvent(e,a) os.execute(\"echo pwn > '{p}'\") end"),
        format!("function OnEvent(e,a) io.open('{p}', 'w') end"),
        "function OnEvent(e,a) require('socket') end".to_string(),
        "function OnEvent(e,a) loadstring(\"return 1\")() end".to_string(),
        format!("function OnEvent(e,a) dofile('{p}') end"),
    ];
    for src in cases {
        let mask = Arc::new(AtomicU8::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (host, _state) = SharedHost::new(mask, cancel);
        let mut engine = load_with_host(&src, RuntimeConfig::default(), host).expect("load");
        let err = engine
            .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
            .unwrap_err();
        assert_eq!(
            err.kind,
            RuntimeErrorKind::LuaError,
            "src={src} err={err:?}"
        );
        assert!(!marker.exists(), "禁止产生文件副作用：{src}");
    }
}

#[test]
fn infinite_loop_interrupted_by_cancel_within_milliseconds() {
    let src = "function OnEvent(e, a) while true do end end";
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (mut host, _state) = SharedHost::new(mask, cancel);
    host.cancel_after = Some(Instant::now() + Duration::from_millis(40));
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    let started = Instant::now();
    let err = engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(err.kind, RuntimeErrorKind::Cancelled, "{err:?}");
    assert!(
        elapsed < Duration::from_millis(1000),
        "取消中断过慢：{elapsed:?}"
    );
}

#[test]
fn infinite_loop_interrupted_by_time_limit() {
    let src = "function OnEvent(e, a) while true do end end";
    let cfg = RuntimeConfig {
        max_event_duration_ms: 60,
        ..RuntimeConfig::default()
    };
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, _state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, cfg, host).expect("load");
    let started = Instant::now();
    let err = engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(err.kind, RuntimeErrorKind::TimeLimit, "{err:?}");
    assert!(
        elapsed >= Duration::from_millis(40),
        "不应过早触发：{elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_millis(2000),
        "超时中断过慢：{elapsed:?}"
    );
}

#[test]
fn memory_bomb_triggers_memory_limit_error() {
    let src = r#"
function OnEvent(e, a)
  local s = "xxxxxxxxxxxxxxxx"
  while true do
    s = s .. s
  end
end
"#;
    let cfg = RuntimeConfig {
        memory_limit_bytes: 4 * 1024 * 1024,
        ..RuntimeConfig::default()
    };
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, _state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, cfg, host).expect("load");
    let err = engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .unwrap_err();
    assert_eq!(
        err.kind,
        RuntimeErrorKind::MemoryLimit,
        "真实内存炸弹应返回 MemoryLimit 而不是崩溃/普通 Lua 错误：{err:?}"
    );
    assert!(
        err.message.to_ascii_lowercase().contains("memory") || err.message.contains("内存"),
        "错误信息应说明内存上限：{err:?}"
    );
}

#[test]
fn unsupported_api_reports_explicit_error_and_fatal_state() {
    let src = "function OnEvent(e, a) PlayMacro(\"x\") end";
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    let err = engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .unwrap_err();
    assert_eq!(err.kind, RuntimeErrorKind::LuaError);
    assert!(err.message.contains("PlayMacro"), "{err:?}");
    let st = state.lock().unwrap();
    assert!(st.fatal.as_deref().unwrap_or("").contains("PlayMacro"));
    assert!(st.logs.iter().any(|l| l.contains("PlayMacro")));
    assert_eq!(
        scan_unsupported_api_mentions("PlayMacro('x'); SetBacklightColor(1,2,3)"),
        vec!["PlayMacro", "SetBacklightColor"]
    );
}

#[test]
fn ghub_button_numbering_anti_confusion() {
    let src = r#"
function OnEvent(e, a)
  if e == "MOUSE_BUTTON_PRESSED" and a == 4 then
    PressMouseButton(2)
    ReleaseMouseButton(2)
    PressMouseButton(3)
    ReleaseMouseButton(3)
    PressAndReleaseMouseButton(2)
    IsMouseButtonPressed(1)
    IsMouseButtonPressed(2)
    IsMouseButtonPressed(3)
    IsMouseButtonPressed(4)
    IsMouseButtonPressed(5)
  end
end
"#;
    let mask = Arc::new(AtomicU8::new(
        BIT_LEFT | BIT_MIDDLE | BIT_RIGHT | BIT_X1 | BIT_X2,
    ));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    engine.dispatch_event("MOUSE_BUTTON_PRESSED", 4).unwrap();
    let st = state.lock().unwrap();
    // 动作编号：1左/2中/3右/4X1/5X2（PressMouseButton(2)=中键、PressMouseButton(3)=右键）
    assert_eq!(
        st.actions,
        vec![
            Action::PressMouse(MacroMouseButton::Middle),
            Action::ReleaseMouse(MacroMouseButton::Middle),
            Action::PressMouse(MacroMouseButton::Right),
            Action::ReleaseMouse(MacroMouseButton::Right),
            Action::TapMouse(MacroMouseButton::Middle),
        ]
    );
    // IsMouseButtonPressed：1左/2右/3中/4X1/5X2（事件 arg 语义，2/3 与动作编号相反）
    assert_eq!(
        st.queries,
        vec![
            MacroMouseButton::Left,
            MacroMouseButton::Right,
            MacroMouseButton::Middle,
            MacroMouseButton::X1,
            MacroMouseButton::X2,
        ]
    );
}

#[test]
fn sleep_validation_get_running_time_and_log_formatting() {
    let bad_scripts = [
        "function OnEvent(e,a) Sleep('x') end",
        "function OnEvent(e,a) Sleep(-1) end",
        "function OnEvent(e,a) Sleep(600001) end",
        "function OnEvent(e,a) Sleep(1.5) end",
    ];
    for src in bad_scripts {
        let mask = Arc::new(AtomicU8::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (host, _state) = SharedHost::new(mask, cancel);
        let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
        let err = engine
            .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
            .unwrap_err();
        assert_eq!(
            err.kind,
            RuntimeErrorKind::LuaError,
            "src={src} err={err:?}"
        );
    }

    let src = r#"
function OnEvent(e, a)
  local t0 = GetRunningTime()
  Sleep(100)
  local t1 = GetRunningTime()
  OutputLogMessage("dt=%d fmt=%s-%d", t1 - t0, "x", 42)
  Sleep(0)
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .expect("ok");
    let st = state.lock().unwrap();
    assert!(
        st.logs.iter().any(|l| l == "dt=100 fmt=x-42"),
        "logs={:?}",
        st.logs
    );
    assert_eq!(st.explicit_sleep_ms, 100);
}

#[test]
fn load_rejects_missing_onevent_and_bad_syntax_and_long_line() {
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, _s) = SharedHost::new(mask.clone(), cancel.clone());
    let err = match load_with_host("local x = 1", RuntimeConfig::default(), host) {
        Ok(_) => panic!("missing OnEvent must fail"),
        Err(e) => e,
    };
    assert_eq!(err.kind, RuntimeErrorKind::LoadError);
    assert!(err.message.contains("OnEvent"), "{err:?}");

    let (host, _s) = SharedHost::new(mask.clone(), cancel.clone());
    let err = match load_with_host(
        "function OnEvent(e, a) if then end",
        RuntimeConfig::default(),
        host,
    ) {
        Ok(_) => panic!("syntax error must fail"),
        Err(e) => e,
    };
    assert_eq!(err.kind, RuntimeErrorKind::LoadError);

    let long_line = format!("-- {}\nfunction OnEvent(e,a) end", "x".repeat(40 * 1024));
    let (host, _s) = SharedHost::new(mask, cancel);
    let err = match load_with_host(&long_line, RuntimeConfig::default(), host) {
        Ok(_) => panic!("line too long must fail"),
        Err(e) => e,
    };
    assert_eq!(err.kind, RuntimeErrorKind::LoadError);
    assert!(
        err.message.contains("32 KiB") || err.message.contains("单行"),
        "{err:?}"
    );
}

#[test]
fn numeric_scancode_key_argument_and_uppercase_string_key() {
    let src = r#"
function OnEvent(e, a)
  PressKey(30)
  ReleaseKey(30)
  PressAndReleaseKey("E")
  PressAndReleaseKey("num1")
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    engine.dispatch_event("MOUSE_BUTTON_PRESSED", 4).unwrap();
    let st = state.lock().unwrap();
    assert_eq!(
        st.actions,
        vec![
            Action::PressKey(KeyRef::named("A")),
            Action::ReleaseKey(KeyRef::named("A")),
            Action::TapKey(KeyRef::named("E")),
            Action::TapKey(KeyRef::named("NUM1")),
        ]
    );
}

// ===== 阶段 0 验收修复（P0-1）：顶层 hook、pcall/xpcall 防逃逸、内存上限、不支持 API =====

/// 最小可跨线程宿主：只提供可被外部线程置位的取消标志（验证顶层与事件循环可被真实取消）。
struct CancelHost {
    cancel: Arc<AtomicBool>,
}

impl RuntimeHost for CancelHost {
    fn press_key(&mut self, _key: KeyRef) -> Result<(), RuntimeAbort> {
        Ok(())
    }
    fn release_key(&mut self, _key: KeyRef) -> Result<(), RuntimeAbort> {
        Ok(())
    }
    fn tap_key(&mut self, _key: KeyRef) -> Result<(), RuntimeAbort> {
        Ok(())
    }
    fn press_mouse(&mut self, _button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        Ok(())
    }
    fn release_mouse(&mut self, _button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        Ok(())
    }
    fn tap_mouse(&mut self, _button: MacroMouseButton) -> Result<(), RuntimeAbort> {
        Ok(())
    }
    fn sleep_ms(&mut self, _ms: u32) -> Result<(), RuntimeAbort> {
        if self.is_cancelled() {
            Err(RuntimeAbort::Cancelled)
        } else {
            Ok(())
        }
    }
    fn is_mouse_button_pressed(&mut self, _button: MacroMouseButton) -> bool {
        false
    }
    fn now_ms(&mut self) -> u64 {
        0
    }
    fn output_log(&mut self, _message: &str) {}
    fn unsupported_api(&mut self, name: &str) -> Result<(), RuntimeAbort> {
        Err(RuntimeAbort::HostError(format!(
            "不支持的 G HUB API：{name}（沙箱白名单之外，已停止脚本）"
        )))
    }
    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    fn fatal_error(&self) -> Option<String> {
        None
    }
}

/// 在独立线程中执行 `f` 并在主线程等待结果；若超过 `wait_ms` 未返回则判定超时失败。
fn run_in_thread_with_cancel<T, F>(
    wait_ms: u64,
    f: F,
) -> (Result<T, RuntimeErrorKind>, Option<Duration>)
where
    T: Send + 'static,
    F: FnOnce(Arc<AtomicBool>) -> Result<T, ghub_lua_runtime::RuntimeError> + Send + 'static,
{
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel_thread = cancel.clone();
    let handle = std::thread::spawn(move || {
        let result = f(cancel_thread);
        let _ = tx.send(result.map_err(|e| e.kind));
    });
    std::thread::sleep(Duration::from_millis(80));
    let started = Instant::now();
    cancel.store(true, Ordering::SeqCst);
    let outcome = rx.recv_timeout(Duration::from_millis(wait_ms));
    match outcome {
        Ok(kind) => {
            let elapsed = started.elapsed();
            let _ = handle.join();
            (kind, Some(elapsed))
        }
        Err(_) => (Err(RuntimeErrorKind::LuaError), None),
    }
}

#[test]
fn top_level_infinite_loop_is_cancelled_or_times_out_before_hook_runs() {
    // 取消：顶层 `while true do end` 必须在置位取消后毫秒级退出（先安装 hook 再执行顶层）。
    let (result, elapsed) = run_in_thread_with_cancel::<(), _>(1_000, |cancel| {
        let host = CancelHost { cancel };
        RuntimeEngine::load(
            "while true do end\nfunction OnEvent(e, a) end",
            RuntimeConfig::default(),
            Box::new(host),
        )
        .map(|_| ())
    });
    assert_eq!(result, Err(RuntimeErrorKind::Cancelled));
    let elapsed = elapsed.expect("顶层死循环必须在取消后及时退出，不得无限空转");
    assert!(
        elapsed < Duration::from_millis(500),
        "取消耗时过长：{elapsed:?}"
    );

    // 超时：复用 max_event_duration_ms 作为顶层加载时限。
    let cancel = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let err = RuntimeEngine::load(
        "while true do end\nfunction OnEvent(e, a) end",
        RuntimeConfig {
            max_event_duration_ms: 120,
            ..RuntimeConfig::default()
        },
        Box::new(CancelHost { cancel }),
    )
    .err()
    .expect("顶层死循环必须超时");
    assert_eq!(err.kind, RuntimeErrorKind::TimeLimit, "{err:?}");
    assert!(
        started.elapsed() < Duration::from_millis(2_000),
        "顶层超时耗时过长：{:?}",
        started.elapsed()
    );

    // 顶层正常定义函数与表仍正常加载。
    let cancel = Arc::new(AtomicBool::new(false));
    let src = r#"
local T = { 1, 2, 3, name = "ok" }
local function helper(x) return x + 1 end
function OnEvent(event, arg)
  if helper(1) == 2 then end
end
"#;
    let engine = RuntimeEngine::load(
        src,
        RuntimeConfig::default(),
        Box::new(CancelHost { cancel }),
    )
    .expect("顶层正常脚本应正常加载");
    assert!(engine.has_global("OnEvent"));
}

#[test]
fn pcall_and_xpcall_cannot_swallow_cancel_time_limit_or_memory_limit() {
    let pcall_loop = r#"
function OnEvent(event, arg)
  while true do
    pcall(function() while true do end end)
  end
end
"#;
    let xpcall_loop = r#"
function OnEvent(event, arg)
  while true do
    xpcall(function() while true do end end, function() return "caught" end)
  end
end
"#;

    // 1) pcall 死循环：取消后 <= 500ms 退出并报告 Cancelled。
    for src in [pcall_loop, xpcall_loop] {
        let (result, elapsed) = run_in_thread_with_cancel::<(), _>(1_000, move |cancel| {
            let mut engine = RuntimeEngine::load(
                src,
                RuntimeConfig::default(),
                Box::new(CancelHost {
                    cancel: cancel.clone(),
                }),
            )
            .map_err(|_| ghub_lua_runtime::RuntimeError {
                kind: RuntimeErrorKind::LoadError,
                message: "load failed".to_string(),
            })?;
            engine
                .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
                .map_err(|e| ghub_lua_runtime::RuntimeError {
                    kind: e.kind,
                    message: e.message,
                })
        });
        assert_eq!(
            result,
            Err(RuntimeErrorKind::Cancelled),
            "pcall/xpcall 循环必须无法吞掉取消信号"
        );
        let elapsed = elapsed.expect("取消后必须及时退出");
        assert!(
            elapsed < Duration::from_millis(500),
            "取消耗时：{elapsed:?}"
        );

        // 2) 超时：同样必须退出并报告 TimeLimit。
        let cancel = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let mut engine = RuntimeEngine::load(
            src,
            RuntimeConfig {
                max_event_duration_ms: 150,
                ..RuntimeConfig::default()
            },
            Box::new(CancelHost { cancel }),
        )
        .expect("load");
        let err = engine
            .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
            .expect_err("pcall/xpcall 循环必须超时");
        assert_eq!(err.kind, RuntimeErrorKind::TimeLimit, "{err:?}");
        assert!(
            started.elapsed() < Duration::from_millis(2_000),
            "超时退出耗时过长：{:?}",
            started.elapsed()
        );
    }
}

#[test]
fn normal_pcall_and_xpcall_semantics_are_preserved() {
    let src = r#"
function OnEvent(event, arg)
  local ok1, err1 = pcall(function() error("boom", 0) end)
  assert(ok1 == false and err1 == "boom", "pcall error mismatch")
  local ok2, v2, v3 = pcall(function() return 1, 2 end)
  assert(ok2 == true and v2 == 1 and v3 == 2, "pcall multi return mismatch")
  local ok3, n1, n2 = pcall(function() return nil, 5 end)
  assert(ok3 == true and n1 == nil and n2 == 5, "pcall nil return mismatch")
  local ok4, h4 = xpcall(function() error("x", 0) end, function(err) return "caught:" .. tostring(err) end)
  assert(ok4 == false and h4 == "caught:x", "xpcall handler mismatch")
  local ok5, r5 = xpcall(function() return "ok" end, function() return "nope" end)
  assert(ok5 == true and r5 == "ok", "xpcall success mismatch")
  local ok6, e6 = pcall(function() error({ code = 7 }) end)
  assert(ok6 == false and type(e6) == "table" and e6.code == 7, "pcall table error mismatch")
  local ok7 = pcall(function() return end)
  assert(ok7 == true, "pcall empty return mismatch")
  OutputLogMessage("pcall-semantics-ok")
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .expect("正常 pcall/xpcall 语义必须保持");
    let st = state.lock().unwrap();
    assert!(
        st.logs.iter().any(|l| l == "pcall-semantics-ok"),
        "logs={:?}",
        st.logs
    );
}

#[test]
fn memory_bomb_wrapped_in_pcall_or_xpcall_terminates_with_memory_limit() {
    let table_bomb = r#"
function OnEvent(event, arg)
  while true do
    pcall(function()
      local t = {}
      for i = 1, 5000000 do t[i] = i end
    end)
  end
end
"#;
    let string_bomb_xpcall = r#"
function OnEvent(event, arg)
  while true do
    xpcall(function()
      local s = string.rep("x", 50000000)
    end, function() return "caught" end)
  end
end
"#;
    for src in [table_bomb, string_bomb_xpcall] {
        let mask = Arc::new(AtomicU8::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (host, state) = SharedHost::new(mask, cancel);
        let mut engine = load_with_host(
            src,
            RuntimeConfig {
                memory_limit_bytes: 4 * 1024 * 1024,
                max_event_duration_ms: 3_000,
                ..RuntimeConfig::default()
            },
            host,
        )
        .expect("load");
        let started = Instant::now();
        let err = engine
            .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
            .expect_err("内存炸弹被 pcall/xpcall 包裹时也必须终止会话");
        assert_eq!(err.kind, RuntimeErrorKind::MemoryLimit, "{err:?}");
        assert!(
            started.elapsed() < Duration::from_millis(2_500),
            "内存炸弹应因内存上限而非超时终止：{:?}",
            started.elapsed()
        );
        assert!(state.lock().unwrap().fatal.is_none());
    }
}

#[test]
fn unsupported_api_cannot_be_swallowed_by_pcall_and_lists_are_single_source() {
    let src = r#"
function OnEvent(event, arg)
  while true do
    pcall(function() CancelDefaultEvent() end)
  end
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    let err = engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .expect_err("CancelDefaultEvent 在运行时沙箱中必须按不支持 API 报错");
    assert_eq!(err.kind, RuntimeErrorKind::LuaError, "{err:?}");
    assert!(err.message.contains("CancelDefaultEvent"), "{err:?}");
    assert!(state.lock().unwrap().fatal.is_some());

    let mentions = scan_unsupported_api_mentions(
        "EnablePrimaryMouseButtonEvents(true) CancelDefaultEvent() PlayMacro('x')",
    );
    assert!(mentions.contains(&"EnablePrimaryMouseButtonEvents"));
    assert!(mentions.contains(&"CancelDefaultEvent"));
    assert!(mentions.contains(&"PlayMacro"));
}

// ===== 复核修复（P2.1）：收紧内存上限判定，普通错误文本不再误判 =====

#[test]
fn top_level_pcall_and_xpcall_memory_like_errors_are_not_memory_limit() {
    // 顶层 pcall/xpcall 捕获“形似内存错误”的普通脚本错误后必须继续加载，不升级为 MemoryLimit。
    let src = r#"
local ok, err = pcall(function() error("not enough memory") end)
assert(ok == false)
assert(string.find(err, "not enough memory", 1, true) ~= nil)
local ok2, res2 = xpcall(function() error("memory allocation failed") end, function(e)
  return "handled:" .. tostring(e)
end)
assert(ok2 == false and string.find(res2, "handled:", 1, true) == 1)
function OnEvent(event, arg)
  if event == "MOUSE_BUTTON_PRESSED" then
    PressAndReleaseKey("a")
  end
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host)
        .expect("普通 pcall 错误文本不得导致加载失败或 MemoryLimit");
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .expect("顶层 pcall 之后 OnEvent 应正常执行");
    let st = state.lock().unwrap();
    assert_eq!(st.actions, vec![Action::TapKey(KeyRef::named("A"))]);
    assert!(st.fatal.is_none());
}

#[test]
fn on_event_pcall_and_xpcall_memory_like_errors_keep_running() {
    // OnEvent 内 pcall/xpcall 捕获普通错误文本（含 "not enough memory"）返回 false/处理器结果，
    // 脚本必须继续执行并产生后续动作，错误不得升级为 MemoryLimit 终止会话。
    let src = r#"
function OnEvent(event, arg)
  if event ~= "MOUSE_BUTTON_PRESSED" then
    return
  end
  local ok, err = pcall(function() error("not enough memory") end)
  assert(ok == false)
  assert(string.find(err, "not enough memory", 1, true) ~= nil)
  local ok2, h2 = xpcall(function() error("not enough memory") end, function()
    return "caught"
  end)
  assert(ok2 == false and h2 == "caught")
  local ok3, h3 = xpcall(function() error("memory allocation error") end, function(e)
    return "handler:" .. tostring(e)
  end)
  assert(ok3 == false and string.find(h3, "handler:", 1, true) == 1)
  local ok4, err4 = pcall(function() error("memory allocation") end)
  assert(ok4 == false and string.find(err4, "memory allocation", 1, true) ~= nil)
  PressAndReleaseKey("b")
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(src, RuntimeConfig::default(), host).expect("load");
    let started = Instant::now();
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .expect("普通 pcall/xpcall 错误必须按 LuaError 语义被捕获，不得判 MemoryLimit");
    assert!(
        started.elapsed() < Duration::from_millis(1_000),
        "应为正常返回而非等待超时"
    );
    let st = state.lock().unwrap();
    assert_eq!(st.actions, vec![Action::TapKey(KeyRef::named("B"))]);
    assert!(st.fatal.is_none());
}

#[test]
fn high_memory_usage_ordinary_pcall_error_is_not_misclassified() {
    // 先占用约 72% 内存上限（旧实现 >=90% 阈值/泛化文本都可能误判），再 pcall 普通错误：
    // 必须正常捕获并继续执行，不得升级为 MemoryLimit。
    let src = r#"
resident = nil
function OnEvent(event, arg)
  if event ~= "MOUSE_BUTTON_PRESSED" then
    return
  end
  if resident == nil then
    -- 用小块常驻字符串累计占用约 3.5 MiB / 4 MiB（约 84% 上限）；单次 string.rep 3 MB 会因 Lua 缓冲区翻倍临时内存而先触发真实分配失败。
    resident = {}
    for i = 1, 3500 do
      resident[i] = string.rep("x", 1000)
    end
  end
  local ok, err = pcall(function() error("ordinary failure at high memory") end)
  assert(ok == false and string.find(err, "ordinary failure", 1, true) ~= nil)
  local ok2, err2 = pcall(function() error("not enough memory") end)
  assert(ok2 == false and string.find(err2, "not enough memory", 1, true) ~= nil)
  local ok3, h3 = xpcall(function() error("not enough memory") end, function() return "caught" end)
  assert(ok3 == false and h3 == "caught")
  PressAndReleaseKey("c")
end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, state) = SharedHost::new(mask, cancel);
    let mut engine = load_with_host(
        src,
        RuntimeConfig {
            memory_limit_bytes: 4 * 1024 * 1024,
            ..RuntimeConfig::default()
        },
        host,
    )
    .expect("load");
    engine
        .dispatch_event("MOUSE_BUTTON_PRESSED", 4)
        .expect("高内存占用下的普通 pcall 错误不得被误判为 MemoryLimit");
    let st = state.lock().unwrap();
    assert_eq!(st.actions, vec![Action::TapKey(KeyRef::named("C"))]);
    assert!(st.fatal.is_none());
}

#[test]
fn top_level_real_memory_bomb_maps_to_memory_limit_like_dispatch() {
    // 顶层真实内存耗尽（无 pcall 直接由 mlua 返回 MemoryError）必须映射为 MemoryLimit。
    let direct = r#"
local s = "xxxxxxxxxxxxxxxx"
while true do
  s = s .. s
end
function OnEvent(event, arg) end
"#;
    let mask = Arc::new(AtomicU8::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (host, _state) = SharedHost::new(mask.clone(), cancel.clone());
    let err = match load_with_host(
        direct,
        RuntimeConfig {
            memory_limit_bytes: 4 * 1024 * 1024,
            ..RuntimeConfig::default()
        },
        host,
    ) {
        Ok(_) => panic!("顶层内存炸弹必须加载失败"),
        Err(e) => e,
    };
    assert_eq!(err.kind, RuntimeErrorKind::MemoryLimit, "{err:?}");

    // 顶层被 pcall 包裹的真实内存炸弹（宿主识别 LUA_ERRMEM 错误对象后重抛哨兵）同样映射为 MemoryLimit，
    // 与 dispatch_event 路径一致，不得退化为 LoadError。
    let wrapped = r#"
pcall(function()
  local t = {}
  for i = 1, 5000000 do
    t[i] = i
  end
end)
function OnEvent(event, arg) end
"#;
    let (host, _state) = SharedHost::new(mask, cancel);
    let err = match load_with_host(
        wrapped,
        RuntimeConfig {
            memory_limit_bytes: 4 * 1024 * 1024,
            ..RuntimeConfig::default()
        },
        host,
    ) {
        Ok(_) => panic!("顶层 pcall 包裹的内存炸弹必须加载失败"),
        Err(e) => e,
    };
    assert_eq!(err.kind, RuntimeErrorKind::MemoryLimit, "{err:?}");
}
