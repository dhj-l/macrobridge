//! 阶段 5 性能基准：`CompiledProgram` 编译与引擎解释器/调度吞吐（PRD 18.1）。
//!
//! 运行：`cargo bench -p engine --bench interpreter`

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use core_types::{
    AppSettings, BackendCapabilities, BackendError, Binding, Clock, CompiledProgram,
    EngineNotification, HookEvent, InputAction, InputSink, IrNode, IrProgram, KeyRef, MacroEngine,
    PhysicalMouseButton, PlaybackMode, Profile, RetriggerPolicy, RuntimeRoutingTable, SendMeta,
    TriggerSpec,
};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use engine::test_support::MockClock;
use engine::EngineCore;

/// 只计数不存储动作的轻量 Sink：避免基准自身的内存分配/拷贝干扰解释器吞吐测量。
#[derive(Clone, Default)]
struct CountingSink {
    batches: Arc<AtomicU64>,
    actions: Arc<AtomicU64>,
}

impl CountingSink {
    fn action_count(&self) -> u64 {
        self.actions.load(Ordering::Relaxed)
    }
}

impl InputSink for CountingSink {
    fn send_batch(&mut self, actions: &[InputAction], _meta: SendMeta) -> Result<(), BackendError> {
        self.batches.fetch_add(1, Ordering::Relaxed);
        self.actions
            .fetch_add(actions.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }
}

fn seq(steps: Vec<IrNode>) -> IrNode {
    IrNode::Sequence { steps }
}

fn kd(name: &str) -> IrNode {
    IrNode::KeyDown {
        key: KeyRef::named(name),
    }
}

fn ku(name: &str) -> IrNode {
    IrNode::KeyUp {
        key: KeyRef::named(name),
    }
}

/// 500 节点线性宏（250 组 A 按下/松开）。
fn program_500_nodes() -> IrNode {
    let mut steps = Vec::with_capacity(500);
    for _ in 0..250 {
        steps.push(kd("A"));
        steps.push(ku("A"));
    }
    seq(steps)
}

fn build_engine(compiled: Arc<CompiledProgram>) -> (EngineCore, MockClock, CountingSink) {
    let mut binding = Binding::new(
        "b-x1",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::OnPress,
    );
    binding.macro_id = Some("m1".to_string());
    binding.block_original = true;
    binding.retrigger_policy = RetriggerPolicy::IgnoreIfRunning;
    let profile = Profile {
        id: "p1".to_string(),
        name: "基准方案".to_string(),
        notes: String::new(),
        order: 0,
        bindings: vec![binding],
        created_at: "2026-12-30T00:00:00Z".to_string(),
        updated_at: "2026-12-30T00:00:00Z".to_string(),
        auto_switch_rule: Default::default(),
        layers: Vec::new(),
    };
    let mut compiled_map: HashMap<String, Arc<CompiledProgram>> = HashMap::new();
    compiled_map.insert("m1".to_string(), compiled);
    let mut names: HashMap<String, String> = HashMap::new();
    names.insert("m1".to_string(), "宏1".to_string());
    let (routing, warnings) =
        RuntimeRoutingTable::from_profile(&profile, &compiled_map, &names, 1, true, false);
    assert!(warnings.is_empty(), "{warnings:?}");
    let clock = MockClock::from_millis(0);
    let sink = CountingSink::default();
    let settings = AppSettings {
        // 基准中提高速率上限，避免令牌桶限流干扰纯解释器吞吐测量。
        max_input_events_per_second: 1_000_000,
        ..AppSettings::default()
    };
    let engine = EngineCore::new(
        clock.as_clock_arc(),
        Box::new(sink.clone()),
        Arc::new(routing),
        settings,
        true,
        42,
    );
    (engine, clock, sink)
}

fn run_once(engine: &mut EngineCore, clock: &MockClock, notes: &mut Vec<EngineNotification>) {
    clock.advance_ms(1);
    let down = HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        clock.now_micros(),
    );
    engine.handle_hook_event(&down, notes);
    for _ in 0..8 {
        engine.tick(notes);
        if engine.running_tasks().is_empty() {
            break;
        }
    }
    let up = HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        clock.now_micros(),
    );
    engine.handle_hook_event(&up, notes);
    engine.tick(notes);
}

fn bench_compile_and_run(c: &mut Criterion) {
    let root = program_500_nodes();
    let compiled = CompiledProgram::compile(IrProgram::new(root.clone())).expect("valid bench IR");

    let mut group = c.benchmark_group("engine");
    group.bench_function("compile_program_500_nodes", |b| {
        b.iter(|| {
            let program = CompiledProgram::compile(IrProgram::new(black_box(root.clone())))
                .expect("valid bench IR");
            black_box(program);
        });
    });

    let (mut engine, clock, sink) = build_engine(compiled);
    let mut notes: Vec<EngineNotification> = Vec::with_capacity(64);
    // 预热一次并确认 500 节点宏完整派发 500 个动作。
    run_once(&mut engine, &clock, &mut notes);
    assert_eq!(sink.action_count(), 500, "500 节点宏应派发 500 个动作");
    group.bench_function("run_onpress_500_node_macro", |b| {
        b.iter(|| {
            run_once(&mut engine, &clock, &mut notes);
            black_box(notes.len());
        });
    });
    group.finish();
}

criterion_group!(benches, bench_compile_and_run);
criterion_main!(benches);
