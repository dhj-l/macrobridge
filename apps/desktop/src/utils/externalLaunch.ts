import type { AppSettings, IrNode } from "../types/api";

/**
 * V1.2 受控外部程序启动：前端共享纯逻辑（Mock、设置页、宏来源页与 node:test 共用）。
 *
 * 安全口径必须与 Rust 侧保持一致：
 * - 路径比较**仅 ASCII 大小写不敏感**（禁止 `toLowerCase()`，否则 U+212A 开尔文 K 会误命中 ASCII `k`）；
 * - 授权判定要求「总开关开启 + 路径在允许列表中」；
 * - 保存/导入/重编译等写入路径遇到未授权 `launch_app` 必须拒绝（`EXTERNAL_LAUNCH_NOT_AUTHORIZED`）。
 */

/** 仅转换 ASCII A-Z 为小写（非 ASCII 字符保持原样，逐字符精确比较）。 */
export function asciiLower(input: string): string {
  return input.replace(/[A-Z]/g, (ch) => String.fromCharCode(ch.charCodeAt(0) + 32));
}

/** 外部启动路径比较键：去首尾空白、正斜杠转反斜杠、仅 ASCII 小写。 */
export function externalLaunchPathKey(path: string): string {
  const bs = String.fromCharCode(92);
  return asciiLower(path.trim().replaceAll("/", bs));
}

/** 与 Rust `external_launch_path_eq` 对齐的路径相等判断（仅 ASCII 大小写不敏感）。 */
export function externalLaunchPathEquals(a: string, b: string): boolean {
  return externalLaunchPathKey(a) === externalLaunchPathKey(b);
}

/** 收集 IR 中所有 `launch_app` 路径（按树序，保留重复）。 */
export function collectLaunchAppPaths(root: IrNode): string[] {
  const out: string[] = [];
  const stack: IrNode[] = [root];
  while (stack.length > 0) {
    const node = stack.pop() as IrNode;
    if (node.type === "launch_app") {
      if (typeof node.path === "string") out.push(node.path);
      continue;
    }
    if (node.type === "sequence" || node.type === "repeat_times") {
      for (let i = node.steps.length - 1; i >= 0; i -= 1) stack.push(node.steps[i]);
    }
  }
  return out;
}

/** 去重后的 `launch_app` 路径（仅 ASCII 大小写不敏感去重）。 */
export function uniqueLaunchAppPaths(root: IrNode): string[] {
  const out: string[] = [];
  for (const path of collectLaunchAppPaths(root)) {
    if (!out.some((p) => externalLaunchPathEquals(p, path))) out.push(path);
  }
  return out;
}

/** 路径是否在允许列表中（仅 ASCII 大小写不敏感）。 */
export function isExternalLaunchPathAllowed(allowed: readonly string[], path: string): boolean {
  return allowed.some((candidate) => externalLaunchPathEquals(candidate, path));
}

/** 运行时/保存前授权判定：总开关开启且路径在允许列表内。 */
export function isExternalLaunchAuthorized(
  settings: Pick<AppSettings, "externalLaunchEnabled" | "externalLaunchAllowedPaths">,
  path: string,
): boolean {
  return (
    settings.externalLaunchEnabled === true &&
    isExternalLaunchPathAllowed(settings.externalLaunchAllowedPaths ?? [], path)
  );
}

/** 返回未授权路径列表（保持树序并按 ASCII 大小写不敏感去重）。 */
export function unauthorizedLaunchPaths(
  settings: Pick<AppSettings, "externalLaunchEnabled" | "externalLaunchAllowedPaths">,
  root: IrNode,
): string[] {
  return uniqueLaunchAppPaths(root).filter((path) => !isExternalLaunchAuthorized(settings, path));
}

export type ExternalMasterSwitchAction = "confirm-enable" | "disable" | "noop";

/**
 * 设置页外部程序启动总开关交互决策（V1.2 验收修复）：
 * 开启必须经两步确认弹窗（`confirm-enable`），关闭可直接执行（`disable`），无变化不操作。
 */
export function externalMasterSwitchAction(
  currentEnabled: boolean,
  nextEnabled: boolean,
): ExternalMasterSwitchAction {
  if (currentEnabled === nextEnabled) return "noop";
  return nextEnabled ? "confirm-enable" : "disable";
}
