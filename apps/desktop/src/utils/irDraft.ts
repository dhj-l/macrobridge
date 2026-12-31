import type { IrNode, IrProgram, KeyRef } from "../types/api";

/**
 * IR 草稿树纯函数工具（路径与后端 `IrProgram` 一致：根 `""`，子项 `"0"`、`"2.0"`）。
 * 不修改传入对象，所有写操作返回新的树副本。
 */

export interface FlatIrEntry {
  path: string;
  parentPath: string | null;
  index: number;
  depth: number;
  node: IrNode;
  siblingCount: number;
}

type ContainerNode = Extract<IrNode, { steps: IrNode[] }>;

export function isContainerNode(node: IrNode): node is ContainerNode {
  return node.type === "sequence" || node.type === "repeat_times";
}

export function normalizeNodePath(path: string | null | undefined): string {
  if (path == null) return "";
  const trimmed = path.trim();
  if (trimmed === "" || trimmed === "root") return "";
  return trimmed;
}

export function parsePathIndices(path: string | null | undefined): number[] {
  const normalized = normalizeNodePath(path);
  if (normalized === "") return [];
  const parts = normalized.split(".");
  return parts.map((part) => {
    if (!/^\d+$/.test(part)) {
      throw new Error(`非法的节点路径：${String(path)}`);
    }
    const n = Number(part);
    if (!Number.isSafeInteger(n) || n < 0) {
      throw new Error(`非法的节点索引：${part}`);
    }
    return n;
  });
}

export function childPath(parentPath: string, index: number): string {
  const normalized = normalizeNodePath(parentPath);
  return normalized === "" ? String(index) : `${normalized}.${index}`;
}

export function parentPathOf(path: string): string | null {
  const indices = parsePathIndices(path);
  if (indices.length === 0) return null;
  return indices.slice(0, -1).join(".");
}

export function cloneIrNode(node: IrNode): IrNode {
  switch (node.type) {
    case "sequence":
      return { type: "sequence", steps: node.steps.map(cloneIrNode) };
    case "repeat_times":
      return { type: "repeat_times", count: node.count, steps: node.steps.map(cloneIrNode) };
    case "key_down":
      return { type: "key_down", key: cloneKeyRef(node.key) };
    case "key_up":
      return { type: "key_up", key: cloneKeyRef(node.key) };
    case "key_tap":
      return {
        type: "key_tap",
        key: cloneKeyRef(node.key),
        holdMs: node.holdMs ?? null,
      };
    case "type_text":
      return { type: "type_text", text: node.text };
    case "mouse_down":
      return { type: "mouse_down", button: node.button };
    case "mouse_up":
      return { type: "mouse_up", button: node.button };
    case "mouse_click":
      return { type: "mouse_click", button: node.button, holdMs: node.holdMs ?? null };
    case "mouse_move_relative":
      return { type: "mouse_move_relative", dx: node.dx, dy: node.dy };
    case "mouse_move_absolute":
      return { type: "mouse_move_absolute", x: node.x, y: node.y, space: node.space };
    case "mouse_wheel_vertical":
      return { type: "mouse_wheel_vertical", clicks: node.clicks };
    case "mouse_wheel_horizontal":
      return { type: "mouse_wheel_horizontal", clicks: node.clicks };
    case "delay_ms":
      return { type: "delay_ms", ms: node.ms };
    case "random_delay_ms":
      return { type: "random_delay_ms", minMs: node.minMs, maxMs: node.maxMs };
    case "launch_app":
      return { type: "launch_app", path: node.path, style: node.style };
    case "release_modifiers":
      return { type: "release_modifiers" };
  }
}

export function cloneKeyRef(key: KeyRef): KeyRef {
  if (key.kind === "named") return { kind: "named", name: key.name };
  if (key.kind === "virtualKey") return { kind: "virtualKey", code: key.code };
  return { kind: "scanCode", code: key.code, extended: key.extended };
}

