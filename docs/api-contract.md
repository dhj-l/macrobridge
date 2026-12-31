# MacroBridge 冻结契约与接口规范（阶段 0 修订基线 / 阶段 1 执行依据）

- **状态**：已冻结（仅总指挥 Agent 有权按冻结规则批准变更；含 ADR 0003 阶段 0 契约修订补丁与 ADR 0004 阶段 2 集成说明）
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
| A（XMBC） | `crates/source-xmbc`、`fixtures/xmbc` | `ADAPTER_ID`/`ADAPTER_VERSION` 常量、`check_input_size`、12 条种子 Fixture（原 6 条保留 + 契约补丁新增 6 条）与已官方核验的 `official-tags.md` |
| B（Lua） | `crates/source-ghub-lua`、`fixtures/ghub-lua` | 锁定 `full_moon` 3.2.0（无 `lua52+` feature）、已验证的 `parse_lua51_ast`、`span_from_positions`、4 条种子 Fixture |
| C（引擎） | `crates/engine`、`fixtures/engine` | `pub mod test_support`（`MockClock`、`MockInputSink` 完整可用，**保留这些公开导出**）、2 条种子场景 |
| D（Win 平台） | `crates/win-platform` | `coord`（PRD 9.8 公式）、`routing`（`RoutingSnapshotHolder`）、`channels`（普通/Release 双队列与容量常量）、`win32_info`（`INPUT` 40B 校验） |
| E（存储） | `crates/profile-store`、`fixtures/config`（**阶段 0 补充归属**） | 文件名常量、`ensure_supported_schema_version`、`new_entity_id`、原子改名说明 |
| F（前端） | `apps/desktop/src/`（**但 `src/types/api.ts` 除外，它属于冻结契约**） | `src/types/api.ts`、`src/api/`（`invoke`/`listen`、Tauri 传输、全命令穷举 Mock） |
| 集成 Agent（阶段 2） | `crates/app-service`、`apps/desktop/src-tauri` | 最小骨架、`backend_contract_info` |

`scripts/`、`.github/`、`docs/`（除 Agent A 在 `fixtures/xmbc/official-tags.md` 末尾追加实现对应表外，所有 `docs/` 文件）由总指挥维护，子 Agent 不得自行改动脚本、CI 或文档；`crates/app-service` 与 `apps/desktop/src-tauri` 属于阶段 2 集成范围，阶段 1 子 Agent **禁止改动**。

#### 阶段 1 共享工作区并行纪律（强制执行，违反即判越界退回）

1. **Git 写操作全面禁止**：所有子 Agent 在共享工作区内**严禁执行任何 `git` 写命令**（包括但不限于 `git add`、`git commit`、`git checkout`、`git switch`、`git reset`、`git restore`、`git stash`、`git clean`、分支创建/切换、`git checkout -- <file>`）。只允许只读命令（`git status`、`git diff`、`git log`）。总指挥会在验收时用 `git diff --name-only <基线commit>` 逐文件核对所有权，发现越界直接退回并责令整改。
2. **冻结文件与目录禁改**：未经总指挥书面批准，不得修改 `crates/core-types/`、`apps/desktop/src/types/api.ts`、`apps/desktop/package.json`、根 `Cargo.toml`、根 `package.json`、`pnpm-lock.yaml`、`scripts/`、`docs/`、`fixtures/` 下不属于自己的子目录，以及其他 Agent 的 crate 目录。
   - `Cargo.lock` 由 cargo 在构建时自动维护（因为所需外部 crate 版本已在根 `[workspace.dependencies]` 与 `Cargo.lock` 锁定，新增 `xxx.workspace = true` 引用只会更新本包依赖列表），**禁止手工编辑或还原 `Cargo.lock`**。
   - 依赖只能使用根 `Cargo.toml` `[workspace.dependencies]` 已有条目（`xxx.workspace = true`）与 api-contract 第 10 节《预批准依赖版本表》中已列版本；若确需未列入根表的依赖，**先停下来在最终汇报中向总指挥申请**，不得私自加版本号或改根 `Cargo.toml`。预计阶段 1 各 Agent 用现有版本池已足够（`core-types`、`serde`、`serde_json`、`schemars`、`proptest`、`full_moon`、`arc-swap`、`crossbeam-channel`、`windows`、`uuid`、`tempfile`、`encoding_rs` 均已在根表）。
3. **包级命令隔离**（禁止全局格式化/全工作区构建干扰并行 Agent）：
   - **严禁 `cargo fmt --all`**（会格式化其他 Agent 正在编写的文件）。只格式化本 crate：
     `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-msvc.ps1 fmt -p <自己的package名> -- --check`
     （如需自动格式化本 crate，用 `fmt -p <自己的package名>` 不带 `--check`）。
   - **严禁运行 `cargo test --workspace` / `cargo clippy --workspace`**（其他 Agent 半成品编译失败会误伤你）。只跑本 crate：
     - 测试：`powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-msvc.ps1 test -p <自己的package名>`
     - Clippy（必须零警告）：`powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-msvc.ps1 clippy -p <自己的package名> --all-targets -- -D warnings`
     - 统计测试项数量：`powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-msvc.ps1 test -p <自己的package名> -- --list`（按 `: test` 结尾行计数）。
   - cargo 在共享 `target/` 与 `.cargo` 锁上会自动串行等待文件锁，属于正常现象；**不要设置 `CARGO_TARGET_DIR` 绕过锁**，不要杀 cargo/rustc 进程，不要并发开多个 cargo 命令轰炸。
   - Agent F 前端自测：`pnpm --dir apps/desktop typecheck`、`pnpm --dir apps/desktop lint`、`pnpm --dir apps/desktop build`（不要改 `package.json` 脚本，不要跑 `pnpm add`）。可用 Node 24 原生 TS 支持（直接 `node xxx.ts`）在系统临时目录（如 `$env:TEMP`）编写临时测试脚本驱动 Pinia store 纯逻辑 / Mock transport 验证交互，**临时脚本用完删除、不要留在仓库目录里**。
4. **如实报告**：在最终汇报中写明：改动的文件清单（须 100% 在独占目录内）、`--list` 实测测试项总数（不得用单个 `#[test]` 里 for 循环 100 次冒充 100 个测试项）、Fixture 用例数、未覆盖风险/留给真机 UAT 的项目。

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

### 2.2 取消约定（PRD 16.1 + ADR 0003 共享取消注册表）

- `parse_source` 支持在 `options.requestId` 传入调用方生成的 UUID；前端取消时调用 `cancel_request`（`{ requestId }`）。
- **唯一共享事实源**：`core_types::cancel` 模块（已 re-export 到 `core_types` 根，见 6.3 节 API 列表）。`app-service`、`source-xmbc`（Agent A）、`source-ghub-lua`（Agent B）**必须全部使用这套函数**，不得各自维护私有 `Mutex<HashSet>`，否则跨模块取消会失效。
- 完整协议时序：
  1. `cancel_request` 命令（`app-service` 调用）→ `core_types::request_parse_cancel(&request_id)`（幂等登记到全局注册表）。
  2. 前端调用 `parse_source` 并带 `options.requestId = Some(id)` 时，`app-service` 在 `spawn_blocking` 工作线程闭包**第一行**创建 `let _guard = core_types::CancelFlagGuard::new(options.request_id.clone());`（注意 Guard 构造**不会**清除已存在的标记，因此“先 `cancel_request` 预取消、再发起同 `requestId` 的 `parse_source`”会立即命中取消）。
  3. Agent A/B 适配器 `parse(&self, input, options)` 在**开始解析时**、**每个候选/分支之间**以及**长循环内**（如 AST 求值步每 128/256 步、XMBC 标签/字符扫描每 1024 字符或每个标签边界）检查：
     `if let Some(id) = options.request_id.as_deref() { if core_types::is_parse_cancelled(id) { return core_types::cancelled_outcome(self.id(), self.version()); } }`。
     取消结果固定为：`candidates` 为空数组，`diagnostics` 含 `Severity::Error`、`code = "REQUEST_CANCELLED"`（可直接用 `core_types::cancelled_outcome` 生成），`skipped_branches` 为空。
  4. `app-service` 拿到 `outcome` 后：若 `core_types::is_cancelled_outcome(&outcome)`（即 `diagnostics` 中含 `REQUEST_CANCELLED` 的 Error）为 true，返回 `Err(core_types::ApiError::from_diagnostics(outcome.diagnostics))`（其 `code` 即为 `"REQUEST_CANCELLED"`，`details.diagnostics` 带完整诊断）；前端收到 `REQUEST_CANCELLED` 时静默处理或轻提示“已取消”，不弹红色错误框。
  5. 闭包退出（正常返回或 panic unwind）时 `_guard` 自动 Drop 并调用 `clear_parse_cancel(id)` 清理标记，防止全局集合泄漏或污染同 `requestId` 的下一次请求。
- 前端 Mock（`apps/desktop/src/api/mock.ts`）已支持 `cancel_request` 后下次带同 `requestId` 调用返回 `REQUEST_CANCELLED`。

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

- **Mock 契约一致性（ADR 0003 已由总指挥同步修改，后续 Agent F 修改时不得回退）**：
  1. `list_profiles` / `delete_profile` / `reorder_profiles` 返回的 `masterEnabled` 一律取 `effectiveMaster()`（运行时状态），与 `get_engine_status().masterEnabled` 一致。
  2. `makeLuaMockOutcome(text, options)` 支持局部受阻与 SuggestedFix 联调：源文本含 `IsMouseButtonPressed` 且未应用 `extract_loop_body_as_hold_repeat` fix 时，`pressed:4` 候选为**空 `program`（`steps: []`）、`previewSteps: []`、`estimatedLeafActions: 0`、`xmbcPreview.exportable: false`**，`diagnostics` 含 Error `LUA_DYNAMIC_LOOP_UNSUPPORTED` 与 `suggestedFix`，全局仅含一条 Warning `LUA_PARTIAL_BRANCH_BLOCKED`；当用户点击降级按钮把 `appliedFixes` 传回重新解析时，`pressed:4` 转为 `holdRepeat` 正常候选并带固定 `downgradeNotes`。
  3. 前端判断候选是否可勾选/导入统一看 `candidate.diagnostics.some(d => d.severity === "error")`，**不要只看全局 `outcome.diagnostics`**（部分分支受阻时全局只有 Warning，受阻分支在候选级 `diagnostics` 里含 Error）。

---

## 4. Tauri Command 清单（§4.1–4.5 主表 44 个命令 + §4.6 增补索引 16 个命令，共 60 个）

> 说明：阶段 2 增补 2 个幂等命令 `set_key_flash_enabled`（鼠标按键位置实时高亮开关）与 `set_mouse_identification_mode`（方案页按键识别模式开关）；`EngineStatusDto` 追加 `uiAccess: boolean`（默认 false，真实 `TokenUIAccess` 检测值）。其余 42 个命令签名保持冻结不变。
>
> 计数口径：§4.1–4.5 主表共 **44** 个命令（阶段 0 冻结 42 个 + 上述阶段 2 增补 2 个）；其余 **16** 个均为后续阶段增补的命令（阶段 1 自动切方案 3 个、阶段 2 XMBC 配置导入 2 个、阶段 3 按键录制器 4 个、阶段 4 按住临时层 3 个、V1.2 受控外部程序启动授权 4 个），其契约细节记录在 §7.7 对应增补小节，命令名索引见 §4.6。合计 44 + 16 = 60 个，与 `src/types/api.ts` 的 `CommandContractMap` 及 `src-tauri/src/lib.rs` 的 `generate_handler!` 清单一一对应。

以下参数键名与 `src/types/api.ts` 的 `CommandContractMap` 一一对应（`api.ts` 为准）。

### 4.1 适配器与解析

| Command | `args` 类型/键名 | 返回（TS `result`） | 规则与错误码 |
|---|---|---|---|
| `list_adapters` | `{}` | `AdapterInfo[]` | 返回 `xmbc.simkeys`（`.txt`）与 `ghub.lua.static`（`.lua`, `.txt`） |
| `detect_source` | `{ input: SourceInput }` | `DetectionDto[]` | 纯特征检测，开销极低；`recommended` 由后端按 PRD 14.2（最高分 ≥60 且领先 ≥25）通过 `core_types::choose_auto_adapter_id` 计算，最多 1 个为 `true` |
| `parse_source` | `{ input: SourceInput; adapterId?: string; options: ParseOptions }` | `ParseOutcome`（别名 `ParseOutcomeDto`） | 纯预览不持久化不运行。`adapterId` 显式给出时校验为内置适配器 id（否则报 `ADAPTER_UNKNOWN`）并调用该适配器 `parse`；`adapterId` 缺省/`null` 时用 `choose_auto_adapter_id` 自动预选：有胜者则调用该适配器 `parse`，无胜者则**不盲目执行解析**，返回 `candidates: []`、`adapterId` 填置信度最高候选适配器的 id（若无任何候选则空字符串，供 UI 预填下拉框参考）、`diagnostics` 含一条 `Severity::Info`（code `ADAPTER_SELECTION_REQUIRED`）提示用户手动选择适配器后重试。若适配器返回取消结果（`is_cancelled_outcome` 为 true）则转为 reject `ApiError { code: "REQUEST_CANCELLED", ... }`（见 2.2） |

### 4.2 宏库

| Command | `args` 键名与类型 | 返回 | 规则与错误码 |
|---|---|---|---|
| `list_macros` | `{}` | `MacroSummaryDto[]` | 含 `referenceCount`（被绑定引用次数）、`nodeCount`（IR 节点总数，含容器） |
| `get_macro` | `{ id: string }` | `MacroDetailDto` | 不存在报 `MACRO_NOT_FOUND`；含 `referencingProfileNames` |
| `save_macro_candidate` | `{ req: SaveCandidateRequest }`（字段 `input`, `adapterId`, `options`, `item: { candidateKey, name? }`） | `MacroDetailDto` | 后端重新解析源文本定位 `candidateKey`，拒绝含 Error 候选（`CANDIDATE_BLOCKED`），跑 `ProgramValidator`，事务写入存储并生成 `OriginMetadata`（`sourceHash` 用 `core_types::hashing::source_sha256_hex`）。含 `launch_app` 节点时必须已通过外部程序启动显式授权（总开关开启且全部路径在允许列表），否则返回 `EXTERNAL_LAUNCH_NOT_AUTHORIZED`。**不绑定、不运行**。 |
| `save_macro_candidates`（阶段 0 补充批量命令，见 ADR 0002） | `{ req: SaveCandidatesRequest }`（字段 `input`, `adapterId`, `options`, `items: [{ candidateKey, name? }]`） | `MacroDetailDto[]` | 多选事务性导入：**全部**候选存在且无 Error 才提交，否则全部回滚报错（单条失败不导入一半）。空 `items` 报 `CONFIG_SCHEMA_INVALID`。含 `launch_app` 且未授权时返回 `EXTERNAL_LAUNCH_NOT_AUTHORIZED`。 |
| `apply_macro_ir_draft` | `{ id: string, draftIr: unknown }` | `MacroDetailDto` | 用 `IrProgram::from_json_value(draftIr)` 解析（未知节点报 `IR_UNKNOWN_NODE_TYPE`，结构非法报 `IR_VALIDATION_FAILED`）+ `ProgramValidator` 校验；含 `launch_app` 时还须满足外部程序启动授权（否则 `EXTERNAL_LAUNCH_NOT_AUTHORIZED`）；通过后 `revision += 1`、持久化并原子更新引擎路由；失败保留旧 `revision` 与运行时快照 |
| `recompile_macro_from_xmbc` | `{ id: string, source: string }` | `MacroDetailDto` | 用 `xmbc.simkeys` 重编译 `source`，成功后原子替换 IR、`sourceText` 并 `revision += 1`（更新宏库后所有引用它的方案共享新宏本体，见 PRD 12.2） |
| `duplicate_macro` | `{ id: string, newName?: string }` | `MacroDetailDto` | 克隆宏本体为新 UUID（独立宏副本，PRD 12.2），初始 `revision = 1` |
| `rename_macro` | `{ id: string, name: string }` | `MacroDetailDto` | 名称非空，长度 ≤ 128 字符 |
| `delete_macro` | `{ id: string, unbindReferences?: boolean }`（默认 `false`） | `null`（Rust `()`） | 有引用且 `unbindReferences=false` 时报 `MACRO_IN_USE`，`details` 带 `references` 列表；`unbindReferences=true` 时调用 `AppConfig::remove_macro_references` 清理绑定并删除宏，原子保存后热更新路由 |
| `export_macro_xmbc` | `{ id: string }` | `ExportXmbcDto` | 调 `source_xmbc::export_xmbc(&m.program)`；不可导出时 `ok=false` 并列出具体节点路径与原因，**绝不截断循环导出一半** |

### 4.3 方案与绑定

