//! 阶段 5 性能基准：100KB 合法线性 G HUB Lua 文本静态解析 + 编译延迟（PRD 18.1，P95 ≤ 50ms）。
//!
//! 运行：`cargo bench -p source-ghub-lua --bench parse_100kb`

use std::time::Duration;

use core_types::{MacroSourceAdapter, ParseOptions, SourceInput};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use source_ghub_lua::GhubLuaAdapter;

/// 生成约 100KB 的合法线性 Lua 脚本（单分支 OnEvent，内含约 3000 条线性鼠标点击语句）。
pub fn linear_100kb_lua_sample() -> String {
    let mut text = String::with_capacity(110 * 1024);
    text.push_str("function OnEvent(event, arg)\n");
    text.push_str("  if event == \"MOUSE_BUTTON_PRESSED\" and arg == 4 then\n");
    while text.len() < 100 * 1024 {
        text.push_str("    PressAndReleaseMouseButton(1)\n");
    }
    text.push_str("  end\nend\n");
    text
}

fn bench_lua_parse_100kb(c: &mut Criterion) {
    let text = linear_100kb_lua_sample();
    assert!(text.len() >= 100 * 1024);
    let input = SourceInput {
        text,
        file_name: Some("bench-100kb.lua".to_string()),
        declared_source_app: None,
        declared_source_version: None,
    };
    let options = ParseOptions::default();
    let adapter = GhubLuaAdapter::new();
    let outcome = adapter.parse(&input, &options);
    assert!(!outcome.has_global_errors(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.candidates.len(), 1);
    assert!(outcome.candidates[0]
        .diagnostics
        .iter()
        .all(|d| !d.is_error()));

    let mut group = c.benchmark_group("source_ghub_lua");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(5));
    group.bench_function("parse_compile_100kb", |b| {
        b.iter(|| {
            let out = adapter.parse(black_box(&input), black_box(&options));
            black_box(out.candidates.len());
        });
    });
    group.finish();
}

criterion_group!(benches, bench_lua_parse_100kb);
criterion_main!(benches);
