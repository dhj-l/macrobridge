# ADR 0009：G HUB Lua 沙箱运行时模式（`executionMode = "luaRuntime"`）

- **状态**：已接受（阶段 0，修订 ADR 0001 2.2 的“永不创建 Lua 虚拟机”条款）
- **日期**：2026-12-30
- **关联**：`crates/ghub-lua-runtime`、`crates/source-ghub-lua`、`crates/app-service/src/runtime_manager.rs`、`crates/engine`、`crates/core-types`

## 1. 背景

原 `source-ghub-lua` 静态子集只解析 AST 并静态展开（ADR 0001 2.2 明确“不建 Lua VM”）。真实复杂脚本
（例如 `G102_Standard_113.lua`：顶层表状态机、闭包、动态 `while` 轮询、`pcall`、可变全局、动态参数
`Sleep`/API）无法静态展开，且逐条补静态支持等于手写半个 Lua 解释器。经用户确认，新增独立的
**「G HUB Lua 沙箱运行时模式」**：在严格隔离的 Lua 5.1 沙箱中真正执行脚本，并接入既有触发、输入账本、
限流、急停、方案切换与日志体系。

## 2. 决策

1. **静态路径保持不变**：静态可编译脚本仍优先走原静态 IR 路径（`executionMode = "staticIr"`，默认值），
   既有静态 Lua/XMBC 语义与测试不回归。
2. **运行时候选降级（`source-ghub-lua`）**：当静态编译仅因静态子集限制失败（全局错误仅含
   `LUA_UNSUPPORTED_TABLE` / `LUA_UNSUPPORTED_LOOP_KIND` 且至少含表构造错误、源码包含键鼠动作/延时 API、
   语法合法且存在唯一全局 `OnEvent`）时，返回单个 `candidateKey = "runtime:main"`、
   `executionMode = "luaRuntime"` 的运行时候选：空 `sequence` 占位、无阻塞 Error、Warning `LUA_RUNTIME_MODE`
   说明不转静态 IR / 不支持步骤编辑与 XMBC 导出。语法错误、无 `OnEvent`、超大小/超长行、AST/词法护栏失败、
   以及旧测试覆盖的简单片段仍按原静态规则拒绝。
3. **新 crate `ghub-lua-runtime`**：`#![forbid(unsafe_code)]`，仅依赖 `core-types` + `mlua`（Lua 5.1 语义，
   `lua51 + vendored`，关闭默认特性）。公开 API 为 `RuntimeEngine::load/dispatch_event` 与 `RuntimeHost` trait；
   所有键鼠动作/延时/物理按键查询/日志通过 `RuntimeHost` 回调宿主，不直接调用系统 API。
4. **沙箱安全边界**：
   - 仅加载 `table`/`string`/`math` 标准库与基础函数（`pcall`/`xpcall`/`error`/`assert`/`type`/`tostring`/
     `tonumber`/`select`/`pairs`/`ipairs`/`next`/`unpack`）；加载后显式将 `io/os/package/debug/require/dofile/
     loadfile/load/loadstring/collectgarbage/module/newproxy/getfenv/setfenv/coroutine/print` 置 nil；
   - 内存上限默认 32 MiB（`mlua::Lua::set_memory_limit`）；单次 `OnEvent` 最长执行 10 分钟（每事件重置截止时间）；
   - 每 1000 条 Lua 指令的计数 hook 检查取消标志与截止时间，`while true do end` 可在毫秒级打断；
   - 已知但不在白名单的 G HUB API（`PlayMacro`/`SetBacklightColor`/`OutputLCDMessage`/`MoveMouse*` 等）
     安装显式报错桩：调用即产生明确 Lua 错误、记录致命错误并终止会话；未列出的全局为 nil，调用产生 Lua 错误；
   - `Sleep(ms)` 只接受 `0..=600000` 整数，生产宿主用 condvar 可中断等待（取消立即唤醒，不占 CPU）；
   - 所有跨 FFI 的 Rust 回调避免 `unwrap/expect/panic`；`mlua` 默认 `catch_rust_panics` 保证 Rust panic 不跨边界。
