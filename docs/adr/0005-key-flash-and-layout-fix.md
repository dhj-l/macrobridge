# ADR 0005：鼠标按键位置高亮单泵双路分发、独立开关隔离与前端布局溢出修复

- 状态：已接受（阶段 2 增补实施记录，2026-12-30）
- 关联：PRD 6.3 / 11.5 / 16.1 / 16.2 / 16.3，`docs/api-contract.md` 4.5、5、7.7，ADR 0004

## 1. 背景与目标

1. 「方案配置」页需要新增“物理鼠标按键实时按压高亮指示器”：按一下物理鼠标按键，图上对应位置立即高亮，并展示当前查看方案的绑定状态、点击图示可直接打开绑定配置，极短点击也要保证最短 220ms 可见高亮。
2. 宏库页左栏「导入 / 粘贴」「新建手动宏」按钮容器使用 `flex-wrap: nowrap` 且两个按钮都带 Naive UI `block`（宽度 100%），导致第二个按钮溢出到右侧详情面板的 `NAlert` / Tab 栏上方；另有两处 `nowrap` 路径输入行与顶栏总开关内部中文插槽存在挤压隐患。

## 2. 契约最小增补（不改原有 42 命令签名）

- 新增幂等命令 `set_key_flash_enabled { enabled: boolean } -> null`。
- 新增事件 `engine://key-flash`，负载直接复用 `SelfTestEvent`（字段命名与 `engine://self-test` 一致），避免类型膨胀。
- `core-types` 仅新增 `SetKeyFlashEnabledArgs`、`ALL_COMMAND_NAMES` 中的 `set_key_flash_enabled`、`EVENT_KEY_FLASH` 常量及 Schema 注册；通过 `pnpm api:generate` 机器生成 `apps/desktop/src/types/api.ts` 与 `docs/schema/api.schema.json`，`pnpm api:check` 保证同步。
- `src-tauri` 注册第 43 个命令 `commands::set_key_flash_enabled`，`TauriEventSink` 将新增的 `AppEvent::KeyFlash` 转译为 `engine://key-flash` 推送。

## 3. 决策一：共用一个自检队列泵做双路分发（绝不新增第二个消费者）

- 现有 `HookSenderSet.self_test_tx` 是单个 crossbeam 有界队列，钩子在 `self_test_enabled == true` 时把非自有注入的离散鼠标 down/up 与键盘 down/up 投递进去（鼠标移动与滚轮本来就不进该通道）。
- **拒绝**为按键高亮另起线程 `recv` 同一个 `self_test_rx`：crossbeam 多消费者会互相偷消息，抢走「设置与自检」页的自检事件；也**拒绝**让按键高亮复用 `self_test_active` 开关，否则关闭高亮会停掉设置页自检并误取消 `sim_sessions` 里的模拟点击。
- 只保留唯一的 `macrobridge-self-test-pump` 线程，传入 `Arc<InputEventSwitches>`：
  - 每收到一个事件先无条件更新修饰键快照（保证后续开启自检时 Ctrl/Alt/Shift/Win 状态准确），自检合批时按事件到达时的快照判定 `would_trigger`；
  - `panel_active` 为真时按原有 50ms / 32 条合批规则推送 `AppEvent::SelfTest`（保持原行为不变）；
  - `key_flash_active` 为真时对通过过滤的物理鼠标事件**立即**推送 `AppEvent::KeyFlash`：不套用自检 50ms 合批等待，避免按下后干等 50～90ms 的迟滞；鼠标按下/松开频率很低，单键直接 emit 对 IPC 无压力。
- 高亮事件过滤规则：仅保留 `!is_self_injected() && !is_injected()` 且 `kind ∈ {MouseDown, MouseUp}`、能解析出 `PhysicalMouseButton` 的事件；滚轮、键盘事件、鼠标移动、自有注入与第三方模拟注入默认一律忽略（只高亮真实物理按键；界面提示中注明该规则，未引入“包含注入按键”开关）。

## 4. 决策二：两个开关完全独立 + 并集锁保证钩子目标状态原子同步

- `AppService` 持有 `InputEventSwitches { panel_active, key_flash_active, sync_lock }`：
  - `set_key_flash_enabled(true/false)` 只更新 `key_flash_active`，并调用 `hook.set_self_test_enabled(panel || flash)`；绝不改 `panel_active`、不碰 `sim_sessions`、不发 `EngineControlCommand`、不动宏总开关、不写配置持久化；仅当状态从 false↔true 变化时写一条 Info 日志避免刷屏。
  - `start_input_self_test` / `stop_input_self_test` 同样通过该辅助函数按并集设置钩子开关；`stop_input_self_test` 原有的取消自检模拟会话逻辑仅在关闭面板自检时执行。
