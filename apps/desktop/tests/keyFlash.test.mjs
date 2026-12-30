import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const kf = await import("../src/utils/keyFlash.ts");
const { createMockTransport } = await import("../src/api/mock.ts");

function makeFakeTimers() {
  let now = 0;
  let seq = 0;
  const timers = new Map();
  return {
    now: () => now,
    setTimer: (fn, ms) => {
      seq += 1;
      timers.set(seq, { at: now + Math.max(0, ms), fn });
      return seq;
    },
    clearTimer: (id) => {
      timers.delete(id);
    },
    advance(ms) {
      const target = now + ms;
      for (;;) {
        let nextId = null;
        let nextAt = Infinity;
        for (const [id, t] of timers) {
          if (t.at <= target && (t.at < nextAt || (t.at === nextAt && nextId !== null && id < nextId))) {
            nextAt = t.at;
            nextId = id;
          }
        }
        if (nextId === null) break;
        const t = timers.get(nextId);
        timers.delete(nextId);
        now = t.at;
        t.fn();
      }
      now = target;
    },
    pendingCount: () => timers.size,
  };
}

test("瞬时点击（按下后 20ms 松开）高亮至少维持 220ms 后才消失", () => {
  const fake = makeFakeTimers();
  const ctrl = new kf.KeyFlashController({ ...fake });
  ctrl.handleButton("X1", true);
  assert.equal(ctrl.isHighlighted("X1"), true);
  assert.equal(ctrl.isPressed("X1"), true);
  fake.advance(20);
  ctrl.handleButton("X1", false);
  assert.equal(ctrl.isPressed("X1"), false);
  assert.equal(ctrl.isHighlighted("X1"), true, "松开 20ms 后仍在最短 220ms 可见窗口内");
  fake.advance(199);
  assert.equal(ctrl.isHighlighted("X1"), true, "219ms 时仍应保持高亮");
  fake.advance(1);
  assert.equal(ctrl.isHighlighted("X1"), false, "满 220ms 后正常熄灭");
  assert.equal(fake.pendingCount(), 0);
});

test("长按 500ms 松开后立即熄灭，不多拖 220ms", () => {
  const fake = makeFakeTimers();
  const ctrl = new kf.KeyFlashController({ ...fake });
  ctrl.handleButton("X2", true);
  fake.advance(500);
  assert.equal(ctrl.isHighlighted("X2"), true);
  ctrl.handleButton("X2", false);
  assert.equal(ctrl.isPressed("X2"), false);
  assert.equal(ctrl.isHighlighted("X2"), false, "已亮满 220ms，松开立即熄灭");
  assert.equal(fake.pendingCount(), 0, "不应创建多余延时定时器");
});

test("同一键连点两次：旧定时器被清除，不会提前熄灭或残留卡亮", () => {
  const fake = makeFakeTimers();
  const ctrl = new kf.KeyFlashController({ ...fake });
  ctrl.handleButton("X1", true); // t=0
  fake.advance(20);
  ctrl.handleButton("X1", false); // 第一次点击定时器应在 t=220 熄灭
  fake.advance(80); // t=100
  ctrl.handleButton("X1", true); // 清掉旧定时器，重新点亮并记录 t=100
  fake.advance(20); // t=120
  ctrl.handleButton("X1", false); // 第二次点击定时器应在 t=320 熄灭
  fake.advance(100); // t=220
  assert.equal(ctrl.isHighlighted("X1"), true, "第一次点击的旧定时器不得提前熄灭第二次点击高亮");
  fake.advance(99); // t=319
  assert.equal(ctrl.isHighlighted("X1"), true);
  fake.advance(1); // t=320
  assert.equal(ctrl.isHighlighted("X1"), false, "第二次点击满 220ms 后正常熄灭");
  assert.equal(fake.pendingCount(), 0);
});

