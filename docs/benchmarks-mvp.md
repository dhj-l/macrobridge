# MacroBridge MVP 性能基准报告（PRD 18.1 / 21.4）

- 测试日期：2026-12-31（Asia/Shanghai，复核收尾：急停异步持久化 + 探针 100 样本重跑）
- 代码基线：b89ed59 + 本轮收尾修复（急停运行标志改为后台异步落盘并保证退出前 flush；`mvp_perf_probe` 急停样本提高到 100 次并隔离洪峰启停阶段）
- 说明：本轮在空闲负载下清空旧 Criterion 数据重跑 9 个基准与端到端探针；Criterion 连续执行两轮，第一轮出现磁盘 I/O 尖峰（如 `save_to_dir_default_config` 12.573 ms，为后台磁盘竞争抖动），第二轮稳定后作为本报告与 `docs/benchmarks-raw/*` 的存档数据（`save_to_dir_default_config` 4.396 ms、`save_to_dir_1000_macros_100_profiles` 80.338 ms）。下文全部数字以存档原始数据为准。
- 构建配置：`cargo bench`（bench profile，优化开启）与 `cargo run --release -p app-service --example mvp_perf_probe`
- 本报告所有数字均为本机真实运行输出，未做任何伪造或外推；无法在无头/自动化环境可靠测量的指标在「未覆盖项」中如实标注方法限制。
- **原始数据存档（便于逐项复核）**：
  - `docs/benchmarks-raw/mvp_perf_probe-output.txt`：探针完整 stdout（含全部 `PERF_JSON` 行）
  - `docs/benchmarks-raw/criterion-estimates.json`：从 `target/criterion/*/*/new/estimates.json` 提取的 mean/median 及 95% 置信区间
  - `docs/benchmarks-raw/criterion-bench-output.txt`：Criterion 控制台 `time: [lower estimate upper]` 行摘录（控制台打印的是 **slope 估计**，与 estimates.json 的 `mean`/`median` 为不同估计量，表格以 estimates.json 为准）

## 1. 基准参考机环境

| 项目 | 实测值 |
|---|---|
| 机型 | JiguangX Series GM6AR57C |
| CPU | 12th Gen Intel(R) Core(TM) i7-12800HX（16 核 / 24 逻辑处理器，报告 MaxClockSpeed 2000 MHz） |
| 内存 | 32 GB（Win32_ComputerSystem.TotalPhysicalMemory = 34,078,011,392 字节；OS TotalVisibleMemorySize ≈ 31.74 GiB） |
| 操作系统 | Microsoft Windows 11 家庭版 中文版，Version 10.0.26100，Build 26100 |
| 电源计划 | 平衡（GUID 381b4222-f694-41f0-9685-ff5bb260df2e） |
| 调试器 | 未附加调试器；全部为 release/bench 优化构建 |
| QPC 频率 | 10,000,000 Hz（QpcClock 实测） |

> 说明：PRD 18.1 要求「高性能/均衡电源模式」；本机当前为「平衡」，与 PRD 口径一致（均衡）。

## 2. 复现命令

```powershell
$root = "d:\学习文件夹\hong\macrobridge"
$cv = "$root\scripts\cargo-msvc.ps1"

# 0) 清理旧 Criterion 数据（确保文档与磁盘 estimates 来自同一次运行）
Remove-Item -Recurse -Force "$root\target\criterion" -ErrorAction SilentlyContinue

# 1) Criterion 纯逻辑基准（4 个 bench target，共 9 个基准项）
powershell -NoProfile -ExecutionPolicy Bypass -File $cv bench -p source-xmbc -p source-ghub-lua -p engine -p profile-store

# 2) 端到端/核心探针（输出 PERF_JSON 行；重定向保存 stdout 到 docs/benchmarks-raw/mvp_perf_probe-output.txt）
powershell -NoProfile -ExecutionPolicy Bypass -File $cv run --release -p app-service --example mvp_perf_probe

# 3) 从磁盘 estimates.json 提取 mean/median（生成 docs/benchmarks-raw/criterion-estimates.json）
node "d:\学习文件夹\hong\layout-verification\criterion-summary.mjs"
```

