//! 内部共享状态类型与事件回调抽象（不依赖 Tauri，便于注入 Mock 做纯内存集成测试）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use core_types::{
    AppConfig, CompiledProgram, EngineStatusDto, LogsBatchEvent, Profile, ProfileChangedEvent,
    ProfilesStateDto, RuntimeRoutingTable, SelfTestEvent, TasksChangedEvent,
};

pub fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct ConfigState {
    pub config: AppConfig,
    pub read_only: bool,
    pub compiled: HashMap<String, Arc<CompiledProgram>>,
    pub macro_names: HashMap<String, String>,
    pub routing_epoch: u64,
}

impl ConfigState {
    pub fn from_loaded(config: AppConfig, read_only: bool) -> Self {
        let mut state = Self {
            config,
            read_only,
            compiled: HashMap::new(),
            macro_names: HashMap::new(),
            routing_epoch: 0,
        };
        state.normalize_active_profile();
        // 初始编译全部失败时不 panic（validate 后理论上不会失败，保守跳过非法项由路由警告提示）。
        let _ = state.rebuild_compiled(false);
        state
    }

    pub fn normalize_active_profile(&mut self) {
        if self
            .config
            .profile(&self.config.active_profile_id)
            .is_none()
        {
            if let Some(first) = self.sorted_profiles().into_iter().next() {
                self.config.active_profile_id = first.id.clone();
            }
        }
    }

    pub fn sorted_profiles(&self) -> Vec<Profile> {
        self.config.sorted_profiles().into_iter().cloned().collect()
    }

    pub fn sorted_profiles_refs(&self) -> Vec<&Profile> {
        self.config.sorted_profiles()
    }

    pub fn profile_by_id(&self, id: &str) -> Option<&Profile> {
        self.config.profile(id)
    }

    pub fn macro_names_map(&self) -> HashMap<String, String> {
        self.config
            .macros
            .iter()
            .map(|(id, m)| (id.clone(), m.name.clone()))
            .collect()
    }

    pub fn rebuild_compiled(&mut self, strict: bool) -> Result<(), core_types::ApiError> {
        let mut next: HashMap<String, Arc<CompiledProgram>> =
            HashMap::with_capacity(self.config.macros.len());
        for (id, m) in &self.config.macros {
            // 沙箱运行时宏不进入静态 IR 编译表（由 RuntimeManager 托管执行）。
            if m.execution_mode == core_types::ExecutionMode::LuaRuntime {
                continue;
            }
            if let Some(existing) = self.compiled.get(id) {
                if existing.program == m.program {
                    next.insert(id.clone(), existing.clone());
                    continue;
                }
            }
            match CompiledProgram::compile(m.program.clone()) {
                Ok(c) => {
                    next.insert(id.clone(), c);
                }
                Err(diags) => {
                    if strict {
                        return Err(core_types::ApiError::from_diagnostics(diags));
                    }
                }
            }
        }
        self.compiled = next;
        self.macro_names = self.macro_names_map();
        self.routing_epoch = self.routing_epoch.wrapping_add(1);
        Ok(())
    }

    pub fn runtime_macro_ids(&self) -> std::collections::HashSet<String> {
        self.config
            .macros
            .iter()
            .filter(|(_, m)| m.execution_mode == core_types::ExecutionMode::LuaRuntime)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn build_routing(
        &self,
        profile: &Profile,
        generation: u64,
        triggers_enabled: bool,
    ) -> (Arc<RuntimeRoutingTable>, Vec<core_types::Diagnostic>) {
        let runtime_ids = self.runtime_macro_ids();
        let (table, warnings) = RuntimeRoutingTable::from_profile_with_runtime(
            profile,
            &self.compiled,
            &self.macro_names,
            &runtime_ids,
            generation,
            triggers_enabled,
            self.config.settings.ignore_third_party_injected_triggers,
        );
        (Arc::new(table), warnings)
    }

    pub fn profiles_dto(&self, runtime_master_enabled: bool) -> ProfilesStateDto {
        ProfilesStateDto {
            profiles: self.sorted_profiles(),
            active_profile_id: self.config.active_profile_id.clone(),
            master_enabled: runtime_master_enabled,
        }
    }
}

/// 对外的冻结事件（类型安全枚举，`src-tauri` 转译为对应 `engine://...` 字符串事件名）。
/// `KeyFlash` 为阶段 2 增补的鼠标按键位置高亮事件（负载复用 `SelfTestEvent`）。
#[derive(Debug, Clone)]
pub enum AppEvent {
    Status(EngineStatusDto),
    ProfileChanged(ProfileChangedEvent),
    TasksChanged(TasksChangedEvent),
    Logs(LogsBatchEvent),
    SelfTest(SelfTestEvent),
    KeyFlash(SelfTestEvent),
}

pub trait EventSink: Send + Sync {
    fn emit_event(&self, event: AppEvent);
}

/// 壳层钩子（原生托盘刷新、非抢焦点切换提示等）；默认空实现便于测试。
pub trait ShellHooks: Send + Sync {
    fn on_profile_changed(&self, _event: &ProfileChangedEvent) {}
    fn on_status_changed(&self, _status: &EngineStatusDto) {}
}

#[derive(Default)]
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn emit_event(&self, _event: AppEvent) {}
}

#[derive(Default)]
pub struct NoopShellHooks;

impl ShellHooks for NoopShellHooks {}
