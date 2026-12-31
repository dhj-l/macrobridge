# ADR 0004：阶段 2 集成线程唤醒、UAC 交接顺序、只读安全策略与壳层细节决策

- 状态：已接受（阶段 2 集成总指挥实施记录，2026-12-29）
- 关联：PRD 6.3 / 10 / 11.5 / 12.5 / 13 / 16.3 / 17 / 21.3，`docs/api-contract.md` 4.5、7.7，ADR 0002 / 0003

## 1. 依赖与契约边界

- 根 `[workspace.dependencies]` 仅补入预批准表已有的 `tracing-appender = "0.2.6"`；不新增未预批准的顶层依赖。
- `core-types` IR / IPC 结构与 `apps/desktop/src/types/api.ts` **零修改**（`pnpm api:check` 验证）。
- 磁盘日志使用 `tracing_appender::non_blocking`（`lossy(true)` + `buffered_lines_limit(8192)`，永不阻塞调用方）包装一个自实现的按大小滚动写入器：保留 `macrobridge.log` 与 `.1`～`.4` 共 5 个文件，每个 ≤ 5 MiB（满足 PRD 13.4 上限且无需新增 `tracing-subscriber` 直接依赖）。`NonBlocking` 由 `app-service` 的 `LogHub` 直接按格式化文本行写入，`WorkerGuard` 在停机收尾时释放并等待落盘完成。
- 日志隐私：所有引擎/宿主日志只写宏名、错误码、状态摘要与 `<type_text len=N>` 等价摘要，绝不写入 `type_text` 明文；集成测试验证含中文 `type_text` 宏运行后内存日志与磁盘日志均不含明文。

## 2. 钩子通道唤醒与引擎宿主循环

- `HookSenderSet` 在钩子回调中只做 crossbeam `try_send`，不调用 `HighResWaitTimer::wake()`。因此 `app-service` 为普通队列、Release 队列、热键动作通道各配置一个**轻量桥接转发线程**：
  - 桥接线程在原始 `Receiver` 上 `recv_timeout(200ms)` 阻塞等待（不轮询，200ms 超时仅用于检查停机标志保证可 join）；
  - 收到事件立即转发进引擎内部通道并**立即调用 `timer.wake()`**（最多附带收集当批 ≤255 条后一次唤醒）。
- 引擎循环优先级严格为：热键 + 控制通道（≤64 条/批） → 真实测试倒计时到期检查（在取消/急停之后，避免同批取消后误发 `RunMacroOnce`） → Release 队列（≤1024/轮） → 普通队列（≤256/轮） → `engine.tick()`。
- 每轮处理完控制与 `tick` 后，按 `runtime_stats()` 的 `profile_generation`、`master_enabled`、`emergency_stopped`、`run_state`（`triggers_enabled = master_enabled && !emergency_stopped && run_state == Running`）、`active_profile_id` 与配置 `routing_epoch` 重建 `RuntimeRoutingTable::from_profile(...)` 并 `store` 到与钩子回调共享的同一个 `ArcSwap<RuntimeRoutingTable>`；编译缓存统一由 `CompiledProgram::compile` 生成并按宏 `revision`/`program` 相等复用 `Arc`。
- 空闲时无未决 deadline/节流项则 `timer.wait_until(None)` 无限挂起（零忙轮询）；若通道仍有剩余未排空批次则 `timeout = Some(0)` 立即接续下一轮防积压。
- 共享后端 `Arc<Mutex<WinSendInputBackend>>` 通过 `SharedWinSink` 实现 `InputSink` 注入 `EngineCore`；引擎宿主每轮调用 `take_fallback_warnings()` 转为 Warning 日志（code `INPUT_SCANCODE_FALLBACK_VK`），不丢在 `Box` 内。
- 状态快照：引擎宿主维护 `ArcSwap<EngineStatusDto>` 与 `ArcSwap<Vec<RunningTaskDto>>`（内容变化即原子替换，无锁读取），`engine://status` 事件按 50ms 合并节流但关键状态（master/emergency/run_state/active_profile/hook_status/真实测试）变更立即推送；`tasks-changed` 按 100ms（≤10Hz）合并推送；日志按 200ms 或累计 50 条推送，内存环形缓冲 500 条。
- 确认类命令（`switch_profile`/`set_master_enabled`/`emergency_stop` 等）通过带 3 秒超时的 request-reply（`std::sync::mpsc::sync_channel`）在**引擎线程执行完 `handle_control` + `tick`、完成路由 `ArcSwap` 与状态快照刷新之后**才发送回复给外层 `spawn_blocking` 调用方；Tauri 主线程从不阻塞。

