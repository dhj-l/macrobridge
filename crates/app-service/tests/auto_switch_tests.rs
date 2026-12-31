//! 阶段 1 按应用自动切换方案集成测试：Mock 前台源 + MockInputSink，绝不真读桌面。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_service::{
    AppService, AppServiceOptions, ForegroundProvider, NoopEventSink, NoopShellHooks,
};
use core_types::{
    error_codes as codes, AppSettings, Binding, ForegroundAppInfo, HookEvent, InputAction, KeyRef,
    ParseOptions, PhysicalMouseButton, PlaybackMode, ProfileAutoSwitchRule, SaveCandidateItem,
    SaveCandidateRequest, SourceInput, TriggerSpec,
};
use engine::test_support::MockInputSink;

struct MockForeground {
    current: Arc<Mutex<Option<ForegroundAppInfo>>>,
    calls: Arc<AtomicUsize>,
}

impl ForegroundProvider for MockForeground {
    fn foreground_app(&self) -> Option<ForegroundAppInfo> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.current.lock().unwrap().clone()
    }
}

struct Harness {
    service: Arc<AppService>,
    sink: MockInputSink,
    fg: Arc<Mutex<Option<ForegroundAppInfo>>>,
    fg_calls: Arc<AtomicUsize>,
    dir_path: std::path::PathBuf,
    _temp: Option<tempfile::TempDir>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.service.shutdown();
    }
}

fn start_harness(
    lock_override: Option<Duration>,
    existing_dir: Option<std::path::PathBuf>,
) -> Harness {
    let sink = MockInputSink::new();
    let (dir_path, temp) = match existing_dir {
        Some(p) => (p, None),
        None => {
            let t = tempfile::tempdir().expect("tempdir");
            (t.path().to_path_buf(), Some(t))
        }
    };
    let current: Arc<Mutex<Option<ForegroundAppInfo>>> = Arc::new(Mutex::new(None));
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(MockForeground {
        current: current.clone(),
        calls: calls.clone(),
    });
    let service = AppService::start(AppServiceOptions {
        data_dir: dir_path.clone(),
        input_sink: Some(Box::new(sink.clone())),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: None,
        event_sink: Arc::new(NoopEventSink),
        shell_hooks: Arc::new(NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: Some(provider),
        auto_switch_lock_override: lock_override,
        startup_item_writer: None,
        external_launcher: None,
    })
    .expect("start app-service");
    Harness {
        service,
        sink,
        fg: current,
        fg_calls: calls,
        dir_path,
        _temp: temp,
    }
}

fn new_harness(lock_override: Option<Duration>) -> Harness {
    start_harness(lock_override, None)
}

fn wait_until<F: Fn() -> bool>(label: &str, timeout_ms: u64, cond: F) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(timeout_ms) {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cond(), "等待超时：{label}（{timeout_ms} ms 内未满足）");
}

fn set_fg(h: &Harness, name: &str, path: &str) {
    *h.fg.lock().unwrap() = Some(ForegroundAppInfo {
        process_name: name.to_string(),
        exe_path: path.to_string(),
    });
}

fn active_profile_id(service: &AppService) -> String {
    service.get_engine_status().unwrap().active_profile_id
}

fn configure_fast_auto_switch(service: &AppService, default_profile_id: &str, enabled: bool) {
    let mut s: AppSettings = service.get_settings().unwrap();
    s.auto_switch.enabled = enabled;
    s.auto_switch.default_profile_id = default_profile_id.to_string();
    s.auto_switch.manual_lock_minutes = 30;
    s.auto_switch.foreground_poll_ms = 100;
    service.update_settings(s).unwrap();
}

fn add_rule(service: &AppService, profile_id: &str, process_names: &[&str], excludes: &[&str]) {
    service
        .update_profile_auto_switch_rule(
            profile_id.to_string(),
            ProfileAutoSwitchRule {
                process_names: process_names.iter().map(|s| (*s).to_string()).collect(),
                exclude_path_substrings: excludes.iter().map(|s| (*s).to_string()).collect(),
            },
        )
        .unwrap();
}

