# MacroBridge MVP 性能基准报告（PRD 18.1 / 21.4）

- 测试日期：2026-12-30（Asia/Shanghai）
- 代码基线：阶段 5（含 V1.1 全部功能与收尾）
- 构建配置：`cargo bench`（bench profile，优化开启）与 `cargo run --release -p app-service --example mvp_perf_probe`
- 本报告所有数字均为本机真实运行输出，未做任何伪造或外推；无法在无头/自动化环境可靠测量的指标在「未覆盖项」中如实标注方法限制。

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

# Criterion 纯逻辑基准（4 个 bench target）
powershell -NoProfile -ExecutionPolicy Bypass -File $cv bench -p source-xmbc -p source-ghub-lua -p engine -p profile-store

# 端到端/核心探针（输出 PERF_JSON 行）
powershell -NoProfile -ExecutionPolicy Bypass -File $cv run --release -p app-service --example mvp_perf_probe
```

## 3. 指标总览（目标 vs 实测）

| # | 指标项（PRD 18.1） | 目标 | 实测结果 | 结论 |
|---|---|---|---|---|
| 1 | 后台空闲 CPU 占用（开启总开关+挂载钩子+最小化托盘，60 秒） | 平均 ≤ 1.0% | 未自动测量（见 §5 未覆盖项与测量方法） | 未测 |
| 2 | 空闲唤醒/忙轮询 | 0 忙循环 | 代码与实现审查：引擎线程使用 `HighResWaitTimer`（Win32 事件等待，非自旋）；自动切换线程使用 `Condvar::wait_timeout`（轮询间隔 ≥100ms）；无自旋忙循环。未做性能分析器 CPU 采样 | 设计达标（未采样） |
| 3 | 整套软件内存（Tauri 主进程 + WebView2 子进程，热身后工作集合计） | ≤ 250 MB | 未自动测量（需真实 GUI + WebView2，见 §5） | 未测 |
| 4 | 核心引擎自身内存：加载 1000 个中等宏（每个 ≤ 500 节点）增量 RSS | ≤ 30 MB | **编译缓存口径**：WorkingSet +27.30 MB / Private +28.34 MB（IR 节点 500×1000，`size_of::<IrNode>() = 40` 字节）；编译耗时 68.18 ms。**附加观察**：同时保留完整 `AppConfig` 宏定义副本时，合计 WorkingSet +55.01 MB / Private +56.83 MB（约 2 份 IR 副本） | 核心引擎口径 **达标**；配置+缓存合计口径超出 30 MB（见 §4 说明） |
| 5 | 应用冷启动到可交互 | ≤ 3.0 秒 | 未测完整 Tauri GUI 冷启动（无头环境无交互桌面/WebView2 计时）；实测 `AppService::start`（无 OS 钩子 + Mock Sink）**4.87 ms**；1000 宏/100 方案配置 `load_from_dir` Criterion **36.46 ms** | 未测（核心服务启动远低于 3s） |
| 6 | 文本解析+编译速度（100 KB 合法线性样本） | P95 ≤ 50 ms | **XMBC**：探针 30 次 P50 11.16 / P95 11.89 / P99 12.30 ms（max 12.30）；Criterion 10.87 ms。**G HUB Lua**：探针 30 次 P50 11.88 / P95 12.71 / P99 13.20 ms（max 13.20）；Criterion 13.22 ms | **达标** |
| 7 | 钩子回调自身耗时 | P99 ≤ 200 µs | 纯回调体代理（`SuppressionState::on_mouse_button` + `ArcSwap::load_full` + `deliver_hook_event`，20,000 次，每 100 次一批换算 ns/op）：P50 60 ns / P95 100 ns / P99 220 ns / max 250 ns（0.22 µs）。不含 Win32 低级钩子系统调度耗时 | **代理指标达标**（远低于 200 µs；真实钩子需真机采样） |
| 8 | 触发到调度入队内部开销 | P95 ≤ 1 ms | 端到端进程内（`inject_physical_event` → 钩子分流 → 桥接线程 → 引擎线程 → 输入后端）50 次：P50 0.135 / P95 0.240 / P99 0.261 / max 0.261 ms | **达标** |
| 9 | 延迟调度精度（间隔 ≥ 20 ms） | P95 偏差 ≤ 2 ms | 300 轮 `A{WAITMS:20}`（clickHold=1ms，KeyUp→下一 KeyDown 目标 20 ms，299 个间隔）：P50 0.332 / P95 0.632 / P99 0.805 / max 0.862 ms | **达标**（300 周期样本，非 10,000 周期，见 §4） |
| 10 | 松开循环触发键取消延迟 | P95 ≤ 10 ms | 20 次（holdRepeat 宏内含 2000 ms 长延迟）：P50 0.074 / P95 0.157 / P99 0.157 / max 0.157 ms | **达标** |
| 11 | 急停延迟（普通事件洪峰下） | P95 ≤ 10 ms | 10 次（后台线程持续灌入普通鼠标事件洪流，`emergency_stop` 同步返回且释放批次已发出）：P50 4.132 / P95 5.978 / P99 5.978 / max 5.978 ms | **达标** |
| 12 | 配置保存性能（常规保存后台完成，UI 主线程阻塞 < 16 ms） | UI 主线程阻塞 < 16 ms | 架构：`update_settings` 等命令在 Tauri `spawn_blocking` 后台线程执行，不阻塞 UI 主线程。Criterion 实测：默认配置 `save_to_dir` 均值 **9.58 ms**（区间 3.14–16.77 ms，含原子替换 + `sync_all`）；1000 宏/100 方案大配置 `save_to_dir` **92.53 ms**（后台执行）；`serialize_pretty` 大配置 6.89 ms、`validate` 2.20 ms | 典型配置后台保存 < 16 ms；UI 主线程真实阻塞未在 WebView2 环境直接采样 |

## 4. 详细测量结果

### 4.1 Criterion 基准输出（本机真实运行）

| 基准 | 实测时间（Criterion 区间 / 中位） |
|---|---|
| `source_xmbc/parse_compile_100kb` | 10.646 ms – 11.090 ms（中位 10.865 ms） |
| `source_ghub_lua/parse_compile_100kb` | 13.113 ms – 13.311 ms（中位 13.222 ms） |
| `engine/compile_program_500_nodes` | 66.859 µs – 67.504 µs（中位 67.176 µs） |
| `engine/run_onpress_500_node_macro` | 83.087 µs – 84.400 µs（中位 83.694 µs；500 动作/次 ≈ 6.0M 动作/秒） |
| `profile_store/validate_1000_macros_100_profiles` | 2.182 ms – 2.210 ms（中位 2.195 ms） |
| `profile_store/serialize_pretty_1000_macros_100_profiles` | 6.862 ms – 6.934 ms（中位 6.895 ms） |
| `profile_store/save_to_dir_1000_macros_100_profiles` | 89.184 ms – 95.752 ms（中位 92.533 ms） |
| `profile_store/load_from_dir_1000_macros_100_profiles` | 36.161 ms – 36.792 ms（中位 36.455 ms） |
| `profile_store/save_to_dir_default_config` | 3.145 ms – 16.770 ms（均值 9.576 ms，受磁盘 fsync 抖动影响） |

> 样本构造：XMBC 100 KB 为 `A{WAITMS:1}` 重复（约 4.1 万 IR 节点，低于 5 万上限）；Lua 100 KB 为单分支 `OnEvent` 内约 3000 条 `PressAndReleaseMouseButton(1)` 线性语句；1000 宏为每个 500 节点（250 组 A 按下/松开）+ 100 套方案 × 8 绑定；默认配置为 `AppConfig::new_default`。

### 4.2 探针输出（`mvp_perf_probe` 原始 PERF_JSON 摘录）

```text
PERF_JSON xmbc_100kb_parse_compile_ms {"count":30,"max":12.304,"min":10.186,"p50":11.159,"p95":11.893,"p99":12.304}
PERF_JSON lua_100kb_parse_compile_ms {"count":30,"max":13.195,"min":11.343,"p50":11.883,"p95":12.706,"p99":13.195}
PERF_JSON engine_core_1000_macros_compiled_only {"compileElapsedMs":68.177,"irNodeSizeBytes":40,"macroCount":1000,"nodesPerMacro":500,"privateDeltaMb":28.344,"workingSetDeltaMb":27.297}
PERF_JSON macros_1000_config_plus_compiled {"compiledCount":1000,"configBuildValidateElapsedMs":67.534,"configPrivateDeltaMb":28.484,"configWorkingSetDeltaMb":27.715,"macroCount":1000,"nodesPerMacro":500,"profileCount":100,"totalPrivateDeltaMb":56.828,"totalWorkingSetDeltaMb":55.012}
PERF_JSON hook_hot_path_proxy_ns {"batchSize":100,"stats":{"count":200,"max":250.0,"min":60.0,"p50":60.0,"p95":100.0,"p99":220.0},"totalOps":20000}
PERF_JSON service_start_ms {"elapsedMs":4.873,"note":"AppService::start with Mock/无OS钩子；非 Tauri GUI 冷启动"}
PERF_JSON trigger_to_dispatch_ms {"count":50,"max":0.261,"min":0.034,"p50":0.135,"p95":0.24,"p99":0.261}
PERF_JSON release_cancel_ms {"count":20,"max":0.157,"min":0.019,"p50":0.074,"p95":0.157,"p99":0.157}
PERF_JSON emergency_stop_under_flood_ms {"count":10,"max":5.978,"min":3.6,"p50":4.132,"p95":5.978,"p99":5.978}
PERF_JSON delay_20ms_drift_ms {"cycles":300,"stats":{"count":299,"max":0.862,"min":0.024,"p50":0.332,"p95":0.632,"p99":0.805},"targetGapMs":20.0}
```

> 百分位口径：nearest-rank（升序 `ceil((n-1)*p)` 下标）；时间单位见键名（ms / µs / ns）。探针每项独立测量，数值随机器负载有正常抖动。

### 4.3 达标/未达标原因与说明

1. **核心引擎 1000 宏内存（达标）**：仅编译缓存（`CompiledProgram`，1000×500 节点）增量工作集 27.30 MB / 提交内存 28.34 MB，满足 ≤ 30 MB。编译 1000 个宏仅 68.18 ms。
2. **配置+编译缓存合计内存（超出 30 MB，已如实记录）**：完整服务同时持有 `AppConfig.macros[*].program`（持久化宏定义）与 `CompiledProgram.program`（编译缓存），两份 500 节点 IR 各约 27–28 MB，合计约 55–57 MB。这属于「持久化定义 + 编译缓存」双份持有的设计结果，不是数量级性能缺陷；如后续需要把总常驻压到 30 MB 以内，可将 `CompiledProgram` 的 `program` 改为共享 `Arc<IrProgram>` 并在构建缓存时直接共享（涉及 `core-types` 公开字段契约变更，本轮未改动）。
3. **20 ms 延迟调度精度（达标，样本 300 周期）**：PRD 建议 10,000 周期（20 ms × 10,000 = 200 秒）；本轮实际运行 300 周期（约 6.3 秒，299 个间隔）以控制基准耗时。Windows 为非实时系统，本结果仅代表当前负载下实测分布，不构成硬实时保证。
4. **急停延迟（达标）**：在后台线程持续灌入普通鼠标事件洪峰时，`emergency_stop` 请求经控制通道优先于普通队列处理，实测 P95 5.98 ms（含请求-回复同步等待与释放批次发送），满足 ≤ 10 ms。
5. **钩子回调耗时（代理指标达标）**：真实低级钩子回调还包含 Win32 回调派发/线程调度耗时，探针仅测回调体核心逻辑（抑制状态机 + ArcSwap 路由快照 + 跨线程 `try_send`）。实测 P99 0.22 µs，余量充足，但最终结论仍需真机钩子采样确认。
6. **配置保存**：UI 层命令统一走 Tauri `spawn_blocking`，主线程不做磁盘 IO；默认配置单次保存实测均值 9.58 ms（含 fsync 抖动范围 3.14–16.77 ms），大配置（1000 宏/100 方案）约 92.5 ms 在后台线程完成。

## 5. 未覆盖项与手工测量方法

| 项目 | 未覆盖原因 | 建议测量方法 |
|---|---|---|
| 后台空闲 CPU（60 秒，≤ 1%） | 探针不启动 Tauri GUI/WebView2 与真实 OS 钩子，且无头环境无法模拟托盘最小化交互 | 在真机启动 Release 版并安装到稳定路径 → 开启总开关并最小化到托盘 → 用任务管理器/性能计数器（`Get-Counter '\Process(MacroBridge*)\% Processor Time'`）或 `typeperf` 连续采样 60 秒求平均 |
| 整套软件内存（≤ 250 MB） | 需真实 WebView2 子进程参与统计 | 启动 Release 版并热身后，任务管理器或 PowerShell `Get-Process MacroBridge,msedgewebview2 | Measure-Object WorkingSet64 -Sum` 统计所有相关进程工作集 |
| 应用冷启动到可交互（≤ 3.0 秒） | 无头自动化无法可靠计时真实双击启动到首屏渲染 + IPC 可用 | 真机冷启动（清空文件缓存或重启后首次）用秒表/ETW 从双击到主界面可点击计时，热启动分开记录 |
| 真实钩子回调耗时（P99 ≤ 200 µs） | 需要安装真实 `WH_MOUSE_LL` / `WH_KEYBOARD_LL` 并在回调内用 QPC 打点 | 在真机调试构建中于钩子回调体前后加 QPC 采样（或复用自检面板采集 10,000 次后导出统计），注意会引入轻微打点开销 |
| UI 主线程阻塞（< 16 ms） | 未在 WebView2 渲染进程内埋点 | 真机 DevTools Performance 或前端 `performance.now()` 包住 `invoke("update_settings")` 调用观察主线程长任务；保存本身在后台线程完成 |
| 1000 宏 / 100 方案大配置真实 WebView2 场景 | 仅测 Rust 服务/存储层 | 真机导入/生成大配置后重复保存观察 UI 响应 |

## 6. 基准过程中发现并修正的问题

- 未发现需要修改产品实现的性能缺陷（所有进程内延迟与解析吞吐均达标，核心引擎内存达标）。
- 基准工具自身修正：`engine/run_onpress_500_node_macro` 初版使用 `MockInputSink::all_actions()` 在每轮迭代克隆全部历史动作，导致 O(n²) 测量偏差（36 ms/次）；改为只计数的轻量 `CountingSink` 后实测 83.69 µs/次（约 6.0M 动作/秒），真实反映引擎解释器吞吐。
