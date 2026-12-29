# MacroBridge 冻结契约与接口规范（阶段 0）

- **状态**：已冻结（仅总指挥 Agent 有权按冻结规则批准变更）
- **事实源优先级**：Rust 类型 `crates/core-types` → 机器生成的 JSON Schema `docs/schema/api.schema.json` 与 `apps/desktop/src/types/api.ts` → 本文档说明。若文字与机器生成类型有出入，以 `core-types` 序列化实测为准并修正文档。
- **工程代号**：`MacroBridge`（Cargo package 名保持 kebab-case，Rust crate 名为下划线）

---

## 1. 冻结范围与非冻结文件

### 1.1 冻结（任何 Agent 禁止私自修改，须先向总指挥 Agent 提交书面理由获批）

- `crates/core-types/` **全部文件**（类型、Trait、常量、`keys` 键表、错误码、`ipc` 参数结构、`fixtures` 结构）。修改后必须运行 `pnpm api:generate` 同步 `api.ts` 与 Schema，并通过 `cargo test --workspace` 与 `pnpm api:check`。
- 前端类型文件 `apps/desktop/src/types/api.ts`（**由脚本自动生成，严禁手改**）与 JSON Schema `docs/schema/api.schema.json`。
- Tauri Command 名称、参数键名、返回类型、事件名与事件负载（见第 4、5 节）。
- `fixtures/` 的 **JSON Schema 结构**（Rust 结构在 `core-types::fixtures`，带 `deny_unknown_fields`）。各 Agent 在自己负责的 `fixtures/` 子目录**新增/扩充用例**属于允许操作；修改已有用例的预期必须在变更说明中写明理由（PRD 20.1）。
- 根 `Cargo.toml` 的 `[workspace.dependencies]` 版本表与 `rust-toolchain.toml`（锁 `1.101.0`）。各 crate 可以在**自己所有权范围内**的 `Cargo.toml` 里用 `xxx.workspace = true` 引入需要的依赖（不得手写分散版本号）；引入前确认不与下表冲突。

### 1.2 并行开发文件所有权（PRD 21.2 + 阶段 0 补充明确）

| Agent | 独占目录（其他 Agent 禁止改动） | 阶段 0 已预置内容 |
|---|---|---|
| A（XMBC） | `crates/source-xmbc`、`fixtures/xmbc` | `ADAPTER_ID`/`ADAPTER_VERSION` 常量、`check_input_size`、6 条种子 Fixture 与 `official-tags.md` 模板 |
| B（Lua） | `crates/source-ghub-lua`、`fixtures/ghub-lua` | 锁定 `full_moon` 3.2.0（无 `lua52+` feature）、已验证的 `parse_lua51_ast`、`span_from_positions`、4 条种子 Fixture |
| C（引擎） | `crates/engine`、`fixtures/engine` | `pub mod test_support`（`MockClock`、`MockInputSink` 完整可用，**保留这些公开导出**）、2 条种子场景 |
| D（Win 平台） | `crates/win-platform` | `coord`（PRD 9.8 公式）、`routing`（`RoutingSnapshotHolder`）、`channels`（普通/Release 双队列与容量常量）、`win32_info`（`INPUT` 40B 校验） |
| E（存储） | `crates/profile-store`、`fixtures/config`（**阶段 0 补充归属**） | 文件名常量、`ensure_supported_schema_version`、`new_entity_id`、原子改名说明 |
| F（前端） | `apps/desktop/src/`（**但 `src/types/api.ts` 除外，它属于冻结契约**） | `src/types/api.ts`、`src/api/`（`invoke`/`listen`、Tauri 传输、全命令穷举 Mock） |
| 集成 Agent（阶段 2） | `crates/app-service`、`apps/desktop/src-tauri` | 最小骨架、`backend_contract_info` |

`scripts/`、`.github/`、`docs/` 由总指挥与集成 Agent 维护，子 Agent 不得自行改动脚本或 CI。

---

## 2. 前端 IPC 调用约定（PRD 16.1）

### 2.1 序列化与命名

- Rust 结构一律 `#[serde(rename_all = "camelCase")]`；带标签联合 `#[serde(tag = "type", rename_all = "snake_case")]`（`IrNode`、`TriggerSpec`、`InputAction`）或 PRD 指定的字面量标签。
- **Command 参数对象键名为 camelCase**：Tauri 2 `#[tauri::command]` 默认把 Rust 函数 snake_case 形参转成 camelCase JS 键。因此 Rust 函数应写 `async fn parse_source(input: SourceInputDto, adapter_id: Option<String>, options: ParseOptionsDto)`，前端对应传 `{ input, adapterId, options }`（`adapter_id` → `adapterId`、`draft_ir` → `draftIr`、`preview_token` → `previewToken` 等，与 `CommandContractMap` 完全一致）。
- **`-> ()` 的命令返回 JSON `null`**：在 `api.ts` 中对应 `result: null`，前端用 `await invokeCommand("delete_macro", ...)` 后不消费返回值即可。
- **错误统一为 `ApiError`**：`{ code: string, message: string, details?: unknown }`。Tauri `Result<T, ApiError>` 失败时 JS Promise reject 的就是该对象。
  - 前端推荐统一用 `import { invokeCommand, listenEvent, toApiError, EVENT_NAMES } from "../api"`（或 `src/api/index.ts`）处理：
    - `invokeCommand` / `listenEvent` 泛型绑定 `CommandName` 与 `CommandContractMap`，传错参数键名或漏传必填参数会在 `pnpm typecheck` 直接报错。
    - 捕获异常时用 `const err = toApiError(e)`，统一 Toast 或内联展示 `err.message`，`MACRO_IN_USE` / `HOTKEY_CONFLICT` 等可从 `err.code` 分支处理，结构化详情在 `err.details`（例如 `err.details.diagnostics` 数组）。
- **返回 `Result` 的 command 必须声明为 `async fn` 并在 Rust 内部转入工作线程（`tauri::async_runtime::spawn_blocking` 或自建有界工作线程池）执行解析/编译/文件 IO**，禁止在 Tauri 主线程或 WebView 回调里做长耗时解析。

### 2.2 取消约定（PRD 16.1）

- `parse_source` 支持在 `options.requestId` 传入调用方生成的 UUID；前端取消时调用 `cancel_request`（`{ requestId }`）。
- 后端维护进行中的取消标记集合；工作线程在阶段边界（解析前、每个候选分支前、IR 编译前）检查标记，命中即终止并返回 `ApiError { code: "REQUEST_CANCELLED", ... }`；任务结束（无论成功失败）清理标记，防止泄漏。
- 前端 Mock 已支持 `cancel_request` 后下次带同 `requestId` 调用返回 `REQUEST_CANCELLED`。

### 2.3 `update_settings` 完整对象语义（重要）

`AppSettings` **故意不设字段级 `#[serde(default)]`**，因此 `update_settings` 的 `patch` 必须包含全部字段：
1. 前端先 `get_settings()` 获取完整 `AppSettings`；
2. 在本地合并用户修改的字段并做基本表单校验；
3. 把完整对象作为 `{ patch: merged }` 提交。
后端执行 `AppSettings::validate()` 与与键盘宏绑定的热键冲突检查后原子替换，成功返回最新完整 `AppSettings`，失败返回 `HOTKEY_CONFLICT` / `CONFIG_SCHEMA_INVALID` / `EMERGENCY_HOTKEY_REQUIRED` 且不修改原设置。

---

## 3. 前端 Mock 与真实后端切换（PRD 21.1 第 3 项 / 21.3 第 5 项）

`apps/desktop/src/api/ipc.ts` 已内置双传输：

- 运行环境有 `window.__TAURI_INTERNALS__`（即在 Tauri 桌面窗口里）→ 自动走 `@tauri-apps/api` 的 `invoke`/`listen` 真实后端；
- 在普通 Chrome/Edge 浏览器中运行 `pnpm dev`（Agent F 自测）→ 自动走 `src/api/mock.ts` 的内存 Mock；
- 也可调用 `setIpcTransport(...)` 显式指定。

**Mock 边界声明**：`mock.ts` 中所有简化解析预览均带 `MOCK_PREVIEW_NOTE` 或明确注释，仅用于 UI 联调演示，**绝不代表真实适配器语义**；`mock.ts` 不冻结，Agent F 可以在 `src/api/mock.ts` 中添加交互测试所需的数据，但不得改变导出接口形状或放宽 `api.ts` 类型。

---

## 4. Tauri Command 清单（42 个，冻结）

以下参数键名与 `src/types/api.ts` 的 `CommandContractMap` 一一对应（`api.ts` 为准）。

### 4.1 适配器与解析

| Command | `args` 类型/键名 | 返回（TS `result`） | 规则与错误码 |
|---|---|---|---|
| `list_adapters` | `{}` | `AdapterInfo[]` | 返回 `xmbc.simkeys`（`.txt`）与 `ghub.lua.static`（`.lua`, `.txt`） |
| `detect_source` | `{ input: SourceInput }` | `DetectionDto[]` | 纯特征检测，开销极低；`recommended` 由后端按 PRD 14.2（最高分 ≥60 且领先 ≥25）通过 `core_types::choose_auto_adapter_id` 计算，最多 1 个为 `true` |
| `parse_source` | `{ input: SourceInput; adapterId?: string; options: ParseOptions }` | `ParseOutcome`（别名 `ParseOutcomeDto`） | 纯预览不持久化不运行。`adapterId` 显式给出时校验为内置适配器 id（否则报 `ADAPTER_UNKNOWN`）并调用该适配器 `parse`；`adapterId` 缺省/`null` 时用 `choose_auto_adapter_id` 自动预选：有胜者则调用该适配器 `parse`，无胜者则**不盲目执行解析**，返回 `candidates: []`、`adapterId` 填置信度最高候选适配器的 id（若无任何候选则空字符串，供 UI 预填下拉框参考）、`diagnostics` 含一条 `Severity::Info`（code `ADAPTER_SELECTION_REQUIRED`）提示用户手动选择适配器后重试 |

