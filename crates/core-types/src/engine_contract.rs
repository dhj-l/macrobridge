//! 钩子线程、引擎核心与 `app-service` 之间的跨 crate 冻结契约（PRD 6.3 / 10 / 12）。
//!
//! 依赖约束（PRD 6.2 / 21.2）：
//! - `win-platform` 只依赖 `core-types`，通过 `ArcSwap<RuntimeRoutingTable>` 与通道收发 `HookEvent`；
//! - `engine` 只依赖 `core-types`，实现 `MacroEngine` Trait，通过注入的 `Clock` 与 `InputSink` 工作，
//!   不直接调用 Win32、不直接 `thread::sleep`、不持有 OS 线程与通道；
//! - `app-service` 持有引擎专用 OS 线程、控制/普通事件双通道与高精度定时器，驱动 `MacroEngine`。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::HotkeyLookupKey;
use crate::config::{AppSettings, Binding, PlaybackMode, TriggerSpec};
use crate::diagnostic::Diagnostic;
use crate::error_codes as codes;
use crate::input::InputAction;
use crate::ir::{CompiledProgram, KeyRef};
use crate::keys::PhysicalMouseButton;

pub const MACRO_ENGINE_VERSION: &str = "1.0.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[repr(u8)]
pub enum HookEventKind {
    #[serde(rename = "mouseDown")]
    MouseDown = 0,
    #[serde(rename = "mouseUp")]
    MouseUp = 1,
    #[serde(rename = "keyDown")]
    KeyDown = 2,
    #[serde(rename = "keyUp")]
    KeyUp = 3,
    #[serde(rename = "wheel")]
    Wheel = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[repr(C)]
pub struct HookEvent {
    pub timestamp_micros: u64,
    /// 键盘为 Windows VK 码；鼠标按键事件为对应 VK_LBUTTON/VK_RBUTTON/VK_MBUTTON/VK_XBUTTON1/VK_XBUTTON2。
    pub code: u16,
    pub scan_code: u16,
    pub kind: HookEventKind,
    pub flags: u8,
    pub extra_data: i32,
}

/// `HookEvent.flags` 位标志定义。
pub const HOOK_FLAG_INJECTED: u8 = 0x01;
pub const HOOK_FLAG_SELF_INJECTED: u8 = 0x02;
pub const HOOK_FLAG_EXTENDED: u8 = 0x04;

impl HookEvent {
    pub fn mouse_button(
        button: PhysicalMouseButton,
        down: bool,
        is_injected: bool,
        is_self_injected: bool,
        timestamp_micros: u64,
    ) -> Self {
        Self {
            timestamp_micros,
            code: button.to_vk(),
            scan_code: 0,
            kind: if down {
                HookEventKind::MouseDown
            } else {
                HookEventKind::MouseUp
            },
            flags: Self::make_flags(is_injected, is_self_injected, false),
            extra_data: 0,
        }
    }

    pub fn keyboard(
        vk: u16,
        scan_code: u16,
        down: bool,
        extended: bool,
        is_injected: bool,
        is_self_injected: bool,
        timestamp_micros: u64,
    ) -> Self {
        Self {
            timestamp_micros,
            code: vk,
            scan_code,
            kind: if down {
                HookEventKind::KeyDown
            } else {
                HookEventKind::KeyUp
            },
            flags: Self::make_flags(is_injected, is_self_injected, extended),
            extra_data: 0,
        }
    }

    fn make_flags(is_injected: bool, is_self_injected: bool, extended: bool) -> u8 {
        let mut f = 0u8;
        if is_injected {
            f |= HOOK_FLAG_INJECTED;
        }
        if is_self_injected {
            f |= HOOK_FLAG_SELF_INJECTED;
        }
        if extended {
            f |= HOOK_FLAG_EXTENDED;
        }
        f
    }

    pub fn is_injected(&self) -> bool {
        (self.flags & HOOK_FLAG_INJECTED) != 0
    }

    pub fn is_self_injected(&self) -> bool {
        (self.flags & HOOK_FLAG_SELF_INJECTED) != 0
    }

    pub fn is_extended(&self) -> bool {
        (self.flags & HOOK_FLAG_EXTENDED) != 0
    }

    pub fn is_press(&self) -> bool {
        matches!(self.kind, HookEventKind::MouseDown | HookEventKind::KeyDown)
    }

    pub fn is_release(&self) -> bool {
        matches!(self.kind, HookEventKind::MouseUp | HookEventKind::KeyUp)
    }