export function cloneIrProgram(program: IrProgram): IrProgram {
  return { irVersion: program.irVersion, root: cloneIrNode(program.root) };
}

function canonicalNode(node: IrNode): unknown {
  if (node.type === "sequence") {
    return { type: "sequence", steps: node.steps.map(canonicalNode) };
  }
  if (node.type === "repeat_times") {
    return { type: "repeat_times", count: node.count, steps: node.steps.map(canonicalNode) };
  }
  if (node.type === "key_tap") {
    return { type: "key_tap", key: node.key, holdMs: node.holdMs ?? null };
  }
  if (node.type === "mouse_click") {
    return { type: "mouse_click", button: node.button, holdMs: node.holdMs ?? null };
  }
  return cloneIrNode(node);
}

export function isIrProgramEqual(a: IrProgram, b: IrProgram): boolean {
  return JSON.stringify(canonicalNode(a.root)) === JSON.stringify(canonicalNode(b.root));
}

export function nodeAtPath(root: IrNode, path: string | null | undefined): IrNode | null {
  const indices = parsePathIndices(path);
  let current: IrNode = root;
  for (const idx of indices) {
    if (!isContainerNode(current)) return null;
    if (idx >= current.steps.length) return null;
    current = current.steps[idx];
  }
  return current;
}

export function flattenIr(root: IrNode, includeRoot = false): FlatIrEntry[] {
  const out: FlatIrEntry[] = [];
  const visit = (
    node: IrNode,
    path: string,
    parentPath: string | null,
    index: number,
    depth: number,
    siblingCount: number,
  ) => {
    out.push({ path, parentPath, index, depth, node, siblingCount });
    if (isContainerNode(node)) {
      node.steps.forEach((child, i) => {
        visit(child, childPath(path, i), path, i, depth + 1, node.steps.length);
      });
    }
  };

  if (isContainerNode(root)) {
    if (includeRoot) {
      visit(root, "", null, 0, 0, 1);
    } else {
      root.steps.forEach((child, i) => {
        visit(child, String(i), "", i, 0, root.steps.length);
      });
    }
  } else {
    visit(root, "", null, 0, 0, 1);
  }
  return out;
}

function replaceContainerAtIndices(
  root: IrNode,
  indices: number[],
  updater: (container: ContainerNode) => IrNode,
): IrNode {
  if (indices.length === 0) {
    if (!isContainerNode(root)) {
      throw new Error("目标路径不是容器节点（sequence / repeat_times）");
    }
    return updater(root);
  }
  const [head, ...rest] = indices;
  if (!isContainerNode(root) || head >= root.steps.length) {
    throw new Error(`节点路径不存在：${indices.join(".")}`);
  }
  const nextSteps = root.steps.slice();
  nextSteps[head] = replaceContainerAtIndices(root.steps[head], rest, updater);
  return { ...root, steps: nextSteps } as IrNode;
}

export function replaceNodeAtPath(
  root: IrNode,
  path: string | null | undefined,
  replacement: IrNode,
): IrNode {
  const indices = parsePathIndices(path);
  if (indices.length === 0) return cloneIrNode(replacement);
  const parentIndices = indices.slice(0, -1);
  const index = indices[indices.length - 1];
  const newRoot = replaceContainerAtIndices(root, parentIndices, (container) => {
    if (index >= container.steps.length) {
      throw new Error(`节点路径不存在，无法替换：${normalizeNodePath(path)}`);
    }
    const steps = container.steps.slice();
    steps[index] = cloneIrNode(replacement);
    return { ...container, steps } as IrNode;
  });
  return newRoot;
}