#[test]
fn process_change_auto_switches_persists_and_dedups_same_process() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;
    let p_office = h
        .service
        .create_profile("办公".to_string(), None)
        .unwrap()
        .id;
    add_rule(
        &h.service,
        &p_game,
        &["yuanshen.exe", "game*.exe"],
        &["D:\\Excluded"],
    );
    add_rule(&h.service, &p_office, &["notepad.exe || code.exe"], &[]);
    configure_fast_auto_switch(&h.service, &p_default, true);

    set_fg(&h, "YuanShen.EXE", "C:\\Games\\Genshin\\YuanShen.exe");
    wait_until("auto switch to game profile", 3_000, || {
        active_profile_id(&h.service) == p_game
    });
    let status = h.service.get_engine_status().unwrap();
    assert_eq!(status.active_profile_id, p_game);
    let gen_after_first = status.profile_generation;
    wait_until("activeProfileId persisted to disk", 2_000, || {
        std::fs::read_to_string(h.dir_path.join("config.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .map(|v| v["activeProfileId"] == p_game)
            .unwrap_or(false)
    });

    // 同一进程连续前台不重复触发切换（generation 不增加）
    std::thread::sleep(Duration::from_millis(280));
    let status2 = h.service.get_engine_status().unwrap();
    assert_eq!(
        status2.profile_generation, gen_after_first,
        "同进程连续前台不得重复切换"
    );

    let auto = h.service.get_auto_switch_status().unwrap();
    assert!(auto.enabled);
    assert!(!auto.locked);
    assert_eq!(
        auto.current_foreground_process.as_deref(),
        Some("YuanShen.EXE")
    );
    assert_eq!(auto.matched_profile_id.as_deref(), Some(p_game.as_str()));
    assert!(auto.last_auto_switch_at.is_some());
    assert!(h.fg_calls.load(Ordering::Relaxed) >= 1);

    // 匹配 || 规则
    set_fg(&h, "notepad.exe", "C:\\Windows\\notepad.exe");
    wait_until("auto switch to office profile", 3_000, || {
        active_profile_id(&h.service) == p_office
    });

    // 无规则匹配 → 默认方案回退
    set_fg(&h, "explorer.exe", "C:\\Windows\\explorer.exe");
    wait_until("fallback to default profile", 3_000, || {
        active_profile_id(&h.service) == p_default
    });

    // 路径排除命中 → 不匹配 game 规则，回退默认
    set_fg(&h, "gamea.exe", "d:\\excluded\\gamea.exe");
    wait_until("excluded path falls back to default", 3_000, || {
        active_profile_id(&h.service) == p_default
    });
}

#[test]
fn manual_switch_locks_and_unlock_immediately_switches() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;
    let p_office = h
        .service
        .create_profile("办公".to_string(), None)
        .unwrap()
        .id;
    add_rule(&h.service, &p_game, &["yuanshen.exe"], &[]);
    add_rule(&h.service, &p_office, &["notepad.exe"], &[]);
    configure_fast_auto_switch(&h.service, &p_default, true);

    set_fg(&h, "yuanshen.exe", "C:\\Games\\yuanshen.exe");
    wait_until("auto switch to game", 3_000, || {
        active_profile_id(&h.service) == p_game
    });

    // 手动切回默认方案 → 进入锁定
    let switch_status = h.service.switch_profile(p_default.clone()).unwrap();
    assert!(switch_status.auto_switch_locked);
    let auto = h.service.get_auto_switch_status().unwrap();
    assert!(auto.locked);
    assert!(auto.lock_remaining_sec.unwrap_or(0) > 0);

    // 锁定期间前台变化不自动切
    set_fg(&h, "notepad.exe", "C:\\Windows\\notepad.exe");
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(active_profile_id(&h.service), p_default);

    // 解除锁定后立即重新评估并切换
    let unlocked = h.service.unlock_auto_switch().unwrap();
    assert!(!unlocked.locked);
    assert_eq!(
        unlocked.matched_profile_id.as_deref(),
        Some(p_office.as_str())
    );
    wait_until("unlock immediately switches", 2_000, || {
        active_profile_id(&h.service) == p_office
    });
}

