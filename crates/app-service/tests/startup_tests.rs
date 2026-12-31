//! 阶段 5 开机自启集成测试：Mock 启动项写入器验证写入/移除/无变化跳过/失败回滚/只读拒绝/启动对齐，
//! 绝不触碰真实注册表。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use app_service::{AppService, AppServiceOptions, NoopEventSink, NoopShellHooks};
use core_types::error_codes as codes;
use core_types::{ApiError, AppConfig};
use engine::test_support::MockInputSink;
use win_platform::startup::{current_exe_command, StartupItemWriter};

#[derive(Default)]
struct MockStartupWriter {
    calls: Mutex<Vec<String>>,
    fail_enable: AtomicBool,
    fail_disable: AtomicBool,
}

impl MockStartupWriter {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl StartupItemWriter for MockStartupWriter {
    fn enable(&self, command: &str) -> Result<(), ApiError> {
        if self.fail_enable.load(Ordering::SeqCst) {
            return Err(ApiError::new("CONFIG_IO_FAILED", "mock 写入开机启动项失败"));
        }
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(format!("enable:{command}"));
        Ok(())
    }

    fn disable(&self) -> Result<(), ApiError> {
        if self.fail_disable.load(Ordering::SeqCst) {
            return Err(ApiError::new("CONFIG_IO_FAILED", "mock 移除开机启动项失败"));
        }
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push("disable".to_string());
        Ok(())
    }
}

struct Harness {
    service: Arc<AppService>,
    writer: Arc<MockStartupWriter>,
    dir: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.service.shutdown();
    }
}

fn start_with(writer: Arc<MockStartupWriter>, dir: Option<tempfile::TempDir>) -> Harness {
    let dir = dir.unwrap_or_else(|| tempfile::tempdir().expect("tempdir"));
    let sink = MockInputSink::new();
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
        input_sink: Some(Box::new(sink)),
        enable_os_hooks: false,
        enable_os_hotkeys: false,
        enable_disk_logging: false,
        clock: None,
        event_sink: Arc::new(NoopEventSink),
        shell_hooks: Arc::new(NoopShellHooks),
        main_window_foreground_check: Arc::new(|| true),
        ui_access_override: None,
        runtime_test_options: None,
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: Some(writer.clone()),
        external_launcher: None,
    })
    .expect("start app-service");
    Harness {
        service,
        writer,
        dir,
    }
}

fn new_harness() -> Harness {
    start_with(Arc::new(MockStartupWriter::default()), None)
}

fn config_with_launch(dir: &std::path::Path, launch: bool, schema_version: u32) {
    let mut cfg = AppConfig::new_default("2026-12-29T00:00:00Z", "p-startup");
    cfg.settings.launch_at_startup = launch;
    cfg.schema_version = schema_version;
    std::fs::write(
        dir.join("config.json"),
        profile_store::serialize_pretty(&cfg).unwrap(),
    )
    .unwrap();
}

#[test]
fn launch_at_startup_true_writes_quoted_exe_false_removes_and_unchanged_skips() {
    let h = new_harness();
    let s = &h.service;
    let expected_cmd = current_exe_command().unwrap();
    assert!(expected_cmd.starts_with('"') && expected_cmd.ends_with('"'));
    // 初始 launchAtStartup=false 的启动对齐：移除一次（best-effort）
    assert_eq!(h.writer.calls(), vec!["disable".to_string()]);

    let mut patch = s.get_settings().unwrap();
    assert!(!patch.launch_at_startup);
    patch.launch_at_startup = true;
    let saved = s.update_settings(patch.clone()).unwrap();
    assert!(saved.launch_at_startup);
    assert_eq!(
        h.writer.calls(),
        vec!["disable".to_string(), format!("enable:{expected_cmd}")]
    );

    // 值未变化：不重复写入
    s.update_settings(s.get_settings().unwrap()).unwrap();
    assert_eq!(h.writer.calls().len(), 2);

    // false → 移除一次；再次保存 false 不重复移除
    let mut off = s.get_settings().unwrap();
    off.launch_at_startup = false;
    s.update_settings(off).unwrap();
    assert_eq!(
        h.writer.calls(),
        vec![
            "disable".to_string(),
            format!("enable:{expected_cmd}"),
            "disable".to_string()
        ]
    );
    s.update_settings(s.get_settings().unwrap()).unwrap();
    assert_eq!(h.writer.calls().len(), 3);
    assert!(!s.get_settings().unwrap().launch_at_startup);
}

