import type { AutoSwitchStatusDto, Profile } from "../types/api";

/** 将多行/逗号分隔的输入解析为规则列表（去空、保留顺序）。 */
export function parseRuleListInput(input: string): string[] {
  return input
    .split(/[\n\r,，]+/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

/** 将规则列表格式化为多行文本（供文本框编辑）。 */
export function formatRuleListInput(list: readonly string[] | null | undefined): string {
  return (list ?? []).join("\n");
}

/** 校验自动切换全局设置表单（返回首条错误文案或 null）。 */
export function validateAutoSwitchSettings(input: {
  manualLockMinutes: number;
  foregroundPollMs: number;
}): string | null {
  if (
    !Number.isInteger(input.manualLockMinutes) ||
    input.manualLockMinutes < 0 ||
    input.manualLockMinutes > 1440
  ) {
    return "手动切换锁定分钟数必须在 0～1440 之间（0 表示一直锁定直到解除）";
  }
  if (
    !Number.isInteger(input.foregroundPollMs) ||
    input.foregroundPollMs < 100 ||
    input.foregroundPollMs > 2000
  ) {
    return "前台检测间隔必须在 100～2000 ms 之间";
  }
  return null;
}

/** 格式化手动锁定剩余时间（秒）；null/undefined 表示一直锁定直到解除。 */
export function formatLockRemaining(sec: number | null | undefined): string {
  if (sec === null || sec === undefined) return "一直锁定直到解除";
  if (!Number.isFinite(sec) || sec <= 0) return "已到期";
  const total = Math.floor(sec);
  if (total < 60) return `${total} 秒`;
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) return `${h} 小时 ${m} 分`;
  return s > 0 ? `${m} 分 ${s} 秒` : `${m} 分`;
}

/** 自动切换状态摘要文案（供方案页/顶栏展示）。 */
export function describeAutoSwitchStatus(
  status: AutoSwitchStatusDto | null | undefined,
  profiles: readonly Pick<Profile, "id" | "name">[],
): {
  enabled: boolean;
  locked: boolean;
  lockText: string;
  foregroundText: string;
  matchedText: string;
  summary: string;
} {
  const enabled = status?.enabled ?? true;
  const locked = status?.locked ?? false;
  const lockText = locked ? formatLockRemaining(status?.lockRemainingSec ?? null) : "";
  const foregroundText = status?.currentForegroundProcess?.trim() || "（未检测到前台应用）";
  const matchedName = status?.matchedProfileId
    ? profiles.find((p) => p.id === status.matchedProfileId)?.name ?? status.matchedProfileId
    : "未命中规则（按默认方案）";
  const parts = [enabled ? "自动切换已启用" : "自动切换已禁用"];
  if (locked) parts.push(`手动锁定剩余：${lockText}`);
  parts.push(`前台：${foregroundText}`, `命中：${matchedName}`);
  return {
    enabled,
    locked,
    lockText,
    foregroundText,
    matchedText: matchedName,
    summary: parts.join(" · "),
  };
}