| Command | `args` 键名与类型 | 返回 | 规则与错误码 |
|---|---|---|---|
| `list_profiles` | `{}` | `ProfilesStateDto` | `{ profiles, activeProfileId, masterEnabled }`；**`masterEnabled` 必须是引擎运行时 `master_enabled`**（与 `get_engine_status` 的 `masterEnabled` 完全一致，由 `app-service` 读取引擎 `runtime_stats().master_enabled` 填充），**不是持久化 `AppConfig.masterEnabled`**（持久化默认 true，启动运行时默认 false）。`delete_profile` / `reorder_profiles` 返回的 `ProfilesStateDto` 同理 |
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
| `get_engine_status` | `{}` | `EngineStatusDto` | 顶栏徽章完整数据（钩子状态、是否管理员、`uiAccess` 真实 UIAccess 令牌状态、急停、运行态、限流统计等） |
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
| `restart_as_admin` | `{}` | `null` | **顺序严格（ADR 0004，替代旧文案）**：① 在工作线程（绝不卡主线程）先调 `restart_process_as_admin`（内部 `ShellExecuteW("runas")` 阻塞到用户处理 UAC）→ ② 若返回 `UAC_CANCELLED` 或其他失败，旧实例**保持原状态继续运行**并返回对应错误码给 UI → ③ 仅当返回 `Ok(())` 后，先在 `spawn_blocking` 后台工作线程完成 `service.shutdown()`（停宏释放账本、停钩子/注销控制热键），再通过 `run_on_main_thread` 在主线程仅释放单实例命名 Mutex（主线程 `thread_local` 保存 `SingleInstanceGuard`）、置 `allow_exit` 并退出旧进程（`app.exit(0)`）；任何路径均不在主线程同步执行 `service.shutdown()`，`RunEvent::Exit` 只做非阻塞兜底。新实例启动抢同一 Mutex 时按 50ms 短间隔最多重试 1.5 秒吸收交接窗口，超时仍被占用才提示已有实例并退出。 |
| `export_config_bundle` | `{ path: string }` | `null` | 路径来自前端 `@tauri-apps/plugin-dialog` 的 `save` 对话框。导出 `ConfigBundle`（`exportFormat="macrobridge.bundle"`, `exportVersion=1`），文件大小控制在 5 MiB 内目标 |
| `preview_import_bundle` | `{ path: string }` | `ImportPreviewDto` | 后台读取 + 解析 + Schema/引用校验，**已验证快照缓存在后端内存**并以新生成的 `previewToken`（UUID）索引；过期/数量上限后淘汰最旧缓存 |
| `commit_import_bundle` | `{ previewToken: string, resolution: ImportResolutionDto }` | `null` | **只导入后端缓存中 `previewToken` 对应的快照，绝不重新读磁盘文件**（PRD 16.2 防文件替换攻击）。Token 不存在/已消费报 `IMPORT_PREVIEW_NOT_FOUND`。默认 `regenerateIds=true` 生成新 ID 合并为“导入的方案”，**不自动切换激活、不自动运行**（除非 `resolution.switchToImportedProfile=true`） |
| `start_input_self_test` | `{}` | `null` | 开启离散自检事件推送（只发按键/鼠标键 down/up，不发鼠标移动） |
| `stop_input_self_test` | `{}` | `null` | 停止自检推送 |
| `test_simulate_mouse_action` | `{ buttonNumber: number }` | `null` | **仅自检会话处于开启状态且主窗口前台可见时允许**，否则返回 `CONFIG_SCHEMA_INVALID`（说明需先开启自检）。`buttonNumber` 为 **G HUB 动作编号 1..=5**（经 `ghubActionButtonMap` 映射），模拟一次 `PressAndRelease` 单击（含 `clickHoldMs` 间隔后松开，绝不只按不放） |
| `cancel_request`（PRD 16.1 明确提及） | `{ requestId: string }` | `null` | 置取消标记（幂等） |
| `set_key_flash_enabled`（阶段 2 增补） | `{ enabled: boolean }` | `null` | 幂等开启/关闭 `engine://key-flash` 鼠标按键位置高亮推送（旁路观察）：只切换独立 `key_flash_active` 标志并按并集同步钩子离散事件开关；绝不改 `self_test_active`、不取消自检模拟会话、不发引擎控制命令、不动宏总开关、不写配置持久化；仅状态变化时记一条 Info 日志 |
| `set_mouse_identification_mode`（阶段 2 增补，第 44 个命令） | `{ enabled: boolean }` | `null` | 方案页「按键识别模式」：开启后右键 / 中键 / X1 / X2 只识别并高亮（`engine://key-flash`），屏蔽系统默认行为；左键永不屏蔽。**权威前台门控（ADR 0008，2026-12-31 契约收紧）**：系统级前台判定为主窗口 `is_visible && !is_minimized` 且 `GetForegroundWindow` 非空、`GetWindowThreadProcessId` PID == 当前进程 PID、`GetAncestor(fg, GA_ROOT)` 等于主窗口根句柄（不使用 Tao `is_focused()`，同进程 toast/浮层根句柄不同不算主窗口前台）。仅当系统前台检查通过时 `enabled=true` 才置位/刷新心跳；检查不通过时返回 Error `IDENT_FOREGROUND_NOT_ACTIVE`（message `主窗口未处于系统前台，已保持默认鼠标行为`），不置位、不延心跳，若此前激活则立即强制关闭（消除假开启；`enabled=false` 始终幂等返回 `Ok`）。最小化、隐藏到托盘、`CloseRequested` 立即强制关闭（50ms 前台观察线程同样用系统级检查）；壳层 `Focused(false)` 改为后台延迟 100ms 复核系统前台、确认已离开主窗口才关闭（期间重新获得前台/代次失效则取消），日志含“主窗口失去前台”。前端 `setEnabled(true)` 抛错或返回未生效结果时保持 `active=false` 并同步控制器 `userEnabled=false`、停止心跳并显示明确原因。识别消费的 Down 只投 `self_test_tx` 不投引擎；物理 Up 仍投 `self_test_tx` 并额外投引擎 `release_tx`（满则兜底 `normal_tx`）供清理物理状态/取消 holdRepeat，绝不触发新宏。切换独立 `identification_active` 标志并在同一 `sync_lock` 内同步 `hook.set_self_test_enabled(panel \|\| flash \|\| ident)` 与 `hook.set_mouse_identification_enabled(ident)`；前端仅在本窗口前台且停留方案页时保持 5 秒心跳，失焦/隐藏立即停止且不复活外部自动关闭。超过 20 秒未续期由监控线程自动关闭并写 Warning；`enabled=false`、急停、`set_master_enabled`、方案切换成功、热键切方案、隐藏托盘/退出均强制关闭并 `clear_suppression()`；绝不阻塞等待引擎线程，仅状态翻转时写一条 Info 日志 |

### 4.6 增补命令索引（16 个）

以下 16 个命令不在 §4.1–4.5 主表内（主表 44 个 + 本索引 16 个 = 全部 60 个）；完整契约、错误码与语义以 §7.7 对应增补小节及 §8 错误码总表为准，参数键名与返回类型以 `src/types/api.ts` 的 `CommandContractMap` 为准。

| Command | 阶段与简要用途 | `args` → 返回 | 文档位置 |
|---|---|---|---|
| `get_auto_switch_status` | 阶段 1（V1.1-2）按应用自动切换：查询启用状态、手动锁定剩余秒、当前前台进程、命中方案与上次切换时间 | `{}` → `AutoSwitchStatusDto` | §7.7「阶段 1 增补：按应用自动切换方案（V1.1-2）」第 1 条 |
| `unlock_auto_switch` | 阶段 1：立即解除手动锁定并同步重新评估，命中则切换 | `{}` → `AutoSwitchStatusDto` | §7.7「阶段 1 增补：按应用自动切换方案（V1.1-2）」第 2 条 |
| `update_profile_auto_switch_rule` | 阶段 1：保存方案的自动切换规则（进程名/通配模式与排除路径子串） | `{ profileId, rule }` → `Profile` | §7.7「阶段 1 增补：按应用自动切换方案（V1.1-2）」第 3 条 |
| `preview_xmbc_config_file` | 阶段 2（V1.1-1）XMBC 配置导入：只读预览 `XMBCSettings.xml`（不修改配置、不运行宏），返回一次性 `previewToken` | `{ path }` → `XmbcConfigPreviewDto` | §7.7「阶段 2 增补：XMBC 完整配置文件导入（V1.1-1）」 |
| `commit_xmbc_config_import` | 阶段 2：凭一次性 `previewToken` 事务提交导入（只消费后端缓存快照、不重读磁盘，成功失败均消费 token） | `{ previewToken, selections? }` → `XmbcConfigCommitResultDto` | §7.7「阶段 2 增补：XMBC 完整配置文件导入（V1.1-1）」 |
| `start_recording` | 阶段 3（V1.1-4）按键录制器：开始录制，调用返回即进入 3 秒可取消倒计时 | `{ options? }` → `RecordingStateDto` | §7.7「阶段 3 增补：按键录制器（V1.1-4）」 |
| `stop_recording` | 阶段 3：停止录制并返回摘要（倒计时中停止视为取消倒计时，不产生可保存结果） | `{}` → `RecordingSummaryDto` | §7.7「阶段 3 增补：按键录制器（V1.1-4）」 |
| `get_recording_state` | 阶段 3：查询录制状态（`idle` / `countingDown` / `recording` / `stopped`、倒计时剩余、停止热键、忽略统计与警告） | `{}` → `RecordingStateDto` | §7.7「阶段 3 增补：按键录制器（V1.1-4）」 |
| `save_recorded_macro` | 阶段 3：把已停止的录制结果保存为新宏（倒计时/录制中/空录制/空名称报 `CONFIG_SCHEMA_INVALID`） | `{ name }` → `MacroDetailDto` | §7.7「阶段 3 增补：按键录制器（V1.1-4）」 |
| `create_profile_layer` | 阶段 4（V1.1-4）按住临时层 / Fn 层：新建临时层（`holdTrigger` 仅允许中键/X1/X2） | `{ profileId, name, holdTrigger }` → `Profile` | §7.7「阶段 4 增补：按住临时层 / Fn 层（V1.1-4）」 |
| `update_profile_layer` | 阶段 4：更新临时层名称/触发键（不改变层 id 与层内绑定） | `{ profileId, layerId, name, holdTrigger }` → `Profile` | §7.7「阶段 4 增补：按住临时层 / Fn 层（V1.1-4）」 |
| `delete_profile_layer` | 阶段 4：删除临时层（层 id 不存在报 `LAYER_NOT_FOUND`） | `{ profileId, layerId }` → `Profile` | §7.7「阶段 4 增补：按住临时层 / Fn 层（V1.1-4）」 |
| `prepare_external_launch_authorization` | V1.2（ADR 0010）外部程序启动：校验路径并返回规范化路径与两步确认信息（不落盘） | `{ path }` → `ExternalLaunchAuthorizationPreviewDto` | §7.7「V1.2 增补：受控外部程序启动」 |
| `authorize_external_launch` | V1.2：显式授权一个已校验的绝对 `.exe` 路径（加入允许列表并持久化，不自动开启总开关） | `{ path }` → `AppSettings` | 同上 |
| `revoke_external_launch` | V1.2：撤销允许列表中的路径（规范化路径大小写不敏感，幂等） | `{ path }` → `AppSettings` | 同上 |
| `set_external_launch_enabled` | V1.2：切换外部程序启动总开关并持久化（默认关闭） | `{ enabled }` → `AppSettings` | 同上 |

> 备注：阶段 4 未新增其他命令名，仅给主表已有的 `upsert_binding` / `remove_binding` 追加可选 `layerId?` 参数（见 §4.3）；阶段 5（开机自启接线与性能基准）命令数量不变，仍为 56 个；V1.2 新增 4 个外部程序启动授权命令后总计 **60** 个。

---

## 5. 推送事件（原 5 个冻结 + 阶段 2 增补 `engine://key-flash`）

| 事件名常量 | 字符串字面量 | TS 负载类型 | 节流与触发条件（PRD 16.3） |
|---|---|---|---|
| `EVENT_ENGINE_STATUS` | `"engine://status"` | `EngineStatusDto` | 总开关、急停状态、钩子状态、权限、激活方案 ID 变化时推送 |
| `EVENT_PROFILE_CHANGED` | `"engine://profile-changed"` | `ProfileChangedEvent` `{ profileId, name, generation, source }` | 切换完成时推送一次；`source` ∈ `"hotkey" | "tray" | "ui" | "startup"` |
| `EVENT_TASKS_CHANGED` | `"engine://tasks-changed"` | `TasksChangedEvent` `{ tasks, activeCount, maxConcurrentTasks }` | 任务开始/结束标 dirty，合并后**最多 10Hz** 推送聚合快照；严禁每次点击或每个 IR 步骤发 event |
| `EVENT_LOGS` | `"engine://logs"` | `LogsBatchEvent` `{ entries: LogEntryDto[] }` | 最多每 **200ms** 或累计 **50 条**推送一批；磁盘日志由 tracing appender 独立落盘 |
| `EVENT_SELF_TEST` | `"engine://self-test"` | `SelfTestEvent` | 仅自检会话激活期间推送离散事件，**绝不包含鼠标移动** |
| `EVENT_KEY_FLASH`（阶段 2 增补） | `"engine://key-flash"` | `SelfTestEvent`（复用负载） | 仅 `set_key_flash_enabled(true)` 期间推送**非注入物理鼠标按下/松开**事件（低延迟立即发送，不套用自检 50ms 合批）；滚轮、键盘、鼠标移动、`is_self_injected` 与第三方 `is_injected` 事件一律不推送 |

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

- `IrProgram { ir_version: u32, root: IrNode }`（JSON：`{"irVersion":1,"root":...}`）；`IrProgram::launch_app_paths()` / `launch_app_nodes()` 收集 `launch_app` 路径与节点位置。
  - 严格反序列化入口：`IrProgram::from_json_value(value) -> Result<IrProgram, Diagnostic>` 与 `from_json_str(&str)`（未知 `type` 必定报 `IR_UNKNOWN_NODE_TYPE` 并带 `nodePath`）。
  - 树路径操作：`node_at_path(path)`、`replace_at_path(path, node)`、`insert_after_at_path(path, node)`、`remove_at_path(path)`、`move_at_path(path, ±1)`。
  - **路径格式**：根节点路径为 `""`；`root` 为 `sequence` 时，其第 0 个子节点路径为 `"0"`，第 2 个子节点下第 1 个子节点为 `"2.0"`（非 Sequence 根也遵守同一规则：`""` 为根，根容器的子项从 `"0"` 开始）。
- `IrNode` 17 种 `type` 精确字符串：`sequence`、`launch_app`（V1.2 增量：`{ path: String, style: LaunchStyle }`，`style ∈ "normal" | "hidden" | "maximized" | "minimized" | "noActivate"`；`irVersion` 保持 1，旧版本加载含 `launch_app` 的配置返回 `IR_UNKNOWN_NODE_TYPE` 明确报错）、`key_down`、`key_up`、`key_tap`、`type_text`、`mouse_down`、`mouse_up`、`mouse_click`、`mouse_move_relative`、`mouse_move_absolute`、`mouse_wheel_vertical`、`mouse_wheel_horizontal`、`delay_ms`、`random_delay_ms`、`repeat_times`、`release_modifiers`。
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
| `KeyRef` | 必须可经 `keys::resolve_key_ref` 解析（VK `1..=254`；**扫描码 `1..=255` 任意值，不要求命中键名表（ADR 0003）**；`named` 在键名表中） | `IR_VALIDATION_FAILED` |
| `launch_app.path`（V1.2 ADR 0010） | 带盘符本地绝对路径（`X://...` 或 `X:/...`），必须以 `.exe` 结尾（大小写不敏感），≤ 1024 字符；禁止相对路径/裸 exe 名、UNC/设备路径（`\\server`/`\\.\`/`\\?\`）、命令行参数、`"`/`{`/`}`/控制字符/换行、`< > \| ? * :`、空路径段与 `.`/`..` 段 | `IR_VALIDATION_FAILED` |

辅助函数：`count_ir_nodes(&program) -> u32`（含容器）、`estimate_leaf_actions(&program) -> u64`（展开后非容器叶子数）。

### 6.2 键表与罗技映射（`core_types::keys` / `core_types::ghub`）

所有适配器与平台层必须使用下列函数，禁止另造冲突键表（XMBC 标签白名单除外——XMBC 标签白名单见 7.3，**不得直接把花括号内文本丢给 `key_info_by_name`**，否则会把未核验的 `{ENTER}`/`{ESC}`/`{LCTRL}` 错误放行）：

- `KeyRef::named(s)` / `key_info_by_name(s)` / `key_info_by_vk(vk)` / `resolve_key_ref(&key) -> Option<ResolvedKey>`（`ResolvedKey { vk, scan_code, extended, canonical_name }`）：
  - `Named`：键名必须在键名表内；`scan_code == 0` 表示扫描码模式下回退 VK（如 `F13..F24`、**`PAUSE`（scan_code=0，VK 0x13，避免 0x45 误触 NUMLOCK）**、**`PRTSCN`（scan_code=0，VK 0x2C，`extended=true`）**，见 ADR 0003）。
  - `VirtualKey`：`code` 合法范围 `1..=254`，扩展位按 `key_info_by_vk`/`is_extended_vk` 判定（VK `0x0D` 默认对应普通 `RETURN` 非扩展，命名 `NUMENTER` 才是扩展）。
  - `ScanCode`（ADR 0003）：`code` 合法范围 **`1..=255` 任意值，不要求命中键名表**；命中表时 `vk`/`canonical_name` 填表中值，**未命中表时返回 `Some(ResolvedKey { vk: 0, scan_code: code, extended, canonical_name: None })`**；`code == 0` 或 `code > 255` 返回 `None`。
- **键盘热键触发器约束（冻结）**：`TriggerSpec::KeyboardHotkey::validate()` 要求 `resolve_key_ref(key)` 为 `Some` **且 `vk != 0`**（`vk == 0` 报 `CONFIG_SCHEMA_INVALID`）；`HotkeyCombo::lookup_key`、`TriggerSpec::equivalence_key`、`TriggerSpec::keyboard_lookup_key` 对 `vk == 0` 一律返回 `None`。`HotkeySettings::validate` 同理要求控制热键 `lookup_key` 非 None 且无裸字母/数字冲突。
- `canonical_named_key_name` 支持别名 `CTRL→LCTRL`、`ALT→LALT`、`SHIFT→LSHIFT`、`WIN→LWIN`、`ENTER→RETURN`、`ESC→ESCAPE` 等（**仅项目内部键名级别**别名，供 `KeyRef::named` 与 Lua 键名等使用；**XMBC 花括号标签白名单仍严格按 7.3 执行，`{ENTER}`/`{ESC}`/`{LCTRL}` 一律拒绝**）。
- `PENDING_MODIFIER_ORDER = ["LCTRL", "LALT", "LSHIFT", "LWIN"]`（XMBC `{CTRL}{SHIFT}...` 按下顺序，松开逆序）。注意：XMBC `{CTRL}` 标签先映射到规范化 `LCTRL`（放入 `pending_modifiers` 集合去重，按下顺序按 `PENDING_MODIFIER_ORDER`），`{RCTRL}` 对应 `RCTRL` 排在 `LCTRL` 之后的确定性顺序（见 7.3）。
- `ascii_char_to_stroke(c: char) -> Option<AsciiStroke { key, shift }>`：通用 ASCII 符号击键参考（注意：XMBC 裸字母 `A`..`Z` 的解析规则按 7.3 执行，不直接用 `ascii_char_to_stroke` 的 `shift` 字段——见 7.3 种子对齐说明）。
- `resolve_ghub_key_name(s) -> Result<KeyRef, Diagnostic>`：`"1"` → 主键区 `"1"`，`"num1"` → 小键盘 `"NUM1"`，`"lshift"` → `LSHIFT` 等；未知报 `LUA_UNKNOWN_KEY_NAME`。
- `resolve_ghub_scancode(code: i64) -> Result<KeyRef, Diagnostic>`：G HUB Lua 整数 Set 1 语义（`30`→`A`，`2`→主键区 `"1"`；`0x100 | code` 表示 E0 扩展键，如 `0x11D`→`RCTRL`，`0x11C`→`NUMENTER`）；其余报 `LUA_UNKNOWN_SCANCODE`（与 `KeyRef::ScanCode` 的任意 1..=255 直通规则区分，ADR 0002/0003）。
- `map_ghub_event_arg_to_trigger_mouse(arg) -> Result<PhysicalMouseButton, Diagnostic>`（1左/2右/3中/4X1/5X2）与 `map_ghub_action_button(n)` / `map_ghub_action_button_with_map(n, Option<&[MacroMouseButton]>) -> Result<MacroMouseButton, Diagnostic>`（1左/2中/3右/4X1/5X2，可用 5 元素覆盖表），两者返回不同类型，越界报 `LUA_BAD_API_ARG`。

### 6.3 诊断、编码、哈希（冷路径共享）

- `Diagnostic::error/warning/info(code, message)` + 链式 `.with_source(source, start_byte, end_byte)` / `.with_span(span).with_excerpt_from_span(source)` / `.with_suggestion(...)` / `.with_fix(SuggestedFix::new(kind))` / `.with_node_path(...)`。
  - `compute_span(source, start_byte, end_byte)`：`start_byte`/`end_byte` 0-based UTF-8 字节半开区间，自动对齐 UTF-8 字符边界；`start_line`/`start_column` 1-based（列按 Unicode 字符计）。`build_source_excerpt` 自动限长 500 字符、上下文前后最多 3 行并加 `…`。
- `encoding::decode_source_bytes(bytes, ansi_fallback: Option<&'static encoding_rs::Encoding>)`：支持 UTF-8 / UTF-8 BOM / UTF-16 LE / UTF-16 BE 严格解码；无 BOM 非 UTF-8 时用传入的 ANSI 编码（Windows 由 `win-platform` 查询 `GetACP()` 映射）解码成功并附 Warning `INPUT_ENCODING_ANSI_FALLBACK`；超 2 MiB 报 `INPUT_TOO_LARGE`；显式 BOM 非法字节报 `INPUT_ENCODING_INVALID`。
  - Agent A/B 在 `parse` 接收的是已解码的 `SourceInput.text`：只需调 `check_source_text_size(&input.text)`（检查 UTF-16 码元 ≤ 2 Mi，超限 `INPUT_TOO_LARGE`）。
- `hashing::source_sha256_hex(text) -> String`：规范化（`\r\n`、`\r` → `\n`，去末尾 `\n`，保留空格）后 SHA-256 小写 hex。

#### 冷路径共享取消注册表（`core_types::cancel`，ADR 0003）

以下符号均已 re-export 到 `core_types` 根命名空间：

