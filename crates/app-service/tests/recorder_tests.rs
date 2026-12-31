//! 阶段 3 V1.1-4（含验收修复）：按键录制器集成测试（MockClock + inject_physical_event，绝不触碰真实 OS 键鼠）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_service::{AppService, AppServiceOptions, NoopEventSink, NoopShellHooks};
use core_types::{
    error_codes as codes, Binding, HookEvent, IrNode, MacroSourceKind, ParseOptions,
    PhysicalMouseButton, PlaybackMode, RecordingOptionsDto, RecordingPhaseDto, SaveCandidateItem,
    SaveCandidateRequest, Severity, SourceInput, TriggerSpec,
};
use engine::test_support::{MockClock, MockInputSink};

struct Harness {
    service: Arc<AppService>,
    sink: MockInputSink,
    clock: MockClock,
    own_window: Arc<AtomicBool>,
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
    let own_window = Arc::new(AtomicBool::new(false));
    let own_window_check = own_window.clone();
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
        main_window_foreground_check: Arc::new(move || own_window_check.load(Ordering::SeqCst)),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .expect("start app-service");
    Harness {
        service,
        sink,
        clock,
        own_window,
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

/// 开始录制并推进可控时钟越过 3 秒倒计时，返回录制开始时刻（ms）。
fn start_and_enter_recording(h: &Harness, options: Option<RecordingOptionsDto>) -> u64 {
    let st = h.service.start_recording(options).unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::CountingDown);
    assert!(!st.recording);
    h.clock.advance_ms(3_000);
    let state = h.service.get_recording_state().unwrap();
    assert_eq!(state.phase, RecordingPhaseDto::Recording);
    assert!(state.recording);
    h.clock.now_ms()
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
    assert_eq!(state.phase, RecordingPhaseDto::CountingDown);
    assert!(!state.recording);
    assert!(!state.has_recording);
    assert_eq!(state.merge_gap_ms, 30);
    assert_eq!(state.stop_hotkey, "Ctrl+Alt+Shift+F11");
    assert_eq!(state.countdown_remaining_ms, 3_000);

    // 同一时间只允许一次录制（倒计时中也拒绝重复开始）
    assert_eq!(
        h.service.start_recording(None).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );

    // 倒计时结束后自动进入录制
    h.clock.advance_ms(3_000);
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::Recording);
    let base = base + 3_000;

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
    assert_eq!(st.phase, RecordingPhaseDto::Idle);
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
    let base2 = start_and_enter_recording(&h, None);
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
    let h = start_harness(50_000);
    let base = start_and_enter_recording(
        &h,
        Some(RecordingOptionsDto {
            merge_gap_ms: Some(30),
            max_duration_ms: Some(60_000),
            max_actions: Some(2),
            ignored_keys: None,
        }),
    );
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
        s.phase == RecordingPhaseDto::Stopped
            && s.truncated
            && s.action_count == 2
            && s.has_recording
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
    // 录制/倒计时中不可保存
    h.service.start_recording(None).unwrap();
    assert_eq!(
        h.service
            .save_recorded_macro("录制中".to_string())
            .unwrap_err()
            .code,
        codes::CONFIG_SCHEMA_INVALID
    );
    h.clock.advance_ms(100);
    // 倒计时中停止：取消倒计时，不产生可保存结果
    let s = h.service.stop_recording().unwrap();
    assert_eq!(s.action_count, 0);
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::Stopped);
    assert!(!st.has_recording);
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
    let h = start_harness(80_000);
    let base = start_and_enter_recording(
        &h,
        Some(RecordingOptionsDto {
            merge_gap_ms: None,
            max_duration_ms: Some(1_000),
            max_actions: None,
            ignored_keys: None,
        }),
    );
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, false, base + 150));
    wait_until("one action", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 1
    });
    // 没有任何新事件：仅靠可控时钟推进 + 状态查询也必须自动停止
    h.clock.set_ms(base + 1_050);
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::Stopped);
    assert!(st.truncated);
    assert!(st.has_recording);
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

