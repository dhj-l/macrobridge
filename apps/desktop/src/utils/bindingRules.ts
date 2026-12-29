import type {
  Binding,
  HotkeyCombo,
  HotkeySettings,
  KeyRef,
  PlaybackMode,
  RetriggerPolicy,
  TriggerSpec,
} from "../types/api";

/**
 * 绑定表单、热键捕获与安全预检纯逻辑（不运行时 import 其他模块，便于 Node 24 直接测试）。
 */

export interface KeyboardEventLike {
  key: string;
  code?: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
  keyCode?: number;
}

export interface BindingFormState {
  id: string;
  trigger: TriggerSpec;
  mode: PlaybackMode;
  macroId: string | null;
  onPressMacroId: string | null;
  onReleaseMacroId: string | null;
  blockOriginal: boolean;
  retriggerPolicy: RetriggerPolicy;
  repeatIntervalMs: number | null;
  intervalIncludesBodyDelay: boolean;
}

const PURE_MODIFIER_KEYS = new Set(["Control", "Shift", "Alt", "Meta", "AltGraph"]);

const MODIFIER_NAMED_NAMES = new Set([
  "LCTRL",
  "RCTRL",
  "LALT",
  "RALT",
  "LSHIFT",
  "RSHIFT",
  "LWIN",
  "RWIN",
]);

const MODIFIER_VK_CODES = new Set([
  0x10, 0x11, 0x12, 0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0x5b, 0x5c,
]);

const KEY_NAME_ALIASES: Record<string, string> = {
  CTRL: "LCTRL",
  LCONTROL: "LCTRL",
  RCONTROL: "RCTRL",
  ALT: "LALT",
  LALTGR: "RALT",
  SHIFT: "LSHIFT",
  WIN: "LWIN",
  LWINKEY: "LWIN",
  ENTER: "RETURN",
  ESC: "ESCAPE",
  DELETE: "DEL",
  INSERT: "INS",
  PAGEUP: "PGUP",
  PAGEDOWN: "PGDN",
  SPACEBAR: "SPACE",
};

export function canonicalKeyName(name: string): string {
  const upper = name.trim().toUpperCase();
  return KEY_NAME_ALIASES[upper] ?? upper;
}

/** 常用命名键 → Windows VK（与 core-types keys.rs 常规映射一致，供前端冲突预检使用）。 */
const NAMED_TO_VK: Record<string, number> = {
  BACKSPACE: 0x08,
  TAB: 0x09,
  RETURN: 0x0d,
  SHIFT: 0x10,
  LSHIFT: 0xa0,
  RSHIFT: 0xa1,
  LCTRL: 0xa2,
  RCTRL: 0xa3,
  LALT: 0xa4,
  RALT: 0xa5,
  PAUSE: 0x13,
  CAPSLOCK: 0x14,
  ESCAPE: 0x1b,
  SPACE: 0x20,
  PGUP: 0x21,
  PGDN: 0x22,
  END: 0x23,
  HOME: 0x24,
  LEFT: 0x25,
  UP: 0x26,
  RIGHT: 0x27,
  DOWN: 0x28,
  PRTSCN: 0x2c,
  INS: 0x2d,
  DEL: 0x2e,
  LWIN: 0x5b,
  RWIN: 0x5c,
  APPS: 0x5d,
  NUM0: 0x60,
  NUM1: 0x61,
  NUM2: 0x62,
  NUM3: 0x63,
  NUM4: 0x64,
  NUM5: 0x65,
  NUM6: 0x66,
  NUM7: 0x67,
  NUM8: 0x68,
  NUM9: 0x69,
  NUMMUL: 0x6a,
  NUMADD: 0x6b,
  NUMSUB: 0x6d,
  NUMDEC: 0x6e,
  NUMDIV: 0x6f,
  NUMENTER: 0x0d,
  NUMLOCK: 0x90,
  SCROLLLOCK: 0x91,
  MINUS: 0xbd,
  EQUALS: 0xbb,
  COMMA: 0xbc,
  PERIOD: 0xbe,
};