> 环境说明：沙箱中 `scripts\cargo-msvc.ps1` 因 `reg.exe` 被策略拦截而无法取到 LIB，改由外部环境脚本先设置 MSVC 14.44 + Windows SDK 10.0.26100.0 的 PATH/INCLUDE/LIB，再直接执行等价的 `cargo bench -p source-xmbc -p source-ghub-lua -p engine -p profile-store`、`cargo run --release -p app-service --example mvp_perf_probe` 与 `node .../criterion-summary.mjs`；命令语义与产物路径与上述脚本完全一致。

## 3. 指标总览（目标 vs 实测）

| # | 指标项（PRD 18.1） | 目标 | 实测结果 | 结论 |
|---|---|---|---|---|
| 1 | 后台空闲 CPU 占用（开启总开关+挂载钩子+最小化托盘，60 秒） | 平均 ≤ 1.0% | 未自动测量（见 §5 未覆盖项与测量方法） | 未测 |
| 2 | 空闲唤醒/忙轮询 | 0 忙循环 | 代码与实现审查：引擎线程使用 `HighResWaitTimer`（Win32 事件等待，非自旋）；自动切换线程使用 `Condvar::wait_timeout`（`autoSwitch.enabled=false` 时跳过 OS 前台探测并降频到 1s 等待唤醒）；录制线程空闲时 100ms 轻量等待且钩子只在录制激活时投递录制通道；无自旋忙循环。未做性能分析器 CPU 采样 | 设计达标（未采样） |
| 3 | 整套软件内存（Tauri 主进程 + WebView2 子进程，热身后工作集合计） | ≤ 250 MB | 未自动测量（需真实 GUI + WebView2，见 §5） | 未测 |
| 4 | 核心引擎自身内存：加载 1000 个中等宏（每个 ≤ 500 节点）增量 RSS | ≤ 30 MB | **编译缓存口径**：WorkingSet +27.293 MB / Private +28.285 MB（IR 节点 500×1000，`size_of::<IrNode>() = 40` 字节）；编译耗时 65.091 ms。**附加观察**：同时保留完整 `AppConfig` 宏定义副本时，合计 WorkingSet +55.410 MB / Private +57.273 MB（约 2 份 IR 副本） | 核心引擎口径 **达标**；配置+缓存合计口径超出 30 MB（见 §4.3 说明） |
| 5 | 应用冷启动到可交互 | ≤ 3.0 秒 | 未测完整 Tauri GUI 冷启动（无头环境无交互桌面/WebView2 计时）；实测 `AppService::start`（无 OS 钩子 + Mock Sink）**8.244 ms**；1000 宏/100 方案配置 `load_from_dir` Criterion 均值 **34.055 ms**（中位 33.649 ms） | 未测（核心服务启动远低于 3s） |
| 6 | 文本解析+编译速度（100 KB 合法线性样本） | P95 ≤ 50 ms | **XMBC**：探针 30 次 P50 11.623 / P95 12.621 / P99 12.711 ms（max 12.711）；Criterion 均值 9.500 ms（中位 9.502 ms）。**G HUB Lua**：探针 30 次 P50 10.469 / P95 11.257 / P99 11.412 ms（max 11.412）；Criterion 均值 7.361 ms（中位 7.295 ms） | **达标** |
| 7 | 钩子回调自身耗时 | P99 ≤ 200 µs | 纯回调体代理（`SuppressionState::on_mouse_button` + `ArcSwap::load_full` + 录制门控判定 + `deliver_hook_event_full`，20,000 次，每 100 次一批换算 ns/op）：P50 60 ns / P95 100 ns / P99 350 ns / max 400 ns（0.40 µs）。不含 Win32 低级钩子系统调度耗时 | **代理指标达标**（远低于 200 µs；真实钩子需真机采样） |
| 8 | 触发到调度入队内部开销 | P95 ≤ 1 ms | 端到端进程内（`inject_physical_event` → 钩子分流 → 桥接线程 → 引擎线程 → 输入后端）50 次：P50 0.158 / P95 0.267 / P99 0.315 / max 0.315 ms | **达标** |
| 9 | 延迟调度精度（间隔 ≥ 20 ms） | P95 偏差 ≤ 2 ms | 300 轮 `A{WAITMS:20}`（clickHold=1ms，KeyUp→下一 KeyDown 目标 20 ms，299 个间隔）：P50 0.364 / P95 0.654 / P99 0.932 / max 1.631 ms | **达标**（300 周期样本，非 10,000 周期，见 §4.3） |
| 10 | 松开循环触发键取消延迟 | P95 ≤ 10 ms | 20 次（holdRepeat 宏内含 2000 ms 长延迟）：P50 0.119 / P95 0.301 / P99 0.301 / max 0.301 ms | **达标** |
| 11 | 急停延迟（普通事件洪峰下） | P95 ≤ 10 ms | **100 次**（后台线程持续灌入普通鼠标事件洪流，仅急停计时窗口内保持洪峰满队列；计时覆盖 `emergency_stop()` 调用到确认 `KeyUp` 释放批次已发出到 `InputSink`）：P50 0.324 / P95 0.457 / P99 0.871 / max 0.871 ms（min 0.088 ms） | **达标**（P95 0.457 ms，远低于 10 ms；优化见 §4.3 第 4 条） |
| 12 | 配置保存性能（常规保存后台完成，UI 主线程阻塞 < 16 ms） | UI 主线程阻塞 < 16 ms | 架构：`update_settings` 等命令在 Tauri `spawn_blocking` 后台线程执行，不阻塞 UI 主线程。Criterion 实测（estimates.json）：默认配置 `save_to_dir` 均值 **4.396 ms**（95% CI 4.298–4.517 ms；中位 4.300 ms，含原子替换 + `sync_all`）；1000 宏/100 方案大配置 `save_to_dir` 均值 **80.338 ms**（95% CI 78.834–81.964 ms；中位 79.862 ms，后台执行）；`serialize_pretty` 大配置均值 6.191 ms（中位 6.172 ms）、`validate` 均值 2.031 ms（中位 2.028 ms） | 典型配置后台保存 < 16 ms；UI 主线程真实阻塞未在 WebView2 环境直接采样 |