- `CancellationRegistry`（线程安全，内部 `Mutex<HashSet<String>>`）：`new()`、`request_cancel(&str)`（幂等）、`is_cancelled(&str) -> bool`、`clear(&str)`、`clear_all()`、`len()`、`is_empty()`。
- 全局单例便捷函数（Agent A/B 在 `parse` 中直接用）：
  - `request_parse_cancel(request_id: &str)`：`cancel_request` 命令登记取消。
  - `is_parse_cancelled(request_id: &str) -> bool`：`parse` 检查点查询。
  - `clear_parse_cancel(request_id: &str)`：清除标记（一般由 `CancelFlagGuard` 自动完成）。
  - `global_cancellation_registry() -> &'static CancellationRegistry`。
- `cancelled_outcome(adapter_id: &str, adapter_version: &str) -> ParseOutcome`：生成 `candidates: []`、`diagnostics` 含一条 Error `REQUEST_CANCELLED` 的标准取消结果。
- `cancelled_diagnostic() -> Diagnostic`、`is_cancelled_outcome(outcome: &ParseOutcome) -> bool`：供 `app-service` 判断并映射为 `ApiError`。
- `CancelFlagGuard`：`CancelFlagGuard::new(Option<String>)`（**不清除已有标记**），Drop 时自动清除对应 `request_id` 标记（正常/异常退出均不泄漏）；`request_id()`、`is_cancelled()`。

### 6.4 Trait 与跨平台/引擎数据结构

- `MacroSourceAdapter: Send + Sync`：`id()`、`display_name()`、`version()`（默认 `"1.0.0"`）、`detect(&SourceInput)`、`parse(&SourceInput, &ParseOptions) -> ParseOutcome`。输入输出类型全部可 serde。取消检查协议见 2.2（使用 `is_parse_cancelled` + `cancelled_outcome`）。
- `InputSink: Send`：`send_batch(&mut self, &[InputAction], SendMeta) -> Result<(), BackendError>`，默认 `capabilities() -> BackendCapabilities`。
  - **键盘发送优先级（冻结，ADR 0003，Agent D 实现 `WinSendInputBackend` 必须严格遵守）**：
    1. `InputAction::KeyDown { key: KeyRef::ScanCode { code, extended } }` 与对应 `KeyUp`：**永远按扫描码发送**，即 `KEYBDINPUT { wVk: 0, wScan: code, dwFlags: KEYEVENTF_SCANCODE | (if *extended { KEYEVENTF_EXTENDEDKEY } else { 0 }) | (if is_up { KEYEVENTF_KEYUP } else { 0 }), ... }`（或等价的 `MapVirtualKey` 不覆盖逻辑——**不得因 `keyboard_mode == VirtualKey` 改成 VK 发送**）。`code` 恒在 `1..=255`（校验器已保证）。
    2. `KeyRef::Named` / `KeyRef::VirtualKey`：先 `resolve_key_ref(key)`，按 `SendMeta.keyboard_mode`：
       - `KeyboardMode::VirtualKey`：按 VK 发送（`wVk = resolved.vk`，`extended = resolved.extended` 时加 `KEYEVENTF_EXTENDEDKEY`）。若 `KeyRef::VirtualKey` 本身 `vk` 不在 `is_extended_vk` 内但 `resolved.extended` 为 true（如 `NUMENTER`），尊重 `resolved.extended`。
       - `KeyboardMode::ScanCode`：`resolved.scan_code > 0` 时用 `KEYEVENTF_SCANCODE` + `wScan = resolved.scan_code` + `resolved.extended` 扩展位；`resolved.scan_code == 0`（如 `F13..F24`、`PAUSE`、`PRTSCN`）回退 VK 发送并记一次性 Warning（后端用内部小集合记录已警告过的 `KeyRef`/名称避免刷屏）。
  - 所有注入事件 `dwExtraInfo` 必须等于 `EXTRA_INFO_MAGIC`（`SELF_INJECT_EXTRA_INFO_MAGIC`）。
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
- `pub struct XmbcAdapter;`（实现 `core_types::MacroSourceAdapter`，可 `Default`/`new()` 构造），`detect` 置信度规则需使 XMBC 明显文本（如含 `{CTRL}`/`{LMB}`/`{WAITMS:` 等标签且无 `function OnEvent`）得 ≥60，与 Lua 同时出现时差距规则满足 PRD 14.2（可参考：含标签置信度 80～90，`function OnEvent` 给负向扣分使 Lua 胜出时差距 ≥25）。
- **取消检查**：`parse` 开始解析时及长输入扫描循环（每处理一个标签或每扫描 1024 字符）按 2.2 协议检查 `is_parse_cancelled`，命中返回 `cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION)`。补 1 个预取消单测（`options.request_id = Some(id)` 且预先调用 `request_parse_cancel(id)` 后调用 `parse` 立即返回取消 `ParseOutcome`，测试末尾清理该 id）。
- `pub fn export_xmbc(ir: &core_types::IrProgram) -> core_types::ExportResult`（PRD 8.4 + **ADR 0003 修订**）：
  - 纯逻辑无副作用、不解析运行时状态；`ok=false` 时 `text` 必须为 `None`，`diagnostics` 含 `Severity::Error`（`XMBC_EXPORT_UNSUPPORTED` 或 `XMBC_EXPORT_EXPAND_LIMIT`）并带精确 `nodePath`（格式同 `core_types` 路径约定：根 `""`、子项 `"0"`、`"2.0"`），**绝不截断或只导出一半**。
  - **导出上限**：`repeat_times` 展开前用饱和算术预估展开后的叶子步骤数与输出文本字符数：仅当展开后叶子步骤数 ≤ **20,000** 且展开文本总字符数 ≤ **1 MiB（1,048,576 字符）** 时才展开；超限立即返回 `ok=false` 报 `XMBC_EXPORT_EXPAND_LIMIT`（不得截断）。
  - **导出节点映射表（确定性输出格式）**：
    - `sequence`：顺序拼接子节点导出片段；对 `sequence.steps` 数组从左到右先做下述 **peephole** 匹配（匹配中则消费 3 个节点，跳过指针 +3，否则处理当前单节点）。
    - **精确 Peephole（ADR 0003 第 3 条，必须实现）**：若 `steps[i]` 为 `key_down { key: m }`、`steps[i+1]` 为 `key_tap { key: k, hold_ms }`、`steps[i+2]` 为 `key_up { key: m2 }`，同时满足：
      1. `m` 与 `m2` 为同一修饰键（`m == m2` 或 `resolve_key_ref` 的 `vk` 相同）；
      2. `resolve_key_ref(m)` 的 `canonical_name` 属于 8 个修饰键 `["LCTRL","RCTRL","LALT","RALT","LSHIFT","RSHIFT","LWIN","RWIN"]`；
      3. `k` **不是**上述 8 个修饰键（即 `resolve_key_ref(k)` 的 `canonical_name` 不在该集合内，防止 K 被当作修饰状态而非被点击键）；
      则导出 `{M标签}{HOLDMS:h}` + `key_label(k)`，其中 `h = hold_ms.unwrap_or(DEFAULT_CLICK_HOLD_MS)`（**绝不省略 `HOLDMS`**），`M标签` 固定映射：`LCTRL→{CTRL}`、`RCTRL→{RCTRL}`、`LALT→{ALT}`、`RALT→{RALT}`、`LSHIFT→{SHIFT}`、`RSHIFT→{RSHIFT}`、`LWIN→{LWIN}`、`RWIN→{RWIN}`（**严禁输出 `{LCTRL}`/`{LALT}`/`{LSHIFT}`/`{LWIN}`**，这些不在官方标签白名单，否则导出自家文本会被自家解析器拒绝！）。再解析这段导出文本将得到与这 3 步完全相同的 IR 节点（`key_down(Named(LCTRL)), key_tap(...), key_up(Named(LCTRL))`）。
      - 验证种子第 1 条：`{CTRL}C` 生成的 IR `key_down(LCTRL), key_tap(C,10), key_up(LCTRL)` → 导出 `{CTRL}{HOLDMS:10}C`，接后续 `{WAITMS:50}{LMBD}{WAITMS:80}{LMBU}` 拼成完整合法 XMBC，`exportOk` 自然为 `true`（无需改种子）。
    - 独立 `key_tap { key, hold_ms }`（未进入 peephole 时）：导出 `{HOLDMS:h}` + `key_label(key)`（`h = hold_ms.unwrap_or(10)`）。
    - 其余一切裸 `key_down` / `key_up`（未配对、跨多步、或 K/M 不满足 peephole 条件的残余 down/up）：报 `XMBC_EXPORT_UNSUPPORTED`（带该节点 `nodePath`）。
    - `key_label(key: &KeyRef) -> String`（返回**可点击目标**片段，绝不返回裸修饰标签）：
      - `KeyRef::Named { name }`（先经 `canonical_named_key_name` 取规范名）：`"A".."Z"` → 裸大写字母（如 `"C"`）；`"0".."9"` → 裸数字；具名标签映射：`SPACE→{SPACE}`、`RETURN→{RETURN}`、`ESCAPE→{ESCAPE}`、`TAB→{TAB}`、`BACKSPACE→{BACKSPACE}`、`DEL→{DEL}`、`INS→{INS}`、`PGUP→{PGUP}`、`PGDN→{PGDN}`、`HOME→{HOME}`、`END→{END}`、`UP→{UP}`、`DOWN→{DOWN}`、`LEFT→{LEFT}`、`RIGHT→{RIGHT}`、`CAPSLOCK→{CAPSLOCK}`、`NUMLOCK→{NUMLOCK}`、`SCROLLLOCK→{SCROLLLOCK}`、`BREAK→{BREAK}`、`CTRLBREAK→{CTRLBREAK}`、`PRTSCN→{PRTSCN}`、`PAUSE→{PAUSE}`、`APPS→{APPS}`、`NUM0..NUM9→{NUM0}..{NUM9}`、`NUMADD→{NUM+}`、`NUMSUB→{NUM-}`、`NUMMUL→{NUM*}`、`NUMDEC→{NUM.}`、`NUMDIV→{NUM/}`、`NUMENTER→{NUMENTER}`、`F1..F24→{F1}..{F24}`；其余命名键（含 8 个修饰键及 `MINUS` 等标点键名）→ `{VKC:vk}`（如 `{VKC:160}`），保证作为 `{HOLDMS:h}` 后续目标时可被正常点击消费而不触发 dangling modifier。
      - `KeyRef::VirtualKey { code }` → `{VKC:code}`。
      - `KeyRef::ScanCode { code, extended }` → `{SC:code}`（`extended=false`）或 `{SCE:code}`（`extended=true`）。
    - 鼠标与延迟/移动/滚轮：
      - `mouse_down` → `{LMBD}`/`{RMBD}`/`{MMBD}`/`{MB4D}`/`{MB5D}`（按 Left/Right/Middle/X1/X2 顺序对应，注意 `MacroMouseButton` 枚举是 Left/Middle/Right/X1/X2，用 match 不要按下标错配！）。
      - `mouse_up` → `{LMBU}`/`{RMBU}`/`{MMBU}`/`{MB4U}`/`{MB5U}`。
      - `mouse_click { button, hold_ms }` → `{HOLDMS:h}` + 对应单击标签 `{LMB}`/`{RMB}`/`{MMB}`/`{MB4}`/`{MB5}`（`h = hold_ms.unwrap_or(10)`）。
      - `delay_ms { ms }` → `{WAITMS:ms}`；`random_delay_ms { min_ms, max_ms }` → `{WAITMS:min_ms-max_ms}`（解析器保证 `0<=min<=max<=600000` 含相等值均可解析回 `random_delay_ms`）。
      - `mouse_move_relative { dx, dy }` → **`{MADD:dx,dy}`**（ADR 0003 删除“相对位移不可导出”旧约定）。
      - `mouse_wheel_vertical { clicks }` → 重复输出 `|clicks|` 次 `{MWUP}`（正）或 `{MWDN}`（负）；`mouse_wheel_horizontal { clicks }` → 重复输出 `|clicks|` 次 `{TILTR}`（正）或 `{TILTL}`（负）；`clicks == 0` 报 `XMBC_EXPORT_UNSUPPORTED`。滚轮往返按**语义等价**（`|clicks|` 个单格滚轮动作）验证。
    - `type_text { text }`：仅当 `text` 非空且所有字符均为**非 ASCII 且不是 `{` / `}`**（例如纯中文文本）时原样输出 `text`（往返精确还原 `type_text`）；否则报 `XMBC_EXPORT_UNSUPPORTED`（含 ASCII 字母会被误当按键敲出，必须拒绝导出）。
    - `mouse_move_absolute` 与 `release_modifiers`：无纯 XMBC 等价标签，报 `XMBC_EXPORT_UNSUPPORTED`（带 `nodePath`）。
  - 往返要求（PRD 20.2）：对纯标签线性宏与导出结果做 **IR → XMBC → IR** 测试；对无裸跨步 `key_down` 的非滚轮宏断言再解析后的 `program.root` 与原 `program.root` **结构相等**（因 `HOLDMS` 显式保留）。

### 7.2 `source-ghub-lua`（Agent B）

- 保留 `parse_lua51_ast` 与 `span_from_positions` 导出（阶段 0 测试依赖）。**严禁**调用 `full_moon::parse`（它默认启用 5.2~5.4/Luau 语法）。
- `pub struct GhubLuaAdapter;`（实现 `core_types::MacroSourceAdapter`，`id() = "ghub.lua.static"`，`version() = "1.0.0"`）。
- 错误与候选规则（冻结约定）：
  1. **整体/语法级阻塞**：源码超 2 Mi 字符、单行超 32 KiB（`LUA_LINE_TOO_LONG`）、AST 节点超 100,000（`LUA_AST_NODE_LIMIT_EXCEEDED`）、`LUA_SYNTAX_ERROR`、`LUA_NO_ON_EVENT`、`LUA_DUPLICATE_ON_EVENT`、顶层含表构造 `LUA_UNSUPPORTED_TABLE`、顶层直接动作 `LUA_TOP_LEVEL_ACTION`、顶层 `require`/`loadstring`/`os.*`/`io.*` 等非法语句 → 写入 `ParseOutcome.diagnostics`（`Severity::Error`），`candidates` 置空。
  2. **候选键**：`"pressed:1"`…`"pressed:5"` 与 `"released:1"`…`"released:5"`。仅产生包含动作/延迟的候选，空分支写入 `skippedBranches`（`reason` 含“仅包含配置/日志，已跳过”）。
  3. **部分分支受阻（ADR 0003 收紧，替代旧“可保留部分 IR”表述）**：某 `(event, arg)` 分支求值遇 Error 时，该候选**仍保留在 `candidates`**，带正确的 `candidateKey`、`suggestedName`、`triggerHint`、`defaultBindingSuggestion` 与 `suggestBlockOriginal`（如果此前分支已调用 `CancelDefaultEvent`），**`program` 一律为空 `sequence`、`preview_steps` 为空、`estimated_leaf_actions = 0`、`xmbc_preview.exportable = false`（无 `preview_text`）**，具体 Error 与 `SuggestedFix` **只放该候选的 `diagnostics`**（禁止把出错前已编译的半截 IR 放进 `program` 供预览或保存）。直接调用 `candidate.mark_blocked()` 即可保证该形态。同时在 `ParseOutcome.diagnostics` 追加**一条**汇总 **Warning**（`code = "LUA_PARTIAL_BRANCH_BLOCKED"`，message 说明部分分支未通过但其余分支可导入）。**绝不在 `ParseOutcome.diagnostics` 放分支级 Error**。`save_macro_candidate(s)` 会拒绝任何 `has_errors()` 候选导入。
  - **XMBC 预览职责（`xmbc_preview` 字段）**：`source-ghub-lua` **不得依赖 `source-xmbc` crate**（遵守 PRD 6.2 依赖方向，禁止在 `source-ghub-lua/Cargo.toml` 添加 `source-xmbc`）。非受阻候选在 `source-ghub-lua` 内可填占位 `ExportPreviewStatus { exportable: false, preview_text: None, message: Some("XMBC 预览将在后端汇总时由导出器生成".into()), diagnostics: vec![] }`（或用 Rust 简写构造，字段需为 `pub` 可用值）；阶段 2 `app-service` 会在 `parse_source` 返回前统一调用 `source_xmbc::export_xmbc(&cand.program)` 覆盖刷新所有非受阻候选的 `xmbc_preview`（见 7.7）。
  4. **`triggerHint` 与播放建议一致性**：`triggerHint` = `{ mouseButton: 物理键, event: "pressed"|"released", playbackMode: 建议模式 }`；`defaultBindingSuggestion.mode` 必须等于 `triggerHint.playbackMode`（普通 PRESSED → `onPress`；执行提取循环体 fix 后 → `holdRepeat`）。
  5. **`CancelDefaultEvent()`**：设 `suggest_block_original = true` 并把 `default_binding_suggestion.block_original = true`，加 Info 诊断；不产生 IR 节点（仅静态 Lua 编译器支持；G HUB Lua 沙箱运行时中按不支持 API 明确报错，见 7.7 阶段 0 增补）。
  6. **`Sleep(ms)`** / **`math.random(a,b)`**：`Sleep` 仅接受常量整数 `0..=600000`；`Sleep(math.random(a,b))` 转 `random_delay_ms`（校验 `0 <= a <= b <= 600000`）；其他动态参数报 `LUA_BAD_API_ARG`。
  7. **键参数**：字符串走 `resolve_ghub_key_name`；整数走 `resolve_ghub_scancode`（错误码原样返回）；API 参数个数不符/非静态常量/布尔条件动态时报 `LUA_BAD_API_ARG` / `LUA_DYNAMIC_CONDITION` / `LUA_DYNAMIC_VARIABLE` / `LUA_DYNAMIC_LOOP_UNSUPPORTED`（`while`/`repeat` 动态循环用 `LUA_DYNAMIC_LOOP_UNSUPPORTED`，`goto` 等 `LUA_UNSUPPORTED_LOOP_KIND`）。
  8. **预算超限统一码**：`LUA_STATIC_BUDGET_EXCEEDED` 用于：单次候选 AST 求值步 >50,000、内联总调用 >1,000、内联深度 >16、`for` 累计迭代预算 >20,000。单次 `for` 迭代次数 >200 或步长/方向非法超界报 `LUA_FOR_LOOP_TOO_LARGE`（`step == 0` 或非整数报 `LUA_BAD_API_ARG`）。递归环报 `LUA_RECURSION_UNSUPPORTED`。二次给 `local` 变量赋值报 `LUA_MUTABLE_LOCAL_UNSUPPORTED`。
  9. **SuggestedFix 重跑**：收到 `options.applied_fixes`（`core_types::AppliedFix { candidate_key, kind }`）时，匹配对应 `candidate_key`（或 `None`/`"*"`）执行显式降级：
     - `extract_loop_body_as_hold_repeat`：把匹配到的可线性化 `repeat ... until` / `while IsMouseButtonPressed` 循环体编译为 IR（去掉条件），建议模式设为 `holdRepeat`，并向 `candidate.downgrade_notes` 追加常量 `core_types::DOWNGRADE_NOTE_LOOP_AS_HOLD_REPEAT`（原文：`"原始脚本循环条件被移除，改由软件触发模式接管循环"`）。若循环体含非静态动作仍需正常报错，绝不静默丢步骤。
     - `ignore_peripheral_effects`（或 `options.ignore_peripheral_effects = true`）：忽略 `OutputLCDMessage`/`SetBacklightColor` 并给 Warning，向 `downgrade_notes` 记录已忽略外设灯效指令。默认不勾选忽略时这两个 API 报 `LUA_UNSUPPORTED_API`（message 附函数名）。
  10. `PressAndReleaseKey`/`PressAndReleaseMouseButton` 的 IR `key_tap`/`mouse_click` **显式写 `hold_ms: Some(options.click_hold_ms)`**；显式 `key_down` 不带延迟。
  11. **取消检查（ADR 0003 / 2.2 节）**：`parse` 在开始解析时、10 个候选 `(event, arg)` 每个分支开始之前、以及 AST 静态求值主循环内（建议每执行 128 个 AST 求值步或每 32 次语句/内联调用检查一次 `options.request_id`）调用 `core_types::is_parse_cancelled(id)`；一旦为 true 立即 `return core_types::cancelled_outcome(ADAPTER_ID, ADAPTER_VERSION)`（返回前先清理内部临时状态即可，注册表标记由 `app-service` 的 `CancelFlagGuard` 清理）。单元测试中必须补预取消用例（预先 `request_parse_cancel(id)` 再 `parse` 验证立即取消且 `candidates.is_empty()`、含 `REQUEST_CANCELLED` Error，测完清理 `id`）。
  12. **数量与质量门槛**：单元测试（`cargo test -p source-ghub-lua -- --list` 计数的独立 `#[test]` 项）**≥ 120 个**（用户指定目标，高于 PRD 20.2 的 80），并在 `fixtures/ghub-lua/cases.json` 中保留原 4 条预期不变并扩充至 **≥ 40 条**高质量 Fixture（含固定种子 `options` 与完整 `expect`）。PRD 20.2 要求的 `proptest` **至少 10,000 个随机/畸形输入**不 panic、不超预算死循环、不产生文件/进程副作用必须落实（用 `ProptestConfig::with_cases(10_000)`，随机源限制合理长度如 ≤ 1024 字节，确保常规 debug 测试在可接受时间内完成；该属性测试计 1 个 `#[test]` 名额，不拿它凑 120 数）。

