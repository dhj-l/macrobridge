//! 阶段 3 V1.1-4：按键录制器集成测试（MockClock + inject_physical_event，绝不触碰真实 OS 键鼠）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use app_service::{AppService, AppServiceOptions, NoopEventSink, NoopShellHooks};
use core_types::{
    error_codes as codes, HookEvent, IrNode, MacroSourceKind, RecordingOptionsDto, Severity,
};
use engine::test_support::{MockClock, MockInputSink};

struct Harness {
    service: Arc<AppService>,
    sink: MockInputSink,
    clock: MockClock,
    _dir: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.service.shutdown();
    }
}

fn start_harness(base_ms: u64) -> Harness {
    let sink = MockInputSink::new();
    let clock = MockClock::from_millis(base_ms);
    let dir = tempfile::tempdir().expect("tempdir");
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: Some(clock.as_clock_arc()),
        event_sink: Arc::new(NoopEventSink),
        shell_hooks: Arc::new(NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
    })
    .expect("start app-service");
    Harness {
        service,
        sink,
        clock,
        _dir: dir,
    }
}

fn wait_until<F: Fn() -> bool>(label: &str, timeout_ms: u64, cond: F) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(timeout_ms) {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cond(), "等待超时：{label}（{timeout_ms} ms 内未满足）");
}

fn key_ev(vk: u16, scan: u16, down: bool, ts_ms: u64) -> HookEvent {
    HookEvent::keyboard(vk, scan, down, false, false, false, ts_ms * 1_000)
}

fn mouse_ev(button: core_types::PhysicalMouseButton, down: bool, ts_ms: u64) -> HookEvent {
    HookEvent::mouse_button(button, down, false, false, ts_ms * 1_000)
}