### 4.2 宏库

| Command | `args` 键名与类型 | 返回 | 规则与错误码 |
|---|---|---|---|
| `list_macros` | `{}` | `MacroSummaryDto[]` | 含 `referenceCount`（被绑定引用次数）、`nodeCount`（IR 节点总数，含容器） |
| `get_macro` | `{ id: string }` | `MacroDetailDto` | 不存在报 `MACRO_NOT_FOUND`；含 `referencingProfileNames` |
| `save_macro_candidate` | `{ req: SaveCandidateRequest }`（字段 `input`, `adapterId`, `options`, `item: { candidateKey, name? }`） | `MacroDetailDto` | 后端重新解析源文本定位 `candidateKey`，拒绝含 Error 候选（`CANDIDATE_BLOCKED`），跑 `ProgramValidator`，事务写入存储并生成 `OriginMetadata`（`sourceHash` 用 `core_types::hashing::source_sha256_hex`）。**不绑定、不运行**。 |
| `save_macro_candidates`（阶段 0 补充批量命令，见 ADR 0002） | `{ req: SaveCandidatesRequest }`（字段 `input`, `adapterId`, `options`, `items: [{ candidateKey, name? }]`） | `MacroDetailDto[]` | 多选事务性导入：**全部**候选存在且无 Error 才提交，否则全部回滚报错（单条失败不导入一半）。空 `items` 报 `CONFIG_SCHEMA_INVALID`。 |
| `apply_macro_ir_draft` | `{ id: string, draftIr: unknown }` | `MacroDetailDto` | 用 `IrProgram::from_json_value(draftIr)` 解析（未知节点报 `IR_UNKNOWN_NODE_TYPE`，结构非法报 `IR_VALIDATION_FAILED`）+ `ProgramValidator` 校验；通过后 `revision += 1`、持久化并原子更新引擎路由；失败保留旧 `revision` 与运行时快照 |
| `recompile_macro_from_xmbc` | `{ id: string, source: string }` | `MacroDetailDto` | 用 `xmbc.simkeys` 重编译 `source`，成功后原子替换 IR、`sourceText` 并 `revision += 1`（更新宏库后所有引用它的方案共享新宏本体，见 PRD 12.2） |
| `duplicate_macro` | `{ id: string, newName?: string }` | `MacroDetailDto` | 克隆宏本体为新 UUID（独立宏副本，PRD 12.2），初始 `revision = 1` |
| `rename_macro` | `{ id: string, name: string }` | `MacroDetailDto` | 名称非空，长度 ≤ 128 字符 |
| `delete_macro` | `{ id: string, unbindReferences?: boolean }`（默认 `false`） | `null`（Rust `()`） | 有引用且 `unbindReferences=false` 时报 `MACRO_IN_USE`，`details` 带 `references` 列表；`unbindReferences=true` 时调用 `AppConfig::remove_macro_references` 清理绑定并删除宏，原子保存后热更新路由 |
| `export_macro_xmbc` | `{ id: string }` | `ExportXmbcDto` | 调 `source_xmbc::export_xmbc(&m.program)`；不可导出时 `ok=false` 并列出具体节点路径与原因，**绝不截断循环导出一半** |

### 4.3 方案与绑定

| Command | `args` 键名与类型 | 返回 | 规则与错误码 |
|---|---|---|---|
| `list_profiles` | `{}` | `ProfilesStateDto` | `{ profiles, activeProfileId, masterEnabled }` |
| `create_profile` | `{ name: string, copyFromId?: string }` | `Profile`（`ProfileDto`） | `name` 空时自动生成 `"未命名方案 N"`；重名自动追加 ` (2)` 序号（用 `core_types::unique_name`）。`copyFromId` 存在时深拷贝绑定并生成新 binding UUID（共享宏 `macroId`）。上限 100 套，超出报 `PROFILE_LIMIT_EXCEEDED` |
| `rename_profile` | `{ id: string, name: string, notes: string }` | `Profile` | 重名冲突按 PRD 12.2 自动追加序号（阶段 0 选定统一策略，不返回 `PROFILE_NAME_CONFLICT` 阻断，除非 name 为空） |
| `delete_profile` | `{ id: string }` | `ProfilesStateDto` | 最后一套方案禁止删除（`PROFILE_MIN_REQUIRED`）；删除当前激活方案先安全切到剩余 `order` 最前者再删除 |
| `reorder_profiles` | `{ orderedIds: string[] }` | `ProfilesStateDto` | `orderedIds` 必须与现有方案 ID 集合完全一致（否则 `CONFIG_SCHEMA_INVALID`），重排 `order = 0..n-1` 落盘 |
| `upsert_binding` | `{ profileId: string, binding: Binding }` | `Profile` | 后端完整调 `binding.validate()` + 宏存在校验 + 同方案触发器唯一校验（`Binding::trigger.equivalence_key()`）；左/右键 `blockOriginal=true` 由前端弹二次确认后提交（后端允许合法保存） |
| `remove_binding` | `{ profileId: string, bindingId: string }` | `Profile` | 删除后热更新路由；若该触发器有正在运行的循环任务，按安全规则取消并释放账本 |
| `switch_profile` | `{ id: string }` | `EngineStatusDto` | 走引擎高优先级控制队列执行 PRD 12.3 原子切换事务；完成后发 `engine://profile-changed` 与 `engine://status` |
| `switch_profile_relative` | `{ delta: number }` | `EngineStatusDto` | `app-service` 按 `order` 排序循环计算目标方案 ID（支持任意正负 delta 取模），再调上面的原子切换 |
| `set_master_enabled` | `{ enabled: boolean }` | `EngineStatusDto` | 开启：清除 `emergencyStopped`（显式恢复急停），按当前物理按下快照建立 Release Barrier；关闭：取消全部任务并逆序释放账本。同步持久化 `masterEnabled` |
| `emergency_stop` | `{}` | `EngineStatusDto` | Fail-Closed：立即取消所有世代任务、释放全部账本、清空即时触发、`masterEnabled=false`、持久化 `masterEnabled=false`、`runState="emergencyStopped"`，绝不自动恢复 |

### 4.4 运行控制与监控

| Command | `args` 键名与类型 | 返回 | 规则 |
|---|---|---|---|
| `get_engine_status` | `{}` | `EngineStatusDto` | 顶栏徽章完整数据（钩子状态、是否管理员、急停、运行态、限流统计等） |
| `list_running_tasks` | `{}` | `RunningTaskDto[]` | 当前活动任务/会话快照，前端轮询或结合 `engine://tasks-changed` |
| `stop_task` | `{ taskId: string }` | `null` | 取消指定任务并释放其账本持有输入（幂等：不存在也返回成功） |
| `dry_run_macro` | `{ id: string, skipDelays?: boolean }`（`skipDelays` 默认 `true`） | `DryRunTraceDto` | 在 `engine` 纯 DryRun 推演器运行（不触真实 `SendInput`），`actions` 最多 `MAX_DRY_RUN_TRACE_ITEMS = 10000` 条，超出 `truncated=true` 且 `actionCount` 记录真实动作计数 |
| `test_macro_live` | `{ id: string, countdownMs: number }` | `TestSessionDto` | UI 点击调用；`countdownMs` 限制 `0..=10000`（UI 默认 3000）。后端立即创建会话并返回 `status="countingDown"`，倒计时结束转 `running` 并向引擎发 `RunMacroOnce`；状态也同步反映在 `EngineStatusDto.activeTestSession`。急停/熔断未恢复状态拒绝发起（`ENGINE_EMERGENCY_STOPPED` / `ENGINE_RATE_LIMIT_TRIPPED`） |
| `cancel_live_test` | `{ sessionId: string }` | `null` | 倒计时中取消定时器（置 `cancelled`），执行中取消任务并释放账本 |
| `get_recent_logs` | `{ limit?: number }`（默认 100） | `LogEntryDto[]` | 内存环形缓冲最多 500 条；绝不包含 `type_text` 明文内容 |
| `clear_runtime_logs` | `{}` | `null` | 清空内存日志列表（磁盘滚动日志不受影响） |

### 4.5 设置、数据与自检