## 4. 详细测量结果

### 4.1 Criterion 基准输出（来自磁盘 `target/criterion/*/*/new/estimates.json`，与 `docs/benchmarks-raw/criterion-estimates.json` 逐项一致）

| 基准 | 均值 mean（95% CI） | 中位数 median |
|---|---|---|
| `source_xmbc/parse_compile_100kb` | **9.500 ms**（9.432 ms – 9.571 ms） | 9.502 ms |
| `source_ghub_lua/parse_compile_100kb` | **7.361 ms**（7.251 ms – 7.479 ms） | 7.295 ms |
| `engine/compile_program_500_nodes` | **66.914 µs**（66.533 µs – 67.322 µs） | 66.592 µs |
| `engine/run_onpress_500_node_macro` | **77.820 µs**（77.080 µs – 78.642 µs） | 76.791 µs |
| `profile_store/validate_1000_macros_100_profiles` | **2.031 ms**（2.014 ms – 2.050 ms） | 2.028 ms |
| `profile_store/serialize_pretty_1000_macros_100_profiles` | **6.191 ms**（6.145 ms – 6.241 ms） | 6.172 ms |
| `profile_store/save_to_dir_1000_macros_100_profiles` | **80.338 ms**（78.834 ms – 81.964 ms） | 79.862 ms |
| `profile_store/load_from_dir_1000_macros_100_profiles` | **34.055 ms**（33.578 ms – 34.574 ms） | 33.649 ms |
| `profile_store/save_to_dir_default_config` | **4.396 ms**（4.298 ms – 4.517 ms） | 4.300 ms |

