//! Tauri 2 桌面壳入口：注册全部 56 个 command（42 个阶段 0 冻结命令 + 阶段 2～4 增补的按键识别/按键高亮、录制器、XMBC 配置导入、自动切换与临时层命令）、事件转发（含 `engine://key-flash`）、系统托盘、非抢焦点提示、单实例与 UAC 交接。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use app_service::{AppService, AppServiceOptions};
use core_types::ApiError;
use serde_json::{json, Value};
use tauri::{Manager, RunEvent, WindowEvent};

mod commands;
mod shell;

const SINGLE_INSTANCE_RETRY_MAX_WAIT: Duration = Duration::from_millis(1_500);
/// `Focused(false)` 延迟复核窗口：过滤 WebView2 子窗口持有键盘焦点导致的顶层 HWND `WM_KILLFOCUS`。
const FOCUS_LOSS_CLOSE_DELAY: Duration = Duration::from_millis(100);

/// `Focused(false)` 延迟关闭代次：窗口重新获得焦点或执行立即关闭时递增，使在途延迟任务失效。
#[derive(Default)]
struct FocusLossEpoch(AtomicU64);

impl FocusLossEpoch {
    fn bump(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn is_current(&self, expected_epoch: u64) -> bool {
        self.0.load(Ordering::SeqCst) == expected_epoch
    }
}

/// 后台线程执行：延迟 `delay` 后复核代次与系统级前台检查，只有确认系统前台已离开主窗口才返回 true。
fn run_delayed_focus_loss_check<F>(
    epoch: &FocusLossEpoch,
    expected_epoch: u64,
    delay: Duration,
    foreground_check: &F,
) -> bool
where
    F: Fn() -> bool + ?Sized,
{
    std::thread::sleep(delay);
    epoch.is_current(expected_epoch) && !foreground_check()
}

use shell::{
    acquire_single_instance_with_retry, show_native_message,
    store_single_instance_guard_on_main_thread, TauriEventSink, TauriShellHooks,
};

/// 返回后端构建与契约信息（供“关于”页与自检展示复用）。
pub fn backend_contract_info() -> Value {
    let data_dir = app_service::default_app_data_dir();
    json!({
        "appVersion": env!("CARGO_PKG_VERSION"),
        "irVersion": core_types::IR_VERSION,
        "schemaVersion": core_types::CONFIG_SCHEMA_VERSION,
        "dataDir": data_dir.to_string_lossy(),
    })
}

/// 管理员重启后是否继续退出旧进程的纯判定（便于不弹 UAC 的单元测试覆盖取消分支）。
#[derive(Debug, Clone, PartialEq)]
pub enum AdminRestartDecision {
    ContinueOldInstance(ApiError),
    ProceedShutdownOnMainThread,
}

pub fn decide_admin_restart_after_launch(result: Result<(), ApiError>) -> AdminRestartDecision {
    match result {
        Ok(()) => AdminRestartDecision::ProceedShutdownOnMainThread,
        Err(e) => AdminRestartDecision::ContinueOldInstance(e),
    }
}

/// 壳层窗口最小化/隐藏到托盘/CloseRequested 的即时关闭入口，以及失焦延迟复核确认后的关闭入口（幂等，不阻塞主线程）。
fn notify_identification_foreground_lost(app: &tauri::AppHandle) {
    let Some(svc) = app.try_state::<Arc<AppService>>() else {
        return;
    };
    if !svc.mouse_identification_active() {
        return;
    }
    let svc = Arc::clone(&svc);
    tauri::async_runtime::spawn_blocking(move || {
        svc.notify_main_window_foreground_lost();
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = win_platform::dpi::init_dpi_awareness_per_monitor_v2();

    // 单实例 Mutex：主线程获取并保存在 thread_local（`SingleInstanceGuard` 非 Send）。
    // 最多短间隔重试 1.5 秒：既能吸收正常 UAC 交接窗口，又避免普通重复双击空等 5 秒误以为无响应。
    let guard = match acquire_single_instance_with_retry(
        app_service::SINGLE_INSTANCE_MUTEX_NAME,
        SINGLE_INSTANCE_RETRY_MAX_WAIT,
    ) {
        Ok(Some(g)) => g,
        Ok(None) => {
            show_native_message(
                "MacroBridge 已在运行",
                "检测到 MacroBridge 已有实例正在运行（或正处于管理员重启交接中）。请查看系统托盘图标，勿重复启动。",
                false,
            );
            return;
        }
        Err(e) => {
            show_native_message(
                "MacroBridge 启动失败",
                &format!("获取单实例互斥锁失败：{e}"),
                true,
            );
            return;
        }
    };
    store_single_instance_guard_on_main_thread(guard);

    // 服务在事件循环启动前完成创建与 `.manage` 注册，WebView 首屏 invoke 零竞态；
    // `EventSink`/`ShellHooks` 通过 `OnceLock<AppHandle>` 在 setup 时绑定真实 AppHandle。
    let handle_cell: Arc<OnceLock<tauri::AppHandle>> = Arc::new(OnceLock::new());
    let service_cell: Arc<OnceLock<std::sync::Weak<AppService>>> = Arc::new(OnceLock::new());
    let profile_overlay = match win_platform::overlay_toast::ToastOverlay::start() {
        Ok(overlay) => Some(overlay),
        Err(e) => {
            tracing::warn!(
                "原生方案切换提示浮层初始化失败（将回退 WebView 提示）：{} {}",
                e.code,
                e.message
            );
            None
        }
    };
    let shell_hooks = Arc::new(TauriShellHooks {
        handle: handle_cell.clone(),
        service: service_cell.clone(),
        last_tray_signature: Mutex::new(String::new()),
        profile_overlay,
    });
    let event_sink = Arc::new(TauriEventSink {
        handle: handle_cell.clone(),
    });

    // 主窗口可见、未最小化且系统前台属于主窗口窗口树（自检模拟鼠标动作、50ms 观察线程与识别门控共用；
    // 不使用 `w.is_focused()`，避免 WebView2 子窗口持焦点时顶层 HWND 收 WM_KILLFOCUS 误判失焦）。
    let main_window_check_cell: Arc<OnceLock<tauri::AppHandle>> = handle_cell.clone();
    let fg_check: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        let Some(h) = main_window_check_cell.get() else {
            return false;
        };
        let Some(w) = h.get_webview_window("main") else {
            return false;
        };
        let visible = w.is_visible().unwrap_or(false);
        let minimized = w.is_minimized().unwrap_or(true);
        let Ok(hwnd) = w.hwnd() else {
            return false;
        };
        win_platform::foreground::main_window_is_system_foreground(
            hwnd.0 as isize,
            visible,
            minimized,
        )
    });
    let fg_check_for_window = fg_check.clone();

    let service = match AppService::start(AppServiceOptions::production(
        event_sink,
        shell_hooks.clone(),
        fg_check,
    )) {
        Ok(s) => s,
        Err(e) => {
            shell::release_single_instance_guard_on_main_thread();
            show_native_message(
                "MacroBridge 启动失败",
                &format!("{}: {}", e.code, e.message),
                true,
            );
            return;
        }
    };
    let _ = service_cell.set(Arc::downgrade(&service));

    let flags = Arc::new(shell::ShellFlags::default());
    let flags_for_window = flags.clone();
    let flags_for_event_loop = flags.clone();

    tracing::info!("starting MacroBridge desktop shell");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(flags)
        .manage(service)
        .setup(move |app| {
            let h = app.handle().clone();
            let _ = handle_cell.set(h);
            shell_hooks.refresh_tray();

            let flags_close = flags_for_window.clone();
            if let Some(main_win) = app.get_webview_window("main") {
                let app_for_window = app.handle().clone();
                let focus_epoch = Arc::new(FocusLossEpoch::default());
                main_win.on_window_event(move |event| {
                    match event {
                        WindowEvent::CloseRequested { api, .. } => {
                            if !flags_close
                                .allow_exit
                                .load(std::sync::atomic::Ordering::SeqCst)
                            {
                                focus_epoch.bump();
                                api.prevent_close();
                                if let Some(w) = app_for_window.get_webview_window("main") {
                                    let _ = w.hide();
                                }
                                // 主窗口隐藏到托盘：立即强制关闭方案页按键识别模式并恢复鼠标默认行为。
                                notify_identification_foreground_lost(&app_for_window);
                                let notice_once = flags_close
                                    .close_to_tray_notice_shown
                                    .swap(true, std::sync::atomic::Ordering::SeqCst);
                                if !notice_once {
                                    let ah = app_for_window.clone();
                                    let _ = app_for_window.run_on_main_thread(move || {
                                        shell::show_native_toast(
                                            &ah,
                                            "MacroBridge 已最小化到系统托盘，可通过托盘菜单恢复或退出",
                                        );
                                    });
                                }
                            }
                        }
                        WindowEvent::Focused(false) => {
                            // WebView2 子窗口拿键盘焦点时顶层 HWND 也会收到 Focused(false)/WM_KILLFOCUS：
                            // 投递后台线程延迟 100ms 复核系统级前台，确认系统前台不再属于主窗口才关闭。
                            let expected_epoch = focus_epoch.bump();
                            let active = app_for_window
                                .try_state::<Arc<AppService>>()
                                .map(|svc| svc.mouse_identification_active())
                                .unwrap_or(false);
                            if active {
                                let ah = app_for_window.clone();
                                let epoch = focus_epoch.clone();
                                let check = fg_check_for_window.clone();
                                let _ = std::thread::spawn(move || {
                                    if run_delayed_focus_loss_check(
                                        &epoch,
                                        expected_epoch,
                                        FOCUS_LOSS_CLOSE_DELAY,
                                        check.as_ref(),
                                    ) {
                                        if let Some(svc) = ah.try_state::<Arc<AppService>>() {
                                            svc.notify_main_window_foreground_lost();
                                        }
                                    }
                                });
                            }
                        }
                        WindowEvent::Focused(true) => {
                            // 重新获得顶层焦点：立即取消尚未执行的延迟关闭。
                            focus_epoch.bump();
                        }
                        WindowEvent::Resized(_) => {
                            if let Some(w) = app_for_window.get_webview_window("main") {
                                if w.is_minimized().unwrap_or(false) {
                                    focus_epoch.bump();
                                    notify_identification_foreground_lost(&app_for_window);
                                }
                            }
                        }
                        _ => {}
                    }
                });
            }

            if let Err(err) = shell::setup_tray(app.handle()) {
                show_native_message(
                    "MacroBridge 托盘初始化提示",
                    &format!("托盘初始化失败：{err}（主窗口仍可正常使用）"),
                    false,
                );
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_adapters,
            commands::detect_source,
            commands::parse_source,
            commands::list_macros,
            commands::get_macro,
            commands::save_macro_candidate,
            commands::save_macro_candidates,
            commands::apply_macro_ir_draft,
            commands::recompile_macro_from_xmbc,
            commands::duplicate_macro,
            commands::rename_macro,
            commands::delete_macro,
            commands::export_macro_xmbc,
            commands::list_profiles,
            commands::create_profile,
            commands::rename_profile,
            commands::delete_profile,
            commands::reorder_profiles,
            commands::upsert_binding,
            commands::remove_binding,
            commands::create_profile_layer,
            commands::update_profile_layer,
            commands::delete_profile_layer,
            commands::switch_profile,
            commands::switch_profile_relative,
            commands::set_master_enabled,
            commands::emergency_stop,
            commands::get_engine_status,
            commands::list_running_tasks,
            commands::stop_task,
            commands::dry_run_macro,
            commands::test_macro_live,
            commands::cancel_live_test,
            commands::get_recent_logs,
            commands::clear_runtime_logs,
            commands::get_settings,
            commands::update_settings,
            commands::restart_as_admin,
            commands::export_config_bundle,
            commands::preview_import_bundle,
            commands::commit_import_bundle,
            commands::start_input_self_test,
            commands::stop_input_self_test,
            commands::test_simulate_mouse_action,
            commands::cancel_request,
            commands::set_key_flash_enabled,
            commands::set_mouse_identification_mode,
            commands::get_auto_switch_status,
            commands::unlock_auto_switch,
            commands::update_profile_auto_switch_rule,
            commands::preview_xmbc_config_file,
            commands::commit_xmbc_config_import,
            commands::start_recording,
            commands::stop_recording,
            commands::get_recording_state,
            commands::save_recorded_macro,
            commands::prepare_external_launch_authorization,
            commands::authorize_external_launch,
            commands::revoke_external_launch,
            commands::set_external_launch_enabled,
        ])
        .build(tauri::generate_context!())
        .expect("error while building MacroBridge Tauri application");

    app.run(move |handle, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            if !flags_for_event_loop
                .allow_exit
                .load(std::sync::atomic::Ordering::SeqCst)
                && code.is_none()
            {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            // 主线程 Exit 回调绝不调用会 request-reply / join 的 `svc.shutdown()`。
            // 正常退出（托盘/重启管理员）已由后台工作线程完成 shutdown；异常退出只做非阻塞安全兜底。
            if !flags_for_event_loop
                .shutdown_done
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                if let Some(svc) = handle.try_state::<Arc<AppService>>() {
                    if !svc.is_shutdown_done() {
                        svc.request_nonblocking_shutdown();
                    }
                }
                if !flags_for_event_loop
                    .exit_stuck_released
                    .swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    let _ = win_platform::send_input_backend::release_stuck_common_inputs();
                }
            }
            shell::release_single_instance_guard_on_main_thread();
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_info_shape() {
        let info = backend_contract_info();
        assert_eq!(info["irVersion"], 1);
        assert_eq!(info["schemaVersion"], 1);
        assert_eq!(SINGLE_INSTANCE_RETRY_MAX_WAIT, Duration::from_millis(1_500));
    }

    #[test]
    fn custom_windows_manifest_declares_uiaccess_and_common_controls() {
        let manifest = include_str!("../windows/app.manifest");
        assert!(manifest.contains(r#"uiAccess="true""#));
        assert!(manifest.contains(r#"level="asInvoker""#));
        assert!(manifest.contains("Microsoft.Windows.Common-Controls"));
        assert!(
            !manifest.contains("requireAdministrator"),
            "日常双击启动不得弹 UAC（必须是 asInvoker）"
        );
        assert!(
            manifest.contains("<trustInfo") && manifest.contains("<compatibility"),
            "必须同时保留 trustInfo 与 Win10/11 compatibility 声明"
        );

        // debug/test 构建使用 uiAccess="false" 的开发清单（保留 Common-Controls 与 asInvoker），
        // 避免未签名/根链未信任的测试可执行文件被 Windows 以错误 740 拒绝启动。
        let dev_manifest = include_str!("../windows/app.dev.manifest");
        assert!(dev_manifest.contains(r#"uiAccess="false""#));
        assert!(dev_manifest.contains(r#"level="asInvoker""#));
        assert!(dev_manifest.contains("Microsoft.Windows.Common-Controls"));
        assert!(!dev_manifest.contains(r#"uiAccess="true""#));
    }

    #[test]
    fn admin_restart_cancel_keeps_old_instance_running() {
        let cancel = core_types::ApiError::new(core_types::error_codes::UAC_CANCELLED, "cancelled");
        assert_eq!(
            decide_admin_restart_after_launch(Err(cancel.clone())),
            AdminRestartDecision::ContinueOldInstance(cancel)
        );
        let failed = core_types::ApiError::new(core_types::error_codes::ELEVATION_FAILED, "fail");
        assert_eq!(
            decide_admin_restart_after_launch(Err(failed.clone())),
            AdminRestartDecision::ContinueOldInstance(failed)
        );
        assert_eq!(
            decide_admin_restart_after_launch(Ok(())),
            AdminRestartDecision::ProceedShutdownOnMainThread
        );
    }

    #[test]
    fn wm_killfocus_with_main_window_tree_foreground_keeps_identification_open() {
        const MAIN_HWND: isize = 0x1000;
        const WEBVIEW_CHILD_HWND: isize = 0x2000;
        const CURRENT_PID: u32 = 5151;

        for foreground_hwnd in [MAIN_HWND, WEBVIEW_CHILD_HWND] {
            // 模拟顶层 HWND 收到 WM_KILLFOCUS（Tao is_focused 已为 false），但系统前台仍在主窗口/WebView 子窗口。
            let system_foreground = move || {
                win_platform::foreground::is_main_window_tree_foreground(
                    MAIN_HWND,
                    Some(foreground_hwnd),
                    Some(MAIN_HWND),
                    Some(CURRENT_PID),
                    CURRENT_PID,
                    true,
                    false,
                )
            };
            assert!(system_foreground());

            let epoch = FocusLossEpoch::default();
            let expected = epoch.bump(); // Focused(false)
            let mut identification_active = true;
            if run_delayed_focus_loss_check(
                &epoch,
                expected,
                Duration::from_millis(10),
                &system_foreground,
            ) {
                identification_active = false;
            }
            assert!(
                identification_active,
                "系统前台仍指向主窗口/WebView 子窗口时，WM_KILLFOCUS 不得关闭识别"
            );
        }
    }

    #[test]
    fn real_switch_to_other_process_closes_on_100ms_recheck() {
        use std::sync::mpsc;
        use std::time::Instant;

        const MAIN_HWND: isize = 0x1000;
        const CURRENT_PID: u32 = 5151;

        let epoch = Arc::new(FocusLossEpoch::default());
        let expected = epoch.bump(); // Focused(false)
        let epoch_for_thread = epoch.clone();
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        let _ = std::thread::spawn(move || {
            // 前台为其他进程窗口（PID 不同、根句柄不同）。
            let check = || {
                win_platform::foreground::is_main_window_tree_foreground(
                    MAIN_HWND,
                    Some(0x9000),
                    Some(0x9000),
                    Some(CURRENT_PID + 99),
                    CURRENT_PID,
                    true,
                    false,
                )
            };
            if run_delayed_focus_loss_check(
                &epoch_for_thread,
                expected,
                FOCUS_LOSS_CLOSE_DELAY,
                &check,
            ) {
                let _ = tx.send(Instant::now());
            }
        });

        let closed_at = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("真实切到其他进程窗口后必须在延迟复核后关闭识别");
        let elapsed = closed_at.duration_since(started);
        assert!(
            elapsed >= Duration::from_millis(90) && elapsed < Duration::from_millis(400),
            "关闭应在 100ms 延迟复核点附近发生，实际 {elapsed:?}"
        );
    }

    #[test]
    fn regaining_focus_before_recheck_cancels_delayed_close() {
        let epoch = Arc::new(FocusLossEpoch::default());
        let expected = epoch.bump();
        let epoch_for_thread = epoch.clone();
        let handle = std::thread::spawn(move || {
            run_delayed_focus_loss_check(
                &epoch_for_thread,
                expected,
                FOCUS_LOSS_CLOSE_DELAY,
                &|| false, // 即使前台检查闭包短暂为 false，代次已失效也不得关闭
            )
        });
        std::thread::sleep(Duration::from_millis(20));
        epoch.bump(); // 模拟 Focused(true) 取消本次延迟关闭
        assert!(!handle.join().unwrap());
    }
}
