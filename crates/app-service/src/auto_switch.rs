//! 按应用自动切换方案：可注入前台源、监听状态与手动锁定共享状态（阶段 1 V1.1-2）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use core_types::{AppSettings, ForegroundAppInfo, Profile};

use crate::state::lock_or_recover;

/// 可注入的前台应用探测源（生产调用 `win-platform`，测试注入脚本化 Mock，绝不真读桌面）。
pub trait ForegroundProvider: Send + Sync {
    fn foreground_app(&self) -> Option<ForegroundAppInfo>;
}

/// 生产实现：读取当前前台窗口所属进程名与完整 exe 路径。
pub struct WinForegroundProvider;

impl ForegroundProvider for WinForegroundProvider {
    fn foreground_app(&self) -> Option<ForegroundAppInfo> {
        win_platform::foreground::foreground_app_info()
    }
}

/// 无操作实现（测试/关闭 OS 钩子时默认使用，避免触碰真实桌面）。
pub struct NullForegroundProvider;

impl ForegroundProvider for NullForegroundProvider {
    fn foreground_app(&self) -> Option<ForegroundAppInfo> {
        None
    }
}

/// 本软件自身进程名（用于“自身进程在前台时不触发切换”）。
pub fn current_process_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "macrobridge-desktop.exe".to_string())
}

#[derive(Default)]
pub struct AutoSwitchState {
    pub manual_lock_until: Option<Instant>,
    pub lock_forever: bool,
    pub current_foreground_process: Option<String>,
    pub matched_profile_id: Option<String>,
    pub last_auto_switch_at: Option<String>,
    pub warned_missing_default: bool,
}

/// 自动切换共享状态：监听线程、命令入口与引擎宿主共同读写。
pub struct AutoSwitchShared {
    pub state: Mutex<AutoSwitchState>,
    wake_mutex: Mutex<()>,
    wake_cv: Condvar,
    wake_flag: AtomicBool,
    /// 串行化评估/切换，避免监听线程与 `unlock_auto_switch` 并发切换。
    pub eval_lock: Mutex<()>,
    pub provider: Arc<dyn ForegroundProvider>,
    pub own_process_name: String,
}

impl AutoSwitchShared {
    pub fn new(provider: Arc<dyn ForegroundProvider>, own_process_name: String) -> Self {
        Self {
            state: Mutex::new(AutoSwitchState::default()),
            wake_mutex: Mutex::new(()),
            wake_cv: Condvar::new(),
            wake_flag: AtomicBool::new(false),
            eval_lock: Mutex::new(()),
            provider,
            own_process_name,
        }
    }

    /// 立即唤醒监听线程重新评估（前台/设置/规则变化时调用）。
    pub fn notify(&self) {
        self.wake_flag.store(true, Ordering::SeqCst);
        let _guard = lock_or_recover(&self.wake_mutex);
        self.wake_cv.notify_all();
    }

    /// 等待 `timeout` 或被 `notify()` 提前唤醒；返回是否由 notify 唤醒。
    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let mut guard = lock_or_recover(&self.wake_mutex);
        if self.wake_flag.swap(false, Ordering::SeqCst) {
            return true;
        }
        let (g, _) = self
            .wake_cv
            .wait_timeout(guard, timeout)
            .unwrap_or_else(|p| p.into_inner());
        guard = g;
        let _ = &mut guard;
        self.wake_flag.swap(false, Ordering::SeqCst)
    }

    /// 手动切换后设置锁定截止时间（`minutes == 0` 表示一直锁定直到明确解除）。
    pub fn lock_manual(&self, minutes: u32, override_duration: Option<Duration>) {
        let now = Instant::now();
        let mut st = lock_or_recover(&self.state);
        if let Some(d) = override_duration {
            st.lock_forever = false;
            st.manual_lock_until = Some(now + d);
        } else if minutes == 0 {
            st.lock_forever = true;
            st.manual_lock_until = None;
        } else {
            st.lock_forever = false;
            st.manual_lock_until = Some(now + Duration::from_secs(u64::from(minutes) * 60));
        }
    }

    pub fn clear_lock(&self) -> bool {
        let mut st = lock_or_recover(&self.state);
        let was = st.lock_forever || st.manual_lock_until.is_some();
        st.lock_forever = false;
        st.manual_lock_until = None;
        was
    }

    /// 当前是否锁定（顺带清理已到期的定时锁定）。
    pub fn lock_status_now(&self) -> (bool, Option<u64>) {
        let now = Instant::now();
        let mut st = lock_or_recover(&self.state);
        if st.lock_forever {
            return (true, None);
        }
        match st.manual_lock_until {
            Some(until) if now < until => {
                let rem = until.duration_since(now);
                let mut secs = rem.as_secs();
                if rem.subsec_nanos() > 0 {
                    secs = secs.saturating_add(1);
                }
                (true, Some(secs))
            }
            Some(_) => {
                st.manual_lock_until = None;
                (false, None)
            }
            None => (false, None),
        }
    }

    pub fn is_locked_now(&self) -> bool {
        self.lock_status_now().0
    }
}

/// 按当前规则计算“命中方案”（用于状态展示；忽略锁定/禁用/是否当前方案）。
pub fn matched_profile_id(
    profiles: &[Profile],
    settings: &AppSettings,
    foreground: Option<&ForegroundAppInfo>,
    own_process_name: &str,
) -> Option<String> {
    let fg = foreground?;
    let process_name = fg.process_name.trim();
    if process_name.is_empty() {
        return None;
    }
    if same_process(process_name, own_process_name) {
        return None;
    }
    let mut sorted: Vec<&Profile> = profiles.iter().collect();
    sorted.sort_by(|a, b| {
        a.order
            .cmp(&b.order)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    for profile in &sorted {
        if core_types::process_rule_matches(&profile.auto_switch_rule, fg) {
            return Some(profile.id.clone());
        }
    }
    let configured = settings.auto_switch.default_profile_id.trim();
    if !configured.is_empty() && sorted.iter().any(|p| p.id == configured) {
        return Some(configured.to_string());
    }
    sorted.first().map(|p| p.id.clone())
}

fn same_process(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let lower = s.trim().to_lowercase();
        lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
    };
    !a.trim().is_empty() && !b.trim().is_empty() && norm(a) == norm(b)
}
