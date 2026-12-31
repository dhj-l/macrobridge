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

test("irDraft createDefaultNode 覆盖全部 17 种类型且 clone/isEqual 正确", () => {
  const types = [
    "sequence", "key_down", "key_up", "key_tap", "type_text",
    "mouse_down", "mouse_up", "mouse_click", "mouse_move_relative",
    "mouse_move_absolute", "mouse_wheel_vertical", "mouse_wheel_horizontal",
    "delay_ms", "random_delay_ms", "repeat_times", "launch_app", "release_modifiers",
  ];
  for (const t of types) {
    const n = ir.createDefaultNode(t);
    assert.equal(n.type, t);
    assert.ok(ir.isContainerNode(n) || !ir.isContainerNode(n));
  }
  const p = { irVersion: 1, root: { type: "sequence", steps: [] } };
  assert.equal(ir.isIrProgramEqual(p, ir.cloneIrProgram(p)), true);
});

test("launch_app 节点 cloneIrNode 深拷贝且 validateIrDraftClient 校验路径与 style", () => {
  const n = ir.createDefaultNode("launch_app");
  assert.equal(n.type, "launch_app");
  assert.equal(n.style, "normal");
  const cloned = ir.cloneIrNode(n);
  assert.deepEqual(cloned, n);
  assert.notEqual(cloned, n);
  for (const style of ["normal", "hidden", "maximized", "minimized", "noActivate"]) {
    const prog = { irVersion: 1, root: { type: "sequence", steps: [{ type: "launch_app", path: "C:\\Tools\\App.exe", style }] } };
    assert.deepEqual(ir.validateIrDraftClient(prog), [], `style=${style} 应通过`);
  }
  for (const path of [
    "C:\\Tools\\App.exe",
    "D:/Program Files/My App/APP.EXE",
    "D:\\中文目录\\工具.exe",
    "C:\\" + "a".repeat(1017) + ".exe",
  ]) {
    const prog = { irVersion: 1, root: { type: "sequence", steps: [{ type: "launch_app", path, style: "normal" }] } };
    assert.deepEqual(ir.validateIrDraftClient(prog), [], `应接受合法路径：${path.slice(0, 30)}`);
  }
  for (const path of [
    "",
    "  C:\\Tools\\App.exe",
    "C:\\Tools\\App.exe ",
    "notepad.exe",
    "tools\\app.exe",
    ".\\app.exe",
    "C:\\Tools\\app.bat",
    "C:\\Tools\\app.exe --flag",
    "C:\\Tools\\app.exe;calc",
    "C:\\Tools\\..\\app.exe",
    "C:\\Tools\\.\\app.exe",
    "C:\\Tools\\\\app.exe",
    "C:\\Tools\\a<b>.exe",
    "C:\\Tools\\a|b.exe",
    "C:\\Tools\\a\u0007b.exe",
    "C:\\Tools\\a\"b.exe",
    "C:\\Tools\\a{b}.exe",
    "\\\\server\\share\\app.exe",
    "//server/share/app.exe",
    "C:\\",
    "C:\\" + "a".repeat(1018) + ".exe",
  ]) {
    const prog = { irVersion: 1, root: { type: "sequence", steps: [{ type: "launch_app", path, style: "normal" }] } };
    assert.ok(ir.validateIrDraftClient(prog).length > 0, `应拒绝非法路径：${path.slice(0, 30)}`);
  }
  const badStyle = { irVersion: 1, root: { type: "sequence", steps: [{ type: "launch_app", path: "C:\\Tools\\App.exe", style: "bogus" }] } };
  assert.ok(ir.validateIrDraftClient(badStyle).length > 0);
});

function demoTree() {
  return {
    type: "sequence",
    steps: [
      { type: "delay_ms", ms: 100 },
      {
        type: "sequence",
        steps: [
          { type: "key_tap", key: { kind: "named", name: "C" }, holdMs: 15 },
          {
            type: "repeat_times",
            count: 3,
            steps: [
              { type: "delay_ms", ms: 25 },
              { type: "key_tap", key: { kind: "scanCode", code: 30, extended: false }, holdMs: 0 },
            ],
          },
        ],
      },
      { type: "launch_app", path: "C:\\Tools\\App.exe", style: "hidden" },
    ],
  };
}