#[test]
fn manual_lock_expires_and_resumes_auto_switch() {
    let h = new_harness(Some(Duration::from_millis(220)));
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;
    let p_office = h
        .service
        .create_profile("办公".to_string(), None)
        .unwrap()
        .id;
    add_rule(&h.service, &p_game, &["yuanshen.exe"], &[]);
    add_rule(&h.service, &p_office, &["notepad.exe"], &[]);
    configure_fast_auto_switch(&h.service, &p_default, true);

    set_fg(&h, "yuanshen.exe", "C:\\Games\\yuanshen.exe");
    wait_until("auto switch to game", 3_000, || {
        active_profile_id(&h.service) == p_game
    });
    let status = h.service.switch_profile(p_default.clone()).unwrap();
    assert!(status.auto_switch_locked);
    set_fg(&h, "notepad.exe", "C:\\Windows\\notepad.exe");
    // 锁定期间不切换
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(active_profile_id(&h.service), p_default);
    // 锁定到期后自动切换
    wait_until("lock expires and auto switches", 3_000, || {
        active_profile_id(&h.service) == p_office
    });
    let auto = h.service.get_auto_switch_status().unwrap();
    assert!(!auto.locked);
    assert!(auto.lock_remaining_sec.is_none());
}

#[test]
fn hotkey_switch_holds_eval_lock_and_is_not_overridden_by_auto_evaluation() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;
    let p_office = h
        .service
        .create_profile("办公".to_string(), None)
        .unwrap()
        .id;
    add_rule(&h.service, &p_game, &["yuanshen.exe"], &[]);
    configure_fast_auto_switch(&h.service, &p_default, true);
    set_fg(&h, "yuanshen.exe", "C:\\Games\\yuanshen.exe");
    wait_until("自动切换到游戏方案", 2_000, || {
        active_profile_id(&h.service) == p_game
    });

    // 前台仍命中 p_game 时，用热键直达切换到 p_office：切换与手动锁定必须原子生效，自动评估不得切回。
    use win_platform::hotkey::HotkeyAction;
    h.service
        .dispatch_hotkey_action(HotkeyAction::DirectProfile(2))
        .unwrap();
    wait_until(
        "热键直达办公方案并设置手动锁定",
        2_000,
        || {
            active_profile_id(&h.service) == p_office
                && h.service.get_auto_switch_status().unwrap().locked
        },
    );
    let auto = h.service.get_auto_switch_status().unwrap();
    assert!(auto.locked, "热键切换属于手动切换，必须设置手动锁定");
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(
        active_profile_id(&h.service),
        p_office,
        "自动评估线程不得覆盖刚发生的热键切换"
    );
    assert!(
        h.service.get_auto_switch_status().unwrap().locked,
        "手动锁定必须保持生效"
    );

    // 快速连按两次 NextProfile：由单一串行工作线程按 FIFO 依次生效（p_office → p_default → p_game）。
    h.service
        .dispatch_hotkey_action(HotkeyAction::NextProfile)
        .unwrap();
    h.service
        .dispatch_hotkey_action(HotkeyAction::NextProfile)
        .unwrap();
    wait_until("快速连按两次 NextProfile 依次生效", 2_000, || {
        active_profile_id(&h.service) == p_game
    });
    assert!(h.service.get_auto_switch_status().unwrap().locked);
}

#[test]
fn disabled_auto_switch_skips_foreground_os_probes() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    configure_fast_auto_switch(&h.service, &p_default, false);
    // 等待关闭配置生效（最多一次进行中的评估完成）
    std::thread::sleep(Duration::from_millis(200));
    let calls_before = h.fg_calls.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(400));
    let calls_after = h.fg_calls.load(Ordering::Relaxed);
    assert_eq!(
        calls_after, calls_before,
        "自动切换关闭时不得周期探测前台窗口（calls_before={calls_before}, calls_after={calls_after}）"
    );

    // 重新开启后恢复探测
    configure_fast_auto_switch(&h.service, &p_default, true);
    wait_until(
        "重新开启自动切换后恢复前台探测",
        2_000,
        || h.fg_calls.load(Ordering::Relaxed) > calls_before,
    );
}