### 7.3 XMBC 候选、标签白名单与显式 `holdMs` 约定（Agent A 完整执行规范，ADR 0003 修订）

#### 候选与失败输出

- 输入大小预检：`check_source_text_size(&input.text)` 超限报 Error `INPUT_TOO_LARGE`（`candidates: []`）。
- **成功解析（无 Error 且未取消）时 `candidates` 恰好 1 项**：`candidate_key = "xmbc:main"`，`suggested_name` 给合理默认名（如 `"XMBC 导入宏"`），`trigger_hint = None`（XMBC 文本本身不含绑定触发信息），`suggest_block_original = false`，`default_binding_suggestion` 用 `BindingDefaults::for_mode_and_trigger(PlaybackMode::OnPress, None)`（`block_original = false`）。`xmbc_preview` 用 `ExportPreviewStatus::from_export(&export_xmbc(&program))` 真实计算。
- 单候选 fail-fast：解析遇到**首个 Error** 即终止编译，返回 `candidates: []`，具体 Error 放 `ParseOutcome.diagnostics`（带精确 `span`（`.with_source(&input.text, start, end)` 生成 `span` 与 `sourceExcerpt`）与可操作建议 `.with_suggestion(...)`），`enable_primary_mouse_button_events = None`。绝不把出错的花括号当普通文本敲出，也不生成部分可导入候选。
- `key_tap` 与 `mouse_click` 的 `hold_ms` **一律写 `Some(生效保持毫秒)`**（默认取 `options.click_hold_ms`（若调用方传入超 600,000 则按 `XMBC_BAD_PARAM` 或 clamp 前校验拒绝：`options.click_hold_ms > 600_000` 报 `XMBC_BAD_PARAM` 并提示），有 `{HOLDMS:n}`/`{HOLD:s}` 时取对应值且校验 ≤ 600,000）。`{LMB}` 是 `mouse_click(button, hold_ms)` 而非 `mouse_down`+`mouse_up`。
- **数量与 Fixture 门槛**：`cargo test -p source-xmbc -- --list` 统计的独立 `#[test]` 项 **≥ 100 个**（禁止一个 `#[test]` 循环 100 次冒充 100 个测试）；`fixtures/xmbc/cases.json` **保留现有 12 条（含 6 条原种子 + 6 条补丁新增种子）原预期完全不变**并扩充至 **≥ 60 条**；`fixtures/xmbc/official-tags.md` 保留已核验内容，在末尾“实现覆盖与单测对应表”补实现对应单测与未覆盖风险。
- **取消单测**：必须包含预取消测试（预登记 `request_parse_cancel(id)` 后 `parse` 返回 `candidates` 空、`diagnostics` 含 `REQUEST_CANCELLED` Error）与解析中途取消测试（可在测试辅助接口或独立用例验证检查点确实被调用）。

#### 标签识别与解析优先级（大小写规则）

- 花括号标签名**不区分大小写**（如 `{ctrl}`、`{Ctrl}`、`{waitms:50}` 都合法，标签头统一转大写再查表；`NUM+`/`NUM-`/`NUM/`/`MWUP` 等符号大小写转换不影响）。普通裸字符 `a-z`/`A-Z` 按字母键处理（见下）。
- 花括号内容扫描规则：
  - 遇到 `{` 向后找第一个 `}`；若未找到 `}`，或在 `}` 之前遇到第二个嵌套 `{`，报 `XMBC_MALFORMED_BRACE`（span 从 `{` 起）。
  - 遇到文本中孤立的裸 `}`（未被任何标签消费）报 `XMBC_MALFORMED_BRACE`（PRD 8.3 未实现花括号转义字面量前裸 `}` 报错）。因此**文本中不支持裸 `{` 或裸 `}` 字符输入**（`type_text` 如需花括号只能来自其他来源 IR，XMBC 解析不转义）。
  - 标签头提取：若 `{...}` 内含 `:`，取第一个 `:` 之前部分 trim 后转大写为 `tag_head`，其余部分（trim 后）为 `arg_raw`（可为空）；若不含 `:`，取整个内容 trim 后转大写为 `tag_head`，`has_colon = false`（`NUM+`、`NUM-`、`VOL+` 等整体作 `tag_head`）。

#### 完整标签分类表与错误码（严格区分）

1. **修饰标签（无参数；若写 `{CTRL:...}` 等带参数一律报 `XMBC_BAD_PARAM`）**：进入 `pending_modifiers` 集合（按下方固定顺序去重保存），不立即生成 IR：
   - `{CTRL}`→`"LCTRL"`、`{RCTRL}`→`"RCTRL"`、`{ALT}`→`"LALT"`、`{RALT}`→`"RALT"`、`{SHIFT}`→`"LSHIFT"`、`{RSHIFT}`→`"RSHIFT"`、`{LWIN}`→`"LWIN"`、`{RWIN}`→`"RWIN"`。
   - 按下固定全序数组：`["LCTRL", "RCTRL", "LALT", "RALT", "LSHIFT", "RSHIFT", "LWIN", "RWIN"]`（用该数组顺序遍历当前 `pending_modifiers` 生成 `key_down`，**逆序**该数组生成 `key_up`）。种子 `{CTRL}{SHIFT}A` 得到 LCTRL 先 down、LSHIFT 后 down、LSHIFT 先 up、LCTRL 后 up，与种子 IR 完全一致。
   - **不支持 `{LCTRL}`、`{LALT}`、`{LSHIFT}`**（官方未列出）→ 走下面 `XMBC_UNKNOWN_TAG`。
2. **可点击键盘目标标签（消费 `pending_modifiers` 与 `pending_hold_ms`，生成包裹后的 `key_tap`）**：
   - `{APPS}` → `APPS`（菜单键作普通点击目标，**不进入** `pending_modifiers`）。
   - 编辑/控制：`DEL`、`INS`、`PGUP`、`PGDN`、`HOME`、`END`、`RETURN`、`ESCAPE`、`BACKSPACE`、`TAB`、`SPACE`（→ 同名 `KeyRef::named`）。
   - 锁定/系统：`CAPSLOCK`、`NUMLOCK`、`SCROLLLOCK`、`BREAK`、`CTRLBREAK`、`PRTSCN`、`PAUSE`（→ 同名 `KeyRef::named`；其中 `PAUSE`/`PRTSCN` 的 `KeyRef` 是 `Named`，`scan_code=0` 回退由后端处理）。
   - 方向：`UP`、`DOWN`、`LEFT`、`RIGHT`。
   - 功能键：`F1`～`F24`（严格匹配 `F` 后跟 `1..=24` 整数且无前导零要求限制——`F01` 不属于规范标签，报 `XMBC_UNKNOWN_TAG`；实现直接生成 24 项白名单映射表最稳）。
   - 小键盘：`NUM0`～`NUM9` → 同名；`NUM+`→`NUMADD`、`NUM-`→`NUMSUB`、`NUM*`→`NUMMUL`、`NUM.`→`NUMDEC`、**`NUM/`→`NUMDIV`**（ADR 0003 新增）、`NUMENTER`→`NUMENTER`。
   - 媒体键/音量键/浏览器键（V1.2 ADR 0010，14 个官方标签，标签头大小写不敏感、不消费参数错误）：`MEDIAPLAY`→`MEDIAPLAY`、`MEDIASTOP`→`MEDIASTOP`、`MEDIANEXT`→`MEDIANEXT`、`MEDIAPREV`→`MEDIAPREV`、`VOL+`→`VOLUMEUP`、`VOL-`→`VOLUMEDOWN`、`MUTE`→`VOLUMEMUTE`、`BACK`→`BROWSERBACK`、`FORWARD`→`BROWSERFORWARD`、`STOP`→`BROWSERSTOP`、`REFRESH`→`BROWSERREFRESH`、`WEBHOME`→`BROWSERHOME`、`SEARCH`→`BROWSERSEARCH`、`FAVORITES`→`BROWSERFAVORITES`（均为 `Named` 键，`scan_code=0`、`extended=true`，VK `0xA6..=0xB3`，扫描码模式回退 VK；`{VOL+}`/`{VOL-}` 含 `+`/`-` 仍按无冒号标签整体识别）。
   - 码值标签（参数标签，必须带 `:` 与合法参数）：
     - `{VKC:n}`：`n` 整数 `1..=254` → `KeyRef::virtual_key(n)`；非法/超范围报 `XMBC_BAD_PARAM`。
     - `{EXT:n}`：`n` 整数 `1..=254` → `KeyRef::virtual_key(n)`（`EXT` 与 `VKC` 都映射为 `VirtualKey`，因为 IR `VirtualKey` 在扩展键上由 `resolve_key_ref`/`is_extended_vk` 处理扩展位）；非法报 `XMBC_BAD_PARAM`。
     - **`{SC:n}`**：`n` 整数 **`1..=255`** → **`KeyRef::scan_code(n, false)`**；`0`、`256`、负数、空、非整数报 `XMBC_BAD_PARAM`。
     - **`{SCE:n}`**：`n` 整数 **`1..=255`** → **`KeyRef::scan_code(n, true)`**；非法报 `XMBC_BAD_PARAM`。
3. **鼠标标签**：
   - 单击：`{LMB}`（Left）、`{RMB}`（Right）、`{MMB}`（Middle）、`{MB4}`（X1）、`{MB5}`（X2）→ `mouse_click(button, Some(h))`（`h = pending_hold_ms.take().unwrap_or(options.click_hold_ms)`）。鼠标单击**不消费 `pending_modifiers`**（若之前有 `{CTRL}` 则留着作用于后面的键盘键，直到文本结束仍未消费则报 `XMBC_DANGLING_MODIFIER`）。
   - 按下/松开：`{LMBD}`/`{LMBU}`、`{RMBD}`/`{RMBU}`、`{MMBD}`/`{MMBU}`、`{MB4D}`/`{MB4U}`、`{MB5D}`/`{MB5U}` → `mouse_down`/`mouse_up`（不消费 `pending_modifiers` 与 `pending_hold_ms`）。注意 `MacroMouseButton` 枚举顺序是 `Left, Middle, Right, X1, X2` 而名称映射按语义一一对应，严禁按下标猜！
   - 兼容别名（来自官方 `{MB4/XMB1}`、`{MB5/XMB2}` 并列写法）：`{XMB1}`（X1）、`{XMB2}`（X2）及 `{XMB1D}`、`{XMB1U}`、`{XMB2D}`、`{XMB2U}` 支持，解析后在全局 `outcome.diagnostics` 加一条 **`Severity::Info`**（code `"XMBC_ALIAS_NOTE"` 或固定 `"XMBC_COMPAT_ALIAS"`，message 建议改用规范标签 `{MB4}`/`{MB5}`）——**是 Info 不是 Warning**，保证 `warningsContain: []` 类断言不受影响。
   - 滚轮：`{MWUP}`→`mouse_wheel_vertical { clicks: 1 }`、`{MWDN}`→`mouse_wheel_vertical { clicks: -1 }`、`{TILTL}`→`mouse_wheel_horizontal { clicks: -1 }`、`{TILTR}`→`mouse_wheel_horizontal { clicks: 1 }`（不消费 `pending_modifiers` 与 `pending_hold_ms`）。
4. **延迟、保持与移动标签（参数标签）**：
   - `{WAIT:n}`：`n` 非负整数秒，`0..=600`（`n * 1000 <= 600000`）→ `delay_ms(n * 1000)`；非法报 `XMBC_BAD_PARAM`（不接受小数秒与负数）。
   - `{WAITMS:n}`：`n` 整数 `0..=600000` → `delay_ms(n)`；**或** `{WAITMS:x-y}`：`x-y` 两个非负整数（只允许一个 `-` 分隔符且两侧都是 `0..=600000` 整数、`x <= y`，允许 `x == y`）→ `random_delay_ms(min_ms: x, max_ms: y)`。空参数、负数、非数字、`x > y`、超上限报 `XMBC_BAD_PARAM`。
   - `{HOLD:n}`：`n` 非负整数秒 `0..=600` → 设 `pending_hold_ms = Some(n * 1000)`；非法或超 600 秒报 `XMBC_BAD_PARAM`。
   - `{HOLDMS:n}`：`n` 整数 `0..=600000` → 设 `pending_hold_ms = Some(n)`；非法或超上限报 `XMBC_BAD_PARAM`。
   - `pending_hold_ms` 仅被下一个 `key_tap`（含普通 ASCII 字符点击）或 `mouse_click` 消费，或被新的 `{HOLD}`/`{HOLDMS}` 覆盖；到文本结束仍未消费直接丢弃（不产生 Error 或 Warning）。
   - **`{MADD:x,y}`**（ADR 0003 新增）：`arg_raw` 按英文逗号 `,` 分割**必须恰好 2 段**，每段 trim 后解析为 `i64` 整数且绝对值 ≤ `1_000_000`（`±1,000,000` 允许，负号允许，`+10` 可允许或拒绝均按 Rust `i64::from_str` 支持），转 `i32` 生成 `mouse_move_relative { dx, dy }`（不消费 `pending_modifiers` 与 `pending_hold_ms`）。格式错/缺逗号/非整数/超范围报 `XMBC_BAD_PARAM`。
   - **`{CLEAR}`**：**只清空 `pending_modifiers`，不生成任何 IR 节点（绝不生成 `release_modifiers`），不清除 `pending_hold_ms`**。断言 `"{CTRL}{CLEAR}A"` 的 IR 与普通 `"A"` **完全相等**，`"{CTRL}{CLEAR}"` 不报错且生成空 `steps`。
5. **特殊错误码标签（优先于普通参数校验匹配）**：
   - **V1.2 外部程序启动标签（ADR 0010）**：
     - `{RUNADM:...}`（含无参数/无冒号/裸名形式）→ 永远拒绝，**`XMBC_RUNADM_UNSUPPORTED`**（明确说明管理员启动永远不支持）。
     - `{RUN:<路径>}`、`{RUNHID:<路径>}`、`{RUNMAX:<路径>}`、`{RUNMIN:<路径>}`、`{RUNINA:<路径>}`：缺少冒号/参数或空路径 → `XMBC_BAD_PARAM`；路径未通过上述 `launch_app.path` 安全规则（裸 exe 名/相对路径/带参数/UNC/设备路径/非 `.exe`/非法字符/超长等）→ **`XMBC_RUN_PATH_INVALID`**；合法时编译为 `launch_app { path: 规范化路径, style }`（`RUN→normal`、`RUNHID→hidden`、`RUNMAX→maximized`、`RUNMIN→minimized`、`RUNINA→noActivate`）并在**候选级 `diagnostics`** 追加恰好一条 Warning **`XMBC_RUN_REQUIRES_AUTHORIZATION`**（列出路径，提示保存/导入前需在设置中显式授权）。不再返回历史 `XMBC_RUN_DISABLED`（常量保留）。
     - 导出器：`launch_app` 按 `style` 反向映射回 `{RUN:path}`/`{RUNHID:path}`/`{RUNMAX:path}`/`{RUNMIN:path}`/`{RUNINA:path}`，往返 IR 完全一致。
   - **`{PRESS}` / `{RELEASE}`（ADR 0007，已正式支持，不再返回 `XMBC_UNVERIFIED_TAG`）**：官方 2.20.5 帮助原文为 `{PRESS} Press down the following key` / `{RELEASE} Release (let go of) the following key` / `NOTE: You must {RELEASE} any key you {PRESS} in the same sequence!`，且用户真实 XMBC 宏 `{PRESS}e{WAITMS:310}{RELEASE}e...` 已验证有效。
     - 标签头大小写不敏感、**不接受参数**：`{PRESS:abc}`、`{RELEASE:e}` 等带冒号形式返回 `XMBC_BAD_PARAM`（提示这两个标签不接受参数）。
     - **run 语义**：`{PRESS}` 进入 press run（产出 `key_down`），`{RELEASE}` 进入 release run（产出 `key_up`）。run 中的连续普通 ASCII 按键字符（字母/数字/空格/Tab/标点，沿用裸字符映射）全部按当前 run 产出，直到遇到任意 `{...}` 标签、非 ASCII 文本或文本结束。run 中遇到单个具名/码值键盘标签（`{SPACE}`、`{RETURN}`、`{F1}` 等或 `{VKC:n}`/`{SC:n}`/`{SCE:n}`）时，该标签按当前 run 产出一次后 run 立即结束。run 中遇到其他标签（`{WAITMS...}`、`{HOLDMS...}`、`{LMB...}`、`{CTRL}`、`{CLEAR}`、新的 `{PRESS}`/`{RELEASE}` 等）：若本轮 run 已产出至少一个按键，先结束 run 再按该标签原规则处理；若未产出任何按键，返回 `XMBC_BAD_PARAM`（`{PRESS}`/`{RELEASE}` 后必须紧跟至少一个键盘按键）。`{CLEAR}` 额外结束当前 run（仍只清 `pending_modifiers`，不清空“已按住键集合”）；若 run 未产出按键就遇到 `{CLEAR}` 仍按未产出规则报 `XMBC_BAD_PARAM`。
     - **不接受的目标**：`{PRESS}{LMB}` 等鼠标标签返回 `XMBC_BAD_PARAM`（提示改用 `{LMBD}`/`{LMBU}` 等）；进入 `{PRESS}`/`{RELEASE}` 时 `pending_modifiers` 非空（如 `{CTRL}{PRESS}`）或 run 未产出按键即遇修饰标签（如 `{PRESS}{CTRL}`）返回 `XMBC_BAD_PARAM`（不猜测修饰键按住语义，组合键请用 `{CTRL}x`）。
     - **配对强校验**：解析期维护“由 `{PRESS}` 按下且尚未被 `{RELEASE}` 松开的按键集合”（按 `KeyRef` 精确相等匹配，覆盖普通字符、具名标签与 `VKC/SC/SCE`）；`{RELEASE}` 必须匹配当前按住的同一键，否则 `XMBC_BAD_PARAM`（“释放了未由 {PRESS} 按住的键 X”）；同一键已按住时重复 `{PRESS}` 返回 `XMBC_BAD_PARAM`；文本结束时集合非空返回 `XMBC_BAD_PARAM` 并列出未释放键名（span 指向对应 `{PRESS}`）。失败时整个候选不产出（fail-closed，绝不静默补 `key_up`）。
     - **导出往返**：非修饰且构成合法配对的 `key_down`/`key_up` 导出为 `{PRESS}<键>{CLEAR}` / `{RELEASE}<键>{CLEAR}`（`{CLEAR}` 作为 run 终止分隔符，防止后续普通字符按键被卷入 run）；键标签沿用 `key_label`（普通键单字符、具名键 `named_key_tag`、`VKC/SC/SCE` 现有格式）。不平衡、重复/反序、修饰键裸 `key_down`/`key_up` 未命中现有 peephole 时仍返回 `XMBC_EXPORT_UNSUPPORTED`。
     - `core_types::error_codes::XMBC_UNVERIFIED_TAG` 常量保留不删（避免破坏公共 API），当前解析器已无触发路径。
   - 标签头为 `CB`（`{CB:...}`）→ `XMBC_UNSUPPORTED_TAG`（剪贴板覆盖风险，MVP 不支持）。
   - 标签头或全名属于官方存在但当前范围不支持的标签集合：`BRIGHTNESS+`、`BRIGHTNESS-`、`MXADD`、`MYADD`、`MXSET`、`MYSET`、`NUMLOCKON`、`NUMLOCKOFF`、`CAPSLOCKON`、`CAPSLOCKOFF`、`SCROLLLOCKON`、`SCROLLLOCKOFF` → **`XMBC_UNSUPPORTED_TAG`**（message 说明官方有此标签但当前范围不支持，绝不静默忽略）。V1.2 起 `VOL+`/`VOL-`/`MUTE` 与媒体/浏览器键已移出该集合。
