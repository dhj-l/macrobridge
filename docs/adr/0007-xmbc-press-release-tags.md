# ADR 0007：正式支持 XMBC `{PRESS}` / `{RELEASE}` 标签（按住/松开后续键盘按键）

- 状态：已接受（替代 ADR 0003 第 3.3 条对 `{PRESS}`/`{RELEASE}` 的“保守拒绝”决定）
- 日期：2026-12-30
- 适用范围：`source-xmbc` 解析器/导出器、`fixtures/xmbc`、`docs/api-contract.md` 7.3；不改变 IR 结构、IPC 命令、`api.ts` 语义与 `EXTRA_INFO_MAGIC`，不进入阶段 3。

## 1. 背景与依据

用户从 X-Mouse Button Control 2.20.5 复制了一段真实可运行宏：

```text
{PRESS}e{WAITMS:310}{RELEASE}e{WAITMS:610}{LMB}...
```

旧实现在解析预览中以 `XMBC_UNVERIFIED_TAG` 全局拒绝，导致真实用户宏无法导入。

官方 2.20.5 内置英文帮助原文（来源与 SHA-256 见 `fixtures/xmbc/official-tags.md` 第 1 节，仍为静态读取，不运行官方 `XMouseButtonControl.exe`）：

```text
Special tags for send methods 1,2,4,5,6,7 & 9:
			{PRESS} Press down the following key
			{RELEASE} Release (let go of) the following key
			NOTE: You must {RELEASE} any key you {PRESS} in the same sequence!
To press a b and c, wait 100ms and release them: {PRESS}abc{WAITMS100}{RELEASE}cba
```

加上用户实际运行样本验证了 `{PRESS}e...{RELEASE}e` 用法有效，语义足够明确，具备从“保守拒绝”升级为“正式支持”的依据。

## 2. 决策

### 2.1 标签形式

- `{PRESS}` / `{RELEASE}` 大小写不敏感（`tag_head` 统一转大写）。
- 不接受参数：`{PRESS:abc}`、`{RELEASE:e}` 等带冒号形式返回 `XMBC_BAD_PARAM`（提示不接受参数）。
- IR 结构不新增节点，复用现有 `key_down` / `key_up` / `delay_ms`；引擎已有安全账本会在停止/急停/切方案时释放已按下的键。

### 2.2 run 作用域语义

解析器新增 press run / release run 状态：

1. 进入 run 后，紧随其后的连续普通 ASCII 按键字符（`a-z/A-Z`、`0-9`、空格、Tab、可打印标点，沿用现有裸字符映射）全部按当前 run 产出 `key_down` / `key_up`，直到遇到任意 `{...}` 标签、非 ASCII 文本或文本结束。
2. run 中遇到单个具名/码值键盘标签（`{SPACE}`、`{RETURN}`、`{F1}`… 或 `{VKC:n}`/`{SC:n}`/`{SCE:n}`）时，该标签按当前 run 产出一次后 **run 立即结束**，后续标签/字符按普通规则处理。
3. run 中遇到其他标签（`{WAITMS...}`、`{HOLDMS...}`、`{LMB...}`、`{CTRL}`、`{CLEAR}`、新的 `{PRESS}`/`{RELEASE}` 等）：
   - 若本轮 run 已产出至少一个按键：先结束 run，再按该标签原有规则处理；
   - 若本轮 run 尚未产出任何按键：返回 `XMBC_BAD_PARAM`（`{PRESS}`/`{RELEASE}` 后必须紧跟至少一个键盘按键），鼠标标签提示改用 `{LMBD}`/`{LMBU}` 等。
4. 非 ASCII 文本出现在 run 中：已产出按键时先结束 run 再合并为 `type_text`；未产出按键时返回 `XMBC_BAD_PARAM`。
5. `{CLEAR}` 保留“只清 `pending_modifiers`、不产出 IR、不清 `pending_hold_ms`”语义，同时结束当前 run（不清空“已按住键集合”）；run 未产出按键就遇到 `{CLEAR}` 仍按第 3 条报错。

### 2.3 配对强校验（官方 NOTE）

- 解析期维护“由 `{PRESS}` 按下、尚未被 `{RELEASE}` 松开的按键集合”，按 `KeyRef` 精确相等匹配（普通字符为 `Named`，`{VKC:n}` 为 `VirtualKey`，`{SC:n}`/`{SCE:n}` 为 `ScanCode`，不同表示不互通）。
- `{RELEASE}` 必须匹配当前按住的同一键，否则 `XMBC_BAD_PARAM`（“释放了未由 {PRESS} 按住的键 X”）。
- 同一键已按住时再次 `{PRESS}` 返回 `XMBC_BAD_PARAM`（不引入计数/嵌套）。
- 文本结束时集合非空返回 `XMBC_BAD_PARAM`，message 列出未释放键名，span 指向最后未释放键对应的 `{PRESS}` 标签。
- 任何上述错误都 fail-closed：整个候选不产出，绝不静默补 `key_up` 或丢弃错误。