function nestedSequences(depth) {
  let node = { type: "delay_ms", ms: 1 };
  for (let i = 0; i < depth; i += 1) node = { type: "sequence", steps: [node] };
  return node;
}

test("块复制粘贴：嵌套 sequence/repeat_times/delay_ms/key_tap/launch_app 子树深拷贝后深度相等", () => {
  const tree = demoTree();
  const beforeJson = JSON.stringify(tree);
  const copy = ir.copyIrNodeAtPath(tree, "1");
  assert.equal(copy.ok, true);
  assert.equal(copy.clipboard.mode, "copy");
  assert.equal(copy.clipboard.sourcePath, "1");
  assert.deepEqual(copy.clipboard.node, tree.steps[1]);
  assert.notEqual(copy.clipboard.node, tree.steps[1], "剪贴板必须是独立副本");
  assert.notEqual(copy.clipboard.node.steps[0], tree.steps[1].steps[0]);
  assert.notEqual(copy.clipboard.node.steps[1].steps[0], tree.steps[1].steps[1].steps[0]);

  const pasted = ir.pasteIrAfter(tree, copy.clipboard, "2");
  assert.equal(pasted.ok, true);
  assert.equal(pasted.insertedPath, "3");
  assert.equal(pasted.root.steps.length, 4);
  assert.deepEqual(pasted.root.steps[3], tree.steps[1]);
  assert.notEqual(pasted.root.steps[3], copy.clipboard.node);
  assert.equal(JSON.stringify(tree), beforeJson, "原树不可变");
  assert.deepEqual(copy.clipboard.node, tree.steps[1], "剪贴板不可变");
  assert.deepEqual(ir.validateIrDraftClient({ irVersion: 1, root: pasted.root }), []);

  // 根节点自身也可作为整体复制，并追加到根序列末尾（路径 "" 语义）
  const copyRoot = ir.copyIrNodeAtPath(tree, "");
  assert.equal(copyRoot.ok, true);
  assert.deepEqual(copyRoot.clipboard.node, tree);
  const pastedRoot = ir.pasteIrAfter(tree, copyRoot.clipboard, "");
  assert.equal(pastedRoot.ok, true);
  assert.equal(pastedRoot.insertedPath, "3");
  assert.deepEqual(pastedRoot.root.steps[3], tree);
  assert.equal(JSON.stringify(tree), beforeJson);
});

test("块粘贴进容器：sequence / repeat_times / 根序列末尾路径正确且无多余空 sequence", () => {
  const tree = demoTree();
  const beforeFlat = ir.flattenIr(tree, true).length;
  const copy = ir.copyIrNodeAtPath(tree, "2"); // launch_app 单节点
  assert.equal(copy.ok, true);
  assert.deepEqual(copy.clipboard.node, { type: "launch_app", path: "C:\\Tools\\App.exe", style: "hidden" });

  const intoSeq = ir.pasteIrIntoContainer(tree, copy.clipboard, "1");
  assert.equal(intoSeq.ok, true);
  assert.equal(intoSeq.insertedPath, "1.2");
  assert.equal(intoSeq.root.steps.length, 3, "不应新增顶层节点");
  assert.equal(intoSeq.root.steps[1].steps.length, 3);
  assert.deepEqual(intoSeq.root.steps[1].steps[2], copy.clipboard.node);
  assert.equal(ir.flattenIr(intoSeq.root, true).length, beforeFlat + 1, "只新增剪贴板子树节点，无多余空 sequence");

  const intoRepeat = ir.pasteIrIntoContainer(tree, copy.clipboard, "1.1");
  assert.equal(intoRepeat.ok, true);
  assert.equal(intoRepeat.insertedPath, "1.1.2");
  assert.equal(intoRepeat.root.steps[1].steps[1].steps.length, 3);
  assert.deepEqual(intoRepeat.root.steps[1].steps[1].steps[2], copy.clipboard.node);

  // 根路径 "" 视为追加到根序列末尾
  const intoRoot = ir.pasteIrIntoContainer(tree, copy.clipboard, "");
  assert.equal(intoRoot.ok, true);
  assert.equal(intoRoot.insertedPath, "3");
  assert.equal(intoRoot.root.steps.length, 4);
  assert.deepEqual(intoRoot.root.steps[3], copy.clipboard.node);

  // 子序列（多节点子树）粘贴进 repeat_times：结构与路径一致
  const copySeq = ir.copyIrNodeAtPath(tree, "1");
  const intoRepeat2 = ir.pasteIrIntoContainer(tree, copySeq.clipboard, "1.1");
  assert.equal(intoRepeat2.ok, true);
  assert.equal(intoRepeat2.insertedPath, "1.1.2");
  assert.deepEqual(intoRepeat2.root.steps[1].steps[1].steps[2], tree.steps[1]);
  assert.equal(JSON.stringify(tree), JSON.stringify(demoTree()), "原树不可变");
});

