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

### `{PRESS}` / `{RELEASE}` 标签（已正式支持：按住/松开后续键盘按键）
```text
Special tags for send methods 1,2,4,5,6,7 & 9:
			{PRESS} Press down the following key
			{RELEASE} Release (let go of) the following key
			NOTE: You must {RELEASE} any key you {PRESS} in the same sequence!
To press a b and c, wait 100ms and release them: {PRESS}abc{WAITMS100}{RELEASE}cba
```
- **依据**：XMBC 2.20.5 官方内置帮助字符串（见本文件已记录的官方便携包 SHA-256 `383079c8...d70f4e3` 与静态资源路径），且用户实际运行的 XMBC 宏样本 `{PRESS}e{WAITMS:310}{RELEASE}e...` 验证该用法有效（本软件仍不运行官方 `XMouseButtonControl.exe`，只做静态文本核验与用户文本样本验证）。
- **语义与作用域（ADR 0007）**：
  - `{PRESS}` / `{RELEASE}` 大小写不敏感、**不接受参数**；带冒号形式（如 `{PRESS:abc}`、`{RELEASE:e}`）返回 `XMBC_BAD_PARAM`。
  - 进入 press run / release run 后，紧随其后的连续普通 ASCII 按键字符（字母、数字、空格、Tab、标点，沿用裸字符映射）全部按当前 run 产出 `key_down` / `key_up`，直到遇到任意 `{...}` 标签、非 ASCII 文本或文本结束。
  - run 中遇到单个具名/码值键盘标签（`{SPACE}`、`{F1}`、`{VKC:n}`、`{SC:n}`、`{SCE:n}` 等）时，该标签按当前 run 产出一次后 **run 立即结束**（恢复普通模式）。
  - run 中遇到其他标签（`{WAITMS...}`、`{HOLDMS...}`、`{LMB...}`、`{CTRL}`、`{CLEAR}`、新的 `{PRESS}`/`{RELEASE}` 等）：若本轮 run 已产出至少一个按键，先结束 run 再按该标签原有规则处理；若尚未产出任何按键，返回 `XMBC_BAD_PARAM`（`{PRESS}`/`{RELEASE}` 后必须紧跟至少一个键盘按键）。
  - `{CLEAR}` 额外结束当前 run（仍只清空 `pending_modifiers`，不清空“已按住键集合”）。
  - `{PRESS}{LMB}` 等鼠标标签返回 `XMBC_BAD_PARAM`（鼠标请用 `{LMBD}`/`{LMBU}` 等）；`{PRESS}{CTRL}`、`{CTRL}{PRESS}` 等修饰键混用同样返回 `XMBC_BAD_PARAM`（不猜测修饰键按住语义，组合键请用 `{CTRL}x`）。
