//! 阶段 5 端到端/核心性能探针（PRD 18.1）：在单进程中真实运行并输出 JSON 指标行。
//!
//! 运行：`cargo run --release -p app-service --example mvp_perf_probe`
//!
//! 说明：
//! - 使用 `QpcClock` + `MockInputSink`/时间戳 Sink + `enable_os_hooks=false`，不安装真实钩子、不发送真实输入；
//! - 端到端延迟覆盖「注入事件 → 钩子分流 → 桥接线程 → 引擎线程 → 输入后端」的进程内全链路，
//!   但不包含 Windows 将硬件输入投递给低级钩子的系统耗时与目标应用反应时间；
//! - 钩子回调耗时用 `SuppressionState + ArcSwap 路由快照 + deliver_hook_event` 近似纯回调体（不含 Win32 回调调度）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_service::{AppService, AppServiceOptions, NoopEventSink, NoopShellHooks};
use core_types::{
    AppConfig, BackendCapabilities, BackendError, Binding, Clock, CompiledProgram, HookEvent,
    InputAction, InputSink, IrNode, IrProgram, KeyRef, MacroDefaults, MacroDefinition,
    MacroSourceAdapter, MacroSourceKind, OriginMetadata, ParseOptions, PhysicalMouseButton,
    PlaybackMode, Profile, SendMeta, SourceInput, TriggerSpec,
};
use serde_json::{json, Value};
use source_ghub_lua::GhubLuaAdapter;
use source_xmbc::XmbcAdapter;
use win_platform::clock::QpcClock;
use win_platform::hook::{deliver_hook_event, HookSenderSet};
use win_platform::routing::RoutingSnapshotHolder;
use win_platform::suppression::SuppressionState;

#[derive(Clone)]
struct TsSink {
    clock: Arc<QpcClock>,
    records: Arc<Mutex<Vec<(u64, InputAction)>>>,
}