5. **G HUB API 白名单与编号防混淆**：
   - 动作：`PressMouseButton`/`ReleaseMouseButton`/`PressAndReleaseMouseButton`（1 左/2 中/3 右/4 X1/5 X2，
     复用 `core_types::ghub::map_ghub_action_button_with_map` 并支持设置中的 `ghubActionButtonMap` 覆盖）；
   - 键盘：`PressKey`/`ReleaseKey`/`PressAndReleaseKey`（字符串走 `resolve_ghub_key_name`，整数走
     `resolve_ghub_scancode`）；
   - 状态：`IsMouseButtonPressed(1..=5)` 按官方事件编号 1 左/2 右/3 中/4 X1/5 X2（与动作编号 2/3 相反，
     复用 `map_ghub_event_arg_to_trigger_mouse`），读取**物理**按键位掩码（排除本软件/第三方注入事件）；
   - 时间/日志/事件：`Sleep`、`GetRunningTime`、`OutputLogMessage`（支持 printf 风格格式化并进入运行日志，
     每会话限 400 行/500 字符）。（`CancelDefaultEvent` 原为记录请求的占位实现，验收修复后移入不支持 API 名单明确报错，见第 4 节。）
6. **线程与输入链路**：
   - 每个激活方案中的每个运行时宏维护**一个** Lua 实例（同一脚本绑定 X1/X2 共用），实例只在专用 OS 线程
     创建/运行/销毁，`RuntimeEngine` 为 `!Send`；事件经有界队列（64）串行派发，满则丢弃并节流告警；
   - 脚本动作经 `app-service` 运行时通道提交给引擎 `StartRuntimeSession` / `RuntimeSessionActions` /
     `EndRuntimeSession`：引擎为每个会话建立独立任务与输入账本，走现有令牌桶限流、`InputSink`/`SendMeta`/
     `dwExtraInfo` 发送；`PressAndRelease*` 由宿主按 `settings.clickHoldMs` 展开为 down → 可中断保持等待 → up；
   - 急停、总开关关闭、切换方案、停止任务、限流熔断、后端故障、退出、脚本错误时：引擎取消会话任务并
     逆序释放账本全部未松开键鼠；运行时线程停止后续事件，尝试派发 `PROFILE_DEACTIVATED` 让脚本
     `releaseHeldInputs`（急停/错误后仍以宿主账本兜底为准），最终 `MockInputSink::assert_no_stuck_inputs` 通过；
   - 触发与路由：`RuntimeRoute.runtime_macro_id` 标记运行时绑定，`blockOriginal` 吞键由现有
     `SuppressionState` 照常执行（按下/松开成对，切方案/急停 `clear_suppression` 清位）；引擎不为其生成
     静态 IR 任务，仅向宿主发出 `EngineNotification::RuntimeEvent`（`MOUSE_BUTTON_PRESSED`/`RELEASED` arg 按事件映射；
     键盘绑定转发 `KEY_PRESSED`/`KEY_RELEASED`，脚本可自行忽略）。
7. **存储与兼容**：`MacroDefinition.executionMode`、`ParsedMacroCandidate.executionMode` 与
   `MacroSummaryDto`/`MacroDetailDto.executionMode` 均 `#[serde(default)]` 缺省 `staticIr`，配置 schema 保持 v1；
   运行时宏原文存 `sourceText`，`program` 为空 `sequence` 占位并由 `MacroDefinition::validate` 强制校验。
   运行时宏禁止 `apply_macro_ir_draft` / `recompile_macro_from_xmbc` / `test_macro_live`（明确报错），
   `export_macro_xmbc` 返回 `ok=false` + `XMBC_EXPORT_UNSUPPORTED`，`dry_run_macro` 返回 `completed=false` 与说明。
8. **测试与基准约束**：全部自动测试不触碰真实 OS 键鼠；真实脚本在运行时 crate 以可控虚拟时钟宿主断言
   e3aq = 70 动作 / 31 次左键 / 显式延迟 15,885 ms，eq = 67 动作 / 28 次左键 / 14,830 ms；`app-service`
   集成测试用 `RuntimeTestOptions::virtual_time` 加速 15 秒脚本并验证松键停止、急停/总开关/切方案释放账本。

## 3. 后果

- 新增 `mlua 0.11.6`（`lua51 + vendored`）依赖，编译需 MSVC C 工具链（本机已有 VS 2022 Build Tools）。
- 复杂 G HUB 脚本可以原样导入并在沙箱中运行；静态路径与 XMBC 导出不回归。
- 运行时脚本依赖物理按键状态与真实事件流，因此不提供静态步骤编辑/XMBC 导出/DryRun/真实测试倒计时，
  需要用户在目标应用中通过绑定触发键真机验证；沙箱白名单外 API 调用会明确报错并停止，不静默忽略。

