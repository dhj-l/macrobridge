# ADR 0006：方案页按键识别保护与对齐 XMBC 的 UIAccess 免管理员游戏输入

- 状态：已接受（阶段 2 增补实施记录，2026-12-30）
- 关联：PRD 6.3 / 11.5 / 16.1 / 16.2 / 16.3，`docs/api-contract.md` 4.4、4.5、5、7.5、7.7，ADR 0003 / 0004 / 0005

## 1. 背景与已实锤根因

1. **方案配置页按鼠标键有高亮，但右键菜单和前进/后退仍生效**：`set_key_flash_enabled` 是纯旁路观察，原事件照常放行给系统并投递引擎；钩子吞键只在 `triggers_enabled == true` 且绑定 `blockOriginal: true` 时生效。方案页总开关关闭或右键/X1 未绑定时，右键直达 WebView2 弹默认菜单、X1/X2 直达内嵌 Chromium 触发浏览器后退/前进导航。
2. **普通权限下向高权限游戏窗口发送 `SendInput` 被 UIPI 拦截**：官方 XMBC 2.20.5 由 explorer 普通拉起、未用管理员方式启动，但其程序位于仅管理员可写的 `%ProgramFiles%`、PE 清单含 `<requestedExecutionLevel level="asInvoker" uiAccess="true">`、Authenticode 签名链入系统受信任根。这满足微软 UIAccess 三要素（`uiAccess="true"` 清单 + 受信任根链签名 + 安全目录），进程令牌获得 `TokenUIAccess` 特权后可向高完整性级别窗口发送 `SendInput`。不满足条件时程序仍可正常启动，只是无豁免权限。

## 2. 决策一：方案页「按键识别模式」（只高亮、屏蔽默认行为、绝不触发宏）

- **契约（第 44 个命令）**：`core-types` 新增 `SetMouseIdentificationModeArgs { enabled: bool }` 与 `ALL_COMMAND_NAMES` 中的 `set_mouse_identification_mode`；`AppService::set_mouse_identification_mode(&self, enabled: bool) -> Result<(), ApiError>` 只操作原子标志/心跳时间戳/`sync_lock` 内钩子原子布尔同步及 `clear_suppression()`，绝不 `send_ctrl_and_wait` 阻塞等引擎线程；仅状态翻转时写一条 Info 日志。`src-tauri` 注册第 44 个命令；`pnpm api:generate` 重生成 `api.ts` 与 `api.schema.json`。
- **独立吞键掩码**：`SuppressionState` 新增 `ident_suppressed_mouse_mask: u8`，绝不与 `suppressed_mouse_mask` 混用。识别模式开启且非自有注入时只处理 `Right / Middle / X1 / X2`：Down 置位并吞；Up 仅在该位已置位时清位并吞（闭合配对），否则放行给系统；**左键永不屏蔽**。`clear_all_suppression()` 同步清零识别掩码；自有注入绕过识别模式照旧放行并进 `normal_tx` 供引擎计数。
- **事件分流**：`HookEvaluation` 新增 `ident_consumed`；被识别模式消费的物理按键事件设 `should_swallow = true`（系统收不到），`deliver_hook_event_ex` 只投 `self_test_tx`（不投 `normal_tx` / `release_tx`，引擎完全看不到，即使总开关开着也绝不触发宏），高亮泵按原有 220ms 最短可见窗口点亮图示并联动卡片与「最近按下」。
- **三标志并集与锁顺序**：`InputEventSwitches` 新增第三个独立标志 `identification_active`，`apply` 在同一把 `sync_lock` 内先更新标志、再同步 `hook.set_self_test_enabled(panel || key_flash || identification)` 与 `hook.set_mouse_identification_enabled(identification)`（锁顺序固定：先 `sync_lock`，后 `hook_handle`）。`HookShared` 新增原子布尔 `mouse_identification_enabled`，`HookHandle` 提供 `set_mouse_identification_enabled(bool)` / `is_mouse_identification_enabled()`；`spawn_hook_monitor` 重装钩子时在临界区恢复两个状态。
- **绝不残留全局右键失灵**：后端记录单调时钟心跳；`enabled=true` 每次调用刷新心跳（幂等兼作续期）；前端每 5 秒续期一次，卸载清理定时器。钩子监控线程每 2 秒 tick 检查，超过 20 秒自动关闭识别模式（清标志、同步钩子、`clear_suppression()`、写 Warning 日志）。显式 `enabled:false`、`emergency_stop()`、`set_master_enabled()`、`switch_profile` / `switch_profile_relative` 成功切换、主窗口隐藏到托盘或退出流程均无条件强制关闭并 `clear_suppression()`；前端 `ProfilesView.vue` / `MouseKeyIndicator.vue` 在路由离开与 `onBeforeUnmount` 也显式调用关闭（后端幂等、不刷日志）。
- **前端**：`utils/mouseIdentification.ts` 提供纯逻辑 `createMouseIdentificationLifecycle`（5 秒心跳续期、停止清理、竞态与失败兜底）与 `attachContextMenuGuard`（开启期间在方案配置页根容器取消 `contextmenu` 默认行为，关闭或卸载立即恢复）；`MouseKeyIndicator.vue` 新增独立开关「屏蔽鼠标默认行为（仅识别按键，不触发宏）」，随页面进入默认开启，关闭「实时高亮」时联动关闭、重开时恢复开启，文案明确“左键保持正常方便点界面”。

