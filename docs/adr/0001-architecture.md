# ADR 0001：MacroBridge 核心架构、线程模型与安全边界（阶段 0 冻结）

- 状态：已接受（阶段 0 冻结）
- 依据：《跨品牌鼠标宏兼容软件 MVP PRD》第 0、3、4、6、7、10–13、17、21 节

## 1. 背景与目标

MacroBridge 是 Windows x64 本地桌面应用，把 XMBC SimKeys 文本与罗技 G HUB Lua 文本中的**安全静态子集**编译成统一受限 IR，由软件内部状态机解释执行。首要目标是在严格白名单与可证明的安全边界内实现跨品牌宏动作复用，绝不运行外部代码、绝不触碰反作弊红线。

## 2. 决策

### 2.1 IR 优先与一次编译多处执行

- 外部文本只在导入/编译时解析一次，经过统一静态校验器 `ProgramValidator` 后变成不可变强类型 IR（`IrProgram` / `IrNode`）并封装为 `Arc<CompiledProgram>`。
- 触发执行时只解释 `Arc<CompiledProgram>`：引擎内部不做字符串解析、不反序列化 JSON、不写日志文件、不直接调用 UI IPC（通过低频 `EngineNotification` 交给 `app-service`）。
- 方案路由快照 `RuntimeRoutingTable` 通过 `ArcSwap` 原子替换；已开始执行的任务持有启动时的 `Arc` 快照继续跑完或按策略取消，新触发任务使用新快照（PRD 7.1 / 12.3）。

### 2.2 Lua 不直接执行（永不创建 Lua 虚拟机）

- 严禁 `mlua` / `lua-src` / `rlua` 或任何 Lua VM 执行源文本。仅使用纯 Rust 解析器 `full_moon = 3.2.0` 构建 AST。
- `full_moon::parse()` 默认启用 Lua 5.2~5.4 与 Luau 语法（已在阶段 0 阅读源码确认 `LuaVersion::default()` 为全特性并集）。因此：
  1. 依赖声明关闭全部 `lua52`/`lua53`/`lua54`/`luau` feature（`default-features = false`）；
  2. 运行时调用 `full_moon::parse_fallible(source, full_moon::LuaVersion::lua51()).into_result()`；
  3. 封装在 `source_ghub_lua::parse_lua51_ast` 并提供单元测试断言 `//`、`<<`、`&`、`goto` 等非 5.1 语法被拒绝。
- AST 由静态部分求值器在严格预算下展开为 IR：允许静态常量算术、`if`/`elseif`/`else` 对 `event` 与 `arg` 的比较、`and`/`or`/`not`、局部不可变绑定、无副作用内联函数（限深限次数）、纯静态可界 `for`（每次 ≤200，累计 ≤20,000）、线性正计数正步长 `repeat_times` 保留。
- 动态 `while` / `repeat ... until IsMouseButtonPressed` 一律明确报错（`LUA_DYNAMIC_LOOP_UNSUPPORTED`），仅提供需用户**显式点击 SuggestedFix** 的降级（提取循环体为 `holdRepeat`），并在 `origin.downgradeNotes` 写入固定文案 `"原始脚本循环条件被移除，改由软件触发模式接管循环"`，绝不自动降级。
- 两套鼠标编号彻底隔离：
  - 事件 `arg` → `map_ghub_event_arg_to_trigger_mouse` → `PhysicalMouseButton`（`1左/2右/3中/4X1/5X2`）；
  - 动作参数 → `map_ghub_action_button` → `MacroMouseButton`（`1左/2中/3右/4X1/5X2`）。
  - 两个函数返回不同 Rust 类型（不能隐式混用），并提供 `arg==2` 配 `PressMouseButton(2)` 防混淆测试。

### 2.3 XMBC 白名单与安全禁用

> 本节已按 ADR 0003（官方 2.20.5 静态字符串核验结果）修订。

