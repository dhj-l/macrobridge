import type {
  HotkeyCombo,
  HookStatus,
  InputAction,
  IrNode,
  KeyRef,
  LaunchStyle,
  LogLevel,
  MacroMouseButton,
  MacroSourceKind,
  PlaybackMode,
  RetriggerPolicy,
  Severity,
  TriggerHint,
  TriggerSpec,
} from "../types/api";

export const PLAYBACK_MODE_LABELS: Record<PlaybackMode, string> = {
  onPress: "单击执行一次",
  holdRepeat: "按住循环，松开停止",
  toggle: "按一下开始，再按一下停止",
  pressReleasePair: "按下/松开成对执行",
};

export const PLAYBACK_MODE_SHORT_LABELS: Record<PlaybackMode, string> = {
  onPress: "单击执行",
  holdRepeat: "按住循环",
  toggle: "开关切换",
  pressReleasePair: "按下/松开对",
};

export const PLAYBACK_MODE_DESCRIPTIONS: Record<
  PlaybackMode,
  { title: string; desc: string; example: string }
> = {
  onPress: {
    title: "单击执行一次（onPress）",
    desc: "物理按下触发一次宏正文，结束后自动释放残留按键。",
    example: "示例：按一下侧键执行 Ctrl+C / Ctrl+V 一键复制粘贴。",
  },
  holdRepeat: {
    title: "按住循环，松开停止（holdRepeat）",
    desc: "按住触发键期间循环执行，松开物理键立即取消剩余延迟并逆序释放持有输入。",
    example: "示例：按住侧键连续点击，松开即停。",
  },
  toggle: {
    title: "开关切换循环（toggle）",
    desc: "第一次按下开始循环，松开触发键不停止；下一次独立按下、急停或切方案时停止。",
    example: "示例：按一下开始自动翻页，再按一下停止。",
  },
  pressReleasePair: {
    title: "按下/松开成对执行（pressReleasePair）",
    desc: "物理按下时执行“按下宏”并保持会话账本；物理松开时取消剩余按下步骤、执行“松开宏”，最后无条件释放全部持有输入。",
    example: "示例：按住侧键保持 F8 按下，松开时执行收尾宏并兜底松开 F8。",
  },
};

export const RETRIGGER_POLICY_LABELS: Record<RetriggerPolicy, string> = {
  ignoreIfRunning: "忽略重复按下（运行中不再触发）",
  restart: "重新启动（取消旧实例后重新执行）",
};

export const MOUSE_BUTTON_LABELS: Record<MacroMouseButton, string> = {
  Left: "左键 Left",
  Middle: "中键 Middle",
  Right: "右键 Right",
  X1: "X1（后退侧键）",
  X2: "X2（前进侧键）",
};

export const MOUSE_BUTTON_SHORT_LABELS: Record<MacroMouseButton, string> = {
  Left: "左键",
  Middle: "中键",
  Right: "右键",
  X1: "X1",
  X2: "X2",
};

export function mouseButtonLabel(button: string | null | undefined): string {
  if (!button) return "未指定";
  return (MOUSE_BUTTON_LABELS as Record<string, string>)[button] ?? button;
}

export function sourceKindLabel(kind: MacroSourceKind | string | null | undefined): string {
  switch (kind) {
    case "xmbc":
      return "XMBC";
    case "ghubLua":
      return "罗技 Lua";
    case "manual":
      return "手动编辑";
    case "recorded":
      return "按键录制";
    default:
      return "未知来源";
  }
}

export function canonicalDisplayKeyName(name: string): string {
  const upper = name.trim().toUpperCase();
  switch (upper) {
    case "CTRL":
      return "LCTRL";
    case "ALT":
      return "LALT";
    case "SHIFT":
      return "LSHIFT";
    case "WIN":
      return "LWIN";
    case "ENTER":
      return "RETURN";
    case "ESC":
      return "ESCAPE";
    default:
      return upper;
  }
}

export function keyRefLabel(key: KeyRef | null | undefined): string {
  if (!key) return "未指定按键";
  if (key.kind === "named") return canonicalDisplayKeyName(key.name);
  if (key.kind === "virtualKey") return `VK(${key.code})`;
  return `SC(${key.code}${key.extended ? ",E0" : ""})`;
}