test("两个不同键交叉按下松开：各管各的定时器，互不干扰无卡亮残留", () => {
  const fake = makeFakeTimers();
  const ctrl = new kf.KeyFlashController({ ...fake });
  ctrl.handleButton("X1", true); // t=0
  fake.advance(50);
  ctrl.handleButton("X2", true); // t=50
  fake.advance(10);
  ctrl.handleButton("X1", false); // t=60，X1 应亮到 t=220
  fake.advance(40);
  ctrl.handleButton("X2", false); // t=100，X2 应亮到 t=270
  fake.advance(100); // t=200
  assert.equal(ctrl.isHighlighted("X1"), true);
  assert.equal(ctrl.isHighlighted("X2"), true);
  fake.advance(30); // t=230
  assert.equal(ctrl.isHighlighted("X1"), false);
  assert.equal(ctrl.isHighlighted("X2"), true, "X2 的定时器不受 X1 熄灭影响");
  fake.advance(50); // t=280
  assert.equal(ctrl.isHighlighted("X2"), false);
  assert.equal(fake.pendingCount(), 0);
  const snap = ctrl.snapshot();
  for (const button of kf.KEY_FLASH_BUTTONS) {
    assert.equal(snap.highlighted[button], false, `${button} 不得残留高亮`);
    assert.equal(snap.pressed[button], false, `${button} 不得残留按下状态`);
  }
});

test("默认过滤：isSelfInjected / isInjected 事件不触发物理高亮，仅物理鼠标 down/up 生效", () => {
  const fake = makeFakeTimers();
  const ctrl = new kf.KeyFlashController({ ...fake });
  const mk = (over) => ({
    kind: "mouseDown",
    button: "Left",
    isInjected: false,
    isSelfInjected: false,
    ...over,
  });
  assert.equal(kf.isKeyFlashHighlightEvent(mk({ isSelfInjected: true })), false);
  assert.equal(kf.isKeyFlashHighlightEvent(mk({ isInjected: true })), false);
  assert.equal(kf.isKeyFlashHighlightEvent(mk({ kind: "wheel" })), false);
  assert.equal(kf.isKeyFlashHighlightEvent(mk({ kind: "keyDown", button: null })), false);
  assert.equal(kf.isKeyFlashHighlightEvent(mk({})), true);

  assert.equal(kf.applyKeyFlashEvent(ctrl, mk({ isSelfInjected: true })).handled, false);
  assert.equal(kf.applyKeyFlashEvent(ctrl, mk({ isInjected: true })).handled, false);
  assert.equal(ctrl.isHighlighted("Left"), false, "注入事件不得点亮任何位置");

  const down = kf.applyKeyFlashEvent(ctrl, mk({ kind: "mouseDown", button: "X2" }));
  assert.equal(down.handled, true);
  assert.equal(down.button, "X2");
  assert.equal(down.isDown, true);
  assert.equal(ctrl.isHighlighted("X2"), true);

  // 键盘事件与注入事件即使在高亮期间到达也不改变状态
  assert.equal(kf.applyKeyFlashEvent(ctrl, mk({ kind: "keyDown", button: null })).handled, false);
  assert.equal(ctrl.isHighlighted("X2"), true);

  // 组件卸载时 dispose 清理全部定时器
  ctrl.handleButton("X2", false);
  assert.equal(fake.pendingCount(), 1);
  ctrl.dispose();
  assert.equal(fake.pendingCount(), 0);
  ctrl.handleButton("X1", true);
  assert.equal(ctrl.isHighlighted("X1"), false, "dispose 后不再响应事件");
});

