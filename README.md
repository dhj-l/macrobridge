# MacroBridge

MacroBridge 是一款 Windows x64 本地桌面工具，用于把 **XMBC SimKeys 文本** 与 **罗技 G HUB Lua 文本** 中的安全静态子集统一编译为受限 IR（中间表示），再由软件内部状态机解释执行，从而实现跨品牌的鼠标宏复用。

它**不提供驱动级代码、网络访问或反作弊绕过能力**：XMBC / G HUB Lua 默认只做静态解析并编译为受限 IR；仅对静态无法表达的 G HUB Lua 脚本提供内置隔离 Lua 5.1 沙箱运行时（禁用 io/os/package/debug/require/load 等能力，只开放白名单键鼠 API、内存与时长上限、可随时取消）；外部程序启动默认关闭，只有在用户完成两步确认显式授权并开启总开关后，运行时才会经不带参数、不经 shell 的平台启动器执行已授权路径（失败即拒绝），所有解析、校验与执行均在严格的安全边界内完成。

- 发布版本与安装包：[GitHub Releases](https://github.com/dhj-l/macrobridge/releases)
- 路线图与阻塞项状态：[docs/roadmap-status.md](docs/roadmap-status.md)
- 真机手工验收清单（UAT V1.2）：[docs/test-plans/uat-v1.2.md](docs/test-plans/uat-v1.2.md)
- 许可证：[MIT](LICENSE)

## 主要功能

- **多来源宏导入**：解析 XMBC SimKeys 与 G HUB Lua（安全静态子集），生成统一 IR；对静态无法表达的 G HUB Lua 脚本提供隔离 Lua 5.1 沙箱运行时模式（ADR 0009）；支持导入 XMBC 2.20.5 完整配置文件（`XMBCSettings.xml`）并按层拆分为方案；支持官方 2.20.5 的媒体键（`{MEDIAPLAY}`/`{MEDIASTOP}`/`{MEDIANEXT}`/`{MEDIAPREV}`）、音量键（`{VOL+}`/`{VOL-}`/`{MUTE}`）与浏览器键（`{BACK}`/`{FORWARD}`/`{STOP}`/`{REFRESH}`/`{WEBHOME}`/`{SEARCH}`/`{FAVORITES}`）；对不支持的语法明确报错，不静默忽略或伪造结果。
- **宏库管理**：宏列表与详情、步骤预览与步骤编辑器（增删/改参/上移下移/随机延迟节点，以及**子树复制、剪切、粘贴到所选后或容器内**，粘贴前按 ProgramValidator 同级限制预检节点数与深度）、诊断信息、XMBC 导出与回编译、宏试运行、按键录制为宏（3 秒可取消倒计时后开始；录制期间不触发既有宏、不吞原键；全局停止热键 `Ctrl+Alt+Shift+F11`、急停 `Ctrl+Alt+Shift+F12` 取消录制；组合键/长按按真实顺序生成 key_down/key_up，鼠标长按为 down+延时+up，滚轮录为垂直滚轮；自动合并连击、忽略系统热键/自身窗口点击/注入事件）。
- **方案配置**：鼠标按键槽位与触发绑定（含单次、按住循环、按下/松开配对、开关切换等模式），支持热键、按键识别模式（点击物理鼠标键直接录入，左键永不屏蔽，识别期间只投递自测事件、不触发宏）、按住临时层（Fn 层，层触发键仅鼠标中键/X1/X2，松开即恢复并安全取消层内循环任务）。
- **按应用自动切换**：按前台进程名/通配规则自动切换方案（手动切换后默认锁定 30 分钟可解除，不抢焦点、不改变总开关/急停）。
- **运行控制与监控**：总开关（默认 `Ctrl+Alt+M`）、急停（默认 `Ctrl+Alt+Shift+F12`）、实时任务状态、运行日志与自检。
- **本地数据管理**：方案/宏配置原子写入、Schema 版本校验、配置包导入导出（配置包**不携带也不继承**外部程序启动授权，导入/导出时强制剥离/重置）。
- **受控外部程序启动（可选、默认关闭、高风险）**：XMBC `{RUN:...}`/`{RUNHID:...}`/`{RUNMAX:...}`/`{RUNMIN:...}`/`{RUNINA:...}` 编译为 `launch_app` 步骤；默认总开关关闭，必须在「设置 → 外部程序启动（高风险）」中经**两步确认**（核对完整规范化路径 + 勾选风险确认）授权路径并显式开启总开关；仅接受带盘符的本地绝对 `.exe` 路径，不支持命令行参数/相对路径/裸 exe 名/UNC 路径，不经 shell；运行时再次 fail-closed 复核（总开关、允许列表、文件仍存在且非重解析点/规范一致），同一路径每 60 秒最多启动 6 次；`{RUNADM:...}` 管理员启动永远拒绝。
- **开机自启（设置页 `launchAtStartup`）**：开启后把带双引号的当前可执行文件全路径（`"<exe>"`，不带参数）写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 值名 `MacroBridge`，关闭时移除该值；保存失败会回滚并保持旧设置，只读配置模式禁止修改系统启动项，启动时按当前设置 best-effort 对齐（失败仅记 Warning 不阻塞启动）。建议安装在稳定路径（如 Program Files），避免移动程序后启动项失效。

## 技术架构

| 路径 | 职责 |
|---|---|
| `crates/core-types` | 领域模型、受限 IR、键表与扫描码、错误码、IPC 契约与 Schema 定义 |
| `crates/source-xmbc` | XMBC SimKeys 解析与导出（白名单标签；媒体/音量/浏览器键；`{RUN*:...}` 编译为 `launch_app` 并附加授权 Warning，`{RUNADM:...}` 永远拒绝） |
| `crates/source-ghub-lua` | G HUB Lua 静态子集解析（AST 静态分析）与运行时降级判定 |
| `crates/ghub-lua-runtime` | G HUB Lua 隔离沙箱运行时（内置 Lua 5.1，白名单键鼠 API、禁用 io/os/package/load 等，带内存/时长上限与取消检查） |
| `crates/engine` | 纯状态机执行引擎（不直接调用系统输入 API，不阻塞等待） |
| `crates/win-platform` | Windows 低层钩子、`SendInput`、全局热键、高精度定时器与受控外部程序启动器（`CreateProcessW`，完整绝对路径、无参数、不经 shell）等平台能力 |
| `crates/profile-store` | 配置存储、原子写盘、导入预览与配置包合并 |
| `crates/app-service` | 应用服务层：引擎调度、事件聚合、日志、权限与生命周期协调 |
| `apps/desktop` | Vue 3 + Naive UI 前端界面与 Tauri 2 桌面壳层 |
| `docs/schema/api.schema.json` | 机器生成的 IPC JSON Schema（与 Rust 类型保持同步） |
| `fixtures` | 解析器、引擎与配置存储的测试夹具 |
| `scripts` | 本地构建、签名、清单检查与发布产物校验脚本 |

核心设计：

- **统一受限 IR**：外部文本只在导入时解析一次，经静态校验后成为不可变强类型 IR，运行时只解释已编译程序。
- **安全边界**：宏任务具备独立输入账本、逆序释放与释放屏障；自有注入事件通过 `dwExtraInfo` 魔术值识别，避免自触发。
- **Fail-Closed**：急停、取消、异常保护会取消任务并释放所有已按下输入，总开关关闭后需用户显式恢复。
- **IPC 契约单一事实源**：以 `crates/core-types` 为准，共 **60** 个 Tauri IPC 命令（56 个既有命令 + V1.2 的 `prepare_external_launch_authorization`/`authorize_external_launch`/`revoke_external_launch`/`set_external_launch_enabled`）；修改后运行 `pnpm api:generate` 同步 `apps/desktop/src/types/api.ts` 与 `docs/schema/api.schema.json`，`pnpm api:check` 在 CI 中校验无漂移。

## 环境要求

- Windows 10/11 x64
- [Rust](https://rustup.rs/) `1.101.0`（`rust-toolchain.toml` 会由 rustup 自动安装，含 `rustfmt` 与 `clippy`）
- Visual Studio 2022 Build Tools（MSVC v143 x64 生成工具与 Windows SDK）
- Node.js 24 与 pnpm `10.2.0`
- WebView2 Runtime（Windows 11 自带；Windows 10 通常已随 Edge 安装）

> 仓库内 `.cargo/config.toml` 默认使用 `rsproxy.cn` 镜像加速 crates 下载。如在其他网络环境下构建，可将其中的 `[source.crates-io]` 替换配置注释或删除后改用 crates.io。

## 快速开始

```powershell
# 安装前端依赖（冻结锁文件）
pnpm install --frozen-lockfile

# 校验生成的 TypeScript 类型与 JSON Schema 是否与 Rust 契约一致
pnpm api:check

# 前端类型检查与构建
pnpm --dir apps/desktop typecheck
pnpm --dir apps/desktop build

# Rust 全工作区测试
cargo test --workspace
```

### 开发模式

在 Tauri 窗口中运行完整应用（前端热更新 + Rust 后端）：

```powershell
pnpm --dir apps/desktop tauri dev
```

仅在浏览器中调试前端界面（自动使用内存 Mock 传输层，不启动 Rust 后端）：

```powershell
pnpm --dir apps/desktop dev
# 打开 http://localhost:1420
```

### 质量检查（与 CI 一致）

```powershell
node scripts/bump-version.mjs --check
pnpm api:check
pnpm --dir apps/desktop typecheck
pnpm --dir apps/desktop test:ui
pnpm --dir apps/desktop build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=4
```

### CI / CD 与版本发布

- **CI（`.github/workflows/ci.yml`）**：每次 push 到 `main` 及 Pull Request 自动在 GitHub 托管 Windows runner 上执行——版本号一致性检查、`api:check`、前端类型检查 / `test:ui` / 生产构建、`cargo fmt --check`、`clippy -D warnings`、`cargo test --workspace`，并缓存 Cargo 与 pnpm 依赖。
- **CD（`.github/workflows/release.yml`）**：在 GitHub Actions 页面手动触发 `Release` 工作流（或使用 `gh workflow run release.yml`），支持两种版本控制方式：
  - **自动递增**：`version` 留空，选择 `bump=patch|minor|major`（默认 `patch`），基于当前版本与最新 `v*` 标签计算下一个版本；
  - **手动指定**：填写 `version`（如 `0.1.1` 或 `v0.1.1`）；若该版本标签已存在且与当前 `main` 版本一致，则重建并覆盖当前 Release 的附件（不移动标签），否则拒绝覆盖旧版本。
- Release 工作流会自动：更新 `Cargo.toml` / `Cargo.lock` / `package.json` / `apps/desktop/package.json` / `apps/desktop/src-tauri/tauri.conf.json` 的版本号 → 提交 `chore(release): vX.Y.Z` 并打 `vX.Y.Z` 标签推送到 `main` → 运行发布前快速检查 → 从仓库 Secrets 导入代码签名证书并信任 → 调用 `scripts/build-signed-release.ps1` 构建签名 Release/NSIS → 生成 `MacroBridge-X.Y.Z-SHA256SUMS.txt` 与更新说明 → 创建/更新 Latest GitHub Release 并上传 `MacroBridge_X.Y.Z_x64-setup.exe`、`macrobridge-desktop.exe`、校验和文件。
- 云端签名依赖仓库 Secrets：`MACROBRIDGE_CERT_PFX_BASE64`（可导出 PFX 证书的 Base64）与 `MACROBRIDGE_CERT_PASSWORD`。对应代码签名证书 Subject 为 `CN=MacroBridge Local Code Signing (dhj-local)`，公钥证书提交在 `docs/certs/MacroBridge-Local-CodeSigning.cer`。
- 发布前本地预览版本号：`node scripts/bump-version.mjs --show` / `--next patch|minor|major` / `--validate 0.1.1`。

如果 PowerShell 中未加载 MSVC 环境或 `cargo` 不在 `PATH`，可使用仓库脚本：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-msvc.ps1 test --workspace
```

### 构建安装包

普通构建：

```powershell
pnpm --dir apps/desktop tauri build
```

产物位于 `target/release/`：

- `macrobridge-desktop.exe`：主程序
- `bundle/nsis/MacroBridge_<版本号>_x64-setup.exe`：NSIS 安装包（`perMachine` 模式，版本号取自 `apps/desktop/src-tauri/tauri.conf.json`）

### 签名 Release 与证书信任（UIAccess）

Release 版主程序嵌入 `uiAccess="true"` 清单，用于在无需以管理员身份运行的情况下向更高完整性级别的窗口发送输入。Windows 要求此类程序必须带有**本机受信任根证书链**的有效签名，否则会拒绝启动（错误 740），因此需要按来源信任对应证书：

- **安装官方发布的云端签名版本（普通用户）**：克隆或下载仓库后，双击 `scripts\install-release-cert.cmd`（会弹出一次 UAC 确认），把 `docs/certs/MacroBridge-Local-CodeSigning.cer` 公钥证书导入本机 `LocalMachine\Root` 与 `LocalMachine\TrustedPublisher`；之后再运行 GitHub Release 中的 `MacroBridge_X.Y.Z_x64-setup.exe` 即可。公钥证书不包含私钥，可安全分发。
- **本地开发 / 手动签名构建**：
  ```powershell
  # 1. 若当前用户证书存储中没有开发签名证书，则新建一张（已有则复用）
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/setup-uiaccess-dev-cert.ps1

  # 2. 将根证书导入本机受信任根存储（会触发一次 UAC 确认，可双击运行）
  .\scripts\install-trusted-dev-cert.cmd

  # 3. 构建并签名 Release 可执行文件与 NSIS 安装包（输出路径自动带当前版本号）
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-signed-release.ps1

  # 4. 校验产物签名、清单与安装后副本
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify-release-artifacts.ps1
  ```

说明：上述证书均为自签名证书，仅适合开发与内部测试；面向普通用户的公开发行应使用正规代码签名证书。安装到 `C:\Program Files\MacroBridge` 需要管理员权限。

## 安全边界与非目标

- **G HUB Lua 双路径**：可静态编译的脚本走白名单静态子集解析与静态求值（不执行 Lua）；静态无法表达的脚本走**隔离 Lua 5.1 沙箱运行时**（`ghub-lua-runtime`，ADR 0009：禁用 io/os/package/debug/require/load 等能力、仅开放白名单键鼠 API、内存与时长上限、可随时取消/急停）。
- **外部程序启动默认禁止且受控**：`{RUN*:...}` 仅在默认关闭的总开关 + 用户两步确认显式授权的路径 + 运行时不满足即 fail-closed 的条件下才会经平台启动器执行（完整绝对 `.exe` 路径、无命令行参数、不经 shell/PATH 查找、同一路径 60 秒内最多 6 次）；`{RUNADM:...}` 管理员启动永远拒绝；不提供网络/剪贴板（`{CB:...}` 仍不支持）等危险操作。
- 不提供内核驱动、不尝试绕过反作弊或操作系统安全机制。
- 动态循环、未知标签、无法无损导出的 IR 均明确返回错误或列明原因，绝不静默降级。
- 请仅在合法合规的场景中使用本软件，并遵守相关游戏/软件的服务条款；因使用本软件产生的任何账号处罚或损失由使用者自行承担。

## 贡献指南

欢迎提交 Issue 与 Pull Request：

1. 从 `main` 创建分支并完成修改。
2. 保持与 CI 一致：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、前端检查与 `pnpm api:check` 全部通过。
3. 修改 `crates/core-types` 后必须运行 `pnpm api:generate` 同步生成文件，**不要手动编辑** `apps/desktop/src/types/api.ts` 与 `docs/schema/api.schema.json`。
4. 新增或修改解析/执行行为时，请同步补充 `fixtures/` 用例与自动化测试。
5. 遵守上述安全边界，不接受绕过白名单、执行外部代码或反作弊规避类改动。

## 许可证

本项目基于 [MIT License](LICENSE) 开源。