// ===== 阶段 3 验收修复（P0-2）：录制门控、全局停止热键、倒计时、自身窗口过滤、清理路径 =====

fn create_static_macro(service: &AppService, name: &str) -> String {
    service
        .save_macro_candidate(SaveCandidateRequest {
            input: SourceInput {
                text: "{PRESS}e{RELEASE}e".to_string(),
                file_name: None,
                declared_source_app: None,
                declared_source_version: None,
            },
            adapter_id: source_xmbc::ADAPTER_ID.to_string(),
            options: ParseOptions::default(),
            item: SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: Some(name.to_string()),
            },
        })
        .unwrap()
        .id
}

fn bind_x1(service: &AppService, profile_id: &str, macro_id: &str) {
    let mut b = Binding::new(
        "b-x1-rec",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::OnPress,
    );
    b.macro_id = Some(macro_id.to_string());
    b.block_original = true;
    service.upsert_binding(profile_id.to_string(), b).unwrap();
}

#[test]
fn recording_pauses_macro_triggers_and_restores_after_stop() {
    let h = start_harness(20_000);
    let macro_id = create_static_macro(&h.service, "静态E");
    let profile_id = h.service.list_profiles().unwrap().active_profile_id;
    bind_x1(&h.service, &profile_id, &macro_id);
    h.service.set_master_enabled(true).unwrap();

    // 录制前：按 X1 正常触发宏
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::X1, true, 20_100));
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::X1, false, 20_140));
    wait_until("macro triggers before recording", 2_000, || {
        !h.sink.all_actions().is_empty()
    });
    h.sink.clear_recorded();

    let base = start_and_enter_recording(&h, None);
    // 录制中按已绑定的 X1：不触发既有宏（输入 sink 无新增动作/无任务），但事件被录下
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::X1, true, base + 100));
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::X1, false, base + 140));
    wait_until("X1 recorded", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 1
    });
    std::thread::sleep(Duration::from_millis(120));
    assert!(
        h.sink.all_actions().is_empty(),
        "录制中按已绑定 X1 不得触发既有宏：{:?}",
        h.sink.all_actions()
    );
    assert!(h.service.list_running_tasks().unwrap().is_empty());

    let summary = h.service.stop_recording().unwrap();
    assert_eq!(summary.action_count, 1);
    h.sink.clear_recorded();

    // 录制结束后再按 X1：恢复触发
    let after = base + 500;
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::X1, true, after));
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::X1, false, after + 40));
    wait_until("macro triggers again after recording", 2_000, || {
        !h.sink.all_actions().is_empty()
    });
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn countdown_ignores_events_and_stop_during_countdown_produces_no_result() {
    let h = start_harness(25_000);
    let st = h.service.start_recording(None).unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::CountingDown);
    assert_eq!(st.countdown_remaining_ms, 3_000);
    assert!(!st.recording);
    // 倒计时期间注入事件不被录制
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, true, 25_100));
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, false, 25_140));
    std::thread::sleep(Duration::from_millis(80));
    h.clock.advance_ms(1_000);
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::CountingDown);
    assert_eq!(st.countdown_remaining_ms, 2_000);
    assert_eq!(st.action_count, 0);
    // 倒计时中停止：不产生可保存结果
    let summary = h.service.stop_recording().unwrap();
    assert_eq!(summary.action_count, 0);
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::Stopped);
    assert!(!st.has_recording);
}

