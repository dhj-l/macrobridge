//! Tauri 壳层与系统集成的非命令部分：事件推送（含阶段 2 增补 engine://key-flash）、托盘菜单、非抢焦点提示小窗、单实例 Mutex 与消息框。

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use app_service::{AppEvent, AppService, EventSink, ShellHooks};
use core_types::{
    EngineStatusDto, ProfileChangedEvent, ProfileSwitchSource, EVENT_ENGINE_STATUS,
    EVENT_KEY_FLASH, EVENT_LOGS, EVENT_PROFILE_CHANGED, EVENT_SELF_TEST, EVENT_TASKS_CHANGED,
};
use tauri::menu::{CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use win_platform::overlay_toast::ToastOverlay;
use win_platform::single_instance::SingleInstanceGuard;

const TRAY_ID: &str = "main-tray";
const TOAST_WINDOW_LABEL: &str = "profile-toast";
static TOAST_GEN: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// `SingleInstanceGuard` 含 `PhantomData<Rc<()>>` 不是 `Send`，只能保存在主线程 thread_local。
    static SINGLE_INSTANCE_GUARD: RefCell<Option<SingleInstanceGuard>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub struct ShellFlags {
    pub allow_exit: AtomicBool,
    pub shutdown_done: AtomicBool,
    pub quit_started: AtomicBool,
    pub exit_stuck_released: AtomicBool,
    pub close_to_tray_notice_shown: AtomicBool,
}

pub fn store_single_instance_guard_on_main_thread(guard: SingleInstanceGuard) {
    SINGLE_INSTANCE_GUARD.with(|slot| {
        *slot.borrow_mut() = Some(guard);
    });
}

pub fn release_single_instance_guard_on_main_thread() {
    SINGLE_INSTANCE_GUARD.with(|slot| {
        if let Some(g) = slot.borrow_mut().take() {
            g.release();
        }
    });
}

/// 新实例启动抢单实例 Mutex：在调用方给定的 `max_wait` 内按 50ms 短间隔重试，超时仍被占用按已有实例处理。
pub fn acquire_single_instance_with_retry(
    name: &str,
    max_wait: Duration,
) -> Result<Option<SingleInstanceGuard>, core_types::ApiError> {
    let start = Instant::now();
    loop {
        match SingleInstanceGuard::acquire(name)? {
            Some(g) => return Ok(Some(g)),
            None => {
                if start.elapsed() >= max_wait {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

pub fn show_native_message(title: &str, body: &str, is_error: bool) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
    };

    let wide_text: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY：wide_text/wide_title 均以 NUL 结尾且在调用期间有效；HWND 传 None 表示无父窗口的系统消息框。
    unsafe {
        let flags = MB_OK
            | if is_error {
                MB_ICONERROR
            } else {
                MB_ICONINFORMATION
            };
        let _ = MessageBoxW(
            None,
            PCWSTR(wide_text.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            flags,
        );
    }
}

/// 把 `AppService` 的类型安全事件翻译为冻结的 `engine://...` 事件名推送。
pub struct TauriEventSink {
    pub handle: Arc<OnceLock<AppHandle>>,
}

impl EventSink for TauriEventSink {
    fn emit_event(&self, event: AppEvent) {
        let Some(h) = self.handle.get() else {
            return;
        };
        match event {
            AppEvent::Status(dto) => {
                let _ = h.emit(EVENT_ENGINE_STATUS, dto);
            }
            AppEvent::ProfileChanged(dto) => {
                let _ = h.emit(EVENT_PROFILE_CHANGED, dto);
            }
            AppEvent::TasksChanged(dto) => {
                let _ = h.emit(EVENT_TASKS_CHANGED, dto);
            }
            AppEvent::Logs(dto) => {
                let _ = h.emit(EVENT_LOGS, dto);
            }
            AppEvent::SelfTest(dto) => {
                let _ = h.emit(EVENT_SELF_TEST, dto);
            }
            AppEvent::KeyFlash(dto) => {
                let _ = h.emit(EVENT_KEY_FLASH, dto);
            }
        }
    }
}

pub struct TauriShellHooks {
    pub handle: Arc<OnceLock<AppHandle>>,
    pub service: Arc<OnceLock<std::sync::Weak<AppService>>>,
    pub last_tray_signature: Mutex<String>,
    /// 应用处于后台（全屏游戏等方式抢占前台）时的原生置顶方案切换浮层；初始化失败为 None（回退 WebView 提示）。
    pub profile_overlay: Option<ToastOverlay>,
}

impl ShellHooks for TauriShellHooks {
    fn on_profile_changed(&self, event: &ProfileChangedEvent) {
        // 主窗口前台时由界面内提示负责（AppShell 的 profile-switch-toast）；
        // 本进程不在前台（隐藏到托盘/全屏游戏覆盖）时，用原生置顶分层浮层在右下角显示 2.5 秒，
        // 层级高于普通窗口且不抢焦点，避免被全屏游戏挡住。引擎线程调用，浮层 show 仅写槽+投递线程消息，非阻塞。
        if !win_platform::foreground::is_foreground_window_owned_by_current_process() {
            if let Some(overlay) = &self.profile_overlay {
                overlay.show_profile_switched(&event.name);
            } else if let Some(h) = self.handle.get() {
                let h2 = h.clone();
                let text = format!("已切换方案：{}", event.name);
                // 回退：原生浮层不可用时沿用 WebView 提示窗（同样不抢焦点）。
                let _ = h.run_on_main_thread(move || {
                    show_native_toast(&h2, &text);
                });
            }
        }
        self.refresh_tray();
    }

    fn on_status_changed(&self, status: &EngineStatusDto) {
        self.refresh_tray_with_status(status);
    }
}

impl TauriShellHooks {
    pub fn refresh_tray(&self) {
        let Some(weak_svc) = self.service.get() else {
            return;
        };
        let Some(svc) = weak_svc.upgrade() else {
            return;
        };
        if let Ok(status) = svc.get_engine_status() {
            self.refresh_tray_with_status(&status);
        }
    }

    /// 托盘 `set_menu` / `set_tooltip` 会内部同步等待主线程，因此一律投递进非阻塞 `run_on_main_thread`
    /// 闭包执行；配置读取与签名去重在闭包外完成，闭包内不持有任何配置锁，调用线程（含引擎线程）零等待。
    fn refresh_tray_with_status(&self, status: &EngineStatusDto) {
        let (Some(h), Some(weak_svc)) = (self.handle.get(), self.service.get()) else {
            return;
        };
        let Some(svc) = weak_svc.upgrade() else {
            return;
        };
        let Ok(profiles) = svc.list_profiles() else {
            return;
        };
        let master_label = if status.master_enabled {
            "开启"
        } else {
            "关闭"
        };
        let tooltip = format!(
            "MacroBridge — {}（总开关：{}）",
            status.active_profile_name, master_label
        );
        let mut sig = format!(
            "{}|{}|{}",
            profiles.active_profile_id, status.master_enabled, tooltip
        );
        for p in &profiles.profiles {
            sig.push_str(&format!("|{}:{}:{}", p.id, p.name, p.order));
        }
        {
            let mut last = match self.last_tray_signature.lock() {
                Ok(g) => g,
                Err(poison) => poison.into_inner(),
            };
            if *last == sig {
                return;
            }
            *last = sig;
        }

        let h2 = h.clone();
        let master_enabled = status.master_enabled;
        let _ = h.run_on_main_thread(move || {
            if let Some(tray) = h2.tray_by_id(TRAY_ID) {
                if let Ok(menu) = build_tray_menu(
                    &h2,
                    &profiles.profiles,
                    &profiles.active_profile_id,
                    master_enabled,
                ) {
                    let _ = tray.set_menu(Some(menu));
                }
                let _ = tray.set_tooltip(Some(tooltip));
            }
        });
    }
}

pub fn build_tray_menu(
    app: &AppHandle,
    profiles: &[core_types::Profile],
    active_profile_id: &str,
    master_enabled: bool,
) -> Result<tauri::menu::Menu<tauri::Wry>, tauri::Error> {
    let mut sorted: Vec<&core_types::Profile> = profiles.iter().collect();
    sorted.sort_by_key(|p| p.order);

    let show_item = MenuItemBuilder::with_id("tray:show-main", "显示主窗口").build(app)?;
    let prev_item = MenuItemBuilder::with_id("tray:prev-profile", "上一套方案").build(app)?;
    let next_item = MenuItemBuilder::with_id("tray:next-profile", "下一套方案").build(app)?;

    let mut profile_items: Vec<tauri::menu::CheckMenuItem<tauri::Wry>> = Vec::new();
    for p in &sorted {
        let item = CheckMenuItemBuilder::with_id(format!("tray:profile:{}", p.id), p.name.clone())
            .checked(p.id == active_profile_id)
            .build(app)?;
        profile_items.push(item);
    }

    let master_item = CheckMenuItemBuilder::with_id("tray:toggle-master", "宏触发总开关")
        .checked(master_enabled)
        .build(app)?;
    let stop_item =
        MenuItemBuilder::with_id("tray:emergency-stop", "急停全部宏（Fail-Closed）").build(app)?;
    let unstick_item = MenuItemBuilder::with_id(
        "tray:release-stuck",
        "解除按键卡死（释放常见修饰键/鼠标键）",
    )
    .build(app)?;
    let quit_item = MenuItemBuilder::with_id("tray:quit", "退出 MacroBridge").build(app)?;

    let mut builder = MenuBuilder::new(app)
        .item(&show_item)
        .separator()
        .item(&prev_item)
        .item(&next_item);
    for item in &profile_items {
        builder = builder.item(item);
    }
    builder = builder
        .separator()
        .item(&master_item)
        .item(&stop_item)
        .separator()
        .item(&unstick_item)
        .item(&quit_item);
    builder.build()
}

pub fn setup_tray(app: &AppHandle) -> Result<(), String> {
    let (profiles, active_id, master) = match app.try_state::<Arc<AppService>>() {
        Some(svc) => {
            let pr = svc.list_profiles().map_err(|e| e.message)?;
            let st = svc.get_engine_status().map_err(|e| e.message)?;
            (pr.profiles, pr.active_profile_id, st.master_enabled)
        }
        None => (Vec::new(), String::new(), false),
    };
    let menu = build_tray_menu(app, &profiles, &active_id, master).map_err(|e| e.to_string())?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("MacroBridge（右键打开菜单）")
        .show_menu_on_left_click(false)
        .on_menu_event(handle_tray_menu_event)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app).map_err(|e| e.to_string())?;
    Ok(())
}

fn handle_tray_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    let id: &str = event.id.as_ref();
    if let Some(profile_id) = id.strip_prefix("tray:profile:") {
        let pid = profile_id.to_string();
        if let Some(svc) = app.try_state::<Arc<AppService>>() {
            let svc = Arc::clone(&svc);
            tauri::async_runtime::spawn_blocking(move || {
                let _ = svc.switch_profile_with_source(&pid, ProfileSwitchSource::Tray);
            });
        }
        return;
    }
    match id {
        "tray:show-main" => show_main_window(app),
        "tray:prev-profile" => {
            if let Some(svc) = app.try_state::<Arc<AppService>>() {
                let svc = Arc::clone(&svc);
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = svc.switch_profile_relative(-1);
                });
            }
        }
        "tray:next-profile" => {
            if let Some(svc) = app.try_state::<Arc<AppService>>() {
                let svc = Arc::clone(&svc);
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = svc.switch_profile_relative(1);
                });
            }
        }
        "tray:toggle-master" => {
            if let Some(svc) = app.try_state::<Arc<AppService>>() {
                let svc = Arc::clone(&svc);
                tauri::async_runtime::spawn_blocking(move || {
                    let cur = svc
                        .get_engine_status()
                        .map(|s| s.master_enabled)
                        .unwrap_or(false);
                    let _ = svc.set_master_enabled(!cur);
                });
            }
        }
        "tray:emergency-stop" => {
            if let Some(svc) = app.try_state::<Arc<AppService>>() {
                let svc = Arc::clone(&svc);
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = svc.emergency_stop();
                });
            }
        }
        "tray:release-stuck" => {
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(e) = win_platform::send_input_backend::release_stuck_common_inputs() {
                    tracing::warn!("release_stuck_common_inputs failed: {e}");
                }
            });
        }
        "tray:quit" => {
            let flags_arc = app
                .try_state::<Arc<ShellFlags>>()
                .map(|s| Arc::clone(s.inner()));
            if let Some(f) = &flags_arc {
                if f.quit_started.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
            let app2 = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                // 停机（含引擎 request-reply 与线程 join）只在后台工作线程执行，主线程绝不等待。
                if let Some(svc) = app2.try_state::<Arc<AppService>>() {
                    // 退出流程 best-effort 关闭方案页按键识别模式并恢复鼠标默认行为（幂等）。
                    let _ = svc.set_mouse_identification_mode(false);
                    svc.shutdown();
                }
                if let Some(f) = &flags_arc {
                    f.shutdown_done.store(true, Ordering::SeqCst);
                }
                finish_safe_exit_on_main_thread(&app2, flags_arc);
            });
        }
        _ => {}
    }
}