| Command | `args` 键名与类型 | 返回 | 规则 |
|---|---|---|---|
| `get_settings` | `{}` | `AppSettings`（`AppSettingsDto`） | 返回完整设置（含 `hotkeys` 与 `ghubActionButtonMap`） |
| `update_settings` | `{ patch: AppSettings }` | `AppSettings` | 完整对象语义（见 2.3）。除自身 `hotkeys.validate()` 外，还须与方案内键盘绑定热键检查冲突（控制热键与宏热键冲突报 `HOTKEY_CONFLICT`） |
| `restart_as_admin` | `{}` | `null` | **顺序严格**（PRD 11.5）：① 安全停宏释放按键 → ② `ShellExecuteW("runas")` 启动新实例 → ③ 启动成功才退出旧实例（用户取消 UAC 时旧实例继续运行！）。单实例 Mutex 需允许交接（如先释放命名 Mutex 再拉起新实例，新实例等待旧实例退出后获取 Mutex） |
| `export_config_bundle` | `{ path: string }` | `null` | 路径来自前端 `@tauri-apps/plugin-dialog` 的 `save` 对话框。导出 `ConfigBundle`（`exportFormat="macrobridge.bundle"`, `exportVersion=1`），文件大小控制在 5 MiB 内目标 |
| `preview_import_bundle` | `{ path: string }` | `ImportPreviewDto` | 后台读取 + 解析 + Schema/引用校验，**已验证快照缓存在后端内存**并以新生成的 `previewToken`（UUID）索引；过期/数量上限后淘汰最旧缓存 |
| `commit_import_bundle` | `{ previewToken: string, resolution: ImportResolutionDto }` | `null` | **只导入后端缓存中 `previewToken` 对应的快照，绝不重新读磁盘文件**（PRD 16.2 防文件替换攻击）。Token 不存在/已消费报 `IMPORT_PREVIEW_NOT_FOUND`。默认 `regenerateIds=true` 生成新 ID 合并为“导入的方案”，**不自动切换激活、不自动运行**（除非 `resolution.switchToImportedProfile=true`） |
| `start_input_self_test` | `{}` | `null` | 开启离散自检事件推送（只发按键/鼠标键 down/up，不发鼠标移动） |
| `stop_input_self_test` | `{}` | `null` | 停止自检推送 |
| `test_simulate_mouse_action` | `{ buttonNumber: number }` | `null` | **仅自检会话处于开启状态且主窗口前台可见时允许**，否则返回 `CONFIG_SCHEMA_INVALID`（说明需先开启自检）。`buttonNumber` 为 **G HUB 动作编号 1..=5**（经 `ghubActionButtonMap` 映射），模拟一次 `PressAndRelease` 单击（含 `clickHoldMs` 间隔后松开，绝不只按不放） |
| `cancel_request`（PRD 16.1 明确提及） | `{ requestId: string }` | `null` | 置取消标记（幂等） |

---

## 5. 推送事件（5 个，冻结）

| 事件名常量 | 字符串字面量 | TS 负载类型 | 节流与触发条件（PRD 16.3） |
|---|---|---|---|
| `EVENT_ENGINE_STATUS` | `"engine://status"` | `EngineStatusDto` | 总开关、急停状态、钩子状态、权限、激活方案 ID 变化时推送 |
| `EVENT_PROFILE_CHANGED` | `"engine://profile-changed"` | `ProfileChangedEvent` `{ profileId, name, generation, source }` | 切换完成时推送一次；`source` ∈ `"hotkey" | "tray" | "ui" | "startup"` |
| `EVENT_TASKS_CHANGED` | `"engine://tasks-changed"` | `TasksChangedEvent` `{ tasks, activeCount, maxConcurrentTasks }` | 任务开始/结束标 dirty，合并后**最多 10Hz** 推送聚合快照；严禁每次点击或每个 IR 步骤发 event |
| `EVENT_LOGS` | `"engine://logs"` | `LogsBatchEvent` `{ entries: LogEntryDto[] }` | 最多每 **200ms** 或累计 **50 条**推送一批；磁盘日志由 tracing appender 独立落盘 |
| `EVENT_SELF_TEST` | `"engine://self-test"` | `SelfTestEvent` | 仅自检会话激活期间推送离散事件，**绝不包含鼠标移动** |

前端订阅时使用 `EVENT_NAMES`（在 `api.ts` footer 导出，值已做 `satisfies Record<string, EngineEventName>` 类型校验）或字符串字面量：

```ts
const unlisten = await listenEvent(EVENT_NAMES.profileChanged, (p) => {
  // p 自动推导为 ProfileChangedEvent
});
// 组件卸载时调用 unlisten()
```

---

## 6. 跨 Crate Rust 冻结接口（`core-types` 中的类型与 Trait）

以下类型已实现 `Serialize`/`Deserialize`/`JsonSchema`（注明“仅运行时”的除外）并经过单元测试：

### 6.1 IR 与校验（`core_types::*`）

- `IrProgram { ir_version: u32, root: IrNode }`（JSON：`{"irVersion":1,"root":...}`）
  - 严格反序列化入口：`IrProgram::from_json_value(value) -> Result<IrProgram, Diagnostic>` 与 `from_json_str(&str)`（未知 `type` 必定报 `IR_UNKNOWN_NODE_TYPE` 并带 `nodePath`）。
  - 树路径操作：`node_at_path(path)`、`replace_at_path(path, node)`、`insert_after_at_path(path, node)`、`remove_at_path(path)`、`move_at_path(path, ±1)`。
  - **路径格式**：根节点路径为 `""`；`root` 为 `sequence` 时，其第 0 个子节点路径为 `"0"`，第 2 个子节点下第 1 个子节点为 `"2.0"`（非 Sequence 根也遵守同一规则：`""` 为根，根容器的子项从 `"0"` 开始）。
- `IrNode` 16 种 `type` 精确字符串：`sequence`、`key_down`、`key_up`、`key_tap`、`type_text`、`mouse_down`、`mouse_up`、`mouse_click`、`mouse_move_relative`、`mouse_move_absolute`、`mouse_wheel_vertical`、`mouse_wheel_horizontal`、`delay_ms`、`random_delay_ms`、`repeat_times`、`release_modifiers`。
- `KeyRef`（`tag = "kind"`）：`{"kind":"named","name":"LCTRL"}` / `{"kind":"virtualKey","code":65}` / `{"kind":"scanCode","code":30,"extended":false}`。`KeyRef::named("ctrl")` 自动归一为 `"LCTRL"`。
- `MacroMouseButton`：`"Left" | "Middle" | "Right" | "X1" | "X2"`（动作注入用）。
- `PhysicalMouseButton`：`"Left" | "Middle" | "Right" | "X1" | "X2"`（触发器与物理事件用），`to_vk()` 对应 Win32 鼠标 VK。
- `CoordSpace`：`"gHubNormalized65535" | "virtualDesktopPixels"`（精确驼峰字符串，已加测试）。
- `CompiledProgram::compile(program: IrProgram) -> Result<Arc<CompiledProgram>, Vec<Diagnostic>>`：内部自动运行 `ProgramValidator` 并缓存 `node_count`、`expanded_leaf_count`。运行时只使用 `Arc<CompiledProgram>`。

#### `ProgramValidator` 规则与错误码对照（冻结）

入口：`ProgramValidator::validate(&program) -> Result<(), Vec<Diagnostic>>` 或 `validate_with_stats`（返回 `ProgramStats { node_count, container_max_depth, expanded_leaf_count, estimated_bytes }`）。

| 规则 | 上限 | 错误码 |
|---|---|---|
| `irVersion != 1` | 必须为 1 | `IR_VALIDATION_FAILED` |
| 节点总数（含容器） | ≤ 50,000 | `IR_NODE_LIMIT_EXCEEDED` |
| `sequence`/`repeat_times` 容器嵌套深度（根 sequence 为第 1 层） | ≤ 64 | `IR_NODE_LIMIT_EXCEEDED` |
| `repeat_times.count` | `1..=100_000`（`0` → `IR_VALIDATION_FAILED`；`>100000` → `IR_NODE_LIMIT_EXCEEDED`） | 见左 |
| 一次顶层执行最坏展开叶子数（`count` 连乘后的非容器节点数） | ≤ 1,000,000（饱和算术防溢出、提前中止） | `IR_NODE_LIMIT_EXCEEDED` |
| 估算内存字节数 | ≤ 16 MiB | `IR_NODE_LIMIT_EXCEEDED` |
| `delay_ms` / `holdMs` / `random_delay_ms` | ≤ 600,000，且 `minMs <= maxMs` | `IR_VALIDATION_FAILED` |
| `type_text` UTF-8 字节长 | ≤ 65,536 (64 KiB) | `IR_VALIDATION_FAILED` |
| 相对位移 `dx/dy` | 绝对值 ≤ 1,000,000 | `IR_VALIDATION_FAILED` |
| 绝对坐标 | `gHubNormalized65535` ∈ [0, 65535]；`virtualDesktopPixels` ∈ [i32::MIN, i32::MAX] 且有限 | `IR_VALIDATION_FAILED` |
| 滚轮 `clicks` | 非 0 且绝对值 ≤ 120 | `IR_VALIDATION_FAILED` |
| `KeyRef` | 必须可经 `keys::resolve_key_ref` 解析（VK `1..=254`；扫描码映射表中已定义；`named` 在键名表中） | `IR_VALIDATION_FAILED` |

辅助函数：`count_ir_nodes(&program) -> u32`（含容器）、`estimate_leaf_actions(&program) -> u64`（展开后非容器叶子数）。

### 6.2 键表与罗技映射（`core_types::keys` / `core_types::ghub`）

所有适配器与平台层必须使用下列函数，禁止另造映射表：

