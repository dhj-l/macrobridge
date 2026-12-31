//! 阶段 5 性能基准：1000 宏 / 100 方案的配置校验、序列化、原子保存与加载（PRD 18.1 / 18.2）。
//!
//! 运行：`cargo bench -p profile-store --bench config_io`

use core_types::{
    AppConfig, Binding, IrNode, IrProgram, KeyRef, MacroDefaults, MacroDefinition, MacroSourceKind,
    OriginMetadata, PlaybackMode, Profile, TriggerSpec,
};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use profile_store::{load_from_dir, save_to_dir, serialize_pretty};

fn build_large_config() -> AppConfig {
    let now = "2026-12-30T00:00:00Z".to_string();
    let mut cfg = AppConfig::new_default(&now, "p-0");
    cfg.macros.clear();
    cfg.profiles.clear();

    // 20 节点小宏模板 × 1000（容量上限）
    let mut steps = Vec::with_capacity(20);
    for _ in 0..10 {
        steps.push(IrNode::KeyDown {
            key: KeyRef::named("A"),
        });
        steps.push(IrNode::KeyUp {
            key: KeyRef::named("A"),
        });
    }
    let template_program = IrProgram::new(IrNode::Sequence { steps });
    for i in 0..1000 {
        let macro_def = MacroDefinition {
            id: format!("m-{i}"),
            name: format!("基准宏 {i}"),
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
            program: template_program.clone(),
            source_text: None,
            execution_mode: Default::default(),
            recording: None,
        };
        cfg.macros.insert(macro_def.id.clone(), macro_def);
    }

    let mouse_buttons = [
        core_types::PhysicalMouseButton::X1,
        core_types::PhysicalMouseButton::X2,
        core_types::PhysicalMouseButton::Middle,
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
            name: format!("基准方案 {p}"),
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
    cfg
}

fn bench_config_io(c: &mut Criterion) {
    let cfg = build_large_config();
    assert!(
        cfg.validate(true).iter().all(|d| !d.is_error()),
        "{:?}",
        cfg.validate(true)
    );
    let dir = tempfile::tempdir().expect("tempdir");
    save_to_dir(dir.path(), &cfg).expect("save initial config");

    let default_cfg = AppConfig::new_default("2026-12-30T00:00:00Z", "p-default");
    let default_dir = tempfile::tempdir().expect("default tempdir");

    let mut group = c.benchmark_group("profile_store");
    group.sample_size(20);
    group.bench_function("validate_1000_macros_100_profiles", |b| {
        b.iter(|| {
            let diags = black_box(&cfg).validate(true);
            black_box(diags.len());
        });
    });
    group.bench_function("serialize_pretty_1000_macros_100_profiles", |b| {
        b.iter(|| {
            let text = serialize_pretty(black_box(&cfg)).expect("serialize");
            black_box(text.len());
        });
    });
    group.bench_function("save_to_dir_1000_macros_100_profiles", |b| {
        b.iter(|| {
            save_to_dir(dir.path(), black_box(&cfg)).expect("save config");
        });
    });
    group.bench_function("load_from_dir_1000_macros_100_profiles", |b| {
        b.iter(|| {
            let outcome = load_from_dir(dir.path()).expect("load config");
            black_box(outcome);
        });
    });
    group.bench_function("save_to_dir_default_config", |b| {
        b.iter(|| {
            save_to_dir(default_dir.path(), black_box(&default_cfg)).expect("save default config");
        });
    });
    group.finish();
}

criterion_group!(benches, bench_config_io);
criterion_main!(benches);
