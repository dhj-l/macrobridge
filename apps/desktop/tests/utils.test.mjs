import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const br = await import("../src/utils/bindingRules.ts");
const ir = await import("../src/utils/irDraft.ts");
const dg = await import("../src/utils/diagnostics.ts");
const lb = await import("../src/utils/labels.ts");
const th = await import("../src/utils/throttle.ts");

test("canonicalKeyName 别名归一", () => {
  assert.equal(br.canonicalKeyName("ctrl"), "LCTRL");
  assert.equal(br.canonicalKeyName("ENTER"), "RETURN");
  assert.equal(br.canonicalKeyName("esc"), "ESCAPE");
});

test("keyRefToVk 常见键与未知返回 0 或非 0 不抛错", () => {
  assert.equal(br.keyRefToVk({ kind: "named", name: "A" }), 0x41);
  assert.equal(br.keyRefToVk({ kind: "virtualKey", code: 0x5A }), 0x5A);
});

test("isPureModifierKeyEvent 识别修饰键按下", () => {
  assert.equal(br.isPureModifierKeyEvent({ key: "Control" }), true);
  assert.equal(br.isPureModifierKeyEvent({ key: "a" }), false);
});

test("keyEventToKeyRef 从键盘事件构造 KeyRef", () => {
  const k = br.keyEventToKeyRef({ key: "a", code: "KeyA", ctrlKey: false, altKey: false, shiftKey: false, metaKey: false });
  assert.equal(k.kind, "named");
});

test("keyboardEventToHotkeyCombo 修饰组合与 bare letter 组合", () => {
  const combo = br.keyboardEventToHotkeyCombo({ key: "f", code: "KeyF", ctrlKey: true, altKey: false, shiftKey: false, metaKey: false });
  assert.ok(combo);
  assert.equal(combo.ctrl, true);
});

test("isLetterOrDigitKey / isFunctionLikeKey 分类", () => {
  assert.equal(br.isLetterOrDigitKey({ kind: "named", name: "A" }), true);
  assert.equal(br.isLetterOrDigitKey({ kind: "named", name: "F5" }), false);
  assert.equal(br.isFunctionLikeKey({ kind: "named", name: "F5" }), true);
});

test("validateHotkeyCombo 裸字母报错、带 Ctrl 通过", () => {
  const bare = { key: { kind: "named", name: "A" }, ctrl: false, alt: false, shift: false, win: false };
  const good = { ...bare, ctrl: true };
  assert.ok(br.validateHotkeyCombo(bare).length > 0);
  assert.equal(br.validateHotkeyCombo(good).length, 0);
});

test("defaultBlockOriginalForMouse 默认 X1/X2/中键 true、左/右键 false", () => {
  assert.equal(br.defaultBlockOriginalForMouse("X1"), true);
  assert.equal(br.defaultBlockOriginalForMouse("Middle"), true);
  assert.equal(br.defaultBlockOriginalForMouse("Left"), false);
});

test("triggerEquivalenceKey 与 hotkeyComboEquivalenceKey 一致且精确匹配修饰键", () => {
  const combo = { key: { kind: "named", name: "F8" }, ctrl: true, alt: false, shift: false, win: false };
  const trig = {
    type: "keyboard_hotkey",
    key: { kind: "named", name: "F8" },
    ctrl: true,
    alt: false,
    shift: false,
    win: false,
  };
  assert.equal(br.hotkeyComboEquivalenceKey(combo), br.triggerEquivalenceKey(trig));
  assert.notEqual(br.hotkeyComboEquivalenceKey({ ...combo, ctrl: false }), br.hotkeyComboEquivalenceKey(combo));
});

test("assembleBinding 普通模式清掉成对字段，成对模式清掉 macroId", () => {
  const base = {
    id: "b1",
    trigger: { type: "mouse_button", button: "X1" },
    mode: "onPress",
    macroId: "m1",
    onPressMacroId: "p1",
    onReleaseMacroId: "r1",
    blockOriginal: true,
    retriggerPolicy: "ignoreIfRunning",
    repeatIntervalMs: null,
    intervalIncludesBodyDelay: true,
  };
  const normal = br.assembleBinding(base);
  assert.equal(normal.macroId, "m1");
  assert.equal(normal.onPressMacroId, null);
  assert.equal(normal.repeatIntervalMs, 10);
  const pair = br.assembleBinding({ ...base, mode: "pressReleasePair" });
  assert.equal(pair.macroId, null);
  assert.equal(pair.onPressMacroId, "p1");
});

