# XMBC 2.20.5 官方内置标签核对记录
# XMBC 2.20.5 官方内置标签核对记录

- **当前状态**：官方 2.20.5 静态字符串与简体中文语言包已核验（由总指挥在阶段 0 契约补丁中完成静态核验；阶段 1 Agent A 负责按本文件实现并在末尾追加“实现覆盖与单测对应表”，不得推翻已核验事实或把未核验别名写成官方支持）。
- **证据来源**（依据 `D:\dhj\2026-12-29-15-38-33\XMBC-2.20.5-官方标签核验摘录.md`，仅静态读取，**严禁运行其中的 `XMouseButtonControl.exe`**）：
  - 官方页面：`https://www.highrez.co.uk/downloads/XMouseButtonControl.htm`
  - 官方便携版包：`https://dvps.highrez.co.uk/downloads/XMouseButtonControl%202.20.5%20Portable.zip`
  - 便携包大小：4,390,245 字节；SHA-256：`383079c809a50d1c375c5751e085efa871905adc775817c27d75eb471d70f4e3`
  - 静态读取对象：官方 `64bit (x64)/XMouseButtonControl.exe` 内嵌 UTF-16LE 英文资源，以及同目录 `Simplified_Chinese.xmbclp` 语言包键值对（英文原文与 exe 内嵌字符串一致）。
  - 原始静态文件路径（本机可复核，**只读，不得执行**）：
    - `D:\dhj\2026-12-29-15-38-33\.reference-cache\XMBC-2.20.5-Portable-official.zip`
    - `D:\dhj\2026-12-29-15-38-33\.reference-cache\xmbc-x64-static\64bit (x64)\XMouseButtonControl.exe`
    - `D:\dhj\2026-12-29-15-38-33\.reference-cache\xmbc-x64-static\64bit (x64)\Simplified_Chinese.xmbclp`
    - `D:\dhj\2026-12-29-15-38-33\.reference-cache\xmbc-exe-matched-strings.txt`
  - **核验局限声明**：以下仅证明标签字符串存在于官方 2.20.5 界面说明资源中，**不等于动态行为已在运行中的 XMBC 里逐一真机实测**。

## 1. 官方原文逐字摘录要点

### 修饰键标签
```text
  {CTRL} {RCTRL} {ALT} {RALT} {SHIFT} {RSHIFT} {LWIN} {RWIN} {APPS}
  NOTE:	modifier tags can be combined like {CTRL}{ALT} but apply to the NEXT KEY ONLY.
	For example, to send CTRL+a+CTRL+s you should type '{CTRL}A{CTRL}S'.
```
- 结论：修饰标签白名单为 `{CTRL}`、`{RCTRL}`、`{ALT}`、`{RALT}`、`{SHIFT}`、`{RSHIFT}`、`{LWIN}`、`{RWIN}`（分别映射到 `LCTRL`/`RCTRL`/`LALT`/`RALT`/`LSHIFT`/`RSHIFT`/`LWIN`/`RWIN`）。
- `{APPS}` 虽出现在该行，但语义为菜单键：作为普通可点击键标签处理（`key_tap(APPS, holdMs)`），不进入 `pending_modifiers`。
- **列表里没有 `{LCTRL}`**（也没有 `{LALT}`、`{LSHIFT}`）：`{LCTRL}` 在 XMBC 标签解析器中**不支持**，返回 `XMBC_UNKNOWN_TAG`（注意：`keys.rs` 的 `canonical_named_key_name` 内部键名别名与 XMBC 标签白名单是两回事）。