- **配对强校验（官方 NOTE）**：解析期维护“由 `{PRESS}` 按下、尚未被 `{RELEASE}` 松开的按键集合（按 `KeyRef` 精确匹配）”；`{RELEASE}` 必须匹配已按住的同一键，重复 `{PRESS}` 同一键、释放未按住键、文本结束仍有未释放键均返回 `XMBC_BAD_PARAM`，且整个候选不产出（fail-closed，绝不静默补 `key_up`）。
- **导出往返**：成对且平衡的非修饰 `key_down`/`key_up` 导出为 `{PRESS}<键>{CLEAR}` / `{RELEASE}<键>{CLEAR}`（`{CLEAR}` 作为 run 终止分隔符，避免后续普通字符被卷入 run）；不平衡、重复/反序、或修饰键裸 `key_down`/`key_up` 不命中 peephole 时仍返回 `XMBC_EXPORT_UNSUPPORTED`。
- 保留 `core_types::error_codes::XMBC_UNVERIFIED_TAG` 常量（不破坏公共 API），当前解析器已无触发路径。
- Fixture `xmbc-unverified-press-release-blocked-until-verified`（输入 `{PRESS}{LMB}{RELEASE}{LMB}`）期望已更新为 `XMBC_BAD_PARAM`；新增 Fixture `xmbc-user-real-macro-press-release-supported` 覆盖用户完整原宏。严禁宣称“官方没有 `{PRESS}`/`{RELEASE}`”。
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
- 应用与剪贴板（V1.2 ADR 0010）：`{RUN:...}`/`{RUNHID:...}`/`{RUNMAX:...}`/`{RUNMIN:...}`/`{RUNINA:...}` 在路径合法（带盘符本地绝对 `.exe`、无参数、非 UNC/设备路径）时编译为 `launch_app` 并附加 Warning `XMBC_RUN_REQUIRES_AUTHORIZATION`，非法路径返回 `XMBC_RUN_PATH_INVALID` / 缺参 `XMBC_BAD_PARAM`（不再返回历史 `XMBC_RUN_DISABLED`）；`{RUNADM:...}` 永远拒绝并返回 `XMBC_RUNADM_UNSUPPORTED`；`{CB:...}` 仍返回 `XMBC_UNSUPPORTED_TAG`。
- 音量/媒体/浏览器键（V1.2 起正式支持）：`{VOL+}`→`VOLUMEUP`、`{VOL-}`→`VOLUMEDOWN`、`{MUTE}`→`VOLUMEMUTE`、`{MEDIAPLAY}`/`{MEDIASTOP}`/`{MEDIANEXT}`/`{MEDIAPREV}`→同名规范键、`{BACK}`/`{FORWARD}`/`{STOP}`/`{REFRESH}`/`{WEBHOME}`/`{SEARCH}`/`{FAVORITES}`→`BROWSERBACK`/`BROWSERFORWARD`/`BROWSERSTOP`/`BROWSERREFRESH`/`BROWSERHOME`/`BROWSERSEARCH`/`BROWSERFAVORITES`（VK `0xA6..=0xB3`，`scan_code=0`、`extended=true` 走 VK 回退）；亮度/锁定开关/分轴移动仍按范围决策返回 `XMBC_UNSUPPORTED_TAG`（`{BRIGHTNESS+}`、`{BRIGHTNESS-}`、`{NUMLOCKON/OFF}`、`{CAPSLOCKON/OFF}`、`{SCROLLLOCKON/OFF}`、`{MXADD}`、`{MYADD}`、`{MXSET}`、`{MYSET}`）。

## 2. 实现覆盖与单测对应表（阶段 1 Agent A 追加）

> 本节由阶段 1 Agent A 实现后追加；上方第 1 节官方核验事实与静态路径记录保持原样未改。
> 实现入口：`source_xmbc::XmbcAdapter`（`impl core_types::MacroSourceAdapter`，`id = "xmbc.simkeys"`、`version = "1.0.0"`）与 `source_xmbc::export_xmbc(ir: &IrProgram) -> ExportResult`（均位于 `crates/source-xmbc/src/lib.rs` 根导出；解析实现在 `parse.rs`，导出与 peephole 在 `export.rs`）。
> 测试统计口径：阶段 1 交付时 `cargo test -p source-xmbc -- --list` 独立测试项共 252 项；阶段 2 `{PRESS}`/`{RELEASE}` 正式支持后新增 33 项（含原用例改写）；V1.2（媒体/音量/浏览器键与 `{RUN*}`）后当前 `cargo test -p source-xmbc` 核心库单测 **298 项**（另有集成测试），全部通过；`cases.json` 当前共 **82 条**（原 12 条种子顺序不变；`xmbc-unverified-press-release-blocked-until-verified` 与 `xmbc-press-with-param-unverified` 的期望按新能力更新为 `XMBC_BAD_PARAM`，并新增用户完整原宏夹具 `xmbc-user-real-macro-press-release-supported`）。

### 2.1 已支持标签解析、导出与往返单测对应