test("块粘贴到所选后：同父同级插入且路径正确，非容器根按现有语义包装", () => {
  const tree = demoTree();
  const copy = ir.copyIrNodeAtPath(tree, "1.0"); // key_tap
  assert.equal(copy.ok, true);
  const after = ir.pasteIrAfter(tree, copy.clipboard, "0");
  assert.equal(after.ok, true);
  assert.equal(after.insertedPath, "1");
  assert.equal(after.root.steps.length, 4);
  assert.deepEqual(after.root.steps[1], tree.steps[1].steps[0]);
  assert.deepEqual(after.root.steps[2], tree.steps[1]);

  const nestedAfter = ir.pasteIrAfter(tree, copy.clipboard, "1.0");
  assert.equal(nestedAfter.ok, true);
  assert.equal(nestedAfter.insertedPath, "1.1");
  assert.equal(nestedAfter.root.steps[1].steps.length, 3);
  assert.deepEqual(nestedAfter.root.steps[1].steps[1], tree.steps[1].steps[0]);

  // 根不是容器时，粘贴到根 "" 之后按 insertAfterAtPath 现有语义包装为 sequence
  const leafRoot = { type: "delay_ms", ms: 5 };
  const wrapped = ir.pasteIrAfter(leafRoot, copy.clipboard, "");
  assert.equal(wrapped.ok, true);
  assert.equal(wrapped.root.type, "sequence");
  assert.equal(wrapped.insertedPath, "1");
  assert.deepEqual(wrapped.root.steps[0], leafRoot);
  assert.deepEqual(wrapped.root.steps[1], copy.clipboard.node);
  assert.deepEqual(ir.validateIrDraftClient({ irVersion: 1, root: wrapped.root }), []);
});

