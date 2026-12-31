import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const el = await import("../src/utils/externalLaunch.ts");

const BS = String.fromCharCode(92);
const KELVIN = String.fromCharCode(0x212a);
const AGRAVE = String.fromCharCode(0x00c0);
const agrave = String.fromCharCode(0x00e0);

test("externalLaunchPathEquals 仅 ASCII 大小写不敏感，非 ASCII 逐字符精确比较", () => {
  assert.equal(
    el.externalLaunchPathEquals(`C:${BS}Tools${BS}APP.EXE`, `c:${BS}tools${BS}app.exe`),
    true,
  );
  assert.equal(
    el.externalLaunchPathEquals(`C:/Tools/App.exe`, `C:${BS}Tools${BS}App.exe`),
    true,
  );
  // U+212A 开尔文 K 不得命中 ASCII k / K
  assert.equal(
    el.externalLaunchPathEquals(`C:${BS}Tools${BS}${KELVIN}.exe`, `C:${BS}Tools${BS}k.exe`),
    false,
  );
  assert.equal(
    el.externalLaunchPathEquals(`C:${BS}Tools${BS}${KELVIN}.exe`, `C:${BS}Tools${BS}K.exe`),
    false,
  );
  // 非 ASCII 大小写不同也不命中；完全一致才命中
  assert.equal(
    el.externalLaunchPathEquals(`C:${BS}Tools${BS}${AGRAVE}.exe`, `C:${BS}Tools${BS}${agrave}.exe`),
    false,
  );
  assert.equal(
    el.externalLaunchPathEquals(`C:${BS}Tools${BS}${AGRAVE}.exe`, `c:${BS}tools${BS}${AGRAVE}.EXE`),
    true,
  );
  // asciiLower 不转换非 ASCII 字符
  assert.equal(el.asciiLower(`AZ${KELVIN}${AGRAVE}`), `az${KELVIN}${AGRAVE}`);
});

test("collectLaunchAppPaths / 授权判定与总开关交互决策", () => {
  const root = {
    type: "sequence",
    steps: [
      { type: "launch_app", path: `C:${BS}Tools${BS}App.exe`, style: "normal" },
      {
        type: "repeat_times",
        count: 2,
        steps: [
          { type: "launch_app", path: `c:${BS}tools${BS}app.exe`, style: "hidden" },
          { type: "launch_app", path: `C:${BS}Tools${BS}${KELVIN}.exe`, style: "normal" },
        ],
      },
      { type: "delay_ms", ms: 1 },
    ],
  };
  assert.deepEqual(el.collectLaunchAppPaths(root), [
    `C:${BS}Tools${BS}App.exe`,
    `c:${BS}tools${BS}app.exe`,
    `C:${BS}Tools${BS}${KELVIN}.exe`,
  ]);
  assert.deepEqual(el.uniqueLaunchAppPaths(root), [
    `C:${BS}Tools${BS}App.exe`,
    `C:${BS}Tools${BS}${KELVIN}.exe`,
  ]);

  const disabled = { externalLaunchEnabled: false, externalLaunchAllowedPaths: [`C:${BS}Tools${BS}App.exe`] };
  assert.equal(el.isExternalLaunchAuthorized(disabled, `c:${BS}tools${BS}APP.EXE`), false);
  const enabled = { externalLaunchEnabled: true, externalLaunchAllowedPaths: [`C:${BS}Tools${BS}k.exe`] };
  assert.equal(el.isExternalLaunchAuthorized(enabled, `C:${BS}Tools${BS}K.exe`), true);
  assert.equal(el.isExternalLaunchAuthorized(enabled, `C:${BS}Tools${BS}${KELVIN}.exe`), false);
  assert.deepEqual(el.unauthorizedLaunchPaths(enabled, root), [
    `C:${BS}Tools${BS}App.exe`,
    `C:${BS}Tools${BS}${KELVIN}.exe`,
  ]);

  // 总开关：开启必须两步确认（confirm-enable），关闭可直接执行（disable），无变化 noop
  assert.equal(el.externalMasterSwitchAction(false, true), "confirm-enable");
  assert.equal(el.externalMasterSwitchAction(true, false), "disable");
  assert.equal(el.externalMasterSwitchAction(true, true), "noop");
  assert.equal(el.externalMasterSwitchAction(false, false), "noop");
});