| 标签分类与具体标签 | 解析结果（IR） | 导出映射 | 代表解析单测 | 导出/往返单测 |
|---|---|---|---|---|
| 修饰 `{CTRL}`、`{RCTRL}`、`{ALT}`、`{RALT}`、`{SHIFT}`、`{RSHIFT}`、`{LWIN}`、`{RWIN}`（按 8 键固定全序按下、逆序松开，去重） | 暂存 `pending_modifiers`，遇下一键盘可点击目标展开 `key_down... key_tap ... key_up...` | 仅在精确 peephole 三元组中导出 `{CTRL}`/`{RCTRL}`/`{ALT}`/`{RALT}`/`{SHIFT}`/`{RSHIFT}`/`{LWIN}`/`{RWIN}` + `{HOLDMS:h}` + 目标 | `modifier_all_8_distinct_press_order_exact`、`modifier_ctrl_only_wraps_first_key_of_ab`、`modifier_duplicate_tags_are_deduplicated`、`modifier_tag_names_are_case_insensitive`、`modifier_right_variants_map_to_canonical_r_names` | `peephole_all_8_modifier_tag_labels_never_lprefixed_names`、`roundtrip_modifier_combinations_on_various_targets_root_identical` |
| `{CLEAR}`（只清 `pending_modifiers`，不生成 IR、不清 `pending_hold_ms`；额外结束当前 `{PRESS}`/`{RELEASE}` run） | 不生成任何 IR（绝不生成 `release_modifiers`） | 本身不产生文本 | `clear_ctrl_clear_a_ir_exactly_equals_plain_a`、`clear_at_end_no_dangling_and_produces_empty_steps`、`clear_does_not_clear_pending_hold_ms`、`press_release_clear_ends_run_without_breaking_pair` | `roundtrip_clear_produced_linear_macro_root_identical` |
| `{PRESS}` / `{RELEASE}`（run 模式：连续普通字符/单键盘标签产出 `key_down`/`key_up`；配对强校验） | `key_down` / `key_up`（配对不平衡一律 `XMBC_BAD_PARAM` 且不产出候选） | 成对非修饰 `key_down`/`key_up` → `{PRESS}<键>{CLEAR}` / `{RELEASE}<键>{CLEAR}`；不平衡/修饰键裸按下松开 → `XMBC_EXPORT_UNSUPPORTED` | `press_release_e_wait_310_release_e_exact_ir`、`press_release_official_example_abc_cba_exact_ir`、`press_release_run_ended_by_delay_then_plain_tap_before_release`、`press_release_named_space_and_f1_pair_exact_ir`、`press_release_user_real_macro_parses_140_steps_head_and_tail` | `export_press_release_roundtrip_user_real_macro_identical`、`export_adjacent_key_down_up_mixed_with_key_tap_roundtrip`、`export_named_vkc_sc_sce_press_release_roundtrip_identical`、`export_unbalanced_lone_key_down_and_key_up_unsupported` |
| 菜单键 `{APPS}`（普通可点击键，非修饰状态） | `key_tap(Named("APPS"), Some(h))` | `{APPS}`（独立点击带 `{HOLDMS:h}`） | `apps_tag_is_clickable_target_not_modifier_state`、`apps_tag_can_be_wrapped_by_ctrl` | `peephole_allows_apps_as_k_but_not_as_m`、`roundtrip_modifier_combinations_on_various_targets_root_identical` |
| 编辑/控制 `{DEL}` `{INS}` `{PGUP}` `{PGDN}` `{HOME}` `{END}` `{RETURN}` `{ESCAPE}` `{BACKSPACE}` `{TAB}` `{SPACE}` 与方向 `{UP}` `{DOWN}` `{LEFT}` `{RIGHT}` | `key_tap(Named(同名), Some(h))` | 同名标签 `{DEL}`…`{SPACE}`、`{UP}`…`{RIGHT}` | `editing_and_control_named_tags_all_supported`、`direction_arrow_tags_map_named` | `roundtrip_named_tags_linear_macro_root_identical`、`key_label_named_tags_exact_mapping_table` |
| 锁定/系统 `{CAPSLOCK}` `{NUMLOCK}` `{SCROLLLOCK}` `{BREAK}` `{CTRLBREAK}` `{PRTSCN}` `{PAUSE}` | `Named` 键（`PRTSCN`/`PAUSE` 在键表 `scan_code=0`，VK 回退由后端处理） | 同名标签 | `lock_and_system_tags_prtscn_pause_use_named_with_vk_fallback` | `key_label_named_tags_exact_mapping_table`、Fixture `xmbc-lock-system-prtscn-pause-tags` |
| 功能键 `{F1}`～`{F24}`（严格 24 项，无前导零） | `Named("F1".."F24")` | `{F1}`～`{F24}` | `function_keys_f1_through_f24_whitelist` | `key_label_named_tags_exact_mapping_table` |
| 小键盘 `{NUM0}`～`{NUM9}`、`{NUM+}`、`{NUM-}`、`{NUM*}`、`{NUM.}`、`{NUM/}`、`{NUMENTER}` | `NUM0..9`、`NUMADD`、`NUMSUB`、`NUMMUL`、`NUMDEC`、`NUMDIV`、`NUMENTER` | 规范小键盘标签（含 `{NUM/}`） | `numpad_digits_num0_to_num9_map_canonical`、`numpad_operators_and_numdiv_mapping` | Fixture `xmbc-num-div-tag`（精确 `exportText` = `{HOLDMS:10}{NUM/}`）、`key_label_named_tags_exact_mapping_table` |
| `{VKC:n}`、`{EXT:n}`（`n ∈ 1..=254`） | `key_tap(VirtualKey(n), Some(h))` | `{VKC:code}`（带 `{HOLDMS:h}`） | `vkc_min_1_valid`、`vkc_max_254_valid`、`ext_maps_to_virtual_key_not_scancode`、`ext_range_1_254_enforced` | `roundtrip_vkc_ext_sc_sce_tags_root_identical` |
| `{SC:n}`、`{SCE:n}`（`n ∈ 1..=255`，任意扫描码不要求命中键名表） | `key_tap(ScanCode(n, false/true), Some(h))`，属可点击目标、消费修饰与保持 | `{SC:code}` / `{SCE:code}` | `sc_min_1_and_max_255_valid_scan_code`、`sce_255_valid_extended_true` | `peephole_allows_scancode_k_roundtrip`、`roundtrip_vkc_ext_sc_sce_tags_root_identical`、Fixture `xmbc-sc-sce-tags-to-scancode` |
| 鼠标单击 `{LMB}` `{RMB}` `{MMB}` `{MB4}` `{MB5}`（不消费修饰状态，消费 `HOLDMS`） | `mouse_click(button, Some(h))` | `{HOLDMS:h}{LMB}`/`{RMB}`/`{MMB}`/`{MB4}`/`{MB5}` | `mouse_single_clicks_map_five_buttons_with_explicit_hold`、`mouse_click_consumes_pending_holdms_only_once`、`mouse_click_leaves_pending_modifier_for_next_keyboard_key` | `mouse_click_export_explicit_holdms_and_default`、`mouse_down_up_export_exact_tags_button_semantics_not_enum_index` |
| 鼠标按下/松开（D/U 后缀 5 组 10 个标签，不消费修饰与 `HOLDMS`） | `mouse_down` / `mouse_up` | `{LMBD}`/`{LMBU}` 等规范 D/U 标签 | `mouse_down_up_tags_map_all_buttons`、`mouse_down_up_do_not_consume_pending_holdms` | `mouse_down_up_export_exact_tags_button_semantics_not_enum_index`、Fixture `xmbc-prd24-1-ctrl-copy-lmbd` |
| 兼容别名 `{XMB1}`/`{XMB2}` 及 D/U 后缀（映射 `X1`/`X2`，全局仅一条 Info `XMBC_COMPAT_ALIAS`，非 Warning） | 与 `{MB4}`/`{MB5}` 系一致的点击/按下/松开 IR | 规范标签 `{MB4}`/`{MB5}` 系（标准名优先） | `compat_aliases_xmb1_xmb2_family_map_and_emit_single_info`、`standard_mb4_mb5_tags_emit_no_alias_info` | `mouse_click_export_explicit_holdms_and_default` |
| 滚轮 `{MWUP}` `{MWDN}` `{TILTL}` `{TILTR}`（不消费修饰与 `HOLDMS`） | `mouse_wheel_vertical(+1/-1)`、`mouse_wheel_horizontal(-1/+1)` | 按 `|clicks|` 重复 `{MWUP}`/`{MWDN}`/`{TILTR}`/`{TILTL}`（`clicks=0` 报导出错误） | `wheel_tags_directions_and_signs` | `wheel_vertical_repeats_tags_by_abs_clicks_and_zero_rejected`、`wheel_horizontal_repeats_tilt_tags_and_zero_rejected`、`roundtrip_wheel_multi_clicks_semantic_equivalence` |
| `{WAIT:n}`（0..=600 秒）、`{WAITMS:n}`（0..=600000ms）、`{WAITMS:x-y}`（`0<=x<=y<=600000`） | `delay_ms` / `random_delay_ms` | `{WAITMS:ms}` / `{WAITMS:min-max}`（统一毫秒标签输出） | `wait_600_seconds_ok_600000ms`、`waitms_random_basic_range_valid`、`waitms_random_equal_bounds_valid` | `delay_and_random_delay_export_deterministic_format`、`roundtrip_random_and_equal_delay_root_identical` |
| `{HOLD:n}`、`{HOLDMS:n}`（仅作用于下一 `key_tap` 或 `mouse_click`，EOF 未消费静默丢弃） | 写入 `pending_hold_ms`，体现在下一点击 `holdMs` | 点击显式携带 `{HOLDMS:h}` 保证往返 | `hold_seconds_to_ms_and_next_only`、`holdms_overwritten_by_subsequent_hold_tags`、`holdms_unconsumed_at_eof_dropped_without_diagnostics` | `peephole_holdms_never_omitted_even_for_none_or_zero`、Fixture `xmbc-clear-keeps-pending-hold-ms` |
| `{MADD:x,y}`（恰好两段整数，单轴绝对值 ≤ 1,000,000） | `mouse_move_relative { dx, dy }` | `{MADD:dx,dy}` | `madd_basic_and_zero_and_plus_sign`、`madd_exact_plus_minus_1m_boundary_ok` | `mouse_move_relative_exports_madd`、Fixture `xmbc-madd-relative-move-roundtrip`、`roundtrip_madd_moves_root_identical` |
| 裸 ASCII 字母/数字/空格/制表符/可打印标点（字母不自动加 Shift；`shift=true` 标点并入 LSHIFT 去重；`\r`/`\n` 跳过） | 字母数字 `key_tap`；空格 `SPACE`；`\t` 为 `TAB`；`!` 等为 `LSHIFT` 包裹点击 | 字母数字裸字符、`{SPACE}`、`{TAB}` 或 `{SHIFT}` peephole（标点非规范标签走 `{VKC:vk}`） | `bare_lowercase_letters_no_extra_lshift`、`shift_punctuation_bang_wraps_lshift_once`、`shift_punctuation_with_explicit_shift_deduplicates_lshift`、`bare_tab_in_middle_maps_tab_key` | `roundtrip_shift_punctuation_bang_root_identical`、`adjacent_type_text_after_absorbed_modifier_tag_merge_semantically_on_export` |
| 非 ASCII 字符（连续段合并，不消费修饰与 `HOLDMS`，全局一条 Info `XMBC_NON_ASCII_TEXT`） | `type_text` | 纯非 ASCII `type_text` 原样导出 | `non_ascii_chinese_run_merges_into_one_type_text_and_one_info`、`non_ascii_type_text_does_not_consume_pending_modifiers`、`non_ascii_runs_split_by_ascii_key_into_multiple_nodes_with_single_info` | `type_text_pure_non_ascii_exports_raw_text`、`roundtrip_non_ascii_type_text_and_key_tags_root_identical` |

