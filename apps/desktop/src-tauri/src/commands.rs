//! Tauri Command 薄封装（共 60 个命令：42 个阶段 0 冻结命令 + 阶段 2～5 与 V1.2 增补命令；名称、参数 camelCase 映射与返回类型严格对齐 `api.ts`）。
//!
//! 全部声明为 `async fn`；解析、文件 IO、引擎 request-reply 等待一律转入 `spawn_blocking`，
//! 绝不在 Tauri 主线程或 WebView 回调线程执行长耗时操作。

use std::sync::Arc;

use app_service::AppService;
use core_types::dto::{ParseOptionsDto, ParseOutcomeDto, SourceInputDto};
use core_types::{
    AdapterInfo, ApiError, AppSettings, AutoSwitchStatusDto, Binding, DetectionDto, DryRunTraceDto,
    EngineStatusDto, ExportXmbcDto, ExternalLaunchAuthorizationPreviewDto, ImportPreviewDto,
    ImportResolutionDto, LogEntryDto, MacroDetailDto, MacroSummaryDto, Profile,
    ProfileAutoSwitchRule, ProfilesStateDto, RunningTaskDto, SaveCandidateRequest,
    SaveCandidatesRequest, TestSessionDto, TriggerSpec,
};
use tauri::{AppHandle, State};

use crate::shell::{release_single_instance_guard_on_main_thread, ShellFlags};

type ServiceState<'a> = State<'a, Arc<AppService>>;

async fn blocking<F, T>(job: F) -> Result<T, ApiError>
where
    F: FnOnce() -> Result<T, ApiError> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| ApiError::new("INTERNAL_TASK_ERROR", format!("后台任务执行异常：{e}")))?
}

fn arc_svc(s: &ServiceState<'_>) -> Arc<AppService> {
    Arc::clone(s.inner())
}

// ===== 4.1 适配器与解析（3） =====

#[tauri::command]
pub async fn list_adapters(s: ServiceState<'_>) -> Result<Vec<AdapterInfo>, ApiError> {
    s.list_adapters()
}

#[tauri::command]
pub async fn detect_source(
    s: ServiceState<'_>,
    input: SourceInputDto,
) -> Result<Vec<DetectionDto>, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.detect_source(input)).await
}

#[tauri::command]
pub async fn parse_source(
    s: ServiceState<'_>,
    input: SourceInputDto,
    adapter_id: Option<String>,
    options: ParseOptionsDto,
) -> Result<ParseOutcomeDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.parse_source(input, adapter_id, options)).await
}

// ===== 4.2 宏库（10） =====

#[tauri::command]
pub async fn list_macros(s: ServiceState<'_>) -> Result<Vec<MacroSummaryDto>, ApiError> {
    s.list_macros()
}

#[tauri::command]
pub async fn get_macro(s: ServiceState<'_>, id: String) -> Result<MacroDetailDto, ApiError> {
    s.get_macro(id)
}

#[tauri::command]
pub async fn save_macro_candidate(
    s: ServiceState<'_>,
    req: SaveCandidateRequest,
) -> Result<MacroDetailDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.save_macro_candidate(req)).await
}

#[tauri::command]
pub async fn save_macro_candidates(
    s: ServiceState<'_>,
    req: SaveCandidatesRequest,
) -> Result<Vec<MacroDetailDto>, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.save_macro_candidates(req)).await
}

#[tauri::command]
pub async fn apply_macro_ir_draft(
    s: ServiceState<'_>,
    id: String,
    draft_ir: serde_json::Value,
) -> Result<MacroDetailDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.apply_macro_ir_draft(id, draft_ir)).await
}

#[tauri::command]
pub async fn recompile_macro_from_xmbc(
    s: ServiceState<'_>,
    id: String,
    source: String,
) -> Result<MacroDetailDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.recompile_macro_from_xmbc(id, source)).await
}

#[tauri::command]
pub async fn duplicate_macro(
    s: ServiceState<'_>,
    id: String,
    new_name: Option<String>,
) -> Result<MacroDetailDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.duplicate_macro(id, new_name)).await
}

#[tauri::command]
pub async fn rename_macro(
    s: ServiceState<'_>,
    id: String,
    name: String,
) -> Result<MacroDetailDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.rename_macro(id, name)).await
}

#[tauri::command]
pub async fn delete_macro(
    s: ServiceState<'_>,
    id: String,
    unbind_references: Option<bool>,
) -> Result<(), ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.delete_macro(id, unbind_references.unwrap_or(false))).await
}

#[tauri::command]
pub async fn export_macro_xmbc(s: ServiceState<'_>, id: String) -> Result<ExportXmbcDto, ApiError> {
    s.export_macro_xmbc(id)
}