#[test]
fn record_merge_stop_save_metadata_export_and_dryrun_end_to_end() {
    let base = 10_000u64;
    let h = start_harness(base);
    h.service.set_master_enabled(true).unwrap();

    let state = h
        .service
        .start_recording(Some(RecordingOptionsDto {
            merge_gap_ms: Some(30),
            max_duration_ms: Some(60_000),
            max_actions: Some(100),
            ignored_keys: Some(vec!["F8".to_string()]),
        }))
        .unwrap();
    assert!(state.recording);
    assert!(!state.has_recording);
    assert_eq!(state.merge_gap_ms, 30);

    // 同一时间只允许一次录制
    assert_eq!(
        h.service.start_recording(None).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );

    // 两次快速左键（间隔 10ms → 合并 RepeatTimes 2）
    h.service.inject_physical_event(mouse_ev(
        core_types::PhysicalMouseButton::Left,
        true,
        base + 100,
    ));
    h.service.inject_physical_event(mouse_ev(
        core_types::PhysicalMouseButton::Left,
        false,
        base + 140,
    ));
    h.service.inject_physical_event(mouse_ev(
        core_types::PhysicalMouseButton::Left,
        true,
        base + 150,
    ));
    h.service.inject_physical_event(mouse_ev(
        core_types::PhysicalMouseButton::Left,
        false,
        base + 190,
    ));
    // 210ms 后按 A 键（hold 50ms）
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, true, base + 400));
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, false, base + 450));
    // Alt+Tab 系统组合热键：忽略
    h.service
        .inject_physical_event(key_ev(0xA4, 0x38, true, base + 500));
    h.service
        .inject_physical_event(key_ev(0x09, 0x0F, true, base + 510));
    h.service
        .inject_physical_event(key_ev(0x09, 0x0F, false, base + 520));
    h.service
        .inject_physical_event(key_ev(0xA4, 0x38, false, base + 530));
    // 配置忽略的 F8
    h.service
        .inject_physical_event(key_ev(0x77, 0x42, true, base + 550));
    h.service
        .inject_physical_event(key_ev(0x77, 0x42, false, base + 560));
    // 自身注入事件：忽略
    h.service.inject_physical_event(HookEvent::keyboard(
        0x42,
        0x30,
        true,
        false,
        false,
        true,
        (base + 580) * 1_000,
    ));
    // 未抬起的 B 键（停止时丢弃并警告，不生成卡键）
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, true, base + 600));

    wait_until("recorder sees 3 actions", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 3
    });
    h.clock.set_ms(base + 800);
    let summary = h.service.stop_recording().unwrap();
    assert_eq!(summary.action_count, 3);
    assert_eq!(summary.duration_ms, 800);
    assert!(!summary.truncated);
    assert_eq!(summary.merge_gap_ms, 30);
    assert!(
        summary
            .ignored_breakdown
            .get("alt_combo")
            .copied()
            .unwrap_or(0)
            >= 2
    );
    assert_eq!(
        summary.ignored_breakdown.get("ignored_key").copied(),
        Some(1)
    );
    assert_eq!(summary.ignored_breakdown.get("injected").copied(), Some(1));
    assert_eq!(
        summary.ignored_breakdown.get("unmatched_down").copied(),
        Some(1)
    );
    assert!(summary
        .ignored_keys
        .contains(&core_types::KeyRef::named("F8")));
    assert!(summary
        .ignored_keys
        .contains(&core_types::KeyRef::named("B")));
    assert!(summary.warnings.iter().any(|w| w.contains("未检测到抬起")));
    let ignored_count = summary.ignored_count;
    assert!(ignored_count >= 5, "ignored_count={ignored_count}");

    let detail = h
        .service
        .save_recorded_macro("我的录制".to_string())
        .unwrap();
    assert_eq!(detail.name, "我的录制");
    assert_eq!(detail.origin.source_kind, MacroSourceKind::Recorded);
    assert_eq!(detail.origin.adapter_id, "recorded");
    assert_eq!(detail.origin.adapter_version, "1.0.0");
    assert_eq!(detail.origin.source_app, None);
    assert!(!detail.origin.source_hash.is_empty());
    assert!(detail
        .origin
        .downgrade_notes
        .iter()
        .any(|n| n.contains("警告")));
    let meta = detail.recording.as_ref().expect("recording metadata");
    assert_eq!(meta.action_count, 3);
    assert_eq!(meta.duration_ms, 800);
    assert_eq!(meta.ignored_count, ignored_count);
    let steps = match &detail.program.root {
        IrNode::Sequence { steps } => steps.clone(),
        _ => panic!("root must sequence"),
    };
    assert_eq!(steps.len(), 3, "steps={steps:?}");
    assert!(matches!(
        &steps[0],
        IrNode::RepeatTimes { count: 2, steps }
            if matches!(
                steps[0],
                IrNode::MouseClick {
                    button: core_types::MacroMouseButton::Left,
                    hold_ms: Some(40)
                }
            )
    ));
    assert_eq!(steps[1], IrNode::DelayMs { ms: 210 });
    assert_eq!(
        steps[2],
        IrNode::KeyTap {
            key: core_types::KeyRef::named("A"),
            hold_ms: Some(50)
        }
    );

    // 保存后缓冲清空，不可重复保存
    let st = h.service.get_recording_state().unwrap();
    assert!(!st.recording);
    assert!(!st.has_recording);
    assert_eq!(
        h.service
            .save_recorded_macro("再来一次".to_string())
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
    // 保存后缓冲区清空回到 Idle，stop 明确报错
    assert_eq!(
        h.service.stop_recording().unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );

    // 录制宏为静态 IR：可导出 XMBC、可 DryRun、可编辑
    let export = h.service.export_macro_xmbc(detail.id.clone()).unwrap();
    assert!(export.ok, "{:?}", export.diagnostics);
    assert!(!export.text.unwrap_or_default().is_empty());
    let dry = h.service.dry_run_macro(detail.id.clone(), true).unwrap();
    assert!(dry.completed);
    assert!(dry.action_count > 0);
    let edited = h
        .service
        .apply_macro_ir_draft(
            detail.id.clone(),
            serde_json::to_value(&detail.program).unwrap(),
        )
        .unwrap();
    assert_eq!(edited.id, detail.id);

    // 录制不改变总开关/急停状态，也不发送任何输入动作
    let status = h.service.get_engine_status().unwrap();
    assert!(status.master_enabled);
    assert!(!status.emergency_stopped);
    assert!(h.sink.all_actions().is_empty());

    // 同名再次保存自动追加 (2)
    h.clock.advance_ms(1_000);
    let base2 = h.clock.now_ms();
    h.service.start_recording(None).unwrap();
    h.service.inject_physical_event(mouse_ev(
        core_types::PhysicalMouseButton::Right,
        true,
        base2 + 10,
    ));
    h.service.inject_physical_event(mouse_ev(
        core_types::PhysicalMouseButton::Right,
        false,
        base2 + 60,
    ));
    wait_until("second recording action", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 1
    });
    h.clock.advance_ms(100);
    h.service.stop_recording().unwrap();
    let detail2 = h
        .service
        .save_recorded_macro("我的录制".to_string())
        .unwrap();
    assert_eq!(detail2.name, "我的录制 (2)");
}