- `KeyRef::named(s)` / `key_info_by_name(s)` / `key_info_by_vk(vk)` / `resolve_key_ref(&key) -> Option<ResolvedKey>`（`ResolvedKey { vk, scan_code, extended, canonical_name }`；`scan_code == 0` 表示该键无独立扫描码（如 F13..F24），扫描码模式下回退 VK + 一次性 Warning）。
- `canonical_named_key_name` 支持别名 `CTRL→LCTRL`、`ALT→LALT`、`SHIFT→LSHIFT`、`WIN→LWIN`、`ENTER→RETURN`、`ESC→ESCAPE` 等（**键名级别**别名；XMBC **标签**别名白名单仍由 Agent A 按官方 2.20.5 核验决定）。
- `PENDING_MODIFIER_ORDER = ["LCTRL", "LALT", "LSHIFT", "LWIN"]`（XMBC `{CTRL}{SHIFT}...` 按下顺序，松开逆序）。
- `ascii_char_to_stroke(c: char) -> Option<AsciiStroke { key, shift }>`：XMBC 普通 ASCII 字符语义（大写自动 `shift: true`，小写 `false`；`!` 映射 `"1"`+shift 等）。非 ASCII 返回 `None` → 适配器转 `type_text` 并给 Info（PRD 7.3）。
- `resolve_ghub_key_name(s) -> Result<KeyRef, Diagnostic>`：`"1"` → 主键区 `"1"`，`"num1"` → 小键盘 `"NUM1"`，`"lshift"` → `LSHIFT` 等；未知报 `LUA_UNKNOWN_KEY_NAME`。
- `resolve_ghub_scancode(code: i64) -> Result<KeyRef, Diagnostic>`：Set 1 整数语义（`30`→`A`，`2`→主键区 `"1"`；`0x100 | code` 表示 E0 扩展键，如 `0x11D`→`RCTRL`，`0x11C`→`NUMENTER`）；其余报 `LUA_UNKNOWN_SCANCODE`。
- `map_ghub_event_arg_to_trigger_mouse(arg) -> Result<PhysicalMouseButton, Diagnostic>`（1左/2右/3中/4X1/5X2）与 `map_ghub_action_button(n)` / `map_ghub_action_button_with_map(n, Option<&[MacroMouseButton]>) -> Result<MacroMouseButton, Diagnostic>`（1左/2中/3右/4X1/5X2，可用 5 元素覆盖表），两者返回不同类型，越界报 `LUA_BAD_API_ARG`。

### 6.3 诊断、编码、哈希（冷路径共享）

- `Diagnostic::error/warning/info(code, message)` + 链式 `.with_source(source, start_byte, end_byte)` / `.with_span(span).with_excerpt_from_span(source)` / `.with_suggestion(...)` / `.with_fix(SuggestedFix::new(kind))` / `.with_node_path(...)`。
  - `compute_span(source, start_byte, end_byte)`：`start_byte`/`end_byte` 0-based UTF-8 字节半开区间，自动对齐 UTF-8 字符边界；`start_line`/`start_column` 1-based（列按 Unicode 字符计）。`build_source_excerpt` 自动限长 500 字符、上下文前后最多 3 行并加 `…`。
- `encoding::decode_source_bytes(bytes, ansi_fallback: Option<&'static encoding_rs::Encoding>)`：支持 UTF-8 / UTF-8 BOM / UTF-16 LE / UTF-16 BE 严格解码；无 BOM 非 UTF-8 时用传入的 ANSI 编码（Windows 由 `win-platform` 查询 `GetACP()` 映射）解码成功并附 Warning `INPUT_ENCODING_ANSI_FALLBACK`；超 2 MiB 报 `INPUT_TOO_LARGE`；显式 BOM 非法字节报 `INPUT_ENCODING_INVALID`。
  - Agent A/B 在 `parse` 接收的是已解码的 `SourceInput.text`：只需调 `check_source_text_size(&input.text)`（检查 UTF-16 码元 ≤ 2 Mi，超限 `INPUT_TOO_LARGE`）。
- `hashing::source_sha256_hex(text) -> String`：规范化（`\r\n`、`\r` → `\n`，去末尾 `\n`，保留空格）后 SHA-256 小写 hex。

### 6.4 Trait 与跨平台/引擎数据结构

- `MacroSourceAdapter: Send + Sync`：`id()`、`display_name()`、`version()`（默认 `"1.0.0"`）、`detect(&SourceInput)`、`parse(&SourceInput, &ParseOptions) -> ParseOutcome`。输入输出类型全部可 serde。
- `InputSink: Send`：`send_batch(&mut self, &[InputAction], SendMeta) -> Result<(), BackendError>`，默认 `capabilities() -> BackendCapabilities`。
- `Clock: Send + Sync`：`now_micros(&self) -> u64`。
- `InputAction`（`type` snake_case 标签）：`key_down { key }`、`key_up { key }`、`mouse_down { button }`、`mouse_up { button }`、`mouse_move_relative { dx, dy }`、`mouse_move_absolute { x, y, space }`、`mouse_wheel_vertical { clicks }`（单位格，后端乘 120）、`mouse_wheel_horizontal { clicks }`、`type_char { ch }`（引擎把 `type_text` 拆成每字符一个 `TypeChar`，速率桶每动作计 1 令牌即满足 PRD 10.5）。后端连续多个 `KeyDown`/`KeyUp` 可合并为单次 `SendInput` 调用发送，但传给 `InputSink` 的切片顺序必须严格等于动作顺序（Mock 断言也依赖这个顺序）。
- `HookEvent`（`#[repr(C)]` 24 字节，serde `camelCase`）：`timestampMicros: u64`、`code: u16`（键盘 VK 或鼠标 VK_LBUTTON 等）、`scanCode: u16`、`kind: HookEventKind`、`flags: u8`（`HOOK_FLAG_INJECTED`、`HOOK_FLAG_SELF_INJECTED`、`HOOK_FLAG_EXTENDED`）、`extraData: i32`（滚轮原始 delta，其余为 0）。
- `RuntimeRoutingTable` / `RuntimeRoute`（纯运行时，不含 serde）：`RuntimeRoutingTable::from_profile(profile, compiled_map, macro_names_map, generation, triggers_enabled, ignore_third_party) -> (Self, Vec<Diagnostic>)` 自动把悬空 `macroId` 的绑定禁用并给 Warning（`MACRO_NOT_FOUND`），重复触发器保留首条并 Warning。
  - `mouse_routes: [Option<RuntimeRoute>; 5]` 按 `PhysicalMouseButton::index()` 索引（Left=0, Middle=1, Right=2, X1=3, X2=4）。
  - `lookup_keyboard(vk, ctrl, alt, shift, win)` 用 `HotkeyLookupKey` 精确修饰匹配（Ctrl/Alt/Shift/Win 四布尔必须完全一致，不允许额外按下其他修饰键；全局 `RegisterHotKey` 控制热键由 OS 处理优先级）。

---

## 7. 各阶段 1 Crate 必须暴露的公开入口（供阶段 2 `app-service` 对接）

> 下列**类型名与核心方法签名**为阶段 2 集成对接约定。若 Agent 因实现细节需微调非核心参数，必须先在本节登记或由集成 Agent 在 `app-service` 适配层吸收；不得私改 `core-types`。

### 7.1 `source-xmbc`（Agent A）

- 保留现有 `ADAPTER_ID`（`"xmbc.simkeys"`）、`ADAPTER_VERSION`（`"1.0.0"`）、`check_input_size`。
- `pub struct XmbcAdapter;`（实现 `core_types::MacroSourceAdapter`，可 `Default`/`new()` 构造），`detect` 置信度规则需使 XMBC 明显文本得 ≥60 且与 Lua 差距符合 14.2。
- `pub fn export_xmbc(ir: &core_types::IrProgram) -> core_types::ExportResult`（PRD 8.4）。
  - 导出上限：`repeat_times` 展开后预计字符数 ≤ 1 MiB 且叶子步骤 ≤ 20,000 才展开；超限 `ok=false` 报 `XMBC_EXPORT_EXPAND_LIMIT`；不支持的裸跨步 `key_down` 保持或相对位移等报 `XMBC_EXPORT_UNSUPPORTED` 并在 `Diagnostic` 带 `nodePath`。
  - 导出默认可信格式：修饰键/短点击可输出标准标签，但为确定性建议忠实输出 `Down/Up/WAITMS` 或 `key_tap` 展开 `{KEY}` / `key_down`+`{WAITMS:hold}`+`key_up` 形式；`export_xmbc` 输出必须能被自家解析器再解析（往返语义等价，PRD 20.2）。

### 7.2 `source-ghub-lua`（Agent B）