for (let i = 0; i < 26; i += 1) {
  NAMED_TO_VK[String.fromCharCode(65 + i)] = 0x41 + i;
}
for (let i = 0; i < 10; i += 1) {
  NAMED_TO_VK[String(i)] = 0x30 + i;
}
for (let i = 1; i <= 24; i += 1) {
  NAMED_TO_VK[`F${i}`] = 0x70 + (i - 1);
}

/** 常见 Set 1 扫描码 → VK（仅用于把用户输入的扫描码热键预检转换为 VK 等价比较）。 */
const SC_TO_VK: Record<number, number> = {
  1: 0x1b,
  2: 0x31,
  3: 0x32,
  4: 0x33,
  5: 0x34,
  6: 0x35,
  7: 0x36,
  8: 0x37,
  9: 0x38,
  10: 0x39,
  11: 0x30,
  16: 0x51,
  17: 0x57,
  18: 0x45,
  19: 0x52,
  20: 0x54,
  21: 0x59,
  22: 0x55,
  23: 0x49,
  24: 0x4f,
  25: 0x50,
  28: 0x0d,
  30: 0x41,
  31: 0x53,
  32: 0x44,
  33: 0x46,
  34: 0x47,
  35: 0x48,
  36: 0x4a,
  37: 0x4b,
  38: 0x4c,
  44: 0x5a,
  45: 0x58,
  46: 0x43,
  47: 0x56,
  48: 0x42,
  49: 0x4e,
  50: 0x4d,
  57: 0x20,
};

export function keyRefToVk(key: KeyRef): number {
  if (key.kind === "virtualKey") return key.code;
  if (key.kind === "named") return NAMED_TO_VK[canonicalKeyName(key.name)] ?? 0;
  const base = SC_TO_VK[key.code & 0xff] ?? 0;
  if (key.extended) {
    if (key.code === 0x1c) return 0x0d;
    if (key.code === 0x1d) return 0xa3;
  }
  return base;
}

export function isPureModifierKeyEvent(e: Pick<KeyboardEventLike, "key" | "code">): boolean {
  if (PURE_MODIFIER_KEYS.has(e.key)) return true;
  const code = e.code ?? "";
  return /^(Control|Shift|Alt|Meta)(Left|Right)$/.test(code);
}

export function keyEventToKeyRef(e: KeyboardEventLike): KeyRef {
  const code = e.code ?? "";
  let m = /^Key([A-Z])$/i.exec(code);
  if (m) return { kind: "named", name: m[1].toUpperCase() };
  m = /^Digit([0-9])$/.exec(code);
  if (m) return { kind: "named", name: m[1] };
  m = /^Numpad([0-9])$/.exec(code);
  if (m) return { kind: "named", name: `NUM${m[1]}` };
  m = /^F([1-9]|1[0-9]|2[0-4])$/.exec(code);
  if (m) return { kind: "named", name: `F${m[1]}` };

  if (code === "NumpadEnter") return { kind: "named", name: "NUMENTER" };
  const byKey: Record<string, string> = {
    Enter: "RETURN",
    Escape: "ESCAPE",
    " ": "SPACE",
    Spacebar: "SPACE",
    Tab: "TAB",
    Backspace: "BACKSPACE",
    Delete: "DEL",
    Insert: "INS",
    Home: "HOME",
    End: "END",
    PageUp: "PGUP",
    PageDown: "PGDN",
    ArrowUp: "UP",
    ArrowDown: "DOWN",
    ArrowLeft: "LEFT",
    ArrowRight: "RIGHT",
    CapsLock: "CAPSLOCK",
    NumLock: "NUMLOCK",
    ScrollLock: "SCROLLLOCK",
    PrintScreen: "PRTSCN",
    Pause: "PAUSE",
    ContextMenu: "APPS",
  };
  if (byKey[e.key]) return { kind: "named", name: byKey[e.key] };

  const codeToVk: Record<string, number> = {
    Minus: 189,
    Equal: 187,
    BracketLeft: 219,
    BracketRight: 221,
    Backslash: 220,
    Semicolon: 186,
    Quote: 222,
    Comma: 188,
    Period: 190,
    Slash: 191,
    Backquote: 192,
    IntlBackslash: 226,
    NumpadAdd: 107,
    NumpadSubtract: 109,
    NumpadMultiply: 106,
    NumpadDivide: 111,
    NumpadDecimal: 110,
  };
  if (code in codeToVk) return { kind: "virtualKey", code: codeToVk[code] };
  if (e.keyCode && e.keyCode >= 1 && e.keyCode <= 254) {
    return { kind: "virtualKey", code: e.keyCode };
  }
  if (e.key.length === 1) {
    return { kind: "named", name: e.key.toUpperCase() };
  }
  return { kind: "virtualKey", code: e.keyCode && e.keyCode > 0 ? e.keyCode : 65 };
}