### 2.2 拒绝、安全拦截与特殊错误码单测对应

| 输入类别 | 错误码 / 诊断 | 代表单测 |
|---|---|---|
| `{RUN:...}`/`{RUNHID:...}`/`{RUNMAX:...}`/`{RUNMIN:...}`/`{RUNINA:...}`（V1.2 支持） | 合法绝对 `.exe` 路径 → `launch_app { path, style }` + 候选 Warning `XMBC_RUN_REQUIRES_AUTHORIZATION`；缺参/空路径 → `XMBC_BAD_PARAM`；裸 exe 名/相对路径/带参数/UNC/设备/非法字符/非 `.exe` → `XMBC_RUN_PATH_INVALID`（不再返回 `XMBC_RUN_DISABLED`） | `run_tags_require_absolute_exe_paths_and_never_return_legacy_disabled_code`、`run_styles_compile_to_launch_app_with_warning`、fixture `xmbc-run-absolute-exe-compiles-launch-app`、`xmbc-run-styles-compile-and-export`、`xmbc-run-relative-path-rejected`、`roundtrip_run_series_launch_app_styles_root_identical` |
| `{RUNADM:...}`（V1.2 永远拒绝） | `XMBC_RUNADM_UNSUPPORTED`（含无冒号/无参数/裸名形式） | `runadm_is_always_rejected_with_dedicated_code`、fixture `xmbc-runadm-always-rejected` |
| `{PRESS}`/`{RELEASE}` 带参形式（`{PRESS:abc}`、`{RELEASE:e}`）、后无键盘按键（`{PRESS}`、`{PRESS}{WAITMS:10}`）、鼠标/修饰键目标（`{PRESS}{LMB}`、`{PRESS}{CTRL}`、`{CTRL}{PRESS}`）、配对错误（未释放、释放未按住、重复按住） | `XMBC_BAD_PARAM` | `press_release_mouse_target_and_param_forms_bad_param`、`press_release_with_param_bad_param_message`、`press_after_eof_bad_param_with_press_span`、`press_run_interrupted_by_non_key_tag_without_any_key_bad_param`、`press_release_unclosed_key_reports_key_name_and_press_span`、`release_without_press_bad_param`、`duplicate_press_same_key_bad_param`、`release_unheld_key_bad_param`、`press_ctrl_and_ctrl_press_both_bad_param`、`partial_release_reports_remaining_unreleased_key`、Fixture `xmbc-unverified-press-release-blocked-until-verified` |
| `{CB:...}` 剪贴板、`{BRIGHTNESS±}`、`{MXADD}`/`{MYADD}`/`{MXSET}`/`{MYSET}`（含无冒号写法）、锁定开关 ON/OFF | `XMBC_UNSUPPORTED_TAG` | `cb_clipboard_unsupported`、`brightness_official_unsupported_tags`、`axis_mouse_move_unsupported_even_with_valid_params`、`axis_mouse_move_without_colon_still_unsupported_not_bad_param`、`lock_state_switch_tags_unsupported`、`brightness_and_lock_switch_tags_remain_unsupported_after_v12`（V1.2 起 `{VOL+}`/`{VOL-}`/`{MUTE}` 已改支持，见 `volume_and_mute_tags_are_now_supported_as_named_keys`） |
| `{ENTER}`、`{ESC}`、`{LCTRL}`、`{LALT}`、`{LSHIFT}`、`{WIN}`、`{A}`、`{F25}`、`{F01}`、`{MINUS}`、`{LEFTBRACKET}`、`{WAITMS100}`（漏冒号非已知标签头）、其他未知标签 | `XMBC_UNKNOWN_TAG` | `enter_alias_unknown_tag`、`lctrl_alias_unknown_tag`、`win_short_alias_not_in_xmbc_whitelist`、`letter_a_inside_braces_is_unknown_tag`、`f01_leading_zero_unknown_tag`、`waitms100_official_help_typo_rejected_unknown_tag` |
| 已知参数标签头缺冒号（`{WAITMS}`、`{SC}` 等）、参数 0/负数/超上限/空参/非数字/多冒号/多逗号/`x>y`、修饰标签带参、`clickHoldMs > 600000`、不可见 ASCII 控制字符 | `XMBC_BAD_PARAM` | `vkc_zero_bad_param`、`sc_256_bad_param`、`waitms_random_x_greater_than_y_bad_param`、`madd_missing_comma_bad_param`、`modifier_tag_with_colon_param_bad_param`、`option_click_hold_ms_over_600000_rejected_bad_param`、`ascii_control_char_in_text_rejected_not_silently_dropped` |
| 嵌套 `{`、未闭合 `{`、孤立裸 `}` | `XMBC_MALFORMED_BRACE` | `nested_open_brace_before_close_reports_malformed`、`unclosed_open_brace_at_eof_reports_malformed`、`lone_stray_closing_brace_reports_malformed`、`unclosed_malformed_span_starts_at_unclosed_open_brace` |
| 文本结束仍有未消费 `pending_modifiers`（含修饰后只有鼠标/非 ASCII 文本到末尾） | `XMBC_DANGLING_MODIFIER` | `dangling_modifier_names_and_suggestion_actionable`、`mouse_click_at_end_with_unconsumed_modifier_is_dangling`、`non_ascii_at_end_with_unconsumed_modifier_reports_dangling` |
| 超过 2 MiB UTF-16 码元 | `INPUT_TOO_LARGE` | `input_size_guard_works`、`input_too_large_rejected_with_no_candidates_and_suggestion` |

