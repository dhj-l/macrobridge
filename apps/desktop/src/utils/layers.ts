import type { Binding, Profile, ProfileLayer, TriggerSpec } from "../types/api";
import { triggerEquivalenceKey } from "./bindingRules";

/**
 * 阶段 4：按住临时层（Fn 层）前端纯逻辑（不依赖 Vue/DOM，便于 Node 24 直接测试）。
 */

export const LAYER_HOLD_BUTTONS = ["X1", "X2", "Middle"] as const;
export type LayerHoldButton = (typeof LAYER_HOLD_BUTTONS)[number];

export const LAYER_HOLD_BUTTON_LABELS: Record<LayerHoldButton, string> = {
  X1: "鼠标 X1（后退侧键）",
  X2: "鼠标 X2（前进侧键）",
  Middle: "鼠标中键（Middle）",
};

export const MAX_LAYERS_PER_PROFILE = 5;
export const MAX_LAYER_NAME_CHARS = 40;

export function isLayerHoldButton(button: string): button is LayerHoldButton {
  return button === "X1" || button === "X2" || button === "Middle";
}

export function layerBindings(layer: ProfileLayer | null | undefined): Binding[] {
  return layer?.bindings ?? [];
}

export function layerHoldButton(trigger: TriggerSpec | null | undefined): LayerHoldButton | null {
  if (!trigger || trigger.type !== "mouse_button") return null;
  return isLayerHoldButton(trigger.button) ? trigger.button : null;
}

export function isValidLayerHoldTrigger(trigger: TriggerSpec | null | undefined): boolean {
  return layerHoldButton(trigger) !== null;
}

/** 校验临时层名称；返回错误文案或 null。 */
export function validateLayerName(
  name: string,
  existingNames: readonly string[],
  excludeName?: string,
): string | null {
  const trimmed = name.trim();
  if (!trimmed) return "临时层名称不能为空";
  if ([...trimmed].length > MAX_LAYER_NAME_CHARS) {
    return `临时层名称长度不能超过 ${MAX_LAYER_NAME_CHARS} 个字符`;
  }
  if (excludeName !== undefined && trimmed === excludeName.trim()) return null;
  if (existingNames.some((n) => n.trim() === trimmed)) {
    return `当前方案已存在同名临时层「${trimmed}」`;
  }
  return null;
}

/** 校验层触发键；返回错误文案或 null（与 Rust `Profile::validate` / service 冲突规则保持一致）。 */
export function validateLayerHoldTrigger(
  trigger: TriggerSpec | null | undefined,
  profile: Pick<Profile, "bindings" | "layers"> | null | undefined,
  excludeLayerId?: string,
): string | null {
  if (!trigger) return "请选择层触发键";
  if (trigger.type !== "mouse_button") {
    return "层触发键仅允许鼠标中键/X1/X2（禁止键盘组合）";
  }
  if (!isLayerHoldButton(trigger.button)) {
    return "层触发键仅允许鼠标中键/X1/X2（禁止左键、右键）";
  }
  if (!profile) return null;
  const key = triggerEquivalenceKey(trigger);
  if ((profile.bindings ?? []).some((b) => triggerEquivalenceKey(b.trigger) === key)) {
    return "该鼠标键已被基础绑定占用，请先解除基础绑定或改用其他层触发键";
  }
  for (const layer of profile.layers ?? []) {
    if (excludeLayerId && layer.id === excludeLayerId) continue;
    if (triggerEquivalenceKey(layer.holdTrigger) === key) {
      return `该鼠标键已被临时层「${layer.name}」用作层触发键`;
    }
  }
  for (const layer of profile.layers ?? []) {
    if (layerBindings(layer).some((b) => triggerEquivalenceKey(b.trigger) === key)) {
      return `该鼠标键已被临时层「${layer.name}」的绑定占用`;
    }
  }
  return null;
}

/** 为层内新建绑定挑选默认鼠标触发键（避开该层触发键，避免一打开就报冲突）。 */
export function defaultLayerBindingButton(
  layer: ProfileLayer | null | undefined,
): "X2" | "X1" | "Middle" {
  const hold = layer?.holdTrigger.type === "mouse_button" ? layer.holdTrigger.button : null;
  for (const button of ["X2", "X1", "Middle"] as const) {
    if (button !== hold) return button;
  }
  return "X2";
}

/** 为新层挑一个尚未被占用的层触发键（全部被占用时回退 X1）。 */
export function suggestLayerHoldButton(
  profile: Pick<Profile, "bindings" | "layers"> | null | undefined,
): LayerHoldButton {
  for (const button of LAYER_HOLD_BUTTONS) {
    const trigger: TriggerSpec = { type: "mouse_button", button };
    if (!validateLayerHoldTrigger(trigger, profile)) return button;
  }
  return LAYER_HOLD_BUTTONS[0];
}

/**
 * 绑定编辑器的触发器冲突检查列表：
 * - 基础层作用域：基础绑定 + 全部层的层触发键伪绑定；
 * - 临时层作用域：该层绑定 + 全部层的层触发键伪绑定（层内触发器可覆盖基础绑定，但不得与层触发键冲突）。
 */
export function bindingConflictListForScope(
  profile: Pick<Profile, "bindings" | "layers"> | null | undefined,
  layer: ProfileLayer | null | undefined,
): Binding[] {
  if (!profile) return layer ? layerBindings(layer) : [];
  const holdPseudo: Binding[] = (profile.layers ?? []).map((l) => ({
    id: `__layer_hold__${l.id}`,
    trigger: l.holdTrigger,
    mode: "onPress",
    blockOriginal: true,
    retriggerPolicy: "ignoreIfRunning",
    repeatIntervalMs: 10,
    intervalIncludesBodyDelay: true,
    macroId: null,
    onPressMacroId: null,
    onReleaseMacroId: null,
  }));
  return [...(layer ? layerBindings(layer) : (profile.bindings ?? [])), ...holdPseudo];
}
