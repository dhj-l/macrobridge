# ADR 0003：阶段 0 第三方审查后的契约修订补丁（进入阶段 1 前生效）

- 状态：已接受（总指挥亲自修订，随阶段 1 并行开发基线提交）
- 依据：
  - 第三方对阶段 0 的代码与契约审查意见（用户指令《阶段 0 契约修订补丁》第 1～8 条）。
  - 官方 XMBC 2.20.5 静态资源核验摘录：`D:\dhj\2026-12-29-15-38-33\XMBC-2.20.5-官方标签核验摘录.md`（便携包 SHA-256 `383079c809a50d1c375c5751e085efa871905adc775817c27d75eb471d70f4e3`；仅静态读取 UTF-16LE 资源与 `Simplified_Chinese.xmbclp`，**未运行 `XMouseButtonControl.exe`**）。

> 本 ADR 优先级高于 PRD 7.2 / 8.2 / 8.4 中与之冲突的旧表述及 ADR 0001/0002 的旧条目（对应条目已就地修订并指向本文件）。

## 1. 键表与键盘发送契约（`keys.rs` / `input.rs` / `config.rs`）

1. **`PAUSE` 与 `PRTSCN` 扫描码改为 `0`（VK 回退）**：
   - `PAUSE` 若用单字节 `0x45` 会与小键盘 `NUMLOCK`（`0x45`）冲突并误触 NumLock；真实硬件序列是 `E1 1D 45`，单键扫描码无法表达。
   - `PRTSCN` 真实硬件序列为 `E0 2A E0 37`（松开 `E0 AA E0 B7`），单字节 `0x37` 会误触小键盘 `*`。
   - 因此键表中 `PAUSE.scan_code = 0`（VK `0x13`）、`PRTSCN.scan_code = 0`（VK `0x2C`，`extended = true` 供 VK 模式扩展标志使用），扫描码模式自动回退 VK 并记一次性 Warning。
   - 顺带修正 `by_vk[0x0D]` 优先级：`RETURN` 先于 `NUMENTER` 入表，使 `VirtualKey(0x0D)` 默认对应普通回车（`extended=false`），命名 `NUMENTER` 仍为 `extended=true`。
2. **`KeyRef::ScanCode` 允许 `1..=255` 任意扫描码**：
   - `ProgramValidator` 不再要求扫描码命中键名表；`resolve_key_ref` 对未命中表的 `(code, extended)` 返回 `ResolvedKey { vk: 0, scan_code: code, extended, canonical_name: None }`；`0` 与 `>255` 仍返回 `None`。
3. **`InputSink` 键盘发送优先级（冻结）**：
   - 显式 `KeyRef::ScanCode { code, extended }`：**永远按扫描码发送**（`KEYEVENTF_SCANCODE`、`wScan = code`，`extended` 为 true 时加 `KEYEVENTF_EXTENDEDKEY`），**不受 `SendMeta.keyboard_mode` 为 `VirtualKey` 覆盖**。
   - `KeyRef::Named` / `KeyRef::VirtualKey`：按 `SendMeta.keyboard_mode` 发送（`VirtualKey` 用 VK 并处理扩展位；`ScanCode` 用解析出的非 0 `scan_code`，`scan_code == 0` 时回退 VK + 一次性 Warning）。
4. **键盘触发器仍要求非 0 VK**：
   - `TriggerSpec::KeyboardHotkey` 的 `validate()` 若解析出 `vk == 0` 报 `CONFIG_SCHEMA_INVALID`（纯未知扫描码无法与钩子 VK 事件匹配）。
   - `HotkeyCombo::lookup_key`、`TriggerSpec::equivalence_key`、`TriggerSpec::keyboard_lookup_key` 对 `vk == 0` 一律返回 `None`，绝不生成 `vk=0` 的查表键。

## 2. 冷路径共享取消注册表（`core_types::cancel`）