6. **缺失冒号与未知标签**：
   - 已知参数标签头 `WAIT`、`WAITMS`、`HOLD`、`HOLDMS`、`VKC`、`EXT`、`SC`、`SCE`、`MADD` **未带 `:` 冒号**（如 `{WAITMS}`）→ 报 `XMBC_BAD_PARAM`（提示缺少参数与冒号）；但若标签头是 `{WAITMS100}` 这种整体不是已知标签头的（`tag_head == "WAITMS100"`）→ **`XMBC_UNKNOWN_TAG`**（官方示例漏冒号笔误，不支持无冒号语法）。
   - 不在以上任何白名单/分类中的标签（`{FOO}`、`{ENTER}`、`{ESC}`、`{LCTRL}`、`{LALT}`、`{LSHIFT}`、`{A}`、`{F25}`、`{F00}`、`{NUM0..}` 等）→ **`XMBC_UNKNOWN_TAG`**。

#### 裸字符与空白处理

- `'a'..='z'` 与 `'A'..='Z'`（ASCII 字母）：映射为 `K = KeyRef::named(大写字母)`，按可点击键展开 `key_tap(K, Some(h))`（消费 `pending_modifiers` 与 `pending_hold_ms`），**不自动附加 `LSHIFT`**。依据：官方原文示例 `{CTRL}A{CTRL}S` 即发送 Ctrl+A、Ctrl+S，且冻结种子 `xmbc-prd24-1` 与 `xmbc-pending-modifiers-only-next-key` 的 IR 快照明确要求裸 `C`/`B` 无额外 `LSHIFT`（要 Shift 请显式写 `{SHIFT}` 或 `{LSHIFT}`）。
- `'0'..='9'`：`KeyRef::named(数字字符串)` 按可点击键处理。
- `' '`（半角空格）：`KeyRef::named("SPACE")` 按可点击键处理（消费 `pending_modifiers` 与 `pending_hold_ms`）。
- 文本中间的 `'\t'`：`KeyRef::named("TAB")` 按可点击键处理。
- 其余 ASCII 可打印标点（`ascii_char_to_stroke(ch)` 返回 `Some` 且 `ch` 非字母数字空格花括号）：
  - `stroke.shift == false`：按可点击键 `stroke.key` 正常消费 pending 展开。
  - `stroke.shift == true`（如 `'!'`）：把 `LSHIFT` 并入本次临时修饰集合（与 `pending_modifiers` 取并集后按 8 键固定顺序去重排序）生成 `key_down` 列表 + `key_tap(stroke.key, Some(h))` + 逆序 `key_up` 列表，消费 `pending_modifiers` 与 `pending_hold_ms`。
- **非 ASCII 字符**（如中文、`é`、`中`）：将连续的非 ASCII 普通字符（不含 `{`、`}`、`\r`、`\n`）合并为一个 `IrNode::TypeText { text }`（**不消费 `pending_modifiers` 与 `pending_hold_ms`**），并给全局 `outcome.diagnostics` 汇总**一条 Info**（code `"XMBC_NON_ASCII_TEXT"`，message 说明非 ASCII 内容已转为 Unicode 文本输入 `type_text` 且不受当前输入法影响）。
- **换行与首尾空白**：文本中间的 `\r`、`\n` 一律跳过（不生成动作、不消费 `pending_modifiers`）；输入预处理：
  - 默认 `options.trim_whitespace == false`：仅去除首尾的 `\r` 和 `\n` 字符（普通空格保留）。
  - `options.trim_whitespace == true`：去除首尾所有空白（`' '`、`'\t'`、`'\r'`、`'\n'`），中间空格仍保留为 `SPACE` 动作。
- 解析结束（遇到输入末尾）若 `pending_modifiers` 非空：报 Error **`XMBC_DANGLING_MODIFIER`**（message 指出未消费的修饰键名并建议补目标按键或用 `{CLEAR}` 取消），`candidates: []`。

### 7.4 `engine`（Agent C）

- 保留 `engine::test_support::{MockClock, MockInputSink}` 公开路径与现有方法签名（现有 2 个测试模块可继续保留）。
- **数量门槛**：独立 `#[test]` 测试项（`cargo test -p engine -- --list` 计数）**≥ 60 个**（不含 data-driven 循环内部子断言凑数），同时 `fixtures/engine/scenarios.json` 保留现有 2 条原场景不变并扩充至 **≥ 20 条**数据驱动场景（写 1 个 `#[test]` 遍历 `scenarios.json` 全部场景调用 `run_fixture_scenario`，并再写独立的语义单测覆盖边界）。
- 注意 ADR 0003：`KeyRef::ScanCode` 可能有 `vk=0`（未知扫描码），它作为 IR 键盘动作键是合法的，`display_key` 会输出 `SC(code)` 或 `SC(E0,code)`，引擎按原 `KeyRef` 传给 `InputSink` 即可（**发送优先级由 `InputSink` 后端处理，引擎不要自行把 `ScanCode` 转成 `VirtualKey`**）；键盘热键触发路由表 `lookup_keyboard` 的键来自 `HotkeyLookupKey.vk`（钩子事件 `ev.code`），均为非 0 VK。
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
- `send_input_backend::WinSendInputBackend`：实现 `core_types::InputSink` 与 `capabilities()`；**键盘发送优先级严格按 6.4 节 ADR 0003 规则**（显式 `KeyRef::ScanCode` 永远按 `KEYEVENTF_SCANCODE` 发送并带 `extended` 扩展位，不受 `SendMeta.keyboard_mode` 覆盖；`Named`/`VirtualKey` 才按 `keyboard_mode` 发送，`ScanCode` 模式下 `scan_code == 0` 如 `PAUSE`/`PRTSCN`/`F13` 回退 VK 并记一次性 Warning）、`TypeChar` 用 `KEYEVENTF_UNICODE`（非 BMP 字符转 UTF-16 代理对 down/up 两对输入保持完整）、鼠标绝对坐标用 `coord` 模块转换 + `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE | MOUSEEVENTF_VIRTUALDESK`、所有事件设置 `dwExtraInfo = EXTRA_INFO_MAGIC`；`SendInput` 返回数小于预期时读 `GetLastError()` 返回 `BackendError::send_partial`（code `INPUT_SEND_PARTIAL`）。提供 `release_stuck_common_inputs()`（自由函数或关联函数，供托盘“解除按键卡死”菜单与异常兜底调用）兜底释放常见修饰键（L/R CTRL、ALT、SHIFT、L/R WIN）与 5 个鼠标键（Left/Middle/Right/X1/X2）。
  - **可测性要求**：把 `KeyRef` + `SendMeta.keyboard_mode` → `KEYBDINPUT` 参数决策（`dwFlags`、`wVk`、`wScan`、是否回退 VK）抽成**纯函数**（不调用 `SendInput`），单元测试覆盖：ScanCode KeyRef 在 `VirtualKey` 模式下仍走扫描码、扩展扫描码 E0 标志、PAUSE/PRTSCN/F13 在扫描码模式回退 VK 且 PAUSE 绝不使用 0x45、`TypeChar` UTF-16 代理对拆分、`INPUT` 大小 40 字节、`dwExtraInfo` 魔数注入。
- `dpi` / 权限模块：`init_dpi_awareness_per_monitor_v2()`（幂等安全，若 Tauri 已设置忽略冲突）、`is_elevated() -> bool`（`TokenElevation`）、`has_ui_access() -> bool`（`GetTokenInformation(TokenUIAccess=26)` 非 0 DWORD 即持有 UIAccess 豁免；任何失败安全返回 false）、`system_ansi_encoding() -> Option<&'static encoding_rs::Encoding>`（`GetACP()` 映射常用代码页：936→GBK、950→BIG5、932→SHIFT_JIS、949→EUC_KR、1252→WINDOWS_1252 等，必要时在 `win-platform/Cargo.toml` 加 `encoding_rs.workspace = true`）、`restart_process_as_admin(exe_path) -> Result<(), ApiError>`（`ShellExecuteW` `"runas"`；取消 UAC 错误码 `1223` `ERROR_CANCELLED` 返回 `UAC_CANCELLED`）。
- `timer::HighResWaitTimer`：高精度可等待定时器（`CreateWaitableTimerExW` + `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`）+ 唤醒通知句柄（`SetEvent` 供外部推消息后唤醒），供 `app-service` 引擎宿主线程在 `next_deadline_micros()` 上无忙轮询挂起（超时或收到新消息均唤醒）。回退路径若用 `timeBeginPeriod(1)` 必须 RAII `timeEndPeriod(1)`。
- `hook` 模块：专用 OS 线程同时安装 `WH_MOUSE_LL` 和 `WH_KEYBOARD_LL` 并运行 `GetMessage`/`PeekMessage` 消息泵；回调内只做 O(1) 无锁操作（读 `ArcSwap` 路由快照、过滤自有注入、维护线程本地 `suppressedPhysicalMouse` 位掩码与键盘修饰状态快照、决定吞键返回非零、写紧凑 `HookEvent` 到 Release 专用队列或普通队列、统计回调耗时供 P99 指标）；退出时 `PostThreadMessageW(WM_QUIT)` + 超时内 `UnhookWindowsHookEx`。提供自检离散事件通道（仅在自检开启时发送按键/鼠标 down/up）。
- `hotkey` 模块：`RegisterHotKey` 注册全局控制热键（默认 `prev Ctrl+Alt+P`、`next Ctrl+Alt+N`、`direct 1..9 Ctrl+Alt+1..9` 前 3 个、`master Ctrl+Alt+M`、`emergency Ctrl+Alt+Shift+F12`），热键状态变化发到 `CONTROL_CHANNEL_CAPACITY` 高优先级通道（动作枚举建议 `HotkeyAction { PrevProfile, NextProfile, DirectProfile(usize), ToggleMaster, EmergencyStop }`）；冲突返回 `HOTKEY_CONFLICT` 并指出冲突组合。键盘热键绑定走 `WH_KEYBOARD_LL`（由引擎 `lookup_keyboard` 匹配）。
- 单实例命名 Mutex 与“解除按键卡死”菜单动作支持函数。
- **阶段 1 测试安全边界（重要）**：本机是用户正在使用的工作桌面，阶段 1 单元测试**严禁默认执行真实 `SendInput` 点击/键盘注入、真实安装全局钩子后触发宏、真实 `ShellExecuteW("runas")` 弹 UAC、或 `RegisterHotKey` 抢占用户正在使用的组合键**。钩子线程生命周期、`WinSendInputBackend`、`HotkeyManager` 等必须完整实现并通过编译与纯逻辑单测；涉及真实 OS 副作用的集成测试必须标 `#[ignore]`（附中文说明“需阶段 3 真机 UAT 手动运行”）或仅在独立特性/显式环境变量开启时运行。非侵入纯逻辑（如 `QpcClock` 单调递增、`is_elevated()` 返回布尔、`GetACP` 编码映射纯函数、吞键配对状态机、热键冲突计算、坐标换算、VK/Scan 转换纯函数）正常单测覆盖。

### 7.6 `profile-store`（Agent E）

- 保留 `CONFIG_FILE_NAME`、`BACKUP_FILE_NAME`、`TEMP_FILE_NAME`、`ensure_supported_schema_version`、`new_entity_id`、`serialize_pretty`、`corrupt_backup_file_name`（可直接复用）。
- 存储位置：`%APPDATA%\MacroBridge\config.json`，`.bak` 备份，`config.corrupt.<ts>.json` 证据备份（目录含 `logs/` 子目录由 `app-service` 日志层创建）。
- 原子写流程：序列化 → 写同目录 `config.json.tmp` → `File::sync_all()`（`FlushFileBuffers`）→ 已存在目标时先把旧目标有效副本复制到 `.bak` → `std::fs::rename(tmp, target)`（Windows `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`，同目录同卷原子）→ 清理临时文件。若 `.bak` 更新策略需严格用 `ReplaceFileW`，可协调 `win-platform` 提供窄封装（不得让 `profile-store` 依赖 `windows` crate）。
- 加载顺序：读 `config.json` → `ensure_supported_schema_version`（高版本报错/只读，**绝不覆盖**）→ serde 反序列化 `AppConfig` → 引用完整性处理（悬空 `macroId` 绑定按 PRD 12.1 禁用或移除并给 Warning 诊断，不得 panic；若需保持不破坏文件可内存禁用并 Warning，回写时先持久化干净副本需用户确认或默认配置保护——阶段 0 选定：内存中移除悬空绑定并给 Warning，持久化遵循正常原子保存流程，保留 `.bak` 与原文件备份不丢用户数据）→ `validate`。主文件失败时先把原损坏文件复制到 `config.corrupt.<ts>.json`（绝不直接覆盖），再尝试 `.bak`；`.bak` 成功则恢复并返回“已从备份恢复”诊断；两者皆失败返回默认新配置 + 明确诊断，损坏原文件已另存证据。
- Schema 迁移器为纯函数 `migrate(value: serde_json::Value) -> Result<serde_json::Value, ApiError>`（当前仅 v1，写框架便于 V1.1 扩展，测试高版本拒绝）。
- 配置包：导出 `ConfigBundle`（`core_types::ConfigBundle`，用 `ConfigBundle::new(macros, profiles, now_iso)` 构造并 `validate_header` 校验；导出不包含本机日志/临时状态），导入纯函数 `merge_bundle(config: &mut AppConfig, bundle: &ConfigBundle, resolution: &ImportResolutionDto) -> Result<ImportMergeSummary, ApiError>`：
  - 先在 `config` 的**克隆副本**上执行，完成 `AppConfig::validate(true)`（或合并后非破坏性校验）全部通过后才把结果写回 `config`（保证失败时原 `config` 一个字节都不变）；`app-service` 再原子落盘并热更新内存路由，实现内存与磁盘同事务生效。
  - `bundle.validate_header()` 失败（`BUNDLE_FORMAT_INVALID` / `BUNDLE_VERSION_UNSUPPORTED`）直接拒绝。
  - 重复 ID 处理：`regenerate_ids == true`（默认）为每个导入宏生成新 UUID 并同步改写导入方案绑定里的 `macroId` / `onPressMacroId` / `onReleaseMacroId` 引用映射；若导入绑定引用了一个不在 `bundle.macros` 中的外部 `macroId`，且该 `macroId` 已存在于当前 `config.macros`（本机已有该宏），则保留引用（属 `resolvableExternalMacroRefs`）；若既不在包内也不在本机（`missingMacroRefs`），按引用完整性规则移除该绑定（`pressReleasePair` 两支全失则移除整条绑定）并在 `ImportMergeSummary` 记录 Warning 诊断，绝不留下悬空引用。
  - 若 `regenerate_ids == false` 且某 `macroId` 与现有冲突：生成新 ID 避免覆盖现有宏本体（保守不覆盖用户已有宏）。
  - 名称冲突用 `core_types::unique_name` 追加 ` (2)` 序号，不覆盖现有同名方案；导入方案 `order` 排在现有方案之后（`0..n-1` 保持现有顺序，新方案顺序递增）；新绑定生成新绑定 UUID。
  - 导入方案默认**不修改** `config.active_profile_id`（仅当 `resolution.switch_to_imported_profile == true` 且确实有导入方案时，把 `config.active_profile_id` 改为首个导入方案的新 ID）；**不改变 `config.master_enabled`**，所有导入宏与方案都不自动运行。
  - `ImportMergeSummary` 公开字段至少含：`pub imported_macro_ids: Vec<String>`、`pub imported_profile_ids: Vec<String>`、`pub imported_binding_count: u32`、`pub remapped_macro_count: u32`、`pub diagnostics: Vec<Diagnostic>`（`derive(Debug, Clone, PartialEq, Serialize, Deserialize)`）。
- 供阶段 2 直接调用的存储门面（公开函数签名保持稳定，供 `app-service` 对接）：
  - `pub fn load_from_dir(dir: &std::path::Path) -> Result<LoadOutcome, ApiError>` 与 `pub fn save_to_dir(dir: &std::path::Path, config: &AppConfig) -> Result<(), ApiError>`，以及基于默认 `%APPDATA%\MacroBridge` 的便捷封装（`app_data_dir() -> PathBuf`）。
  - `pub struct LoadOutcome { pub config: AppConfig, pub diagnostics: Vec<Diagnostic>, pub recovered_from_backup: bool, pub read_only: bool }`（`derive(Debug, Clone)`）。
  - `save_to_dir` **每次写入前都先读取磁盘上已存在的 `config.json`**：若存在且其 `schemaVersion > CURRENT_SCHEMA_VERSION`，立即返回 `Err(ApiError(code="CONFIG_VERSION_TOO_NEW"))` **绝不覆盖高版本文件**（即使调用方未检查 `read_only` 也安全）。
  - 默认配置目录读写不写死真实 `%APPDATA%` 在单测中执行（单测全部传 `tempfile::tempdir()` 路径，绝不污染用户真实配置目录！）。
- 预览 Token 缓存（PRD 20.2 要求测“预览 token 一致性”，放在本 crate 便于充分单测，`app-service` 直接持有并调用）：
  - `pub struct ImportPreviewCache`：`pub fn new(capacity: usize, ttl: std::time::Duration) -> Self`（并提供 `Default`：容量 16、TTL 10 分钟）；内部 `Mutex` 保护。
  - `pub fn insert(&self, bundle: ConfigBundle) -> String`：生成新 UUIDv4 token 存快照（超容量或清理过期项时淘汰最旧项）。
  - `pub fn peek(&self, token: &str) -> Result<ConfigBundle, ApiError>`：只读获取快照（过期或不存在报 `IMPORT_PREVIEW_NOT_FOUND`）。
  - `pub fn take(&self, token: &str) -> Result<ConfigBundle, ApiError>`：消费型取出（取出即删除，第二次用同 token 调用报 `IMPORT_PREVIEW_NOT_FOUND`，保证一次性提交）。
  - 语义保证：预览后即便磁盘原文件被修改/删除，只要通过 `peek`/`take` 拿到缓存快照去 `merge_bundle`，导入的就是预览时的那份快照内容（配合 `app-service` 只传 `previewToken` 不重读文件满足 PRD 16.2 防替换攻击）。

### 7.7 `app-service` 与 `src-tauri`（阶段 2 集成 Agent）