export function insertAfterAtPath(
  root: IrNode,
  path: string | null | undefined,
  node: IrNode,
): { root: IrNode; path: string } {
  const normalized = normalizeNodePath(path);
  if (normalized === "") {
    if (!isContainerNode(root)) {
      const wrapped: IrNode = { type: "sequence", steps: [cloneIrNode(root), cloneIrNode(node)] };
      return { root: wrapped, path: "1" };
    }
    const index = root.steps.length;
    const nextRoot = { ...root, steps: [...root.steps.map(cloneIrNode), cloneIrNode(node)] } as IrNode;
    return { root: nextRoot, path: String(index) };
  }
  const indices = parsePathIndices(normalized);
  const index = indices[indices.length - 1];
  const parentIndices = indices.slice(0, -1);
  const parentPathStr = parentIndices.join(".");
  let insertedIndex = -1;
  const newRoot = replaceContainerAtIndices(root, parentIndices, (container) => {
    if (index >= container.steps.length) {
      throw new Error(`节点路径不存在，无法在其后插入：${normalized}`);
    }
    insertedIndex = index + 1;
    const steps = container.steps.map(cloneIrNode);
    steps.splice(insertedIndex, 0, cloneIrNode(node));
    return { ...container, steps } as IrNode;
  });
  return { root: newRoot, path: childPath(parentPathStr, insertedIndex) };
}

export function insertIntoContainer(
  root: IrNode,
  containerPath: string | null | undefined,
  node: IrNode,
): { root: IrNode; path: string } {
  const normalized = normalizeNodePath(containerPath);
  let insertedIndex = -1;
  const newRoot = replaceContainerAtIndices(root, parsePathIndices(normalized), (container) => {
    insertedIndex = container.steps.length;
    const steps = [...container.steps.map(cloneIrNode), cloneIrNode(node)];
    return { ...container, steps } as IrNode;
  });
  return { root: newRoot, path: childPath(normalized, insertedIndex) };
}

export function removeAtPath(
  root: IrNode,
  path: string | null | undefined,
): { root: IrNode; removed: IrNode } {
  const indices = parsePathIndices(path);
  if (indices.length === 0) {
    throw new Error("根节点不可删除");
  }
  const index = indices[indices.length - 1];
  const parentIndices = indices.slice(0, -1);
  let removed: IrNode | null = null;
  const newRoot = replaceContainerAtIndices(root, parentIndices, (container) => {
    if (index >= container.steps.length) {
      throw new Error(`节点路径不存在，无法删除：${normalizeNodePath(path)}`);
    }
    const steps = container.steps.map(cloneIrNode);
    const [target] = steps.splice(index, 1);
    removed = target;
    return { ...container, steps } as IrNode;
  });
  if (!removed) throw new Error("删除失败：未找到目标节点");
  return { root: newRoot, removed };
}

/**
 * 在同级兄弟中按 delta 移动（通常为 ±1）；越界或根路径时原样返回副本（安全无操作）。
 */
export function moveAtPath(
  root: IrNode,
  path: string | null | undefined,
  delta: number,
): IrNode {
  const indices = parsePathIndices(path);
  if (indices.length === 0 || delta === 0) return cloneIrNode(root);
  const index = indices[indices.length - 1];
  const parentIndices = indices.slice(0, -1);
  return replaceContainerAtIndices(root, parentIndices, (container) => {
    const len = container.steps.length;
    const target = index + delta;
    if (index >= len || target < 0 || target >= len) {
      return cloneIrNode(container) as IrNode;
    }
    const steps = container.steps.map(cloneIrNode);
    const [item] = steps.splice(index, 1);
    steps.splice(target, 0, item);
    return { ...container, steps } as IrNode;
  });
}