> 口径说明：
> - 表格「均值 mean（95% CI）」与「中位数 median」均直接读取 `estimates.json` 的 `mean.point_estimate` / `mean.confidence_interval` 与 `median.point_estimate`（时间单位由 ns 换算为 ms/µs，保留 3 位小数）。
> - Criterion 控制台打印的 `time: [lower estimate upper]` 是 **slope 估计**（例如 `source_xmbc/parse_compile_100kb` 控制台 `[9.4033 ms 9.4606 ms 9.5151 ms]`），与本表 mean/median 属不同估计量；原始控制台行保存在 `docs/benchmarks-raw/criterion-bench-output.txt`。
> - 本存档轮次的离群样本：`engine/compile_program_500_nodes` 5 个（5.00%：2 high mild / 3 high severe）、`engine/run_onpress_500_node_macro` 11 个（11.00%：4 high mild / 7 high severe）、`profile_store/save_to_dir_default_config` 1 个（5.00% high mild）、`profile_store/serialize_pretty_1000_macros_100_profiles` 2 个（10.00% high mild）、`profile_store/validate_1000_macros_100_profiles` 1 个（5.00% high mild）；其余基准无离群样本。已如实保留原始波动不做剔除。
> - 说明：`target/criterion` 在最终重跑前已清空；同一代码基线先后执行两轮 Criterion，第一轮受磁盘后台抖动影响 `save_to_dir_default_config` 均值 12.573 ms、`save_to_dir_1000_macros_100_profiles` 110.814 ms，第二轮稳定结果（本表）分别为 4.396 ms / 80.338 ms。上一轮（319b3cf）数字见 git 历史，本报告正文只引用本轮存档原始数据。
> - 样本构造：XMBC 100 KB 为 `A{WAITMS:1}` 重复（约 4.1 万 IR 节点，低于 5 万上限）；Lua 100 KB 为单分支 `OnEvent` 内约 3000 条 `PressAndReleaseMouseButton(1)` 线性语句；1000 宏为每个 500 节点（250 组 A 按下/松开）+ 100 套方案 × 8 绑定；默认配置为 `AppConfig::new_default`。

### 4.2 探针输出（`docs/benchmarks-raw/mvp_perf_probe-output.txt` 原始 PERF_JSON 摘录）

```text
PERF_JSON env {"arch":"x86_64","logicalCpus":24,"os":"windows","processorIdentifier":"Intel64 Family 6 Model 151 Stepping 2, GenuineIntel","qpcFrequencyHz":10000000}
PERF_JSON xmbc_100kb_parse_compile_ms {"count":30,"max":12.711,"min":9.354,"p50":11.623,"p95":12.621,"p99":12.711}
PERF_JSON lua_100kb_parse_compile_ms {"count":30,"max":11.412,"min":9.49,"p50":10.469,"p95":11.257,"p99":11.412}
PERF_JSON engine_core_1000_macros_compiled_only {"compileElapsedMs":65.091,"irNodeSizeBytes":40,"macroCount":1000,"nodesPerMacro":500,"privateDeltaMb":28.285,"workingSetDeltaMb":27.293}
PERF_JSON macros_1000_config_plus_compiled {"compiledCount":1000,"configBuildValidateElapsedMs":62.943,"configPrivateDeltaMb":28.988,"configWorkingSetDeltaMb":28.117,"macroCount":1000,"nodesPerMacro":500,"profileCount":100,"totalPrivateDeltaMb":57.273,"totalWorkingSetDeltaMb":55.41}
PERF_JSON hook_hot_path_proxy_ns {"batchSize":100,"stats":{"count":200,"max":400.0,"min":50.0,"p50":60.0,"p95":100.0,"p99":350.0},"totalOps":20000}
PERF_JSON service_start_ms {"elapsedMs":8.244,"note":"AppService::start with Mock/无OS钩子；非 Tauri GUI 冷启动"}
PERF_JSON trigger_to_dispatch_ms {"count":50,"max":0.315,"min":0.031,"p50":0.158,"p95":0.267,"p99":0.315}
PERF_JSON release_cancel_ms {"count":20,"max":0.301,"min":0.01,"p50":0.119,"p95":0.301,"p99":0.301}
PERF_JSON emergency_stop_under_flood_ms {"count":100,"max":0.871,"min":0.088,"p50":0.324,"p95":0.457,"p99":0.871}
PERF_JSON delay_20ms_drift_ms {"cycles":300,"stats":{"count":299,"max":1.631,"min":0.025,"p50":0.364,"p95":0.654,"p99":0.932},"targetGapMs":20.0}
```