- 保留 `parse_lua51_ast` 与 `span_from_positions` 导出（阶段 0 测试依赖）。**严禁**调用 `full_moon::parse`（它默认启用 5.2~5.4/Luau 语法）。
- `pub struct GhubLuaAdapter;`（实现 `core_types::MacroSourceAdapter`，`id() = "ghub.lua.static"`，`version() = "1.0.0"`）。
- 错误与候选规则（冻结约定）：
  1. **整体/语法级阻塞**：源码超 2 Mi 字符、单行超 32 KiB（`LUA_LINE_TOO_LONG`）、AST 节点超 100,000（`LUA_AST_NODE_LIMIT_EXCEEDED`）、`LUA_SYNTAX_ERROR`、`LUA_NO_ON_EVENT`、`LUA_DUPLICATE_ON_EVENT`、顶层含表构造 `LUA_UNSUPPORTED_TABLE`、顶层直接动作 `LUA_TOP_LEVEL_ACTION`、顶层 `require`/`loadstring`/`os.*`/`io.*` 等非法语句 → 写入 `ParseOutcome.diagnostics`（`Severity::Error`），`candidates` 置空。
  2. **候选键**：`"pressed:1"`…`"pressed:5"` 与 `"released:1"`…`"released:5"`。仅产生包含动作/延迟的候选，空分支写入 `skippedBranches`（`reason` 含“仅包含配置/日志，已跳过”）。
  3. **部分分支受阻**：某 `(event, arg)` 分支求值遇 Error 时，该候选**仍保留在 `candidates`**（带 `candidateKey`、`triggerHint`、`diagnostics` 含具体 Error，`program` 可为出错前已编译部分或空 `sequence`），其 `defaultBindingSuggestion` 照常给出以便展示；同时在 `ParseOutcome.diagnostics` 追加**一条**汇总 **Warning**（`code = "LUA_PARTIAL_BRANCH_BLOCKED"`，message 说明部分分支未通过但其余分支可导入）。**绝不在 `ParseOutcome.diagnostics` 放分支级 Error**，以免前端误判为全局不可用。`save_macro_candidate(s)` 会拒绝任何 `has_errors()` 候选导入。
  4. **`triggerHint` 与播放建议一致性**：`triggerHint` = `{ mouseButton: 物理键, event: "pressed"|"released", playbackMode: 建议模式 }`；`defaultBindingSuggestion.mode` 必须等于 `triggerHint.playbackMode`（普通 PRESSED → `onPress`；执行提取循环体 fix 后 → `holdRepeat`）。
  5. **`CancelDefaultEvent()`**：设 `suggest_block_original = true` 并把 `default_binding_suggestion.block_original = true`，加 Info 诊断；不产生 IR 节点。
  6. **`Sleep(ms)`** / **`math.random(a,b)`**：`Sleep` 仅接受常量整数 `0..=600000`；`Sleep(math.random(a,b))` 转 `random_delay_ms`（校验 `0 <= a <= b <= 600000`）；其他动态参数报 `LUA_BAD_API_ARG`。
  7. **键参数**：字符串走 `resolve_ghub_key_name`；整数走 `resolve_ghub_scancode`（错误码原样返回）；API 参数个数不符/非静态常量/布尔条件动态时报 `LUA_BAD_API_ARG` / `LUA_DYNAMIC_CONDITION` / `LUA_DYNAMIC_VARIABLE` / `LUA_DYNAMIC_LOOP_UNSUPPORTED`（`while`/`repeat` 动态循环用 `LUA_DYNAMIC_LOOP_UNSUPPORTED`，`goto` 等 `LUA_UNSUPPORTED_LOOP_KIND`）。
  8. **预算超限统一码**：`LUA_STATIC_BUDGET_EXCEEDED` 用于：单次候选 AST 求值步 >50,000、内联总调用 >1,000、内联深度 >16、`for` 累计迭代预算 >20,000。单次 `for` 迭代次数 >200 或步长/方向非法超界报 `LUA_FOR_LOOP_TOO_LARGE`（`step == 0` 或非整数报 `LUA_BAD_API_ARG`）。递归环报 `LUA_RECURSION_UNSUPPORTED`。二次给 `local` 变量赋值报 `LUA_MUTABLE_LOCAL_UNSUPPORTED`。
  9. **SuggestedFix 重跑**：收到 `options.applied_fixes`（`core_types::AppliedFix { candidate_key, kind }`）时，匹配对应 `candidate_key`（或 `None`/`"*"`）执行显式降级：
     - `extract_loop_body_as_hold_repeat`：把匹配到的可线性化 `repeat ... until` / `while IsMouseButtonPressed` 循环体编译为 IR（去掉条件），建议模式设为 `holdRepeat`，并向 `candidate.downgrade_notes` 追加常量 `core_types::DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT`（原文：`"原始脚本循环条件被移除，改由软件触发模式接管循环"`）。若循环体含非静态动作仍需正常报错，绝不静默丢步骤。
     - `ignore_peripheral_effects`（或 `options.ignore_peripheral_effects = true`）：忽略 `OutputLCDMessage`/`SetBacklightColor` 并给 Warning，向 `downgrade_notes` 记录已忽略外设灯效指令。默认不勾选忽略时这两个 API 报 `LUA_UNSUPPORTED_API`（message 附函数名）。
  10. `PressAndReleaseKey`/`PressAndReleaseMouseButton` 的 IR `key_tap`/`mouse_click` **显式写 `hold_ms: Some(options.click_hold_ms)`**；显式 `key_down` 不带延迟。

### 7.3 XMBC 候选与显式 `holdMs` 约定（Agent A 同步遵守）

- 成功解析时 `candidates` 恰好 1 项，`candidate_key = "xmbc:main"`，`trigger_hint` 为 `None`（XMBC 文本本身不含绑定触发信息），`default_binding_suggestion` 用 `BindingDefaults::for_mode_and_trigger(PlaybackMode::OnPress, None)`（UI 默认绑定建议交给用户选键，`block_original` 默认建议 `false` 或由 UI 槽位默认覆盖）。
- 解析失败时 `candidates` 为空，具体 Error 放 `ParseOutcome.diagnostics`（带精确 `span` 和 `sourceExcerpt`）。`XmbcFixtureCase.expect.errorCode` 断言在全局 `diagnostics` 中出现该 Error code。
- `key_tap` 与 `mouse_click` 的 `hold_ms` **一律写 `Some(生效保持毫秒)`**（无 `{HOLD}`/`{HOLDMS}` 时取 `options.click_hold_ms` 默认 10；有 `{HOLDMS:n}`/`{HOLD:s}` 时取对应值且校验 ≤600,000），使 IR 快照形状确定。`{LMB}` 也是 `mouse_click(button, hold_ms)` 而非 `mouse_down`+`mouse_up`（PRD 8.2 C）。
- 未闭合修饰符 `XMBC_DANGLING_MODIFIER`、`{RUN:}` `XMBC_RUN_DISABLED`、`{CB:}` 与未实现媒体标签 `XMBC_UNSUPPORTED_TAG`、未核验 `{PRESS}`/`{RELEASE}` `XMBC_UNVERIFIED_TAG`、裸括号不匹配 `XMBC_MALFORMED_BRACE`、参数不合法 `XMBC_BAD_PARAM` —— 必须严格区分错误码，绝不当作普通文本敲出去。
- 换行处理：默认只忽略首尾换行符（`\r\n`/`\n`），普通空格保留（`trimWhitespace` 为 true 时才去除首尾空格与制表符）。

### 7.4 `engine`（Agent C）

- 保留 `engine::test_support::{MockClock, MockInputSink}` 公开路径与现有方法签名。
- 实现 `core_types::MacroEngine` 的主结构（建议名 `EngineCore`），构造签名供 `app-service` 调用：
  ```rust
  pub fn new(
      clock: std::sync::Arc<dyn core_types::Clock>,
      sink: Box<dyn core_types::InputSink>,
      initial_routing: std::sync::Arc<core_types::RuntimeRoutingTable>,
      settings: core_types::AppSettings,
      master_enabled: bool, // 启动后运行时总开关（app-service 已结合 restoreMasterStateOnLaunch 计算）
      rng_seed: u64,
  ) -> Self
  ```
  （以及 `impl core_types::MacroEngine for EngineCore`。）
- **行为冻结要点**：
  - `handle_hook_event`：自有注入（`is_self_injected()`）只累计 `self_injected_filtered_count` 直接返回；第三方注入按 `ignore_third_party_injected_triggers` 过滤触发但仍维护非自有物理按下状态；非自有物理 Down/Up 维护内部物理按下集合（键盘自动重复 Down 去重）与 `release_barrier` 清理；匹配路由时触发对应模式；**触发器 Release 取消循环与释放持有账本在本次 `handle_hook_event` 内同步完成**（或记入 `out` 通知并立即通过 `InputSink::send_batch` 发出释放动作），不得排到普通宏队列后面。
  - `handle_control`：立即同步执行高优先级命令（PRD 12.3 原子切方案步骤 1–7：`profile_generation` `wrapping_add(1)` → 取消所有旧世代任务 → 逆序释放旧世代全部账本输入并发 `send_batch` → 清理拦截状态并从当前物理按下集合计算 `barrier_set` → 替换当前路由快照并更新 `routing.generation` 与 `profile_id` → 向 `out` 推送 `StatusDirty` / `ProfileChanged` 通知）。
  - `tick`：执行当前 `clock.now_micros()` 到期的工作；单任务单次唤醒最多连续执行 **512 条基础 IR 指令或 2ms（以 `clock.now_micros()` 计）** 后重新压入最小堆让出；`delay_ms(0)` 执行一次协作让出避免空转；支持 `key_tap`/`mouse_click` 可中断子状态展开与 `random_delay_ms`（用构造传入的 `rng_seed` 确定性 PRNG）；`repeat_times` 用计数帧栈不展开内存。
  - 四种模式与账本严格按 PRD 10.3：`onPress` 结束自动释放残余账本并记 Warning（`MacroRunFinished` outcome `Completed`）；`holdRepeat` 轮间保持账本但会话结束全部释放；`toggle` 忽略首次物理松开、忽略自动重复，第二次独立按下或外部停止关闭；`pressReleasePair` 把按下宏的账本移交 PairSession、松开时先取消按下宏剩余步骤 → 跑松开宏 → 无条件逆序释放剩余账本。
  - 限流与并发：令牌桶默认 2000/s（桶容量 2 倍短时额度或按 1s 配额平滑桶，实现后注释写清规则），超限时熔断：停止所有宏、释放账本、关闭 `master_enabled` 置 `run_state = RateLimited`（须手动恢复总开关），发 Warning/Error 日志通知（code `ENGINE_RATE_LIMIT_TRIPPED`）。并发任务上限 `max_concurrent_tasks`（会话计 1），满时忽略新触发并节流告警（`ENGINE_MAX_TASKS_REACHED` Warning）。后端连续失败 3 秒内 ≥10 次自动关闭总开关进保护（PRD 17.1）。
  - 统计口径：`today_trigger_count` 记录成功触发的物理触发次数（测试虚拟时钟下按日期或单调累计均可，场景断言建议用 `active_task_count`、`held_inputs`、动作序列）。