## 3. UAC 交接、单实例与停机序列（已同步 `api-contract.md` 4.5）

- `SingleInstanceGuard` 含 `PhantomData<Rc<()>>` 非 `Send`，保存在 `src-tauri` 的**主线程 `thread_local!`**，释放只在主线程执行（`run_on_main_thread` 或 `RunEvent::Exit` 回调）。
- 新实例启动抢 Mutex 最长 1.5 秒、每 50ms 重试一次（既吸收正常 UAC 交接窗口，又避免普通重复双击空等 5 秒误以为无响应）；超时仍被占用则弹原生 `MessageBoxW` 提示已有实例并直接返回退出进程（未启动任何钩子/服务）。
- `restart_as_admin` 严格按：① 工作线程调 `restart_process_as_admin` → ② Err（含 `UAC_CANCELLED`）时直接返回错误码、旧实例继续原状态运行（`decide_admin_restart_after_launch` 纯函数有单测覆盖） → ③ `Ok` 时先在 `spawn_blocking` 工作线程执行 `service.shutdown()`（内部先同步 `SetMasterEnabled(false)` 释放全部账本再停钩子/注销热键/停后台线程并 join/flush），完成后再 `run_on_main_thread` 仅释放主线程单实例 Mutex、置 `allow_exit` 并 `app.exit(0)`。
- 正常退出路径（托盘“退出”）：后台线程执行同一 `service.shutdown()` 序列，完成后 `run_on_main_thread` 释放主线程单实例 Mutex、置 `allow_exit` 并 `app.exit(0)`；主窗口 X 按钮拦截隐藏到托盘（首次弹一次非抢焦点原生提示）。**任何路径都不在主线程调用 `AppService::shutdown()`**：`RunEvent::Exit` 若发现 `shutdown_done` 未完成（异常退出路径），只做非阻塞兜底（`request_nonblocking_shutdown` 置停机标志并唤醒 + 一次 `release_stuck_common_inputs()` + 释放 thread_local Mutex）。托盘 `set_menu`/`set_tooltip` 一律在非阻塞 `run_on_main_thread` 闭包内执行，且 `engine_host` 先发送 `pending_replies` 再调用 `shell_hooks`，彻底消除主线程停机与托盘 `with_inner_blocking` 互等死锁。

## 4. 只读配置下的安全操作豁免

- 所有持久化写命令（宏/方案/绑定增删改、设置更新、配置包提交导入）在 `read_only=true` 时返回 `CONFIG_READ_ONLY`，且磁盘高版本 `config.json` 绝不被覆盖（另有 `profile-store` 双层保护）。
- **安全与运行时豁免（ADR 决策）**：急停 `emergency_stop`、总开关 `set_master_enabled`（尤其是关闭）、运行中切方案 `switch_profile`、自检开启/停止等涉及人身与设备安全或运行时控制的命令在只读模式下仍返回 `Ok` 并生效于运行时；仅跳过 `config.json` 持久化并记 Info/Warning 日志说明，绝不因只读模式阻止用户关闭宏或急停。

## 5. 真实测试（`test_macro_live`）与自检模拟