- `AdapterRegistry` 内置注册 `Arc<XmbcAdapter>`、`Arc<GhubLuaAdapter>`；`detect_source` 批量调 `detect` 并按 `core_types::choose_auto_adapter_id` 标记 `recommended`。
- **`parse_source` 编排细则（ADR 0003）**：在工作线程闭包第一行创建 `CancelFlagGuard::new(options.request_id.clone())` → 按 4.1 规则选择适配器调用 `parse` → 若 `is_cancelled_outcome(&outcome)` 则返回 `Err(ApiError::from_diagnostics(outcome.diagnostics))`（`code = "REQUEST_CANCELLED"`）→ 否则对所有 `!cand.has_errors()` 的候选调用 `source_xmbc::export_xmbc(&cand.program)` 并用 `ExportPreviewStatus::from_export(&...)` 覆盖 `cand.xmbc_preview`（Lua 候选由此获得真实 XMBC 预览）→ 返回 `Ok(outcome)`。`cancel_request` 命令直接调用 `core_types::request_parse_cancel(&args.request_id)` 返回 `Ok(())`。
- **`ProfilesStateDto` 构造统一入口**：`list_profiles`、`delete_profile`、`reorder_profiles` 以及任何需要返回 `ProfilesStateDto` 的地方，其 `master_enabled` **一律从引擎实时快照 `engine.runtime_stats().master_enabled`（经引擎线程同步查询/快照共享读取）填充**，与 `get_engine_status` 的 `masterEnabled` 完全一致，绝不读 `config.master_enabled` 字段填充。
- 引擎线程宿主循环（`app-service` 内）：
  1. 拥有唯一 `EngineCore` 实例（其 `Box<dyn InputSink>` 为 `WinSendInputBackend` 或测试 Sink）。
  2. 每轮先 `try_recv` 排空**高优先级控制通道**（来自 `RegisterHotKey` 的 `HotkeyAction`、UI IPC 发送的 `EngineControlCommand`、托盘命令），逐个调用 `engine.handle_control`。
  3. 再排空 Release 保留队列与普通触发队列（每轮限批例如最多 256 条防普通事件无限拖延控制，Release 队列优先于普通队列）。
  4. 调用 `engine.tick(&mut notes)`，处理 `Vec<EngineNotification>`：更新 `StatusDirty` / `TasksDirty` dirty 标记（`tasks-changed` 用 10Hz 定时合并发送）、`Log` 推入日志缓冲与 tracing（脱敏限流）、`MacroRunFinished` 记入最近 50 次宏运行环形记录、`ProfileChanged` 发 `engine://profile-changed` + 更新托盘 tooltip + 方案切换提示：主窗口处于前台时由前端内嵌提示（`profile-switch-toast`，1.5s）负责；本进程不在前台（隐藏到托盘或全屏游戏占用前台）时由 `win-platform::overlay_toast` 原生置顶分层浮层在前台窗口所在显示器工作区右下角显示「已切换方案 + 方案名」2.5s（`WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`，独立消息线程 + GDI 绘制，显示期间每 150ms 重申 `HWND_TOPMOST`，不激活主窗口、不抢焦点、鼠标点击穿透；原生浮层初始化失败时回退原 WebView 提示窗）。
  5. 计算下次唤醒时间：`min(engine.next_deadline_micros(), 下一个 10Hz 任务合并截止, 下一个 200ms 日志批截止)`，无任务时传 `None` 在 `HighResWaitTimer` 上无限挂起直到通道消息 `SetEvent` 唤醒。**空闲零忙轮询**。
- Tauri command 只做参数校验、转换 `SourceInput`（文件导入在 `app-service` 用 `decode_source_bytes` 解码字节）、调用 `app-service`、返回 `Result<T, ApiError>`；用 `tauri::async_runtime::spawn_blocking` 包裹耗时操作。
- 启动早期初始化 Per-Monitor V2 DPI Awareness（若 Tauri 已设置不得冲突报错）、读取 `%APPDATA%\MacroBridge\config.json`、按 `restore_master_state_on_launch`（默认 `false`）决定引擎初始 `master_enabled`（`持久化 masterEnabled && settings.restore_master_state_on_launch`；急停状态下必须为 `false`）、托盘菜单（方案列表勾选当前 + 上一套/下一套 + 总开关 + 急停 + 解除按键卡死 + 退出）。
- 退出完整停机序列：置退出标志停止新触发 → 向引擎控制通道发急停/停机清理（释放所有账本输入）→ 停止钩子并 `UnhookWindowsHookEx`、注销 `RegisterHotKey` → 取消定时器唤醒线程并 join → `ConfigStore` 强制 flush → 释放单实例 Mutex → 退出。主窗口 X 按钮拦截为最小化/隐藏到托盘（首次弹非模态提示）。

#### 阶段 2 集成细化说明（ADR 0004，不改变 IPC 类型与事件名）

1. **桥接唤醒**：`HookSenderSet` 只做 `try_send`，因此 `app-service` 用普通/Release/热键三条桥接线程阻塞读取原始通道、转发进引擎内部通道后调用 `timer.wake()`；控制命令、UI/托盘控制、真实测试倒计时到期与取消均由发送方或宿主直接 `timer.wake()`，空闲时 `wait_until(None)` 无限挂起（零忙轮询）。
2. **真实测试倒计时与终态**：由引擎宿主把 `LiveTestRecord.due_micros` 纳入 `wait_until` 超时统一管理（非阻塞），`cancel_live_test`（Tauri 命令侧经 `spawn_blocking`）/急停立即 `timer.wake()` 打断挂起；引擎线程在 `tick()` 前用 `running_tasks()` 确认 `task_id == session_id` 已真正启动。终态按 `MacroRunFinished.outcome` 判定：仅 `Completed` 标 `Completed`，释放/切方案/用户停止/关总开关/急停标 `Cancelled`，输入发送失败/限流熔断标 `Failed`。`update_settings` 仅在热键集合变化时重注册 OS 热键。
3. **只读模式安全豁免**：`read_only=true` 拒绝一切持久化写命令（`CONFIG_READ_ONLY`）并绝不覆盖磁盘高版本文件；但急停、总开关切换、运行时切方案等安全控制仍返回 `Ok` 生效于运行时，仅跳过磁盘写入并记日志。
4. **非抢焦点提示窗与主线程零死锁**：Tauri 小窗 `visible(false)`/`focused(false)`/`focusable(false)`（tao 对应 `WS_EX_NOACTIVATE` 与 `SW_SHOWNOACTIVATE`）创建，绝不调用 `set_focus`，后台计时 1.5s 关闭；单实例 Mutex 用主线程 `thread_local` 持有与释放，新实例抢 Mutex 最多 50ms 间隔重试 1.5 秒。托盘 `set_menu`/`set_tooltip` 只在非阻塞 `run_on_main_thread` 闭包内调用；引擎宿主先回 `pending_replies` 再调 `shell_hooks`。
5. **前端 UI 测试**：`pnpm test:ui` 运行 `apps/desktop/tests/` 下的 `node:test` 测试；`lint` 当前等同于 `typecheck`（未临时引入 ESLint）。

#### 阶段 2 增补：鼠标按键位置实时高亮（ADR 0005）

- **契约增补**：新增幂等命令 `set_key_flash_enabled { enabled: boolean } -> null` 与事件 `engine://key-flash`（负载复用 `SelfTestEvent`，字段命名与 `engine://self-test` 完全一致）；`core-types` 仅新增命令常量/`SetKeyFlashEnabledArgs` 与 `EVENT_KEY_FLASH`，原有 42 个命令签名与既有结构体字段零改动，经 `pnpm api:generate` 同步 `api.ts` 与 `api.schema.json`。
- **开关隔离**：`app-service` 新增独立原子标志 `key_flash_active`（与 `self_test_active` 完全独立），并用小锁 `InputEventSwitches::sync_lock` 保证“更新标志 → 计算并集 → `hook.set_self_test_enabled(panel || flash)`”两步原子执行（锁顺序固定：先 switches 锁，后 `hook_handle` 锁）。`start_input_self_test` / `stop_input_self_test` / `set_key_flash_enabled` 统一走同一并集同步辅助函数；`stop_input_self_test` 原有的取消自检模拟会话逻辑仅在关闭面板自检时执行，关闭按键高亮绝不取消模拟会话、不发引擎控制命令、不动总开关、不写配置。
- **单泵双路分发**：只保留 `macrobridge-self-test-pump` 一个 `self_test_rx` 消费者。每收到事件先无条件更新 Ctrl/Alt/Shift/Win 修饰键快照；`panel_active` 为真时按原有 50ms/32 条合批规则推送 `AppEvent::SelfTest`；`key_flash_active` 为真时对通过过滤的物理鼠标事件**立即**推送 `AppEvent::KeyFlash`（低延迟，不进入 50ms 合批缓冲）。过滤规则：仅保留 `!is_self_injected() && !is_injected()` 的 `MouseDown`/`MouseUp` 且能解析出 `PhysicalMouseButton` 的事件；滚轮、键盘与注入事件一律忽略。
- **钩子重装恢复开关**：`spawn_hook_monitor` 重装新 `HookHandle` 时，在同一 `InputEventSwitches::sync_lock` 临界区内计算并集并调用 `new_h.set_self_test_enabled(target)` 后再替换 `hook_handle`，确保钩子异常重连后若按键高亮仍开启则高亮自动继续工作。
- **前端**：`apps/desktop/src/utils/keyFlash.ts` 提供纯逻辑 `KeyFlashController`（5 槽位独立状态与定时器、最短可见高亮 220ms、长按松开立即熄灭、连点/多键互不覆盖、`dispose()` 清理）、事件过滤/分发与 `createKeyFlashLifecycle`（开启先订阅再启用、停止先取消订阅再关闭；重复调用幂等、竞态不留幽灵订阅）；「方案配置」页「鼠标按键位置指示」卡片通过组件局部 `listenEvent` 监听 `engine://key-flash`，不使用 `engineStore` 全局累积事件数组。浏览器 Mock 的 `set_key_flash_enabled` 在开启时挂 `window` 的 `mousedown`/`mouseup` 并映射 DOM `button` 0/1/2/3/4 → Left/Middle/Right/X1/X2，关闭时移除监听并清理定时器，重复调用幂等。

#### 阶段 2 增补：方案页按键识别模式与 UIAccess 免管理员游戏输入（ADR 0006）

- **按键识别模式**：`SuppressionState` 新增独立字段 `ident_suppressed_mouse_mask`（绝不与 `suppressed_mouse_mask` 混用）；识别模式开启且非自有注入时仅处理 `Right / Middle / X1 / X2`（Down 置位并吞、Up 仅在已置位时清位并吞，未配对 Up 放行；左键永不屏蔽）；`clear_all_suppression()` 同步清零识别掩码；自有注入绕过识别模式照旧进 `normal_tx` 供引擎计数。被识别模式消费的事件设 `should_swallow=true` 且只投 `self_test_tx`（引擎完全收不到，绝不触发宏）。`InputEventSwitches` 新增第三标志 `identification_active`，`sync_lock` 内同步 `set_self_test_enabled(panel || flash || ident)` 与 `set_mouse_identification_enabled(ident)`；心跳超过 20 秒由钩子监控线程自动关闭并写 Warning；`enabled=false` / 急停 / `set_master_enabled` / 方案切换成功 / 隐藏到托盘 / 退出流程均强制关闭并 `clear_suppression()`。前端 `utils/mouseIdentification.ts` 管理 5 秒续期心跳与 `contextmenu` 守卫；`ProfilesView.vue` / `MouseKeyIndicator.vue` 路由离开与卸载显式关闭。
- **UIAccess 全链路**：新增自定义清单 `apps/desktop/src-tauri/windows/app.manifest`（保留 Common-Controls v6、`requestedExecutionLevel level="asInvoker" uiAccess="true"`、Win10/11 compatibility；不写 dpiAware），`build.rs` 用 `tauri_build::Attributes::windows_attributes(WindowsAttributes::new().app_manifest(...))` 接入；因本机实测 Windows 会拒绝启动未签名/根链未受信任的 `uiAccess="true"` 可执行文件（错误 740），debug/test 构建改用 `windows/app.dev.manifest`（`uiAccess="false"`，同样保留 Common-Controls 与 `asInvoker`），仅 `PROFILE=release` 嵌入正式 `uiAccess="true"` 清单。NSIS `installMode = "perMachine"` 安装到 `%ProgramFiles%\MacroBridge`。本机自签名证书（`CN=MacroBridge Local Code Signing (dhj-local)`，私钥 NonExportable 留在 `CurrentUser\My`，仅导出公钥 `.cer`）与 `scripts/` 下建证/信任导入/回滚/签名/清单校验/构建脚本配套；`signCommand` 未写入基础 `tauri.conf.json`（避免根证书未信任的机器普通 `tauri build` 被阻塞），由 `scripts/build-signed-release.ps1` 生成临时合并配置并调用 Tauri 官方 `bundle.windows.signCommand`：Tauri 在 `UNK→NSS` bundle-type 补丁之后、NSIS 打包前签名主 exe（同时签名 NSIS 插件与安装包），脚本读取 `%TEMP%\macrobridge-sign.log` 断言存在含 `__TAURI_BUNDLE_TYPE_VAR_NSS` 且 `Status=Valid` 的主 exe 记录与 `Valid` 安装包记录，打包后再补签被恢复的 UNK 源 exe；`scripts/verify-release-artifacts.ps1` 只读复核 Release exe（UNK + Valid）、安装包（Valid）及已安装副本（必须 NSS + Valid，若存在）。`EngineStatusDto.uiAccess` 由 `win_platform::permissions::has_ui_access()` 填充（测试可用 `AppServiceOptions.ui_access_override` 注入），顶栏按「管理员 / 普通权限 · UIAccess 已启用 / 普通权限 · 未开启 UIAccess」展示，手动提权仅保留为兜底。
- **运行诊断日志**：真实物理触发启动非 LiveTest 宏任务时写 Info 日志（同绑定 500ms 节流）：`宏任务已启动：宏「<名称>」由 <触发键> 触发（模式=<中文模式名>），当前运行权限=<管理员|UIAccess豁免|普通权限>`；`MACRO_RUN_FINISHED` 结束日志追加中文结果解释，`CancelledByRelease` 且 `HoldRepeat` 时追加改为「单击执行一次 onPress」建议。引擎 `KeyUp`/`MouseUp` 在 `ignore_third_party_injected_triggers` 开启时跳过注入假松开的取消/成对释放处理（保留物理按下集与 release_barrier 清理）。

#### 阶段 2 热修：按键识别模式前台作用域与识别期 Up 释放通道（ADR 0008）

- **主窗口前台硬门控（2026-12-31 收紧）**：`set_mouse_identification_mode(true)` 必须通过 `main_window_foreground_check`（壳层改为系统级 Win32 判定：`is_visible && !is_minimized` + `GetForegroundWindow` 非空 + PID == 当前 PID + `GetAncestor(GA_ROOT)` == 主窗口根句柄，不用 `w.is_focused()`）才置位并刷新心跳；前台为 false 时保持关闭、不延心跳、返回 `Err(ApiError { code: "IDENT_FOREGROUND_NOT_ACTIVE", message: "主窗口未处于系统前台，已保持默认鼠标行为" })`（不再静默 `Ok`，若已激活同时强制关闭）。识别激活期间轻量前台观察线程每 50ms 用同一系统级检查，失焦/最小化/隐藏即强制关闭并写日志「已自动关闭鼠标按键识别模式（主窗口失去前台），已恢复鼠标默认行为」；壳层最小化 `Resized` / `CloseRequested` 隐藏到托盘立即调用 `notify_main_window_foreground_lost()`，`WindowEvent::Focused(false)` 投递后台线程延迟 100ms 复核系统级前台、确认仍非主窗口才调用（期间 `Focused(true)` 或代次变更则取消）。返回类型仍为 `Result<(), ApiError>`（TS `null`），IR/`api.ts` 结构不变。钩子热路径通过共享原子 `IdentForegroundGate` 判定，前台门控为 false 时清残留识别掩码、不进入 `on_mouse_button_ident`、不吞右键/中键/X1/X2 且走正常路由投递（左键始终不吞）。
- **识别期物理 Up 送引擎**：`ident_consumed=true` 的 Down 仍只投 `self_test_tx`；物理 Up 额外投 `release_tx`（满则兜底 `normal_tx`），引擎只做 `physically_pressed_mouse`/`release_barrier` 清理与 `holdRepeat` 取消（`CancelledByRelease`），不启动新宏。切方案后屏障随物理 Up 清除，新方案第一次按下即可触发。
- **前端生命周期**：`createMouseIdentificationLifecycle` 心跳仅在 active && focused && visible 时续期，失焦/隐藏立即 stop 且后台 start 无效（含 start 在途 stop 竞态）；`setEnabled(true)` 抛错或返回未生效值时清理 `active=false` 与心跳并触发 `onEnableFailed`，`createMouseIdentificationController` 据此同步 `userEnabled=false` 和明确 `notice`（心跳续期失败同样停止后续心跳，避免每 5 秒弹窗刷屏），开关状态始终与后端一致；新增 `createMouseIdentificationController` 协调页面开关/窗口前台与外部事件；`stores/engine.ts` 增补 `profileChangeSeq`（监听 `engine://profile-changed`），切方案/总开关/急停立即关闭开关、停止心跳并提示，绝不 5 秒后复活，需手动重新开启；回到方案页且前台可按开关状态自动恢复。
- **安全识别按钮例外**：方案页「暂时暂停宏识别以便安全识别」按钮的总开关关闭视为内部操作（`createMasterPauseCoordinator` 内部标记跳过 `notifyMasterChanged`），成功后立即 `identController.reassert()` 重新声明识别并重置心跳，总开关关闭但识别保持生效、无自动关闭提示；其他来源总开关切换仍传播并关闭识别。后端 `set_master_enabled(false)` 语义不变，日志可能出现一次自动关闭后立即已开启，最终识别 active。

#### 阶段 0 增补：G HUB Lua 沙箱运行时模式（ADR 0009）

