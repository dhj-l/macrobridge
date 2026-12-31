//! 阶段 4 按住临时层（Fn 层）集成测试：层 CRUD / 层内绑定作用域 / 路由热更新 / 引擎真实事件流。
//!
//! 全部使用 `MockInputSink` 与 `enable_os_hooks=false`，绝不触碰真实 OS 键鼠。

use std::sync::Arc;
use std::time::{Duration, Instant};

use app_service::{AppService, AppServiceOptions, NoopEventSink, NoopShellHooks};
use core_types::error_codes as codes;
use core_types::{
    Binding, HookEvent, InputAction, KeyRef, ParseOptions, PhysicalMouseButton, PlaybackMode,
    SaveCandidateItem, SaveCandidateRequest, SourceInput, TriggerSpec,
};
use engine::test_support::MockInputSink;

struct Harness {
    service: Arc<AppService>,
    sink: MockInputSink,
    dir: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.service.shutdown();
    }
}

fn new_harness() -> Harness {
    let sink = MockInputSink::new();
    let dir = tempfile::tempdir().expect("tempdir");
    let service = AppService::start(AppServiceOptions {
        data_dir: dir.path().to_path_buf(),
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
        foreground_provider: None,
        auto_switch_lock_override: None,
        startup_item_writer: None,
        external_launcher: None,
    })
    .expect("start app-service");
    Harness { service, sink, dir }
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

fn import_macro(service: &AppService, text: &str, name: &str) -> String {
    service
        .save_macro_candidate(SaveCandidateRequest {
            input: SourceInput {
                text: text.to_string(),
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
        .expect("save xmbc macro")
        .id
}

fn mouse_binding(
    id: &str,
    button: PhysicalMouseButton,
    macro_id: &str,
    mode: PlaybackMode,
) -> Binding {
    let mut b = Binding::new(id, TriggerSpec::mouse(button), mode);
    b.macro_id = Some(macro_id.to_string());
    b.block_original = true;
    b
}

#[test]
fn layer_crud_binding_scope_errors_and_persistence() {
    let h = new_harness();
    let s = &h.service;
    let pid = s.list_profiles().unwrap().active_profile_id;
    let m1 = import_macro(s, "{CTRL}C", "复制");
    let m2 = import_macro(s, "{CTRL}V", "粘贴");

    // 非法层触发键/名称
    for bad in [
        TriggerSpec::mouse(PhysicalMouseButton::Left),
        TriggerSpec::mouse(PhysicalMouseButton::Right),
        TriggerSpec::KeyboardHotkey {
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
            key: KeyRef::named("F8"),
        },
    ] {
        let err = s
            .create_profile_layer(pid.clone(), "非法层".to_string(), bad)
            .unwrap_err();
        assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
    }
    let err = s
        .create_profile_layer(
            pid.clone(),
            "   ".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
    let err = s
        .create_profile_layer(
            pid.clone(),
            "名".repeat(core_types::MAX_LAYER_NAME_CHARS + 1),
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);

    // 基础绑定占用 X2 后，不能再把 X2 设为层触发键
    s.upsert_binding(
        pid.clone(),
        mouse_binding(
            "b-base-x2",
            PhysicalMouseButton::X2,
            &m1,
            PlaybackMode::OnPress,
        ),
    )
    .unwrap();
    let err = s
        .create_profile_layer(
            pid.clone(),
            "冲突层".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::X2),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::BINDING_TRIGGER_CONFLICT);

    // 正常创建两层
    let p = s
        .create_profile_layer(
            pid.clone(),
            "Fn 层".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
        )
        .unwrap();
    assert_eq!(p.layers.len(), 1);
    assert!(!p.layers[0].created_at.is_empty());
    let layer_id = p.layers[0].id.clone();
    let err = s
        .create_profile_layer(
            pid.clone(),
            "Fn 层".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::X1),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::CONFIG_SCHEMA_INVALID);
    let err = s
        .create_profile_layer(
            pid.clone(),
            "重复触发层".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::BINDING_TRIGGER_CONFLICT);
    let p = s
        .create_profile_layer(
            pid.clone(),
            "第二层".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::X1),
        )
        .unwrap();
    assert_eq!(p.layers.len(), 2);
    let layer2_id = p.layers[1].id.clone();

    // 层内绑定：可覆盖基础触发器 X2；层内重复/使用层触发键/缺失层均拒绝
    let p = s
        .upsert_binding_scoped(
            pid.clone(),
            Some(layer_id.clone()),
            mouse_binding(
                "b-layer-x2",
                PhysicalMouseButton::X2,
                &m2,
                PlaybackMode::OnPress,
            ),
        )
        .unwrap();
    assert_eq!(p.layers[0].bindings.len(), 1);
    assert_eq!(
        p.layers[0].bindings[0].macro_id.as_deref(),
        Some(m2.as_str())
    );
    let err = s
        .upsert_binding_scoped(
            pid.clone(),
            Some(layer_id.clone()),
            mouse_binding(
                "b-layer-dup",
                PhysicalMouseButton::X2,
                &m1,
                PlaybackMode::OnPress,
            ),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::BINDING_TRIGGER_CONFLICT);
    let err = s
        .upsert_binding_scoped(
            pid.clone(),
            Some(layer_id.clone()),
            mouse_binding(
                "b-layer-hold",
                PhysicalMouseButton::Middle,
                &m1,
                PlaybackMode::OnPress,
            ),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::BINDING_TRIGGER_CONFLICT);
    let err = s
        .upsert_binding_scoped(
            pid.clone(),
            Some("missing-layer".to_string()),
            mouse_binding("b-x", PhysicalMouseButton::X2, &m1, PlaybackMode::OnPress),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::LAYER_NOT_FOUND);
    let err = s
        .upsert_binding_scoped(
            pid.clone(),
            Some(layer_id.clone()),
            mouse_binding(
                "b-missing-macro",
                PhysicalMouseButton::X2,
                "no-such-macro",
                PlaybackMode::OnPress,
            ),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::MACRO_NOT_FOUND);
    // 基础绑定不能使用层触发键
    let err = s
        .upsert_binding(
            pid.clone(),
            mouse_binding(
                "b-base-hold",
                PhysicalMouseButton::X1,
                &m1,
                PlaybackMode::OnPress,
            ),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::BINDING_TRIGGER_CONFLICT);

    // 编辑层：改名/换触发键（换到被基础绑定占用的 X2 报冲突）；缺失层报 LAYER_NOT_FOUND
    let p = s
        .update_profile_layer(
            pid.clone(),
            layer_id.clone(),
            "Fn 层·改".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
        )
        .unwrap();
    assert_eq!(p.layers[0].name, "Fn 层·改");
    let err = s
        .update_profile_layer(
            pid.clone(),
            layer_id.clone(),
            "Fn 层·改".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::X2),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::BINDING_TRIGGER_CONFLICT);
    let err = s
        .update_profile_layer(
            pid.clone(),
            "missing".to_string(),
            "x".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::Middle),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::LAYER_NOT_FOUND);

    // 删除层内绑定与错误码
    let p = s
        .remove_binding_scoped(
            pid.clone(),
            Some(layer_id.clone()),
            "b-layer-x2".to_string(),
        )
        .unwrap();
    assert!(p.layers[0].bindings.is_empty());
    let err = s
        .remove_binding_scoped(
            pid.clone(),
            Some(layer_id.clone()),
            "b-layer-x2".to_string(),
        )
        .unwrap_err();
    assert_eq!(err.code, codes::BINDING_NOT_FOUND);
    let err = s
        .remove_binding_scoped(pid.clone(), Some("missing".to_string()), "b".to_string())
        .unwrap_err();
    assert_eq!(err.code, codes::LAYER_NOT_FOUND);
    // 重新加一条层内绑定用于验证复制与持久化
    let p = s
        .upsert_binding_scoped(
            pid.clone(),
            Some(layer_id.clone()),
            mouse_binding(
                "b-layer-x2b",
                PhysicalMouseButton::X2,
                &m2,
                PlaybackMode::OnPress,
            ),
        )
        .unwrap();
    assert_eq!(p.layers[0].bindings.len(), 1);

    // 复制方案：层与层内绑定生成新 ID 且保持宏引用
    let copied = s
        .create_profile("带层副本".to_string(), Some(pid.clone()))
        .unwrap();
    assert_eq!(copied.layers.len(), 2);
    assert_ne!(copied.layers[0].id, layer_id);
    assert_eq!(copied.layers[0].bindings.len(), 1);
    assert_ne!(copied.layers[0].bindings[0].id, "b-layer-x2b");
    assert_eq!(
        copied.layers[0].bindings[0].macro_id.as_deref(),
        Some(m2.as_str())
    );

    // 落盘持久化：config.json 中包含临时层与层内绑定
    let disk = std::fs::read_to_string(h.dir.path().join("config.json")).unwrap();
    assert!(disk.contains("Fn 层·改"));
    assert!(disk.contains("b-layer-x2b"));

    // 删除层
    let p = s
        .delete_profile_layer(pid.clone(), layer2_id.clone())
        .unwrap();
    assert_eq!(p.layers.len(), 1);
    let err = s.delete_profile_layer(pid, layer2_id).unwrap_err();
    assert_eq!(err.code, codes::LAYER_NOT_FOUND);
}