- 在 `core-types` 新增 `CancellationRegistry` 与全局单例函数 `request_parse_cancel` / `is_parse_cancelled` / `clear_parse_cancel`，以及 RAII 守卫 `CancelFlagGuard` 和标准构造器 `cancelled_outcome` / `is_cancelled_outcome`（不修改 `MacroSourceAdapter::parse` 签名）。
- 协议（`api-contract.md` 2.2 节有完整时序）：
  - `cancel_request` 调 `request_parse_cancel(requestId)`（幂等）。
  - Agent A/B 的 `parse` 在开始解析、每个候选之间及长循环内定期检查 `options.request_id`；命中即返回 `cancelled_outcome`（`candidates` 为空、`diagnostics` 含唯一 Error `code="REQUEST_CANCELLED"`）。
  - `app-service` 的 `parse_source` 在工作线程闭包首行创建 `CancelFlagGuard::new(options.request_id.clone())`（Drop 时清除标记，正常返回和 panic unwind 都不泄漏；**构造时不预先清除标记**，保证“先 `cancel_request` 预取消、后 `parse_source` 立即取消”生效）；检测到取消 `ParseOutcome` 时返回 `Err(ApiError::from_diagnostics(outcome.diagnostics))`（code 为 `REQUEST_CANCELLED`）。

## 3. XMBC 解析与导出契约修订（官方静态核验驱动）

1. **新增官方已核验标签**：
   - `{SC:n}` / `{SCE:n}`（`n ∈ 1..=255`）→ `KeyRef::ScanCode`（`extended` 分别 `false`/`true`）；属于可点击按键目标，会消费 `pending_modifiers` 与 `{HOLDMS}`。
   - `{NUM/}` → `NUMDIV`。
   - `{MADD:x,y}` → `mouse_move_relative { dx, dy }`（`x,y` 整数，单轴绝对值 ≤ 1,000,000）；导出 `mouse_move_relative` 为 `{MADD:dx,dy}`。**删除“相对位移不可导出为 XMBC”的旧约定**（修订 ADR 0001 2.3，覆盖 PRD 8.4 第 3 条旧列举）。
   - `{TILTL}` / `{TILTR}` 已官方核验 → `mouse_wheel_horizontal` 导出为对应标签按格重复。
2. **`{CLEAR}` 语义修正**：官方原文为 `Clears any modifier tags {CTRL},{ALT} etc.`，因此 XMBC `{CLEAR}` **只清空解析器 `pending_modifiers`，不生成 `release_modifiers` 节点**；断言 `"{CTRL}{CLEAR}A"` 与 `"A"` 编译 IR 完全一致（覆盖 PRD 7.2/8.2 中 `{CLEAR}` → `release_modifiers` 的旧表述；IR `release_modifiers` 类型本身保留供手动编辑）。IR `release_modifiers` 无对应纯 XMBC 标签，导出时报 `XMBC_EXPORT_UNSUPPORTED`。
3. **诚实记录核验边界**：
   - `{PRESS}`/`{RELEASE}`：官方 2.20.5 字符串已确认存在，但因作用域动态语义未做官方真机行为测试，MVP **继续保守拒绝**（`XMBC_UNVERIFIED_TAG`），Fixture `xmbc-unverified-press-release-blocked-until-verified` 保持不变。**（后续修订：该保守拒绝已由 ADR 0007 升级为正式支持，解析规则、配对强校验与导出往返以 ADR 0007 为准。）**
   - `{ENTER}`、`{ESC}`、`{LCTRL}`：**不标为官方已核验别名，XMBC 标签解析器不支持**（返回 `XMBC_UNKNOWN_TAG`）。注意 `keys.rs` 的内部键名别名（供 `KeyRef::named` / Lua 使用）不开放给 XMBC 花括号标签白名单。
   - 官方示例 `{WAITMS100}` 视为漏冒号笔误，不支持无冒号语法（按 `XMBC_UNKNOWN_TAG` 拒绝）。
   - `{XMB1}`/`{XMB2}` 源自官方原文 `{MB4/XMB1}`、`{MB5/XMB2}` 并列写法：作为兼容别名支持（给 Info 建议用 `{MB4}`/`{MB5}`），不标为官方独立标准标签名。