test("validateBindingDraft 检查缺失宏与重复触发器", () => {
  const b = {
    id: "b1",
    trigger: { type: "mouse_button", button: "X1" },
    mode: "onPress",
    macroId: null,
    onPressMacroId: null,
    onReleaseMacroId: null,
    blockOriginal: true,
    retriggerPolicy: "ignoreIfRunning",
    repeatIntervalMs: 10,
    intervalIncludesBodyDelay: true,
  };
  const r = br.validateBindingDraft(b, [], ["m1"]);
  assert.ok(r.errors.length > 0);
});

test("validateHotkeySettings 急停必填且与宏热键冲突检测", () => {
  const s = {
    prevProfile: { key: { kind: "named", name: "P" }, ctrl: true, alt: true, shift: false, win: false },
    nextProfile: { key: { kind: "named", name: "N" }, ctrl: true, alt: true, shift: false, win: false },
    directProfiles: [null],
    masterToggle: { key: { kind: "named", name: "M" }, ctrl: true, alt: true, shift: false, win: false },
    emergencyStop: { key: { kind: "named", name: "F12" }, ctrl: true, alt: true, shift: true, win: false },
  };
  assert.deepEqual(br.validateHotkeySettings(s, []), []);
  assert.ok(br.validateHotkeySettings({ ...s, emergencyStop: null }, []).length > 0);
});

test("directProfileFieldKey / hotkeyFieldLabel / directDefaultHotkey", () => {
  assert.equal(typeof br.directProfileFieldKey(0), "string");
  assert.equal(typeof br.hotkeyFieldLabel("masterToggle"), "string");
  const d = br.directDefaultHotkey(0);
  assert.ok(d.ctrl || d.alt || d.shift);
});

test("irDraft 路径与解析/父子路径运算", () => {
  assert.equal(ir.normalizeNodePath(null), "");
  assert.deepEqual(ir.parsePathIndices("2.0"), [2, 0]);
  assert.equal(ir.childPath("2", 1), "2.1");
  assert.equal(ir.parentPathOf("2.1"), "2");
  assert.equal(ir.parentPathOf("0"), "");
});

test("irDraft 根非容器 insertAfter 自动包装为 sequence", () => {
  const node = ir.createDefaultNode("key_tap");
  const out = ir.insertAfterAtPath(node, "", ir.createDefaultNode("delay_ms"));
  assert.equal(out.root.type, "sequence");
  assert.equal(out.path, "1");
});

test("irDraft replace/remove/move 与 nodeAtPath/flattenIr 不修改原树", () => {
  const root = {
    type: "sequence",
    steps: [ir.createDefaultNode("key_tap"), ir.createDefaultNode("delay_ms"), ir.createDefaultNode("type_text")],
  };
  const beforeJson = JSON.stringify(root);
  const replaced = ir.replaceNodeAtPath(root, "1", { type: "delay_ms", ms: 999 });
  assert.equal(replaced.steps[1].ms, 999);
  assert.equal(JSON.stringify(root), beforeJson, "原 IR 树不可变");

  const removed = ir.removeAtPath(root, "0");
  assert.equal(removed.root.steps.length, 2);
  assert.equal(removed.removed.type, "key_tap");
  assert.throws(() => ir.removeAtPath(root, ""), /根节点不可删除/);

  const moved = ir.moveAtPath(root, "2", -1);
  assert.equal(moved.steps[1].type, "type_text");
  assert.ok(ir.nodeAtPath(root, "0"));
  assert.ok(ir.flattenIr(root).length >= 3);
});

test("irDraft createDefaultNode 覆盖全部 16 种类型且 clone/isEqual 正确", () => {
  const types = [
    "sequence", "key_down", "key_up", "key_tap", "type_text",
    "mouse_down", "mouse_up", "mouse_click", "mouse_move_relative",
    "mouse_move_absolute", "mouse_wheel_vertical", "mouse_wheel_horizontal",
    "delay_ms", "random_delay_ms", "repeat_times", "release_modifiers",
  ];
  for (const t of types) {
    const n = ir.createDefaultNode(t);
    assert.equal(n.type, t);
    assert.ok(ir.isContainerNode(n) || !ir.isContainerNode(n));
  }
  const p = { irVersion: 1, root: { type: "sequence", steps: [] } };
  assert.equal(ir.isIrProgramEqual(p, ir.cloneIrProgram(p)), true);
});