    pub fn mouse_button_from_code(&self) -> Option<PhysicalMouseButton> {
        PhysicalMouseButton::from_vk(self.code)
    }

    pub fn physical_trigger_key(&self) -> Option<PhysicalTriggerKey> {
        match self.kind {
            HookEventKind::MouseDown | HookEventKind::MouseUp => self
                .mouse_button_from_code()
                .map(|button| PhysicalTriggerKey::Mouse { button }),
            HookEventKind::KeyDown | HookEventKind::KeyUp => {
                Some(PhysicalTriggerKey::Key { vk: self.code })
            }
            HookEventKind::Wheel => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind")]
pub enum PhysicalTriggerKey {
    #[serde(rename = "mouse")]
    Mouse { button: PhysicalMouseButton },
    #[serde(rename = "key")]
    Key { vk: u16 },
}

/// `ArcSwap<RuntimeRoutingTable>` 中一条已解析好编译快照的路由项。
#[derive(Debug, Clone)]
pub struct RuntimeRoute {
    pub binding: Binding,
    pub macro_name: String,
    pub program: Option<Arc<CompiledProgram>>,
    pub on_press_program: Option<Arc<CompiledProgram>>,
    pub on_release_program: Option<Arc<CompiledProgram>>,
    /// 非 `None` 表示该绑定引用的是 `executionMode = "luaRuntime"` 的沙箱运行时宏；
    /// 引擎不生成静态 IR 任务，只向宿主派发 `EngineNotification::RuntimeEvent`。
    pub runtime_macro_id: Option<String>,
    /// 阶段 4：非 `None` 表示该路由属于某个按住临时层；`None` 为基础层路由。
    pub layer_id: Option<String>,
}

/// 阶段 4：按住临时层路由（层触发键仅 Middle/X1/X2；层内绑定覆盖同触发器基础绑定）。
#[derive(Debug, Clone)]
pub struct RuntimeLayerRoute {
    pub layer_id: String,
    pub layer_name: String,
    pub hold_button: PhysicalMouseButton,
    pub mouse_routes: [Option<RuntimeRoute>; 5],
    pub keyboard_routes: HashMap<HotkeyLookupKey, RuntimeRoute>,
}

impl RuntimeLayerRoute {
    pub fn lookup_mouse(&self, button: PhysicalMouseButton) -> Option<&RuntimeRoute> {
        self.mouse_routes
            .get(button.index())
            .and_then(|r| r.as_ref())
    }

    pub fn lookup_keyboard(
        &self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
    ) -> Option<&RuntimeRoute> {
        self.keyboard_routes.get(&HotkeyLookupKey {
            vk,
            ctrl,
            alt,
            shift,
            win,
        })
    }
}

impl RuntimeRoute {
    pub fn primary_program_for_mode(&self) -> Option<Arc<CompiledProgram>> {
        match self.binding.mode {
            crate::config::PlaybackMode::PressReleasePair => self.on_press_program.clone(),
            _ => self.program.clone(),
        }
    }
}

/// 引擎/钩子共享的不可变路由快照。`mouse_routes` 按 `PhysicalMouseButton::index()` 索引，
/// `keyboard_routes` 按 `HotkeyLookupKey` 做 O(1) 查找。
#[derive(Debug, Clone)]
pub struct RuntimeRoutingTable {
    pub profile_id: String,
    pub profile_name: String,
    pub generation: u64,
    /// 引擎是否允许响应触发（总开关开启 && 未急停 && 未处于限流熔断）。
    pub triggers_enabled: bool,
    pub ignore_third_party_injected_triggers: bool,
    pub mouse_routes: [Option<RuntimeRoute>; 5],
    pub keyboard_routes: HashMap<HotkeyLookupKey, RuntimeRoute>,
    /// 阶段 4：按住临时层路由（同一时间最多一层生效，由钩子/引擎按层触发键维护）。
    pub layers: Vec<RuntimeLayerRoute>,
}

impl RuntimeRoutingTable {
    #[allow(clippy::too_many_arguments)]
    pub fn from_profile(
        profile: &crate::config::Profile,
        compiled: &HashMap<String, Arc<CompiledProgram>>,
        macro_names: &HashMap<String, String>,
        generation: u64,
        triggers_enabled: bool,
        ignore_third_party: bool,
    ) -> (Self, Vec<Diagnostic>) {
        Self::from_profile_with_runtime(
            profile,
            compiled,
            macro_names,
            &HashSet::new(),
            generation,
            triggers_enabled,
            ignore_third_party,
        )
    }

    /// 与 `from_profile` 相同，但额外识别 `runtime_macro_ids` 中的沙箱运行时宏：
    /// 这些绑定不进入静态 IR 编译表，路由项标记 `runtime_macro_id` 供引擎转发运行时事件。
    #[allow(clippy::too_many_arguments)]
    pub fn from_profile_with_runtime(
        profile: &crate::config::Profile,
        compiled: &HashMap<String, Arc<CompiledProgram>>,
        macro_names: &HashMap<String, String>,
        runtime_macro_ids: &HashSet<String>,
        generation: u64,
        triggers_enabled: bool,
        ignore_third_party: bool,
    ) -> (Self, Vec<Diagnostic>) {
        let mut table = Self {
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            generation,
            triggers_enabled,
            ignore_third_party_injected_triggers: ignore_third_party,
            mouse_routes: [None, None, None, None, None],
            keyboard_routes: HashMap::new(),
            layers: Vec::new(),
        };
        let mut warnings = Vec::new();

        for binding in &profile.bindings {
            let Some(route) = build_runtime_route(
                binding,
                compiled,
                macro_names,
                runtime_macro_ids,
                None,
                &mut warnings,
            ) else {
                continue;
            };
            insert_route(
                &mut table.mouse_routes,
                &mut table.keyboard_routes,
                binding,
                route,
                &mut warnings,
            );
        }

        // ===== 阶段 4：按住临时层路由 =====
        for layer in &profile.layers {
            let Some(hold_button) = layer.hold_mouse_button() else {
                warnings.push(Diagnostic::warning(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!(
                        "临时层 `{}` 的 holdTrigger 仅允许鼠标中键/X1/X2，已忽略该层路由",
                        layer.name
                    ),
                ));
                continue;
            };
            if table.layers.iter().any(|l| l.hold_button == hold_button) {
                warnings.push(Diagnostic::warning(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!(
                        "临时层 `{}` 的层触发键与其它层重复，仅保留第一条",
                        layer.name
                    ),
                ));
                continue;
            }
            let mut layer_route = RuntimeLayerRoute {
                layer_id: layer.id.clone(),
                layer_name: layer.name.clone(),
                hold_button,
                mouse_routes: [None, None, None, None, None],
                keyboard_routes: HashMap::new(),
            };
            for binding in &layer.bindings {
                let Some(route) = build_runtime_route(
                    binding,
                    compiled,
                    macro_names,
                    runtime_macro_ids,
                    Some(layer.id.clone()),
                    &mut warnings,
                ) else {
                    continue;
                };
                insert_route(
                    &mut layer_route.mouse_routes,
                    &mut layer_route.keyboard_routes,
                    binding,
                    route,
                    &mut warnings,
                );
            }
            table.layers.push(layer_route);
        }
        (table, warnings)
    }

    /// 阶段 4：按层触发鼠标键查找临时层路由。
    pub fn layer_for_hold_button(&self, button: PhysicalMouseButton) -> Option<&RuntimeLayerRoute> {
        self.layers.iter().find(|l| l.hold_button == button)
    }

    /// 阶段 4：该鼠标键是否为任一临时层的层触发键。
    pub fn is_layer_hold_button(&self, button: PhysicalMouseButton) -> bool {
        self.layers.iter().any(|l| l.hold_button == button)
    }

    pub fn lookup_mouse(&self, button: PhysicalMouseButton) -> Option<&RuntimeRoute> {
        self.mouse_routes
            .get(button.index())
            .and_then(|r| r.as_ref())
    }

    pub fn lookup_keyboard(
        &self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
    ) -> Option<&RuntimeRoute> {
        self.keyboard_routes.get(&HotkeyLookupKey {
            vk,
            ctrl,
            alt,
            shift,
            win,
        })
    }
}

fn build_runtime_route(
    binding: &Binding,
    compiled: &HashMap<String, Arc<CompiledProgram>>,
    macro_names: &HashMap<String, String>,
    runtime_macro_ids: &HashSet<String>,
    layer_id: Option<String>,
    warnings: &mut Vec<Diagnostic>,
) -> Option<RuntimeRoute> {
    let req_ids = binding.required_macro_ids();
    let missing: Vec<&&str> = req_ids
        .iter()
        .filter(|id| !compiled.contains_key(**id) && !runtime_macro_ids.contains(**id))
        .collect();
    if !missing.is_empty() {
        warnings.push(
            Diagnostic::warning(
                codes::MACRO_NOT_FOUND,
                format!(
                    "绑定 `{}` 引用的宏 {:?} 不存在，已按安全规则临时禁用该绑定",
                    binding.id, missing
                ),
            )
            .with_suggestion("请在宏库导入对应宏，或编辑该绑定重新选择宏"),
        );
        return None;
    }
    // 运行时宏按「侧」识别：同一绑定混用运行时与静态宏时，仅置空运行时那一侧的 program，
    // 保留另一侧静态 program（避免静态宏被静默吞掉）。
    let main_runtime = binding
        .macro_id
        .as_ref()
        .is_some_and(|id| runtime_macro_ids.contains(id));
    let press_runtime = binding
        .on_press_macro_id
        .as_ref()
        .is_some_and(|id| runtime_macro_ids.contains(id));
    let release_runtime = binding
        .on_release_macro_id
        .as_ref()
        .is_some_and(|id| runtime_macro_ids.contains(id));
    let runtime_macro_id = if main_runtime {
        binding.macro_id.clone()
    } else if press_runtime {
        binding.on_press_macro_id.clone()
    } else if release_runtime {
        binding.on_release_macro_id.clone()
    } else {
        None
    };
    let main_program = binding
        .macro_id
        .as_ref()
        .and_then(|id| compiled.get(id))
        .cloned();
    let main_name = binding
        .macro_id
        .as_ref()
        .and_then(|id| macro_names.get(id))
        .cloned()
        .unwrap_or_else(|| "成对宏".to_string());
    let on_press_program = binding
        .on_press_macro_id
        .as_ref()
        .and_then(|id| compiled.get(id))
        .cloned();
    let on_release_program = binding
        .on_release_macro_id
        .as_ref()
        .and_then(|id| compiled.get(id))
        .cloned();
    Some(RuntimeRoute {
        binding: binding.clone(),
        macro_name: main_name,
        program: if main_runtime { None } else { main_program },
        on_press_program: if press_runtime {
            None
        } else {
            on_press_program
        },
        on_release_program: if release_runtime {
            None
        } else {
            on_release_program
        },
        runtime_macro_id,
        layer_id,
    })
}

fn insert_route(
    mouse_routes: &mut [Option<RuntimeRoute>; 5],
    keyboard_routes: &mut HashMap<HotkeyLookupKey, RuntimeRoute>,
    binding: &Binding,
    route: RuntimeRoute,
    warnings: &mut Vec<Diagnostic>,
) {
    match &binding.trigger {
        TriggerSpec::MouseButton { button } => {
            let slot = &mut mouse_routes[button.index()];
            if slot.is_some() {
                warnings.push(Diagnostic::warning(
                    codes::BINDING_TRIGGER_CONFLICT,
                    format!(
                        "鼠标触发器 `{}` 存在重复绑定，仅保留第一条",
                        binding.trigger.display_label()
                    ),
                ));
            } else {
                *slot = Some(route);
            }
        }
        TriggerSpec::KeyboardHotkey { .. } => {
            if let Some(key) = binding.trigger.keyboard_lookup_key() {
                match keyboard_routes.entry(key) {
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(route);
                    }
                    std::collections::hash_map::Entry::Occupied(_) => {
                        warnings.push(Diagnostic::warning(
                            codes::BINDING_TRIGGER_CONFLICT,
                            format!(
                                "键盘热键触发器 `{}` 重复，仅保留第一条",
                                binding.trigger.display_label()
                            ),
                        ));
                    }
                }
            } else {
                warnings.push(Diagnostic::warning(
                    codes::CONFIG_SCHEMA_INVALID,
                    format!("绑定 `{}` 的键盘触发器无法解析 VK，已禁用", binding.id),
                ));
            }
        }
    }
}

impl TriggerSpec {
    pub fn keyboard_lookup_key(&self) -> Option<HotkeyLookupKey> {
        if let Self::KeyboardHotkey {
            ctrl,
            alt,
            shift,
            win,
            key,
        } = self
        {
            crate::keys::resolve_key_ref(key)
                .filter(|r| r.vk != 0)
                .map(|r| HotkeyLookupKey {
                    vk: r.vk,
                    ctrl: *ctrl,
                    alt: *alt,
                    shift: *shift,
                    win: *win,
                })
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ProfileSwitchSource {
    #[serde(rename = "hotkey")]
    Hotkey,
    #[serde(rename = "tray")]
    Tray,
    #[serde(rename = "ui")]
    Ui,
    #[serde(rename = "startup")]
    Startup,
    /// 阶段 1：按前台应用规则自动切换。
    #[serde(rename = "auto")]
    Auto,
}

/// 高优先级控制命令（引擎线程优先于普通触发事件排空）。
#[derive(Debug, Clone)]
pub enum EngineControlCommand {
    /// 原子切换方案路由（PRD 12.3 串行事务：generation++、取消旧世代任务、逆序释放账本、设 Release Barrier、换路由）。
    ApplyProfileSwitch {
        routing: Arc<RuntimeRoutingTable>,
        source: ProfileSwitchSource,
    },
    /// 同方案内绑定/宏更新或设置变化后的路由热替换（不增加世代，清理已解绑触发的活动会话并释放账本）。
    ReloadRouting { routing: Arc<RuntimeRoutingTable> },
    /// 总开关切换：`enabled=true` 视为用户显式恢复（清除急停标志并按物理按下快照初始化 Release Barrier）；
    /// `enabled=false` 取消全部任务并释放账本。
    SetMasterEnabled { enabled: bool },
    /// 全局急停（Fail-Closed）：取消所有任务、逆序释放全部持有输入、masterEnabled=false、标记 emergency_stopped。
    EmergencyStop,
    /// 停止指定任务/会话 ID。
    StopTask { task_id: String },
    /// 更新运行参数（并发上限、令牌桶速率、键盘模式、第三方注入过滤等）。
    UpdateSettings { settings: AppSettings },
    /// 真实测试按钮：倒计时结束后由 `app-service` 发送，以 `onPress` 语义立即执行一次。
    /// 不受普通 `blockOriginal` 影响；仍需遵守并发上限与速率保护，且不能在急停/熔断未恢复状态执行。
    RunMacroOnce {
        macro_id: String,
        macro_name: String,
        program: Arc<CompiledProgram>,
        session_id: String,
    },
    /// 沙箱运行时会话开始（阶段 0，ADR 0009）：引擎登记一个托管输入账本的运行时任务。
    StartRuntimeSession {
        session_id: String,
        macro_id: String,
        macro_name: String,
    },
    /// 沙箱运行时向引擎提交一批输入动作：按会话账本记账、走令牌桶限流并发送到 `InputSink`。
    RuntimeSessionActions {
        session_id: String,
        actions: Vec<InputAction>,
    },
    /// 沙箱运行时会话结束：引擎移除任务、逆序释放账本剩余输入并发出运行汇总。
    EndRuntimeSession {
        session_id: String,
        outcome: RunOutcome,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum LogLevel {
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "warning")]
    Warning,
    #[serde(rename = "info")]
    Info,
    #[serde(rename = "debug")]
    Debug,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum RunOutcome {
    #[serde(rename = "completed")]
    Completed,
    #[serde(rename = "cancelledByRelease")]
    CancelledByRelease,
    #[serde(rename = "cancelledByProfileSwitch")]
    CancelledByProfileSwitch,
    #[serde(rename = "emergencyStopped")]
    EmergencyStopped,
    #[serde(rename = "masterDisabled")]
    MasterDisabled,
    #[serde(rename = "inputSendFailed")]
    InputSendFailed,
    #[serde(rename = "rateLimitTripped")]
    RateLimitTripped,
    #[serde(rename = "stoppedByUser")]
    StoppedByUser,
}

/// 一次宏运行的摘要记录（PRD 15.3 Tab D：时间、触发方案、模式、结果、耗时）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MacroRunSummary {
    pub macro_id: Option<String>,
    pub profile_id: String,
    pub profile_name: String,
    pub mode: PlaybackMode,
    pub outcome: RunOutcome,
    pub duration_ms: u64,
}

/// 引擎核心向外部宿主（`app-service`）发出的低频通知；调用方复用 `Vec` 缓冲避免稳态堆分配。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineNotification {
    StatusDirty,
    TasksDirty,
    Log {
        level: LogLevel,
        code: Option<String>,
        message: String,
    },
    MacroRunFinished {
        summary: MacroRunSummary,
    },
    ProfileChanged {
        profile_id: String,
        name: String,
        generation: u64,
        source: ProfileSwitchSource,
    },
    /// 沙箱运行时宏的触发事件（阶段 0）：由宿主派发到对应运行时脚本实例的 `OnEvent`。
    RuntimeEvent {
        macro_id: String,
        event: String,
        arg: i64,
    },
    /// 沙箱运行时会话被引擎拒绝（例如并发任务已满）：宿主据此立即停止对应脚本线程，
    /// 绝不让脚本继续运行后静默丢弃动作。
    RuntimeSessionRejected {
        session_id: String,
        message: String,
    },
    /// V1.2：`launch_app` 节点执行时引擎不调用任何 OS API，只发出该通知，由宿主
    /// （`app-service`）在后台线程做授权复核后经平台层启动器异步启动。
    LaunchAppRequested {
        task_id: String,
        macro_id: Option<String>,
        path: String,
        style: crate::ir::LaunchStyle,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum EngineRunState {
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "paused")]
    Paused,
    #[serde(rename = "emergencyStopped")]
    EmergencyStopped,
    #[serde(rename = "rateLimited")]
    RateLimited,
    #[serde(rename = "faulted")]
    Faulted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum HookStatus {
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "permissionLimited")]
    PermissionLimited,
    #[serde(rename = "reconnecting")]
    Reconnecting,
    #[serde(rename = "failed")]
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TaskRunState {
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "stopping")]
    Stopping,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineRuntimeStats {
    pub master_enabled: bool,
    pub emergency_stopped: bool,
    pub run_state: EngineRunState,
    pub status_message: Option<String>,
    pub active_profile_id: String,
    pub active_profile_name: String,
    pub profile_generation: u64,
    pub active_task_count: u32,
    pub max_concurrent_tasks: u32,
    pub today_trigger_count: u64,
    pub rate_limited_count: u64,
    pub self_injected_filtered_count: u64,
    /// 阶段 4：当前生效的按住临时层 id/名称（无层生效时为 None）。
    pub active_layer_id: Option<String>,
    pub active_layer_name: Option<String>,
}

/// `engine` crate 对宿主暴露的核心状态机 Trait（冻结契约）。
///
/// 实现要求（PRD 0.1 / 6.3 / 10 / 12）：
/// 1. 纯内存状态机，不直接持有 OS 线程、不做阻塞 sleep、不调用 `SendInput`、不读系统墙上时钟（只用注入的 `Clock`）。
/// 2. `handle_hook_event` 立即维护物理按下集合与释放屏障；Release 取消循环与释放持有账本必须在本次调用内同步完成（或进入当次 `tick` 最优先执行，确保 P95 <= 10ms）。
/// 3. `tick` 执行当前 `Clock::now_micros()` 到期的任务，单任务单次唤醒最多连续执行 **512 条基础 IR 指令或 2ms**（先到为准），然后让出调度堆，防止大循环饿死其他任务。
/// 4. `next_deadline_micros` 返回最近的下一个任务唤醒微秒时间；无任务且无定时器需求时返回 `None`，由宿主挂起在高精度定时器上，绝不忙轮询。
/// 5. 自有注入事件（`HookEvent::is_self_injected()`）绝不进入触发状态机（只累加 `self_injected_filtered_count`）；
///    第三方注入事件默认允许触发，`ignore_third_party_injected_triggers=true` 时拒绝普通触发但**控制命令始终有效**。
/// 6. 物理按下集合必须用“已按下集合去重”过滤键盘系统自动重复 KeyDown；`HoldRepeat` 同键重复 `key_down` 账本按集合去重。
pub trait MacroEngine {
    fn handle_hook_event(&mut self, event: &HookEvent, out: &mut Vec<EngineNotification>);

    fn handle_control(&mut self, cmd: EngineControlCommand, out: &mut Vec<EngineNotification>);

    fn tick(&mut self, out: &mut Vec<EngineNotification>);

    fn next_deadline_micros(&self) -> Option<u64>;

    fn runtime_stats(&self) -> EngineRuntimeStats;

    fn running_tasks(&self) -> Vec<crate::dto::RunningTaskDto>;

    /// 当前所有活动任务/会话账本合计持有的键盘键与鼠标键（只读聚合，测试与自检用于验证无卡键）。
    fn held_inputs(&self) -> EngineHeldInputs;

    /// 当前 Release Barrier 集合快照（PRD 12.4）。
    fn release_barrier(&self) -> Vec<PhysicalTriggerKey>;
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineHeldInputs {
    pub keys: Vec<KeyRef>,
    pub mouse_buttons: Vec<crate::ir::MacroMouseButton>,
}

/// 物理按下快照类型别名（供平台层/引擎层互传）。
pub type PhysicalPressedSnapshot = HashSet<PhysicalTriggerKey>;

const _: () = assert!(
    std::mem::size_of::<HookEvent>() <= 32,
    "HookEvent 必须保持紧凑（<= 32 字节）以满足钩子热路径性能约束"
);