4. **普通裸字符与导出确定性**：
   - 种子 Fixture `xmbc-prd24-1`（`{CTRL}C` → `key_tap(Named("C"))`）与 `xmbc-pending-modifiers-only-next-key`（`AB` → `key_tap(A)`、`key_tap(B)` 无额外 Shift）明确：**XMBC 裸 ASCII 字母（`a-z`/`A-Z`）统一映射为 `KeyRef::named(大写字母)` 的 `key_tap`，不自动附加 `LSHIFT`**（与官方示例 `{CTRL}A{CTRL}S` 一致；需要 Shift 时显式写 `{SHIFT}`）。裸数字 `0-9` → `Named("0".."9")`，裸空格 `' '` → `SPACE`；其余标点走 `ascii_char_to_stroke`（`shift=true` 时包一层 `LSHIFT` down/tap/up）。
   - **导出精确 peephole 规则**（解决种子第 1 条 `exportOk:true` 与导出规则的冲突，不篡改原 Fixture 预期）：
     - 紧邻三元组 `key_down(键盘修饰键 M)` + `key_tap(K, holdMs)` + `key_up(M)`（其中 M 属于 Ctrl/Alt/Shift/Win 8 个修饰键且 K 为可用单个 XMBC 键标签表示的非修饰可点击键）导出为 `{M标签}{HOLDMS:holdMs}键标签`（`M` 标签映射：`LCTRL→{CTRL}`、`RCTRL→{RCTRL}`、`LALT→{ALT}`、`RALT→{RALT}`、`LSHIFT→{SHIFT}`、`RSHIFT→{RSHIFT}`、`LWIN→{LWIN}`、`RWIN→{RWIN}`；**不省略 `HOLDMS`**，以保证再解析回 IR 时逐字段完全一致）。
     - 其余无配对或跨多步的裸键盘 `key_down`/`key_up` 仍报 `XMBC_EXPORT_UNSUPPORTED`（带 `nodePath`）。
     - 独立 `key_tap(K, holdMs)` 导出为 `{HOLDMS:h}键标签`（`h = holdMs.unwrap_or(10)`），`mouse_click(b, holdMs)` 导出为 `{HOLDMS:h}鼠标标签`（如 `{HOLDMS:10}{LMB}`），保证 `holdMs` 往返不丢。`mouse_down`/`mouse_up`/`delay_ms`/`random_delay_ms`/`mouse_wheel_*` 按规范标签顺序输出即可精确往返。

## 4. 受阻 Lua 候选与 `masterEnabled` 展示一致性

1. **受阻 Lua 候选（ADR 0002 第 4 节收紧）**：凡 `has_errors()` 为 true 的候选（部分分支受阻），其 `program` **一律为空 `sequence`**、`preview_steps` 为空、`estimated_leaf_actions = 0`、`xmbc_preview.exportable = false` 且无 `previewText`；具体 Error 与 `SuggestedFix` **只放该候选 `diagnostics`**，禁止把半途编译出的部分 IR 展示成可执行预览。`core-types` 提供 `ParsedMacroCandidate::mark_blocked()` 辅助方法强制执行该形态。
2. **`ProfilesStateDto.masterEnabled` 是运行时值**：`list_profiles`（以及同返回 `ProfilesStateDto` 的 `delete_profile`、`reorder_profiles`）中的 `masterEnabled` 必须是**引擎运行时 `master_enabled`**（与 `get_engine_status` 的 `masterEnabled` 完全一致），不是持久化 `AppConfig.masterEnabled`（后者默认 true 而运行时启动默认 false）。`apps/desktop/src/api/mock.ts` 已同步改为 `effectiveMaster()`，并为 `app-service` 的 `profiles_state_dto` 实现规定同一数据源。

## 5. 阶段 1 测试门槛与并行纪律补充

- 最低测试数量按用户确认目标执行：**XMBC ≥ 100、Lua ≥ 120（高于 PRD 20.2 的 80，以用户要求为准）、引擎 ≥ 60、存储 ≥ 20**；另要求各 `fixtures/*/cases.json|scenarios.json` 扩充真实数据驱动用例。
- 共享工作区并行纪律：子 Agent **禁止任何 Git 写操作**（`git add/commit/checkout/reset/stash` 等），由总指挥统一审查 `git diff --name-only` 越界并提交；子 Agent **禁止 `cargo fmt --all`**（只格式化自己 crate：`cargo fmt -p <pkg>`），**禁止运行 `--workspace` 全量编译测试/clippy**（避免其他并行 Agent 半成品代码干扰），一律用 `scripts/cargo-msvc.ps1 test -p <own-pkg>` 与 `clippy -p <own-pkg> --all-targets -- -D warnings`；未经总指挥批准不得改 `core-types`、根 `Cargo.toml`、`Cargo.lock`（由 cargo 自动维护除外）、`api.ts`、`scripts/`、`docs/`、他人 crate 与前端 `package.json`。