export function createDefaultNode(type: IrNode["type"]): IrNode {
  switch (type) {
    case "sequence":
      return { type: "sequence", steps: [] };
    case "key_down":
      return { type: "key_down", key: { kind: "named", name: "A" } };
    case "key_up":
      return { type: "key_up", key: { kind: "named", name: "A" } };
    case "key_tap":
      return { type: "key_tap", key: { kind: "named", name: "C" }, holdMs: 10 };
    case "type_text":
      return { type: "type_text", text: "" };
    case "mouse_down":
      return { type: "mouse_down", button: "Left" };
    case "mouse_up":
      return { type: "mouse_up", button: "Left" };
    case "mouse_click":
      return { type: "mouse_click", button: "Left", holdMs: 10 };
    case "mouse_move_relative":
      return { type: "mouse_move_relative", dx: 10, dy: 0 };
    case "mouse_move_absolute":
      return { type: "mouse_move_absolute", x: 0, y: 0, space: "gHubNormalized65535" };
    case "mouse_wheel_vertical":
      return { type: "mouse_wheel_vertical", clicks: 1 };
    case "mouse_wheel_horizontal":
      return { type: "mouse_wheel_horizontal", clicks: 1 };
    case "delay_ms":
      return { type: "delay_ms", ms: 100 };
    case "random_delay_ms":
      return { type: "random_delay_ms", minMs: 50, maxMs: 100 };
    case "repeat_times":
      return { type: "repeat_times", count: 10, steps: [{ type: "delay_ms", ms: 50 }] };
    case "launch_app":
      return { type: "launch_app", path: "C:\\Tools\\App.exe", style: "normal" };
    case "release_modifiers":
      return { type: "release_modifiers" };
  }
}

export interface IrValidationIssue {
  nodePath: string;
  message: string;
}

/**
 * 前端草稿预检（最终权威校验仍在后端 ProgramValidator）。
 */