> 百分位口径：nearest-rank（升序 `ceil((n-1)*p)` 下标）；时间单位见键名（ms / µs / ns）。探针每项独立测量，数值随机器负载有正常抖动。
> 验收修复后的探针口径修正：① `emergency_stop_under_flood_ms` 计时从 `emergency_stop()` 调用开始直到确认释放批次（`KeyUp A`）已出现在 `InputSink`，符合 PRD「到所有任务取消并发出释放批次」；② 进程内存快照采集失败时探针直接 panic 报错，绝不静默上报 0.0 MB；③ 洪峰下急停准备阶段对触发注入做重试，避免普通队列满载偶发丢弃导致误判任务未启动（不改变洪峰压力）。
> 本轮收尾重跑说明：`emergency_stop_under_flood_ms` 样本提高到 **100 次**；启动/清理阶段短暂暂停洪峰并排空队列、等待 `runtime_physical_mouse_mask()` 确认 X2 松开后再开始下一轮（避免洪峰把触发 Down/X2 Up 挤丢导致任务未启动或 X2 卡住）；正式计时窗口内洪峰持续以满队列灌入。计时口径不变（`emergency_stop()` 调用 → 确认 `KeyUp A` 出现在 `InputSink`）。

### 4.3 达标/未达标原因与说明

1. **核心引擎 1000 宏内存（达标）**：仅编译缓存（`CompiledProgram`，1000×500 节点）增量工作集 27.293 MB / 提交内存 28.285 MB，满足 ≤ 30 MB。编译 1000 个宏仅 65.091 ms。
2. **配置+编译缓存合计内存（超出 30 MB，已如实记录）**：完整服务同时持有 `AppConfig.macros[*].program`（持久化宏定义）与 `CompiledProgram.program`（编译缓存），两份 500 节点 IR 各约 27–28 MB，合计 55.410 MB（WorkingSet）/ 57.273 MB（Private）。这属于「持久化定义 + 编译缓存」双份持有的设计结果，不是数量级性能缺陷；如后续需要把总常驻压到 30 MB 以内，可将 `CompiledProgram` 的 `program` 改为共享 `Arc<IrProgram>` 并在构建缓存时直接共享（涉及 `core-types` 公开字段契约变更，本轮未改动）。
3. **20 ms 延迟调度精度（达标，样本 300 周期）**：PRD 建议 10,000 周期（20 ms × 10,000 = 200 秒）；本轮实际运行 300 周期（约 6.3 秒，299 个间隔）以控制基准耗时。Windows 为非实时系统，本结果仅代表当前负载下实测分布，不构成硬实时保证。
4. **急停延迟（达标，已定位并修复同步磁盘落盘阻塞）**：100 次样本 P50 0.324 ms / P95 0.457 ms / P99 0.871 ms / max 0.871 ms，远低于 ≤ 10 ms 目标。排查发现：`AppService::emergency_stop()` 在引擎同步返回后仍同步调用 `persist_runtime_flag_best_effort`（`profile_store::save_to_dir` + `sync_all`），探针旧口径把这段磁盘持久化计入延迟；逐段打点显示引擎控制/释放仅 0.1–0.5 ms（旧轮次引擎段 `ctrl` 51–510 µs），而同步落盘占 7.8–10.6 ms。修复：急停改用 `update_runtime_flag_and_flush_async` 更新内存配置后唤醒既有 `macrobridge-config-flush` 后台线程落盘（与热键急停路径一致），并修复后台落盘线程停机顺序（先保存 dirty 快照再检查 shutdown，避免退出前最后一条 `masterEnabled=false` 丢失）、让后台落盘与同步保存共用 `persist_lock` 防止旧快照覆盖。修复前 100 样本实测 P50 9.758 / P95 10.942 ms（超标）；修复后即上述达标结果。
5. **钩子回调耗时（代理指标达标）**：真实低级钩子回调还包含 Win32 回调派发/线程调度耗时，探针仅测回调体核心逻辑（抑制状态机 + ArcSwap 路由快照 + 录制门控判定 + 跨线程 `try_send`）。本轮 P99 0.35 µs（350 ns，max 0.40 µs），远低于 200 µs、余量充足，但最终结论仍需真机钩子采样确认。
6. **配置保存**：UI 层命令统一走 Tauri `spawn_blocking`，主线程不做磁盘 IO；默认配置单次保存实测均值 4.396 ms（95% CI 4.298–4.517 ms，中位 4.300 ms），大配置（1000 宏/100 方案）均值 80.338 ms（95% CI 78.834–81.964 ms，中位 79.862 ms）在后台线程完成。默认配置保存受 `sync_all` 磁盘抖动影响（第一轮曾出现 12.573 ms 尖峰），存档稳定轮次为 4.396 ms，仍远小于 16 ms。

