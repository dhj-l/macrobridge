#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use core_types::keys::{key_info_by_name, key_info_by_vk};
use core_types::{
    AppSettings, Binding, CompiledProgram, EngineControlCommand, EngineNotification, HookEvent,
    IrNode, IrProgram, KeyRef, LogLevel, MacroMouseButton, PhysicalMouseButton, PlaybackMode,
    Profile, RetriggerPolicy, RunOutcome, RuntimeRoutingTable, TriggerSpec,
};
pub use core_types::{Clock, MacroEngine};
use engine::test_support::{MockClock, MockInputSink};
use engine::EngineCore;

pub fn compile(root: IrNode) -> Arc<CompiledProgram> {
    CompiledProgram::compile(IrProgram::new(root)).expect("valid test IR")
}

pub fn seq(steps: Vec<IrNode>) -> IrNode {
    IrNode::Sequence { steps }
}

pub fn named(name: &str) -> KeyRef {
    KeyRef::named(name)
}

pub fn kd(name: &str) -> IrNode {
    IrNode::KeyDown { key: named(name) }
}

pub fn ku(name: &str) -> IrNode {
    IrNode::KeyUp { key: named(name) }
}

pub fn md(button: MacroMouseButton) -> IrNode {
    IrNode::MouseDown { button }
}

pub fn mu(button: MacroMouseButton) -> IrNode {
    IrNode::MouseUp { button }
}

pub fn delay(ms: u32) -> IrNode {
    IrNode::DelayMs { ms }
}

pub fn mouse_binding(
    id: &str,
    button: PhysicalMouseButton,
    mode: PlaybackMode,
    macro_id: &str,
) -> Binding {
    let mut b = Binding::new(id, TriggerSpec::mouse(button), mode);
    b.macro_id = Some(macro_id.to_string());
    b
}

#[allow(clippy::too_many_arguments)]
pub fn key_binding(
    id: &str,
    key_name: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    mode: PlaybackMode,
    macro_id: &str,
) -> Binding {
    Binding {
        id: id.to_string(),
        trigger: TriggerSpec::KeyboardHotkey {
            ctrl,
            alt,
            shift,
            win,
            key: named(key_name),
        },
        mode,
        block_original: false,
        retrigger_policy: RetriggerPolicy::IgnoreIfRunning,
        repeat_interval_ms: 10,
        interval_includes_body_delay: true,
        macro_id: Some(macro_id.to_string()),
        on_press_macro_id: None,
        on_release_macro_id: None,
    }
}

pub fn pair_binding(
    id: &str,
    button: PhysicalMouseButton,
    on_press: Option<&str>,
    on_release: Option<&str>,
) -> Binding {
    Binding {
        id: id.to_string(),
        trigger: TriggerSpec::mouse(button),
        mode: PlaybackMode::PressReleasePair,
        block_original: true,
        retrigger_policy: RetriggerPolicy::IgnoreIfRunning,
        repeat_interval_ms: 10,
        interval_includes_body_delay: true,
        macro_id: None,
        on_press_macro_id: on_press.map(str::to_string),
        on_release_macro_id: on_release.map(str::to_string),
    }
}

pub fn profile(id: &str, bindings: Vec<Binding>) -> Profile {
    Profile {
        id: id.to_string(),
        name: format!("Profile {id}"),
        notes: String::new(),
        order: 0,
        bindings,
        created_at: "2026-12-29T00:00:00Z".to_string(),
        updated_at: "2026-12-29T00:00:00Z".to_string(),
        auto_switch_rule: core_types::ProfileAutoSwitchRule::default(),
        layers: Vec::new(),
    }
}

pub struct Harness {
    pub engine: EngineCore,
    pub clock: MockClock,
    pub sink: MockInputSink,
    pub notes: Vec<EngineNotification>,
    pub compiled: HashMap<String, Arc<CompiledProgram>>,
    pub names: HashMap<String, String>,
}