## 4. 验收修复（2026-12-31，P0-1 及附带 P2）

1. **顶层代码先装 hook 再执行**：`RuntimeEngine::load` 的执行顺序改为「创建 Lua → 设置内存上限/清理危险全局 →
   安装 G HUB API → 安装 pcall/xpcall 安全包装 → 安装指令计数 hook → 执行顶层 `exec()`」。
   顶层加载与 `OnEvent` 共用同一取消标志、截止时间（`max_event_duration_ms`）与内存上限保护；顶层死循环被取消或
   超时时返回 `RuntimeErrorKind::Cancelled` / `TimeLimit` / `MemoryLimit` 并结束会话、释放账本、线程退出。
   证据：`ghub-lua-runtime/tests/runtime_tests.rs::top_level_infinite_loop_is_cancelled_or_times_out_before_hook_runs`；
   `app-service/tests/runtime_integration_tests.rs::top_level_infinite_loop_script_cancel_ends_session_without_hang`。
2. **不可捕获的终止信号（防 `pcall`/`xpcall` 逃逸）与收紧后的内存判定**：
   - `install_safe_pcall` 在加载用户脚本前把全局 `pcall`/`xpcall` 替换为 Lua 安全包装（捕获原版 `pcall`/`xpcall`、
     `unpack`/`select`/`error`/`type`/`string.find` 到局部 upvalue，脚本无法篡改）；
   - 包装只调用一次原版函数；若失败，调用宿主函数 `__mb_host_abort(error_object, captured)`：
     - 宿主的取消/致命错误/超过截止时间判定不变；
     - 包装 `_rethrow_host_signal` **只重抛显式宿主哨兵前缀**（`RUNTIME_CANCELLED`/`RUNTIME_TIME_LIMIT`/
       `RUNTIME_MEMORY_LIMIT`），立即 `error(reason, 0)` 穿透到 `dispatch_event`；已删除对 `not enough memory`/
       `memory allocation` 等普通文本的重抛，普通脚本错误按标准 Lua 语义返回 `false, err` 或交由 `xpcall` 处理器；
     - `dispatch_event`（及 `RuntimeEngine::load` 顶层路径共用的 `classify_execution_result`）仅当错误消息含
       `RUNTIME_MEMORY_LIMIT` 哨兵或 `mlua::Error::MemoryError(_)` 时映射为 `MemoryLimit`，不再用
       `not enough memory`/`memory allocation` 泛化文本兜底；
   - **内存判定策略（收紧，去除 90% 无条件判定）**：真实分配失败以「错误对象/错误类型」为准，而非内存占用率或文本子串。
     实测（4 MiB 上限）Lua 真实内存炸弹触发分配失败时 `lua.used_memory()` 分别为：表扩容炸弹 2,143,341 字节
     （51.1%）、字符串增长炸弹 3,400,219 字节（81.1%）；且 mlua 分配器在 `new_used > memory_limit` 时直接拒绝分配，
     `used_memory()` 永远不会达到 `memory_limit`。所以旧实现「≥90% 即无条件视为内存超限」既会漏掉真实炸弹（实际只有
     51%~81%），又会误杀高占用时的普通 `pcall` 错误；任何占用率阈值都无法同时满足两者，故完全弃用占用率阈值。
     收紧后的判据：
     - Lua 内被 `pcall`/`xpcall` 吞掉状态码的 `LUA_ERRMEM`：Lua 5.1 `luaD_seterrorobj(L, LUA_ERRMEM, ...)` 写入内核
       固定错误对象字面量 `"not enough memory"`（**无 `chunk:line:` 位置前缀**）。`__mb_host_abort` 仅对
       `error_object` 或 `xpcall` 捕获的 `captured` 原始错误对象做**精确相等**匹配（不是子串匹配）时返回
       `RUNTIME_MEMORY_LIMIT` 哨兵；脚本普通 `error("not enough memory")`（默认 level=1）会产生
       `ghub_lua_runtime:N: not enough memory` 位置前缀，属于普通 Lua 错误，`pcall` 正常返回 `false` 且会话继续执行；
     - 直接穿透到 Rust 边界的分配失败由 `mlua::Error::MemoryError(_)` 识别（顶层加载与 `dispatch_event` 一致映射
       `MemoryLimit`；`load` 仅把 `LuaError` 包装成 `LoadError`，`MemoryLimit` 原样返回）；
     - `xpcall` 包装额外记录处理器收到的原始错误 `captured` 并同时交给 `__mb_host_abort` 与 `_rethrow_host_signal`，
       即使处理器返回 `"caught"` 也无法吞掉真实内存分配失败；
     - 残余取舍：脚本若刻意用 `error("not enough memory", 0)` 伪造与内核完全一致的无前缀错误对象，会被按
       `MemoryLimit` 终止自身会话（fail-closed，不影响其他会话/无法逃逸沙箱）；正常默认 `error("not enough memory")`
       （带位置前缀）不误判；
   - 普通 `pcall`/`xpcall`（字符串/表错误对象、多返回值、含 nil 返回值、处理器结果）语义保持完全一致；
   - `coroutine` 仍在沙箱禁用名单（`FORBIDDEN_GLOBALS`）内，无法借此绕过 hook；
   - 证据：`pcall_and_xpcall_cannot_swallow_cancel_time_limit_or_memory_limit`（pcall/xpcall 死循环取消 ≤500ms 退出、
     超时报告 TimeLimit）、`normal_pcall_and_xpcall_semantics_are_preserved`、
     `memory_bomb_wrapped_in_pcall_or_xpcall_terminates_with_memory_limit`（表炸弹/字符串炸弹均报告 MemoryLimit）、
     `memory_bomb_triggers_memory_limit_error`（直接 `MemoryError` 映射为 MemoryLimit）、
     `top_level_real_memory_bomb_maps_to_memory_limit_like_dispatch`（顶层直连/被 pcall 包裹的真实内存炸弹与 dispatch
     路径一致映射 `MemoryLimit`）、`top_level_pcall_and_xpcall_memory_like_errors_are_not_memory_limit`、
     `on_event_pcall_and_xpcall_memory_like_errors_keep_running`（`error("not enough memory")` 等普通文本不被误判，
     脚本继续产生动作）、`high_memory_usage_ordinary_pcall_error_is_not_misclassified`（约 84% 内存占用下普通
     `pcall`/`xpcall` 错误不被误杀）、`unsupported_api_cannot_be_swallowed_by_pcall_and_lists_are_single_source`。