- 另提供两个公开函数供 `app-service` 与集成测试调用：
  - `pub fn dry_run(program: &core_types::IrProgram, skip_delays: bool, click_hold_ms: u32) -> core_types::DryRunTraceDto`（纯虚拟时钟推演不调用真实 Sink，动作上限 `core_types::MAX_DRY_RUN_TRACE_ITEMS`，`time_ms` 在 `skip_delays=true` 时压缩 Delay 时长，`virtual_time_ms` 保留原始虚拟时间差供时间偏移标注）。
  - `pub fn run_fixture_scenario(scenario: &core_types::fixtures::EngineScenario) -> Result<(), String>`（数据驱动跑 `fixtures/engine/scenarios.json`，使用 `MockClock` + `MockInputSink`，错误信息必须带 `scenario.id` 与具体步骤序号/期望差异）。

#### `fixtures/engine/scenarios.json` 执行语义（冻结）

- 初始化：用 `setup.macros` 编译 `Arc<CompiledProgram>`，构造 `AppSettings`（`setup.settings` 或默认）与 `RuntimeRoutingTable`（`setup.profiles` 中 `activeProfileId` 对应方案，`triggers_enabled = setup.master_enabled`），`MockClock::from_millis(setup.start_time_ms)`，引擎 `rng_seed = setup.rng_seed`。引擎若对 `master_enabled` 开启建立 barrier，因初始物理按下集为空，屏障为空。
- 每个步骤执行规则：
  - `hook`：将 `ScenarioHookEvent` 转为 `HookEvent`（`timestamp_micros = clock.now_micros()`，`code` 取 `mouse_button.to_vk()` 或 `vk`，`scan_code` 用 `resolve_key_ref` 查得或 0），调用 `engine.handle_hook_event(&ev, &mut notes)` 后调用 `engine.tick(&mut notes)`。
  - `control`：构造对应 `EngineControlCommand`（`switchProfile` 用 `setup.profiles` 找目标构造新 `RuntimeRoutingTable` 发 `ApplyProfileSwitch`，`source` 用 `Ui`）调用 `handle_control` 后调用 `tick`。
  - `updateMacro`：更新内部 `macro_id -> Arc<CompiledProgram>`（必须重新 `CompiledProgram::compile` 校验通过）并基于当前激活 `Profile`（若测试修改了绑定可在 scenario 的 `profiles` 里预置或通过 control `ReloadRouting` 触发）重发 `ReloadRouting` 后 `tick`。
  - `advanceMs(ms)`：推进虚拟时钟直到 `+ms*1000` 微秒，步进粒度取 `min(剩余步长, 到下一 deadline 距离, 1000 微秒)`（保证不跳过中间到期任务，且至少每步调用一次 `tick`）；到达目标时间后再调一次 `tick`。无任何 deadline 时可一次推进剩余毫秒并 `tick`。
  - `runUntilIdle(maxVirtualMs)`：循环直到 `running_tasks()` 为空且 `next_deadline_micros().is_none()`，或虚拟时间累计推进超过 `max_virtual_ms`（超时则场景失败返回 Err）。
  - `assert`：逐项检查 `EngineStepAssert` 非 `None` 字段；`actions_since_last_assert` 与 `sink.take_new_actions_since(&mut cursor)` 做 `Vec<InputAction>` 精确相等比较（断言后游标前进）；`held_keys` 与 `engine.held_inputs().keys` 各自映射为 `display_key` 字符串后做集合相等比较（忽略顺序）；`release_barrier_mouse` 与 `engine.release_barrier()` 中鼠标键集合比较。

### 7.5 `win-platform`（Agent D）

已预置可直接用的模块（请保留）：
- `win_platform::EXTRA_INFO_MAGIC`（与 `core_types::SELF_INJECT_EXTRA_INFO_MAGIC` 相同）、`WHEEL_DELTA = 120`；
- `coord::virtual_pixels_to_normalized`、`coord::ghub_normalized_to_sendinput`；
- `routing::RoutingSnapshotHolder`（`ArcSwap<RuntimeRoutingTable>` 无锁快照容器）；
- `channels::{create_hook_event_queues, HookEventQueues, HOOK_NORMAL_QUEUE_CAPACITY, HOOK_RELEASE_QUEUE_CAPACITY, CONTROL_CHANNEL_CAPACITY}`（普通事件与 Release 双有界队列，已在阶段 0 验证普通队列满时 Release 通道仍可投递）；
- `win32_info::input_struct_size`（已测试 `size_of::<INPUT>() == 40`）。

**`windows` 0.101 关键路径提醒（已在阶段 0 实测编译）**：
- `INPUT`、`SendInput`、`KEYBDINPUT`、`MOUSEINPUT` 位于 `windows::Win32::UI::Input::KeyboardAndMouse`（不是 `WindowsAndMessaging`！）。
- 钩子 `SetWindowsHookExW`、`WH_MOUSE_LL`、`WH_KEYBOARD_LL`、`GetMessageW`/`PeekMessageW`、`CallNextHookEx`、`UnhookWindowsHookEx` 位于 `Win32::UI::WindowsAndMessaging`；`RegisterHotKey`/`UnregisterHotKey`/`WM_HOTKEY` 也在 `WindowsAndMessaging`。
- `windows` 版本 0.101 的 `PCWSTR`/`PWSTR`/`HMODULE`/`HWND` 构造遵循 `windows-core` 0.101 API（`PCWSTR(ptr)` 元组结构体、`Option<unsafe fn(...)>` 回调签名），Agent D 编码时以本地源码 `C:\Users\dhj\.cargo\registry\src\rsproxy.cn-*\windows-0.101.0` 为准。
- unsafe 只允许放在极窄子模块（文件首行 `#![allow(unsafe_code)]` 覆盖 crate 根 `deny`），每个 `unsafe` 块配 `// SAFETY:` 说明。

集成约定入口（供 `app-service` 调用，公开模块名/类型名稳定）：
- `clock::QpcClock`：实现 `core_types::Clock`（`QueryPerformanceCounter`/`Frequency` 单调微秒，启动时缓存频率）。
- `send_input_backend::WinSendInputBackend`：实现 `core_types::InputSink` 与 `capabilities()`；支持 `SendMeta.keyboard_mode`（VK / ScanCode + 扩展键 `KEYEVENTF_EXTENDEDKEY` / 扫描码 E0 处理 + 无扫描码键回退 VK 一次性 Warning）、`TypeChar` 用 `KEYEVENTF_UNICODE`（非 BMP 字符转 UTF-16 代理对两次输入保持完整）、鼠标绝对坐标用 `coord` 模块转换 + `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE | MOUSEEVENTF_VIRTUALDESK`、所有事件设置 `dwExtraInfo = EXTRA_INFO_MAGIC`；`SendInput` 返回数小于预期时读 `GetLastError()` 返回 `BackendError::send_partial`（code `INPUT_SEND_PARTIAL`）。提供 `release_stuck_common_inputs()` 兜底释放常见修饰键与 5 鼠标键（托盘“解除按键卡死”菜单调用）。
- `dpi` / 权限模块：`init_dpi_awareness_per_monitor_v2()`（幂等安全，若 Tauri 已设置忽略冲突）、`is_elevated() -> bool`（`TokenElevation`）、`system_ansi_encoding() -> Option<&'static encoding_rs::Encoding>`（`GetACP()` 映射常用代码页：936→GBK、950→BIG5、932→SHIFT_JIS、949→EUC_KR、1252→WINDOWS_1252 等，必要时在 `win-platform/Cargo.toml` 加 `encoding_rs.workspace = true`）、`restart_process_as_admin(exe_path) -> Result<(), ApiError>`（`ShellExecuteW` `"runas"`；取消 UAC 错误码 `1223` `ERROR_CANCELLED` 返回 `UAC_CANCELLED`）。
- `timer::HighResWaitTimer`：高精度可等待定时器（`CreateWaitableTimerExW` + `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`）+ 唤醒通知句柄（`SetEvent` 供外部推消息后唤醒），供 `app-service` 引擎宿主线程在 `next_deadline_micros()` 上无忙轮询挂起（超时或收到新消息均唤醒）。回退路径若用 `timeBeginPeriod(1)` 必须 RAII `timeEndPeriod(1)`。
- `hook` 模块：专用 OS 线程同时安装 `WH_MOUSE_LL` 和 `WH_KEYBOARD_LL` 并运行 `GetMessage`/`PeekMessage` 消息泵；回调内只做 O(1) 无锁操作（读 `ArcSwap` 路由快照、过滤自有注入、维护线程本地 `suppressedPhysicalMouse` 位掩码与键盘修饰状态快照、决定吞键返回非零、写紧凑 `HookEvent` 到 Release 专用队列或普通队列、统计回调耗时供 P99 指标）；退出时 `PostThreadMessageW(WM_QUIT)` + 超时内 `UnhookWindowsHookEx`。提供自检离散事件通道（仅在自检开启时发送按键/鼠标 down/up）。
- `hotkey` 模块：`RegisterHotKey` 注册全局控制热键（默认 `prev Ctrl+Alt+P`、`next Ctrl+Alt+N`、`direct 1..9 Ctrl+Alt+1..9` 前 3 个、`master Ctrl+Alt+M`、`emergency Ctrl+Alt+Shift+F12`），热键状态变化发到 `CONTROL_CHANNEL_CAPACITY` 高优先级通道（动作枚举建议 `HotkeyAction { PrevProfile, NextProfile, DirectProfile(usize), ToggleMaster, EmergencyStop }`）；冲突返回 `HOTKEY_CONFLICT` 并指出冲突组合。键盘热键绑定走 `WH_KEYBOARD_LL`（由引擎 `lookup_keyboard` 匹配）。
- 单实例命名 Mutex 与“解除按键卡死”菜单动作支持函数。

