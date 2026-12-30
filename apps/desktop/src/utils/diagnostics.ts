import type {
  AppliedFix,
  Diagnostic,
  ParsedMacroCandidate,
  SuggestedFixKind,
} from "../types/api";

/**
 * 与 Rust `ParsedMacroCandidate::has_errors()` 一致：看候选自身 diagnostics 是否含 Error。
 * Lua 部分分支受阻时全局只有 Warning `LUA_PARTIAL_BRANCH_BLOCKED`，具体 Error 在候选里。
 */
export function candidateHasError(candidate: ParsedMacroCandidate): boolean {
  return candidate.diagnostics.some((d) => d.severity === "error");
}

export function candidateCompatibility(candidate: ParsedMacroCandidate): {
  label: string;
  tagType: "error" | "warning" | "success";
} {
  if (candidateHasError(candidate)) return { label: "编译未通过", tagType: "error" };
  if (candidate.executionMode === "luaRuntime") {
    return { label: "G HUB Lua 运行时脚本（沙箱）", tagType: "warning" };
  }
  if (candidate.diagnostics.some((d) => d.severity === "warning")) {
    return { label: "含警告", tagType: "warning" };
  }
  return { label: "完全兼容", tagType: "success" };
}

export function isDiagnostic(value: unknown): value is Diagnostic {
  if (typeof value !== "object" || value === null) return false;
  const rec = value as Record<string, unknown>;
  return (
    typeof rec.code === "string" &&
    typeof rec.message === "string" &&
    (rec.severity === "error" || rec.severity === "warning" || rec.severity === "info")
  );
}

/**
 * 从 ApiError.details 中窄化提取诊断列表（契约：`details.diagnostics`）。
 */
export function extractDiagnostics(details: unknown): Diagnostic[] {
  if (Array.isArray(details)) return details.filter(isDiagnostic);
  if (typeof details === "object" && details !== null && "diagnostics" in details) {
    const arr = (details as Record<string, unknown>).diagnostics;
    if (Array.isArray(arr)) return arr.filter(isDiagnostic);
  }
  return [];
}

export function extractMacroReferences(details: unknown): {
  referenceCount: number | null;
  names: string[];
} {
  let referenceCount: number | null = null;
  const names: string[] = [];
  if (typeof details === "object" && details !== null) {
    const rec = details as Record<string, unknown>;
    if (typeof rec.referenceCount === "number") referenceCount = rec.referenceCount;
    if (Array.isArray(rec.references)) {
      for (const item of rec.references) {
        if (typeof item === "string") names.push(item);
        else if (typeof item === "object" && item !== null) {
          const r = item as Record<string, unknown>;
          if (typeof r.profileName === "string") {
            names.push(
              typeof r.bindingLabel === "string"
                ? `${r.profileName}（${r.bindingLabel}）`
                : r.profileName,
            );
          } else if (typeof r.name === "string") names.push(r.name);
        }
      }
    }
  }
  return { referenceCount, names };
}

/**
 * 累加合并 SuggestedFix（按 candidateKey + kind 去重更新）。
 */
export function mergeAppliedFixes(
  existing: readonly AppliedFix[],
  candidateKey: string | null,
  kind: SuggestedFixKind,
): AppliedFix[] {
  const normalizedKey = candidateKey ?? "*";
  const rest = existing.filter(
    (f) => (f.candidateKey ?? "*") !== normalizedKey || f.kind !== kind,
  );
  return [...rest, { candidateKey, kind }];
}

export function suggestedFixLabel(kind: SuggestedFixKind): string {
  if (kind === "extract_loop_body_as_hold_repeat") {
    return "提取循环体并设为‘按住循环’模式";
  }
  return "忽略灯效/LCD 指令并继续";
}

export function diagnosticLocation(d: Diagnostic): string | null {
  if (d.span) {
    const s = d.span;
    if (s.endLine !== s.startLine) {
      return `第 ${s.startLine} 行第 ${s.startColumn} 列 ～ 第 ${s.endLine} 行第 ${s.endColumn} 列`;
    }
    return `第 ${s.startLine} 行第 ${s.startColumn} 列`;
  }
  if (d.nodePath !== undefined && d.nodePath !== null) {
    return `节点路径：${d.nodePath === "" ? "根节点" : d.nodePath}`;
  }
  return null;
}