// ===== 4.3 方案与绑定（10） =====

#[tauri::command]
pub async fn list_profiles(s: ServiceState<'_>) -> Result<ProfilesStateDto, ApiError> {
    s.list_profiles()
}

#[tauri::command]
pub async fn create_profile(
    s: ServiceState<'_>,
    name: String,
    copy_from_id: Option<String>,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.create_profile(name, copy_from_id)).await
}

#[tauri::command]
pub async fn rename_profile(
    s: ServiceState<'_>,
    id: String,
    name: String,
    notes: String,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.rename_profile(id, name, notes)).await
}

#[tauri::command]
pub async fn delete_profile(s: ServiceState<'_>, id: String) -> Result<ProfilesStateDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.delete_profile(id)).await
}

#[tauri::command]
pub async fn reorder_profiles(
    s: ServiceState<'_>,
    ordered_ids: Vec<String>,
) -> Result<ProfilesStateDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.reorder_profiles(ordered_ids)).await
}

#[tauri::command]
pub async fn upsert_binding(
    s: ServiceState<'_>,
    profile_id: String,
    binding: Binding,
    layer_id: Option<String>,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.upsert_binding_scoped(profile_id, layer_id, binding)).await
}

#[tauri::command]
pub async fn remove_binding(
    s: ServiceState<'_>,
    profile_id: String,
    binding_id: String,
    layer_id: Option<String>,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.remove_binding_scoped(profile_id, layer_id, binding_id)).await
}

#[tauri::command]
pub async fn create_profile_layer(
    s: ServiceState<'_>,
    profile_id: String,
    name: String,
    hold_trigger: TriggerSpec,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.create_profile_layer(profile_id, name, hold_trigger)).await
}

#[tauri::command]
pub async fn update_profile_layer(
    s: ServiceState<'_>,
    profile_id: String,
    layer_id: String,
    name: String,
    hold_trigger: TriggerSpec,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.update_profile_layer(profile_id, layer_id, name, hold_trigger)).await
}

#[tauri::command]
pub async fn delete_profile_layer(
    s: ServiceState<'_>,
    profile_id: String,
    layer_id: String,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.delete_profile_layer(profile_id, layer_id)).await
}

#[tauri::command]
pub async fn switch_profile(s: ServiceState<'_>, id: String) -> Result<EngineStatusDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.switch_profile(id)).await
}

#[tauri::command]
pub async fn switch_profile_relative(
    s: ServiceState<'_>,
    delta: i32,
) -> Result<EngineStatusDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.switch_profile_relative(delta)).await
}

#[tauri::command]
pub async fn set_master_enabled(
    s: ServiceState<'_>,
    enabled: bool,
) -> Result<EngineStatusDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.set_master_enabled(enabled)).await
}

#[tauri::command]
pub async fn emergency_stop(s: ServiceState<'_>) -> Result<EngineStatusDto, ApiError> {
    let svc = arc_svc(&s);
    blocking(move || svc.emergency_stop()).await
}

// ===== 4.4 运行控制与监控（8） =====

#[tauri::command]
pub async fn get_engine_status(s: ServiceState<'_>) -> Result<EngineStatusDto, ApiError> {
    s.get_engine_status()
}

#[tauri::command]
pub async fn list_running_tasks(s: ServiceState<'_>) -> Result<Vec<RunningTaskDto>, ApiError> {
    s.list_running_tasks()
}

#[tauri::command]
pub async fn stop_task(s: ServiceState<'_>, task_id: String) -> Result<(), ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.stop_task(task_id)).await
}

#[tauri::command]
pub async fn dry_run_macro(
    s: ServiceState<'_>,
    id: String,
    skip_delays: Option<bool>,
) -> Result<DryRunTraceDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.dry_run_macro(id, skip_delays.unwrap_or(true))).await
}

#[tauri::command]
pub async fn test_macro_live(
    s: ServiceState<'_>,
    id: String,
    countdown_ms: u32,
) -> Result<TestSessionDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.test_macro_live(id, countdown_ms)).await
}

#[tauri::command]
pub async fn cancel_live_test(s: ServiceState<'_>, session_id: String) -> Result<(), ApiError> {
    let svc = arc_svc(&s);
    blocking(move || svc.cancel_live_test(session_id)).await
}

#[tauri::command]
pub async fn get_recent_logs(
    s: ServiceState<'_>,
    limit: Option<u32>,
) -> Result<Vec<LogEntryDto>, ApiError> {
    s.get_recent_logs(limit.unwrap_or(100))
}

#[tauri::command]
pub async fn clear_runtime_logs(s: ServiceState<'_>) -> Result<(), ApiError> {
    s.clear_runtime_logs()
}