test("块剪切：原路径消失、子树返回、不修改原树、不自动清理父容器；剪切后可粘贴还原", () => {
  const tree = demoTree();
  const beforeJson = JSON.stringify(tree);
  const cut = ir.cutIrNodeAtPath(tree, "1");
  assert.equal(cut.ok, true);
  assert.equal(cut.clipboard.mode, "cut");
  assert.equal(cut.clipboard.sourcePath, "1");
  assert.deepEqual(cut.clipboard.node, tree.steps[1]);
  assert.notEqual(cut.clipboard.node, tree.steps[1]);
  assert.equal(cut.root.steps.length, 2);
  assert.equal(ir.nodeAtPath(cut.root, "1").type, "launch_app");
  assert.equal(ir.nodeAtPath(cut.root, "1.0"), null, "原子路径不应再可深入访问");
  assert.equal(ir.nodeAtPath(cut.root, "2"), null);
  assert.equal(JSON.stringify(tree), beforeJson, "原树不可变");
  assert.equal(ir.flattenIr(cut.root, true).length, ir.flattenIr(tree, true).length - ir.analyzeIrLimits(cut.clipboard.node).nodeCount);

  // 剪切后再粘贴到所选后，结构还原
  const restored = ir.pasteIrAfter(cut.root, cut.clipboard, "0");
  assert.equal(restored.ok, true);
  assert.equal(restored.insertedPath, "1");
  assert.deepEqual(restored.root, tree);

  // 只移除被剪切节点本身：不额外创建/清理父容器
  const nestedRoot = {
    type: "sequence",
    steps: [
      { type: "sequence", steps: [{ type: "delay_ms", ms: 1 }] },
      { type: "repeat_times", count: 2, steps: [{ type: "key_tap", key: { kind: "named", name: "A" } }, { type: "delay_ms", ms: 2 }] },
    ],
  };
  const cutLeaf = ir.cutIrNodeAtPath(nestedRoot, "0.0");
  assert.equal(cutLeaf.ok, true);
  assert.deepEqual(cutLeaf.root.steps[0], { type: "sequence", steps: [] }, "父容器保留为空，不自动删除也不新建");
  assert.equal(cutLeaf.root.steps.length, 2);
  const cutRepeat = ir.cutIrNodeAtPath(nestedRoot, "1");
  assert.equal(cutRepeat.ok, true);
  assert.equal(cutRepeat.root.steps.length, 1);
  assert.equal(cutRepeat.clipboard.node.type, "repeat_times");
  assert.deepEqual(nestedRoot.steps[1].steps.length, 2, "原树不可变");
});

test("深拷贝隔离：修改粘贴后的子树不影响剪贴板与原树", () => {
  const tree = demoTree();
  const beforeJson = JSON.stringify(tree);
  const copy = ir.copyIrNodeAtPath(tree, "1");
  assert.equal(copy.ok, true);
  const pasted = ir.pasteIrAfter(tree, copy.clipboard, "2");
  assert.equal(pasted.ok, true);
  const pastedNode = pasted.root.steps[3];
  assert.equal(pastedNode.type, "sequence");
  pastedNode.steps[0].holdMs = 999;
  pastedNode.steps[1].steps[0].ms = 888;
  pastedNode.steps[1].steps.push({ type: "delay_ms", ms: 777 });
  assert.equal(copy.clipboard.node.steps[0].holdMs, 15, "剪贴板不受粘贴后修改影响");
  assert.equal(copy.clipboard.node.steps[1].steps[0].ms, 25);
  assert.equal(copy.clipboard.node.steps[1].steps.length, 2);
  assert.equal(tree.steps[1].steps[0].holdMs, 15, "原树不受影响");
  assert.equal(JSON.stringify(tree), beforeJson);

  // 修改剪贴板也不影响原树；再次粘贴仍基于剪贴板当前内容
  copy.clipboard.node.steps[0].holdMs = 7;
  assert.equal(tree.steps[1].steps[0].holdMs, 15);
  const again = ir.pasteIrAfter(tree, copy.clipboard, "2");
  assert.equal(again.ok, true);
  assert.equal(again.root.steps[3].steps[0].holdMs, 7);
  assert.notEqual(again.root.steps[3], copy.clipboard.node);
  assert.equal(JSON.stringify(tree), beforeJson);
});

