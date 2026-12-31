//! V1.2 受控外部程序启动的运行时调度与 fail-closed 防护（app-service 侧）。
//!
//! 数据流（ADR 0010）：
//! 1. 引擎执行 `launch_app` 节点时不调用任何 OS API，只经 `EngineNotification::LaunchAppRequested`
//!    发出通知；宿主 `process_notifications` 调用 [`LaunchQueue::enqueue`] 非阻塞投递（队列满/断开记录 Error）。
//! 2. 独立后台线程 `macrobridge-ext-launch` 消费请求并做 **fail-closed** 复核：
//!    总开关必须为 true、路径必须在允许列表（大小写不敏感）、路径语法合法、文件仍存在且为普通 `.exe`
//!    非重解析点、`canonicalize` 一致；任一不满足一律不调用启动器并写 Warning `EXTERNAL_LAUNCH_DENIED`。
//! 3. 同一路径滚动窗口限流：每 60 秒最多 6 次，超限拒绝并写 Warning `EXTERNAL_LAUNCH_RATE_LIMITED`。
//! 4. 授权通过后经注入的 [`ExternalLauncher`] 启动，写 Info `EXTERNAL_LAUNCH_ALLOWED`（不含环境变量等敏感信息）。
//!    启动/失败日志与引擎宿主线程完全解耦，绝不阻塞引擎或 Tauri 主线程。

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_types::error_codes as codes;
use core_types::external_launch::{
    is_external_launch_path_allowed, normalize_external_launch_path,
};
use core_types::{LaunchStyle, LogLevel};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError};
use win_platform::launcher::{resolve_existing_exe_path, ExternalLauncher};

use crate::logging::LogHub;
use crate::state::{lock_or_recover, ConfigState};

/// 同一路径滚动窗口内最多允许启动的次数。
pub const EXTERNAL_LAUNCH_MAX_PER_WINDOW: usize = 6;
/// 限流滚动窗口时长（秒）。
pub const EXTERNAL_LAUNCH_WINDOW_SECS: u64 = 60;
/// 外部启动请求队列容量（>0 防止引擎线程被阻塞；满则记录 Error 并拒绝）。
pub const EXTERNAL_LAUNCH_QUEUE_CAP: usize = 64;

/// 一条外部程序启动请求（由引擎通知转换）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchRequest {
    pub task_id: String,
    pub macro_id: Option<String>,
    pub path: String,
    pub style: LaunchStyle,
    /// 入队时的队列代次；急停/关总闸/切方案/退出会调用 `LaunchQueue::invalidate` 递增代次，
    /// 工作线程处理前比对代次，不一致的旧请求一律拒绝（不调用启动器）。
    pub generation: u64,
}

/// 测试/未注入启动器时的安全默认：永不启动任何进程（fail-closed）。
#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledExternalLauncher;

impl ExternalLauncher for DisabledExternalLauncher {
    fn launch(&self, path: &str, _style: LaunchStyle) -> Result<(), core_types::ApiError> {
        Err(core_types::ApiError::new(
            codes::EXTERNAL_LAUNCH_FAILED,
            format!("当前实例未注入外部程序启动器，已拒绝启动：{path}"),
        ))
    }
}

/// 非阻塞请求队列（克隆安全：内部仅含 crossbeam Sender 与 LogHub）。
#[derive(Clone)]
pub struct LaunchQueue {
    tx: Sender<LaunchRequest>,
    log_hub: Arc<LogHub>,
    generation: Arc<AtomicU64>,
}

impl LaunchQueue {
    pub fn new(log_hub: Arc<LogHub>, capacity: usize) -> (Self, Receiver<LaunchRequest>) {
        let (tx, rx) = crossbeam_channel::bounded(capacity.max(1));
        (
            Self {
                tx,
                log_hub,
                generation: Arc::new(AtomicU64::new(0)),
            },
            rx,
        )
    }

    /// 当前代次（入队时写入请求，工作线程处理前比对）。
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// 使已入队但尚未处理的全部请求失效（急停/关总闸/切方案/退出时调用）。
    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// 供后台工作线程共享读取代次的句柄。
    pub fn generation_handle(&self) -> Arc<AtomicU64> {
        self.generation.clone()
    }

