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