### 扩展键与方向/功能/小键盘标签
```text
Extended key tags:
  {DEL} {INS} {PGUP} {PGDN} {HOME} {END} {RETURN} {ESCAPE} {BACKSPACE}
  {TAB} {PRTSCN} {PAUSE} {SPACE} {CAPSLOCK} {NUMLOCK} {SCROLLLOCK} {BREAK} {CTRLBREAK}
Direction key tags:		{UP} {DOWN} {LEFT} {RIGHT}
Function key tags:		{F1, F2, F3 ... F24}
Numeric keypad tags:	{NUM0-NUM9} {NUM+} {NUM-} {NUM.} {NUM/} {NUM*} {NUMENTER}
```
- 结论：官方写的是 `{RETURN}`、`{ESCAPE}`，**没有列出 `{ENTER}`、`{ESC}` 别名**。因此 XMBC 标签解析器**不接受 `{ENTER}`、`{ESC}`**（返回 `XMBC_UNKNOWN_TAG`），只支持 `{RETURN}`、`{ESCAPE}`。
- **`{NUM/}` 已官方核验**：加入支持列表，解析为 `KeyRef::named("NUMDIV")`（小键盘除号，VK `0x6F`、Set 1 E0 `0x35`）。
- `{PRTSCN}`、`{PAUSE}` 支持为 `Named` 键，但 `keys.rs` 已将其 `scan_code` 设为 `0`（避免 `0x45` 与 NUMLOCK 冲突、`0x37` 单字节扫描码错误），扫描码模式下自动回退 VK。

### 特殊功能、码值与 `{CLEAR}` 标签
```text
Special function tags:	{WAIT:n} inserts a delay of <n> seconds.
			{WAITMS:n} inserts a delay of <n> milliseconds.
			{HOLD:n} holds the next key down for <n> seconds.
			{HOLDMS:n} holds the next key down for <n> milliseconds.
			{VKC:n} Sends the specified virtual key code.
			{EXT:n} Sends the specified extended virtual key code.
			{CLEAR} Clears any modifier tags {CTRL},{ALT} etc.
			{WAITMS:x-y} inserts a random delay of between <x> and <y> milliseconds.
			{SC:n} Sends the specified keyboard scan code.
			{SCE:n} Sends the specified extended keyboard scan code.
```
- **`{SC:n}` 与 `{SCE:n}` 已被官方 2.20.5 字符串明确核验存在**：参数 `n` 为整数 `1..=255`，分别生成 `KeyRef::ScanCode { code: n, extended: false }` 与 `{ code: n, extended: true }`（不要求命中键名表）。它们属于**可点击按键目标**，会消费 `pending_modifiers` 与 `{HOLDMS}`。
- **`{CLEAR}` 真实官方语义是清除修饰标签状态**（`Clears any modifier tags {CTRL},{ALT} etc.`），**不是松开已按住的物理修饰键**：
  - XMBC 解析器遇到 `{CLEAR}` **只清空解析器的 `pending_modifiers`**，**不生成 `release_modifiers` IR 节点**。
  - 必须满足 `"{CTRL}{CLEAR}A"` 编译结果与 `"A"` 完全一致（且 `"{CTRL}{CLEAR}"` 到结尾因 `pending_modifiers` 已空而不报 `XMBC_DANGLING_MODIFIER`）。
  - PRD 7.2 表中对 `{CLEAR}` 的旧映射（`release_modifiers` 节点）经本次契约修订正式废止（IR `release_modifiers` 节点类型本身保留在 IR v1 供手动编辑使用）。

### `{PRESS}` / `{RELEASE}` 标签（确认字符串存在，MVP 继续保守拒绝）
```text
Special tags for send methods 1,2,4,5,6,7 & 9:
			{PRESS} Press down the following key
			{RELEASE} Release (let go of) the following key
			NOTE: You must {RELEASE} any key you {PRESS} in the same sequence!
To press a b and c, wait 100ms and release them: {PRESS}abc{WAITMS100}{RELEASE}cba
```
- **结论（ADR 0003 冻结）**：官方 2.20.5 字符串已确认存在，**但因 `{PRESS}abc` 与 `{RELEASE}cba` 的作用域动态语义存在歧义、未做官方真机行为测试，MVP 继续保守拒绝**，一律返回 `XMBC_UNVERIFIED_TAG`。
- 保留 Fixture `xmbc-unverified-press-release-blocked-until-verified`（输入 `{PRESS}{LMB}{RELEASE}{LMB}` 期望 `XMBC_UNVERIFIED_TAG`）**不变**。严禁宣称“官方没有 `{PRESS}`/`{RELEASE}`”。
- 官方示例中的 `{WAITMS100}` 视为官方帮助**漏冒号笔误**，本软件**不支持无冒号语法**，遇到 `{WAITMS100}` 按未知名标签返回 `XMBC_UNKNOWN_TAG`（规范写法是 `{WAITMS:100}`）。

