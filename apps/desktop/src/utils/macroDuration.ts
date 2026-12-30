// 宏耗时估算与「批量调整保持时长」的纯逻辑模块（不依赖 Vue / DOM，可直接被 node:test 导入测试）。

import type { IrNode, IrProgram } from "../types/api";

export const DEFAULT_ESTIMATED_CLICK_HOLD_MS = 10;
export const ESTIMATED_TYPE_TEXT_MS_PER_CHAR = 2;
/** 按住循环模式下，宏完整执行超过该时长即提示可能误用（3 秒）。 */
export const HOLD_REPEAT_WARNING_THRESHOLD_MS = 3000;

const MAX_ESTIMATE_MS = 24 * 60 * 60 * 1000;

function clampDuration(ms: number): number {
  if (!Number.isFinite(ms) || ms < 0) return 0;
  return Math.min(ms, MAX_ESTIMATE_MS);
}

function cloneNode(node: IrNode): IrNode {
  switch (node.type) {
    case "sequence":
      return { ...node, steps: node.steps.map(cloneNode) };
    case "repeat_times":
      return { ...node, steps: node.steps.map(cloneNode) };
    case "key_down":
    case "key_up":
    case "key_tap":
      return { ...node, key: { ...node.key } };
    default:
      return { ...node };
  }
}

function cloneProgram(program: IrProgram): IrProgram {
  return { irVersion: program.irVersion, root: cloneNode(program.root) };
}

/**
 * 估算宏完整执行一遍的耗时（毫秒）：
 * - key_tap / mouse_click：holdMs 为空时取 defaultHoldMs；
 * - delay_ms：ms；random_delay_ms：取 (minMs + maxMs) / 2；
 * - type_text：按字符数 × 2ms 估算；
 * - repeat_times：循环次数 × 循环体耗时（上限 24 小时，防止极大循环溢出）。
 */
export function estimateProgramDurationMs(
  program: Pick<IrProgram, "root"> | IrNode,
  defaultHoldMs: number = DEFAULT_ESTIMATED_CLICK_HOLD_MS,
): number {
  const root: IrNode = "root" in program ? program.root : program;
  const fallbackHold =
    Number.isFinite(defaultHoldMs) && defaultHoldMs >= 0
      ? defaultHoldMs
      : DEFAULT_ESTIMATED_CLICK_HOLD_MS;

  const walk = (node: IrNode): number => {
    switch (node.type) {
      case "sequence":
        return node.steps.reduce((sum, child) => sum + walk(child), 0);
      case "repeat_times": {
        const body = node.steps.reduce((sum, child) => sum + walk(child), 0);
        return clampDuration(node.count * body);
      }
      case "key_tap":
      case "mouse_click": {
        const hold =
          typeof node.holdMs === "number" && node.holdMs >= 0 ? node.holdMs : fallbackHold;
        return hold;
      }
      case "delay_ms":
        return Math.max(0, node.ms);
      case "random_delay_ms":
        return Math.max(0, (node.minMs + node.maxMs) / 2);
      case "type_text":
        return Array.from(node.text).length * ESTIMATED_TYPE_TEXT_MS_PER_CHAR;
      default:
        return 0;
    }
  };

  return clampDuration(walk(root));
}

export interface RaiseShortHoldResult {
  program: IrProgram;
  changedCount: number;
}

/**
 * 不可变转换：把 key_tap / mouse_click 中 holdMs 为空或小于 minHoldMs 的节点提升到 minHoldMs。
 * - 不修改 delay_ms、key_down、mouse_down 等其它节点；
 * - 递归处理嵌套 sequence / repeat_times（每个节点只计 1 处，不乘循环次数）；
 * - 绝不修改传入的原 program（返回全新对象）；minHoldMs <= 0 时原样克隆并返回 0 处影响。
 */
export function raiseShortHoldMs(program: IrProgram, minHoldMs: number): RaiseShortHoldResult {
  const target = Number.isFinite(minHoldMs) ? Math.floor(minHoldMs) : 0;
  if (target <= 0) {
    return { program: cloneProgram(program), changedCount: 0 };
  }
  let changedCount = 0;

  const transform = (node: IrNode): IrNode => {
    switch (node.type) {
      case "sequence":
        return { ...node, steps: node.steps.map(transform) };
      case "repeat_times":
        return { ...node, steps: node.steps.map(transform) };
      case "key_tap": {
        const hold = node.holdMs;
        if (typeof hold === "number" && hold >= target) {
          return { ...node, key: { ...node.key } };
        }
        changedCount += 1;
        return { ...node, key: { ...node.key }, holdMs: target };
      }
      case "mouse_click": {
        const hold = node.holdMs;
        if (typeof hold === "number" && hold >= target) {
          return { ...node };
        }
        changedCount += 1;
        return { ...node, holdMs: target };
      }
      case "key_down":
      case "key_up":
        return { ...node, key: { ...node.key } };
      default:
        return { ...node };
    }
  };

  return {
    program: { irVersion: program.irVersion, root: transform(program.root) },
    changedCount,
  };
}
