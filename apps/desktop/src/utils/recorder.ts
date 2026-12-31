import type { RecordingPhaseDto, RecordingStateDto } from "../types/api";

/** 全局停止录制热键展示文本（与后端 recorder::STOP_HOTKEY_LABEL 一致）。 */
export const RECORDING_STOP_HOTKEY = "Ctrl+Alt+Shift+F11";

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
  app_hotkey: "软件全局热键（停止/急停/总开关）",
  self_window: "本软件窗口内操作（未录入）",
  overflow: "事件通道溢出丢弃",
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

/** 由状态字段推导当前阶段（兼容缺省 phase 的旧对象）。 */
export function resolveRecordingPhase(
  state: Pick<
    RecordingStateDto,
    "phase" | "recording" | "hasRecording" | "truncated" | "countdownRemainingMs"
  >,
): RecordingPhaseDto {
  if (state.phase) return state.phase;
  if (state.recording) return "recording";
  if ((state.countdownRemainingMs ?? 0) > 0) return "countingDown";
  if (state.hasRecording || state.truncated) return "stopped";
  return "idle";
}

/** 录制状态摘要文案。 */
export function describeRecordingState(state: RecordingStateDto | null | undefined): {
  phase: RecordingPhaseDto;
  statusLabel: string;
  statusType: "error" | "warning" | "success" | "default";
  elapsedText: string;
  ignoredText: string;
  countdownText: string;
  stopHotkeyText: string;
  summary: string;
} {
  if (!state) {
    return {
      phase: "idle",
      statusLabel: "空闲",
      statusType: "default",
      elapsedText: "00:00",
      ignoredText: "无",
      countdownText: "",
      stopHotkeyText: RECORDING_STOP_HOTKEY,
      summary: "尚未开始录制",
    };
  }
  const phase = resolveRecordingPhase(state);
  const stopHotkeyText = state.stopHotkey || RECORDING_STOP_HOTKEY;
  const remainingSec = Math.max(0, Math.ceil((state.countdownRemainingMs ?? 0) / 1000));
  const countdownText = phase === "countingDown" ? `${remainingSec} 秒后自动开始` : "";
  let statusLabel: string;
  let statusType: "error" | "warning" | "success" | "default";
  if (phase === "countingDown") {
    statusLabel = `倒计时中（${remainingSec} 秒）`;
    statusType = "warning";
  } else if (phase === "recording") {
    statusLabel = "录制中";
    statusType = "error";
  } else if (phase === "stopped") {
    if (state.hasRecording) {
      statusLabel = state.truncated ? "已自动停止（达到上限）" : "已停止（可保存）";
      statusType = state.truncated ? "warning" : "success";
    } else if (state.truncated) {
      statusLabel = "已自动停止（无有效动作）";
      statusType = "default";
    } else {
      statusLabel = "空闲";
      statusType = "default";
    }
  } else {
    statusLabel = "空闲";
    statusType = "default";
  }
  const elapsedText = formatRecordingElapsed(state.elapsedMs);
  const ignoredText = formatIgnoredBreakdown(state.ignoredBreakdown);
  const activeHint =
    phase === "countingDown" || phase === "recording" ? ` · 停止热键 ${stopHotkeyText}` : "";
  return {
    phase,
    statusLabel,
    statusType,
    elapsedText,
    ignoredText,
    countdownText,
    stopHotkeyText,
    summary: `${statusLabel} · ${elapsedText} · ${state.actionCount} 个动作 · 忽略：${ignoredText}${activeHint}`,
  };
}
