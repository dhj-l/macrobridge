# ADR 0008：按键识别模式绑定「主窗口前台 + 方案页」作用域与识别期物理 Up 送达引擎

- 状态：已接受（阶段 2 热修，2026-12-30；2026-12-31 热修修订系统级前台判定与 `IDENT_FOREGROUND_NOT_ACTIVE` 契约收紧）
- 关联：ADR 0006、`docs/api-contract.md` 4.4 / 7.7，PRD 6.3 / 11.1 / 12.3 / 12.4

## 1. 背景与已实锤根因

1. **识别屏蔽缺少前台作用域**：低级鼠标钩子是全局的，`evaluate_mouse_event` 只看 `mouse_identification_enabled`，没有主窗口可见/未最小化/前台聚焦判断；前端心跳每 5 秒无条件续期。用户切到游戏或其他应用后，右键/中键/X1/X2 仍被全局吞掉，宏也无法触发。
2. **后端自动关闭被前端心跳复活**：切方案/热键/总开关会调用 `disable_identification_now`，但前端开关状态未同步、心跳继续，5 秒后又把识别模式打开。
3. **识别模式吞掉物理 Up**：`deliver_hook_event_ex` 对 `ident_consumed` 事件只投 `self_test_tx` 就返回，物理 Up 不到达引擎 → `physically_pressed_mouse` 与 `release_barrier` 长期残留 → 后续按下被 `already_down`/屏障拦截（切方案后宏不触发）；同时按住循环 `holdRepeat` 收不到松开永远停不下来。
4. **窗口失焦/最小化无即时关闭路径**：原来只依赖前端卸载与 20 秒心跳超时兜底，延迟过大。

## 2. 决策一：后端权威前台门控（前端无法绕过）

- **2026-12-31 根因修订**：Tao 0.38 的 `w.is_focused()` 读取顶层 HWND `WM_SETFOCUS/WM_KILLFOCUS` 维护的字段；WebView2 子窗口持有键盘焦点时顶层 HWND 收到 `WM_KILLFOCUS`，`is_focused()` 变为 false，而系统前台仍是主窗口窗口树，导致识别被误判关闭（且旧契约返回 `Ok(())` 造成前端假开启）。因此 `main_window_foreground_check` 不再使用 `w.is_focused()`，统一改为 `win_platform::foreground::main_window_is_system_foreground`：主窗口 `is_visible() && !is_minimized()`，且 `GetForegroundWindow` 非空、`GetWindowThreadProcessId` 的 PID == `GetCurrentProcessId`、前台 HWND 的 `GetAncestor(hwnd, GA_ROOT)` 等于主窗口根句柄（主窗口自身或其 WebView 子窗口均算；同进程 toast/浮层 HWND 根句柄不同，不能冒充主窗口）。Win32 `unsafe` 仍封装在 `crates/win-platform/src/win32/foreground.rs` 并附 SAFETY 注释，纯判定函数在 `src/foreground.rs` 可无 OS 依赖测试。
- `AppService::set_mouse_identification_mode(true)` 先调用 `main_window_foreground_check`（契约收紧）：
  - 前台为 false：不置位、不刷新 `ident_heartbeat`、返回 `Err(ApiError { code: "IDENT_FOREGROUND_NOT_ACTIVE", message: "主窗口未处于系统前台，已保持默认鼠标行为" })`；若此刻仍处于激活态则立即 `force_disable_mouse_identification("主窗口失去前台")`（`enabled=false` 不受门控影响，始终幂等 `Ok`）。
  - 前台为 true：同步设置 `IdentForegroundGate = true`、刷新心跳、在 `InputEventSwitches::sync_lock` 内写 `identification_active` 并同步钩子开关。
  - 返回类型仍为 `Result<(), ApiError>`（TS `null`），不改变 `api.ts` IR 结构。
- 新增轻量前台观察线程 `macrobridge-ident-foreground`：识别激活期间每 50ms 检查一次上述系统级前台，失焦/最小化/隐藏即写门控 false 并强制关闭（写日志 `已自动关闭鼠标按键识别模式（主窗口失去前台），已恢复鼠标默认行为`）。未激活时不调用壳层闭包、不改门控，无后台空转开销。
- 壳层 `lib.rs` 对最小化 `Resized` 且 `is_minimized()`、`CloseRequested` 隐藏到托盘立即调用 `AppService::notify_main_window_foreground_lost()`；对 `WindowEvent::Focused(false)` 不再立即强关，而是后台线程延迟 100ms 后用代次计数器（`FocusLossEpoch`）与同一系统级前台闭包复核：代次仍有效且系统前台已不属于主窗口窗口树才调用 `notify_main_window_foreground_lost()`；期间收到 `Focused(true)`（或其他使代次递增的立即关闭事件）或复核时系统前台已回到主窗口树则取消关闭。
- `win_platform::hook::IdentForegroundGate` 通过 `HookHandle::start` 共享给 `HookShared`；鼠标钩子回调只做一次原子 `is_allowed()` load，绝不调用 Tauri/阻塞 API。`evaluate_mouse_event` 必须同时满足 `ident_enabled && ident_foreground_allowed` 才进入识别消费；门控为 false 时清掉残留 `ident_suppressed_mouse_mask` 并按正常 `on_mouse_button` 路由/投递，左键始终不吞。

## 3. 决策二：识别消费的物理 Up 必须送达引擎 release 通道（架构不变量）

- `deliver_hook_event_ex` 对 `ident_consumed=true`：
  - 始终 `try_send` 到 `self_test_tx`（高亮/自检泵不因引擎队列拥塞丢失）；
  - 若 `event.is_release()`，再投 `release_tx`（满时按普通 Release 兜底投 `normal_tx`）；
  - Down 仍绝不投 `normal_tx` / `release_tx`，因此识别期按下绝不触发宏，也不改动引擎物理按下集。
