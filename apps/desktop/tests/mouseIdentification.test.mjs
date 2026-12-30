import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const mi = await import("../src/utils/mouseIdentification.ts");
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

test("识别模式生命周期：开启后每 5 秒续期一次，停止时清理心跳定时器并调用关闭", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: async (on) => {
      calls.push(on);
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });

  await lc.start();
  assert.equal(lc.isActive(), true);
  assert.equal(lc.isHeartbeatScheduled(), true);
  assert.deepEqual(calls, [true]);
  assert.equal(fake.pendingCount(), 1);

  fake.advance(4999);
  assert.deepEqual(calls, [true], "未满 5 秒不应续期");
  fake.advance(1);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true], "满 5 秒应续期一次");
  assert.equal(fake.pendingCount(), 1, "续期后重新安排下一次心跳");

  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true, true]);
  fake.advance(5000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true, true, true]);

  await lc.stop();
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0, "停止后不得残留心跳定时器");
  assert.deepEqual(calls, [true, true, true, true, false]);

  // 重复 stop 幂等；停止后继续推进时间不得再续期。
  await lc.stop();
  fake.advance(30000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, true, true, true, false]);
  assert.equal(fake.pendingCount(), 0);
});

test("识别模式生命周期：开启失败时清理定时器并回调 onError，不留幽灵心跳", async () => {
  const fake = makeFakeTimers();
  const errors = [];
  let attempts = 0;
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: async () => {
      attempts += 1;
      throw new Error("boom");
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
    onError: (e) => errors.push(e),
  });
  await lc.start();
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0);
  assert.equal(errors.length, 1);
  fake.advance(15000);
  await Promise.resolve();
  assert.equal(attempts, 1, "失败后不得继续心跳续期");
});

test("识别模式生命周期：start 未完成即 stop 时以最后意图为准，不残留开启状态", async () => {
  const fake = makeFakeTimers();
  const calls = [];
  let releaseStart = null;
  const lc = mi.createMouseIdentificationLifecycle({
    setEnabled: (on) => {
      calls.push(on);
      if (on && !releaseStart) {
        return new Promise((resolve) => {
          releaseStart = resolve;
        });
      }
      return Promise.resolve();
    },
    setTimer: fake.setTimer,
    clearTimer: fake.clearTimer,
  });
  const startPromise = lc.start();
  assert.equal(lc.isActive(), true);
  const stopPromise = lc.stop();
  await stopPromise;
  releaseStart();
  await startPromise;
  assert.equal(lc.isActive(), false);
  assert.equal(lc.isHeartbeatScheduled(), false);
  assert.equal(fake.pendingCount(), 0);
  assert.deepEqual(calls, [true, false]);
  fake.advance(20000);
  await Promise.resolve();
  assert.deepEqual(calls, [true, false], "停止后旧心跳不得再续期");
});

test("contextmenu 守卫：开启期间取消默认行为，关闭后恢复允许，dispose 后彻底移除监听", () => {
  const listeners = new Set();
  const target = {
    addEventListener(type, fn) {
      assert.equal(type, "contextmenu");
      listeners.add(fn);
    },
    removeEventListener(type, fn) {
      assert.equal(type, "contextmenu");
      listeners.delete(fn);
    },
  };
  const dispatch = () => {
    const ev = { prevented: false, preventDefault() { this.prevented = true; } };
    for (const fn of [...listeners]) fn(ev);
    return ev.prevented;
  };

  let active = true;
  const dispose = mi.attachContextMenuGuard(target, () => active);
  assert.equal(listeners.size, 1);
  assert.equal(dispatch(), true, "开启识别模式时 contextmenu 默认行为被取消");

  active = false;
  assert.equal(dispatch(), false, "关闭识别模式后恢复允许右键菜单");

  active = true;
  dispose();
  dispose(); // 重复 dispose 幂等
  assert.equal(listeners.size, 0);
  assert.equal(dispatch(), false, "移除监听后不再拦截");
});

test("Mock set_mouse_identification_mode 幂等且仅在状态翻转时写日志；状态含 uiAccess=false", async () => {
  const t = createMockTransport();
  const logs = [];
  await t.listen("engine://logs", (batch) => logs.push(...batch.entries));

  const st = await t.invoke("get_engine_status", {});
  assert.equal(st.uiAccess, false);

  await t.invoke("set_mouse_identification_mode", { enabled: true });
  await t.invoke("set_mouse_identification_mode", { enabled: true });
  assert.equal(
    logs.filter((l) => l.message.includes("已开启鼠标按键识别模式")).length,
    1,
  );
  await t.invoke("set_mouse_identification_mode", { enabled: false });
  await t.invoke("set_mouse_identification_mode", { enabled: false });
  assert.equal(
    logs.filter((l) => l.message.includes("已关闭鼠标按键识别模式")).length,
    1,
  );
});
