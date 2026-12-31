//! Tauri 2 桌面壳入口：注册全部 56 个 command（42 个阶段 0 冻结命令 + 阶段 2～4 增补的按键识别/按键高亮、录制器、XMBC 配置导入、自动切换与临时层命令）、事件转发（含 `engine://key-flash`）、系统托盘、非抢焦点提示、单实例与 UAC 交接。

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use app_service::{AppService, AppServiceOptions};
use core_types::ApiError;
use serde_json::{json, Value};
use tauri::{Manager, RunEvent, WindowEvent};

mod commands;
mod shell;

const SINGLE_INSTANCE_RETRY_MAX_WAIT: Duration = Duration::from_millis(1_500);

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

/// 壳层窗口失焦/最小化/隐藏到托盘时的即时关闭入口（幂等；后台线程执行，绝不阻塞主线程）。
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

    // 主窗口可见、未最小化且前台聚焦判定（自检模拟鼠标动作与识别模式前台门控共用；主窗口句柄在 setup 时绑定）。
    let main_window_check_cell: Arc<OnceLock<tauri::AppHandle>> = handle_cell.clone();
    let fg_check = move || {
        main_window_check_cell
            .get()
            .and_then(|h| h.get_webview_window("main"))
            .map(|w| {
                w.is_visible().unwrap_or(false)
                    && !w.is_minimized().unwrap_or(false)
                    && w.is_focused().unwrap_or(false)
            })
            .unwrap_or(false)
    };

    let service = match AppService::start(AppServiceOptions::production(
        event_sink,
        shell_hooks.clone(),
        Arc::new(fg_check),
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
                main_win.on_window_event(move |event| {
                    match event {
                        WindowEvent::CloseRequested { api, .. } => {
                            if !flags_close
                                .allow_exit
                                .load(std::sync::atomic::Ordering::SeqCst)
                            {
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
                            notify_identification_foreground_lost(&app_for_window);
                        }
                        WindowEvent::Resized(_) => {
                            if let Some(w) = app_for_window.get_webview_window("main") {
                                if w.is_minimized().unwrap_or(false) {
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
}
