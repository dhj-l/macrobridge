//! 全局控制热键（`RegisterHotKey` + `WM_HOTKEY` 专用消息线程）与纯冲突/修饰位计算（PRD 12.2/12.5，契约 7.5）。
//!
//! 控制热键走 `RegisterHotKey`（OS 独占冲突明确报错），键盘宏触发热键则走 `hook` 模块的 `WH_KEYBOARD_LL`。
//! 所有控制热键注册统一携带 `MOD_NOREPEAT`，防止长按自动重复导致总开关每秒反复切换。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use core_types::error_codes as codes;
use core_types::{ApiError, Diagnostic, HotkeyCombo, HotkeyLookupKey, HotkeySettings};
use crossbeam_channel::{bounded, Receiver, Sender};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_APP, WM_HOTKEY, WM_QUIT};

use crate::win32;

pub const HOTKEY_ID_PREV: u32 = 1;
pub const HOTKEY_ID_NEXT: u32 = 2;
pub const HOTKEY_ID_MASTER: u32 = 3;
pub const HOTKEY_ID_EMERGENCY: u32 = 4;
/// 直达方案槽位 `0..=8` 的热键 id 为 `HOTKEY_ID_DIRECT_BASE + slot`（即 10..=18）。
pub const HOTKEY_ID_DIRECT_BASE: u32 = 10;

/// 热键管理线程内部自定义唤醒消息（收到后从 `cmd_rx` 排空重注册命令）。
pub const WM_APP_HOTKEY_COMMAND: u32 = WM_APP + 1;

const HOTKEY_START_TIMEOUT: Duration = Duration::from_secs(5);
const HOTKEY_UPDATE_TIMEOUT: Duration = Duration::from_secs(2);
const HOTKEY_STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// 全局控制热键动作。
/// `DirectProfile(slot)` 中的 `slot` 为 **0-based 槽位（0..=8）**，对应 UI “直达方案 1..9” 中的第 `slot + 1` 套。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    PrevProfile,
    NextProfile,
    DirectProfile(usize),
    ToggleMaster,
    EmergencyStop,
}

/// 仅由 `HotkeyCombo` 四个修饰布尔转换而来的 `MOD_*` 位（不含 `MOD_NOREPEAT`）。
pub fn modifier_bits_without_norepeat(combo: &HotkeyCombo) -> u32 {
    let mut flags = 0_u32;
    if combo.ctrl {
        flags |= MOD_CONTROL.0;
    }
    if combo.alt {
        flags |= MOD_ALT.0;
    }
    if combo.shift {
        flags |= MOD_SHIFT.0;
    }
    if combo.win {
        flags |= MOD_WIN.0;
    }
    flags
}

/// 用于 `RegisterHotKey` 的修饰位（含统一追加的 `MOD_NOREPEAT` 防自动重复）。
pub fn combo_modifiers_mod_flags(combo: &HotkeyCombo) -> u32 {
    modifier_bits_without_norepeat(combo) | MOD_NOREPEAT.0
}

type NamedEntry = (u32, String, HotkeyCombo, HotkeyAction);

fn named_entries(hotkeys: &HotkeySettings) -> Vec<NamedEntry> {
    let mut out = vec![
        (
            HOTKEY_ID_PREV,
            "上一方案热键".to_string(),
            hotkeys.prev_profile.clone(),
            HotkeyAction::PrevProfile,
        ),
        (
            HOTKEY_ID_NEXT,
            "下一方案热键".to_string(),
            hotkeys.next_profile.clone(),
            HotkeyAction::NextProfile,
        ),
        (
            HOTKEY_ID_MASTER,
            "总开关热键".to_string(),
            hotkeys.master_toggle.clone(),
            HotkeyAction::ToggleMaster,
        ),
        (
            HOTKEY_ID_EMERGENCY,
            "急停热键".to_string(),
            hotkeys.emergency_stop.clone(),
            HotkeyAction::EmergencyStop,
        ),
    ];
    for (slot, item) in hotkeys.direct_profiles.iter().take(9).enumerate() {
        if let Some(combo) = item {
            out.push((
                HOTKEY_ID_DIRECT_BASE + slot as u32,
                format!("直达方案 {} 热键", slot + 1),
                combo.clone(),
                HotkeyAction::DirectProfile(slot),
            ));
        }
    }
    out
}