#[test]
fn auto_stop_on_max_actions_marks_truncated_and_save_is_allowed_without_stop() {
    let base = 50_000u64;
    let h = start_harness(base);
    h.service
        .start_recording(Some(RecordingOptionsDto {
            merge_gap_ms: Some(30),
            max_duration_ms: Some(60_000),
            max_actions: Some(2),
            ignored_keys: None,
        }))
        .unwrap();
    for i in 0..2 {
        let t = base + 100 + i * 100;
        h.service
            .inject_physical_event(mouse_ev(core_types::PhysicalMouseButton::Left, true, t));
        h.service.inject_physical_event(mouse_ev(
            core_types::PhysicalMouseButton::Left,
            false,
            t + 40,
        ));
    }
    wait_until("auto stopped by max actions", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        !s.recording && s.truncated && s.action_count == 2 && s.has_recording
    });
    let st = h.service.get_recording_state().unwrap();
    assert!(st.warnings.iter().any(|w| w.contains("最大动作数上限")));
    // 自动停止后无需手动 stop 也可直接保存
    let detail = h
        .service
        .save_recorded_macro("自动停止录制".to_string())
        .unwrap();
    let meta = detail.recording.unwrap();
    assert!(meta.truncated);
    assert_eq!(meta.action_count, 2);
}

#[test]
fn invalid_options_and_state_errors_and_invalid_events() {
    let h = start_harness(1_000);
    // 选项越界
    assert_eq!(
        h.service
            .start_recording(Some(RecordingOptionsDto {
                merge_gap_ms: Some(500),
                ..Default::default()
            }))
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
    assert_eq!(
        h.service
            .start_recording(Some(RecordingOptionsDto {
                ignored_keys: Some(vec!["NoSuchKey".to_string()]),
                ..Default::default()
            }))
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
    // 空闲停止报错
    assert_eq!(
        h.service.stop_recording().unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );
    // 空名称保存报错
    assert_eq!(
        h.service
            .save_recorded_macro("   ".to_string())
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
    // 空录制停止后不可保存
    h.service.start_recording(None).unwrap();
    assert_eq!(
        h.service
            .save_recorded_macro("录制中".to_string())
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
    h.clock.advance_ms(100);
    let s = h.service.stop_recording().unwrap();
    assert_eq!(s.action_count, 0);
    assert!(!h.service.get_recording_state().unwrap().has_recording);
    assert_eq!(
        h.service
            .save_recorded_macro("空录制".to_string())
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
}

#[test]
fn system_ignored_keys_and_max_duration_auto_stop_via_service() {
    let base = 80_000u64;
    let h = start_harness(base);
    h.service
        .start_recording(Some(RecordingOptionsDto {
            merge_gap_ms: None,
            max_duration_ms: Some(1_000),
            max_actions: None,
            ignored_keys: None,
        }))
        .unwrap();
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, false, base + 150));
    wait_until("one action", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 1
    });
    // 超过 1000ms 上限的事件触发自动停止
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, true, base + 1_200));
    wait_until("auto stop by duration", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        !s.recording && s.truncated
    });
    let summary = h.service.stop_recording().unwrap();
    assert!(summary.truncated);
    assert_eq!(summary.action_count, 1);
    assert_eq!(summary.duration_ms, 1_000);
    assert!(summary
        .warnings
        .iter()
        .any(|w| w.contains("最大录制时长上限")));
    let detail = h
        .service
        .save_recorded_macro("超时自动停止".to_string())
        .unwrap();
    assert!(detail.notes.contains("截断"), "notes={}", detail.notes);
    assert!(detail.recording.as_ref().unwrap().truncated);
    assert!(!detail.recording.unwrap().warnings.is_empty());
    let _ = Severity::Info;
}