export function validateIrDraftClient(program: IrProgram): IrValidationIssue[] {
  const issues: IrValidationIssue[] = [];
  if (program.irVersion !== 1) {
    issues.push({ nodePath: "", message: "irVersion 必须为 1" });
  }
  let nodeCount = 0;
  const encoder = new TextEncoder();

  const checkInt = (v: number, min: number, max: number, path: string, label: string) => {
    if (!Number.isInteger(v) || v < min || v > max) {
      issues.push({ nodePath: path, message: `${label}必须为 ${min}～${max} 的整数（当前：${v}）` });
    }
  };

  const checkKey = (key: KeyRef, path: string) => {
    if (key.kind === "named") {
      if (!key.name.trim()) issues.push({ nodePath: path, message: "键名不能为空" });
    } else if (key.kind === "virtualKey") {
      checkInt(key.code, 1, 254, path, "虚拟键码 VK");
    } else {
      checkInt(key.code, 1, 255, path, "扫描码");
    }
  };

  // 与 Rust `core_types::external_launch::normalize_external_launch_path` 保持一致：
  // 带盘符的本地绝对路径、以 .exe 结尾、无参数/非法字符/控制字符、长度 ≤ 1024。
  const checkLaunchAppPath = (raw: string, path: string) => {
    const fail = (reason: string) => {
      issues.push({ nodePath: path, message: `launch_app.path 非法：${reason}` });
    };
    if (typeof raw !== "string" || raw.length === 0) {
      fail("外部程序路径不能为空");
      return;
    }
    if (Array.from(raw).length > 1024) {
      fail("外部程序路径长度超过上限 1024 字符");
      return;
    }
    if (raw.trim() !== raw) {
      fail("外部程序路径不能包含首尾空白");
      return;
    }
    for (const ch of raw) {
      if (ch === '"' || ch === "{" || ch === "}" || /[\u0000-\u001f\u007f-\u009f]/.test(ch)) {
        fail("外部程序路径包含非法字符（禁止引号、花括号、控制字符/换行）");
        return;
      }
    }
    if (raw.startsWith("\\\\") || raw.startsWith("//")) {
      fail("不支持 UNC/设备路径（\\\\server、\\\\.\\、\\\\?\\）");
      return;
    }
    if (raw.length < 4 || !/^[A-Za-z]:[\\/]/.test(raw)) {
      fail("必须是带盘符的本地绝对路径（如 C:\\Tools\\App.exe）；禁止相对路径与裸 exe 名（不做 PATH 查找）");
      return;
    }
    const normalized = raw.replace(/\//g, "\\");
    const rest = normalized.slice(3);
    for (const seg of rest.split("\\")) {
      if (seg === "") {
        fail("外部程序路径不能包含空路径段（连续反斜杠）");
        return;
      }
      if (seg === "." || seg === "..") {
        fail("外部程序路径不允许包含 `.` 或 `..` 路径段");
        return;
      }
    }
    for (const ch of rest) {
      if (ch === "<" || ch === ">" || ch === "|" || ch === "?" || ch === "*" || ch === ":") {
        fail(`外部程序路径包含非法字符 ${ch}`);
        return;
      }
    }
    const segments = rest.split("\\");
    const lastSeg = segments[segments.length - 1] ?? "";
    if (!lastSeg.toLowerCase().endsWith(".exe") || lastSeg.toLowerCase() === ".exe") {
      fail("外部程序路径必须以 .exe 结尾（不支持命令行参数）");
    }
  };

  const walk = (node: IrNode, path: string, depth: number) => {
    nodeCount += 1;
    if (node.type === "sequence" || node.type === "repeat_times") {
      if (depth > 64) {
        issues.push({ nodePath: path, message: "sequence/repeat_times 嵌套深度不能超过 64 层" });
      }
      if (node.type === "repeat_times") {
        checkInt(node.count, 1, 100_000, path, "循环次数 count");
      }
      node.steps.forEach((child, i) => walk(child, childPath(path, i), depth + 1));
      return;
    }
    switch (node.type) {
      case "key_down":
      case "key_up":
        checkKey(node.key, path);
        break;
      case "key_tap":
        checkKey(node.key, path);
        if (node.holdMs !== null && node.holdMs !== undefined) {
          checkInt(node.holdMs, 0, 600_000, path, "保持时长 holdMs");
        }
        break;
      case "mouse_click":
        if (node.holdMs !== null && node.holdMs !== undefined) {
          checkInt(node.holdMs, 0, 600_000, path, "保持时长 holdMs");
        }
        break;
      case "type_text": {
        const bytes = encoder.encode(node.text).length;
        if (bytes > 65_536) {
          issues.push({ nodePath: path, message: `文本输入 UTF-8 长度 ${bytes} 超过 65536 字节上限` });
        }
        break;
      }
      case "mouse_move_relative":
        checkInt(node.dx, -1_000_000, 1_000_000, path, "相对位移 dx");
        checkInt(node.dy, -1_000_000, 1_000_000, path, "相对位移 dy");
        break;
      case "mouse_move_absolute":
        if (!Number.isFinite(node.x) || !Number.isFinite(node.y)) {
          issues.push({ nodePath: path, message: "绝对坐标必须为有限数值" });
        } else if (node.space === "gHubNormalized65535") {
          if (node.x < 0 || node.x > 65535 || node.y < 0 || node.y > 65535) {
            issues.push({
              nodePath: path,
              message: "gHubNormalized65535 坐标必须在 0～65535 范围内",
            });
          }
        }
        break;
      case "mouse_wheel_vertical":
      case "mouse_wheel_horizontal":
        checkInt(node.clicks, -120, 120, path, "滚轮格数 clicks");
        if (node.clicks === 0) {
          issues.push({ nodePath: path, message: "滚轮格数 clicks 不能为 0" });
        }
        break;
      case "delay_ms":
        checkInt(node.ms, 0, 600_000, path, "延迟 ms");
        break;
      case "random_delay_ms":
        checkInt(node.minMs, 0, 600_000, path, "最小延迟 minMs");
        checkInt(node.maxMs, 0, 600_000, path, "最大延迟 maxMs");
        if (Number.isFinite(node.minMs) && Number.isFinite(node.maxMs) && node.minMs > node.maxMs) {
          issues.push({ nodePath: path, message: "随机延迟要求 minMs ≤ maxMs" });
        }
        break;
      case "launch_app": {
        checkLaunchAppPath(node.path, path);
        const styles: readonly string[] = ["normal", "hidden", "maximized", "minimized", "noActivate"];
        if (!styles.includes(node.style)) {
          issues.push({ nodePath: path, message: `launch_app.style 非法：${String(node.style)}` });
        }
        break;
      }
      default:
        break;
    }
  };

  walk(program.root, "", 1);
  if (nodeCount > 50_000) {
    issues.push({ nodePath: "", message: `节点总数 ${nodeCount} 超过 50,000 上限` });
  }
  return issues;
}

// ===== 块复制 / 剪切 / 粘贴（PRD V1.1-3） =====

/** 与 Rust `ProgramValidator` 一致的硬限制。 */
export const MAX_IR_NODES = 50_000;
export const MAX_IR_DEPTH = 64;
/** 与 Rust `core_types::validator::MAX_EXPANDED_LEAF_BUDGET` 对齐。 */
export const MAX_IR_EXPANDED_LEAF_BUDGET = 1_000_000;
/** 与 Rust `core_types::validator::MAX_ESTIMATED_PROGRAM_BYTES` 对齐（16 MiB）。 */
export const MAX_IR_ESTIMATED_BYTES = 16 * 1024 * 1024;
/** 与 Rust `std::mem::size_of::<IrNode>()` 对齐（40 字节；见 docs/benchmarks-mvp.md）。 */
export const IR_NODE_ESTIMATED_BYTES = 40;

/**
 * 内存剪贴板：持有一棵已深拷贝的子树及其来源元数据。
 * `mode = "cut"` 表示剪切（节点已从草稿树移除）；`mode = "copy"` 表示复制。
 */
export interface IrClipboard {
  node: IrNode;
  sourcePath: string;
  mode: "copy" | "cut";
}

export type CopyIrNodeResult =
  | { ok: true; clipboard: IrClipboard }
  | { ok: false; error: string };

export type CutIrNodeResult =
  | { ok: true; root: IrNode; clipboard: IrClipboard }
  | { ok: false; error: string };

export type PasteIrNodeResult =
  | {
      ok: true;
      root: IrNode;
      insertedPath: string;
      /**
       * V1.2 验收修复：粘贴成功后的剪贴板状态。
       * `mode === "cut"` 为一次性语义：粘贴成功后返回 `null`（调用方应清空剪贴板），避免同一剪切内容被多次粘贴；
       * `mode === "copy"` 保留原剪贴板以便连续粘贴。
       */
      nextClipboard: IrClipboard | null;
    }
  | { ok: false; error: string };

export type IrPasteLimitsResult =
  | { ok: true; nodeCount: number; maxContainerDepth: number }
  | { ok: false; error: string; nodeCount: number; maxContainerDepth: number };

function errorMessageOf(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/**
 * 迭代统计节点总数、容器最大嵌套深度、最坏展开叶子动作数（含 `repeat_times` 乘数）与估算字节数。
 * 根容器记为第 1 层（与 `validateIrDraftClient` 一致）；估算字节数与 Rust `ProgramValidator`
 * 对齐：每个节点计 `size_of::<IrNode>()`（40 字节）+ `type_text.text` 的 UTF-8 字节数。
 * 使用显式栈避免深层树递归爆栈。
 */
export function analyzeIrLimits(root: IrNode): {
  nodeCount: number;
  maxContainerDepth: number;
  expandedLeafActions: number;
  estimatedBytes: number;
} {
  const encoder = new TextEncoder();
  let nodeCount = 0;
  let maxContainerDepth = 0;
  let expandedLeafActions = 0;
  let estimatedBytes = 0;
  const stack: { node: IrNode; depth: number; mult: number }[] = [
    { node: root, depth: 1, mult: 1 },
  ];
  while (stack.length > 0) {
    const item = stack.pop() as { node: IrNode; depth: number; mult: number };
    nodeCount += 1;
    const textBytes =
      item.node.type === "type_text" ? encoder.encode(item.node.text).length : 0;
    estimatedBytes += IR_NODE_ESTIMATED_BYTES + textBytes;
    if (isContainerNode(item.node)) {
      if (item.depth > maxContainerDepth) maxContainerDepth = item.depth;
      const nextMult =
        item.node.type === "repeat_times"
          ? Math.min(
              item.mult * Math.max(0, item.node.count),
              MAX_IR_EXPANDED_LEAF_BUDGET + 1,
            )
          : item.mult;
      const steps = item.node.steps;
      for (let i = steps.length - 1; i >= 0; i -= 1) {
        stack.push({ node: steps[i], depth: item.depth + 1, mult: nextMult });
      }
    } else {
      expandedLeafActions = Math.min(
        expandedLeafActions + item.mult,
        MAX_IR_EXPANDED_LEAF_BUDGET + 1,
      );
    }
  }
  return { nodeCount, maxContainerDepth, expandedLeafActions, estimatedBytes };
}

/**
 * 粘贴前预检：对候选整棵树校验与 Rust `ProgramValidator` 一致的硬限额：
 * 节点总数 ≤ 50,000、容器嵌套深度 ≤ 64、最坏展开叶子动作数 ≤ 1,000,000、估算体积 ≤ 16 MiB。
 * 纯函数，不修改传入对象；超限时返回可读中文错误。
 */
export function validatePasteLimits(root: IrNode): IrPasteLimitsResult {
  const { nodeCount, maxContainerDepth, expandedLeafActions, estimatedBytes } =
    analyzeIrLimits(root);
  if (nodeCount > MAX_IR_NODES) {
    return {
      ok: false,
      error: `粘贴后节点总数 ${nodeCount} 超过 ${MAX_IR_NODES.toLocaleString("en-US")} 上限，已拒绝粘贴`,
      nodeCount,
      maxContainerDepth,
    };
  }
  if (maxContainerDepth > MAX_IR_DEPTH) {
    return {
      ok: false,
      error: `粘贴后 sequence/repeat_times 嵌套深度 ${maxContainerDepth} 超过 ${MAX_IR_DEPTH} 层上限，已拒绝粘贴`,
      nodeCount,
      maxContainerDepth,
    };
  }
  if (expandedLeafActions > MAX_IR_EXPANDED_LEAF_BUDGET) {
    return {
      ok: false,
      error: `粘贴后最坏展开叶子动作数超过预算 ${MAX_IR_EXPANDED_LEAF_BUDGET.toLocaleString("en-US")}（疑似嵌套循环失控），已拒绝粘贴`,
      nodeCount,
      maxContainerDepth,
    };
  }
  if (estimatedBytes > MAX_IR_ESTIMATED_BYTES) {
    return {
      ok: false,
      error: `粘贴后编译产物估算大小 ${estimatedBytes.toLocaleString("en-US")} 字节超过上限 16 MiB（${MAX_IR_ESTIMATED_BYTES.toLocaleString("en-US")} 字节），已拒绝粘贴`,
      nodeCount,
      maxContainerDepth,
    };
  }
  return { ok: true, nodeCount, maxContainerDepth };
}

/**
 * 复制任意路径节点（含根节点）的整棵子树：深拷贝到剪贴板，不修改传入树。
 */
export function copyIrNodeAtPath(
  root: IrNode,
  path: string | null | undefined,
): CopyIrNodeResult {
  const normalized = normalizeNodePath(path);
  let target: IrNode | null;
  try {
    target = nodeAtPath(root, normalized);
  } catch (e) {
    return { ok: false, error: errorMessageOf(e) };
  }
  if (!target) {
    return { ok: false, error: `节点路径不存在，无法复制：${normalized || "根"}` };
  }
  return {
    ok: true,
    clipboard: { node: cloneIrNode(target), sourcePath: normalized, mode: "copy" },
  };
}

/**
 * 剪切任意非根路径节点的整棵子树：深拷贝到剪贴板并从树中移除该节点（只移除被剪切节点本身，
 * 不额外创建/清理其它节点）。根节点 `""` 不可剪切。
 */
export function cutIrNodeAtPath(
  root: IrNode,
  path: string | null | undefined,
): CutIrNodeResult {
  const normalized = normalizeNodePath(path);
  if (normalized === "") {
    return { ok: false, error: "根节点不可剪切（根路径 \"\" 不能剪切或删除）" };
  }
  let target: IrNode | null;
  try {
    target = nodeAtPath(root, normalized);
  } catch (e) {
    return { ok: false, error: errorMessageOf(e) };
  }
  if (!target) {
    return { ok: false, error: `节点路径不存在，无法剪切：${normalized}` };
  }
  try {
    const removed = removeAtPath(root, normalized);
    return {
      ok: true,
      root: removed.root,
      clipboard: { node: cloneIrNode(removed.removed), sourcePath: normalized, mode: "cut" },
    };
  } catch (e) {
    return { ok: false, error: `剪切失败：${errorMessageOf(e)}` };
  }
}

function pasteFailure(error: string): PasteIrNodeResult {
  return { ok: false, error };
}

/**
 * 粘贴到所选节点之后（同父序列同级插入）。
 * 所选路径为根 `""` 时按现有 `insertAfterAtPath` 语义追加到根序列末尾
 * （根不是容器时自动包裹为 sequence，与「在所选节点后插入」一致）。
 * 粘贴会深拷贝剪贴板节点；插入候选树超过节点数/嵌套深度限制时拒绝且不修改原树。
 */
export function pasteIrAfter(
  root: IrNode,
  clipboard: IrClipboard | null | undefined,
  afterPath: string | null | undefined,
): PasteIrNodeResult {
  if (!clipboard || !clipboard.node) {
    return pasteFailure("剪贴板为空，请先复制或剪切一个节点");
  }
  const normalized = normalizeNodePath(afterPath);
  let anchor: IrNode | null;
  try {
    anchor = nodeAtPath(root, normalized);
  } catch (e) {
    return pasteFailure(errorMessageOf(e));
  }
  if (!anchor) {
    return pasteFailure(
      `所选路径不存在，无法粘贴到其后：${normalized || "根"}`,
    );
  }
  let inserted: { root: IrNode; path: string };
  try {
    inserted = insertAfterAtPath(root, normalized, cloneIrNode(clipboard.node));
  } catch (e) {
    return pasteFailure(`粘贴失败：${errorMessageOf(e)}`);
  }
  const limits = validatePasteLimits(inserted.root);
  if (!limits.ok) return pasteFailure(limits.error);
  return {
    ok: true,
    root: inserted.root,
    insertedPath: inserted.path,
    nextClipboard: clipboard.mode === "cut" ? null : clipboard,
  };
}

/**
 * 粘贴进所选容器节点（`sequence` / `repeat_times`）的 `steps` 末尾。
 * 所选节点不是容器（或路径无效）时返回失败；超限时拒绝且不修改原树。
 */
export function pasteIrIntoContainer(
  root: IrNode,
  clipboard: IrClipboard | null | undefined,
  containerPath: string | null | undefined,
): PasteIrNodeResult {
  if (!clipboard || !clipboard.node) {
    return pasteFailure("剪贴板为空，请先复制或剪切一个节点");
  }
  const normalized = normalizeNodePath(containerPath);
  let container: IrNode | null;
  try {
    container = nodeAtPath(root, normalized);
  } catch (e) {
    return pasteFailure(errorMessageOf(e));
  }
  if (!container) {
    return pasteFailure(
      `所选路径不存在，无法粘贴进容器：${normalized || "根"}`,
    );
  }
  if (!isContainerNode(container)) {
    return pasteFailure(
      "所选节点不是容器节点（sequence / repeat_times），无法粘贴进容器",
    );
  }
  let inserted: { root: IrNode; path: string };
  try {
    inserted = insertIntoContainer(root, normalized, cloneIrNode(clipboard.node));
  } catch (e) {
    return pasteFailure(`粘贴失败：${errorMessageOf(e)}`);
  }
  const limits = validatePasteLimits(inserted.root);
  if (!limits.ok) return pasteFailure(limits.error);
  return {
    ok: true,
    root: inserted.root,
    insertedPath: inserted.path,
    nextClipboard: clipboard.mode === "cut" ? null : clipboard,
  };
}