/// 把 `HotkeySettings` 转换为固定 id 的注册项列表：`(id, combo, action)`。
///
/// id 固定约定：`1`=上一方案、`2`=下一方案、`3`=总开关、`4`=急停、`10 + slot`=直达方案槽位 `slot`（0-based）。
/// `direct_profiles` 中 `None` 的槽位不生成注册项。
pub fn build_hotkey_specs(hotkeys: &HotkeySettings) -> Vec<(u32, HotkeyCombo, HotkeyAction)> {
    named_entries(hotkeys)
        .into_iter()
        .map(|(id, _label, combo, action)| (id, combo, action))
        .collect()
}

/// 根据 `WM_HOTKEY` 的 `wParam` 热键 id 反查 `HotkeyAction`（与 `build_hotkey_specs` 严格互逆）。
pub fn hotkey_action_for_id(id: u32) -> Option<HotkeyAction> {
    match id {
        HOTKEY_ID_PREV => Some(HotkeyAction::PrevProfile),
        HOTKEY_ID_NEXT => Some(HotkeyAction::NextProfile),
        HOTKEY_ID_MASTER => Some(HotkeyAction::ToggleMaster),
        HOTKEY_ID_EMERGENCY => Some(HotkeyAction::EmergencyStop),
        d @ HOTKEY_ID_DIRECT_BASE..=18 => Some(HotkeyAction::DirectProfile(
            (d - HOTKEY_ID_DIRECT_BASE) as usize,
        )),
        _ => None,
    }
}

/// 创建控制热键动作有界通道（默认建议 `CONTROL_CHANNEL_CAPACITY`）。
pub fn create_hotkey_action_channel(
    capacity: usize,
) -> (Sender<HotkeyAction>, Receiver<HotkeyAction>) {
    bounded(capacity.max(1))
}

/// 纯函数：本地控制热键之间（含急停裸键/必填检查）以及控制热键与宏绑定键盘热键的冲突诊断。
pub fn find_hotkey_conflicts(
    hotkeys: &HotkeySettings,
    macro_hotkeys: &[HotkeyLookupKey],
) -> Vec<Diagnostic> {
    let mut out = hotkeys.validate();
    if macro_hotkeys.is_empty() {
        return out;
    }

    let macro_set: HashSet<HotkeyLookupKey> = macro_hotkeys.iter().copied().collect();
    for (_id, label, combo, _action) in named_entries(hotkeys) {
        if let Some(lookup) = combo.lookup_key() {
            if macro_set.contains(&lookup) {
                out.push(
                    Diagnostic::error(
                        codes::HOTKEY_CONFLICT,
                        format!(
                            "{label}（{}）与方案中的宏绑定键盘热键冲突",
                            combo.display_label()
                        ),
                    )
                    .with_suggestion("请修改全局控制热键，或调整对应宏绑定的键盘触发热键"),
                );
            }
        }
    }
    out
}

fn unregister_registered(ids: &[i32]) {
    for id in ids {
        win32::hotkey::unregister_hot_key(*id);
    }
}

/// 注册整批控制热键；任一项失败时立即注销本次已注册的项，返回带具体热键名与系统错误码的 `HOTKEY_CONFLICT`。
fn register_entries_strict(entries: &[NamedEntry]) -> Result<Vec<i32>, ApiError> {
    let mut registered: Vec<i32> = Vec::with_capacity(entries.len());
    for (id, label, combo, _action) in entries {
        let Some(lookup) = combo.lookup_key() else {
            unregister_registered(&registered);
            return Err(ApiError::new(
                codes::HOTKEY_CONFLICT,
                format!(
                    "{label}（{}）无法解析出有效主键 VK，拒绝注册全局热键",
                    combo.display_label()
                ),
            ));
        };
        let id_i32 = i32::try_from(*id).unwrap_or(0);
        let mods = combo_modifiers_mod_flags(combo);
        if let Err(os_err) = win32::hotkey::register_hot_key(id_i32, mods, u32::from(lookup.vk)) {
            unregister_registered(&registered);
            return Err(ApiError::new(
                codes::HOTKEY_CONFLICT,
                format!(
                    "注册{label}（{}）失败：组合已被其他程序或系统占用或不允许注册（Win32 错误码 {os_err}）",
                    combo.display_label()
                ),
            ));
        }
        registered.push(id_i32);
    }
    Ok(registered)
}

/// 纯函数：把急停热键排到最前，供启动容错优先注册急停热键（ADR 0004 阶段 2 真机冒烟改进）。
fn emergency_first_order(entries: &[NamedEntry]) -> Vec<&NamedEntry> {
    let mut out: Vec<&NamedEntry> = Vec::with_capacity(entries.len());
    for e in entries.iter().filter(|e| e.0 == HOTKEY_ID_EMERGENCY) {
        out.push(e);
    }
    for e in entries.iter().filter(|e| e.0 != HOTKEY_ID_EMERGENCY) {
        out.push(e);
    }
    out
}