- `{RUN:...}` 永远禁用并返回 `XMBC_RUN_DISABLED`（防止网页复制的恶意宏自动执行外部程序）；`{CB:...}` 剪贴板、Shell、音量/多媒体、分轴移动 `{MXADD:n}`/`{MYSET:n}` 等 MVP 不支持但官方存在的标签明确返回 `XMBC_UNSUPPORTED_TAG`；未知标签与未采纳别名（`{FOO}`、`{ENTER}`、`{ESC}`、`{LCTRL}`、无冒号 `{WAITMS100}`）返回 `XMBC_UNKNOWN_TAG`。
- `{PRESS}`/`{RELEASE}` 官方 2.20.5 字符串已确认存在，但因作用域动态语义未做官方真机行为测试，MVP 继续保守拒绝返回 `XMBC_UNVERIFIED_TAG`。
- 官方已核验支持补齐：`{SC:n}`/`{SCE:n}`（`1..=255` → `KeyRef::ScanCode`）、`{NUM/}`（→ `NUMDIV`）、`{MADD:x,y}`（→ `mouse_move_relative`）。
- **`{CLEAR}` 只清空解析器 `pending_modifiers`，不生成 `release_modifiers` 节点**（官方原文为清除修饰标签 `{CTRL}` 等）。
- 所有白名单外标签一律报错，绝不作为普通文本静默敲出。
- 导出到 XMBC 时，无法无损表达的 IR（未配对/跨多步裸键盘 `key_down`/`key_up`、超展开上限 `repeat_times` 等）返回 `ok=false` 并逐条列出节点路径与原因，绝不截断循环导出；**相对位移 `mouse_move_relative` 可导出为 `{MADD:dx,dy}`**（删除旧版“相对位移不可导出”错误约定）；紧邻 `key_down(修饰键M)`+`key_tap(K,h)`+`key_up(M)` 三元组经精确 peephole 导出为 `{M标签}{HOLDMS:h}键标签`（ADR 0003 第 3 节）。

### 2.4 防自触发（`dwExtraInfo` + `LLKHF_INJECTED`）

- 所有自有 `SendInput` 注入事件的 `dwExtraInfo` 设置为冻结魔数 `SELF_INJECT_EXTRA_INFO_MAGIC`（`0x4D42_5249_4447_4531`）。
- 钩子回调首先检查 `dwExtraInfo == EXTRA_INFO_MAGIC`：命中即标记 `isSelfInjected` 并立即放行（`CallNextHookEx`）绝不触发新宏、不进入拦截逻辑。
- 其他 `LLKHF_INJECTED`（非本软件注入）事件默认允许触发（跨品牌场景常见另一宏工具/鼠标自带驱动先注入事件），可在设置中开启“忽略第三方注入事件触发普通宏”；**控制热键（急停、总开关、方案切换）永不拒绝触发**。

### 2.5 线程模型与 `engine` 纯状态机边界

为满足 PRD 6.2 “`engine` 只依赖 `core-types`、禁止直接 `SendInput` 与 `thread::sleep`” 与 PRD 6.3 “专用 OS 引擎调度线程” 的双重约束，采用六边形分层：

1. **UI/WebView 线程**：Tauri 命令仅做参数校验与 DTO 转换，耗时任务转后台工作线程；前端通过 IPC invoke / event 交互。
2. **专用钩子线程（唯一）**：同时安装 `WH_MOUSE_LL` 与 `WH_KEYBOARD_LL` 并跑 Windows 消息泵（保证同一线程串行回调）。回调内**只读 `ArcSwap` 快照、无锁查表、自有注入过滤、维护线程本地按下/拦截状态（含 `suppressedPhysicalMouse` 位掩码，被吞按下的 Release 同样吞掉）、写固定大小 POD `HookEvent` 到无锁队列**，绝不执行宏、绝不调 `SendInput`、绝不加互斥锁。
   - **Release 保护**：使用独立的 Release 有界队列 + 普通事件有界队列双通道（`win_platform::channels::create_hook_event_queues`，阶段 0 已测试普通队列满时 Release 队列仍可投递），彻底消除洪峰丢 Release 导致“按住无限循环”的风险。
   - 全局方案切换/总开关/急停热键优先使用 `RegisterHotKey`（OS 消息驱动，独占冲突明确报错），消息泵收到 `WM_HOTKEY` 后投递到**高优先级控制通道**。