#[test]
fn disabled_and_own_process_never_switch() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;
    add_rule(&h.service, &p_game, &["yuanshen.exe", "*"], &[]);
    configure_fast_auto_switch(&h.service, &p_default, false);
    set_fg(&h, "yuanshen.exe", "C:\\Games\\yuanshen.exe");
    std::thread::sleep(Duration::from_millis(280));
    assert_eq!(active_profile_id(&h.service), p_default);
    assert!(!h.service.get_auto_switch_status().unwrap().enabled);

    configure_fast_auto_switch(&h.service, &p_default, true);
    // 自身进程在前台不触发切换（即使规则为 *）
    let own = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "macrobridge-desktop.exe".to_string());
    set_fg(
        &h,
        &own,
        "C:\\Program Files\\MacroBridge\\macrobridge-desktop.exe",
    );
    std::thread::sleep(Duration::from_millis(280));
    assert_eq!(active_profile_id(&h.service), p_default);
    let auto = h.service.get_auto_switch_status().unwrap();
    assert!(auto.matched_profile_id.is_none());
}

#[test]
fn auto_switch_cancels_running_macro_and_releases_inputs_without_touching_master_or_emergency() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;
    add_rule(&h.service, &p_game, &["yuanshen.exe"], &[]);
    configure_fast_auto_switch(&h.service, &p_default, true);

    // 在默认方案绑定 X1 → 按住 E 5 秒的静态宏
    let macro_detail = h
        .service
        .save_macro_candidate(SaveCandidateRequest {
            input: SourceInput {
                text: "{PRESS}e{WAITMS:5000}{RELEASE}e".to_string(),
                file_name: None,
                declared_source_app: None,
                declared_source_version: None,
            },
            adapter_id: source_xmbc::ADAPTER_ID.to_string(),
            options: ParseOptions::default(),
            item: SaveCandidateItem {
                candidate_key: "xmbc:main".to_string(),
                name: Some("长按E".to_string()),
            },
        })
        .unwrap();
    let mut b = Binding::new(
        "b-x1",
        TriggerSpec::mouse(PhysicalMouseButton::X1),
        PlaybackMode::OnPress,
    );
    b.macro_id = Some(macro_detail.id.clone());
    b.block_original = true;
    h.service.upsert_binding(p_default.clone(), b).unwrap();
    h.service.set_master_enabled(true).unwrap();

    h.service.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        0,
    ));
    wait_until("macro pressed E", 3_000, || {
        h.sink
            .all_actions()
            .iter()
            .any(|a| matches!(a, InputAction::KeyDown { key } if *key == KeyRef::named("E")))
    });
    assert!(!h.sink.currently_held_inputs().is_empty());

    // 前台切到游戏应用 → 自动切到游戏方案（无绑定）→ 取消旧任务并释放 E
    set_fg(&h, "yuanshen.exe", "C:\\Games\\yuanshen.exe");
    wait_until("auto switch cancels running macro", 3_000, || {
        active_profile_id(&h.service) == p_game && h.sink.currently_held_inputs().is_empty()
    });
    h.sink.assert_no_stuck_inputs();
    let actions = h.sink.all_actions();
    assert!(actions
        .iter()
        .any(|a| matches!(a, InputAction::KeyUp { key } if *key == KeyRef::named("E"))));
    wait_until("running tasks cleared", 2_000, || {
        h.service.list_running_tasks().unwrap().is_empty()
    });
    let status = h.service.get_engine_status().unwrap();
    assert!(status.master_enabled, "自动切换不得关闭总开关");
    assert!(!status.emergency_stopped, "自动切换不得触发急停");
}