/// 启动容错注册：急停热键最优先且失败即报错；其余热键逐项尽力注册，被占用项记入 `skipped` 返回而不连带弄丢急停。
fn register_entries_startup_resilient(
    entries: &[NamedEntry],
) -> Result<(Vec<i32>, Vec<String>), ApiError> {
    let mut ok_ids = Vec::with_capacity(entries.len());
    let mut skipped = Vec::new();
    for (id, label, combo, _action) in emergency_first_order(entries) {
        let is_emergency = *id == HOTKEY_ID_EMERGENCY;
        let Some(lookup) = combo.lookup_key() else {
            if is_emergency {
                return Err(ApiError::new(
                    codes::EMERGENCY_HOTKEY_REQUIRED,
                    "急停热键无法解析出有效 VK，拒绝启动",
                ));
            }
            skipped.push(format!("{label}（无法解析 VK）"));
            continue;
        };
        let id_i32 = i32::try_from(*id).unwrap_or(0);
        match win32::hotkey::register_hot_key(
            id_i32,
            combo_modifiers_mod_flags(combo),
            u32::from(lookup.vk),
        ) {
            Ok(()) => ok_ids.push(id_i32),
            Err(os_err) => {
                if is_emergency {
                    unregister_registered(&ok_ids);
                    return Err(ApiError::new(
                        codes::HOTKEY_CONFLICT,
                        format!(
                            "急停热键（{}）注册失败（Win32 错误码 {os_err}），请更换急停热键或关闭占用程序",
                            combo.display_label()
                        ),
                    ));
                }
                skipped.push(format!("{label}（{}）", combo.display_label()));
            }
        }
    }
    Ok((ok_ids, skipped))
}

/// 回滚时尽力恢复旧的可用热键（逐项尝试，不因某一项仍被占用而放弃其余可用热键，尤其尽量保住急停）。
fn register_entries_best_effort(entries: &[NamedEntry]) -> Vec<i32> {
    let mut ok_ids = Vec::with_capacity(entries.len());
    for (id, _label, combo, _action) in entries {
        if let Some(lookup) = combo.lookup_key() {
            let id_i32 = i32::try_from(*id).unwrap_or(0);
            if win32::hotkey::register_hot_key(
                id_i32,
                combo_modifiers_mod_flags(combo),
                u32::from(lookup.vk),
            )
            .is_ok()
            {
                ok_ids.push(id_i32);
            }
        }
    }
    ok_ids
}

/// 根据实际恢复成功的热键 id 集合计算未恢复（继续跳过）的热键标签，保证查询与运行状态一致。
fn skipped_labels_for_registered(entries: &[NamedEntry], registered_ids: &[i32]) -> Vec<String> {
    entries
        .iter()
        .filter(|(id, _, _, _)| {
            i32::try_from(*id).map_or(true, |id_i32| !registered_ids.contains(&id_i32))
        })
        .map(|(_, label, combo, _)| match combo.lookup_key() {
            Some(_) => format!("{label}（{}）", combo.display_label()),
            None => format!("{label}（无法解析 VK）"),
        })
        .collect()
}

enum HotkeyThreadCommand {
    Update {
        hotkeys: HotkeySettings,
        reply: mpsc::SyncSender<Result<(), ApiError>>,
    },
}