### 2.3 导出器边界、取消与识别测试索引

- **导出 peephole 与不可导出分支**：`peephole_ctrl_c_exports_exact_holdms_tag_and_letter`、`peephole_rejects_mismatched_down_up_modifier`、`peephole_rejects_modifier_as_clicked_k`、`cross_step_key_down_with_delay_rejected`、`unpaired_key_down_rejected_with_precise_index_node_path`、`bare_key_up_at_non_sequence_root_uses_empty_node_path`、`multiple_unsupported_nodes_all_listed_with_exact_paths`；原 `peephole_rejects_non_modifier_down_key` 因新能力改为 `non_modifier_key_down_tap_key_up_exports_press_release_roundtrip`，原 `peephole_allows_apps_as_k_but_not_as_m` 中 APPS 作为 `m` 改为断言走 `{PRESS}/{RELEASE}` 导出并往返；`key_label` 修饰键防裸标签兜底见 `key_label_modifiers_never_return_bare_modifier_tag`。`{PRESS}`/`{RELEASE}` 往返与拒绝见 `export_press_release_roundtrip_user_real_macro_identical`、`export_adjacent_key_down_up_mixed_with_key_tap_roundtrip`、`export_unbalanced_lone_key_down_and_key_up_unsupported`、`export_duplicate_press_and_release_before_press_unsupported`、`export_named_vkc_sc_sce_press_release_roundtrip_identical`、`export_modifier_press_release_without_peephole_still_unsupported`。
- **导出 `type_text` / 绝对移动 / 释放修饰拒绝**：`type_text_ascii_letters_rejected`、`type_text_braces_or_mixed_ascii_rejected`、`type_text_empty_rejected`、`release_modifiers_and_mouse_move_absolute_rejected`。
- **`repeat_times` 展开上限（≤ 20,000 叶子、≤ 1,048,576 字符，绝不截断）**：`repeat_times_exact_20000_leaves_boundary_ok`、`repeat_times_20001_leaves_over_boundary_rejected_with_node_path`、`repeat_times_exact_1mib_chars_boundary_ok`、`repeat_times_over_1mib_chars_rejected_even_when_leaves_under_20000`、`repeat_times_nested_counts_over_budget_rejected_at_outer_path`、`repeat_times_u32_max_count_with_nonempty_body_rejected_no_oom`、`repeat_times_over_limit_never_truncates_and_outputs_no_partial_siblings`、`repeat_times_inner_unsupported_leaf_reports_inner_child_path`。
- **取消协议（契约 2.2）**：`pre_cancelled_request_returns_cancelled_outcome_and_clears_explicitly`、`mid_parse_cancel_at_tag_boundary_checkpoint_aborts_early`、`mid_parse_cancel_at_1024_char_scan_checkpoint_aborts_early`、`cancel_flag_guard_drop_cleans_marker_and_subsequent_same_id_parse_succeeds`。
- **自动识别 `detect`（PRD 14.2）**：`detect_typical_ctrl_lmb_waitms_scores_80_to_90_with_evidence`（纯标签 85）、`detect_pure_lua_on_event_scores_below_60`（纯 `function OnEvent` Lua 为 5）、`detect_mixed_lua_and_xmbc_tags_downweighted_and_lua_wins`（混合 40）、`detect_pure_tags_wins_choose_auto_adapter_id`。
- **Fixture 与模糊测试**：`fixture_cases_json_all_cases_pass_contract_9_1`（逐条按契约 9.1 跑 `parse` 与 `export_xmbc` 并在失败时打印 `case.id`）、`fixture_original_12_seed_ids_and_expectations_unchanged_first`、`proptest_random_simkeys_like_strings_never_panic_or_emit_partial_or_release_nodes`、`proptest_brace_tag_params_and_brace_fragments_never_panic`。
- **全部单测中所有非取消类 Error 诊断均带中文 `message`、`.with_source` 生成的 1-based 行列 `span` 与 `sourceExcerpt`、以及可操作 `.with_suggestion`**（在 Fixture 驱动测试中逐条强制断言）。