export function keyboardEventToHotkeyCombo(e: KeyboardEventLike): HotkeyCombo | null {
  if (isPureModifierKeyEvent(e)) return null;
  return {
    ctrl: e.ctrlKey,
    alt: e.altKey,
    shift: e.shiftKey,
    win: e.metaKey,
    key: keyEventToKeyRef(e),
  };
}

export function hasAnyModifier(c: { ctrl: boolean; alt: boolean; shift: boolean; win: boolean }): boolean {
  return c.ctrl || c.alt || c.shift || c.win;
}

export function isLetterOrDigitKey(key: KeyRef): boolean {
  if (key.kind === "named") {
    return /^[A-Z0-9]$/.test(canonicalKeyName(key.name));
  }
  if (key.kind === "virtualKey") {
    return (key.code >= 0x30 && key.code <= 0x39) || (key.code >= 0x41 && key.code <= 0x5a);
  }
  const vk = keyRefToVk(key);
  return (vk >= 0x30 && vk <= 0x39) || (vk >= 0x41 && vk <= 0x5a);
}

export function isFunctionLikeKey(key: KeyRef): boolean {
  if (key.kind !== "named") return false;
  const n = canonicalKeyName(key.name);
  return /^F([1-9]|1\d|2[0-4])$/.test(n) || n === "UP" || n === "DOWN" || n === "LEFT" || n === "RIGHT";
}

export function validateHotkeyCombo(combo: HotkeyCombo | null | undefined): string[] {
  const errors: string[] = [];
  if (!combo) {
    errors.push("热键组合不能为空");
    return errors;
  }
  const { key } = combo;
  if (key.kind === "named") {
    if (!key.name.trim()) {
      errors.push("热键主键名不能为空");
    } else if (MODIFIER_NAMED_NAMES.has(canonicalKeyName(key.name))) {
      errors.push("不能单独把修饰键作为主键，请配合主键（如字母、F 功能键）使用");
    }
  } else if (key.kind === "virtualKey") {
    if (!Number.isInteger(key.code) || key.code < 1 || key.code > 254) {
      errors.push("虚拟键码 VK 必须是 1～254 的整数");
    } else if (MODIFIER_VK_CODES.has(key.code)) {
      errors.push("不能单独把修饰键作为主键，请配合主键（如字母、F 功能键）使用");
    }
  } else {
    if (!Number.isInteger(key.code) || key.code < 1 || key.code > 255) {
      errors.push("扫描码必须是 1～255 的整数");
    } else if (keyRefToVk(key) === 0) {
      errors.push("该扫描码无法解析为有效虚拟键码（VK），不能作为键盘热键触发器");
    }
  }

  if (isLetterOrDigitKey(key) && !hasAnyModifier(combo)) {
    errors.push("普通字母/数字作为热键必须至少包含一个修饰键（Ctrl/Alt/Shift/Win）");
  }
  return errors;
}

export function defaultBlockOriginalForHotkey(combo: HotkeyCombo): boolean {
  return hasAnyModifier(combo);
}

export function defaultBlockOriginalForMouse(button: string): boolean {
  return button === "X1" || button === "X2" || button === "Middle";
}

export function triggerEquivalenceKey(trigger: TriggerSpec): string {
  if (trigger.type === "mouse_button") return `mouse:${trigger.button}`;
  const vk = keyRefToVk(trigger.key);
  const keyPart = vk !== 0 ? `vk:${vk}` : `key:${JSON.stringify(trigger.key)}`;
  return `kbd:${trigger.ctrl ? 1 : 0}:${trigger.alt ? 1 : 0}:${trigger.shift ? 1 : 0}:${
    trigger.win ? 1 : 0
  }:${keyPart}`;
}