fn drain_hotkey_commands(
    cmd_rx: &Receiver<HotkeyThreadCommand>,
    current_hotkeys: &mut HotkeySettings,
    registered_ids: &mut Vec<i32>,
    skipped_labels: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    while let Ok(cmd) = cmd_rx.try_recv() {
        let HotkeyThreadCommand::Update { hotkeys, reply } = cmd;
        unregister_registered(registered_ids);
        registered_ids.clear();

        match register_entries_strict(&named_entries(&hotkeys)) {
            Ok(ids) => {
                *registered_ids = ids;
                *current_hotkeys = hotkeys;
                if let Ok(mut guard) = skipped_labels.lock() {
                    guard.clear();
                }
                let _ = reply.send(Ok(()));
            }
            Err(err) => {
                // 新集合失败：尽力恢复旧的可用热键集合，并把仍未恢复的项同步回 skipped_labels。
                let restored = register_entries_best_effort(&named_entries(current_hotkeys));
                let still_skipped =
                    skipped_labels_for_registered(&named_entries(current_hotkeys), &restored);
                *registered_ids = restored;
                if let Ok(mut guard) = skipped_labels.lock() {
                    *guard = still_skipped;
                }
                let _ = reply.send(Err(err));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_hotkey_message_pump(
    initial_hotkeys: HotkeySettings,
    action_tx: Sender<HotkeyAction>,
    cmd_rx: &Receiver<HotkeyThreadCommand>,
    ready_tx: mpsc::SyncSender<Result<u32, ApiError>>,
    done_tx: mpsc::SyncSender<()>,
    alive: &AtomicBool,
    stop_requested: &AtomicBool,
    skipped_labels: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    let tid = win32::msg::current_thread_id();
    // Win32 经典要求：调用 RegisterHotKey(None, ...) 前必须先通过 PeekMessage/GetMessage 创建本线程消息队列。
    win32::msg::force_create_message_queue();

    let (mut registered_ids, skipped) =
        match register_entries_strict(&named_entries(&initial_hotkeys)) {
            Ok(ids) => (ids, Vec::new()),
            Err(strict_err) => {
                match register_entries_startup_resilient(&named_entries(&initial_hotkeys)) {
                    Ok(pair) => pair,
                    Err(fatal) => {
                        let final_err = if fatal.code == codes::HOTKEY_CONFLICT {
                            fatal
                        } else {
                            strict_err
                        };
                        let _ = ready_tx.send(Err(final_err));
                        let _ = done_tx.send(());
                        return;
                    }
                }
            }
        };
    if let Ok(mut guard) = skipped_labels.lock() {
        *guard = skipped;
    }
    let mut current_hotkeys = initial_hotkeys;

    alive.store(true, Ordering::Release);
    if ready_tx.send(Ok(tid)).is_err() {
        unregister_registered(&registered_ids);
        alive.store(false, Ordering::Release);
        let _ = done_tx.send(());
        return;
    }

    'outer: loop {
        if stop_requested.load(Ordering::Acquire) {
            break 'outer;
        }
        drain_hotkey_commands(
            cmd_rx,
            &mut current_hotkeys,
            &mut registered_ids,
            skipped_labels,
        );

        while let Some(pm) = win32::msg::peek_next_message() {
            let message = pm.message();
            if message == WM_QUIT || stop_requested.load(Ordering::Acquire) {
                break 'outer;
            }
            if message == WM_APP_HOTKEY_COMMAND {
                drain_hotkey_commands(
                    cmd_rx,
                    &mut current_hotkeys,
                    &mut registered_ids,
                    skipped_labels,
                );
                continue;
            }
            if message == WM_HOTKEY {
                let id = u32::try_from(pm.w_param()).unwrap_or(u32::MAX);
                if let Some(action) = hotkey_action_for_id(id) {
                    // 优先无阻塞 try_send；队列瞬满时最多短等 5ms，绝不无限阻塞 Win32 消息泵。
                    if action_tx.try_send(action).is_err() {
                        let _ = action_tx.send_timeout(action, Duration::from_millis(5));
                    }
                }
                continue;
            }
            win32::msg::translate_and_dispatch(&pm);
        }

        drain_hotkey_commands(
            cmd_rx,
            &mut current_hotkeys,
            &mut registered_ids,
            skipped_labels,
        );
        win32::msg::wait_message_or_timeout(1_000);
    }

    unregister_registered(&registered_ids);
    alive.store(false, Ordering::Release);
    let _ = done_tx.send(());
}

/// 全局热键管理器句柄：持有专用 OS 消息线程，通过跨线程命令 + `PostThreadMessageW` 安全热更新与退出。
#[derive(Debug)]
pub struct GlobalHotkeyManager {
    thread_id: u32,
    cmd_tx: Sender<HotkeyThreadCommand>,
    join_handle: Option<std::thread::JoinHandle<()>>,
    done_rx: mpsc::Receiver<()>,
    alive: Arc<AtomicBool>,
    stop_requested: Arc<AtomicBool>,
    skipped_labels: Arc<std::sync::Mutex<Vec<String>>>,
}

impl GlobalHotkeyManager {
    /// 启动热键线程并在其中注册所有初始控制热键（就绪后才返回）。
    ///
    /// - `control_channel_capacity`：用于热键线程内部控制命令通道容量（限制在 4..=1024）；外部 `action_tx`
    ///   通常由调用方用 `create_hotkey_action_channel(CONTROL_CHANNEL_CAPACITY)` 创建传入。
    /// - 若热键已被占用（如 `ERROR_HOTKEY_ALREADY_REGISTERED = 1409`）或本地设置非法，注销已注册项并返回错误
    ///   （系统注册冲突返回 `ApiError(code = "HOTKEY_CONFLICT", ...)`，消息指明具体热键与组合）。
    pub fn start(
        hotkeys: &HotkeySettings,
        action_tx: Sender<HotkeyAction>,
        control_channel_capacity: usize,
    ) -> Result<Self, ApiError> {
        let local_errors = hotkeys.validate();
        if !local_errors.is_empty() {
            return Err(ApiError::from_diagnostics(local_errors));
        }

        let cap = control_channel_capacity.clamp(4, 1_024);
        let (cmd_tx, cmd_rx) = bounded::<HotkeyThreadCommand>(cap);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, ApiError>>(1);
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        let alive = Arc::new(AtomicBool::new(false));
        let alive_thread = Arc::clone(&alive);
        let stop_requested = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop_requested);
        let tid_slot = Arc::new(AtomicU64::new(0));
        let tid_slot_thread = Arc::clone(&tid_slot);
        let initial = hotkeys.clone();
        let skipped_labels = Arc::new(std::sync::Mutex::new(Vec::new()));
        let skipped_thread = skipped_labels.clone();

        let join_handle = std::thread::Builder::new()
            .name("macrobridge-hotkeys".to_string())
            .spawn(move || {
                // 提前记录 OS 线程 ID 供超时兜底投递 WM_QUIT；消息队列创建由主流程开头幂等完成。
                let tid = win32::msg::current_thread_id();
                tid_slot_thread.store(u64::from(tid), Ordering::Release);
                run_hotkey_message_pump(
                    initial,
                    action_tx,
                    &cmd_rx,
                    ready_tx,
                    done_tx,
                    &alive_thread,
                    &stop_thread,
                    &skipped_thread,
                );
            })
            .map_err(|e| {
                ApiError::new(
                    codes::HOTKEY_CONFLICT,
                    format!("无法创建全局热键专用线程：{e}"),
                )
            })?;

        match ready_rx.recv_timeout(HOTKEY_START_TIMEOUT) {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                cmd_tx,
                join_handle: Some(join_handle),
                done_rx,
                alive,
                stop_requested,
                skipped_labels,
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let tid = u32::try_from(tid_slot.load(Ordering::Acquire)).unwrap_or(0);
                if tid != 0 {
                    let _ = win32::msg::post_thread_message(tid, WM_QUIT, 0, 0);
                }
                drop(join_handle);
                Err(ApiError::new(
                    codes::HOTKEY_CONFLICT,
                    "等待全局热键线程注册就绪超时",
                ))
            }
        }
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// 启动容错跳过的非急停热键列表（格式 `标签（组合）`）；急停热键只要成功注册绝不进入此列表。
    pub fn skipped_hotkey_labels(&self) -> Vec<String> {
        self.skipped_labels
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 热更新全局控制热键：同步等待热键线程结果（最长 2s 防死等）。
    ///
    /// 线程内先注销旧热键再注册新集合；若新集合注册失败，会**尽力恢复旧的可用热键**并返回
    /// `HOTKEY_CONFLICT`，确保不会把急停热键静默永久弄丢。
    pub fn update_hotkeys(&self, hotkeys: &HotkeySettings) -> Result<(), ApiError> {
        let local_errors = hotkeys.validate();
        if !local_errors.is_empty() {
            return Err(ApiError::from_diagnostics(local_errors));
        }
        if !self.is_alive() {
            return Err(ApiError::new(
                codes::HOTKEY_CONFLICT,
                "全局热键线程已停止，无法更新热键",
            ));
        }

        let (reply_tx, reply_rx) = mpsc::sync_channel::<Result<(), ApiError>>(1);
        self.cmd_tx
            .send_timeout(
                HotkeyThreadCommand::Update {
                    hotkeys: hotkeys.clone(),
                    reply: reply_tx,
                },
                Duration::from_millis(500),
            )
            .map_err(|_| {
                ApiError::new(
                    "HOTKEY_UPDATE_TIMEOUT",
                    "热键重注册请求入队超时，旧热键保持不变",
                )
            })?;

        let _ = win32::msg::post_thread_message(self.thread_id, WM_APP_HOTKEY_COMMAND, 0, 0);

        match reply_rx.recv_timeout(HOTKEY_UPDATE_TIMEOUT) {
            // skipped_labels 已由热键线程在回复前按实际注册/恢复结果同步更新，避免并发更新互相覆盖。
            Ok(result) => result,
            Err(_) => Err(ApiError::new(
                "HOTKEY_UPDATE_TIMEOUT",
                "热键重注册请求响应超时（2 秒），请检查热键线程状态",
            )),
        }
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(join) = self.join_handle.take() {
            self.stop_requested.store(true, Ordering::Release);
            if self.thread_id != 0 {
                let _ =
                    win32::msg::post_thread_message(self.thread_id, WM_APP_HOTKEY_COMMAND, 0, 0);
                let _ = win32::msg::post_thread_message(self.thread_id, WM_QUIT, 0, 0);
            }
            if self.done_rx.recv_timeout(HOTKEY_STOP_TIMEOUT).is_ok() {
                let _ = join.join();
            } else {
                if self.thread_id != 0 {
                    let _ = win32::msg::post_thread_message(self.thread_id, WM_QUIT, 0, 0);
                }
                drop(join);
            }
        }
        self.thread_id = 0;
    }
}

impl Drop for GlobalHotkeyManager {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::KeyRef;

    #[test]
    fn emergency_first_order_puts_emergency_id_before_others() {
        let hk = HotkeySettings::default();
        let entries = named_entries(&hk);
        let ordered = emergency_first_order(&entries);
        assert_eq!(ordered.len(), entries.len());
        assert_eq!(ordered[0].0, HOTKEY_ID_EMERGENCY);
        assert_eq!(ordered[0].3, HotkeyAction::EmergencyStop);
    }

    #[test]
    fn skipped_labels_after_rollback_match_only_unregistered_entries() {
        let hk = HotkeySettings::default();
        let entries = named_entries(&hk);
        // 模拟回滚后除总开关（Ctrl+Alt+M）外其余热键均恢复成功。
        let registered: Vec<i32> = entries
            .iter()
            .filter(|e| e.0 != HOTKEY_ID_MASTER)
            .map(|e| i32::try_from(e.0).unwrap_or(0))
            .collect();
        let skipped = skipped_labels_for_registered(&entries, &registered);
        assert_eq!(skipped.len(), 1);
        assert!(skipped[0].contains("总开关"));
        assert!(skipped[0].contains("Ctrl+Alt+M"));

        let all_registered: Vec<i32> = entries
            .iter()
            .map(|e| i32::try_from(e.0).unwrap_or(0))
            .collect();
        assert!(skipped_labels_for_registered(&entries, &all_registered).is_empty());
    }

    #[test]
    fn modifier_flags_include_norepeat_and_each_modifier_bit() {
        let ctrl_alt = HotkeyCombo::new(KeyRef::named("M"), true, true, false, false);
        let without_nr = modifier_bits_without_norepeat(&ctrl_alt);
        assert_eq!(without_nr, MOD_CONTROL.0 | MOD_ALT.0);
        assert_eq!(without_nr & MOD_NOREPEAT.0, 0);

        let full = combo_modifiers_mod_flags(&ctrl_alt);
        assert_eq!(full & MOD_NOREPEAT.0, MOD_NOREPEAT.0);
        assert_eq!(full & without_nr, without_nr);

        let all_mods = HotkeyCombo::new(KeyRef::named("F12"), true, true, true, true);
        let all_bits = modifier_bits_without_norepeat(&all_mods);
        assert_eq!(
            all_bits,
            MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0 | MOD_WIN.0
        );
        assert_eq!(
            combo_modifiers_mod_flags(&all_mods),
            all_bits | MOD_NOREPEAT.0
        );
        let none_mod = HotkeyCombo::new(KeyRef::named("F8"), false, false, false, false);
        assert_eq!(modifier_bits_without_norepeat(&none_mod), 0);
    }

    #[test]
    fn default_hotkeys_produce_seven_specs_with_unique_ids() {
        let settings = HotkeySettings::default();
        let specs = build_hotkey_specs(&settings);
        assert_eq!(specs.len(), 7); // prev/next/master/emergency 4 项 + 默认前 3 个直达
        let ids: Vec<u32> = specs.iter().map(|s| s.0).collect();
        assert_eq!(ids, vec![1, 2, 3, 4, 10, 11, 12]);
        let unique: HashSet<u32> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len());

        assert_eq!(specs[0].2, HotkeyAction::PrevProfile);
        assert_eq!(specs[1].2, HotkeyAction::NextProfile);
        assert_eq!(specs[2].2, HotkeyAction::ToggleMaster);
        assert_eq!(specs[3].2, HotkeyAction::EmergencyStop);
        assert_eq!(specs[4].2, HotkeyAction::DirectProfile(0));
        assert_eq!(specs[5].2, HotkeyAction::DirectProfile(1));
        assert_eq!(specs[6].2, HotkeyAction::DirectProfile(2));
        assert_eq!(specs[2].1, settings.master_toggle);
        assert_eq!(specs[3].1, settings.emergency_stop);
    }

    #[test]
    fn build_specs_skips_none_direct_slots_and_maps_zero_based_slots() {
        let settings = HotkeySettings {
            direct_profiles: vec![
                None,
                Some(HotkeyCombo::new(
                    KeyRef::named("F4"),
                    true,
                    true,
                    false,
                    false,
                )),
                None,
                Some(HotkeyCombo::new(
                    KeyRef::named("F5"),
                    true,
                    true,
                    false,
                    false,
                )),
                None,
                None,
                None,
                None,
                Some(HotkeyCombo::new(
                    KeyRef::named("F9"),
                    true,
                    true,
                    false,
                    false,
                )),
            ],
            ..HotkeySettings::default()
        };
        let specs = build_hotkey_specs(&settings);
        assert_eq!(specs.len(), 7); // 4 固定 + 3 非空直达
        let directs: Vec<(u32, HotkeyAction)> = specs[4..].iter().map(|s| (s.0, s.2)).collect();
        assert_eq!(
            directs,
            vec![
                (11, HotkeyAction::DirectProfile(1)),
                (13, HotkeyAction::DirectProfile(3)),
                (18, HotkeyAction::DirectProfile(8)),
            ]
        );
    }

    #[test]
    fn build_specs_empty_direct_profiles_keeps_four_fixed_hotkeys() {
        let settings = HotkeySettings {
            direct_profiles: Vec::new(),
            ..HotkeySettings::default()
        };
        let specs = build_hotkey_specs(&settings);
        assert_eq!(specs.len(), 4);
        assert_eq!(
            specs.iter().map(|s| s.2).collect::<Vec<_>>(),
            vec![
                HotkeyAction::PrevProfile,
                HotkeyAction::NextProfile,
                HotkeyAction::ToggleMaster,
                HotkeyAction::EmergencyStop,
            ]
        );
    }

    #[test]
    fn action_for_id_roundtrips_specs_and_rejects_unknown_ids() {
        let settings = HotkeySettings::default();
        for (id, _combo, action) in build_hotkey_specs(&settings) {
            assert_eq!(hotkey_action_for_id(id), Some(action));
        }
        for slot in 0..9_usize {
            assert_eq!(
                hotkey_action_for_id(HOTKEY_ID_DIRECT_BASE + slot as u32),
                Some(HotkeyAction::DirectProfile(slot))
            );
        }
        for bad in [0_u32, 5, 6, 7, 8, 9, 19, 100, u32::MAX] {
            assert_eq!(hotkey_action_for_id(bad), None);
        }
    }

    #[test]
    fn fixed_ids_and_direct_ids_never_overlap() {
        let all_slots = HotkeySettings {
            direct_profiles: (0..9)
                .map(|i| {
                    Some(HotkeyCombo::new(
                        KeyRef::named(&format!("F{}", i + 1)),
                        true,
                        true,
                        true,
                        false,
                    ))
                })
                .collect(),
            ..HotkeySettings::default()
        };
        let specs = build_hotkey_specs(&all_slots);
        assert_eq!(specs.len(), 13); // 4 固定 + 9 直达全启用
        let fixed_ids: Vec<u32> = specs[..4].iter().map(|s| s.0).collect();
        assert!(fixed_ids.iter().all(|id| *id < HOTKEY_ID_DIRECT_BASE));
        let direct_ids: Vec<u32> = specs[4..].iter().map(|s| s.0).collect();
        assert!(direct_ids.iter().all(|id| *id >= HOTKEY_ID_DIRECT_BASE));
    }

    #[test]
    fn find_conflicts_clean_for_default_and_non_overlapping_macro_keys() {
        let settings = HotkeySettings::default();
        assert!(find_hotkey_conflicts(&settings, &[]).is_empty());
        let macro_key = HotkeyLookupKey {
            vk: 0x78, // F9
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
        };
        assert!(find_hotkey_conflicts(&settings, &[macro_key]).is_empty());
    }

    #[test]
    fn find_conflicts_detects_internal_duplicate_hotkeys() {
        let settings = HotkeySettings {
            next_profile: HotkeySettings::default().prev_profile,
            ..HotkeySettings::default()
        };
        let diags = find_hotkey_conflicts(&settings, &[]);
        assert!(!diags.is_empty());
        assert!(diags
            .iter()
            .any(|d| d.code == codes::HOTKEY_CONFLICT && d.message.contains("冲突")));
    }

    #[test]
    fn find_conflicts_detects_collision_with_macro_hotkeys() {
        let settings = HotkeySettings::default();
        let master_key = settings.master_toggle.lookup_key().unwrap();
        let diags = find_hotkey_conflicts(&settings, &[master_key]);
        assert!(diags.iter().any(|d| {
            d.code == codes::HOTKEY_CONFLICT
                && d.message.contains("宏绑定")
                && d.message.contains("总开关热键")
        }));
    }

    #[test]
    fn find_conflicts_uses_exact_modifier_matching_no_false_positive() {
        let settings = HotkeySettings::default();
        let master = settings.master_toggle.lookup_key().unwrap();
        // 多一个 Shift 修饰键，不应与 Ctrl+Alt+M 判为相同热键。
        let similar = HotkeyLookupKey {
            shift: true,
            ..master
        };
        assert!(find_hotkey_conflicts(&settings, &[similar]).is_empty());
    }

    #[test]
    fn find_conflicts_catches_bare_letter_and_emergency_bare_key_problems() {
        let bare_prev = HotkeySettings {
            prev_profile: HotkeyCombo::new(KeyRef::named("P"), false, false, false, false),
            ..HotkeySettings::default()
        };
        let diags = find_hotkey_conflicts(&bare_prev, &[]);
        assert!(diags.iter().any(|d| d.code == codes::HOTKEY_CONFLICT));

        let bad_emergency = HotkeySettings {
            emergency_stop: HotkeyCombo::new(KeyRef::named("K"), false, false, false, false),
            ..HotkeySettings::default()
        };
        let diags2 = find_hotkey_conflicts(&bad_emergency, &[]);
        assert!(diags2
            .iter()
            .any(|d| d.code == codes::EMERGENCY_HOTKEY_REQUIRED));

        // 急停主键无法解析 VK（纯扫描码无 VK 映射）同样拒绝。
        let invalid_emergency = HotkeySettings {
            emergency_stop: HotkeyCombo::new(
                KeyRef::scan_code(0x76, false),
                true,
                true,
                false,
                false,
            ),
            ..HotkeySettings::default()
        };
        assert!(invalid_emergency.emergency_stop.lookup_key().is_none());
        assert!(find_hotkey_conflicts(&invalid_emergency, &[])
            .iter()
            .any(|d| d.code == codes::EMERGENCY_HOTKEY_REQUIRED));
    }

    #[test]
    fn action_channel_is_bounded_and_try_send_nonblocking() {
        let (tx, rx) = create_hotkey_action_channel(2);
        assert!(tx.try_send(HotkeyAction::ToggleMaster).is_ok());
        assert!(tx.try_send(HotkeyAction::EmergencyStop).is_ok());
        assert!(tx.try_send(HotkeyAction::NextProfile).is_err());
        assert_eq!(rx.try_recv().ok(), Some(HotkeyAction::ToggleMaster));
        assert_eq!(rx.try_recv().ok(), Some(HotkeyAction::EmergencyStop));
    }

    #[test]
    #[ignore = "真机交互测试：需阶段 3 人工 UAT 手动执行"]
    fn manual_hotkey_manager_lifecycle_and_synthetic_wm_hotkey_delivery() {
        let obscure =
            |vk_name: &str| HotkeyCombo::new(KeyRef::named(vk_name), true, true, true, false);
        let settings = HotkeySettings {
            prev_profile: obscure("F17"),
            next_profile: obscure("F18"),
            master_toggle: obscure("F19"),
            emergency_stop: obscure("F20"),
            direct_profiles: vec![
                Some(obscure("F21")),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ],
        };
        let (tx, rx) = create_hotkey_action_channel(32);
        let manager = match GlobalHotkeyManager::start(&settings, tx, 16) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("初始冷门组合被其他软件占用，跳过真机热键生命周期断言：{e}");
                return;
            }
        };
        assert!(manager.is_alive());

        // 不按键直接向线程投递合成 WM_HOTKEY，验证消息泵 id -> HotkeyAction 路由。
        assert!(win32::msg::post_thread_message(
            manager.thread_id,
            WM_HOTKEY,
            HOTKEY_ID_EMERGENCY as usize,
            0,
        ));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).ok(),
            Some(HotkeyAction::EmergencyStop)
        );

        let mut updated = settings.clone();
        updated.master_toggle = obscure("F22");
        manager.update_hotkeys(&updated).unwrap();
        manager.stop();
    }
}