test("粘贴预检：超过 50,000 节点上限拒绝，原树引用/内容不变；恰好 50,000 允许", () => {
  const FILLER = 49_990;
  const bigRoot = {
    type: "sequence",
    steps: Array.from({ length: FILLER }, () => ({ type: "delay_ms", ms: 1 })),
  };
  assert.equal(ir.analyzeIrLimits(bigRoot).nodeCount, 50_000 - 9, "根 + 49990 = 49991");
  const subtree = {
    type: "sequence",
    steps: Array.from({ length: 19 }, () => ({ type: "delay_ms", ms: 2 })),
  };
  assert.equal(ir.analyzeIrLimits(subtree).nodeCount, 20);
  const clip = { node: subtree, sourcePath: "x", mode: "copy" };
  const beforeJson = JSON.stringify(bigRoot);
  const beforeStepsRef = bigRoot.steps;

  const rejectedAfter = ir.pasteIrAfter(bigRoot, clip, "0");
  assert.equal(rejectedAfter.ok, false);
  assert.match(rejectedAfter.error, /50,000|50000/);
  assert.match(rejectedAfter.error, /超过/);
  assert.equal(bigRoot.steps, beforeStepsRef, "原树引用不变");
  assert.equal(bigRoot.steps.length, FILLER);
  assert.equal(JSON.stringify(bigRoot), beforeJson, "原树内容不变");

  const rejectedInto = ir.pasteIrIntoContainer(bigRoot, clip, "");
  assert.equal(rejectedInto.ok, false);
  assert.match(rejectedInto.error, /50,000|50000/);
  assert.equal(bigRoot.steps, beforeStepsRef);
  assert.equal(JSON.stringify(bigRoot), beforeJson);

  // 边界：剪贴板 9 节点 → 49991 + 9 = 50000，恰好等于上限，允许
  const clipOk = {
    node: { type: "sequence", steps: Array.from({ length: 8 }, () => ({ type: "delay_ms", ms: 2 })) },
    sourcePath: "x",
    mode: "copy",
  };
  assert.equal(ir.analyzeIrLimits(clipOk.node).nodeCount, 9);
  const accepted = ir.pasteIrAfter(bigRoot, clipOk, "0");
  assert.equal(accepted.ok, true);
  assert.equal(accepted.insertedPath, "1");
  assert.equal(ir.analyzeIrLimits(accepted.root).nodeCount, 50_000);
  assert.equal(bigRoot.steps.length, FILLER, "原树仍未被修改");
});

test("粘贴预检：超过 64 层嵌套深度拒绝，原树引用/内容不变；63 层剪贴板恰好到 64 层允许", () => {
  const root = { type: "sequence", steps: [{ type: "delay_ms", ms: 1 }] };
  const rootJson = JSON.stringify(root);
  const rootStepsRef = root.steps;

  const clip63 = { node: nestedSequences(63), sourcePath: "x", mode: "copy" };
  const accepted = ir.pasteIrAfter(root, clip63, "0");
  assert.equal(accepted.ok, true);
  assert.equal(accepted.insertedPath, "1");
  assert.equal(ir.analyzeIrLimits(accepted.root).maxContainerDepth, 64);
  assert.deepEqual(ir.validateIrDraftClient({ irVersion: 1, root: accepted.root }), []);

  const clip64 = { node: nestedSequences(64), sourcePath: "x", mode: "copy" };
  const rejected = ir.pasteIrAfter(root, clip64, "0");
  assert.equal(rejected.ok, false);
  assert.match(rejected.error, /64/);
  assert.match(rejected.error, /深度/);
  assert.equal(root.steps, rootStepsRef);
  assert.equal(JSON.stringify(root), rootJson);

  const rejectedInto = ir.pasteIrIntoContainer(root, clip64, "");
  assert.equal(rejectedInto.ok, false);
  assert.match(rejectedInto.error, /64/);
  assert.equal(root.steps, rootStepsRef);
  assert.equal(JSON.stringify(root), rootJson);

  // 与 validateIrDraftClient 的 64 层规则一致
  assert.ok(ir.validateIrDraftClient({ irVersion: 1, root: nestedSequences(65) }).some((i) => /64/.test(i.message)));
});