#[test]
fn layer_routes_hot_update_with_real_hook_event_flow() {
    let h = new_harness();
    let s = &h.service;
    let pid = s.list_profiles().unwrap().active_profile_id;
    let m_base = import_macro(s, "A", "基础宏");
    let m_layer = import_macro(s, "B", "层内宏");

    s.upsert_binding(
        pid.clone(),
        mouse_binding(
            "b-base-x2",
            PhysicalMouseButton::X2,
            &m_base,
            PlaybackMode::OnPress,
        ),
    )
    .unwrap();
    let p = s
        .create_profile_layer(
            pid.clone(),
            "Fn 层".to_string(),
            TriggerSpec::mouse(PhysicalMouseButton::X1),
        )
        .unwrap();
    let layer_id = p.layers[0].id.clone();
    s.upsert_binding_scoped(
        pid.clone(),
        Some(layer_id.clone()),
        mouse_binding(
            "b-layer-x2",
            PhysicalMouseButton::X2,
            &m_layer,
            PlaybackMode::OnPress,
        ),
    )
    .unwrap();
    s.set_master_enabled(true).unwrap();

    let count_down = |key_name: &str| {
        let target = KeyRef::named(key_name);
        h.sink
            .all_actions()
            .iter()
            .filter(|a| matches!(a, InputAction::KeyDown { key } if *key == target))
            .count()
    };

    // 按住层触发键 X1：引擎状态反映当前生效层
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        1_000,
    ));
    wait_until("层状态生效", 2_000, || {
        s.get_engine_status().unwrap().active_layer_id.as_deref() == Some(layer_id.as_str())
    });
    assert_eq!(
        s.get_engine_status().unwrap().active_layer_name.as_deref(),
        Some("Fn 层")
    );

    // 层内 X2 → 执行层内宏 B
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        2_000,
    ));
    wait_until("层内绑定触发 B", 2_000, || count_down("B") >= 1);
    assert_eq!(count_down("A"), 0);
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        3_000,
    ));
    // Down/Up 分属普通/释放两条通道，等待释放处理完再松开层触发键
    std::thread::sleep(Duration::from_millis(80));

    // 松开层触发键 → 恢复基础绑定，X2 触发基础宏 A
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        4_000,
    ));
    wait_until("层状态清空", 2_000, || {
        s.get_engine_status().unwrap().active_layer_id.is_none()
    });
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        true,
        false,
        false,
        5_000,
    ));
    wait_until("基础绑定触发 A", 2_000, || count_down("A") >= 1);
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X2,
        false,
        false,
        false,
        6_000,
    ));
    std::thread::sleep(Duration::from_millis(80));

    // 层内 holdRepeat 任务归属 layerId，松开层触发键时取消并释放账本
    s.upsert_binding_scoped(
        pid.clone(),
        Some(layer_id.clone()),
        mouse_binding(
            "b-layer-mid",
            PhysicalMouseButton::Middle,
            &m_layer,
            PlaybackMode::HoldRepeat,
        ),
    )
    .unwrap();
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        7_000,
    ));
    wait_until("层再次生效", 2_000, || {
        s.get_engine_status().unwrap().active_layer_id.as_deref() == Some(layer_id.as_str())
    });
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::Middle,
        true,
        false,
        false,
        8_000,
    ));
    wait_until("层内 holdRepeat 任务运行中", 2_000, || {
        s.list_running_tasks()
            .unwrap()
            .iter()
            .any(|t| t.layer_id.as_deref() == Some(layer_id.as_str()))
    });
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        9_000,
    ));
    wait_until("松开层触发键取消层内任务", 2_000, || {
        s.list_running_tasks().unwrap().is_empty()
            && s.get_engine_status().unwrap().active_layer_id.is_none()
    });
    // 仍按住 Middle 时处于释放屏障：松开它不触发基础绑定（基础也无 Middle 绑定）
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::Middle,
        false,
        false,
        false,
        10_000,
    ));
    std::thread::sleep(Duration::from_millis(80));

    // 层生效期间删除层：热更新路由后层状态清空
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        true,
        false,
        false,
        11_000,
    ));
    wait_until("层第三次生效", 2_000, || {
        s.get_engine_status().unwrap().active_layer_id.as_deref() == Some(layer_id.as_str())
    });
    s.delete_profile_layer(pid, layer_id).unwrap();
    wait_until("删层后清空层状态", 2_000, || {
        s.get_engine_status().unwrap().active_layer_id.is_none()
    });
    s.inject_physical_event(HookEvent::mouse_button(
        PhysicalMouseButton::X1,
        false,
        false,
        false,
        12_000,
    ));
    h.sink.assert_no_stuck_inputs();
}