export function hotkeyComboEquivalenceKey(combo: HotkeyCombo): string {
  return triggerEquivalenceKey({
    type: "keyboard_hotkey",
    ctrl: combo.ctrl,
    alt: combo.alt,
    shift: combo.shift,
    win: combo.win,
    key: combo.key,
  });
}

/**
 * 按互斥规则组装 Binding：
 * - onPress / holdRepeat / toggle：macroId 非空，onPressMacroId / onReleaseMacroId 为 null；
 * - pressReleasePair：macroId 为 null，onPressMacroId / onReleaseMacroId 为字符串或 null。
 */
export function assembleBinding(form: BindingFormState): Binding {
  const base = {
    id: form.id,
    trigger: JSON.parse(JSON.stringify(form.trigger)) as TriggerSpec,
    mode: form.mode,
    blockOriginal: form.blockOriginal,
    retriggerPolicy: form.retriggerPolicy,
    repeatIntervalMs: form.repeatIntervalMs ?? 10,
    intervalIncludesBodyDelay: form.intervalIncludesBodyDelay,
  };
  if (form.mode === "pressReleasePair") {
    return {
      ...base,
      macroId: null,
      onPressMacroId: form.onPressMacroId ? form.onPressMacroId : null,
      onReleaseMacroId: form.onReleaseMacroId ? form.onReleaseMacroId : null,
    };
  }
  return {
    ...base,
    macroId: form.macroId ? form.macroId : null,
    onPressMacroId: null,
    onReleaseMacroId: null,
  };
}

export function validateBindingDraft(
  form: BindingFormState,
  existingBindings: readonly Binding[],
  knownMacroIds?: ReadonlySet<string> | readonly string[],
): { errors: string[]; warnings: string[] } {
  const errors: string[] = [];
  const warnings: string[] = [];
  const known = knownMacroIds ? new Set(knownMacroIds) : null;

  if (!form.id.trim()) errors.push("绑定 ID 不能为空");

  if (form.mode === "pressReleasePair") {
    if (!form.onPressMacroId && !form.onReleaseMacroId) {
      errors.push("按下/松开成对模式至少选择一个按下宏或松开宏");
    }
    if (known) {
      if (form.onPressMacroId && !known.has(form.onPressMacroId)) {
        errors.push("所选的按下宏已不存在于宏库，请重新选择");
      }
      if (form.onReleaseMacroId && !known.has(form.onReleaseMacroId)) {
        errors.push("所选的松开宏已不存在于宏库，请重新选择");
      }
    }
  } else {
    if (!form.macroId) {
      errors.push("请选择一个要执行的宏");
    } else if (known && !known.has(form.macroId)) {
      errors.push("所选宏已不存在于宏库，请重新选择");
    }
  }

  const isLoopMode = form.mode === "holdRepeat" || form.mode === "toggle";
  const interval = form.repeatIntervalMs;
  if (isLoopMode || interval !== null) {
    if (interval === null || !Number.isInteger(interval) || interval < 1 || interval > 5000) {
      errors.push("循环间隔 repeatIntervalMs 必须在 1～5000 ms 之间");
    } else if (isLoopMode && interval < 10) {
      warnings.push("极高频率，部分程序可能丢键");
    }
  }

  if (form.trigger.type === "keyboard_hotkey") {
    errors.push(...validateHotkeyCombo(form.trigger));
    if (!hasAnyModifier(form.trigger)) {
      if (form.blockOriginal) {
        warnings.push("无修饰键的功能键/特殊键热键建议关闭“拦截原键”（blockOriginal=false）");
      } else if (isFunctionLikeKey(form.trigger.key)) {
        warnings.push("功能键/方向键无修饰键触发属于高级用法，已默认不拦截原按键");
      }
    }
  }

  if (
    form.trigger.type === "mouse_button" &&
    (form.trigger.button === "Left" || form.trigger.button === "Right") &&
    form.blockOriginal
  ) {
    warnings.push("左键/右键开启拦截原键可能影响正常鼠标点击，请确保了解顶部总开关与急停的恢复方式");
  }

  const tKey = triggerEquivalenceKey(form.trigger);
  if (existingBindings.some((b) => b.id !== form.id && triggerEquivalenceKey(b.trigger) === tKey)) {
    errors.push("该触发器在当前方案内已被另一条绑定占用（同一方案内触发器必须唯一）");
  }

  return { errors, warnings };
}

