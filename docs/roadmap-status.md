# MacroBridge 路线图与 PRD 22 状态总表

> 基线：`863b023`（V1.1 + 收尾，Rust 953 passed / 4 ignored、前端 92/92）。
> 本轮（V1.2 收尾 + V1.1-3 块复制粘贴 + 验收文档）实现提交：`02a3664`。
> V1.2 验收遗留修复（1 个 P1 + 若干 P2）见提交历史：`commit_xmbc_config_import` 事务内外部启动授权复核与 `config_xml` 候选 Warning 并入、启动队列代次失效、总开关两步确认、Mock 写入路径授权、仅 ASCII 路径比较、粘贴限额与 cut 一次性语义等。
> 详细设计见各 ADR 与本轮 `docs/adr/0010-v1.2-xmbc-media-browser-and-gated-external-launch.md`。

## 1. PRD 22 V1.1 状态

| 编号 | 条目 | 状态 | 对应提交 / ADR / 测试 |
|---|---|---|---|
| V1.1-1 | XMBC 2.20.5 完整配置（`XMBCSettings.xml`）导入：方案拆分、绑定映射、未支持报告 | 已完成（历史基线） | 提交 `142d0dc`、`319b3cf` 等；ADR 0008；`crates/app-service/src/xmbc_config.rs`、`tests/xmbc_config_tests.rs`、`crates/source-xmbc/src/config_xml.rs`、fixture `fixtures/xmbc/xml/xmbcsettings-2.20.5-sample.xml` |
| V1.1-2 | 按应用自动切换方案（进程名/通配规则、手动锁定、默认方案兜底） | 已完成（历史基线） | 提交 `142d0dc`；`crates/app-service/src/auto_switch.rs`、`tests/auto_switch_tests.rs`；前端 `utils/autoSwitch.ts`、`tests/autoSwitch.test.mjs` |
| V1.1-3 | 步骤编辑器（拖/移/增删/改参、随机延迟节点、本地草稿与 ProgramValidator 预检）；**本轮补齐子树复制/剪切/粘贴** | 已完成（本轮补齐块操作） | 历史：`MacroStepsTab.vue` + `irDraft.ts`；本轮：`irDraft.ts` 新增 `copyIrNodeAtPath`/`cutIrNodeAtPath`/`pasteIrAfter`/`pasteIrIntoContainer`/`analyzeIrLimits`/`validatePasteLimits`（50,000 节点、64 层、展开叶子 1,000,000、估算体积 16 MiB 预检；剪切粘贴后清空剪贴板的一次性语义），`tests/utils.test.mjs` 从 24 项增至 **37 项（净增 13 项**：块操作/深拷贝/限额/一次性剪切 12 项 + `launch_app` 校验 1 项；原 `createDefaultNode` 测试更新为 17 种类型）；前端 `pnpm test:ui` 由基线 92 项增至 **109 项全部通过** |
| V1.1-4 | 按键录制器（倒计时/F11/F12/组合键/自身窗口过滤）与按住临时层（Fn 层） | 已完成（历史基线） | 提交 `142d0dc`、`319b3cf`；`crates/app-service/src/recorder.rs`、`runtime_manager.rs`、`tests/recorder_tests.rs`、`tests/layer_tests.rs`；前端 `RecorderModal.vue`、`utils/layers.ts`、`tests/recorder.test.mjs`/`layers.test.mjs` |
| 收尾 | 开机自启（HKCU Run 对齐 + 回滚）、性能基准探针、急停异步落盘修复 | 已完成（历史基线） | 提交 `142d0dc`、`3471459`、`b89ed59`、`863b023`；`docs/benchmarks-mvp.md`、`crates/app-service/tests/startup_tests.rs` |

## 2. PRD 22 V1.2 状态

| 编号 | 条目 | 状态 | 对应提交 / ADR / 测试 |
|---|---|---|---|
| V1.2-1 | G HUB Lua 动态脚本运行时（隔离 Lua 5.1 沙箱 / `luaRuntime` 模式，急停与切方案释放） | 已完成（历史基线） | ADR 0009；`crates/ghub-lua-runtime`、`crates/app-service/src/runtime_manager.rs`、`tests/runtime_integration_tests.rs`；前端 `MacroXmbcTab.vue`、`tests/runtime.test.mjs` |
| V1.2-2 | 随提交清理的验收修复（Lua 运行时安全、录制器边界、XMBC/基准口径） | 已完成（历史基线） | 提交 `142d0dc`、`319b3cf`、`3471459`、`863b023` |
| V1.2-3a | XMBC 媒体键 / 音量键 / 浏览器键（14 个官方标签） | **本轮完成** | ADR 0010 §2；`core-types::keys` 新增 14 个规范键（`scan_code=0`、`extended=true`、VK 回退）+ `keys::tests::media_volume_browser_keys_use_vk_fallback_scan_code_zero`；`source-xmbc` 解析/导出白名单与往返（`tag_tests::media_volume_browser_tags_map_to_canonical_named_keys`、`roundtrip_media_volume_browser_tags_root_identical` 等）；fixture `xmbc-media-volume-browser-tags-supported`、`xmbc-media-browser-tags-export-roundtrip`、`xmbc-vol-plus-now-supported`、`xmbc-brightness-lock-switch-still-unsupported` |
| V1.2-3b | 可选、权限门控的外部程序启动（`{RUN:...}`/`{RUNHID:...}`/`{RUNMAX:...}`/`{RUNMIN:...}`/`{RUNINA:...}`） | **本轮完成** | ADR 0010 §3–§5；IR `launch_app` + `LaunchStyle`、`ProgramValidator` 路径规则、`AppSettings.externalLaunchEnabled`（默认 false）/`externalLaunchAllowedPaths`（≤32）、配置包剥离/强制重置、保存/编辑/重编译防护、引擎仅发通知不阻塞、app-service 后台线程 fail-closed 复核 + 同路径 6 次/60 秒限流 + `CreateProcessW` 平台封装、4 个显式 IPC 命令与前端两步确认弹窗；测试见 `app-service/tests/external_launch_tests.rs`（7 项）、`app-service/src/external_launch.rs` 单测（7 项）、`engine/tests/engine_core_tests.rs::launch_app_emits_notification_without_input_or_blocking_and_continues`、`source-xmbc` RUN 用例与 fixture |
| V1.2-3c | `{RUNADM:...}` 管理员启动 | **永远拒绝（设计边界）** | 错误码 `XMBC_RUNADM_UNSUPPORTED`；`param_tests::runadm_is_always_rejected_with_dedicated_code`、fixture `xmbc-runadm-always-rejected` |
| V1.2-3d | 罗技非 Lua 普通宏 / G HUB 配置导出、雷蛇 Synapse 宏文件解析 | **阻塞：缺少经核验的真实导出样本** | 见第 4 节；本轮明确不伪造解析器、不将 G HUB 内部 SQLite 缓存当正式格式 |