3. **专用引擎线程（唯一，由 `app-service` 宿主）**：`engine` crate 只暴露纯状态机 `EngineCore`（实现 `core_types::MacroEngine`），自身不创建 OS 线程、不持有 channel、不读系统墙上时钟（只读注入的 `Clock`）、不碰 `SendInput`（只调注入的 `InputSink`）。`app-service` 在引擎线程上按固定优先级驱动：
   - 先排空高优先级控制命令队列（急停、方案切换、总开关）；
   - 再排空 Release 队列与普通事件队列（普通队列按小批次限流排空）；
   - 调用 `tick()` 执行到期任务（单任务单次唤醒最多 **512 条基础 IR 指令或 2ms**，先到为准，然后重新插入最小堆让出 CPU）；
   - 计算最近到期时间 `next_deadline_micros()`，交给 `win-platform` 的高精度可等待定时器（`CreateWaitableTimerExW` 高精度定时器 + 唤醒 Event）挂起。**无任务时挂起无限等待直到外部消息唤醒，零忙轮询**。
4. **持久化/解析工作线程**：文件导入编码检测、候选解析、原子写盘、`ReplaceFile`/`MoveFileEx` 替换等在后台工作线程执行，结果通过事件聚合节流（10Hz 任务快照、200ms/50 条日志批次、单次状态快照事件）推送给 UI。

### 2.6 播放模式、账本与释放屏障

- 每个任务/会话维护独立“输入账本”（实际经本软件发出的 `key_down` 未配 `key_up` 集合、`mouse_down` 未配 `mouse_up` 集合），同键重复 `key_down` 在账本内去重（集合语义），保证释放时不产生多余松开或漏松。
- 取消/停机时：停止后续调度 → 取消所有未到期 Delay/子状态 → **逆序**批量发送释放动作 → 清空账本。
- 全局 `Release Barrier`（`HashSet<PhysicalTriggerKey>`）：切方案、恢复总开关（含急停后手动恢复）时，把切换瞬间仍处于物理按下状态的鼠标键/键盘触发主键放入屏障；引擎忽略这些键的触发直到收到它们真正的物理 Release，防止切换瞬间“余键触发”。
- `holdRepeat` 轮间不释放会话账本（避免每轮释放修饰键导致循环内后续按键失效），仅在触发键松开、方案切换、总开关关闭、急停、模式结束时统一释放。
- `pressReleasePair` 把按下宏账本移交给该物理触发会话，松开时先取消按下宏剩余动作（并保留其必要清理），执行松开宏，最后**无条件逆序释放账本剩余项**。

### 2.7 Fail-Closed 与急停

- 总开关热键默认 **`Ctrl+Alt+M`**（PRD 12.5 阶段 0 选定，避开 `ScrollLock` 键盘指示灯状态副作用；用户可改绑）。
- 急停热键默认 **`Ctrl+Alt+Shift+F12`**（不可被清空或设为无修饰裸字母/数字，与宏绑定热键冲突时拒绝）。
- 急停立即取消所有世代任务并释放所有账本，`masterEnabled=false` 持久化，`runState=EmergencyStopped`（Fail-Closed），必须用户显式恢复总开关。
- 输入洪峰令牌桶（默认 2000 事件/秒）超限进入熔断 `RateLimited` 并关闭宏执行；`SendInput` 部分失败达阈值（3 秒内 ≥10 次）进入保护状态关闭总开关并显著告警。
- `restoreMasterStateOnLaunch` 默认 `false`：持久化 `masterEnabled` 记录用户偏好（PRD 12.1 新配置默认 `true`），但引擎每次启动运行时 `master_enabled = 持久化 masterEnabled && settings.restore_master_state_on_launch`（默认启动总开关关闭，需用户手动开启一次）。

### 2.8 持久化原子写与 Schema 版本保护