### 7.6 `profile-store`（Agent E）

- 保留 `CONFIG_FILE_NAME`、`BACKUP_FILE_NAME`、`TEMP_FILE_NAME`、`ensure_supported_schema_version`、`new_entity_id`、`serialize_pretty`、`corrupt_backup_file_name`（可直接复用）。
- 存储位置：`%APPDATA%\MacroBridge\config.json`，`.bak` 备份，`config.corrupt.<ts>.json` 证据备份（目录含 `logs/` 子目录由 `app-service` 日志层创建）。
- 原子写流程：序列化 → 写同目录 `config.json.tmp` → `File::sync_all()`（`FlushFileBuffers`）→ 已存在目标时先把旧目标有效副本复制到 `.bak` → `std::fs::rename(tmp, target)`（Windows `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`，同目录同卷原子）→ 清理临时文件。若 `.bak` 更新策略需严格用 `ReplaceFileW`，可协调 `win-platform` 提供窄封装（不得让 `profile-store` 依赖 `windows` crate）。
- 加载顺序：读 `config.json` → `ensure_supported_schema_version`（高版本报错/只读，**绝不覆盖**）→ serde 反序列化 `AppConfig` → 引用完整性处理（悬空 `macroId` 绑定按 PRD 12.1 禁用或移除并给 Warning 诊断，不得 panic；若需保持不破坏文件可内存禁用并 Warning，回写时先持久化干净副本需用户确认或默认配置保护——阶段 0 选定：内存中移除悬空绑定并给 Warning，持久化遵循正常原子保存流程，保留 `.bak` 与原文件备份不丢用户数据）→ `validate`。主文件失败时先把原损坏文件复制到 `config.corrupt.<ts>.json`（绝不直接覆盖），再尝试 `.bak`；`.bak` 成功则恢复并返回“已从备份恢复”诊断；两者皆失败返回默认新配置 + 明确诊断，损坏原文件已另存证据。
- Schema 迁移器为纯函数 `migrate(value: serde_json::Value) -> Result<serde_json::Value, ApiError>`（当前仅 v1，写框架便于 V1.1 扩展，测试高版本拒绝）。
- 配置包：导出 `ConfigBundle`（`core_types::ConfigBundle`），导入纯函数 `merge_bundle(config: &mut AppConfig, bundle: &ConfigBundle, resolution: &ImportResolutionDto) -> Result<ImportMergeSummary, ApiError>`（先在克隆的 `AppConfig` 上执行，校验通过后才交给原子保存落盘，实现内存与磁盘同事务生效；重复 ID 重映射时同步改写 `activeProfileId` 以外被导入方案引用的 `macroId` 映射；不覆盖现有同名方案，名称用 `unique_name` 追加序号；导入方案默认不改 `active_profile_id`）。

### 7.7 `app-service` 与 `src-tauri`（阶段 2 集成 Agent）

- `AdapterRegistry` 内置注册 `Arc<XmbcAdapter>`、`Arc<GhubLuaAdapter>`；`detect_source` 批量调 `detect` 并按 `core_types::choose_auto_adapter_id` 标记 `recommended`。
- 引擎线程宿主循环（`app-service` 内）：
  1. 拥有唯一 `EngineCore` 实例（其 `Box<dyn InputSink>` 为 `WinSendInputBackend` 或测试 Sink）。
  2. 每轮先 `try_recv` 排空**高优先级控制通道**（来自 `RegisterHotKey` 的 `HotkeyAction`、UI IPC 发送的 `EngineControlCommand`、托盘命令），逐个调用 `engine.handle_control`。
  3. 再排空 Release 保留队列与普通触发队列（每轮限批例如最多 256 条防普通事件无限拖延控制，Release 队列优先于普通队列）。
  4. 调用 `engine.tick(&mut notes)`，处理 `Vec<EngineNotification>`：更新 `StatusDirty` / `TasksDirty` dirty 标记（`tasks-changed` 用 10Hz 定时合并发送）、`Log` 推入日志缓冲与 tracing（脱敏限流）、`MacroRunFinished` 记入最近 50 次宏运行环形记录、`ProfileChanged` 发 `engine://profile-changed` + 更新托盘 tooltip + 触发非抢焦点浮层 1.5s（`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT`，不激活主窗口）。
  5. 计算下次唤醒时间：`min(engine.next_deadline_micros(), 下一个 10Hz 任务合并截止, 下一个 200ms 日志批截止)`，无任务时传 `None` 在 `HighResWaitTimer` 上无限挂起直到通道消息 `SetEvent` 唤醒。**空闲零忙轮询**。
- Tauri command 只做参数校验、转换 `SourceInput`（文件导入在 `app-service` 用 `decode_source_bytes` 解码字节）、调用 `app-service`、返回 `Result<T, ApiError>`；用 `tauri::async_runtime::spawn_blocking` 包裹耗时操作。
- 启动早期初始化 Per-Monitor V2 DPI Awareness（若 Tauri 已设置不得冲突报错）、读取 `%APPDATA%\MacroBridge\config.json`、按 `restore_master_state_on_launch`（默认 `false`）决定引擎初始 `master_enabled`（`持久化 masterEnabled && settings.restore_master_state_on_launch`；急停状态下必须为 `false`）、托盘菜单（方案列表勾选当前 + 上一套/下一套 + 总开关 + 急停 + 解除按键卡死 + 退出）。
- 退出完整停机序列：置退出标志停止新触发 → 向引擎控制通道发急停/停机清理（释放所有账本输入）→ 停止钩子并 `UnhookWindowsHookEx`、注销 `RegisterHotKey` → 取消定时器唤醒线程并 join → `ConfigStore` 强制 flush → 释放单实例 Mutex → 退出。主窗口 X 按钮拦截为最小化/隐藏到托盘（首次弹非模态提示）。

---

## 8. 错误码总表

### 8.1 PRD 19.2 基线错误码（常量全在 `core_types::error_codes`）

- 输入层：`INPUT_TOO_LARGE`、`INPUT_ENCODING_INVALID`
- XMBC：`XMBC_UNKNOWN_TAG`、`XMBC_UNSUPPORTED_TAG`、`XMBC_RUN_DISABLED`、`XMBC_BAD_PARAM`、`XMBC_DANGLING_MODIFIER`、`XMBC_MALFORMED_BRACE`、`XMBC_UNVERIFIED_TAG`
- Lua：`LUA_SYNTAX_ERROR`、`LUA_NO_ON_EVENT`、`LUA_DUPLICATE_ON_EVENT`、`LUA_UNSUPPORTED_API`、`LUA_DYNAMIC_CONDITION`、`LUA_DYNAMIC_VARIABLE`、`LUA_UNSUPPORTED_LOOP_KIND`、`LUA_DYNAMIC_LOOP_UNSUPPORTED`、`LUA_FOR_LOOP_TOO_LARGE`、`LUA_STATIC_BUDGET_EXCEEDED`、`LUA_RECURSION_UNSUPPORTED`、`LUA_MUTABLE_LOCAL_UNSUPPORTED`、`LUA_UNKNOWN_KEY_NAME`、`LUA_UNKNOWN_SCANCODE`、`LUA_BAD_API_ARG`、`LUA_TOP_LEVEL_ACTION`、`LUA_UNSUPPORTED_TABLE`
- IR 与执行：`IR_UNKNOWN_NODE_TYPE`、`IR_VALIDATION_FAILED`、`IR_NODE_LIMIT_EXCEEDED`、`INPUT_SEND_PARTIAL`、`ENGINE_RATE_LIMIT_TRIPPED`、`ENGINE_MAX_TASKS_REACHED`
- 配置与热键：`CONFIG_SCHEMA_INVALID`、`CONFIG_VERSION_TOO_NEW`、`PROFILE_NAME_CONFLICT`、`BINDING_TRIGGER_CONFLICT`、`MACRO_IN_USE`、`HOTKEY_CONFLICT`、`EMERGENCY_HOTKEY_REQUIRED`

### 8.2 阶段 0 补充码（`core_types::error_codes` 已定义常量）