### 鼠标移动标签（纠正 PRD 8.4 旧假设）
```text
Movement tags:		{MADD:x,y} Move cursor X & Y position by <x,y> pixels
Movement tags:		{MXADD:n} Move cursor X position (horizontally) by <n> pixels
Movement tags		{MXSET:n} {MYSET:n} {MXADD:n} {MYADD:n}
```
- **`{MADD:x,y}` 官方原生支持相对鼠标移动**：加入支持列表，解析为 `mouse_move_relative { dx, dy }`（`dx`、`dy` 为整数，单轴绝对值 `<= 1_000_000`）。
- 导出器反向映射：`mouse_move_relative` 导出为 `{MADD:dx,dy}`，**删除“相对位移不可导出为 XMBC”的旧约定**（ADR 0001 2.3 已同步修订）。
- `{MXADD:n}`、`{MYADD:n}`、`{MXSET:n}`、`{MYSET:n}` 为分轴移动/设置：MVP 不支持，返回 `XMBC_UNSUPPORTED_TAG`（避免 `{MXSET}` 绝对/相对混用歧义，且 `MoveMouseTo` 走绝对移动 IR）。

### 鼠标、滚轮与其他
- 官方原文：`Mouse button tags: {LMB}, {RMB}, {MMB}, {MB4/XMB1}, {MB5/XMB2}`、`e.g. {LMBD}, {LMBU}, {RMBD}, {RMBU}, {MB4D}, {MB5U} etc.`。
- 标准标签（规范名）：`{LMB}`、`{RMB}`、`{MMB}`、`{MB4}`、`{MB5}` 及各自 `D`/`U` 后缀（`MB4D`/`MB5U` 由官方示例明确列出，同组 D/U 按 `etc.` 规则推导支持）。
- 兼容别名：`{XMB1}`、`{XMB2}` 及各自 `D`/`U` 后缀来源于官方原文 `{MB4/XMB1}`、`{MB5/XMB2}` 的并列写法——作为**兼容别名**映射到 `X1`/`X2` 支持，同时输出一条 **Info** 诊断建议改用规范标签 `{MB4}`/`{MB5}`（不得标为“官方独立标准标签名”）。
- 滚轮标签 `{MWUP}`、`{MWDN}`、`{TILTL}`、`{TILTR}` 官方均已核验存在：
  - 解析：`{MWUP}`→`mouse_wheel_vertical(+1)`、`{MWDN}`→`mouse_wheel_vertical(-1)`、`{TILTL}`→`mouse_wheel_horizontal(-1)`、`{TILTR}`→`mouse_wheel_horizontal(+1)`。
  - 导出：`mouse_wheel_vertical`/`mouse_wheel_horizontal` 按格数重复输出对应标签（往返语义等价）。
- 应用与剪贴板：`{RUN:...}` 永远返回 `XMBC_RUN_DISABLED`（安全红线）；`{CB:...}` 返回 `XMBC_UNSUPPORTED_TAG`。
- 音量/亮度/媒体/锁定开关标签（`{VOL+}`、`{VOL-}`、`{MUTE}`、`{BRIGHTNESS+}`、`{BRIGHTNESS-}`、`{NUMLOCKON}`、`{NUMLOCKOFF}`、`{CAPSLOCKON}`、`{CAPSLOCKOFF}`、`{SCROLLLOCKON}`、`{SCROLLLOCKOFF}` 等）：官方字符串存在，但 MVP 按范围决策不支持，统一返回 `XMBC_UNSUPPORTED_TAG`。

## 2. 实现覆盖与单测对应表（阶段 1 Agent A 追加）

> Agent A 在此处补充：每个支持标签对应的解析单测名、导出单测名、往返测试与未覆盖动态行为风险说明。