impl TsSink {
    fn new(clock: Arc<QpcClock>) -> Self {
        Self {
            clock,
            records: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn snapshot(&self) -> Vec<(u64, InputAction)> {
        self.records
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn len(&self) -> usize {
        self.records.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

impl InputSink for TsSink {
    fn send_batch(&mut self, actions: &[InputAction], _meta: SendMeta) -> Result<(), BackendError> {
        let now = self.clock.now_micros();
        let mut rec = self.records.lock().unwrap_or_else(|p| p.into_inner());
        for action in actions {
            rec.push((now, action.clone()));
        }
        Ok(())
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).ceil() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn stats(mut values: Vec<f64>) -> Value {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p50 = percentile(&values, 0.50);
    let p95 = percentile(&values, 0.95);
    let p99 = percentile(&values, 0.99);
    let max = values.last().copied().unwrap_or(0.0);
    let min = values.first().copied().unwrap_or(0.0);
    json!({
        "count": values.len(),
        "min": round3(min),
        "p50": round3(p50),
        "p95": round3(p95),
        "p99": round3(p99),
        "max": round3(max),
    })
}

fn emit(name: &str, value: Value) {
    println!("PERF_JSON {} {}", name, value);
}

fn source_input(text: &str, file_name: &str) -> SourceInput {
    SourceInput {
        text: text.to_string(),
        file_name: Some(file_name.to_string()),
        declared_source_app: None,
        declared_source_version: None,
    }
}

fn xmbc_100kb_sample() -> String {
    let mut text = String::with_capacity(110 * 1024);
    while text.len() < 100 * 1024 {
        text.push_str("A{WAITMS:1}");
    }
    text
}

fn lua_100kb_sample() -> String {
    let mut text = String::with_capacity(110 * 1024);
    text.push_str("function OnEvent(event, arg)\n");
    text.push_str("  if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n");
    while text.len() < 100 * 1024 {
        text.push_str("    PressAndReleaseMouseButton(1)\n");
    }
    text.push_str("  end\nend\n");
    text
}

fn program_500_nodes() -> IrNode {
    let mut steps = Vec::with_capacity(500);
    for _ in 0..250 {
        steps.push(IrNode::KeyDown {
            key: KeyRef::named("A"),
        });
        steps.push(IrNode::KeyUp {
            key: KeyRef::named("A"),
        });
    }
    IrNode::Sequence { steps }
}

fn key_down_a(action: &InputAction) -> bool {
    matches!(action, InputAction::KeyDown { key } if *key == KeyRef::named("A"))
}

fn key_up_a(action: &InputAction) -> bool {
    matches!(action, InputAction::KeyUp { key } if *key == KeyRef::named("A"))
}

fn wait_until<F: Fn() -> bool>(timeout: Duration, cond: F) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::hint::spin_loop();
    }
    cond()
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn start_probe_service(clock: Arc<QpcClock>) -> (Arc<AppService>, TsSink, tempfile::TempDir, f64) {
    let sink = TsSink::new(clock.clone());
    let dir = tempfile::tempdir().expect("tempdir");
    let t0 = clock.now_micros();
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: Some(clock.clone()),
        event_sink: Arc::new(NoopEventSink),
        shell_hooks: Arc::new(NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .expect("start app-service");
    let t1 = clock.now_micros();
    let mut settings = service.get_settings().expect("get_settings");
    settings.auto_switch.enabled = false;
    service
        .update_settings(settings)
        .expect("disable auto switch");
    (service, sink, dir, (t1 - t0) as f64 / 1000.0)
}

fn save_xmbc_macro(service: &AppService, text: &str, name: &str, click_hold_ms: u32) -> String {
    let options = ParseOptions {
        click_hold_ms,
        ..ParseOptions::default()
    };
    service
        .save_macro_candidate(core_types::SaveCandidateRequest {
            input: source_input(text, "probe.txt"),
            adapter_id: source_xmbc::ADAPTER_ID.to_string(),
            options,
            item: core_types::SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: Some(name.to_string()),
            },
        })
        .expect("save macro")
        .id
}

fn bind_mouse(
    service: &AppService,
    profile_id: &str,
    id: &str,
    button: PhysicalMouseButton,
    macro_id: &str,
    mode: PlaybackMode,
) {
    let mut b = Binding::new(id, TriggerSpec::mouse(button), mode);
    b.macro_id = Some(macro_id.to_string());
    b.block_original = true;
    service
        .upsert_binding(profile_id.to_string(), b)
        .expect("upsert binding");
}

fn bench_parse_100kb(clock: &QpcClock) {
    let xmbc_input = source_input(&xmbc_100kb_sample(), "bench-100kb.txt");
    let options = ParseOptions::default();
    let xmbc = XmbcAdapter;
    for _ in 0..3 {
        let out = xmbc.parse(&xmbc_input, &options);
        assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
        assert_eq!(out.candidates.len(), 1);
    }
    let mut samples = Vec::new();
    for _ in 0..30 {
        let t0 = clock.now_micros();
        let out = xmbc.parse(&xmbc_input, &options);
        let t1 = clock.now_micros();
        assert!(!out.has_global_errors());
        samples.push((t1 - t0) as f64 / 1000.0);
    }
    emit("xmbc_100kb_parse_compile_ms", stats(samples));

    let lua_input = source_input(&lua_100kb_sample(), "bench-100kb.lua");
    let lua = GhubLuaAdapter::new();
    for _ in 0..3 {
        let out = lua.parse(&lua_input, &options);
        assert!(!out.has_global_errors(), "{:?}", out.diagnostics);
        assert_eq!(out.candidates.len(), 1);
    }
    let mut samples = Vec::new();
    for _ in 0..30 {
        let t0 = clock.now_micros();
        let out = lua.parse(&lua_input, &options);
        let t1 = clock.now_micros();
        assert!(!out.has_global_errors());
        samples.push((t1 - t0) as f64 / 1000.0);
    }
    emit("lua_100kb_parse_compile_ms", stats(samples));
}

fn mb_delta(
    before: Option<win_platform::ProcessMemorySnapshot>,
    after: Option<win_platform::ProcessMemorySnapshot>,
) -> (f64, f64) {
    // 内存快照采集失败必须显式报错终止，绝不静默上报 0.0 MB 伪造“达标”。
    let a = before.expect("process_memory_snapshot(before) 采集失败：无法读取进程内存快照");
    let b = after.expect("process_memory_snapshot(after) 采集失败：无法读取进程内存快照");
    (
        (b.working_set_bytes as i64 - a.working_set_bytes as i64) as f64 / (1024.0 * 1024.0),
        (b.private_bytes as i64 - a.private_bytes as i64) as f64 / (1024.0 * 1024.0),
    )
}

fn bench_1000_macros_memory(clock: &QpcClock) {
    let now = "2026-12-30T00:00:00Z".to_string();
    let root = program_500_nodes();
    let program = IrProgram::new(root);

    // 阶段 A：仅引擎核心编译缓存（1000 个 500 节点宏，不含 AppConfig 宏定义副本）
    let mem_before_compile = win_platform::process_memory_snapshot();
    let t0 = clock.now_micros();
    let mut compiled: HashMap<String, Arc<CompiledProgram>> = HashMap::with_capacity(1000);
    for i in 0..1000 {
        let cp = CompiledProgram::compile(program.clone()).expect("compile bench macro");
        compiled.insert(format!("m-{i}"), cp);
    }
    let t1 = clock.now_micros();
    let mem_after_compile = win_platform::process_memory_snapshot();
    let (ws_compile, private_compile) = mb_delta(mem_before_compile, mem_after_compile);
    emit(
        "engine_core_1000_macros_compiled_only",
        json!({
            "macroCount": 1000,
            "nodesPerMacro": 500,
            "irNodeSizeBytes": std::mem::size_of::<IrNode>(),
            "compileElapsedMs": round3((t1 - t0) as f64 / 1000.0),
            "workingSetDeltaMb": round3(ws_compile),
            "privateDeltaMb": round3(private_compile),
        }),
    );

    // 阶段 B：再构建完整 AppConfig（1000 宏定义 + 100 方案 × 8 绑定）并校验，得到服务内存口径
    let mem_before_config = win_platform::process_memory_snapshot();
    let t2 = clock.now_micros();
    let mut cfg = AppConfig::new_default(&now, "p-0");
    cfg.macros.clear();
    cfg.profiles.clear();
    for i in 0..1000 {
        let macro_def = MacroDefinition {
            id: format!("m-{i}"),
            name: format!("中等宏 {i}"),
            notes: String::new(),
            revision: 1,
            ir_version: core_types::IR_VERSION,
            origin: OriginMetadata {
                adapter_id: "xmbc.simkeys".to_string(),
                adapter_version: "1.0.0".to_string(),
                source_kind: MacroSourceKind::Xmbc,
                source_app: None,
                source_app_version: None,
                source_hash: format!("{i:064x}"),
                imported_at: now.clone(),
                downgrade_notes: Vec::new(),
                ghub_action_map: None,
            },
            trigger_hint: None,
            defaults: MacroDefaults::default(),
            program: program.clone(),
            source_text: None,
            execution_mode: Default::default(),
            recording: None,
        };
        cfg.macros.insert(macro_def.id.clone(), macro_def);
    }
    let mouse_buttons = [
        PhysicalMouseButton::X1,
        PhysicalMouseButton::X2,
        PhysicalMouseButton::Middle,
    ];
    for p in 0..100 {
        let mut bindings = Vec::with_capacity(8);
        for (idx, button) in mouse_buttons.iter().enumerate() {
            let mut b = Binding::new(
                format!("b-{p}-{idx}"),
                TriggerSpec::mouse(*button),
                PlaybackMode::OnPress,
            );
            b.macro_id = Some(format!("m-{}", (p * 10 + idx) % 1000));
            b.block_original = true;
            bindings.push(b);
        }
        for idx in 0..5 {
            let mut b = Binding::new(
                format!("b-{p}-k{idx}"),
                TriggerSpec::KeyboardHotkey {
                    ctrl: true,
                    alt: true,
                    shift: false,
                    win: false,
                    key: KeyRef::named(&format!("F{}", idx + 1)),
                },
                PlaybackMode::OnPress,
            );
            b.macro_id = Some(format!("m-{}", (p * 10 + 3 + idx) % 1000));
            b.block_original = false;
            bindings.push(b);
        }
        cfg.profiles.push(Profile {
            id: format!("p-{p}"),
            name: format!("方案 {p}"),
            notes: String::new(),
            order: p as i32,
            bindings,
            created_at: now.clone(),
            updated_at: now.clone(),
            auto_switch_rule: Default::default(),
            layers: Vec::new(),
        });
    }
    cfg.active_profile_id = "p-0".to_string();
    let diags = cfg.validate(true);
    let errors = diags.iter().filter(|d| d.is_error()).count();
    assert_eq!(errors, 0, "{diags:?}");
    let t3 = clock.now_micros();
    let mem_after_config = win_platform::process_memory_snapshot();
    let (ws_cfg, private_cfg) = mb_delta(mem_before_config, mem_after_config);
    emit(
        "macros_1000_config_plus_compiled",
        json!({
            "macroCount": cfg.macros.len(),
            "profileCount": cfg.profiles.len(),
            "nodesPerMacro": 500,
            "compiledCount": compiled.len(),
            "configBuildValidateElapsedMs": round3((t3 - t2) as f64 / 1000.0),
            "configWorkingSetDeltaMb": round3(ws_cfg),
            "configPrivateDeltaMb": round3(private_cfg),
            "totalWorkingSetDeltaMb": round3(ws_compile + ws_cfg),
            "totalPrivateDeltaMb": round3(private_compile + private_cfg),
        }),
    );
    std::hint::black_box((cfg, compiled));
}

fn bench_hook_hot_path(clock: &QpcClock) {
    let program = IrProgram::new(IrNode::Sequence {
        steps: vec![IrNode::KeyDown {
            key: KeyRef::named("A"),
        }],
    });
    let compiled = CompiledProgram::compile(program).expect("compile");
    let mut binding = Binding::new(
        "b-x1",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::OnPress,
    );
    binding.macro_id = Some("m1".to_string());
    binding.block_original = true;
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
    let mut compiled_map = HashMap::new();
    compiled_map.insert("m1".to_string(), compiled);
    let mut names = HashMap::new();
    names.insert("m1".to_string(), "宏1".to_string());
    let (routing, warnings) = core_types::RuntimeRoutingTable::from_profile(
        &profile,
        &compiled_map,
        &names,
        1,
        true,
        false,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let holder = RoutingSnapshotHolder::new(Arc::new(routing));
    let (normal_tx, _normal_rx) = crossbeam_channel::unbounded();
    let (release_tx, _release_rx) = crossbeam_channel::unbounded();
    let (self_test_tx, _self_test_rx) = crossbeam_channel::unbounded();
    let senders = HookSenderSet::new(normal_tx, release_tx, self_test_tx);
    let mut state = SuppressionState::new();
    // QPC 微秒分辨率 0.1µs：每 100 次为一组求平均 ns/op，再统计分布（避免单次整数截断为 0）。
    const BATCH: usize = 100;
    const BATCHES: usize = 200;
    let mut samples_ns = Vec::with_capacity(BATCHES);
    let mut counter = 0usize;
    for _ in 0..BATCHES {
        let t0 = clock.now_micros();
        for _ in 0..BATCH {
            let is_down = counter % 2 == 0;
            counter += 1;
            let ev = HookEvent::mouse_button(
                PhysicalMouseButton::X1,
                is_down,
                false,
                false,
                clock.now_micros(),
            );
            let routing_snapshot = holder.load_full();
            let swallowed =
                state.on_mouse_button(PhysicalMouseButton::X1, is_down, &routing_snapshot);
            deliver_hook_event(ev, &senders, false);
            std::hint::black_box(swallowed);
        }
        let t1 = clock.now_micros();
        samples_ns.push((t1 - t0) as f64 * 1000.0 / BATCH as f64);
    }
    emit(
        "hook_hot_path_proxy_ns",
        json!({"stats": stats(samples_ns), "totalOps": BATCH * BATCHES, "batchSize": BATCH}),
    );
}

fn bench_trigger_latency(service: &AppService, sink: &TsSink, clock: &QpcClock) -> String {
    let pid = service.list_profiles().expect("profiles").active_profile_id;
    let macro_id = save_xmbc_macro(service, "A", "触发延迟宏", 10);
    bind_mouse(
        service,
        &pid,
        "b-probe-x1",
        PhysicalMouseButton::X1,
        &macro_id,
        PlaybackMode::OnPress,
    );
    service.set_master_enabled(true).expect("master on");
    sleep_ms(120);
    let mut samples = Vec::new();
    for _ in 0..50 {
        let start_len = sink.len();
        let t0 = clock.now_micros();
        service.inject_physical_event(HookEvent::mouse_button(
            PhysicalMouseButton::X1,
            true,
            false,
            false,
            t0,
        ));
        let ok = wait_until(Duration::from_secs(2), || {
            let rec = sink.records.lock().unwrap_or_else(|p| p.into_inner());
            rec[start_len..].iter().any(|(_, a)| key_down_a(a))
        });
        let t1 = clock.now_micros();
        assert!(ok, "trigger latency wait timeout");
        samples.push((t1 - t0) as f64 / 1000.0);
        service.inject_physical_event(HookEvent::mouse_button(
            PhysicalMouseButton::X1,
            false,
            false,
            false,
            clock.now_micros(),
        ));
        sleep_ms(15);
    }
    emit("trigger_to_dispatch_ms", stats(samples));
    pid
}

fn bench_release_and_estop(
    service: &Arc<AppService>,
    sink: &TsSink,
    clock: &Arc<QpcClock>,
    pid: &str,
) {
    let hold_macro = save_xmbc_macro(service, "{PRESS}A{WAITMS:2000}{RELEASE}A", "长按宏", 10);
    bind_mouse(
        service,
        pid,
        "b-probe-x2",
        PhysicalMouseButton::X2,
        &hold_macro,
        PlaybackMode::HoldRepeat,
    );
    sleep_ms(80);

    // 松开取消延迟（宏内含 2000ms 长延迟，释放后应立即发出 KeyUp A）
    let mut samples = Vec::new();
    for _ in 0..20 {
        let cursor = sink.len();
        service.inject_physical_event(HookEvent::mouse_button(
            PhysicalMouseButton::X2,
            true,
            false,
            false,
            clock.now_micros(),
        ));
        let started = wait_until(Duration::from_secs(2), || {
            let rec = sink.records.lock().unwrap_or_else(|p| p.into_inner());
            rec[cursor..].iter().any(|(_, a)| key_down_a(a))
        });
        assert!(started, "holdRepeat start timeout");
        let t0 = clock.now_micros();
        service.inject_physical_event(HookEvent::mouse_button(
            PhysicalMouseButton::X2,
            false,
            false,
            false,
            t0,
        ));
        let released = wait_until(Duration::from_secs(2), || {
            let rec = sink.records.lock().unwrap_or_else(|p| p.into_inner());
            rec[cursor..].iter().any(|(_, a)| key_up_a(a))
        });
        let t1 = clock.now_micros();
        assert!(released, "release cancel timeout");
        samples.push((t1 - t0) as f64 / 1000.0);
        sleep_ms(25);
    }
    emit("release_cancel_ms", stats(samples));

    // 急停延迟：普通事件洪峰下按急停，直到所有任务取消并发出释放批次（emergency_stop 同步返回）
    let stop_flood = Arc::new(AtomicBool::new(false));
    let pause_flood = Arc::new(AtomicBool::new(false));
    let flood_stop = stop_flood.clone();
    let flood_pause = pause_flood.clone();
    let flood_clock = clock.clone();
    let flood_service = Arc::clone(service);
    let flood_thread = std::thread::spawn(move || {
        let mut i = 0u64;
        while !flood_stop.load(Ordering::Relaxed) {
            if flood_pause.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            let is_down = i % 2 == 0;
            let ev = HookEvent::mouse_button(
                PhysicalMouseButton::Left,
                is_down,
                false,
                false,
                flood_clock.now_micros(),
            );
            flood_service.inject_physical_event(ev);
            i = i.wrapping_add(1);
        }
    });
    sleep_ms(40);
    let mut estop_samples = Vec::new();
    // 100 次样本（PRD 18.1 急停延迟 P95 ≤ 10ms）：10 次样本时 P95 退化为最大值、易被单次调度抖动放大。
    for iter in 0..100 {
        // 仅急停计时窗口内施加洪峰：启动/清理阶段短暂暂停洪峰并排空队列，避免队列满载丢弃
        // 触发 Down/X2 Up 导致任务未启动或 X2 卡在引擎物理按下集（会让后续轮次无法再触发）。
        pause_flood.store(true, Ordering::Relaxed);
        sleep_ms(15);
        // 确保上一轮 X2 松开已被引擎处理（释放队列优先，队列空时不会丢）。
        service.inject_physical_event(HookEvent::mouse_button(
            PhysicalMouseButton::X2,
            false,
            false,
            false,
            clock.now_micros(),
        ));
        let x2_mask = 1u8 << PhysicalMouseButton::X2.index();
        let cleaned = wait_until(Duration::from_secs(1), || {
            service.runtime_physical_mouse_mask() & x2_mask == 0
        });
        assert!(
            cleaned,
            "estop cleanup X2 release not processed at iter {iter}"
        );
        let cursor = sink.len();
        service.inject_physical_event(HookEvent::mouse_button(
            PhysicalMouseButton::X2,
            true,
            false,
            false,
            clock.now_micros(),
        ));
        let started = wait_until(Duration::from_secs(2), || {
            let rec = sink.records.lock().unwrap_or_else(|p| p.into_inner());
            rec[cursor..].iter().any(|(_, a)| key_down_a(a))
        });
        assert!(started, "estop setup task timeout at iter {iter}");
        // 恢复洪峰并等待普通队列重新填满，再开始急停计时。
        pause_flood.store(false, Ordering::Relaxed);
        sleep_ms(30);
        // PRD 口径：急停延迟计时覆盖到「所有任务取消并确认释放批次已发出到 InputSink」。
        let t0 = clock.now_micros();
        service.emergency_stop().expect("emergency stop");
        let released = wait_until(Duration::from_secs(1), || {
            let rec = sink.records.lock().unwrap_or_else(|p| p.into_inner());
            rec[cursor..].iter().any(|(_, a)| key_up_a(a))
        });
        let t1 = clock.now_micros();
        assert!(released, "estop release timeout");
        estop_samples.push((t1 - t0) as f64 / 1000.0);
        // 急停计时结束后暂停洪峰并等待队列排空，再可靠投递 X2 Up 并恢复总开关。
        pause_flood.store(true, Ordering::Relaxed);
        sleep_ms(15);
        service.inject_physical_event(HookEvent::mouse_button(
            PhysicalMouseButton::X2,
            false,
            false,
            false,
            clock.now_micros(),
        ));
        let cleaned_after = wait_until(Duration::from_secs(1), || {
            service.runtime_physical_mouse_mask() & x2_mask == 0
        });
        assert!(
            cleaned_after,
            "estop X2 release cleanup timeout at iter {iter}"
        );
        service.set_master_enabled(true).expect("recover master");
        sleep_ms(20);
    }
    stop_flood.store(true, Ordering::Relaxed);
    let _ = flood_thread.join();
    emit("emergency_stop_under_flood_ms", stats(estop_samples));
}

fn bench_delay_drift(clock: &Arc<QpcClock>) {
    let text = "A{WAITMS:20}".repeat(300);
    let (service, sink, _dir, _) = start_probe_service(Arc::clone(clock));
    let pid = service.list_profiles().expect("profiles").active_profile_id;
    let macro_id = save_xmbc_macro(&service, &text, "20ms 周期宏", 1);
    bind_mouse(
        &service,
        &pid,
        "b-drift-x1",
        PhysicalMouseButton::X1,
        &macro_id,
        PlaybackMode::OnPress,
    );
    service.set_master_enabled(true).expect("master on");
    sleep_ms(100);
    service.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        clock.now_micros(),
    ));
    service.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        clock.now_micros(),
    ));
    let ok = wait_until(Duration::from_secs(15), || {
        let rec = sink.records.lock().unwrap_or_else(|p| p.into_inner());
        rec.iter().filter(|(_, a)| key_down_a(a)).count() >= 300
    });
    assert!(ok, "delay drift macro timeout");
    let rec = sink.snapshot();
    let mut drifts = Vec::new();
    let mut last_keyup: Option<u64> = None;
    for (ts, action) in &rec {
        if key_up_a(action) {
            last_keyup = Some(*ts);
        } else if key_down_a(action) {
            if let Some(prev) = last_keyup {
                let gap_ms = (*ts - prev) as f64 / 1000.0;
                drifts.push((gap_ms - 20.0).abs());
            }
        }
    }
    emit(
        "delay_20ms_drift_ms",
        json!({"stats": stats(drifts), "targetGapMs": 20.0, "cycles": 300}),
    );
    service.shutdown();
}

fn main() {
    let clock = Arc::new(QpcClock::new());
    println!(
        "PERF_JSON env {}",
        json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "logicalCpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
            "processorIdentifier": std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default(),
            "qpcFrequencyHz": clock.frequency_hz(),
        })
    );

    bench_parse_100kb(&clock);
    bench_1000_macros_memory(&clock);
    bench_hook_hot_path(&clock);

    let (service, sink, _dir, service_start_ms) = start_probe_service(Arc::clone(&clock));
    emit(
        "service_start_ms",
        json!({"elapsedMs": round3(service_start_ms), "note": "AppService::start with Mock/无OS钩子；非 Tauri GUI 冷启动"}),
    );
    let pid = bench_trigger_latency(&service, &sink, &clock);
    bench_release_and_estop(&service, &sink, &clock, &pid);
    service.shutdown();

    bench_delay_drift(&clock);
}