#[test]
fn launch_at_startup_failure_rolls_back_memory_and_disk() {
    let h = new_harness();
    let s = &h.service;
    let disk_before = std::fs::read(h.dir.path().join("config.json")).unwrap();
    h.writer.fail_enable.store(true, Ordering::SeqCst);

    let mut patch = s.get_settings().unwrap();
    patch.launch_at_startup = true;
    let err = s.update_settings(patch).unwrap_err();
    assert_eq!(err.code, codes::CONFIG_IO_FAILED);
    // 失败：内存设置保持旧值、磁盘一字节不变、写入器未被记为成功
    assert!(!s.get_settings().unwrap().launch_at_startup);
    assert_eq!(
        std::fs::read(h.dir.path().join("config.json")).unwrap(),
        disk_before
    );
    assert_eq!(h.writer.calls(), vec!["disable".to_string()]);

    // 写入成功后测试移除失败同样回滚：内存保持 true
    h.writer.fail_enable.store(false, Ordering::SeqCst);
    let mut on = s.get_settings().unwrap();
    on.launch_at_startup = true;
    s.update_settings(on).unwrap();
    assert!(s.get_settings().unwrap().launch_at_startup);
    let calls_after_enable = h.writer.calls().len();

    h.writer.fail_disable.store(true, Ordering::SeqCst);
    let mut off = s.get_settings().unwrap();
    off.launch_at_startup = false;
    let err = s.update_settings(off).unwrap_err();
    assert_eq!(err.code, codes::CONFIG_IO_FAILED);
    assert!(s.get_settings().unwrap().launch_at_startup);
    assert_eq!(h.writer.calls().len(), calls_after_enable);
    let disk_after = std::fs::read_to_string(h.dir.path().join("config.json")).unwrap();
    assert!(disk_after.contains("\"launchAtStartup\": true"));
}

#[test]
fn read_only_rejects_startup_change_and_skips_startup_alignment() {
    let dir = tempfile::tempdir().unwrap();
    config_with_launch(dir.path(), false, 99);
    let writer = Arc::new(MockStartupWriter::default());
    let h = start_with(writer, Some(dir));
    let s = &h.service;
    assert!(s.is_read_only());
    // 只读模式启动对齐跳过，不触碰系统启动项
    assert!(h.writer.calls().is_empty());

    let mut patch = s.get_settings().unwrap();
    patch.launch_at_startup = true;
    let err = s.update_settings(patch).unwrap_err();
    assert_eq!(err.code, codes::CONFIG_READ_ONLY);
    assert!(h.writer.calls().is_empty());
    assert!(!s.get_settings().unwrap().launch_at_startup);

    let logs = s.get_recent_logs(50).unwrap();
    assert!(logs
        .iter()
        .any(|l| l.message.contains("跳过开机启动项对齐")));
}

#[test]
fn startup_alignment_on_start_enables_or_removes_and_failure_only_warns() {
    let expected_cmd = current_exe_command().unwrap();

    // 当前配置 launchAtStartup=true：启动时写入一次
    let dir = tempfile::tempdir().unwrap();
    config_with_launch(dir.path(), true, 1);
    let writer = Arc::new(MockStartupWriter::default());
    let h = start_with(writer, Some(dir));
    assert_eq!(h.writer.calls(), vec![format!("enable:{expected_cmd}")]);
    assert!(h.service.list_profiles().is_ok());
    drop(h);

    // 当前配置 launchAtStartup=false：启动时移除一次
    let dir = tempfile::tempdir().unwrap();
    config_with_launch(dir.path(), false, 1);
    let writer = Arc::new(MockStartupWriter::default());
    let h = start_with(writer, Some(dir));
    assert_eq!(h.writer.calls(), vec!["disable".to_string()]);
    drop(h);

    // 对齐失败：仅写 Warning 日志，不阻塞启动
    let dir = tempfile::tempdir().unwrap();
    config_with_launch(dir.path(), true, 1);
    let writer = Arc::new(MockStartupWriter::default());
    writer.fail_enable.store(true, Ordering::SeqCst);
    let h = start_with(writer, Some(dir));
    assert!(h.service.list_profiles().is_ok());
    let logs = h.service.get_recent_logs(50).unwrap();
    assert!(logs
        .iter()
        .any(|l| l.message.contains("开机启动项对齐失败")));
}