| Code | 默认 Severity | 用途 |
|---|---|---|
| `INPUT_FILE_IO` | Error | 源文件读取失败（路径无效/权限不足） |
| `INPUT_ENCODING_ANSI_FALLBACK` | Warning | 非 Unicode 编码已按系统 ANSI 代码页转换成功 |
| `XMBC_EXPORT_UNSUPPORTED` | Error（在 `ExportResult.diagnostics` 中，非阻塞宏运行） | IR 节点无法无损映射为纯 XMBC 文本（`exportable=false`） |
| `XMBC_EXPORT_EXPAND_LIMIT` | 同上 | `repeat_times` 展开超 1 MiB 或 20,000 步 |
| `LUA_LINE_TOO_LONG` | Error | 单行超过 32 KiB（防解析器栈溢出） |
| `LUA_AST_NODE_LIMIT_EXCEEDED` | Error | AST 节点数超 100,000 |
| `LUA_PARTIAL_BRANCH_BLOCKED` | **Warning** | 部分 `(event, arg)` 分支含 Error 的全局汇总（具体 Error 在候选 `diagnostics` 中） |
| `ENGINE_EMERGENCY_STOPPED` | Error | 急停保护未恢复时拒绝真实测试等操作 |
| `CANDIDATE_BLOCKED` | Error | 保存候选时该候选含 Error 或找不到 `candidateKey` |
| `CONFIG_IO_FAILED` | Error | 配置读写/替换/flush 失败（写失败不破坏原文件） |
| `CONFIG_READ_ONLY` | Error | 高版本 Schema 只读模式禁止写入 |
| `PROFILE_NOT_FOUND` / `PROFILE_MIN_REQUIRED` / `PROFILE_LIMIT_EXCEEDED` | Error | 方案不存在 / 少于 1 套 / 超过 100 套 |
| `BINDING_LIMIT_EXCEEDED` / `BINDING_NOT_FOUND` | Error | 单方案超 64 条绑定 / 绑定 ID 不存在 |
| `MACRO_NOT_FOUND` | Error（命令）或 Warning（加载路由降级禁用） | 宏不存在；在 `RuntimeRoutingTable::from_profile` 中以 Warning 发出 |
| `MACRO_LIMIT_EXCEEDED` | Error | 宏库超过 1000 个 |
| `BUNDLE_FORMAT_INVALID` / `BUNDLE_VERSION_UNSUPPORTED` | Error | 配置包标识/版本非法 |
| `IMPORT_PREVIEW_NOT_FOUND` | Error | `previewToken` 未知、过期或已消费 |
| `ADAPTER_UNKNOWN` | Error | 显式指定了未注册的 `adapterId` |
| `ADAPTER_SELECTION_REQUIRED` | Info | `parse_source` 自动识别无明确胜者且用户未指定适配器时的提示（不执行编译） |
| `REQUEST_CANCELLED` | Error | 长任务被取消（前端可静默或提示“已取消”，不弹错误红框） |
| `HOOK_INSTALL_FAILED` | Error | 安装钩子失败（权限或会话受限） |
| `UAC_CANCELLED` / `ELEVATION_FAILED` | Error / Info（用户主动取消可用 Info 提示） | UAC 取消（Win32 1223）/ 提权失败（当前进程保持运行不退出） |
| `MOCK_PREVIEW_NOTE` | Info（仅前端 Mock） | 仅出现在前端 `mock.ts` 预览，真实后端不会发此码 |

---

## 9. Fixture 格式精确语义（`core-types::fixtures`）

所有 `cases.json` / `scenarios.json` 顶层均为 **JSON 数组**，结构定义带 `deny_unknown_fields`（多写字段名直接报错）。

1. **`fixtures/xmbc/cases.json` → `XmbcFixtureCase`**：
   - 字段：`id`、`input`、`options?`、`expect`。
   - `expect.ok == true`：`outcome.has_global_errors()` 必须为 false，且候选存在且无 Error；`irSnapshot` 若提供则比较 IR（若 `irSnapshot` 对象含 `"root"` 键则比较整个 `IrProgram` JSON，否则比较 `program.root` JSON）；`exportText` 若提供则断言 `export_xmbc` 输出 `ok && text == exportText`；`exportOk` 若提供则断言导出 `ok`。
   - `expect.ok == false`：要求至少一条 Error code 等于 `expect.errorCode`（检查 `outcome.diagnostics`，若实现把错误放在候选 diagnostics 也一并检查）且无可启用候选。
   - `warningsContain`：数组每项必须匹配至少一条 `Severity::Warning` 诊断（`d.code == item` 或 `d.message.contains(item)`）。
   - `errorCodesContain`：要求这些 Error code 在 diagnostics 中出现。
2. **`fixtures/ghub-lua/cases.json` → `GhubLuaFixtureCase`**：
   - `expectCandidates` 对 `outcome.candidates` 的 `candidateKey` 集合做**精确相等匹配**（数量相等、无多余候选、无缺失候选，遍历顺序按 `candidateKey` 排序后比较或按键查找）。对期望项逐字段断言非 `None` 项：`triggerMouseButton`（比对 `trigger_hint.mouse_button`）、`triggerEvent`（比对 `trigger_hint.event`）、`playbackMode`（比对 `default_binding_suggestion.mode`）、`suggestBlockOriginal`、`programIrSnapshot`（规则同 `irSnapshot`）、`irNodeTypesContain`（树中存在 `node.kind_str() == tag`）、`diagnosticCodesContain`（候选 `diagnostics` 中出现这些 code）、`warningsContain`、`expectErrorCodes`（候选 `diagnostics` 中含对应 `Severity::Error` code，即该候选 blocked）、`downgradeNotesContain`（候选 `downgrade_notes` 包含子串或精确匹配项）、`suggestedFixKindsContain`（候选 `diagnostics` 的 `suggested_fix.kind` 包含对应枚举值）。
   - 含 `expectErrorCodes` 的 blocked 候选**默认校验不允许导入**：可顺带验证其 `has_errors()` 为 true。
   - `expectGlobalErrors`：这些 code 必须在 `outcome.diagnostics` 中以 `Severity::Error` 出现（分支级错误不放进这里，用 `expectErrorCodes`）。`expectSkippedBranches`：断言 `skipped_branches` 包含这些 `candidateKey`。
3. **`fixtures/engine/scenarios.json` → `EngineScenario`**：见 7.4 节执行语义。Agent C 在 `engine` 测试中写循环读取该 JSON 调用 `run_fixture_scenario`，断言全部 Ok（失败打印 `id`）。
4. **`fixtures/config/`**：
   - `v1-valid.json`：`AppConfig` 完整有效（已通过 `core-types` 集成测试 `validate(true)`）。
   - `corrupt-truncated.json`：截断损坏 JSON（不可反序列化，供 `.bak` 恢复测试）。
   - `future-schema.json`：`schemaVersion = 99`，`validate` 报 `CONFIG_VERSION_TOO_NEW`，`profile-store` 拒绝覆盖。
   - Agent E 可在此目录补充更多 Schema 测试文件。

---

## 10. 预批准依赖版本表（阶段 0 锁定）

已在 `Cargo.lock` / `pnpm-lock.yaml` 中锁定。Rust 工具链锁定 **1.101.0**（`rust-toolchain.toml`）。

- 基础：`serde 1.0.230`（features `derive`，`core-types` 另加 `rc`）、`serde_json 1.0.157`、`schemars 1.2.3`（`default-features=false, features=["derive","std"]`）、`sha2 0.11.3`、`encoding_rs 0.8.44`。
- 解析：`full_moon 3.2.0`（`default-features = false`，**不加** `lua52`/`luau`）。
- 平台/并发：`windows 0.101.0`、`arc-swap 1.9.5`、`crossbeam-channel 0.5.17`（注意 crate 导入名为 `arc_swap`）。
- 存储/测试：`uuid 1.30.0`（`v4`, `v7`, `serde`）、`tempfile 3.27.0`（dev）、`proptest 1.12.0`（dev；如 Agent C 需要跑场景 JSON 解析也可加 `serde_json` dev-dep）。
- 日志/桌面壳（阶段 2 按需引入）：`tracing 0.1.45`、`tracing-appender 0.2.6`、`tauri 2.13.1`（features `tray-icon`, `image-png`, `image-ico`）、`tauri-build 2.8.1`、`tauri-plugin-dialog 2.9.0`。
- 前端（`apps/desktop/package.json` 已精确锁版本）：`vue 3.5.48`、`pinia 3.0.4`、`vue-router 4.6.5`、`naive-ui 2.45.3`（**PRD 6.1 组件库已选定 Naive UI 并锁定版本，禁止再引入 Element Plus 或第二套组件库**）、`@tauri-apps/api 2.13.0`、`@tauri-apps/plugin-dialog 2.9.0`、`vite 7.3.8`、`@vitejs/plugin-vue 6.1.2`、`typescript 5.9.3`、`vue-tsc 3.4.5`、`@tauri-apps/cli 2.13.1`；根 devDependency `json-schema-to-typescript 17.0.2`。

---

## 11. 本地验证命令（在本机 Windows 环境实测通过）

由于本机 MSVC 装在 `D:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools`，且执行环境禁用 `cmd /c`，PowerShell 下统一通过仓库自带脚本运行 cargo（自动导入 `Microsoft.VisualStudio.DevShell` 并加 `%USERPROFILE%\.cargo\bin` 到 PATH）：

```powershell
$root = "d:\学习文件夹\hong\macrobridge"
$cv = "$root\scripts\cargo-msvc.ps1"

# Rust 格式化（提交纪律要求 check 通过）
powershell -NoProfile -ExecutionPolicy Bypass -File $cv fmt --all -- --check
# Clippy 零警告
powershell -NoProfile -ExecutionPolicy Bypass -File $cv clippy --workspace --all-targets -- -D warnings
# 全量测试（运行前先确保前端 dist 已构建，tauri-build 需要 frontendDist）
powershell -NoProfile -ExecutionPolicy Bypass -File $cv test --workspace

# 前端与契约一致性
Set-Location $root
pnpm install
pnpm api:check
pnpm --dir apps/desktop typecheck
pnpm --dir apps/desktop lint
pnpm --dir apps/desktop build
```

> 若 Agent 新增了 `core-types` 类型但未经审批直接跑 `pnpm api:check`，脚本会报错提示 `api.ts` 与 Rust 不一致——这正是阶段 0 设立的冻结保护机制（PRD 16.1 / 21.1）。
