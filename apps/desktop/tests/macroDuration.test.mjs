import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const md = await import("../src/utils/macroDuration.ts");

const key = (name) => ({ kind: "named", name });

function makeProgram(root) {
  return { irVersion: 1, root };
}

test("estimateProgramDurationMs 累加 key_tap/mouse_click/delay/random_delay/type_text 与嵌套循环", () => {
  const program = makeProgram({
    type: "sequence",
    steps: [
      { type: "key_tap", key: key("C"), holdMs: 10 },
      { type: "delay_ms", ms: 50 },
      { type: "mouse_click", button: "Left", holdMs: null }, // 取默认 10
      { type: "mouse_click", button: "Right" }, // 缺省 holdMs → 默认 10
      { type: "random_delay_ms", minMs: 100, maxMs: 200 }, // 平均 150
      { type: "type_text", text: "你好AB" }, // 4 字符 × 2ms = 8
      {
        type: "repeat_times",
        count: 3,
        steps: [
          { type: "key_tap", key: key("D"), holdMs: 20 },
          { type: "delay_ms", ms: 30 },
        ],
      },
      { type: "key_down", key: key("LCTRL") },
      { type: "mouse_down", button: "Left" },
      { type: "release_modifiers" },
    ],
  });
  // 10 + 50 + 10 + 10 + 150 + 8 + 3*(20+30) = 388
  assert.equal(md.estimateProgramDurationMs(program), 388);
  assert.equal(md.estimateProgramDurationMs(program, 25), 388 - 20 + 50); // 两处缺省 holdMs 从 10 变 25
});

test("estimateProgramDurationMs 边界：holdMs=0 生效、自定义默认值、超大循环封顶 24 小时", () => {
  assert.equal(
    md.estimateProgramDurationMs({ type: "key_tap", key: key("A"), holdMs: 0 }),
    0,
  );
  assert.equal(
    md.estimateProgramDurationMs({ type: "key_tap", key: key("A"), holdMs: null }, 25),
    25,
  );
  const huge = makeProgram({
    type: "repeat_times",
    count: 100000,
    steps: [{ type: "delay_ms", ms: 600000 }],
  });
  assert.equal(md.estimateProgramDurationMs(huge), 24 * 60 * 60 * 1000);
});

test("raiseShortHoldMs 只提升过短或为空的 key_tap/mouse_click，且不可变不改原对象", () => {
  const original = makeProgram({
    type: "sequence",
    steps: [
      { type: "key_tap", key: key("A") }, // 空 → 30
      { type: "key_tap", key: key("B"), holdMs: 5 }, // 过短 → 30
      { type: "key_tap", key: key("C"), holdMs: 30 }, // 恰好等于阈值 → 不变
      { type: "delay_ms", ms: 10 }, // 不改
      { type: "key_down", key: key("LCTRL") }, // 不改
      { type: "mouse_click", button: "Left", holdMs: null }, // 空 → 30
      { type: "mouse_click", button: "Right", holdMs: 50 }, // 已足够 → 不变
      {
        type: "repeat_times",
        count: 4,
        steps: [
          { type: "mouse_click", button: "Middle", holdMs: 10 }, // 嵌套内过短 → 30（只计 1 处）
          { type: "delay_ms", ms: 5 },
          { type: "key_tap", key: key("D"), holdMs: 40 },
        ],
      },
    ],
  });
  const snapshot = JSON.stringify(original);
  const { program, changedCount } = md.raiseShortHoldMs(original, 30);
  assert.equal(changedCount, 4);
  assert.equal(JSON.stringify(original), snapshot, "原 program 必须保持不变");
  assert.notEqual(program, original);
  assert.notEqual(program.root, original.root);

  const steps = program.root.steps;
  assert.equal(steps[0].holdMs, 30);
  assert.equal(steps[1].holdMs, 30);
  assert.equal(steps[2].holdMs, 30);
  assert.equal(steps[3].ms, 10);
  assert.equal(steps[4].type, "key_down");
  assert.equal(steps[4].holdMs, undefined);
  assert.equal(steps[5].holdMs, 30);
  assert.equal(steps[6].holdMs, 50);
  const loop = steps[7];
  assert.equal(loop.count, 4);
  assert.equal(loop.steps[0].holdMs, 30);
  assert.equal(loop.steps[1].ms, 5);
  assert.equal(loop.steps[2].holdMs, 40);
});

test("raiseShortHoldMs 边界：minHoldMs<=0 或无需调整时返回 0 处且仍是新副本", () => {
  const original = makeProgram({
    type: "sequence",
    steps: [
      { type: "key_tap", key: key("A"), holdMs: 5 },
      { type: "mouse_click", button: "Left", holdMs: 30 },
    ],
  });
  const zero = md.raiseShortHoldMs(original, 0);
  assert.equal(zero.changedCount, 0);
  assert.notEqual(zero.program, original);
  assert.equal(zero.program.root.steps[0].holdMs, 5);

  const none = md.raiseShortHoldMs(original, 30);
  assert.equal(none.changedCount, 1);
  assert.equal(none.program.root.steps[0].holdMs, 30);

  const alreadyOk = makeProgram({ type: "mouse_click", button: "Left", holdMs: 30 });
  assert.equal(md.raiseShortHoldMs(alreadyOk, 30).changedCount, 0);
  assert.equal(md.raiseShortHoldMs(alreadyOk, 10).changedCount, 0);
});