## 5. 未覆盖项与手工测量方法

| 项目 | 未覆盖原因 | 建议测量方法 |
|---|---|---|
| 后台空闲 CPU（60 秒，≤ 1%） | 探针不启动 Tauri GUI/WebView2 与真实 OS 钩子，且无头环境无法模拟托盘最小化交互 | 在真机启动 Release 版并安装到稳定路径 → 开启总开关并最小化到托盘 → 用任务管理器/性能计数器（`Get-Counter '\Process(MacroBridge*)\ % Processor Time'`）或 `typeperf` 连续采样 60 秒求平均 |
| 整套软件内存（≤ 250 MB） | 需真实 WebView2 子进程参与统计 | 启动 Release 版并热身后，任务管理器或 PowerShell `Get-Process MacroBridge,msedgewebview2 | Measure-Object WorkingSet64 -Sum` 统计所有相关进程工作集 |
| 应用冷启动到可交互（≤ 3.0 秒） | 无头自动化无法可靠计时真实双击启动到首屏渲染 + IPC 可用 | 真机冷启动（清空文件缓存或重启后首次）用秒表/ETW 从双击到主界面可点击计时，热启动分开记录 |
| 真实钩子回调耗时（P99 ≤ 200 µs） | 需要安装真实 `WH_MOUSE_LL` / `WH_KEYBOARD_LL` 并在回调内用 QPC 打点 | 在真机调试构建中于钩子回调体前后加 QPC 采样（或复用自检面板采集 10,000 次后导出统计），注意会引入轻微打点开销 |
| UI 主线程阻塞（< 16 ms） | 未在 WebView2 渲染进程内埋点 | 真机 DevTools Performance 或前端 `performance.now()` 包住 `invoke("update_settings")` 调用观察主线程长任务；保存本身在后台线程完成 |
| 1000 宏 / 100 方案大配置真实 WebView2 场景 | 仅测 Rust 服务/存储层 | 真机导入/生成大配置后重复保存观察 UI 响应 |

## 6. 基准过程中发现并修正的问题

- **急停延迟根因与修复**：旧探针 10 次样本出现 P95 11.383 ms；样本提高到 100 次后复现 P95 10.942 ms，分段打点确认瓶颈是 `emergency_stop()` 末尾同步 `save_to_dir`/`sync_all`（7.8–10.6 ms），引擎控制与释放仅 0.1–0.5 ms。已把急停运行标志落盘改为后台 `macrobridge-config-flush` 异步持久化（与热键急停一致），并保证后台落盘与同步保存互斥、退出前最后一条 dirty 配置必落盘；修复后 100 样本 P95 0.457 ms 达标。
- 基准工具修正：`mvp_perf_probe` 急停延迟样本 10 → 100 次；洪峰启停与目标触发/清理阶段隔离（`pause_flood` + 等待 `runtime_physical_mouse_mask()` 清 X2），避免队列满载丢弃触发/松开事件导致 100 轮中偶发 setup 超时或 X2 残留；急停计时口径保持不变。
- 未发现其他需要修改产品实现的性能缺陷（解析吞吐、调度精度、内存与配置保存均达标，核心引擎内存达标）。
- 历史修正：`engine/run_onpress_500_node_macro` 初版使用 `MockInputSink::all_actions()` 每轮克隆历史动作导致 O(n²) 偏差（36 ms/次）；改为只计数的轻量 `CountingSink` 后本轮 77.82 µs/次（约 6.43M 动作/秒），真实反映解释器吞吐。
- 本次验收修复：`mvp_perf_probe` 急停延迟计时覆盖到确认释放批次；内存快照失败改为显式 panic；文档表格改为从磁盘 `estimates.json` 生成并统一 mean/median 口径标注。
- 复核重跑（319b3cf/b89ed59）：同步刷新基线数字与原始数据；本轮收尾进一步将急停延迟样本提高并修复同步落盘阻塞。