// ===== 4.5 设置、数据与自检（11） =====

#[tauri::command]
pub async fn get_settings(s: ServiceState<'_>) -> Result<AppSettings, ApiError> {
    s.get_settings()
}

#[tauri::command]
pub async fn update_settings(
    s: ServiceState<'_>,
    patch: AppSettings,
) -> Result<AppSettings, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.update_settings(patch)).await
}

#[tauri::command]
pub async fn restart_as_admin(
    app: AppHandle,
    s: ServiceState<'_>,
    flags: State<'_, Arc<ShellFlags>>,
) -> Result<(), ApiError> {
    let svc = arc_svc(&s);
    // ① 工作线程执行 `restart_process_as_admin`（内部 ShellExecuteW("runas") 阻塞至用户处理 UAC），主线程不卡。
    let launch_result = tauri::async_runtime::spawn_blocking(move || svc.launch_elevated_process())
        .await
        .map_err(|e| {
            ApiError::new(
                core_types::error_codes::ELEVATION_FAILED,
                format!("UAC 工作线程异常：{e}"),
            )
        })?;
    // ② 用户取消（UAC_CANCELLED）或失败：旧实例完全保持原状态继续运行，仅把错误码返回给 UI。
    launch_result?;
    // ③ 仅返回 Ok 后：先在后台工作线程完成停宏释放账本、停钩子/注销热键（不阻塞主线程），
    //    完成后再派发到主线程仅释放 thread_local 单实例 Mutex、置 allow_exit 并退出。
    let svc_bg = arc_svc(&s);
    let flags_bg = flags.inner().clone();
    blocking(move || {
        svc_bg.shutdown();
        flags_bg
            .shutdown_done
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    })
    .await?;
    let flags_main = flags.inner().clone();
    let app_for_main = app.clone();
    app.run_on_main_thread(move || {
        release_single_instance_guard_on_main_thread();
        flags_main
            .allow_exit
            .store(true, std::sync::atomic::Ordering::SeqCst);
        app_for_main.exit(0);
    })
    .map_err(|e| {
        ApiError::new(
            core_types::error_codes::ELEVATION_FAILED,
            format!("主线程交接退出调度失败：{e}"),
        )
    })?;
    Ok(())
}

#[tauri::command]
pub async fn export_config_bundle(s: ServiceState<'_>, path: String) -> Result<(), ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.export_config_bundle(path)).await
}

#[tauri::command]
pub async fn preview_import_bundle(
    s: ServiceState<'_>,
    path: String,
) -> Result<ImportPreviewDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.preview_import_bundle(path)).await
}

#[tauri::command]
pub async fn commit_import_bundle(
    s: ServiceState<'_>,
    preview_token: String,
    resolution: ImportResolutionDto,
) -> Result<(), ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.commit_import_bundle(preview_token, resolution)).await
}

#[tauri::command]
pub async fn start_input_self_test(s: ServiceState<'_>) -> Result<(), ApiError> {
    s.start_input_self_test()
}

#[tauri::command]
pub async fn stop_input_self_test(s: ServiceState<'_>) -> Result<(), ApiError> {
    s.stop_input_self_test()
}

#[tauri::command]
pub async fn test_simulate_mouse_action(
    s: ServiceState<'_>,
    button_number: u8,
) -> Result<(), ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.test_simulate_mouse_action(button_number)).await
}

#[tauri::command]
pub async fn cancel_request(s: ServiceState<'_>, request_id: String) -> Result<(), ApiError> {
    s.cancel_request(request_id)
}

#[tauri::command]
pub async fn set_key_flash_enabled(s: ServiceState<'_>, enabled: bool) -> Result<(), ApiError> {
    s.set_key_flash_enabled(enabled)
}

#[tauri::command]
pub async fn set_mouse_identification_mode(
    s: ServiceState<'_>,
    enabled: bool,
) -> Result<(), ApiError> {
    s.set_mouse_identification_mode(enabled)
}

// ===== 阶段 1 增补：按应用自动切换方案 =====

#[tauri::command]
pub async fn get_auto_switch_status(s: ServiceState<'_>) -> Result<AutoSwitchStatusDto, ApiError> {
    s.get_auto_switch_status()
}

#[tauri::command]
pub async fn unlock_auto_switch(s: ServiceState<'_>) -> Result<AutoSwitchStatusDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.unlock_auto_switch()).await
}

#[tauri::command]
pub async fn update_profile_auto_switch_rule(
    s: ServiceState<'_>,
    profile_id: String,
    rule: ProfileAutoSwitchRule,
) -> Result<Profile, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.update_profile_auto_switch_rule(profile_id, rule)).await
}