const FRIENDLY_KEY_NAMES: Record<string, string> = {
  RETURN: "Enter",
  ESCAPE: "Esc",
  SPACE: "空格",
  TAB: "Tab",
  BACKSPACE: "Backspace",
  DEL: "Delete",
  INS: "Insert",
  HOME: "Home",
  END: "End",
  PGUP: "PageUp",
  PGDN: "PageDown",
  UP: "↑",
  DOWN: "↓",
  LEFT: "←",
  RIGHT: "→",
  CAPSLOCK: "CapsLock",
  NUMLOCK: "NumLock",
  SCROLLLOCK: "ScrollLock",
  LCTRL: "左Ctrl",
  RCTRL: "右Ctrl",
  LALT: "左Alt",
  RALT: "右Alt",
  LSHIFT: "左Shift",
  RSHIFT: "右Shift",
  LWIN: "左Win",
  RWIN: "右Win",
};

export function friendlyKeyName(key: KeyRef): string {
  if (key.kind !== "named") return keyRefLabel(key);
  const canonical = canonicalDisplayKeyName(key.name);
  return FRIENDLY_KEY_NAMES[canonical] ?? canonical;
}

export function hotkeyComboLabel(combo: HotkeyCombo | null | undefined): string {
  if (!combo) return "未设置（已禁用）";
  const parts: string[] = [];
  if (combo.ctrl) parts.push("Ctrl");
  if (combo.alt) parts.push("Alt");
  if (combo.shift) parts.push("Shift");
  if (combo.win) parts.push("Win");
  parts.push(friendlyKeyName(combo.key));
  return parts.join(" + ");
}

export function triggerLabel(trigger: TriggerSpec | null | undefined): string {
  if (!trigger) return "手动 / 测试触发";
  if (trigger.type === "mouse_button") return `鼠标 ${MOUSE_BUTTON_SHORT_LABELS[trigger.button]}`;
  return hotkeyComboLabel(trigger);
}

export function triggerHintLabel(hint: TriggerHint | null | undefined): string {
  if (!hint || !hint.mouseButton) return "XMBC 文本（导入后自选触发键）";
  const ev =
    hint.event === "pressed" ? "按下" : hint.event === "released" ? "松开" : "触发";
  return `鼠标 ${mouseButtonLabel(hint.mouseButton)} ${ev}`;
}

export const IR_NODE_TYPE_LABELS: Record<IrNode["type"], string> = {
  sequence: "顺序容器",
  key_down: "键盘按下",
  key_up: "键盘松开",
  key_tap: "键盘点击",
  type_text: "文本输入",
  mouse_down: "鼠标按下",
  mouse_up: "鼠标松开",
  mouse_click: "鼠标点击",
  mouse_move_relative: "相对移动",
  mouse_move_absolute: "绝对移动",
  mouse_wheel_vertical: "垂直滚轮",
  mouse_wheel_horizontal: "水平滚轮",
  delay_ms: "固定延迟",
  random_delay_ms: "随机延迟",
  repeat_times: "有限循环",
  launch_app: "启动外部程序",
  release_modifiers: "释放修饰键",
};

export const LAUNCH_STYLE_LABELS: Record<LaunchStyle, string> = {
  normal: "普通窗口",
  hidden: "隐藏窗口",
  maximized: "最大化",
  minimized: "最小化",
  noActivate: "不激活窗口",
};

/**
 * 人类可读步骤描述。隐私约束：type_text 绝不输出原始明文，只显示“输入文本（N 字符）”。
 */