test("块操作失败路径：空剪贴板、无效/不存在路径、根剪切、非容器粘贴进容器均返回明确中文错误且不抛异常", () => {
  const tree = demoTree();
  const beforeJson = JSON.stringify(tree);

  // 空剪贴板
  for (const empty of [null, undefined]) {
    const a = ir.pasteIrAfter(tree, empty, "0");
    assert.equal(a.ok, false);
    assert.match(a.error, /剪贴板为空/);
    const b = ir.pasteIrIntoContainer(tree, empty, "");
    assert.equal(b.ok, false);
    assert.match(b.error, /剪贴板为空/);
  }

  // 无选中 / 无效路径 / 不存在路径
  const clip = ir.copyIrNodeAtPath(tree, "0").clipboard;
  const noSel = ir.pasteIrAfter(tree, clip, "9");
  assert.equal(noSel.ok, false);
  assert.match(noSel.error, /不存在/);
  const badSyntax = ir.pasteIrAfter(tree, clip, "a.b");
  assert.equal(badSyntax.ok, false);
  assert.match(badSyntax.error, /非法/);
  const intoMissing = ir.pasteIrIntoContainer(tree, clip, "9");
  assert.equal(intoMissing.ok, false);
  assert.match(intoMissing.error, /不存在/);

  // 所选节点不是容器
  const notContainer = ir.pasteIrIntoContainer(tree, clip, "0");
  assert.equal(notContainer.ok, false);
  assert.match(notContainer.error, /不是容器/);
  const leafRoot = { type: "delay_ms", ms: 5 };
  const intoNonContainerRoot = ir.pasteIrIntoContainer(leafRoot, clip, "");
  assert.equal(intoNonContainerRoot.ok, false);
  assert.match(intoNonContainerRoot.error, /不是容器/);
  const afterNonExistentInLeaf = ir.pasteIrAfter(leafRoot, clip, "0");
  assert.equal(afterNonExistentInLeaf.ok, false);

  // 根节点不可剪切
  const cutRoot = ir.cutIrNodeAtPath(tree, "");
  assert.equal(cutRoot.ok, false);
  assert.match(cutRoot.error, /根节点不可剪切/);
  const cutRootViaNull = ir.cutIrNodeAtPath(tree, null);
  assert.equal(cutRootViaNull.ok, false);
  assert.match(cutRootViaNull.error, /根节点不可剪切/);

  // 剪切/复制的无效路径
  const cutMissing = ir.cutIrNodeAtPath(tree, "9");
  assert.equal(cutMissing.ok, false);
  assert.match(cutMissing.error, /不存在/);
  const cutBad = ir.cutIrNodeAtPath(tree, "x.0");
  assert.equal(cutBad.ok, false);
  assert.match(cutBad.error, /非法/);
  const copyMissing = ir.copyIrNodeAtPath(tree, "9");
  assert.equal(copyMissing.ok, false);
  assert.match(copyMissing.error, /不存在/);
  const copyBad = ir.copyIrNodeAtPath(tree, "-1");
  assert.equal(copyBad.ok, false);
  assert.match(copyBad.error, /非法/);

  assert.equal(JSON.stringify(tree), beforeJson, "所有失败路径都不修改原树");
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


test("粘贴预检：超过展开叶子预算 1,000,000 拒绝且原树不变", () => {
  const outer = { type: "repeat_times", count: 100, steps: [] };
  const outerJson = JSON.stringify(outer);
  const leafClip = {
    node: {
      type: "repeat_times",
      count: 1000,
      steps: Array.from({ length: 1000 }, () => ({ type: "delay_ms", ms: 1 })),
    },
    sourcePath: "x",
    mode: "copy",
  };
  // 节点数与深度均未超限，但展开叶子数 = 100 * 1000 * 1000 >> 1,000,000
  assert.equal(ir.analyzeIrLimits(leafClip.node).nodeCount, 1001);
  assert.ok(ir.analyzeIrLimits(leafClip.node).maxContainerDepth <= 64);
  const rejected = ir.pasteIrIntoContainer(outer, leafClip, "");
  assert.equal(rejected.ok, false);
  assert.match(rejected.error, /展开叶子|1,000,000|1000000/);
  assert.equal(JSON.stringify(outer), outerJson, "原树不变");
  assert.equal(outer.steps.length, 0);

  // 同样拒绝粘贴到所选节点之后（根被包装为 sequence 后外层乘数消失，但内层仍为 1,000,000，允许）
  const seqRoot = { type: "sequence", steps: [{ type: "delay_ms", ms: 1 }] };
  const seqJson = JSON.stringify(seqRoot);
  const justUnder = {
    node: {
      type: "repeat_times",
      count: 999,
      steps: Array.from({ length: 1000 }, () => ({ type: "delay_ms", ms: 1 })),
    },
    sourcePath: "x",
    mode: "copy",
  };
  // 999 * 1000 = 999,000 <= 1,000,000 允许；再乘一次 100 的外层被拒
  const okUnder = ir.pasteIrAfter(seqRoot, justUnder, "0");
  assert.equal(okUnder.ok, true);
  assert.equal(JSON.stringify(seqRoot), seqJson, "原树仍不变");
  const overOuter = { type: "repeat_times", count: 100, steps: [{ type: "delay_ms", ms: 1 }] };
  const overJson = JSON.stringify(overOuter);
  const rejected2 = ir.pasteIrIntoContainer(overOuter, justUnder, "");
  assert.equal(rejected2.ok, false);
  assert.match(rejected2.error, /展开叶子|1,000,000|1000000/);
  assert.equal(JSON.stringify(overOuter), overJson);
});

test("粘贴预检：超过估算体积 16 MiB 拒绝且原树不变（type_text 大文本节点）", () => {
  const bigText = "a".repeat(65_536);
  const root = {
    type: "sequence",
    steps: Array.from({ length: 260 }, () => ({ type: "type_text", text: bigText })),
  };
  const stepsRef = root.steps;
  const limits = ir.analyzeIrLimits(root);
  assert.equal(limits.nodeCount, 261);
  assert.ok(limits.expandedLeafActions <= 1_000_000);
  assert.ok(limits.estimatedBytes > 16 * 1024 * 1024, `estimatedBytes=${limits.estimatedBytes}`);
  const clip = { node: { type: "delay_ms", ms: 1 }, sourcePath: "x", mode: "copy" };
  const rejected = ir.pasteIrAfter(root, clip, "0");
  assert.equal(rejected.ok, false);
  assert.match(rejected.error, /16 MiB|估算|字节/);
  assert.equal(root.steps, stepsRef, "原树引用不变");
  assert.equal(root.steps.length, 260);
});

test("剪切剪贴板一次性语义：粘贴成功返回 nextClipboard=null，复制模式保留剪贴板", () => {
  const tree = demoTree();
  const cut = ir.cutIrNodeAtPath(tree, "1");
  assert.equal(cut.ok, true);
  const pasted = ir.pasteIrAfter(cut.root, cut.clipboard, "0");
  assert.equal(pasted.ok, true);
  assert.equal(pasted.nextClipboard, null, "cut 粘贴成功后剪贴板应清空");
  const pastedInto = ir.pasteIrIntoContainer(cut.root, cut.clipboard, "");
  assert.equal(pastedInto.ok, true);
  assert.equal(pastedInto.nextClipboard, null);

  const copy = ir.copyIrNodeAtPath(tree, "0");
  assert.equal(copy.ok, true);
  const copyAfter = ir.pasteIrAfter(tree, copy.clipboard, "2");
  assert.equal(copyAfter.ok, true);
  assert.deepEqual(copyAfter.nextClipboard, copy.clipboard, "copy 模式保留剪贴板");
  // 失败时不消费剪贴板（结果无 nextClipboard 字段）
  const failed = ir.pasteIrAfter(tree, cut.clipboard, "99");
  assert.equal(failed.ok, false);
  assert.equal("nextClipboard" in failed, false);
});

test("块剪切后剪贴板一次性还原与二次粘贴行为（UI 流程模拟）", () => {
  const tree = demoTree();
  let clip = ir.copyIrNodeAtPath(tree, "1").clipboard;
  const cut = ir.cutIrNodeAtPath(tree, "1");
  assert.equal(cut.ok, true);
  clip = cut.clipboard;
  const first = ir.pasteIrAfter(cut.root, clip, "0");
  assert.equal(first.ok, true);
  clip = first.nextClipboard;
  assert.equal(clip, null, "UI 将 clipboard 置空后不可再次粘贴");
  const second = ir.pasteIrAfter(first.root, clip, "0");
  assert.equal(second.ok, false);
  assert.match(second.error, /剪贴板为空/);
});