## 3. 决策二：UIAccess 清单 + 本机自签名 + Program Files 安装全链路

- **自定义清单**：新增 `apps/desktop/src-tauri/windows/app.manifest`（UTF-8 无 BOM），同时包含 Common-Controls v6 dependency、`<trustInfo>` 下 `requestedExecutionLevel level="asInvoker" uiAccess="true"`、Win10/11 `<compatibility><supportedOS>`（不写 `dpiAware`，避免与运行时 `init_dpi_awareness_per_monitor_v2()` 冲突）。`build.rs` 用 `tauri_build::Attributes::new().windows_attributes(WindowsAttributes::new().app_manifest(...))` 调用 `tauri_build::try_build`，并显式输出 `cargo:rerun-if-changed=windows/app.manifest` 与 `windows/app.dev.manifest`。构建产物通过单元测试（清单源文件内容）与集成测试（`env!("CARGO_BIN_EXE_macrobridge-desktop")` 读取真实 exe 字节断言 `level="asInvoker"` / `Microsoft.Windows.Common-Controls`，Release 断言 `uiAccess="true"`、debug 断言 `uiAccess="false"`）+ `scripts/check-exe-manifest.ps1`（Release 产物强制断言 `uiAccess="true"`）双重校验。
- **实测修正（与本轮 Prompt 假设不同）**：本机实测表明，Windows 会**拒绝启动**未签名或证书根链未受信任的 `uiAccess="true"` 可执行文件（`cargo test` 运行 `macrobridge-desktop` 测试可执行文件时报 `os error 740 请求的操作需要提升`；自签名但根证书未导入时同样无法启动）。由于 `tauri_build` 的 `compile_for_everything()` 会把清单链接进该包所有目标（含 lib/test 可执行文件），因此新增 `windows/app.dev.manifest`（同样保留 Common-Controls v6 与 `asInvoker`，仅 `uiAccess="false"`），`build.rs` 按 `PROFILE == "release"` 选择：正式 Release 嵌入 `app.manifest`（`uiAccess="true"`），debug/test 嵌入 `app.dev.manifest`。因此 `target\release\macrobridge-desktop.exe` 在用户完成步骤①（导入根证书）之前无法直接双击启动属 Windows 预期安全行为，不是构建缺陷；导入根证书并安装到 `Program Files` 后才会获得 UIAccess 并正常启动。
- **NSIS perMachine**：`tauri.conf.json` 的 `bundle.windows.nsis.installMode = "perMachine"`，默认安装到 `C:\Program Files\MacroBridge`（仅管理员可写安全目录）；安装阶段弹一次 UAC 属正常行为，装好后日常双击启动不弹 UAC。
- **本机自签名证书**：`scripts/setup-uiaccess-dev-cert.ps1` 幂等检查/创建 `CN=MacroBridge Local Code Signing (dhj-local)`（RSA 3072 / SHA256 / `CodeSigningCert` / `KeyExportPolicy NonExportable`，私钥留在 `CurrentUser\My`），仅导出公钥 `.cer`；非管理员时绝不静默修改系统根证书库并输出指引；管理员或 `-InstallTrust` 时导入 `LocalMachine\Root` 与 `LocalMachine\TrustedPublisher` 并校验。`scripts/install-trusted-dev-cert.cmd` 通过 `Start-Process powershell -Verb RunAs` 只弹一次 UAC。`scripts/remove-uiaccess-dev-cert.ps1` 只删除 Subject 精确相等的证书（逐个复核 Subject，绝不批量清理根证书库）。
- **签名时机与构建顺序（2026-12-30 修正）**：`scripts/sign-macrobridge.ps1` 用 `Set-AuthenticodeSignature -HashAlgorithm SHA256` 签名并以 `Get-AuthenticodeSignature` 校验，默认要求 `Status = Valid`，否则输出状态并以非零退出（提示先导入根证书）；`-AllowUntrusted` 仅用于根证书导入前的本地验证（接受 `UnknownError`/`NotTrusted` 并告警）。每次调用向 `%TEMP%\macrobridge-sign.log` 追加一行 UTF-8 JSON 日志（时间、目标路径、大小、签名前后 SHA-256、是否含 `__TAURI_BUNDLE_TYPE_VAR_NSS` / `__TAURI_BUNDLE_TYPE_VAR_UNK`、签名前后 `Status` 与签名者 Thumbprint）。基础 `tauri.conf.json` 仍不写 `signCommand`（避免根证书未信任的机器普通 `tauri build` 被阻塞），改由 `scripts/build-signed-release.ps1` 生成临时合并配置（`build.beforeBuildCommand` 置为 no-op + `bundle.windows.signCommand` 调用签名脚本），单次执行 `pnpm --dir apps/desktop tauri build --bundles nsis --config <临时配置>`。
- **根因修正（此前两阶段签名的缺陷）**：Tauri NSIS 打包器在打包前会对主 exe 做 bundle-type 二进制补丁（`__TAURI_BUNDLE_TYPE_VAR_UNK` → `__TAURI_BUNDLE_TYPE_VAR_NSS`，仅 3 字节）并在打包后恢复源文件。旧流程在 `tauri build` 之前签名主 exe，导致打进安装包的副本是“补丁后签名已失效”的版本，安装后 `Get-AuthenticodeSignature` 为 `HashMismatch`，Windows 启动带 `uiAccess="true"` 清单的程序时返回“从服务器返回了一个参照”而无法启动；旧脚本“对比打包前后 exe SHA-256 一致证明签名未丢失”的校验因 Tauri 恢复源文件而恒为通过，属于假保证。现改用 Tauri 官方 `signCommand`：Tauri 在 `patch_binary()` 之后、NSIS 打包之前调用签名脚本（同时也对 NSIS 插件 DLL 与生成的安装包调用），`build-signed-release.ps1` 读取签名日志断言存在“含 NSS 的主 exe 且 `Status=Valid`”与“NSIS 安装包 `Status=Valid`”两条记录，否则非零退出；打包完成后脚本再对 Tauri 恢复的 UNK 源 exe 补签一次，使 `target\release\macrobridge-desktop.exe` 也是 `Valid` 的 UNK 产物。
- **交付后验收**：新增只读脚本 `scripts/verify-release-artifacts.ps1`，检查 `target\release\macrobridge-desktop.exe`（含 `uiAccess="true"` / `asInvoker` / `__TAURI_BUNDLE_TYPE_VAR_UNK` 且 `Status=Valid`）、NSIS 安装包（`Status=Valid`），以及若已安装的 `C:\Program Files\MacroBridge\macrobridge-desktop.exe`（必须含 `__TAURI_BUNDLE_TYPE_VAR_NSS` 且 `Status=Valid`，否则 FAIL——即本次漏检回归点）；`build-signed-release.ps1` 末尾自动调用并透传退出码。
- **安全边界**：Agent 自动执行范围限于无需管理员权限的步骤（创建 `CurrentUser\My` 证书、签名、产出 Release 与 NSIS）；**未经用户明确同意不导入 `LocalMachine\Root`、不安装到 `C:\Program Files`**。