- 真实测试倒计时**不另起 sleep/condvar 线程**：`LiveTestRecord` 存 `due_micros`（基于与引擎相同的 QPC `Clock` 微秒时钟）存入 `Arc<Mutex<LiveTestShared>>`；引擎宿主循环计算 `wait_until` 超时时纳入 `due_micros - now`。倒计时结束由引擎线程自身触发 `RunMacroOnce`，并在 **`tick()` 之前**立即检查 `running_tasks()` 是否包含该 `session_id`（`task_id == session_id`）以确认是否真正启动（避免极短宏在首轮 `tick` 内已完成而被误判为拒绝）；启动被拒时写 `ENGINE_LIVE_TEST_REJECTED` Warning 日志并把会话置为 `Failed`/`Cancelled`。运行终态优先由 `MacroRunFinished { summary }.outcome` 映射：仅 `Completed` 标 `Completed`；`CancelledByRelease`/`CancelledByProfileSwitch`/`StoppedByUser`/`MasterDisabled`/`EmergencyStopped` 标 `Cancelled`（附原因）；`InputSendFailed`/`RateLimitTripped` 标 `Failed`（未匹配到完成回报的消失兜底也只标 Cancelled/Failed，绝不误标 Completed）。
- 取消方式：`cancel_live_test` 或急停/关总开关立即修改会话状态并调用 `timer.wake()` 打断高精度定时器挂起（等同立即唤醒取消定时等待，零忙轮询）；执行中取消同步发送 `StopTask` 并由 request-reply 确认账本释放。该方案消除了倒计时线程与引擎线程对 `Running` 状态写入的竞态，已写入 `docs/api-contract.md` 7.7 补充说明。
- `test_simulate_mouse_action` 校验 `self_test_active` 且主窗口 `is_visible() && is_focused()`；把 `mouse_click` 编译为 IR 后经 `RunMacroOnce` 交给引擎账本执行（不阻塞调用方与主线程保持期，急停/StopTask 立即释放），并在 `sim_sessions` 追踪，`stop_input_self_test` 立即对所有在途模拟会话发 `StopTask` 取消保持。同时向 `self_test_tx` 投递离散 down/up，与真实钩子自检事件走同一个 `self_test_tx` 节流泵（50ms 或满 32 条合并，逐条按 `engine://self-test` 负载 `SelfTestEvent` 发送，绝不发送鼠标移动或滚轮）。

## 6. 控制热键启动容错（真机冒烟发现后补充）

- 真机冒烟实测本机 `Ctrl+Alt+M` 已被其他程序占用（Win32 1409）。原 `GlobalHotkeyManager::start` 全有或全无注册在任一非急停热键冲突时会连带放弃**急停热键 `Ctrl+Alt+Shift+F12`** 的注册，违背平台层“不弄丢急停热键”目标。
- 最小修订 `win-platform/src/hotkey.rs`：启动先走原严格注册；失败时改用 `register_entries_startup_resilient` —— **急停热键最优先单独注册（急停本身冲突才启动报错）**，其余热键逐项尽力注册，被占用项收集到 `skipped_hotkey_labels()`。`app-service` 在 `manager.skipped_hotkey_labels()` 非空时写入 Warning 日志告知用户哪些非急停热键被占用跳过、急停已生效。用户在“设置”中显式修改热键（`update_settings` 内仅当 `patch.hotkeys != 当前 hotkeys` 才调用 `update_hotkeys`）仍保持严格冲突校验并返回 `HOTKEY_CONFLICT`，不静默改键；热键未变化的普通设置修改跳过 OS 重注册，不会因启动时 `Ctrl+Alt+M` 被跳过而保存失败。热键更新失败回滚时同步把未恢复成功的项写入 `skipped_labels`，保证查询与运行状态一致。

## 7. 非抢焦点提示、托盘与前端测试