- **契约增量（只增不改旧字段语义）**：`core-types` 新增 `ExecutionMode`（`"staticIr" | "luaRuntime"`，缺省 `staticIr`）；`MacroDefinition`、`ParsedMacroCandidate`、`MacroSummaryDto`、`MacroDetailDto` 新增 `executionMode`（全部 `#[serde(default)]`，旧 `config.json`/旧 JSON/旧配置包缺省按 `staticIr` 加载，schema 版本保持 v1）。无新增 IPC 命令名；事件仍为 6 个（5 冻结 + `engine://key-flash`）。
- **静态/运行时降级**：`source-ghub-lua` 静态编译失败且仅含静态子集限制（全局错误仅 `LUA_UNSUPPORTED_TABLE`/`LUA_UNSUPPORTED_LOOP_KIND` 且至少含表构造错误、源码包含键鼠动作/延时 API、语法合法且唯一全局 `OnEvent`）时，返回单个 `candidateKey="runtime:main"`、`executionMode="luaRuntime"` 候选：空 `sequence` 占位、无阻塞 Error、Warning `LUA_RUNTIME_MODE`（及可选 `LUA_RUNTIME_UNSUPPORTED_API_HINT`，提示名单与运行时 stub 共用 `core_types::GHUB_RUNTIME_UNSUPPORTED_APIS` 单一事实源，包含 `EnablePrimaryMouseButtonEvents`、`CancelDefaultEvent`）。旧静态可编译脚本仍优先走原静态路径与既有候选键不变；语法错误/无 `OnEvent`/超大小/超长行/AST 护栏/旧静态测试片段仍按原规则拒绝。
- **运行时宏行为**：`MacroDefinition::validate` 要求 `executionMode=luaRuntime` 时 `sourceText` 非空且不超 2 MiB、`program` 为空 `sequence`；`apply_macro_ir_draft` / `recompile_macro_from_xmbc` / `test_macro_live` 对运行时宏返回 `CONFIG_SCHEMA_INVALID` 明确说明；`export_macro_xmbc` 返回 `ok=false` + Error `XMBC_EXPORT_UNSUPPORTED` + `message`；`dry_run_macro` 返回 `completed=false`、`actions=[]` 与说明 `notes`。
- **引擎契约增量（仅新增枚举变体与字段）**：`RuntimeRoute.runtime_macro_id: Option<String>`（运行时绑定不生成静态 IR 任务）；混用 `PressReleasePair` 绑定时仅置空运行时侧 program，另一侧静态 program 保留并建立成对任务；`RuntimeRoutingTable::from_profile_with_runtime(..., runtime_macro_ids, ...)`（旧 `from_profile` 保持签名委托空集合）；`EngineControlCommand` 新增 `StartRuntimeSession` / `RuntimeSessionActions` / `EndRuntimeSession`；`EngineNotification` 新增 `RuntimeEvent { macro_id, event, arg }` 与 `RuntimeSessionRejected { session_id, message }`（并发已满拒绝启动时发出并记 Warning `LUA_RUNTIME_CONCURRENCY_FULL`；被拒绝/已结束会话的迟到动作记节流 Warning `LUA_RUNTIME_SESSION_MISSING`）。运行时触发事件名：`MOUSE_BUTTON_PRESSED`/`MOUSE_BUTTON_RELEASED`（arg 1左/2右/3中/4X1/5X2）与 `KEY_PRESSED`/`KEY_RELEASED`（arg=VK）；方案激活/停用由宿主派发 `PROFILE_ACTIVATED`/`PROFILE_DEACTIVATED`。
- **运行时沙箱与依赖**：新 crate `ghub-lua-runtime`（依赖 `core-types` + `mlua 0.11.6`，`default-features=false, features=["lua51","vendored"]`）；沙箱仅暴露安全标准库与 G HUB API 白名单（`PressMouseButton/ReleaseMouseButton/PressAndReleaseMouseButton/PressKey/ReleaseKey/PressAndReleaseKey/Sleep/GetRunningTime/IsMouseButtonPressed/OutputLogMessage`），已知白名单外 API（`core_types::GHUB_RUNTIME_UNSUPPORTED_APIS`，含 `PlayMacro`/`SetBacklightColor`/`OutputLCDMessage`/`MoveMouse*`/`EnablePrimaryMouseButtonEvents`/`CancelDefaultEvent`）安装显式报错桩；`CancelDefaultEvent` 需在按键到达前吞键，运行时异步执行无法回改，故按不支持 API 明确报错（静态 Lua 编译器仍按 `blockOriginal` 建议支持）；内存上限 32 MiB、单次事件上限 10 分钟。
- **沙箱可终止性（验收修复）**：指令计数 hook（每 1000 条指令检查取消/截止时间）**先安装再执行顶层代码**，顶层死循环同样可被取消/超时/内存上限打断并返回明确 `Cancelled`/`TimeLimit`/`MemoryLimit`；全局 `pcall`/`xpcall` 被替换为宿主安全包装，捕获到取消/超时/内存上限/致命错误信号时以 `error(reason, 0)` 重新抛出穿透到宿主 dispatch 层（脚本无法用 `while true do pcall(...) end` 吞掉终止信号，普通 `pcall`/`xpcall` 语义不变）；`coroutine` 在禁用名单内。`Sleep` 采用持锁 condvar 等待循环消除 lost-wakeup，并受引擎同步的截止时间约束；`PROFILE_DEACTIVATED` 使用独立 500ms 时限；急停通过 `hard_stop_all` 真正置位 `hard_cancel`（覆盖正在停用的会话）立即打断 `Sleep`/死循环并跳过停用回调。运行时宏动作经引擎运行时会话账本/令牌桶/`InputSink` 发送；急停/切方案/关总开关/停止任务/错误/退出均逆序释放账本；总开关重新开启或急停后手动恢复时自动重建运行时会话。
- **日志与前端**：脚本 `OutputLogMessage` 进入运行日志（前缀 `[G HUB Lua <宏名>]`，每会话限 400 行）；前端导入预览显示「G HUB Lua 运行时脚本（沙箱）」徽章并隐藏步骤/XMBC 预览；宏详情隐藏步骤编辑/XMBC 导出/真实测试并给出原因；绑定编辑器可选择运行时宏（标注「Lua 沙箱运行时」）。


#### 阶段 1 增补：按应用自动切换方案（V1.1-2）

- **契约增量（47 个命令，旧 44 个签名/语义不变）**：
  - 新增命令 `get_auto_switch_status {}` → `AutoSwitchStatusDto { enabled, locked, lockRemainingSec?, currentForegroundProcess?, matchedProfileId?, lastAutoSwitchAt? }`；
  - 新增命令 `unlock_auto_switch {}` → `AutoSwitchStatusDto`（立即解除手动锁定并同步重新评估，命中则切换）；
  - 新增命令 `update_profile_auto_switch_rule { profileId, rule: ProfileAutoSwitchRule }` → `Profile`（保存方案规则）；
  - `EngineStatusDto` 新增可选 `autoSwitchLocked: boolean`（默认 false），`ProfileChangedEvent.source` 联合新增 `"auto"`；其余旧字段语义不变。
- **数据模型（全部 `serde(default)` 向后兼容，config schema 仍为 v1）**：
  - `Profile.autoSwitchRule { processNames: string[], excludePathSubstrings: string[] }`：进程名/通配模式（`*`/`?`，大小写不敏感，支持 `||` 分隔多个；空列表不参与规则匹配）与排除路径子串（前台 exe 完整路径包含任一子串则不匹配）；每类最多 32 条、单条 ≤260 字符、空串/空 `||` 段校验报 `CONFIG_SCHEMA_INVALID`。
  - `AppSettings.autoSwitch { enabled=true, defaultProfileId="", manualLockMinutes=30(0..=1440), foregroundPollMs=250(100..=2000) }`；`defaultProfileId` 非空但不存在时 `AppConfig::validate` 给出 Warning 并在运行时回退到 `order` 最小方案、日志记 Warning（仅一次）。
  - 纯逻辑解析在 `core_types::auto_switch`：`resolve_auto_switch_target(AutoSwitchContext)`，优先级 手动锁定 > 按 `order` 升序首个匹配规则 > 默认方案；禁用/锁定/无前台信息/本软件自身进程/目标即当前方案返回 `None`（不产生切换）。
- **前台探测与监听线程**：`win-platform::foreground` 用 `GetForegroundWindow` + `GetWindowThreadProcessId` + `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW` 探测（失败返回 `None` 不 panic，unsafe 隔离在 `win32/foreground.rs`）；`app-service` 定义可注入 `ForegroundProvider`（生产 `WinForegroundProvider`，测试注入 Mock；关闭 OS 钩子时默认 `NullForegroundProvider` 绝不读真实桌面）。独立 OS 线程 `macrobridge-auto-switch` 使用 Condvar 超时（`foregroundPollMs`）可唤醒等待；设置/规则/配置变更、`unlock_auto_switch` 立即唤醒评估；退出时快速停止并 join。
- **原子切换与锁定**：自动切换复用 `EngineControlCommand::ApplyProfileSwitch`（`source=auto`）完成世代+1、取消旧任务、逆序释放账本、Release Barrier、换路由、`engine://profile-changed`/`engine://status` 推送与运行时脚本会话切换；不抢焦点、不弹窗、不自动开启总开关/解除急停。自动切换不设置手动锁定；手动切换（`switch_profile` / `switch_profile_relative` / 全局热键 / 托盘 / 界面）才设置锁定截止时间 = 现在 + `manualLockMinutes`（0 为一直锁定直到解锁；锁定仅内存状态，重启不保留）。全局热键切方案由引擎宿主投递到单一串行工作线程 `macrobridge-hotkey-nav`，调用 `switch_profile_with_source(..., Hotkey)` 共用 `op_lock → eval_lock` 临界区并在释放 `eval_lock` 前写入手动锁定，避免热键切换被自动评估覆盖、快速连按按 FIFO 顺序生效；`autoSwitch.enabled=false` 时监听线程跳过 OS 前台探测并降频等待唤醒（设置变更/解锁立即唤醒）。
- **前端**：设置页新增「按应用自动切换」分组（启用、默认方案、锁定分钟数含 0=直到解锁说明、检测间隔）；方案配置页显示当前前台进程/命中方案/锁定剩余时间与「解除锁定」按钮（窗口不可见时停止 1s 状态轮询），并在方案面板编辑进程名/排除路径规则；`utils/autoSwitch.ts` 提供纯逻辑解析/校验/倒计时格式化并配 `node:test`。

#### 阶段 2 增补：XMBC 完整配置文件导入（V1.1-1）

- **契约增量（49 个命令，旧 47 个签名/语义不变）**：
  - 新增命令 `preview_xmbc_config_file { path }` → `XmbcConfigPreviewDto { previewToken, sourcePath, fileName, xmbcVersion, profiles: XmbcPreviewProfileDto[], summary: XmbcPreviewSummaryDto, unsupported: XmbcUnsupportedEntryDto[], diagnostics }`；只读预览、不修改配置、不运行宏；
  - 新增命令 `commit_xmbc_config_import { previewToken, selections?: string[] }` → `XmbcConfigCommitResultDto { importedProfileIds, importedMacroIds, skippedBindings, importedBindingCount }`；一次性 token（10 分钟过期/容量 8，成功失败均消费），只消费缓存快照不重读磁盘；`selections` 缺省时仅默认勾选「可导入且非 `active="false"`」的绑定（禁用项保留展示需用户手动勾选，若默认无可选项报 `CONFIG_SCHEMA_INVALID` 并说明）；未知键报 `CONFIG_SCHEMA_INVALID`，选中阻塞项报 `CANDIDATE_BLOCKED`，空选择报 `CONFIG_SCHEMA_INVALID`；V1.2 起在事务内写入任何方案/宏/绑定之前对全部待入库绑定复核 `launch_app` 外部启动授权（总开关开启且路径均在允许列表），任一未授权返回 `EXTERNAL_LAUNCH_NOT_AUTHORIZED`（`details.unauthorizedPaths`）并整笔回滚；
  - 新错误码：`XMBC_CONFIG_XML_INVALID`（XML 语法/DTD/空文件/读取失败）、`XMBC_CONFIG_VERSION_UNSUPPORTED`（缺少 `<version>` 或 major≠2）、`XMBC_CONFIG_TOO_LARGE`（>10 MiB）、`XMBC_CONFIG_LIMIT_EXCEEDED`（元素数 >200,000 或嵌套深度 >64）。
- **大小与编码（验收修复）**：XMBC 配置导入使用独立的 10 MiB 上限（`core_types::encoding::decode_source_bytes_with_limit`），与源码 2 MiB 上限分开；2～10 MiB 的合法配置正常预览，>10 MiB 提前返回 `XMBC_CONFIG_TOO_LARGE`（消息明确 10 MiB），不再被误报为编码无法识别。真实样本 fixture `fixtures/xmbc/xml/xmbcsettings-2.20.5-sample.xml` 大小 87655 字节，SHA-256 = `74510FF65AC546A7415C1F4583C626311430040AB5A998ED190DFAF89CB22BD3`（测试 `xmbc_sample_fixture_sha256_is_recorded_and_matches` 校验）。
- **解析与安全（`source-xmbc::parse_xmbc_config_xml`）**：`quick-xml 0.38` 只读解析，`Event::DocType` 直接拒绝（不处理 DTD/外部实体、不加载任何外部资源）；仅接受 `<root>` 下 `<version major="2" ...>`；`<Layers Number="N">` 决定扫描层数 `0..clamp(N,1,10)`；层后缀按钮 `{Left,Right,Middle,XLeft,XRight,TiltLeft,TiltRight,WheelUp,WheelDown}_Layer{n}`（n=1..9）按层拆分为独立方案；应用 `Enabled="false"` 跳过并记 Info；`Tilt/Wheel`、无 keys 的原生动作码（`action != 40`）、**非空** `mts` 增强元素写入 `unsupported` 兼容报告（含方案名/层/按钮/action/desc/原 keys/类别/原因）；空的 `<mts keys="" action="0" .../>` 占位不计入 `unsupported`，仅汇总为 Info 诊断 `XMBC_EMPTY_MTS_IGNORED`（真实样本 27 条空占位被过滤，报告聚焦 16 条真正不支持项）；`<Application>` 上除白名单 `Name`/`Description`/`Enabled` 外的全部属性（如 `MatchType`/`SwapButtons`/`InvertScrolling`/`ScrollLines`/`AxisLocking` 等）系统化写入 `XMBC_SETTING_UNMAPPED` 诊断，层切换设置写入 `XMBC_LAYER_SETTINGS_UNMAPPED`；按钮未映射属性（`keyaction`/`keyrepeat`/`randomisedelay`）记 `XMBC_BUTTON_ATTR_UNMAPPED`，不猜测语义。
- **映射规则**：`Left/Right/Middle/XLeft/XRight` → 触发器左/右/中/X1/X2，默认 `onPress` 单击执行一次；`blockmouse="true"` → `blockOriginal=true`（后端允许左/右键合法保存并记 Info `XMBC_LEFT_RIGHT_BLOCK`）；`active="false"` 的按钮仍解析编译为可导入绑定并记 Info `XMBC_BUTTON_DISABLED`，预览 DTO 新增 `defaultSelected: boolean`（= `importable && !disabledInXmbc`），**默认不勾选**禁用项、用户可手动勾选导入（真实样本中唯一非空 keys 均为 `active="false"`，保留数据不丢，提供「仅选 XMBC 启用项」按钮）；宏名取 `desc`（空则 `按钮（方案名）`），批次内重名自动追加 ` (2)`；方案名 `默认方案（XMBC）` / `{Description 或 Name}（XMBC）` / `{应用} · 第 N 层（XMBC）`；应用方案自动把 `Name`（`||` 分隔拆分）写入阶段 1 `autoSwitchRule.processNames`；方案 `notes` 保留来源进程/描述与层信息。
- **事务性提交**：校验上限（方案 100 / 单方案绑定 64 / 宏 1000，超出整体报 `PROFILE_LIMIT_EXCEEDED`/`BINDING_LIMIT_EXCEEDED`/`MACRO_LIMIT_EXCEEDED` 并回滚）→ 克隆配置构建新方案/宏/绑定（新 UUID；`<Default>` 空占位在 `selections=None` 时保留为空方案）→ `AppConfig::validate` → `save_to_dir` 成功才替换内存配置 → 通知自动切换与引擎路由刷新；导入的宏 `origin.adapterId="xmbc.config"`、`adapterVersion=xmbcVersion`、`sourceKind="xmbc"`、`sourceHash=sha256(keys)`，可正常 `export_macro_xmbc`/`dry_run_macro`；重复导入为追加新批次（名称自动去重 ` (2)`），不覆盖既有方案/宏；导入绝不自动切换方案、不运行宏、不改变总开关/急停状态，不抢焦点。
- **前端**：宏库左栏新增「导入 XMBC 配置（XMBCSettings.xml）」入口与预览弹窗（摘要统计、诊断列表、按方案勾选绑定、兼容报告折叠列表、`仅选 XMBC 启用项`）；`tests/xmbcConfig.test.mjs` 覆盖 Mock 预览/一次性 token/名称去重/错误分支。

#### 阶段 3 增补：按键录制器（V1.1-4）

- **契约增量（53 个命令，旧 49 个签名/语义不变）**：
  - `start_recording { options?: RecordingOptionsDto }` → `RecordingStateDto`（默认选项：`mergeGapMs=30` 范围 0..=200、`maxDurationMs=600000` 范围 1000..=3600000、`maxActions=5000` 范围 1..=20000、`ignoredKeys?` 额外忽略键名；越界/未知键名/已在录制或倒计时中报 `CONFIG_SCHEMA_INVALID`；**调用返回即进入 3 秒可取消倒计时**）；
  - `stop_recording {}` → `RecordingSummaryDto`（未录制且无停止缓冲报 `CONFIG_SCHEMA_INVALID`；倒计时中停止视为取消倒计时，返回 0 动作摘要且不产生可保存结果；自动停止后可返回同一摘要）；
  - `get_recording_state {}` → `RecordingStateDto { phase, recording, countdownRemainingMs, stopHotkey, hasRecording, elapsedMs, actionCount, ignoredCount, ignoredBreakdown, ignoredKeys, ignoredMouseButtons, warnings, truncated, mergeGapMs, maxDurationMs, maxActions }`；`phase ∈ {idle, countingDown, recording, stopped}`（`recording` 兼容字段等价于 `phase == "recording"`），`stopHotkey` 固定为 `Ctrl+Alt+Shift+F11`；
  - `save_recorded_macro { name }` → `MacroDetailDto`（倒计时/录制中/空录制/空名称报 `CONFIG_SCHEMA_INVALID`；保存成功清空录制缓冲；同名自动追加 ` (2)`）。
- **数据模型**：`MacroSourceKind` 新增 `"recorded"`；`MacroDefinition`/`MacroDetailDto` 新增可选 `recording: RecordingSummaryDto`（`durationMs`、`actionCount`、`ignoredCount`、`ignoredBreakdown`、`ignoredKeys`、`ignoredMouseButtons`、`warnings`、`truncated`、`mergeGapMs`、`maxDurationMs`、`maxActions`），旧配置缺省 `None` 向后兼容；录制宏 `origin.adapterId="recorded"`、`adapterVersion="1.0.0"`、`sourceKind="recorded"`、`sourceHash=sha256(IR JSON)`、`downgradeNotes` 记录合并阈值/警告/丢弃统计。
- **采集与核心语义（`app-service::recorder` 纯状态机 + 钩子源头录制门控）**：
  - **倒计时**：`start_recording` 后进入 `countingDown`（3000ms），倒计时期间不录制任何事件；倒计时结束由录制线程/状态查询推进自动进入 `recording`；倒计时中 `stop`/取消不产生可保存结果。
  - **录制门控（暂停宏触发）**：钩子路由新增独立 `recording_active` 门控（无前台限制）。倒计时与录制期间物理事件**不吞原键**（系统与目标应用正常收到），但**不投递会触发宏的 normal 路由**（不触发任何既有宏）；物理 Release 仍投递引擎 `release_tx` 供清理物理按下集/取消 holdRepeat；事件副本进入**有界**录制通道（容量 4096，满则累加 `record_overflow` 计数并写入 Warning/`overflow` 丢弃统计，绝不阻塞钩子或无限增长）；空闲/未录制时钩子不向录制通道投递（零事件唤醒）；`stop/急停/切方案/关闭总开关/删除配置/退出` 等路径清除门控，不残留“宏不触发”状态；录制不改变总开关与急停状态。
  - **全局停止热键与热键过滤**：默认 `Ctrl+Alt+Shift+F11`（状态 DTO/UI 明确展示）停止录制并保留结果；急停热键 `Ctrl+Alt+Shift+F12` 取消录制并丢弃半截结果；总开关 `Ctrl+Alt+M` 仅忽略。以上组合及其修饰键均不作为按键动作进入结果（仅记入 `ignored_keys` 元数据与 `app_hotkey` 丢弃统计）。
  - **自身窗口过滤**：本软件自身窗口处于前台时（如点击「停止录制」/取消按钮）普通鼠标/键盘事件不录入（计入 `self_window`），但全局停止/急停热键仍会被识别；切到目标应用/失去焦点/隐藏到托盘后正常录制（隐藏到托盘不取消录制）。
  - **保真规则**：键盘短按且无按键重叠 → `key_tap`；按住 >500ms 或与其它按键重叠（组合键如 Shift+A、Ctrl+C）→ 按真实时间顺序生成 `key_down`/`DelayMs`/`key_up`（保留修饰键效果）；鼠标短按（≤500ms）→ `mouse_click { holdMs }` 且 `holdMs` 钳制到 `[10, 500]`；鼠标长按（>500ms）→ `mouse_down` + 延时 + `mouse_up`（左右中/X1/X2 同理）；滚轮 → `mouse_wheel_vertical { clicks: ±N }`（横向滚轮 `WM_MOUSEHWHEEL` 当前版本未采集，明确不录制）；未配对抬起记 `unmatched_up`，未抬起的按下在停止时丢弃并警告（`unmatched_down`，绝不生成卡键）；>10s 按住截断并警告；延迟节点上限 600,000ms，截断写入 Warning。
  - **合并与自动停止**：相邻相同短按间隔 ≤ `mergeGapMs` 合并为 `RepeatTimes { count, steps: [tap] }`（`actionCount` 仍为原始动作次数）；达到最大时长（由 `tick`/`state(now)` 驱动，即使没有新事件也自动停止）或最大动作数自动停止并标记 `truncated` 与警告；内置忽略系统组合热键（Alt+Tab/Alt+F4/Alt+Esc `alt_combo`、Ctrl+Shift+Esc `ctrl_shift_esc`、Ctrl+Alt+Del `ctrl_alt_del`、Win 组合 `win_combo`，同时丢弃组合中的修饰键）与可配置 `ignored_keys`（`ignored_key`）。
  - **清理路径**：急停、切换方案（含热键/自动切换）、关闭总开关、删除宏/方案/绑定/层、退出流程均取消进行中的录制/倒计时并清门控；已停止待保存的结果不受影响。