/// 后台停机完成后，仅在主线程释放 thread_local 单实例 Mutex 并退出事件循环（无 recv/join）。
fn finish_safe_exit_on_main_thread(app: &AppHandle, flags: Option<Arc<ShellFlags>>) {
    let app_main = app.clone();
    let flags_main = flags.clone();
    let dispatched = app.run_on_main_thread(move || {
        release_single_instance_guard_on_main_thread();
        if let Some(f) = &flags_main {
            f.allow_exit.store(true, Ordering::SeqCst);
        }
        app_main.exit(0);
    });
    if dispatched.is_err() {
        if let Some(f) = flags {
            f.allow_exit.store(true, Ordering::SeqCst);
        }
        app.exit(0);
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 非抢焦点原生提示小窗：以 `visible(false)` + `focused(false)` + `focusable(false)` 创建，
/// `focusable(false)` 在 tao 中设置 `WS_EX_NOACTIVATE` 并以 `SW_SHOWNOACTIVATE` 显示；绝不调用 `set_focus`。
pub fn show_native_toast(app: &AppHandle, text: &str) {
    let gen = TOAST_GEN.fetch_add(1, Ordering::SeqCst);
    if let Some(existing) = app.get_webview_window(TOAST_WINDOW_LABEL) {
        let _ = existing.close();
    }
    let (mut px, mut py) = (1280.0, 680.0);
    if let Ok(Some(mon)) = app.primary_monitor() {
        let pos = mon.position();
        let size = mon.size();
        let x = i64::from(pos.x) + i64::from(size.width) - 420;
        let y = i64::from(pos.y) + i64::from(size.height) - 130;
        px = x.max(0) as f64;
        py = y.max(0) as f64;
    }
    let script = format!(
        "window.__TOAST_TEXT__ = {};",
        serde_json::to_string(text).unwrap_or_else(|_| "\"MacroBridge\"".to_string())
    );
    let built = tauri::WebviewWindowBuilder::new(
        app,
        TOAST_WINDOW_LABEL,
        tauri::WebviewUrl::App("toast.html".into()),
    )
    .title("MacroBridge 提示")
    .inner_size(380.0, 64.0)
    .position(px, py)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .focused(false)
    .focusable(false)
    .initialization_script(script)
    .build();

    if let Ok(win) = built {
        let _ = win.set_focusable(false);
        let _ = win.show();
        let app_for_close = app.clone();
        std::thread::Builder::new()
            .name("macrobridge-toast-close".to_string())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(1_500));
                // 仅当没有更新的提示顶替时才关闭当前提示窗。
                if TOAST_GEN.load(Ordering::SeqCst) != gen {
                    return;
                }
                if let Some(w) = app_for_close.get_webview_window(TOAST_WINDOW_LABEL) {
                    let _ = w.close();
                }
            })
            .ok();
    }
}