3. **`Sleep` 丢唤醒修复与 `hard_cancel`**：
   - `AppRuntimeHost::sleep_ms` 改为经典 condvar 等待循环：持 `wake.mutex` 后检查 `is_stopped()` 再 `wait_timeout`，
     `abort/hard_cancel` 后的 `notify_all` 不可能落入「检查后、等待前」窗口丢失；
   - 引擎每次加载/派发前通过 `RuntimeHost::update_deadline` 同步截止时间，`Sleep` 不晚于截止时间返回
     （`PROFILE_DEACTIVATED` 使用独立 `DEACTIVATE_MAX_DURATION_MS = 500ms`）；
   - `hard_cancel` 由急停路径真正置位（`RuntimeManager::hard_stop_all`，同时覆盖已移出活动表但仍在执行
     `PROFILE_DEACTIVATED` 的 `deactivating` 会话），跳过停用回调并立即打断 `Sleep`/死循环；普通停止仍允许
     `PROFILE_DEACTIVATED` 执行但受 500ms 时限约束，`deactivate_all` 等待超时后也会置位 `hard_cancel` 回收线程；
   - 证据：`app-service/src/runtime_manager.rs` 单元测试 `real_sleep_is_interrupted_immediately_by_abort_without_lost_wakeup`、
     `hard_cancel_interrupts_sleep_during_deactivate_and_deadline_caps_sleep`；
     `runtime_integration_tests.rs::real_sleep_is_interrupted_by_master_disable_and_emergency_stop`、
     `emergency_stop_during_profile_deactivated_reclaims_thread_quickly`（真实时间，不依赖虚拟时钟）。
4. **总开关重新开启/急停恢复后重建运行时会话**：`AppService::set_master_enabled(true)`、热键 `ToggleMaster` 开启分支、
   以及引擎宿主线程「可接受运行时状态 false→true」转换（位于 `stop_missing_from_engine` 之后）均调用
   `RuntimeManager::sync_active_profile()`；`RuntimeManager` 内部 `sync_lock` 串行化同步，总开关关闭时不启动会话。
   证据：`runtime_integration_tests.rs::master_reenable_after_disable_and_emergency_stop_restores_runtime_macro`。