    /// 非阻塞投递：队列满或工作线程断开时必须记录 Error（绝不静默丢、绝不 panic/阻塞）。
    /// 入队时自动携带当前代次（调用方不需要也不应该自行设置）。
    pub fn enqueue(&self, mut req: LaunchRequest) {
        req.generation = self.current_generation();
        match self.tx.try_send(req) {
            Ok(()) => {}
            Err(TrySendError::Full(req)) => {
                self.log_hub.push(
                    LogLevel::Error,
                    Some(codes::EXTERNAL_LAUNCH_QUEUE_FULL.to_string()),
                    format!(
                        "外部程序启动请求队列已满（容量 {EXTERNAL_LAUNCH_QUEUE_CAP}），已拒绝本次启动：宏={} 任务={} 路径={}",
                        req.macro_id.as_deref().unwrap_or("<无>"),
                        req.task_id,
                        req.path
                    ),
                );
            }
            Err(TrySendError::Disconnected(req)) => {
                self.log_hub.push(
                    LogLevel::Error,
                    Some(codes::EXTERNAL_LAUNCH_QUEUE_FULL.to_string()),
                    format!(
                        "外部程序启动工作线程已停止，已拒绝本次启动：宏={} 任务={} 路径={}",
                        req.macro_id.as_deref().unwrap_or("<无>"),
                        req.task_id,
                        req.path
                    ),
                );
            }
        }
    }
}