- 原生提示小窗 `profile-toast` 使用 `tauri.conf.json` 内嵌的 `public/toast.html` + `toast.js`（外置脚本兼容 CSP `default-src 'self'`），通过 `initialization_script` 注入文本（无 URL 编码与查询参数兼容问题），创建参数 `visible(false), focused(false), focusable(false), skip_taskbar(true), always_on_top(true), decorations(false)`。经核查 `tao 0.38.0`（`window_state.rs`）`focusable(false)` 会设置 `WS_EX_NOACTIVATE`，显示时使用 `SW_SHOWNOACTIVATE`；壳层显式 `set_focusable(false)` 且**绝不调用 `set_focus()`**。1.5 秒自动关闭定时在后台线程完成并比对代次计数防误关新提示。该 WebView 提示窗当前仅用于「首次关闭到托盘」提示与原生浮层不可用时的回退。
- **2026-12-31 增补（后台/全屏游戏下的方案切换提示）**：全屏游戏在前台时 WebView 提示窗层级不足、易被游戏画面遮挡，且隐藏到托盘后主窗口不在前台，用户无法确认 Ctrl+Alt+P 切换到了哪套方案。新增 `win-platform::overlay_toast`（安全封装 + `win32/overlay_toast.rs` unsafe 封装）：
  - 独立消息线程（`macrobridge-overlay-toast`）注册窗口类并创建隐藏的 `WS_POPUP` 分层窗口，样式 `WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`：置顶、不抢焦点、不进任务栏/Alt+Tab、鼠标点击穿透，显示/隐藏用 `ShowWindow(SW_SHOWNOACTIVATE)` 与 `SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE)`，绝不调用 `SetForegroundWindow`/`SetFocus`。
  - 显示期间每 150ms 重新 `SetWindowPos(HWND_TOPMOST, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)` 重申置顶层级，2.5s 到期自动隐藏（`KillTimer` + `SW_HIDE`，窗口保留复用）；连续切换时后写覆盖文本并重置计时。
  - 位置取**前台窗口所在显示器**（`GetForegroundWindow` → `MonitorFromWindow`，多屏/负坐标正确）的工作区右下角，按 `GetDpiForMonitor` 每显示器 DPI 等比缩放；GDI 双行绘制（小号灰色「已切换方案」+ 加粗白色方案名，超宽 `DT_END_ELLIPSIS` 省略），圆角由 `SetWindowRgn(CreateRoundRectRgn)` 裁剪，整窗 alpha 242。
  - 仅当 `is_foreground_window_owned_by_current_process()` 为 false（主窗口不在前台）时由 `TauriShellHooks::on_profile_changed` 触发（引擎线程调用仅写文本槽 + `PostThreadMessageW`，非阻塞）；主窗口前台时仍由界内提示负责。Release 产物已嵌入 `uiAccess="true"` 清单，配合 UIAccess 令牌进一步提升全屏应用之上的显示能力（无边框全屏/全屏优化游戏可靠显示；绕过 DWM 的纯独占全屏模式受 Windows/显卡驱动限制，属系统边界）。
- 托盘菜单包含：显示主窗口、上一套/下一套、各方案勾选列表、总开关勾选、急停、解除按键卡死、退出；方案/总开关/方案名签名变化才重建菜单，tooltip 随状态刷新。所有 `set_menu`/`set_tooltip` 均在非阻塞 `run_on_main_thread` 闭包内执行（闭包外读取配置并签名去重，闭包内不持配置锁）。
- 前端 `pnpm test:ui`：固化到 `apps/desktop/tests/`（`node:test` + Node 24 `module.registerHooks` 支持无扩展名 `.ts` 相对导入，零新增 devDependency），覆盖 `src/api/mock.ts`、`src/utils/*.ts` 纯逻辑与 Pinia `stores/engine.ts`（含 5 事件订阅、10Hz ThrottleMerger 合并与观测记录、日志 seq 去重与自检有界前插过滤）。临时浏览器/CDP 冒烟脚本不纳入 CI；`lint` 当前脚本为 `vue-tsc --noEmit`（等同于 `typecheck`），阶段 2 不临时引入 ESLint。