### 2.4 明确不支持（不猜测语义）

- **不支持 `{PRESS}{LMB}` 等鼠标标签**：鼠标已有官方 `{LMBD}`/`{LMBU}`、`{RMBD}`/`{RMBU}` 等按下/松开标签；把鼠标标签混入键盘 `{PRESS}`/`{RELEASE}` 的语义没有官方原文支持，一律 `XMBC_BAD_PARAM` 并提示使用鼠标对应标签。
- **不支持 `{PRESS}{CTRL}` / `{CTRL}{PRESS}` 等修饰键按住写法**：官方修饰标签明确“只作用于下一个按键”，修饰键与 `{PRESS}`/`{RELEASE}` 的交互（按住修饰键、按住修饰键状态、与 `{CLEAR}` 的先后）没有官方原文与真机实测依据，一律 `XMBC_BAD_PARAM`；组合键继续使用 `{CTRL}x` 或显式标签序列。
- 不扩展无冒号 `{WAITMS100}` 语法；不改变 IR、IPC、`api.ts` 与 `EXTRA_INFO_MAGIC`；不做阶段 3 压测或其它功能。

### 2.5 导出器与往返防串味

- 现有修饰键 peephole（`key_down(M)+key_tap(K)+key_up(M)` → `{M标签}{HOLDMS:h}K`）保持不变并优先匹配。
- 预处理 peephole 后，序列内非修饰 `key_down` / `key_up` 按与解析器相同的平衡规则校验：重复按下、释放未按住键、序列结束仍有未释放键 → `XMBC_EXPORT_UNSUPPORTED`（带精确 `nodePath`，绝不输出会被重新解析拒绝的文本）。
- 合法的每个 `key_down` 导出为 `{PRESS}<键>{CLEAR}`，每个 `key_up` 导出为 `{RELEASE}<键>{CLEAR}`。键标签沿用 `key_label`（普通键单字符、具名键 `named_key_tag`、`VKC/SC/SCE` 现有格式）。
- **`{CLEAR}` 作为 run 终止分隔符**：因为连续普通字符会留在 run 模式，若直接输出 `{PRESS}e` 后紧跟普通 `KeyTap` 字符会被误当成继续按住；在每个 `{PRESS}<键>` / `{RELEASE}<键>` 后追加 `{CLEAR}`（解析时只结束 run 并清空空的 `pending_modifiers`，不产出 IR、不影响已按住键集合），即可保证导出文本再解析与原 IR 严格相等且无多余节点。
- 修饰键裸 `key_down`/`key_up` 且不命中 peephole 仍 `XMBC_EXPORT_UNSUPPORTED`。
- `core_types::error_codes::XMBC_UNVERIFIED_TAG` 常量保留不删，当前解析器无触发路径。

### 2.6 引擎安全账本验证

- 自动测试全部使用 `MockInputSink` + 虚拟时钟，不触碰真实键鼠、不安装全局钩子。
- 新增引擎集成测试验证：执行 `key_down(E), delay_ms(310), key_up(E)` 时按序收到按下 E → 等待 → 松开 E 且无残留；在按住期间触发急停、`StopTask` 或切换方案时，安全账本立即发出 `key_up(E)` 释放按键。

## 3. 影响与验证

- 更新旧断言（仅因新能力改变者）：
  - `param_tests.rs` 中原 `press_release_unverified_with_and_without_params` 改为 `press_release_mouse_target_and_param_forms_bad_param`（`{PRESS}{LMB}{RELEASE}{LMB}` → `XMBC_BAD_PARAM`、`{release:x}` → `XMBC_BAD_PARAM`、`{PRESS}abc` 按配对强校验报 `XMBC_BAD_PARAM`，合法成对形式断言 IR）。
  - `fixtures/xmbc/cases.json` 中 `xmbc-unverified-press-release-blocked-until-verified` 与 `xmbc-press-with-param-unverified` 期望更新为 `XMBC_BAD_PARAM`。
  - `export_tests.rs` 中原 `peephole_rejects_non_modifier_down_key` 改为验证非修饰配对走 `{PRESS}/{RELEASE}` 导出并往返；原 `peephole_allows_apps_as_k_but_not_as_m` 中 APPS 作为 `m` 改为断言走 `{PRESS}/{RELEASE}` 导出并往返（仍不命中修饰键 peephole）。
- 新增 `press_release_tests.rs`（解析、错误、取消、导出往返）、`engine/tests/press_release_safety_tests.rs`（执行顺序与安全账本释放），并新增用户完整原宏 Fixture `xmbc-user-real-macro-press-release-supported`（解析为 140 步，0 error，可往返导出）。
- 文档同步：`fixtures/xmbc/official-tags.md`（官方原文与实现覆盖表）、`docs/api-contract.md` 7.3/错误码清单、ADR 0003 指向本 ADR。