/// 后台启动工作线程主循环（收到 shutdown 或全部发送端断开即退出）。
pub fn run_launch_worker(
    rx: Receiver<LaunchRequest>,
    shared_config: Arc<Mutex<ConfigState>>,
    launcher: Arc<dyn ExternalLauncher>,
    log_hub: Arc<LogHub>,
    shutdown: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
) {
    let mut recent: HashMap<String, VecDeque<Instant>> = HashMap::new();
    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(req) => {
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                if req.generation != generation.load(Ordering::Acquire) {
                    log_denied(
                        &log_hub,
                        &req,
                        "已急停/停用/切方案/退出，入队请求失效（代次不匹配）",
                    );
                    continue;
                }
                handle_launch_request(
                    req,
                    &shared_config,
                    launcher.as_ref(),
                    &log_hub,
                    &mut recent,
                    Instant::now(),
                );
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn log_denied(log_hub: &LogHub, req: &LaunchRequest, reason: &str) {
    log_hub.push(
        LogLevel::Warning,
        Some(codes::EXTERNAL_LAUNCH_DENIED.to_string()),
        format!(
            "已拒绝启动外部程序（{reason}）：宏={} 任务={} 路径={}",
            req.macro_id.as_deref().unwrap_or("<无>"),
            req.task_id,
            req.path
        ),
    );
}

/// 单条请求的完整 fail-closed 复核 + 限流 + 启动（纯依赖注入，便于单测直接调用）。
pub(crate) fn handle_launch_request(
    req: LaunchRequest,
    shared_config: &Mutex<ConfigState>,
    launcher: &dyn ExternalLauncher,
    log_hub: &LogHub,
    recent: &mut HashMap<String, VecDeque<Instant>>,
    now: Instant,
) {
    let (enabled, allowed) = {
        let st = lock_or_recover(shared_config);
        (
            st.config.settings.external_launch_enabled,
            st.config.settings.external_launch_allowed_paths.clone(),
        )
    };
    if !enabled {
        log_denied(log_hub, &req, "总开关 externalLaunchEnabled 未开启");
        return;
    }
    let normalized = match normalize_external_launch_path(&req.path) {
        Ok(p) => p,
        Err(reason) => {
            log_denied(log_hub, &req, &format!("路径语法非法：{reason}"));
            return;
        }
    };
    let allowed_clone = allowed.clone();
    if !is_external_launch_path_allowed(&allowed, &normalized) {
        let _ = allowed_clone;
        log_denied(
            log_hub,
            &req,
            "路径不在 externalLaunchAllowedPaths 授权列表",
        );
        return;
    }
    // 运行时再次校验文件仍存在、为普通 .exe、非重解析点且规范化一致
    // （防授权后文件被移动/删除/替换为链接或重解析点导致规范化路径变化；不校验文件内容哈希）。

    let verified_path = match resolve_existing_exe_path(&normalized) {
        Ok(p) => p,
        Err(e) => {
            log_denied(log_hub, &req, &format!("运行时文件校验失败：{}", e.message));
            return;
        }
    };
    // 同一路径滚动窗口限流（仅 ASCII 大小写不敏感，避免 Unicode 折叠把不同文件归并到同一 key）。
    let window = Duration::from_secs(EXTERNAL_LAUNCH_WINDOW_SECS);
    let key = verified_path.to_ascii_lowercase();
    recent.retain(|_, q| {
        while let Some(front) = q.front() {
            if now.saturating_duration_since(*front) >= window {
                q.pop_front();
            } else {
                break;
            }
        }
        !q.is_empty()
    });
    let q = recent.entry(key).or_default();
    if q.len() >= EXTERNAL_LAUNCH_MAX_PER_WINDOW {
        log_hub.push(
            LogLevel::Warning,
            Some(codes::EXTERNAL_LAUNCH_RATE_LIMITED.to_string()),
            format!(
                "外部程序启动频率超限（同一路径每 {EXTERNAL_LAUNCH_WINDOW_SECS} 秒最多 {EXTERNAL_LAUNCH_MAX_PER_WINDOW} 次），已拒绝：宏={} 任务={} 路径={verified_path}",
                req.macro_id.as_deref().unwrap_or("<无>"),
                req.task_id
            ),
        );
        return;
    }
    q.push_back(now);
    match launcher.launch(&verified_path, req.style) {
        Ok(()) => {
            log_hub.push(
                LogLevel::Info,
                Some(codes::EXTERNAL_LAUNCH_ALLOWED.to_string()),
                format!(
                    "已授权启动外部程序：{verified_path}（样式={:?}，宏={}，任务={}）",
                    req.style,
                    req.macro_id.as_deref().unwrap_or("<无>"),
                    req.task_id
                ),
            );
        }
        Err(e) => {
            log_hub.push(
                LogLevel::Warning,
                Some(codes::EXTERNAL_LAUNCH_FAILED.to_string()),
                format!(
                    "外部程序启动失败：{verified_path}：{}（宏={}，任务={}）",
                    e.message,
                    req.macro_id.as_deref().unwrap_or("<无>"),
                    req.task_id
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::{ApiError, AppConfig, AppSettings};
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct CountingLauncher {
        calls: AtomicUsize,
        last: Mutex<Option<(String, LaunchStyle)>>,
        fail: AtomicBool,
    }

    impl ExternalLauncher for CountingLauncher {
        fn launch(&self, path: &str, style: LaunchStyle) -> Result<(), ApiError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.last.lock().unwrap() = Some((path.to_string(), style));
            if self.fail.load(Ordering::SeqCst) {
                Err(ApiError::new(codes::EXTERNAL_LAUNCH_FAILED, "模拟启动失败"))
            } else {
                Ok(())
            }
        }
    }

    fn state_with(paths: &[&str], enabled: bool) -> Mutex<ConfigState> {
        let mut cfg = AppConfig::new_default("2026-12-31T00:00:00Z", "p1");
        cfg.settings = AppSettings {
            external_launch_enabled: enabled,
            external_launch_allowed_paths: paths.iter().map(|s| s.to_string()).collect(),
            ..AppSettings::default()
        };
        Mutex::new(ConfigState::from_loaded(cfg, false))
    }

    fn temp_exe() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Probe App.exe");
        std::fs::write(&path, b"MZ").unwrap();
        // CI runner 的 %TEMP% 常含 8.3 短路径（如 RUNNER~1）或重映射目录；生产运行时要求
        // canonicalize 后路径一致（防重定向），测试夹具统一提供已规范化的长路径。
        let canonical = std::fs::canonicalize(&path).unwrap();
        let canonical_text = canonical.to_string_lossy().into_owned();
        let text = canonical_text
            .trim_start_matches(r"\\?\")
            .replace('/', "\\");
        (dir, text)
    }

    fn req(path: &str) -> LaunchRequest {
        LaunchRequest {
            task_id: "task-1".into(),
            macro_id: Some("macro-1".into()),
            path: path.into(),
            style: LaunchStyle::Hidden,
            generation: 0,
        }
    }

    fn count_logs(log_hub: &LogHub, code: &str, level: LogLevel) -> usize {
        log_hub
            .recent(500)
            .into_iter()
            .filter(|l| l.code.as_deref() == Some(code) && l.level == level)
            .count()
    }

    #[test]
    fn denies_when_master_switch_off_and_launcher_not_called() {
        let (_dir, exe) = temp_exe();
        let shared = state_with(&[&exe], false);
        let log = LogHub::new(None);
        let l = CountingLauncher::default();
        let mut recent = HashMap::new();
        handle_launch_request(req(&exe), &shared, &l, &log, &mut recent, Instant::now());
        assert_eq!(l.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_DENIED, LogLevel::Warning),
            1
        );
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_ALLOWED, LogLevel::Info),
            0
        );
    }

    #[test]
    fn allows_when_enabled_and_listed_calls_launcher_once() {
        let (_dir, exe) = temp_exe();
        let shared = state_with(&[&exe], true);
        let log = LogHub::new(None);
        let l = CountingLauncher::default();
        let mut recent = HashMap::new();
        handle_launch_request(req(&exe), &shared, &l, &log, &mut recent, Instant::now());
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        let last = l.last.lock().unwrap().clone().unwrap();
        assert_eq!(last.0, exe);
        assert_eq!(last.1, LaunchStyle::Hidden);
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_ALLOWED, LogLevel::Info),
            1
        );
    }

    #[test]
    fn denies_path_not_in_allowed_list() {
        let (_dir, exe) = temp_exe();
        let other = r"C:\Windows\System32\whoami.exe".to_string();
        let shared = state_with(&[&other], true);
        let log = LogHub::new(None);
        let l = CountingLauncher::default();
        let mut recent = HashMap::new();
        handle_launch_request(req(&exe), &shared, &l, &log, &mut recent, Instant::now());
        assert_eq!(l.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_DENIED, LogLevel::Warning),
            1
        );
    }

    #[test]
    fn denies_after_revoke_and_after_disabling_master() {
        let (_dir, exe) = temp_exe();
        let log = LogHub::new(None);
        let l = CountingLauncher::default();
        let mut recent = HashMap::new();
        let shared = state_with(&[&exe], true);
        handle_launch_request(req(&exe), &shared, &l, &log, &mut recent, Instant::now());
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        // 撤销：清空列表
        shared
            .lock()
            .unwrap()
            .config
            .settings
            .external_launch_allowed_paths
            .clear();
        handle_launch_request(req(&exe), &shared, &l, &log, &mut recent, Instant::now());
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        // 重新加入列表但关闭总闸
        shared
            .lock()
            .unwrap()
            .config
            .settings
            .external_launch_allowed_paths
            .push(exe.clone());
        shared
            .lock()
            .unwrap()
            .config
            .settings
            .external_launch_enabled = false;
        handle_launch_request(req(&exe), &shared, &l, &log, &mut recent, Instant::now());
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_DENIED, LogLevel::Warning),
            2
        );
    }

    #[test]
    fn rate_limits_same_path_to_six_per_minute_but_allows_other_path() {
        let (_dir, exe) = temp_exe();
        let (_dir2, exe2) = temp_exe();
        let shared = state_with(&[&exe, &exe2], true);
        let log = LogHub::new(None);
        let l = CountingLauncher::default();
        let mut recent = HashMap::new();
        let t0 = Instant::now();
        for i in 0..6 {
            handle_launch_request(
                req(&exe),
                &shared,
                &l,
                &log,
                &mut recent,
                t0 + Duration::from_secs(i),
            );
        }
        assert_eq!(l.calls.load(Ordering::SeqCst), 6);
        // 第 7 次同路径在 60 秒窗口内被拒绝
        handle_launch_request(
            req(&exe),
            &shared,
            &l,
            &log,
            &mut recent,
            t0 + Duration::from_secs(7),
        );
        assert_eq!(l.calls.load(Ordering::SeqCst), 6);
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_RATE_LIMITED, LogLevel::Warning),
            1
        );
        // 另一路径不受影响
        handle_launch_request(
            req(&exe2),
            &shared,
            &l,
            &log,
            &mut recent,
            t0 + Duration::from_secs(8),
        );
        assert_eq!(l.calls.load(Ordering::SeqCst), 7);
        // 窗口滑过 60 秒后可再次启动
        handle_launch_request(
            req(&exe),
            &shared,
            &l,
            &log,
            &mut recent,
            t0 + Duration::from_secs(70),
        );
        assert_eq!(l.calls.load(Ordering::SeqCst), 8);
    }

    #[test]
    fn launch_failure_logs_warning_not_panic() {
        let (_dir, exe) = temp_exe();
        let shared = state_with(&[&exe], true);
        let log = LogHub::new(None);
        let l = CountingLauncher::default();
        l.fail.store(true, Ordering::SeqCst);
        let mut recent = HashMap::new();
        handle_launch_request(req(&exe), &shared, &l, &log, &mut recent, Instant::now());
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_FAILED, LogLevel::Warning),
            1
        );
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_ALLOWED, LogLevel::Info),
            0
        );
    }

    #[test]
    fn queue_full_and_disconnected_record_error_and_never_block() {
        let log = Arc::new(LogHub::new(None));
        let (queue, rx) = LaunchQueue::new(log.clone(), 1);
        queue.enqueue(req("C:\\A\\a.exe"));
        queue.enqueue(req("C:\\B\\b.exe")); // 队列满
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_QUEUE_FULL, LogLevel::Error),
            1
        );
        drop(rx);
        queue.enqueue(req("C:\\C\\c.exe")); // 接收端断开
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_QUEUE_FULL, LogLevel::Error),
            2
        );
    }

    #[test]
    fn worker_thread_handles_request_end_to_end() {
        let (_dir, exe) = temp_exe();
        let log = Arc::new(LogHub::new(None));
        let mut cfg = AppConfig::new_default("2026-12-31T00:00:00Z", "p1");
        cfg.settings.external_launch_enabled = true;
        cfg.settings.external_launch_allowed_paths = vec![exe.clone()];
        let shared = Arc::new(Mutex::new(ConfigState::from_loaded(cfg, false)));
        let l = Arc::new(CountingLauncher::default());
        let shutdown = Arc::new(AtomicBool::new(false));
        let (queue, rx) = LaunchQueue::new(log.clone(), 4);
        let generation = queue.generation_handle();
        let handle = std::thread::spawn({
            let shared = shared.clone();
            let l = l.clone();
            let log = log.clone();
            let shutdown = shutdown.clone();
            move || run_launch_worker(rx, shared, l, log, shutdown, generation)
        });
        queue.enqueue(req(&exe));
        for _ in 0..200 {
            if l.calls.load(Ordering::SeqCst) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        shutdown.store(true, Ordering::SeqCst);
        handle.join().unwrap();
    }

    #[test]
    fn invalidate_discards_queued_requests_and_new_generation_still_works() {
        let (_dir, exe) = temp_exe();
        let log = Arc::new(LogHub::new(None));
        let mut cfg = AppConfig::new_default("2026-12-31T00:00:00Z", "p1");
        cfg.settings.external_launch_enabled = true;
        cfg.settings.external_launch_allowed_paths = vec![exe.clone()];
        let shared = Arc::new(Mutex::new(ConfigState::from_loaded(cfg, false)));
        let l = Arc::new(CountingLauncher::default());
        let shutdown = Arc::new(AtomicBool::new(false));
        let (queue, rx) = LaunchQueue::new(log.clone(), 8);
        let generation = queue.generation_handle();
        // 入队多条旧请求后立即失效（工作线程尚未启动，确定性验证代次拒绝）
        queue.enqueue(req(&exe));
        queue.enqueue(req(&exe));
        queue.enqueue(req(&exe));
        assert_eq!(queue.current_generation(), 0);
        queue.invalidate();
        assert_eq!(queue.current_generation(), 1);
        let handle = std::thread::spawn({
            let shared = shared.clone();
            let l = l.clone();
            let log = log.clone();
            let shutdown = shutdown.clone();
            move || run_launch_worker(rx, shared, l, log, shutdown, generation)
        });
        // 等待旧请求全部被消费并记录 Denied
        for _ in 0..200 {
            if count_logs(&log, codes::EXTERNAL_LAUNCH_DENIED, LogLevel::Warning) >= 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            l.calls.load(Ordering::SeqCst),
            0,
            "失效代次的旧请求绝不能调用启动器"
        );
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_ALLOWED, LogLevel::Info),
            0
        );
        assert!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_DENIED, LogLevel::Warning) >= 3,
            "每条失效旧请求都应写 Warning EXTERNAL_LAUNCH_DENIED"
        );
        let denied_has_reason = log.recent(500).into_iter().any(|entry| {
            entry.code.as_deref() == Some(codes::EXTERNAL_LAUNCH_DENIED)
                && entry.message.contains("入队请求失效")
        });
        assert!(denied_has_reason, "Denied 日志应包含失效原因");

        // invalidate 之后新入队的请求（新代次）正常工作
        queue.enqueue(req(&exe));
        for _ in 0..200 {
            if l.calls.load(Ordering::SeqCst) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            count_logs(&log, codes::EXTERNAL_LAUNCH_ALLOWED, LogLevel::Info),
            1
        );
        shutdown.store(true, Ordering::SeqCst);
        handle.join().unwrap();
    }
}