## 3. PRD 22 V2 远期项（本轮不做）

| 编号 | 条目 | 决策与原因 |
|---|---|---|
| V2-1 | 血手幽灵（A4Tech）调研与支持 | 远期项：需真实设备与官方配置格式样本，当前无经核验资料，不承诺 |
| V2-2 | WASM 第三方适配器扩展机制 | 远期项：涉及插件沙箱/ABI 稳定性与信任模型，超出 MVP/V1.x 范围，本轮不做 |
| V2-3 | 板载宏写入（罗技/雷蛇硬件板载内存） | 远期项：需设备特定协议与逆向验证，且存在变砖/保修风险，不承诺 |
| V2-4 | 商业代码签名、自动更新、许可与审计 | 远期项：需商业证书、更新服务器与合规流程，当前仅提供本机自签名开发证书与手工发布脚本 |

## 4. 阻塞项与解除条件（样本依赖）

### 4.1 罗技非 Lua 普通宏 / G HUB 配置导出解析（阻塞）

- **阻塞原因**：PRD 22 要求「拿到真实导出文件样本后建立 Fixture 再实现；加密/打包格式先做可行性评估，
  不承诺」。本机没有经核验的公开导出样本；G HUB 的 `%LOCALAPPDATA%\LGHUB\settings.db` 是内部 SQLite
  JSON 缓存，非公开稳定的导出格式，**不得**当正式格式写解析器或复制进仓库 `fixtures/`。
- **所需样本**：
  1. 罗技 G HUB 官方版本号 + 导出/备份路径截图或说明（若官方无导出功能需明确记录该事实）；
  2. 通过 G HUB 界面创建的 2–3 个最小宏（单击键、按住循环、含延迟）对应的原始配置文件（脱敏即可），
     并记录生成步骤与 G HUB 版本；
  3. 若为加密/二进制打包格式，需官方文档或可复现的格式说明（不得用逆向破解手段）。
- **拿到样本后的验收路径**：
  1. 将样本（或其脱敏导出）放入 `fixtures/ghub-config/` 并记录 SHA-256、G HUB 版本、生成步骤；
  2. 先做格式可行性评估（明文 JSON / 加密容器 / SQLite 内部缓存分别定级），在 ADR 中记录结论；
  3. 新建独立适配器（即使只支持已核验子集也要 fail-closed：未知字段/加密格式明确报错，不静默忽略）；
  4. 补解析/导出往返单测、真实样本 Fixture 测试、前端适配器选择与诊断展示，并更新 `docs/api-contract.md` 与本表。

### 4.2 雷蛇 Synapse 宏文件解析（阻塞）

- **阻塞原因**：同上，需真实导出样本建立 Fixture；无样本时不实现推测性解析器。
- **所需样本**：
  1. Razer Synapse 版本号与导出的宏文件（`.xml` / `.synapse` / 云端导出等实际格式）、生成步骤；
  2. 至少 2 个最小宏样本（键盘按键宏、鼠标点击/延迟宏），说明是否含加密/账号绑定/二进制打包；
  3. 若格式加密或依赖云端，请提供官方文档或明确不可行结论。
- **拿到样本后的验收路径**：与 4.1 相同（固化 fixture + 可行性评估 + 独立适配器 fail-closed + 单测/往返/Fixture + 文档同步）。

## 5. PRD 18.1 性能指标与测量口径

- `docs/benchmarks-mvp.md` 已给出可自动测量的引擎/解析/存储微基准与探针数据。
- PRD 18.1 仍有 **3 项 GUI 级指标依赖真实安装环境**，当前报告如实标注为**未自动测量**（不伪造数值）：
  1. 空闲 CPU 占用；
  2. 整套进程内存（主进程 + WebView2 子进程合计）；
  3. 冷启动时间。
- 这三项需在真实安装后的 Release 构建上用任务管理器/性能计数器或外部探针手工采集，列入
  `docs/test-plans/uat-v1.2.md` 的手工测量建议项。

## 6. 真机手工验收

完整勾选清单见 `docs/test-plans/uat-v1.2.md`；自动化测试与真实 OS 行为（真实键鼠注入、媒体键、
真实启动外部程序、UIAccess 徽章、安装器）之间的边界在该文档逐项标明。