#[test]
fn emergency_stop_state_preserved_by_auto_switch_and_deleting_rule_profile_is_safe() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;
    let p_temp = h
        .service
        .create_profile("临时".to_string(), None)
        .unwrap()
        .id;
    add_rule(&h.service, &p_game, &["yuanshen.exe"], &[]);
    add_rule(&h.service, &p_temp, &["foo.exe"], &[]);
    configure_fast_auto_switch(&h.service, &p_default, true);

    // 急停后自动切换仍发生，但不得解除急停或打开总开关
    h.service.emergency_stop().unwrap();
    set_fg(&h, "yuanshen.exe", "C:\\Games\\yuanshen.exe");
    wait_until("auto switch under emergency stop", 3_000, || {
        active_profile_id(&h.service) == p_game
    });
    let status = h.service.get_engine_status().unwrap();
    assert!(status.emergency_stopped);
    assert!(!status.master_enabled);

    // 删除被规则引用的方案后前台命中该规则不崩溃，回退默认方案
    set_fg(&h, "foo.exe", "C:\\foo\\foo.exe");
    wait_until("switch to temp rule profile", 3_000, || {
        active_profile_id(&h.service) == p_temp
    });
    h.service.delete_profile(p_temp.clone()).unwrap();
    set_fg(&h, "foo.exe", "C:\\foo\\foo.exe");
    wait_until("deleted rule profile falls back safely", 3_000, || {
        active_profile_id(&h.service) == p_default
    });
    let auto = h.service.get_auto_switch_status().unwrap();
    assert_eq!(auto.current_foreground_process.as_deref(), Some("foo.exe"));
}

#[test]
fn rule_validation_and_settings_round_trip_across_restart() {
    let h = new_harness(None);
    let p_default = h.service.list_profiles().unwrap().active_profile_id;
    let p_game = h
        .service
        .create_profile("游戏".to_string(), None)
        .unwrap()
        .id;

    // 非法规则被拒绝
    let err = h
        .service
        .update_profile_auto_switch_rule(
            p_game.clone(),
            ProfileAutoSwitchRule {
                process_names: vec!["".to_string()],
                exclude_path_substrings: vec![],
            },
        )
        .unwrap_err();
    assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);

    // 非法设置范围被拒绝
    let mut bad = h.service.get_settings().unwrap();
    bad.auto_switch.manual_lock_minutes = 1441;
    assert_eq!(
        h.service.update_settings(bad).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );
    let mut bad = h.service.get_settings().unwrap();
    bad.auto_switch.foreground_poll_ms = 50;
    assert_eq!(
        h.service.update_settings(bad).unwrap_err().code,
        codes::CONFIG_SCHEMA_INVALID
    );

    add_rule(
        &h.service,
        &p_game,
        &["yuanshen.exe || game*.exe"],
        &["D:\\No"],
    );
    configure_fast_auto_switch(&h.service, &p_default, true);
    let mut s = h.service.get_settings().unwrap();
    s.auto_switch.manual_lock_minutes = 0;
    h.service.update_settings(s).unwrap();

    // 保存后重启服务，规则与设置完整还原
    let dir = h.dir_path.clone();
    let mut h = h;
    let kept_temp = h._temp.take();
    h.service.shutdown();
    drop(h);
    let h2 = start_harness(None, Some(dir));
    let _ = &kept_temp;
    let profiles = h2.service.list_profiles().unwrap();
    let p = profiles.profiles.iter().find(|p| p.id == p_game).unwrap();
    assert_eq!(
        p.auto_switch_rule.process_names,
        vec!["yuanshen.exe || game*.exe".to_string()]
    );
    assert_eq!(
        p.auto_switch_rule.exclude_path_substrings,
        vec!["D:\\No".to_string()]
    );
    let s2 = h2.service.get_settings().unwrap();
    assert!(s2.auto_switch.enabled);
    assert_eq!(s2.auto_switch.default_profile_id, p_default);
    assert_eq!(s2.auto_switch.manual_lock_minutes, 0);
    assert_eq!(s2.auto_switch.foreground_poll_ms, 100);
}