export interface NamedMacroHotkey {
  label: string;
  trigger: TriggerSpec;
}

export interface HotkeyFieldIssue {
  field: string;
  message: string;
}

export const HOTKEY_FIELD_LABELS: Record<string, string> = {
  prevProfile: "上一套方案热键",
  nextProfile: "下一套方案热键",
  masterToggle: "总开关热键",
  emergencyStop: "紧急停止热键",
};

export function directProfileFieldKey(index: number): string {
  return `directProfiles.${index}`;
}

export function hotkeyFieldLabel(field: string): string {
  if (field.startsWith("directProfiles.")) {
    const idx = Number(field.split(".")[1]);
    return `直达方案 ${idx + 1} 热键`;
  }
  return HOTKEY_FIELD_LABELS[field] ?? field;
}

export function validateHotkeySettings(
  settings: HotkeySettings,
  macroHotkeys: readonly NamedMacroHotkey[] = [],
): HotkeyFieldIssue[] {
  const issues: HotkeyFieldIssue[] = [];
  const entries: { field: string; combo: HotkeyCombo | null }[] = [
    { field: "prevProfile", combo: settings.prevProfile },
    { field: "nextProfile", combo: settings.nextProfile },
    { field: "masterToggle", combo: settings.masterToggle },
    { field: "emergencyStop", combo: settings.emergencyStop },
  ];
  for (let i = 0; i < settings.directProfiles.length; i += 1) {
    entries.push({
      field: directProfileFieldKey(i),
      combo: settings.directProfiles[i] ?? null,
    });
  }

  if (!settings.emergencyStop) {
    issues.push({
      field: "emergencyStop",
      message: "紧急停止热键不可删除（EMERGENCY_HOTKEY_REQUIRED）",
    });
  }

  for (const entry of entries) {
    if (entry.combo === null) {
      if (!entry.field.startsWith("directProfiles.")) {
        issues.push({
          field: entry.field,
          message: `${hotkeyFieldLabel(entry.field)}不能留空（紧急停止/控制热键必须有效）`,
        });
      }
      continue;
    }
    for (const msg of validateHotkeyCombo(entry.combo)) {
      issues.push({ field: entry.field, message: `${hotkeyFieldLabel(entry.field)}：${msg}` });
    }
  }

  const seen = new Map<string, string>();
  for (const entry of entries) {
    if (!entry.combo) continue;
    const key = hotkeyComboEquivalenceKey(entry.combo);
    const prev = seen.get(key);
    if (prev) {
      issues.push({
        field: entry.field,
        message: `${hotkeyFieldLabel(entry.field)}与「${hotkeyFieldLabel(prev)}」重复（HOTKEY_CONFLICT）`,
      });
    } else {
      seen.set(key, entry.field);
    }
  }

  const macroMap = new Map<string, string>();
  for (const item of macroHotkeys) {
    if (item.trigger.type !== "keyboard_hotkey") continue;
    const key = triggerEquivalenceKey(item.trigger);
    if (!macroMap.has(key)) macroMap.set(key, item.label);
  }
  for (const entry of entries) {
    if (!entry.combo) continue;
    const label = macroMap.get(hotkeyComboEquivalenceKey(entry.combo));
    if (label) {
      issues.push({
        field: entry.field,
        message: `${hotkeyFieldLabel(entry.field)}与宏键盘绑定冲突：${label}（HOTKEY_CONFLICT）`,
      });
    }
  }

  return issues;
}

export function directDefaultHotkey(index: number): HotkeyCombo {
  return {
    ctrl: true,
    alt: true,
    shift: false,
    win: false,
    key: { kind: "named", name: String((index % 9) + 1) },
  };
}