### 2.4 未覆盖动态行为风险（留给真机 UAT 与阶段 2 集成验证）

1. **未运行官方 `XMouseButtonControl.exe` 做动态行为比对**：本适配器严格按官方 2.20.5 静态资源核验结论与契约 7.3 实现。以下细节需在阶段 3 真机 UAT 与原版 XMBC 2.20.5 对照：不同 SendMethod 下裸大写字母/符号的 Shift 行为（本软件按契约统一不自动加 Shift，需 Shift 显式写 `{SHIFT}`）、`{CLEAR}` 对真实目标窗口输入状态的影响、`{WAITMS:x-y}` 随机区间的实际分布表现。
2. **码值与特殊系统键**：`{EXT:n}` 与 `{VKC:n}` 均按契约映射为 `VirtualKey`（扩展位由 `is_extended_vk`/`resolve_key_ref` 推导），部分非列表内扩展 VK 在目标应用中的效果、`{SC:n}`/`{SCE:n}` 对任意 1..=255 扫描码在目标程序中的识别、以及 `PAUSE`/`PRTSCN` 扫描码模式回退 VK（`scan_code=0`）的实际效果，需真机 UAT 抽查。
3. **`type_text` 注入兼容性**：非 ASCII 合并为 `type_text` 后由后端通过 Unicode 字符注入（`KEYEVENTF_UNICODE`），在管理员权限目标进程（UIPI）、部分游戏或远程桌面中的兼容性需在真机 UAT 验证；本适配器单元测试不执行任何真实 `SendInput`。
4. **自动识别需双适配器联测**：`detect` 单测中与 Lua 的 `choose_auto_adapter_id` 分流使用模拟 Lua `DetectionResult` 验证分值差距规则；阶段 2 集成 `AdapterRegistry` 后需用 `source-ghub-lua` 的真实 `detect` 输出复测纯 XMBC、纯 Lua 与混合文本的自动预选行为。
5. **媒体/浏览器键与 `{RUN*}`（V1.2 已更新，ADR 0010）**：`{MEDIAPLAY}`/`{MEDIASTOP}`/`{MEDIANEXT}`/`{MEDIAPREV}`、`{VOL+}`/`{VOL-}`/`{MUTE}`、`{BACK}`/`{FORWARD}`/`{STOP}`/`{REFRESH}`/`{WEBHOME}`/`{SEARCH}`/`{FAVORITES}` 已加入白名单并映射到 `keys.rs` 规范键（`scan_code=0`、`extended=true`，走 VK 回退）；`{RUN*:...}` 不再是恒拒绝：合法绝对 `.exe` 路径编译为 `launch_app` 并附 Warning `XMBC_RUN_REQUIRES_AUTHORIZATION`，保存/导入前需显式授权；`{RUNADM:...}` 永远拒绝。真实媒体键/浏览器键效果与真实外部程序启动需按 `docs/test-plans/uat-v1.2.md` 手工验收。
6. **相邻 `type_text` 合并的节点粒度**：源文本中仅隔着被后续按键吸收的修饰标签（如 `测试{CTRL}éK` 中的 `测试` 与 `é`）产生的两个相邻 `type_text` 节点，导出后中间无 ASCII 分隔符，重新解析会按“连续非 ASCII 合并”规则合并成一个 `type_text`（Unicode 文本内容完全一致，仅节点切分粒度变化，已有专门测试覆盖说明）。