#[test]
fn stop_hotkey_stops_recording_and_emergency_hotkey_cancels_without_residue() {
    let h = start_harness(30_000);
    let base = start_and_enter_recording(&h, None);
    // 普通动作 A
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, false, base + 140));
    // 全局停止热键 Ctrl+Alt+Shift+F11
    h.service
        .inject_physical_event(key_ev(0xA2, 0x1D, true, base + 200));
    h.service
        .inject_physical_event(key_ev(0xA4, 0x38, true, base + 210));
    h.service
        .inject_physical_event(key_ev(0xA0, 0x2A, true, base + 220));
    h.service
        .inject_physical_event(key_ev(0x7A, 0x57, true, base + 230));
    h.service
        .inject_physical_event(key_ev(0x7A, 0x57, false, base + 250));
    h.service
        .inject_physical_event(key_ev(0xA0, 0x2A, false, base + 260));
    h.service
        .inject_physical_event(key_ev(0xA4, 0x38, false, base + 270));
    h.service
        .inject_physical_event(key_ev(0xA2, 0x1D, false, base + 280));
    wait_until("stop hotkey stopped recording", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        s.phase == RecordingPhaseDto::Stopped && s.has_recording
    });
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.action_count, 1, "停止热键及修饰键不得残留");
    let summary = h.service.stop_recording().unwrap();
    assert_eq!(summary.action_count, 1);
    let detail = h
        .service
        .save_recorded_macro("停止热键录制".to_string())
        .unwrap();
    let steps = match &detail.program.root {
        IrNode::Sequence { steps } => steps.clone(),
        _ => panic!("root must sequence"),
    };
    assert_eq!(
        steps,
        vec![IrNode::KeyTap {
            key: core_types::KeyRef::named("A"),
            hold_ms: Some(40)
        }]
    );

    // 急停热键 Ctrl+Alt+Shift+F12：取消录制且不残留
    h.clock.advance_ms(1_000);
    let base = start_and_enter_recording(&h, None);
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, false, base + 140));
    h.service
        .inject_physical_event(key_ev(0xA2, 0x1D, true, base + 200));
    h.service
        .inject_physical_event(key_ev(0xA4, 0x38, true, base + 210));
    h.service
        .inject_physical_event(key_ev(0xA0, 0x2A, true, base + 220));
    h.service
        .inject_physical_event(key_ev(0x7B, 0x58, true, base + 230));
    h.service
        .inject_physical_event(key_ev(0x7B, 0x58, false, base + 250));
    h.service
        .inject_physical_event(key_ev(0xA0, 0x2A, false, base + 260));
    h.service
        .inject_physical_event(key_ev(0xA4, 0x38, false, base + 270));
    h.service
        .inject_physical_event(key_ev(0xA2, 0x1D, false, base + 280));
    wait_until("emergency hotkey cancelled recording", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        s.phase == RecordingPhaseDto::Idle && !s.recording && !s.has_recording
    });
    assert!(h
        .service
        .save_recorded_macro("不该保存".to_string())
        .is_err());
    assert!(h.service.stop_recording().is_err());
    h.sink.assert_no_stuck_inputs();
}

#[test]
fn own_window_clicks_not_recorded_and_hide_to_tray_keeps_recording() {
    let h = start_harness(40_000);
    let base = start_and_enter_recording(&h, None);
    // 本软件窗口前台（点击「停止录制」按钮）：不录入
    h.own_window.store(true, Ordering::SeqCst);
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::Left, true, base + 100));
    h.service
        .inject_physical_event(mouse_ev(PhysicalMouseButton::Left, false, base + 130));
    std::thread::sleep(Duration::from_millis(80));
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.action_count, 0, "自身窗口点击不得进入录制结果");
    assert!(
        st.ignored_breakdown
            .get("self_window")
            .copied()
            .unwrap_or(0)
            >= 2
    );

    // 切到目标应用：正常录制
    h.own_window.store(false, Ordering::SeqCst);
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, true, base + 200));
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, false, base + 240));
    wait_until("target app key recorded", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 1
    });

    // 隐藏到托盘（主窗口失焦/不可见，不再处于前台）：录制继续，不取消
    h.own_window.store(true, Ordering::SeqCst);
    let st = h.service.get_recording_state().unwrap();
    assert_eq!(st.phase, RecordingPhaseDto::Recording);
    h.own_window.store(false, Ordering::SeqCst);
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, true, base + 300));
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, false, base + 340));
    wait_until("second action recorded", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 2
    });
    let summary = h.service.stop_recording().unwrap();
    assert_eq!(summary.action_count, 2);
    let steps = {
        let detail = h
            .service
            .save_recorded_macro("自身窗口过滤".to_string())
            .unwrap();
        match &detail.program.root {
            IrNode::Sequence { steps } => steps.clone(),
            _ => panic!("root must sequence"),
        }
    };
    assert_eq!(
        steps,
        vec![
            IrNode::KeyTap {
                key: core_types::KeyRef::named("A"),
                hold_ms: Some(40)
            },
            IrNode::DelayMs { ms: 60 },
            IrNode::KeyTap {
                key: core_types::KeyRef::named("B"),
                hold_ms: Some(40)
            },
        ]
    );
}