// ===== 阶段 2 增补：XMBC 完整配置文件导入 =====

#[tauri::command]
pub async fn preview_xmbc_config_file(
    s: ServiceState<'_>,
    path: String,
) -> Result<core_types::XmbcConfigPreviewDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.preview_xmbc_config_file(path)).await
}

#[tauri::command]
pub async fn commit_xmbc_config_import(
    s: ServiceState<'_>,
    preview_token: String,
    selections: Option<Vec<String>>,
) -> Result<core_types::XmbcConfigCommitResultDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.commit_xmbc_config_import(preview_token, selections)).await
}

// ===== 阶段 3 增补：按键录制器 =====

#[tauri::command]
pub async fn start_recording(
    s: ServiceState<'_>,
    options: Option<core_types::RecordingOptionsDto>,
) -> Result<core_types::RecordingStateDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.start_recording(options)).await
}

#[tauri::command]
pub async fn stop_recording(
    s: ServiceState<'_>,
) -> Result<core_types::RecordingSummaryDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.stop_recording()).await
}

#[tauri::command]
pub async fn get_recording_state(
    s: ServiceState<'_>,
) -> Result<core_types::RecordingStateDto, ApiError> {
    s.get_recording_state()
}

#[tauri::command]
pub async fn save_recorded_macro(
    s: ServiceState<'_>,
    name: String,
) -> Result<core_types::MacroDetailDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.save_recorded_macro(name)).await
}

// ===== V1.2 增补：受控外部程序启动显式授权（4 个命令） =====

#[tauri::command]
pub async fn prepare_external_launch_authorization(
    s: ServiceState<'_>,
    path: String,
) -> Result<ExternalLaunchAuthorizationPreviewDto, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.prepare_external_launch_authorization(path)).await
}

#[tauri::command]
pub async fn authorize_external_launch(
    s: ServiceState<'_>,
    path: String,
) -> Result<AppSettings, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.authorize_external_launch(path)).await
}

#[tauri::command]
pub async fn revoke_external_launch(
    s: ServiceState<'_>,
    path: String,
) -> Result<AppSettings, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.revoke_external_launch(path)).await
}

#[tauri::command]
pub async fn set_external_launch_enabled(
    s: ServiceState<'_>,
    enabled: bool,
) -> Result<AppSettings, ApiError> {
    let svc = s.inner().clone();
    blocking(move || svc.set_external_launch_enabled(enabled)).await
}

/// 供单元测试核对本文件命令函数数量与契约名称完全一致。
#[cfg(test)]
pub fn registered_command_names_in_source_order() -> Vec<&'static str> {
    vec![
        "list_adapters",
        "detect_source",
        "parse_source",
        "list_macros",
        "get_macro",
        "save_macro_candidate",
        "save_macro_candidates",
        "apply_macro_ir_draft",
        "recompile_macro_from_xmbc",
        "duplicate_macro",
        "rename_macro",
        "delete_macro",
        "export_macro_xmbc",
        "list_profiles",
        "create_profile",
        "rename_profile",
        "delete_profile",
        "reorder_profiles",
        "upsert_binding",
        "remove_binding",
        "create_profile_layer",
        "update_profile_layer",
        "delete_profile_layer",
        "switch_profile",
        "switch_profile_relative",
        "set_master_enabled",
        "emergency_stop",
        "get_engine_status",
        "list_running_tasks",
        "stop_task",
        "dry_run_macro",
        "test_macro_live",
        "cancel_live_test",
        "get_recent_logs",
        "clear_runtime_logs",
        "get_settings",
        "update_settings",
        "restart_as_admin",
        "export_config_bundle",
        "preview_import_bundle",
        "commit_import_bundle",
        "start_input_self_test",
        "stop_input_self_test",
        "test_simulate_mouse_action",
        "cancel_request",
        "set_key_flash_enabled",
        "set_mouse_identification_mode",
        "get_auto_switch_status",
        "unlock_auto_switch",
        "update_profile_auto_switch_rule",
        "preview_xmbc_config_file",
        "commit_xmbc_config_import",
        "start_recording",
        "stop_recording",
        "get_recording_state",
        "save_recorded_macro",
        "prepare_external_launch_authorization",
        "authorize_external_launch",
        "revoke_external_launch",
        "set_external_launch_enabled",
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn all_command_names_match_core_ipc_contract_exactly() {
        let ours = super::registered_command_names_in_source_order();
        assert_eq!(ours.len(), 60);
        let mut a = ours.clone();
        let mut b: Vec<&'static str> = core_types::ipc::ALL_COMMAND_NAMES.to_vec();
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b, "壳层注册命令必须与冻结 ALL_COMMAND_NAMES 一一对应");
    }
}