- **前端**：宏库新增「按键录制（录制为宏）」入口与弹窗（3 秒倒计时提示与「取消倒计时」按钮、停止热键展示、200ms 状态轮询且弹窗关闭/窗口隐藏停止、忽略统计/警告/截断提示、保存为宏）；宏列表/来源筛选/绑定选择器支持「按键录制」；宏详情 Tab A 展示录制元数据与警告；`utils/recorder.ts` 纯工具（`resolveRecordingPhase`/倒计时文案/新丢弃分类中文化）与 `tests/recorder.test.mjs` 覆盖 Mock 倒计时/取消/保存流程。

#### 阶段 4 增补：按住临时层 / Fn 层（V1.1-4）

- **契约增量（56 个命令，旧 53 个签名/语义不变）**：
  - 新增 `create_profile_layer { profileId, name, holdTrigger }` → `ProfileDto`；
  - 新增 `update_profile_layer { profileId, layerId, name, holdTrigger }` → `ProfileDto`（不改变层 id 与层内绑定）；
  - 新增 `delete_profile_layer { profileId, layerId }` → `ProfileDto`；
  - 扩展 `upsert_binding { profileId, binding, layerId? }` → `ProfileDto` 与 `remove_binding { profileId, bindingId, layerId? }` → `ProfileDto`：`layerId` 缺省/`null` 为基础层绑定，非空表示写入/删除该临时层内绑定；旧调用无需改动；
  - 新错误码 `LAYER_NOT_FOUND`（临时层 id 不存在）。
- **数据模型（`core-types`，向后兼容）**：`Profile` 新增 `#[serde(default)] layers: Vec<ProfileLayer>`；`ProfileLayer { id, name, holdTrigger, bindings, createdAt, updatedAt }`。`holdTrigger` 仅允许鼠标 `Middle`/`X1`/`X2`（`Left`/`Right`/键盘组合报 `CONFIG_SCHEMA_INVALID`）；每方案最多 `MAX_LAYERS_PER_PROFILE = 5` 层（由于层触发键必须唯一且仅 3 个可用鼠标键，实际最多 3 层），每层绑定上限沿用 `MAX_BINDINGS_PER_PROFILE = 64`；层名非空且 ≤ `MAX_LAYER_NAME_CHARS = 40` 字符、同方案内不可重名（服务层拒绝）；层 id 非空唯一；层触发键不得同时出现在基础绑定、其他层触发键或任意层内绑定中（`BINDING_TRIGGER_CONFLICT`）；层内绑定校验与基础绑定一致（宏存在、触发器唯一、成对模式分支、repeatIntervalMs 范围等）；旧配置缺 `layers` 按空列表加载。宏引用/悬空引用/删除宏清理（`macroReferences`/`danglingReferences`/`remove_macro_references`）、方案复制（`duplicated`）与配置包导入（`merge_bundle`）均已覆盖临时层。
- **运行时路由与引擎**：`RuntimeRoutingTable` 新增 `layers: Vec<RuntimeLayerRoute>`（`layerId`/`layerName`/`holdButton`/`mouseRoutes`/`keyboardRoutes`），`RuntimeRoute` 新增 `layerId`；`from_profile(_with_runtime)` 构建基础路由与各层 overlay 路由。钩子同步路径 `SuppressionState` 跟踪当前按住的层触发键（同一时间仅一层，已有层按住时再按另一层触发键被忽略但仍吞掉并成对清理）；层触发键在 `triggersEnabled` 时**始终吞掉**并成对闭合掩码；普通触发器命中当前层绑定按层绑定 `blockOriginal` 决定，未覆盖时回退基础绑定；`clear_all_suppression` 同时清空层状态。引擎按事件流维护 `active_layer`（绑定 `profile_generation`），层内任务记录 `layerId`（`RunningTaskDto.layerId`）；`EngineStatusDto` 新增可选 `activeLayerId`/`activeLayerName`（`EngineRuntimeStats` 同名字段）。`OnPress`/`HoldRepeat`/`Toggle`/`PressReleasePair` 在层内沿用基础语义并按 `(layerId, trigger)` 隔离任务；**松开层触发键**时清空层状态、取消该层发起的 `HoldRepeat`/`Toggle` 任务（`CancelledByRelease`）并释放账本，基础层已运行任务不受影响，随后把其它仍按住的物理键加入释放屏障直到其物理松开才允许重新触发；切方案、急停、总开关关闭、路由热更新（层增删/改绑）、`UpdateSettings`（引擎侧 `update_settings` 清空 `active_layer`，与 service 清空钩子吞键状态保持一致）、开启/处于按键识别模式（service 走 `clear_suppression` 清空路径，钩子识别分支同时清空 `active_layer_trigger`）均清空层状态并安全释放；`AppService` 在层 CRUD/层内绑定变更后热更新路由、清空钩子吞键状态并同步沙箱运行时；沙箱运行时宏绑定同样支持放在层内。
- **前端**：方案配置页新增「按住临时层（Fn 层）」区域（层列表/新建/编辑/删除、层触发键仅中键/X1/X2、每层层内绑定列表复用 `BindingEditorModal` 支持 layer 作用域、`utils/layers.ts` 纯校验与冲突列表）；顶栏与方案页显示当前生效层徽章；Mock 实现全部层命令与作用域校验；`tests/layers.test.mjs` 覆盖工具函数与 Mock 流程。

#### 阶段 5 增补：开机自启接线与性能基准（MVP 收尾）

- **契约与命令数量不变（56 个命令）**：`update_settings` 语义增强——当 `launchAtStartup` 相对当前配置发生变化时，先同步系统启动项（true：写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 值名 `MacroBridge`，数据为带双引号的当前可执行文件全路径 `"<exe>"`、不带参数；false：删除该值），再更新热键/落盘配置；同步失败立即返回 `CONFIG_IO_FAILED` 且内存与磁盘设置保持旧值（`draft` 未提交，已改动的热键/启动项尽力回滚）。`launchAtStartup` 未变化时不重复写注册表；只读配置模式在入口处返回 `CONFIG_READ_ONLY`，不触碰系统启动项。
- **启动对齐**：`AppService::start` 在服务就绪后按当前 `launchAtStartup` 做一次 best-effort 对齐（true 写入/更新、false 移除）；只读模式跳过并记 `CONFIG_READ_ONLY` Warning；对齐失败仅写 Warning 日志，不阻塞启动。
- **win-platform 新模块 `startup`**：`RUN_KEY_PATH`/`RUN_VALUE_NAME` 常量、纯函数 `format_run_command`（校验绝对路径、拒绝空/双引号/NUL/相对路径，返回 `"<exe>"`）、`validate_run_command`、`current_exe_command`、`StartupItemWriter` trait（`enable`/`disable`）与生产实现 `WinStartupItemWriter`；注册表读写封装在 `win32/registry.rs`（`#![allow(unsafe_code)]` + 每处 `// SAFETY:` 中文说明，失败返回错误码不 panic）；真实注册表往返测试标 `#[ignore]`，自动测试通过 trait Mock 验证且绝不触碰真实注册表。
- **前端**：设置页 `launchAtStartup` 文案改为真实行为说明（HKCU Run 值名 `MacroBridge`、带引号当前 exe 全路径、不带参数、关闭移除、建议安装稳定路径如 Program Files）。
- **性能基准**：新增 Criterion 基准 `source-xmbc/benches/parse_100kb.rs`、`source-ghub-lua/benches/parse_100kb.rs`、`engine/benches/interpreter.rs`、`profile-store/benches/config_io.rs`，以及独立端到端探针 `app-service/examples/mvp_perf_probe.rs`（QpcClock 统计 P50/P95/P99）；实测结果与未覆盖项见 `docs/benchmarks-mvp.md`。基准仅作为 dev-dependency/bench/example，不进入普通 `cargo test` 与发布产物。


#### V1.2 增补：媒体/音量/浏览器键与受控外部程序启动（ADR 0010）

- **媒体/音量/浏览器键（14 个）**：`keys.rs` 新增 `MEDIANEXT`/`MEDIAPREV`/`MEDIASTOP`/`MEDIAPLAY`（VK `0xB0..=0xB3`）、`VOLUMEMUTE`/`VOLUMEDOWN`/`VOLUMEUP`（VK `0xAD..=0xAF`）、`BROWSERBACK`/`BROWSERFORWARD`/`BROWSERREFRESH`/`BROWSERSTOP`/`BROWSERSEARCH`/`BROWSERFAVORITES`/`BROWSERHOME`（VK `0xA6..=0xAC`）；全部 `scan_code=0`、`extended=true`，扫描码模式自动回退 VK。`is_extended_vk` 覆盖 `0xA6..=0xB3`，`{VKC:n}` 与 `resolve_key_ref` 反查一致。
- **新增 IR 节点**：`launch_app { path, style }`（`LaunchStyle` 5 值），`KNOWN_IR_NODE_TYPES` 17 项；旧版本加载含该节点的配置返回 `IR_UNKNOWN_NODE_TYPE`（明确报错，不静默跳过）；`irVersion` / `schemaVersion` 不变。
- **新增设置字段**（`AppSettings`，均 `#[serde(default)]` 向后兼容）：
  - `externalLaunchEnabled: bool = false`（默认关闭的总开关）；
  - `externalLaunchAllowedPaths: Vec<String> = []`（最多 32 条；`validate()` 要求每条为已规范化绝对 `.exe` 路径、大小写不敏感去重、≤ 1024 字符）。
  - `update_settings` 若收到与当前值不同的上述两个字段返回 `CONFIG_SCHEMA_INVALID`，授权变更只能经下列 4 个专用命令。
- **新增命令（4 个，总命令 60）**：`prepare_external_launch_authorization { path } → ExternalLaunchAuthorizationPreviewDto { normalizedPath, fileName, fileSizeBytes, warning }`；`authorize_external_launch { path } → AppSettings`；`revoke_external_launch { path } → AppSettings`；`set_external_launch_enabled { enabled } → AppSettings`。全部经 `mutate_config` 事务写盘（`persist_lock` 原子发布）；只读模式返回 `CONFIG_READ_ONLY`；`resolve_existing_exe_path` 校验文件存在、普通文件、非符号链接/重解析点、`canonicalize` 一致。
- **配置包隔离**：导出 JSON 不含任何授权字段；`preview_import_bundle` 与 `merge_bundle` 追加 `BUNDLE_EXTERNAL_LAUNCH_RESET` Info 诊断；`merge_bundle`/`commit_import_bundle` 强制重置本机授权为关闭 + 空列表，绝不继承。
- **保存/编辑/导入防护**：`save_macro_candidate`/`save_macro_candidates`/`apply_macro_ir_draft`/`recompile_macro_from_xmbc`/`commit_xmbc_config_import` 遇到未授权 `launch_app` 返回 `EXTERNAL_LAUNCH_NOT_AUTHORIZED`（`details.unauthorizedPaths` 与 `details.externalLaunchEnabled`）；`commit_xmbc_config_import` 整笔回滚不写入任何方案/宏/绑定。`source-xmbc::config_xml` 把候选非 Error 诊断（含 Warning `XMBC_RUN_REQUIRES_AUTHORIZATION`）并入 `XmbcPlanBinding.diagnostics` 供预览展示，Warning 不影响 `importable()`。
- **引擎与运行时**：`EngineNotification::LaunchAppRequested { taskId, macroId, path, style }`；引擎不调用 OS API、不阻塞。`EngineHostContext.externalLaunchQueue` 非阻塞入队容量 64，满/断开记录 Error `EXTERNAL_LAUNCH_QUEUE_FULL`；`LaunchQueue` 带 `AtomicU64` 代次，急停/关总开关/切方案/退出调用 `invalidate()` 使已入队未处理请求失效（工作线程比对代次不一致时不调用启动器并写 Warning `EXTERNAL_LAUNCH_DENIED`）；后台线程 `macrobridge-ext-launch` fail-closed 复核（总开关、允许列表、路径规范化、运行时文件校验；仅 ASCII 大小写不敏感比较），拒绝写 Warning `EXTERNAL_LAUNCH_DENIED`，成功写 Info `EXTERNAL_LAUNCH_ALLOWED`，失败写 Warning `EXTERNAL_LAUNCH_FAILED`；同一路径 60 秒滚动窗口最多 6 次，超限 Warning `EXTERNAL_LAUNCH_RATE_LIMITED`。
- **平台启动器**：`win-platform::launcher::WinExternalLauncher` → `CreateProcessW(lpApplicationName=完整绝对路径, lpCommandLine=NULL)`，不经 shell、不拼参数；`hidden` 用 `SW_HIDE + CREATE_NO_WINDOW`，`normal`/`maximized`/`minimized`/`noActivate` 用对应 `SW_*`；启动后立即关闭句柄不等待进程；真实启动测试 `#[ignore]`，自动测试注入 Mock `ExternalLauncher`。
- **前端**：`ExternalLaunchAuthModal.vue` 两步确认（步骤 1 `prepare` 校验；步骤 2 展示完整规范化路径/文件名/大小/风险提示，勾选风险确认后才可点击确认并调用 `authorize_external_launch`，可同时开启总开关；取消不调用后端；开启总开关也复用其 `enableOnly` 模式先勾选风险确认）；设置页「外部程序启动（高风险）」区块显示总开关/允许列表/逐条撤销/添加授权；`MacroSourceTab` 导入含 `launch_app` 候选前检测并弹出该弹窗引导，完成后自动重试导入；Mock 同步实现 4 个新命令、路径/授权重置语义、写入路径（保存/应用草稿/重编译/XMBC 配置导入）授权拒绝与 RUN 预览绑定；前端与 Mock 路径比较同样仅 ASCII 大小写不敏感。

---

## 8. 错误码总表

### 8.1 PRD 19.2 基线错误码（常量全在 `core_types::error_codes`）

- 输入层：`INPUT_TOO_LARGE`、`INPUT_ENCODING_INVALID`
- XMBC：`XMBC_UNKNOWN_TAG`、`XMBC_UNSUPPORTED_TAG`、`XMBC_RUN_DISABLED`（历史常量保留，V1.2 起不再返回）、`XMBC_RUN_PATH_INVALID`、`XMBC_RUNADM_UNSUPPORTED`、`XMBC_RUN_REQUIRES_AUTHORIZATION`（Warning）、`XMBC_BAD_PARAM`、`XMBC_DANGLING_MODIFIER`、`XMBC_MALFORMED_BRACE`、`XMBC_UNVERIFIED_TAG`（常量保留，`{PRESS}`/`{RELEASE}` 正式支持后当前无触发路径）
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
| `LAYER_NOT_FOUND` | Error（阶段 4） | 临时层（Fn 层）ID 不存在 |
| `MACRO_NOT_FOUND` | Error（命令）或 Warning（加载路由降级禁用） | 宏不存在；在 `RuntimeRoutingTable::from_profile` 中以 Warning 发出 |
| `MACRO_LIMIT_EXCEEDED` | Error | 宏库超过 1000 个 |
| `BUNDLE_FORMAT_INVALID` / `BUNDLE_VERSION_UNSUPPORTED` | Error | 配置包标识/版本非法 |
| `IMPORT_PREVIEW_NOT_FOUND` | Error | `previewToken` 未知、过期或已消费 |
| `ADAPTER_UNKNOWN` | Error | 显式指定了未注册的 `adapterId` |
| `ADAPTER_SELECTION_REQUIRED` | Info | `parse_source` 自动识别无明确胜者且用户未指定适配器时的提示（不执行编译） |
| `REQUEST_CANCELLED` | Error | 长任务被取消（前端可静默或提示“已取消”，不弹错误红框） |
| `IDENT_FOREGROUND_NOT_ACTIVE` | Error | `set_mouse_identification_mode(true)` 开启或心跳续期时系统前台不属于主窗口窗口树；后端不置位/不延心跳并返回错误，前端回落 `active=false`、`userEnabled=false` 并提示一次 |
| `HOOK_INSTALL_FAILED` | Error | 安装钩子失败（权限或会话受限） |
| `UAC_CANCELLED` / `ELEVATION_FAILED` | Error / Info（用户主动取消可用 Info 提示） | UAC 取消（Win32 1223）/ 提权失败（当前进程保持运行不退出） |
| `EXTERNAL_LAUNCH_NOT_AUTHORIZED` | Error | 保存/编辑含 `launch_app` 的宏时总开关未开启或路径不在允许列表 |
| `EXTERNAL_LAUNCH_INVALID_PATH` | Error | 授权相关命令路径非法（不存在/非普通 `.exe`/重解析点/`canonicalize` 不一致/语法违规） |
| `EXTERNAL_LAUNCH_DENIED` | Warning（日志码） | 运行时 fail-closed 拒绝启动（总开关/允许列表/运行时文件校验不通过） |
| `EXTERNAL_LAUNCH_ALLOWED` | Info（日志码） | 运行时授权通过并已调用启动器 |
| `EXTERNAL_LAUNCH_RATE_LIMITED` | Warning（日志码） | 同一路径 60 秒滚动窗口超过 6 次启动 |
| `EXTERNAL_LAUNCH_FAILED` | Warning（日志码/命令错误） | 平台层启动失败或当前实例未注入启动器 |
| `EXTERNAL_LAUNCH_QUEUE_FULL` | Error（日志码） | 外部启动请求队列已满或工作线程已断开 |
| `BUNDLE_EXTERNAL_LAUNCH_RESET` | Info（诊断码） | 配置包导入预览/合并提示已强制重置本机外部启动授权 |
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
   - 含 `expectErrorCodes` 的 blocked 候选**默认校验不允许导入**：除验证 `has_errors()` 为 true 外，还应顺带断言其 `program` 为空 `sequence`（`root` 是 `sequence` 且 `steps.is_empty()`）且 `preview_steps.is_empty()`（ADR 0003），确保 Lua 适配器确实调用了 `mark_blocked()` 或等价逻辑。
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
- 运行时（阶段 0 新增，ADR 0009）：`mlua 0.11.6`（`default-features = false, features = ["lua51", "vendored"]`，Lua 5.1 语义，仅 `ghub-lua-runtime` 与 `app-service` 使用）。
- 平台/并发：`windows 0.101.0`（阶段 5 增补 features `Win32_System_Registry`、`Win32_System_ProcessStatus`）、`arc-swap 1.9.5`、`crossbeam-channel 0.5.17`（注意 crate 导入名为 `arc_swap`）。
- 存储/测试：`uuid 1.30.0`（`v4`, `v7`, `serde`）、`tempfile 3.27.0`（dev）、`proptest 1.12.0`（dev；如 Agent C 需要跑场景 JSON 解析也可加 `serde_json` dev-dep）、`criterion 0.5.1`（阶段 5 dev/bench，`default-features=false, features=["cargo_bench_support"]`）。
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

**阶段 1 并行期间注意**：上面 `--all` / `--workspace` 命令**只供总指挥在阶段 0/2/3 统一执行**。阶段 1 各子 Agent 并行开发时严格使用 1.2 节规定的**包级命令**（`fmt -p <pkg>`、`clippy -p <pkg> --all-targets -- -D warnings`、`test -p <pkg>`）；前端 Agent F 跑 `pnpm --dir apps/desktop typecheck`、`lint`、`build`。