- `InputEventSwitches::apply(mutate, sync)` 在同一把 `sync_lock` 内完成“更新标志 → 计算并集 → 同步钩子”，避免两个命令并发时一个刚算完 `true` 另一个写成 `false` 的竞态（锁顺序固定：先 `InputEventSwitches.sync_lock`，后 `hook_handle`）。
- `spawn_hook_monitor` 在钩子异常退出重装 `HookHandle` 时，于同一临界区内对新句柄调用 `set_self_test_enabled(panel || flash)` 再替换 `hook_handle`，确保钩子重连后若「鼠标按键位置指示」开关仍开着，高亮能自动继续工作（新 `HookHandle` 默认 `self_test_enabled=false`，若不恢复会静默失效）。

## 5. 决策三：前端纯逻辑模块 + 组件局部订阅

- `apps/desktop/src/utils/keyFlash.ts` 为不依赖 Vue/DOM 的纯逻辑模块（可被 `node:test` 直接导入）：
  - `KeyFlashController` 为 5 个槽位分别维护 `pressed` / `highlighted` / `downAt` / 定时器：Down 立即点亮、记录开始时间并清掉该键旧定时器；Up 计算 `max(0, 220 - 已亮时长)`，剩余 > 0 时延迟熄灭，否则立即熄灭（长按松开不拖 220ms）；同一键连点、不同键交叉按下互不覆盖；`dispose()` 清理全部定时器。
  - `applyKeyFlashEvent` 在组件侧再次按默认规则过滤（`isSelfInjected` / `isInjected` 事件不触发高亮），双重保险。
  - `createKeyFlashLifecycle` 管理订阅与后端开关生命周期：`start()` 先订阅再 `set_key_flash_enabled(true)`；`stop()` 先取消订阅再 `set_key_flash_enabled(false)`；重复 start/stop 幂等，start 尚未完成即 stop 的竞态会自动取消迟到订阅，绝不留后台幽灵订阅。
- 组件 `MouseKeyIndicator.vue` 只使用组件局部 `listenEvent(EVENT_NAMES.keyFlash, ...)` 并在停止/卸载时 `unlisten`，**不**在 `engineStore` 中无开关限制地全局累积高亮事件数组。
- 高亮为纯旁路观察：不改变宏是否执行。卡片提供「暂时暂停宏触发以便安全识别」按钮，调用现有 `set_master_enabled({ enabled: false })` 并提示用户识别完需要手动重新开启宏总开关；绝不在后台悄悄恢复总开关。
- 浏览器 Mock 的 `set_key_flash_enabled`：开启时在 `window` 上挂 `mousedown`/`mouseup` 监听（DOM `button` 0/1/2/3/4 → Left/Middle/Right/X1/X2）并推送 `engine://key-flash`，关闭时移除监听并清理定时器；重复调用幂等。

## 6. 布局溢出修复

- `MacrosView.vue` 左栏按钮行：移除 `flex-wrap: nowrap` 与两个 `block` 按钮，改为 `flex: 1; min-width: 0` 等宽并排（`btn-row` 自带 `flex-wrap: wrap`），空间不足时自动换行，不再溢出到右侧详情面板。
- `SettingsView.vue` 配置包导出路径行与 `ImportBundleModal.vue` 配置包路径行：移除 `flex-wrap: nowrap`，`NInput` 改为 `flex: 1 1 220px; min-width: 0`，按钮保持 `flex-shrink: 0`，窄窗口自动换行且按钮永不越界。
- `TopStatusBar.vue` 总开关区域：去掉 `NSwitch` 内部 `#checked`/`#unchecked` 中文插槽，改为清爽滑块 + 外部标签「宏触发总开关」+ 状态文字「已启用（宏可触发）」/「已暂停」，其余按钮、徽章逻辑与点击行为不变。
- 通过无头 Edge + CDP 在 960×680、1200×780、1260×624、1576×780 四个视口做 `getBoundingClientRect()` 几何断言：左栏按钮完整落在左栏面板内、与右侧标题/`NAlert`/`.n-tabs` 交集面积为 0；顶栏可见子元素两两交叠面积为 0 且无横向滚动溢出。