- 配置位于 `%APPDATA%\MacroBridge\config.json`，`schemaVersion = 1`。
- 写盘采用“写同目录 `.tmp` → `File::sync_all()`（`FlushFileBuffers`）→ 备份有效旧文件到 `.bak` → `std::fs::rename`（Windows 底层 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` 同卷原子替换）”，写失败保留原文件。
- 高版本 `schemaVersion` 在任何写入前预检拒绝（`CONFIG_VERSION_TOO_NEW`），绝不降级覆盖。
- 损坏文件先复制为 `config.corrupt.<时间戳>.json` 保留证据，再尝试从 `.bak` 恢复；两者皆失败启动默认配置并弹窗告警。

### 2.9 前端组件库与工具链版本锁定

- 组件库按 PRD 6.1 在 Element Plus / Naive UI 中二选一锁定：**选用 `naive-ui@2.45.3`**。理由：纯 TypeScript 实现、树摇友好、无全局 CSS Reset 污染、暗色/紧凑桌面密度主题定制方便、类型推导与 `vue-tsc` 配合好。全项目禁止再引入第二套组件库。
- 其余前端锁定：`vue 3.5.48`、`pinia 3.0.4`、`vue-router 4.6.5`、`vite 7.3.8`、`typescript 5.9.3`（传统 tsc 与 `vue-tsc 3.4.5` 完全兼容）、`vue-tsc 3.4.5`、`@tauri-apps/api 2.13.0`、`@tauri-apps/cli 2.13.1`、`@tauri-apps/plugin-dialog 2.9.0`。提交单一根 `pnpm-lock.yaml`（pnpm workspace）与 `Cargo.lock`。
- Rust 锁定 `1.101.0`（`rust-toolchain.toml`），`rust-version = "1.101"` 消除 clippy `incompatible_msrv` 警告。

### 2.10 Unsafe 分层与编码纪律

- `core-types`、`source-xmbc`、`source-ghub-lua`、`engine`、`profile-store`、`app-service` 根级 `#![forbid(unsafe_code)]`。
- `win-platform` 根级 `#![deny(unsafe_code)]` + `#![deny(unsafe_op_in_unsafe_fn)]`；仅允许在窄 Win32 封装子模块内显式 `#![allow(unsafe_code)]` 并在每个 `unsafe` 块上写中文 `// SAFETY:` 注释（内存指针、生命周期、句柄有效性论证）。
- `engine` 与 `core-types` 在非测试代码启用 `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]`，保证热路径与契约代码无 unwrap/panic；测试代码允许 unwrap 断言。
- `Diagnostic` 为富诊断结构（含 `span`、`suggestedFix` 等约 208B），错误仅产生在解析/校验冷路径，因此在 `clippy.toml` 设置 `large-error-threshold = 256` 避免无意义的装箱间接层。

### 2.11 本机构建环境约定（Windows PowerShell，禁用 `cmd /c`）

- 本机 Rust 安装在 `C:\Users\dhj\.cargo\bin`（未自动加入全局 PATH），VS 2022 Build Tools 安装在 `D:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools`（用户自定义 D 盘），Windows SDK 在默认 `C:\Program Files (x86)\Windows Kits\10`。
- 仓库提供 `scripts/cargo-msvc.ps1`：通过 `vswhere` 定位安装实例，导入 `Microsoft.VisualStudio.DevShell.dll` 并调用 `Enter-VsDevShell` 加载 MSVC 环境，透传 `$args` 调用 `cargo`。所有 cargo 命令统一通过它执行（注意脚本不写 `[Parameter]` 以避免 PowerShell 把 `-p` 当成 `-PipelineVariable` 缩写）。
- 项目级 `.cargo/config.toml` 配置 `rsproxy.cn` sparse crates 镜像加速国内下载（不修改用户全局 `~/.cargo/config.toml`）；`Cargo.lock` 内 lock 源记录仍映射回 crates-io 校验。

## 3. 后果与代价

- **正面**：引擎核心纯内存确定性可测（`MockClock` + `MockInputSink` 无真实睡眠地验证 60+ 场景）；钩子热路径极短；多 Agent 并行边界完全由 crate 目录与 `core-types` 契约隔离；安全底线由类型系统和禁用码保证。
- **代价/约束**：跨 crate 边界类型（`RuntimeRoutingTable`、`EngineControlCommand` 等）须放在 `core-types`，修改需总指挥批准；`app-service` 多一层宿主泵循环代码（约 200–300 行）换取 `engine` 零平台依赖与极高可测性。