## 4. 决策三：真实 `uiAccess` 状态与顶栏展示

- `win-platform::permissions::has_ui_access()` 通过 `OpenProcessToken` + `GetTokenInformation(TokenUIAccess=26)` 读取 DWORD，非 0 即持有豁免，任何失败安全返回 false（unsafe 仅位于 `win32/sysinfo.rs`）。
- `core-types::EngineStatusDto` 追加 `#[serde(default)] pub ui_access: bool`（`from_runtime` 默认 false），`app-service` 启动时以真实检测值覆盖（`AppServiceOptions.ui_access_override` 仅测试注入），状态快照与推送事件一致透传。
- 顶栏 `TopStatusBar.vue`：管理员显示「管理员权限运行」；普通权限 + UIAccess 显示正向标签「普通权限 · UIAccess 已启用」并说明已获微软 UIAccess 豁免；普通权限且未启用显示中性标签「普通权限 · 未开启 UIAccess」并提示未签名/不在 Program Files 时不生效，同时保留「以管理员身份重启」按钮作为兜底（不再作为首选方案）。

## 5. 配套诊断与体验修复

1. **运行全链路日志**：引擎宿主按任务/绑定 ID 检测新出现的非 LiveTest 任务写 Info 日志（500ms 节流）：`宏任务已启动：宏「<名称>」由 <触发键> 触发（模式=<中文模式名>），当前运行权限=<管理员|UIAccess豁免|普通权限>`；`MACRO_RUN_FINISHED` 日志追加中文结果解释，`CancelledByRelease` 且 `HoldRepeat` 时追加一次性连招建议。
2. **引擎 Up 第三方注入过滤对称性**：`KeyUp` / `MouseUp` 保留 `physically_pressed_*` 移除与 `release_barrier` 清理，但在 `is_injected() && (settings.ignore_third_party_injected_triggers || routing.ignore_third_party_injected_triggers)` 时跳过 `handle_hold_release_for_trigger` / `start_pair_release_for_trigger`，防止第三方注入假松开打断物理按住的 `holdRepeat`；选项关闭时保持原行为。
3. **保持时长引导与批量调整**：`utils/macroDuration.ts` 提供纯函数 `estimateProgramDurationMs` 与不可变 `raiseShortHoldMs`；`BindingEditorModal.vue` 异步 `get_macro` 估算耗时，估算 > 3 秒且模式为 `holdRepeat` 时提示按住循环风险；`MacroStepsTab.vue` 顶部新增「批量调整保持时长…」，显示影响处数并经二次确认后调用 `apply_macro_ir_draft` 原子保存。设置页键盘模式区仅保留非强制提示（个别游戏可切 `scanCode`），不再把切扫描码作为硬性要求。

## 6. 明确边界

- `uiAccess` 是 Windows 官方给辅助功能/输入自动化工具的标准机制，本项目不做内核驱动、不绕过反作弊、不修改 `EXTRA_INFO_MAGIC` 防自触发机制；提示在线游戏宏使用风险但不阻断本地功能。
- 所有自动测试使用 `MockInputSink` 与临时目录，不触碰真实 OS 键鼠、不安装真实全局钩子、不弹 UAC；真实全局钩子、真实 `SendInput`、UAC 交互与 Program Files 安装留待用户按 3 步指引真机验证。