impl Harness {
    pub fn new(
        programs: Vec<(&str, IrNode)>,
        profiles: Vec<Profile>,
        active_id: &str,
        settings: AppSettings,
        master: bool,
        seed: u64,
    ) -> Self {
        let mut compiled = HashMap::new();
        let mut names = HashMap::new();
        for (id, root) in programs {
            compiled.insert(id.to_string(), compile(root));
            names.insert(id.to_string(), id.to_string());
        }
        let p = profiles
            .iter()
            .find(|p| p.id == active_id)
            .expect("active profile exists");
        let ignore_third = settings.ignore_third_party_injected_triggers;
        let (routing, _) =
            RuntimeRoutingTable::from_profile(p, &compiled, &names, 1, master, ignore_third);
        let clock = MockClock::from_millis(0);
        let sink = MockInputSink::new();
        let engine = EngineCore::new(
            clock.as_clock_arc(),
            Box::new(sink.clone()),
            Arc::new(routing),
            settings,
            master,
            seed,
        );
        Self {
            engine,
            clock,
            sink,
            notes: Vec::new(),
            compiled,
            names,
        }
    }

    pub fn simple(programs: Vec<(&str, IrNode)>, bindings: Vec<Binding>) -> Self {
        Self::new(
            programs,
            vec![profile("p1", bindings)],
            "p1",
            AppSettings::default(),
            true,
            42,
        )
    }

    pub fn tick(&mut self) {
        self.engine.tick(&mut self.notes);
    }

    pub fn advance_ms(&mut self, ms: u64) {
        self.clock.advance_ms(ms);
        self.tick();
    }

    pub fn control(&mut self, cmd: EngineControlCommand) {
        self.engine.handle_control(cmd, &mut self.notes);
        self.tick();
    }

    pub fn hook(&mut self, ev: HookEvent) {
        self.engine.handle_hook_event(&ev, &mut self.notes);
        self.tick();
    }

    pub fn mouse(&mut self, button: PhysicalMouseButton, down: bool) {
        let ev = HookEvent::mouse_button(button, down, false, false, self.clock.now_micros());
        self.hook(ev);
    }

    pub fn key(&mut self, vk: u16, down: bool) {
        self.key_flags(vk, down, false, false);
    }

    pub fn key_flags(&mut self, vk: u16, down: bool, injected: bool, self_injected: bool) {
        let info = key_info_by_vk(vk);
        let scan = info.map(|k| k.scan_code).unwrap_or(0);
        let ext = info.map(|k| k.extended).unwrap_or(false);
        let ev = HookEvent::keyboard(
            vk,
            scan,
            down,
            ext,
            injected,
            self_injected,
            self.clock.now_micros(),
        );
        self.hook(ev);
    }

    pub fn build_routing(&self, p: &Profile, generation: u64) -> Arc<RuntimeRoutingTable> {
        let (routing, _) = RuntimeRoutingTable::from_profile(
            p,
            &self.compiled,
            &self.names,
            generation,
            true,
            false,
        );
        Arc::new(routing)
    }

    pub fn log_codes(&self) -> Vec<String> {
        self.notes
            .iter()
            .filter_map(|n| match n {
                EngineNotification::Log { code, .. } => code.clone(),
                _ => None,
            })
            .collect()
    }

    pub fn has_log(&self, code: &str) -> bool {
        self.log_codes().iter().any(|c| c == code)
    }

    pub fn log_count(&self, code: &str) -> usize {
        self.log_codes()
            .iter()
            .filter(|c| c.as_str() == code)
            .count()
    }

    pub fn warning_messages(&self) -> Vec<&str> {
        self.notes
            .iter()
            .filter_map(|n| match n {
                EngineNotification::Log {
                    level: LogLevel::Warning,
                    message,
                    ..
                } => Some(message.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn error_messages(&self) -> Vec<&str> {
        self.notes
            .iter()
            .filter_map(|n| match n {
                EngineNotification::Log {
                    level: LogLevel::Error,
                    message,
                    ..
                } => Some(message.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn outcomes(&self) -> Vec<RunOutcome> {
        self.notes
            .iter()
            .filter_map(|n| match n {
                EngineNotification::MacroRunFinished { summary } => Some(summary.outcome),
                _ => None,
            })
            .collect()
    }

    pub fn held_key_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .engine
            .held_inputs()
            .keys
            .iter()
            .map(core_types::display_key)
            .collect();
        names.sort();
        names
    }

    pub fn actions(&self) -> Vec<core_types::InputAction> {
        self.sink.all_actions()
    }
}

pub fn vk_of(name: &str) -> u16 {
    key_info_by_name(name).map(|k| k.vk).unwrap_or(0)
}