test("生命周期辅助：开启订阅+启用、卸载停止调用关闭命令、重复调用幂等", async () => {
  let listenCount = 0;
  let unlistenCount = 0;
  const enabledCalls = [];
  let handler = null;
  const received = [];
  const lifecycle = kf.createKeyFlashLifecycle({
    async listen(fn) {
      listenCount += 1;
      handler = fn;
      return () => {
        unlistenCount += 1;
        if (handler === fn) handler = null;
      };
    },
    async setEnabled(on) {
      enabledCalls.push(on);
    },
    onEvent: (ev) => received.push(ev),
  });

  await lifecycle.start();
  assert.equal(lifecycle.isActive(), true);
  assert.equal(listenCount, 1);
  assert.deepEqual(enabledCalls, [true]);
  handler({ kind: "mouseDown", button: "X1", isInjected: false, isSelfInjected: false });
  assert.equal(received.length, 1);

  await lifecycle.start(); // 重复开启幂等，不重复订阅
  assert.equal(listenCount, 1);

  await lifecycle.stop(); // 模拟组件卸载
  assert.equal(lifecycle.isActive(), false);
  assert.equal(unlistenCount, 1);
  assert.deepEqual(enabledCalls, [true, false]);
  assert.equal(handler, null, "停止后必须取消订阅，不留幽灵监听");

  await lifecycle.stop(); // 重复停止幂等
  assert.deepEqual(enabledCalls, [true, false]);

  await lifecycle.start(); // 再次开启重新订阅
  assert.equal(listenCount, 2);
  assert.deepEqual(enabledCalls, [true, false, true]);
  await lifecycle.stop();
  assert.deepEqual(enabledCalls, [true, false, true, false]);
});

test("生命周期竞态：订阅尚未返回就停止时自动取消订阅且不残留开启状态", async () => {
  let resolveListen = null;
  let unlistenCount = 0;
  const enabledCalls = [];
  const lifecycle = kf.createKeyFlashLifecycle({
    listen: () =>
      new Promise((resolve) => {
        resolveListen = () => resolve(() => {
          unlistenCount += 1;
        });
      }),
    setEnabled: async (on) => {
      enabledCalls.push(on);
    },
    onEvent: () => {},
  });
  const startPromise = lifecycle.start();
  await lifecycle.stop();
  resolveListen();
  await startPromise;
  assert.equal(unlistenCount, 1, "迟到的订阅必须立即取消");
  assert.equal(lifecycle.isActive(), false);
  assert.deepEqual(enabledCalls, [false], "从未成功启用过，不应残留开启状态");
});

test("Mock set_key_flash_enabled 状态切换幂等，并把浏览器 mousedown/mouseup 映射为 engine://key-flash", async () => {
  const added = [];
  const removed = [];
  const fakeWindow = {
    addEventListener(type, fn) {
      added.push({ type, fn });
    },
    removeEventListener(type, fn) {
      removed.push({ type, fn });
    },
  };
  const prevWindow = globalThis.window;
  globalThis.window = fakeWindow;
  try {
    const t = createMockTransport();
    const received = [];
    await t.listen("engine://key-flash", (ev) => received.push(ev));

    await t.invoke("set_key_flash_enabled", { enabled: true });
    await t.invoke("set_key_flash_enabled", { enabled: true }); // 重复开启幂等
    assert.equal(added.length, 2, "只应挂载一次 mousedown/mouseup 监听");
    assert.deepEqual(added.map((x) => x.type), ["mousedown", "mouseup"]);

    const dispatch = (type, button) => {
      for (const listener of added.filter((x) => x.type === type)) {
        listener.fn({ button });
      }
    };
    dispatch("mousedown", 3); // DOM button 3 → X1
    dispatch("mouseup", 3);
    dispatch("mousedown", 4); // DOM button 4 → X2
    assert.equal(received.length, 3);
    assert.equal(received[0].button, "X1");
    assert.equal(received[0].kind, "mouseDown");
    assert.equal(received[0].isInjected, false);
    assert.equal(received[0].isSelfInjected, false);
    assert.equal(received[1].button, "X1");
    assert.equal(received[1].kind, "mouseUp");
    assert.equal(received[2].button, "X2");
    assert.equal(received[2].kind, "mouseDown");

    await t.invoke("set_key_flash_enabled", { enabled: false });
    await t.invoke("set_key_flash_enabled", { enabled: false }); // 重复关闭幂等
    assert.equal(removed.length, 2);
    dispatch("mousedown", 3);
    assert.equal(received.length, 3, "关闭后不再转发按键高亮事件");
  } finally {
    if (prevWindow === undefined) delete globalThis.window;
    else globalThis.window = prevWindow;
  }
});
