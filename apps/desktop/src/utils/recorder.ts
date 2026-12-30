import type { RecordingStateDto } from "../types/api";

/** 录制时长格式化（mm:ss 或 h:mm:ss）。 */
export function formatRecordingElapsed(ms: number): string {
  const total = Math.max(0, Math.floor((Number.isFinite(ms) ? ms : 0) / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

const IGNORED_LABELS: Record<string, string> = {
  injected: "注入/自身事件",
  wheel: "滚轮",
  alt_combo: "Alt 组合热键",
  win_combo: "Win 组合热键",
  ctrl_shift_esc: "Ctrl+Shift+Esc",
  ctrl_alt_del: "Ctrl+Alt+Del",
  ignored_key: "配置忽略键",
  unmatched_up: "未配对抬起",
  unmatched_down: "未抬起按下（已丢弃）",
};

/** 丢弃统计中文化（如 `alt_combo: 2、ignored_key: 1`）。 */
export function formatIgnoredBreakdown(
  breakdown: Record<string, number> | null | undefined,
): string {
  const entries = Object.entries(breakdown ?? {}).filter(([, count]) => count > 0);
  if (entries.length === 0) return "无";
  return entries
    .map(([key, count]) => `${IGNORED_LABELS[key] ?? key} ×${count}`)
    .join("、");
}

/** 校验录制选项（返回首条错误或 null）。 */
export function validateRecordingOptions(input: {
  mergeGapMs: number;
  maxDurationMs: number;
  maxActions: number;
}): string | null {
  if (!Number.isInteger(input.mergeGapMs) || input.mergeGapMs < 0 || input.mergeGapMs > 200) {
    return "合并间隔必须在 0～200 ms 之间";
  }
  if (
    !Number.isInteger(input.maxDurationMs) ||
    input.maxDurationMs < 1_000 ||
    input.maxDurationMs > 3_600_000
  ) {
    return "最大录制时长必须在 1000～3600000 ms（1 秒～1 小时）之间";
  }
  if (!Number.isInteger(input.maxActions) || input.maxActions < 1 || input.maxActions > 20_000) {
    return "最大动作数必须在 1～20000 之间";
  }
  return null;
}

/** 解析忽略按键输入（逗号/换行分隔）。 */
export function parseIgnoredKeysInput(input: string): string[] {
  return input
    .split(/[\n\r,，]+/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

/** 录制状态摘要文案。 */
export function describeRecordingState(state: RecordingStateDto | null | undefined): {
  statusLabel: string;
  statusType: "error" | "warning" | "success" | "default";
  elapsedText: string;
  ignoredText: string;
  summary: string;
} {
  if (!state) {
    return {
      statusLabel: "空闲",
      statusType: "default",
      elapsedText: "00:00",
      ignoredText: "无",
      summary: "尚未开始录制",
    };
  }
  const statusLabel = state.recording
    ? "录制中"
    : state.hasRecording
      ? state.truncated
        ? "已自动停止（达到上限）"
        : "已停止（可保存）"
      : state.truncated
        ? "已自动停止（无有效动作）"
        : "空闲";
  const statusType = state.recording
    ? "error"
    : state.hasRecording
      ? state.truncated
        ? "warning"
        : "success"
      : "default";
  const elapsedText = formatRecordingElapsed(state.elapsedMs);
  const ignoredText = formatIgnoredBreakdown(state.ignoredBreakdown);
  return {
    statusLabel,
    statusType,
    elapsedText,
    ignoredText,
    summary: `${statusLabel} · ${elapsedText} · ${state.actionCount} 个动作 · 忽略：${ignoredText}`,
  };
}