5. **附带 P2**：
   - 并发已满时引擎 `spawn_runtime_session` 记录 Warning `LUA_RUNTIME_CONCURRENCY_FULL` 并发出
     `EngineNotification::RuntimeSessionRejected`，宿主 `reject_session` 立即停止脚本线程；被拒绝/已结束会话的迟到动作
     记录节流 Warning `LUA_RUNTIME_SESSION_MISSING` 而非静默丢弃；
   - 混用绑定（`PressReleasePair` 一侧运行时、另一侧静态）仅置空运行时侧 program，静态侧 program 保留并在
     引擎 `spawn_static_pair_side_if_any` 中建立/执行成对任务；
   - `CancelDefaultEvent` 在真实 G HUB 中需在按键到达系统前决定吞键，运行时脚本异步执行无法回改已放行按键，因此
     移出运行时白名单并按不支持 API 明确报错（静态 Lua 编译器仍按 `blockOriginal` 建议支持）；
   - 不支持 API 名单收敛为 `core_types::GHUB_RUNTIME_UNSUPPORTED_APIS` 单一事实源（含 `EnablePrimaryMouseButtonEvents`、
     `CancelDefaultEvent`），运行时 stub 与导入提示共用；
   - 热键切方案改由单一串行工作线程 `macrobridge-hotkey-nav` 调用 `switch_profile_with_source(..., Hotkey)`，
     与自动切换评估共用 `op_lock → eval_lock` 临界区并在释放前写入手动锁定，消除热键切换被自动评估覆盖的竞态；
     自动切换关闭时不再周期探测前台窗口。
   - 证据：`engine/tests/runtime_session_tests.rs::concurrency_full_rejects_runtime_session_with_warning_and_late_actions_are_not_silent`、
     `mixed_pair_binding_runtime_press_keeps_static_release_program`、`mixed_pair_binding_static_press_is_kept_when_release_is_runtime`；
     `auto_switch_tests.rs::hotkey_switch_holds_eval_lock_and_is_not_overridden_by_auto_evaluation`、
     `disabled_auto_switch_skips_foreground_os_probes`。
6. **复核修复 P2.2（`PROFILE_DEACTIVATED` 超时告警）**：`runtime_manager.rs` 中停用派发失败统一由
   `log_deactivate_failure` 分类：`TimeLimit`（超过 `DEACTIVATE_MAX_DURATION_MS = 500ms`）记录 Warning
   `LUA_RUNTIME_DEACTIVATE_TIMEOUT`（含宏名与交由引擎账本兜底释放已按下输入的说明）；急停硬取消 `Cancelled`
   保持静默不产生误导性告警；其他错误沿用 Warning `LUA_RUNTIME_DEACTIVATE_ERROR`。证据：
   `runtime_manager.rs::tests::profile_deactivated_timeout_logs_warning_but_cancel_is_silent`、
   `runtime_integration_tests.rs::emergency_stop_during_profile_deactivated_reclaims_thread_quickly`。
7. **复核修复 P2.6（会话线程 panic 清理）**：`run_session_thread` 改为 `run_session_thread_guarded` 包裹
   `run_session_thread_inner`，统一由 `SessionThreadFinalizer` 收尾：正常/加载失败路径显式 `finish(outcome, log_stopped)`，
   `catch_unwind` 捕获 panic 后 `panic_cleanup` 记录 Error `LUA_RUNTIME_PANIC`（含宏名与 panic 负载）并以
   `RunOutcome::InputSendFailed` 通知引擎；无论正常返回、提前 return 还是 panic 均保证 `finished=true`、`wake.notify_all()`、
   `EndRuntimeSession`、`remove_session_entry` 清理 `sessions`/`deactivating`。`EndRuntimeSession` 由 `end_sent` 幂等标记保证
   至多发送一次；`Drop` 作为收尾流程自身异常展开时的最终兜底，全程不 `unwrap/expect/panic`。证据：
   `runtime_manager.rs::tests::session_thread_panic_is_caught_and_cleans_up_with_panic_log`、
   `session_finalizer_drop_without_finish_cleans_up_and_notifies_engine_once`、
   `session_finalizer_finish_sends_end_once_and_drop_is_idempotent`。