#[test]
fn emergency_stop_profile_switch_master_disable_and_delete_cancel_recording() {
    let h = start_harness(60_000);
    let macro_id = create_static_macro(&h.service, "待删除宏");
    let p2 = h
        .service
        .create_profile("第二套".to_string(), None)
        .unwrap()
        .id;
    h.service.set_master_enabled(true).unwrap();

    // 1) 急停取消录制
    let base = start_and_enter_recording(&h, None);
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x41, 0x1E, false, base + 140));
    std::thread::sleep(Duration::from_millis(60));
    h.service.emergency_stop().unwrap();
    wait_until("emergency stop cancels recording", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        s.phase == RecordingPhaseDto::Idle && !s.has_recording
    });

    // 2) 切换方案取消录制
    h.service.set_master_enabled(true).unwrap();
    h.clock.advance_ms(1_000);
    let base = start_and_enter_recording(&h, None);
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x42, 0x30, false, base + 140));
    std::thread::sleep(Duration::from_millis(60));
    h.service.switch_profile(p2).unwrap();
    wait_until("profile switch cancels recording", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        s.phase == RecordingPhaseDto::Idle && !s.has_recording
    });

    // 3) 关闭总开关取消录制
    h.clock.advance_ms(1_000);
    let base = start_and_enter_recording(&h, None);
    h.service
        .inject_physical_event(key_ev(0x43, 0x2E, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x43, 0x2E, false, base + 140));
    std::thread::sleep(Duration::from_millis(60));
    h.service.set_master_enabled(false).unwrap();
    wait_until("master disable cancels recording", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        s.phase == RecordingPhaseDto::Idle && !s.has_recording
    });

    // 4) 删除宏取消录制
    h.clock.advance_ms(1_000);
    let base = start_and_enter_recording(&h, None);
    h.service
        .inject_physical_event(key_ev(0x44, 0x23, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x44, 0x23, false, base + 140));
    std::thread::sleep(Duration::from_millis(60));
    h.service.delete_macro(macro_id, true).unwrap();
    wait_until("delete macro cancels recording", 2_000, || {
        let s = h.service.get_recording_state().unwrap();
        s.phase == RecordingPhaseDto::Idle && !s.has_recording
    });

    // 门控已清除：再次开始录制可正常进行（非残留“宏不触发”状态）
    h.clock.advance_ms(1_000);
    let base = start_and_enter_recording(&h, None);
    h.service
        .inject_physical_event(key_ev(0x45, 0x12, true, base + 100));
    h.service
        .inject_physical_event(key_ev(0x45, 0x12, false, base + 140));
    wait_until("recording works after cancel paths", 2_000, || {
        h.service.get_recording_state().unwrap().action_count == 1
    });
    let summary = h.service.stop_recording().unwrap();
    assert_eq!(summary.action_count, 1);
    h.sink.assert_no_stuck_inputs();
}