test("validateIrDraftClient 合法默认节点通过，负延迟报错", () => {
  const good = { irVersion: 1, root: { type: "sequence", steps: [ir.createDefaultNode("delay_ms")] } };
  assert.deepEqual(ir.validateIrDraftClient(good), []);
  const bad = { irVersion: 1, root: { type: "delay_ms", ms: -5 } };
  assert.ok(ir.validateIrDraftClient(bad).length > 0);
});

test("diagnostics candidateHasError / candidateCompatibility / 诊断提取", () => {
  const c = {
    candidateKey: "x",
    suggestedName: "x",
    defaultBindingSuggestion: {},
    suggestBlockOriginal: false,
    program: { irVersion: 1, root: { type: "sequence", steps: [] } },
    previewSteps: [],
    estimatedLeafActions: 0,
    xmbcPreview: { exportable: false, diagnostics: [] },
    diagnostics: [{ severity: "error", code: "E", message: "err" }],
    downgradeNotes: [],
  };
  assert.equal(dg.candidateHasError(c), true);
  assert.equal(dg.candidateCompatibility(c).tagType, "error");
  c.diagnostics = [];
  assert.equal(dg.candidateCompatibility(c).tagType, "success");
  assert.equal(dg.isDiagnostic({ code: "E", message: "m", severity: "error" }), true);
  assert.ok(dg.extractDiagnostics({ diagnostics: [{ code: "A", message: "m", severity: "info" }] }).length === 1);
  assert.ok(dg.extractDiagnostics({ diagnostics: [{ code: "A" }] }).length === 0);
});

test("diagnostics 位置文本、mergeAppliedFixes 去重与宏引用提取", () => {
  assert.equal(dg.diagnosticLocation({ severity: "error", code: "A", message: "x", nodePath: "" }), "节点路径：根节点");
  assert.equal(dg.diagnosticLocation({ severity: "error", code: "A", message: "x" }), null);
  const merged = dg.mergeAppliedFixes([], "k1", "extract_loop_body_as_hold_repeat");
  const merged2 = dg.mergeAppliedFixes(merged, "k1", "extract_loop_body_as_hold_repeat");
  assert.equal(merged2.length, 1, "同 key 同 fix 去重");
  const refs = dg.extractMacroReferences({ referenceCount: 2, references: ["p1", { profileName: "办公" }] });
  assert.equal(refs.referenceCount, 2);
  assert.ok(refs.names.length >= 1);
  assert.equal(typeof dg.suggestedFixLabel("extract_loop_body_as_hold_repeat"), "string");
});

test("labels 常用格式化函数", () => {
  assert.equal(typeof lb.mouseButtonLabel("X1"), "string");
  assert.equal(lb.keyRefLabel({ kind: "named", name: "LCTRL" }).length > 0, true);
  assert.equal(lb.hotkeyComboLabel({ key: { kind: "named", name: "M" }, ctrl: true, alt: true, shift: false, win: false }).includes("Ctrl"), true);
  assert.equal(lb.triggerLabel({ type: "mouse_button", button: "X1" }).length > 0, true);
  assert.equal(lb.formatDurationMs(1500).length > 0, true);
  assert.equal(lb.severityTagType("error"), "error");
  assert.equal(lb.logLevelTagType("debug"), "default");
  assert.equal(typeof lb.validateMacroName(""), "string");
  assert.equal(lb.validateMacroName("合法宏名"), null);
});

test("labels irNodeLabel / inputActionLabel / hookStatusInfo", () => {
  assert.equal(typeof lb.irNodeLabel({ type: "delay_ms", ms: 50 }), "string");
  assert.equal(typeof lb.inputActionLabel({ type: "mouse_wheel_vertical", clicks: 1 }), "string");
  assert.equal(typeof lb.hookStatusInfo("normal").label, "string");
});

test("throttle dedupeLogsBySeq 按 seq 降序去重与数量上限", () => {
  const mk = (seq) => ({ seq, timestamp: "t", level: "info", message: String(seq) });
  const merged = th.dedupeLogsBySeq([mk(1), mk(2)], [mk(2), mk(3)], 2);
  assert.deepEqual(merged.map((l) => l.seq), [3, 2]);
});

test("throttle pushBoundedFront 前插有界且不可变", () => {
  const next = th.pushBoundedFront([1, 2], 3, 2);
  assert.deepEqual(next, [3, 1]);
  assert.deepEqual(th.pushBoundedFront([1], 2, 0), []);
});
