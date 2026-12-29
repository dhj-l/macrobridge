# ADR 0002：阶段 0 对 PRD 个别条款歧义的契约解释与补充决策

- 状态：已接受（向总指挥/用户显式报备，不悄悄改变对外行为）
- 依据：PRD 0 第 3、4 条（细节按优先级自行决策并在 `docs/adr/` 记录，不悄悄改变对外行为）

## 1. `save_macro_candidate` 返回值与批量注释的张力

PRD 16.2 写：`save_macro_candidate(req: SaveCandidateRequest) -> MacroDetailDto（批量勾选候选可一次传多条事务性导入）`。
若单个命令既返回单个 `MacroDetailDto` 又接收多条候选并只返回第一条宏详情，批量导入的其余宏结果会丢失，调用方也无法获取新分配的宏 ID。

**决策**：
- **保留** PRD 原命令 `save_macro_candidate(req: SaveCandidateRequest) -> MacroDetailDto` 签名完全不变，`SaveCandidateRequest` 字段为 `{ input, adapterId, options, item: { candidateKey, name? } }`（对应单条候选）。
- **新增** `save_macro_candidates(req: SaveCandidatesRequest) -> MacroDetailDto[]`（字段 `items: [{ candidateKey, name? }]`）专门承担 PRD 注释要求的“多条一次事务性导入”：后端在一个存储事务内校验所有 `candidateKey` 存在且无 Error，任一不满足全部回滚，成功一次性原子落盘并返回全部新宏详情。
- 前端 Tab A “导入选中宏到宏库” 按勾选数量选择：1 条可调任一命令，≥2 条调 `save_macro_candidates`。

## 2. 新增 `cancel_request` 命令

PRD 16.1 要求“耗时 command 支持取消（传入 `requestId`，提供 `cancel_request` 或内部 Drop 取消标记）”，但 16.2 命令表未列 `cancel_request`。
**决策**：在冻结契约中显式提供 `cancel_request(requestId: string) -> ()`，与 `ParseOptions.requestId` 配套（Mock 与 Rust 契约均已包含），满足 16.1 明文选项。
**ADR 0003 补充**：取消标记统一存放于 `core_types::cancel` 共享取消注册表（`request_parse_cancel` / `is_parse_cancelled` / `CancelFlagGuard`）；Agent A/B 的 `parse` 按检查点查询并在取消时返回 `cancelled_outcome`，`app-service` 映射为 `ApiError(code="REQUEST_CANCELLED")` 并通过 `CancelFlagGuard` 保证正常/异常退出均清理标记。

## 3. PRD 12.1 与 12.5 对 `masterEnabled` 初始值的协调

- PRD 12.1：首次启动自动创建“默认方案”（`masterEnabled = true` 但无绑定即无副作用）。
- PRD 12.5：`restoreMasterStateOnLaunch` 默认 `false`（启动后总开关关闭，需要用户手动开启一次），且持久化保留 `masterEnabled`。
**决策**：两者同时遵守——`AppConfig.masterEnabled` 持久化字段在新配置中默认 `true`（反映持久化偏好与 12.1 示例）；引擎启动时的**运行时** `master_enabled` 由 `app-service` 按 `persistedMasterEnabled && settings.restoreMasterStateOnLaunch` 计算（默认启动后总开关处于关闭/Paused 状态，顶栏显示关闭，符合 12.5 安全预期）。急停发生时持久化 `masterEnabled` 同步置 `false`。

## 4. Lua 部分分支受阻在 `ParseOutcome` 中的表达

PRD 9.4 要求“第 4 键分支动态循环失败，标为 `blocked` 并附完整 Error 诊断，其他无错第 5 键分支仍可独立导入，并在报告顶部显著提示部分分支未通过”；而 `ParsedMacroCandidate` 字段列表（PRD 14.1）无独立 `blocked: bool` 字段。
**决策**：
- 受阻候选保留在 `candidates` 中，以其 `diagnostics` 中 `severity == "error"` 的存在作为“含 Error / 不可导入”判据（前端渲染状态“编译未通过”，禁用其复选框或拦截导入，并在卡片上显示 `suggestedFix` 按钮）。`core_types::ParsedMacroCandidate::has_errors()` 提供统一判断。
- 全局 `ParseOutcome.diagnostics` 对这类局部失败仅追加**一条 Warning**（code `LUA_PARTIAL_BRANCH_BLOCKED`），不放 Error，从而区分“部分分支受阻（其余可用）”与“全局语法/结构失败（全部不可用）”。
- **ADR 0003 收紧**：受阻候选的 `program` **一律为空 `sequence`**、`preview_steps` 为空、`estimated_leaf_actions = 0`、`xmbc_preview.exportable = false`（可用 `ParsedMacroCandidate::mark_blocked()` 保证），**禁止把半途编译出的部分 IR 放进 `program` 展示成可执行预览**；错误与 `SuggestedFix` 只放候选 `diagnostics`。
- 真正的后端落盘安全防线在 `save_macro_candidate(s)`：即便前端被绕过，后端重新解析源文本并检查候选无 Error 才允许写入，绝不把部分编译的残缺 IR 保存成可执行宏。

## 5. `New/Switch` 方案名称重复策略

PRD 12.2 允许“不允许重名，或重名时自动追加序号”二选一。
**决策**：统一采用“自动追加序号”体验（`unique_name` 追加 ` (2)`、` (3)`…；空名称自动生成 `未命名方案 N`），减少打断流程的报错弹窗；空名称与重名规则写入契约供前后端一致使用。

## 6. 输入坐标与扫描码扩展编码约定

- G HUB 整数扫描码参数按 PRD 9.7 为 Set 1 扫描码（`30` = `A`），对 E0 扩展键（`RCTRL`、方向键、`NUMENTER` 等）约定使用 `0x100 | 扫描码` 编码（如 `0x11D` = `RCTRL`），其余整数报 `LUA_UNKNOWN_SCANCODE`。该约定同时写入 `core-types::keys` 函数文档与单元测试。
- **`KeyRef::ScanCode` 与 G HUB 整数扫描码区分（ADR 0003）**：`KeyRef::ScanCode { code, extended }` 是内部 IR 的直接扫描码表示（`code` 合法范围 `1..=255` 任意值，`extended` 单独给布尔标志，不要求命中键名表；未命中表时 `resolve_key_ref` 得 `vk=0`），而 G HUB Lua 的整数参数仍走 `resolve_ghub_scancode` 的严格白名单表（`0x100|code` 表 E0 扩展）不变。键盘热键触发器始终要求解析出非 0 VK。
- **`PAUSE`/`PRTSCN` 扫描码（ADR 0003）**：两者 `scan_code` 均为 `0`（避免 `PAUSE` 的 `0x45` 误触 NUMLOCK、`PRTSCN` 单字节 `0x37` 错误），扫描码模式回退 VK。
- `key_tap` / `mouse_click` 的 `holdMs` 由 XMBC 与 Lua 适配器显式写入解析时生效值（默认 `clickHoldMs` = 10），保证 IR 快照字段形状确定、跨来源一致；执行器遇到 `holdMs` 为 `None` 时回退宏 `defaults.clickHoldMs`（手动编辑 IR 或未指定时兼容）。

## 7. 文件所有权补充

PRD 21.2 表格未单列 `fixtures/config/` 的所有者。**补充指定 Agent E（`profile-store`）负责 `fixtures/config/`**（与配置 Schema、原子读写测试直接相关），阶段 0 已放入 `v1-valid.json`、`corrupt-truncated.json`、`future-schema.json` 三个冻结格式示例，Agent E 在阶段 1 扩充。