export function irNodeLabel(node: IrNode): string {
  switch (node.type) {
    case "sequence":
      return `顺序步骤组（包含 ${node.steps.length} 个子步骤）`;
    case "key_down":
      return `键盘按下 ${keyRefLabel(node.key)}`;
    case "key_up":
      return `键盘松开 ${keyRefLabel(node.key)}`;
    case "key_tap":
      return `键盘点击 ${keyRefLabel(node.key)}（保持 ${node.holdMs ?? 10} ms）`;
    case "type_text":
      return `输入文本（${Array.from(node.text).length} 字符）`;
    case "mouse_down":
      return `鼠标${MOUSE_BUTTON_SHORT_LABELS[node.button]}按下`;
    case "mouse_up":
      return `鼠标${MOUSE_BUTTON_SHORT_LABELS[node.button]}松开`;
    case "mouse_click":
      return `鼠标${MOUSE_BUTTON_SHORT_LABELS[node.button]}单击（保持 ${node.holdMs ?? 10} ms）`;
    case "mouse_move_relative":
      return `鼠标相对移动（Δx=${node.dx}, Δy=${node.dy}）`;
    case "mouse_move_absolute":
      return `鼠标移动到绝对坐标（${node.x}, ${node.y}，${
        node.space === "gHubNormalized65535" ? "G HUB 归一化" : "桌面像素"
      }）`;
    case "mouse_wheel_vertical":
      return `垂直滚轮${node.clicks >= 0 ? "向上" : "向下"} ${Math.abs(node.clicks)} 格`;
    case "mouse_wheel_horizontal":
      return `水平滚轮${node.clicks >= 0 ? "向右" : "向左"} ${Math.abs(node.clicks)} 格`;
    case "delay_ms":
      return `等待 ${node.ms} ms`;
    case "random_delay_ms":
      return `随机等待 ${node.minMs}～${node.maxMs} ms`;
    case "repeat_times":
      return `有限循环 × ${node.count}`;
    case "launch_app":
      return `启动外部程序 ${node.path}（${LAUNCH_STYLE_LABELS[node.style]}；高风险，需显式授权）`;
    case "release_modifiers":
      return "释放本任务持有的 Ctrl/Alt/Shift/Win 修饰键";
  }
}

export function inputActionLabel(action: InputAction): string {
  switch (action.type) {
    case "key_down":
      return `键盘按下 ${keyRefLabel(action.key)}`;
    case "key_up":
      return `键盘松开 ${keyRefLabel(action.key)}`;
    case "mouse_down":
      return `鼠标${MOUSE_BUTTON_SHORT_LABELS[action.button]}按下`;
    case "mouse_up":
      return `鼠标${MOUSE_BUTTON_SHORT_LABELS[action.button]}松开`;
    case "mouse_move_relative":
      return `鼠标相对移动（${action.dx}, ${action.dy}）`;
    case "mouse_move_absolute":
      return `鼠标绝对移动到（${action.x}, ${action.y}）`;
    case "mouse_wheel_vertical":
      return `垂直滚轮 ${action.clicks} 格`;
    case "mouse_wheel_horizontal":
      return `水平滚轮 ${action.clicks} 格`;
    case "type_char":
      return "Unicode 文本输入（字符内容已脱敏）";
  }
}

export function hookStatusInfo(status: HookStatus | undefined): {
  label: string;
  type: "success" | "warning" | "error" | "info";
} {
  switch (status) {
    case "normal":
      return { label: "钩子正常", type: "success" };
    case "permissionLimited":
      return { label: "权限受限", type: "warning" };
    case "reconnecting":
      return { label: "已断开重连中", type: "warning" };
    case "failed":
      return { label: "钩子异常", type: "error" };
    default:
      return { label: "状态获取中", type: "info" };
  }
}

export function severityLabel(severity: Severity): string {
  if (severity === "error") return "错误";
  if (severity === "warning") return "警告";
  return "提示";
}

export function severityTagType(severity: Severity): "error" | "warning" | "info" {
  if (severity === "error") return "error";
  if (severity === "warning") return "warning";
  return "info";
}

export function logLevelLabel(level: LogLevel): string {
  switch (level) {
    case "error":
      return "错误";
    case "warning":
      return "警告";
    case "info":
      return "信息";
    case "debug":
      return "调试";
  }
}

export function logLevelTagType(level: LogLevel): "error" | "warning" | "info" | "default" {
  if (level === "error") return "error";
  if (level === "warning") return "warning";
  if (level === "info") return "info";
  return "default";
}

export function formatDateTime(iso: string | null | undefined): string {
  if (!iso) return "-";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString("zh-CN", { hour12: false });
}

export function formatTimeOnly(iso: string | null | undefined): string {
  if (!iso) return "-";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const ss = String(d.getSeconds()).padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}

export function formatDurationMs(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "0 ms";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(2)} 秒`;
  const totalSec = Math.floor(ms / 1000);
  const m = Math.floor(totalSec / 60);
  const s = totalSec % 60;
  return `${m} 分 ${s} 秒`;
}

export function validateMacroName(name: string): string | null {
  const trimmed = name.trim();
  if (!trimmed) return "宏名称不能为空";
  if (trimmed.length > 128) return "宏名称长度不能超过 128 个字符";
  return null;
}