- 引擎收到识别期 Up 只走 `HookEventKind::MouseUp` 清理路径：`physically_pressed_mouse.remove`、`release_barrier.remove`、`handle_hold_release_for_trigger` 取消 `holdRepeat`（`CancelledByRelease`）；因识别期 Down 未进引擎，`start_pair_release_for_trigger` 无配对状态不会启动新宏。
- 进入识别模式时不强制取消已有任务（保持 `holdRepeat` 语义不变）；由于物理 Up 始终能送达引擎，不可能出现“无物理按住却持续循环”，且切方案时 `apply_profile_switch` 的 `current_physical_barrier` 基于准确物理按下集，松开即清屏障，新方案第一次按下即可触发。
- `engine_host::schedule_hotkey_profile_switch` / 热键总开关 / 急停仍复用同一个 `disable_identification_now` 状态机（同一 `Arc<InputEventSwitches>` + `Arc<Mutex<HookHandle>>` 锁顺序），与主线程命令路径无竞态。

## 4. 决策三：前端焦点/可见性感知且不再复活外部自动关闭

- `utils/mouseIdentification.ts`：`createMouseIdentificationLifecycle` 增加 `setFocused/setVisible`，仅 `active && focused && visible` 才心跳续期；失焦/隐藏立即 `stop()`（清定时器 + `setEnabled(false)`），后台 `start()` 直接返回；保留 generation guard 处理 start 在途 stop 的竞态。2026-12-31 起消除假开启：`start`/`reassert`/心跳的 `setEnabled(true)` 抛错或返回未生效结果（`false` / `{enabled:false}` / `{active:false}`）时，lifecycle 在代次匹配下置 `active=false`、清心跳定时器并依次回调 `onError` 与 `onEnableFailed`；controller 的 `onEnableFailed` 将 `userEnabled=false`、写入明确 `notice`（`IDENT_FOREGROUND_NOT_ACTIVE` 对应「主窗口未处于系统前台，已保持默认鼠标行为」）并 `emit()`。心跳失败同时终止后续心跳定时器，不会每 5 秒重复请求/弹窗刷屏；开关须由用户手动重新开启。
- 新增纯逻辑 `createMouseIdentificationController`：协调「页面高亮开 + 页面识别开关 + 窗口聚焦 + 文档可见」四条件；失焦暂停（开关保持开、显示暂停提示）并停止心跳，回到前台自动恢复；通知外部切方案/总开关/急停时关闭开关、停止心跳并显示非侵入提示，绝不自动重开，手动重新打开才恢复。
- `stores/engine.ts` 新增 `profileChangeSeq`，每次收到 `engine://profile-changed` 递增（覆盖热键/托盘/界面切方案，即使方案未变化）；`MouseKeyIndicator.vue` 监听 `window blur/focus`、`document visibilitychange` 及 store 的 `profileChangeSeq` / `activeProfileId` / `masterEnabled` / `emergencyStopped` 变化驱动控制器，并在卸载时 `dispose()` 兜底关闭；`contextmenu` 守卫继续仅在方案页根容器、`ident-mode` 为真时生效。
- 文案明确：仅当 MacroBridge 窗口在前台且停留在本页时屏蔽右键/中键/X1/X2，切到其他应用/失焦/最小化自动恢复正常，左键保持正常。
- **「暂时暂停宏触发以便安全识别」按钮**：该按钮调用 `engineStore.setMasterEnabled(false)` 仅用于临时关闭宏触发，不能同时关闭识别模式。前端新增纯逻辑 `createMasterPauseCoordinator`：调用前设置内部标记，watcher 对本次“内部发起”的 `masterEnabled true→false` 跳过 `notifyMasterChanged()`；成功后在总开关关闭状态立即调用 `identController.reassert()`（`lifecycle.reassert()` 重新发送 `set_mouse_identification_mode(true)` 并重置心跳），识别开关保持开、无 notice、心跳正常；失败时复位内部标记且不动识别。其他来源（顶栏/托盘/热键/急停）的 masterEnabled 变化照旧传播关闭识别。后端 `set_master_enabled` 语义与冻结 IPC 不变（仍会先强制关闭识别），因此按钮场景日志可能出现“自动关闭（切换总开关）→ 已开启”两条，但最终识别保持生效且总开关关闭；总开关关闭 + 识别开启时钩子识别分支独立优先于 `triggers_enabled=false` 路由（X1/X2/右键仍只识别/吞默认行为/不触发宏）。

## 5. 测试约束

- 所有自动测试使用 Mock / 纯状态机与假定时器，不触碰真实 OS 键鼠、不安装真实全局钩子、不弹 UAC。
- 覆盖：钩子前台门控与残留识别掩码清理、识别 Down/Up 分流与 release 队列满兜底、引擎识别期 Up 清理 holdRepeat/物理状态且不启动新任务、切方案屏障清除后新方案第一次按下触发、前台门控不置位/不延心跳/失焦快速自动关闭、20 秒超时行为保持、前端失焦/隐藏停止与恢复、在途 start 竞态、外部切方案/总开关/急停关闭且不复活、store 事件联动；2026-12-31 增补：模拟顶层 `WM_KILLFOCUS` 但系统前台仍在主窗口/WebView 子窗口时检查为 true 且识别不被关闭（同进程 toast 根句柄不符不算）、真实切到其他进程 100ms 延迟复核后关闭、`Focused(true)` 代次取消延迟关闭、开启/心跳前台失败返回 `IDENT_FOREGROUND_NOT_ACTIVE` 且前端 `active`/`userEnabled` 同步回落与防刷屏。
