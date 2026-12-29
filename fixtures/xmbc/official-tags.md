# XMBC 2.20.5 官方内置标签核对记录（阶段 1 Agent A 填写）

- **当前状态**：阶段 0 未对官方 XMBC v2.20.5 程序内置“如何键入这些模拟按键”面板做逐项核验，本文件仅作冻结格式占位，**不代表已核对结论**。
- **强制要求**（PRD 0 第 5 条 / 第 8 节）：
  1. Agent A 在实现阶段必须获取并核对官方 XMBC **2.20.5** 内置标签说明（官方域名 `highrez.co.uk`），逐项记录标准名、确认有效的别名与差异；严禁把第三方博客截图当作唯一真值。
  2. `{ENTER}`、`{ESC}`、`{LCTRL}`、`{XMB1}/{XMB2}`、`{SC}`、`{SCE}` 等 PRD 标注“需核验”的别名，核对通过后方可作为支持别名（或输出 Warning 的兼容别名）；未核验或官方不支持的别名必须明确返回诊断，不得按猜测接受。
  3. `{PRESS}` / `{RELEASE}` 在官方内置帮助未核实确切语法前，必须返回 `XMBC_UNVERIFIED_TAG`（上方种子用例 `xmbc-unverified-press-release-blocked-until-verified` 断言该安全默认；若阶段 1 完成官方核验并实现专门测试后决定放开，Agent A 须在变更说明中写明官方依据并同步调整该 Fixture 预期）。
  4. `{RUN:...}` 永远返回 `XMBC_RUN_DISABLED`（MVP 安全非目标），`{CB:...}` 返回 `XMBC_UNSUPPORTED_TAG`。
