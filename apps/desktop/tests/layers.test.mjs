import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const {
  LAYER_HOLD_BUTTONS,
  layerBindings,
  layerHoldButton,
  isValidLayerHoldTrigger,
  validateLayerName,
  validateLayerHoldTrigger,
  suggestLayerHoldButton,
  bindingConflictListForScope,
  defaultLayerBindingButton,
} = await import("../src/utils/layers.ts");
const { createMockTransport } = await import("../src/api/mock.ts");

const mouse = (button) => ({ type: "mouse_button", button });
const kbd = () => ({
  type: "keyboard_hotkey",
  ctrl: true,
  alt: true,
  shift: false,
  win: false,
  key: { kind: "named", name: "F8" },
});
const binding = (id, trigger) => ({
  id,
  trigger,
  mode: "onPress",
  blockOriginal: true,
  retriggerPolicy: "ignoreIfRunning",
  repeatIntervalMs: 10,
  intervalIncludesBodyDelay: true,
  macroId: "m1",
  onPressMacroId: null,
  onReleaseMacroId: null,
});

test("层触发键仅允许鼠标中键/X1/X2", () => {
  assert.deepEqual([...LAYER_HOLD_BUTTONS].sort(), ["Middle", "X1", "X2"]);
  for (const b of ["Middle", "X1", "X2"]) {
    assert.equal(isValidLayerHoldTrigger(mouse(b)), true);
    assert.equal(layerHoldButton(mouse(b)), b);
  }
  for (const b of ["Left", "Right"]) {
    assert.equal(isValidLayerHoldTrigger(mouse(b)), false);
    assert.equal(layerHoldButton(mouse(b)), null);
  }
  assert.equal(isValidLayerHoldTrigger(kbd()), false);
  assert.equal(isValidLayerHoldTrigger(null), false);
});

test("层名称校验：空、超长、重名与排除自身", () => {
  assert.match(validateLayerName("   ", []), /不能为空/);
  assert.match(validateLayerName("x".repeat(41), []), /40/);
  assert.equal(validateLayerName("x".repeat(40), []), null);
  assert.equal(validateLayerName("Fn 层", ["Fn 层"]), "当前方案已存在同名临时层「Fn 层」");
  assert.equal(validateLayerName("Fn 层", ["Fn 层"], "Fn 层"), null);
  assert.equal(validateLayerName("修图层", ["Fn 层"]), null);
});

test("层触发键冲突校验：基础绑定 / 其他层触发键 / 层内绑定 / 排除自身", () => {
  const profile = {
    bindings: [binding("b-base", mouse("Middle"))],
    layers: [
      {
        id: "l1",
        name: "Fn 层",
        holdTrigger: mouse("X1"),
        bindings: [binding("b-l1", mouse("X2"))],
      },
    ],
  };
  assert.match(validateLayerHoldTrigger(mouse("Left"), profile), /仅允许/);
  assert.match(validateLayerHoldTrigger(kbd(), profile), /仅允许/);
  assert.match(validateLayerHoldTrigger(mouse("Middle"), profile), /基础绑定/);
  assert.match(validateLayerHoldTrigger(mouse("X2"), profile), /绑定占用/);
  assert.match(validateLayerHoldTrigger(mouse("X1"), profile), /层触发键/);
  // 编辑自身层时允许保持原触发键
  assert.equal(validateLayerHoldTrigger(mouse("X1"), profile, "l1"), null);
  // 但不能换成已被占用的键
  assert.match(validateLayerHoldTrigger(mouse("X2"), profile, "l1"), /绑定占用/);
  // 其他层占用触发键
  const twoLayers = {
    bindings: [],
    layers: [
      { id: "l1", name: "层1", holdTrigger: mouse("X1"), bindings: [] },
      { id: "l2", name: "层2", holdTrigger: mouse("X2"), bindings: [] },
    ],
  };
  assert.match(validateLayerHoldTrigger(mouse("X1"), twoLayers), /层触发键/);
  assert.equal(validateLayerHoldTrigger(mouse("Middle"), twoLayers), null);
});

test("绑定冲突列表：基础层与临时层作用域互相隔离但都禁用层触发键", () => {
  const profile = {
    bindings: [binding("b-base", mouse("Middle"))],
    layers: [
      {
        id: "l1",
        name: "Fn 层",
        holdTrigger: mouse("X1"),
        bindings: [binding("b-l1", mouse("X2"))],
      },
    ],
  };
  const baseList = bindingConflictListForScope(profile, null);
  assert.deepEqual(
    baseList.map((b) => b.id),
    ["b-base", "__layer_hold__l1"],
  );
  const layerList = bindingConflictListForScope(profile, profile.layers[0]);
  assert.deepEqual(
    layerList.map((b) => b.id),
    ["b-l1", "__layer_hold__l1"],
  );
  assert.equal(layerBindings(profile.layers[0]).length, 1);
  assert.equal(layerBindings(null).length, 0);
});

test("默认触发键建议避开已占用键", () => {
  const profile = {
    bindings: [binding("b-base", mouse("Middle"))],
    layers: [{ id: "l1", name: "层1", holdTrigger: mouse("X1"), bindings: [] }],
  };
  assert.equal(suggestLayerHoldButton(profile), "X2");
  assert.equal(suggestLayerHoldButton({ bindings: [], layers: [] }), "X1");
  assert.equal(defaultLayerBindingButton({ holdTrigger: mouse("X2"), bindings: [] }), "X1");
  assert.equal(defaultLayerBindingButton({ holdTrigger: mouse("X1"), bindings: [] }), "X2");
});

test("Mock：临时层 CRUD、层内绑定作用域、冲突与复制方案", async () => {
  const t = createMockTransport();
  const macros = await t.invoke("list_macros", {});
  const macroId = macros[0].id;
  const state = await t.invoke("list_profiles", {});
  const pid = state.profiles[0].id;

  // 新建临时层
  let p = await t.invoke("create_profile_layer", {
    profileId: pid,
    name: "Fn 层",
    holdTrigger: mouse("Middle"),
  });
  assert.equal(p.layers.length, 1);
  const layerId = p.layers[0].id;
  assert.equal(p.layers[0].name, "Fn 层");

  // 非法触发键与重复名称/触发键
  await assert.rejects(
    () => t.invoke("create_profile_layer", { profileId: pid, name: "非法", holdTrigger: mouse("Left") }),
    (e) => e.code === "CONFIG_SCHEMA_INVALID",
  );
  await assert.rejects(
    () => t.invoke("create_profile_layer", { profileId: pid, name: "Fn 层", holdTrigger: mouse("X1") }),
    (e) => e.code === "CONFIG_SCHEMA_INVALID",
  );
  await assert.rejects(
    () => t.invoke("create_profile_layer", { profileId: pid, name: "第二层", holdTrigger: mouse("Middle") }),
    (e) => e.code === "BINDING_TRIGGER_CONFLICT",
  );

  // 层内绑定可覆盖基础触发器，但不得使用层触发键
  await assert.rejects(
    () =>
      t.invoke("upsert_binding", {
        profileId: pid,
        layerId,
        binding: { ...binding("b-hold", mouse("Middle")), macroId },
      }),
    (e) => e.code === "BINDING_TRIGGER_CONFLICT",
  );
  p = await t.invoke("upsert_binding", {
    profileId: pid,
    layerId,
    binding: { ...binding("b-layer-x2", mouse("X2")), macroId },
  });
  assert.equal(p.layers[0].bindings.length, 1);
  assert.equal(p.layers[0].bindings[0].id, "b-layer-x2");
  await assert.rejects(
    () =>
      t.invoke("upsert_binding", {
        profileId: pid,
        layerId,
        binding: { ...binding("b-layer-x2-dup", mouse("X2")), macroId },
      }),
    (e) => e.code === "BINDING_TRIGGER_CONFLICT",
  );
  // 基础层绑定与层内绑定互不冲突（可同触发器覆盖）
  p = await t.invoke("upsert_binding", {
    profileId: pid,
    binding: { ...binding("b-base-x2", mouse("X2")), macroId },
  });
  assert.ok(p.bindings.some((b) => b.id === "b-base-x2"));

  // 编辑层名称/触发键（默认方案已有 X1 基础绑定，不能把层触发键改成 X1；X2 被层内绑定占用）
  p = await t.invoke("update_profile_layer", {
    profileId: pid,
    layerId,
    name: "Fn 层·改",
    holdTrigger: mouse("Middle"),
  });
  assert.equal(p.layers[0].name, "Fn 层·改");
  assert.equal(p.layers[0].holdTrigger.button, "Middle");
  await assert.rejects(
    () =>
      t.invoke("update_profile_layer", {
        profileId: pid,
        layerId,
        name: "Fn 层·改",
        holdTrigger: mouse("X1"),
      }),
    (e) => e.code === "BINDING_TRIGGER_CONFLICT",
  );
  await assert.rejects(
    () =>
      t.invoke("update_profile_layer", {
        profileId: pid,
        layerId,
        name: "Fn 层·改",
        holdTrigger: mouse("X2"),
      }),
    (e) => e.code === "BINDING_TRIGGER_CONFLICT",
  );

  // 复制方案会连同临时层一起深拷贝并生成新 ID
  const copied = await t.invoke("create_profile", { name: "带层副本", copyFromId: pid });
  assert.equal(copied.layers.length, 1);
  assert.notEqual(copied.layers[0].id, layerId);
  assert.equal(copied.layers[0].bindings.length, 1);
  assert.notEqual(copied.layers[0].bindings[0].id, "b-layer-x2");

  // 删除层内绑定与删除层
  p = await t.invoke("remove_binding", { profileId: pid, layerId, bindingId: "b-layer-x2" });
  assert.equal(p.layers[0].bindings.length, 0);
  await assert.rejects(
    () => t.invoke("remove_binding", { profileId: pid, layerId: "missing", bindingId: "x" }),
    (e) => e.code === "LAYER_NOT_FOUND",
  );
  p = await t.invoke("delete_profile_layer", { profileId: pid, layerId });
  assert.equal(p.layers.length, 0);
  await assert.rejects(
    () => t.invoke("delete_profile_layer", { profileId: pid, layerId }),
    (e) => e.code === "LAYER_NOT_FOUND",
  );
});

test("Mock：层触发键唯一，可用键被占用后拒绝新建", async () => {
  const t = createMockTransport();
  const state = await t.invoke("list_profiles", {});
  const pid = state.profiles[0].id;
  // 默认方案已有 X1 基础绑定，先用 X2/Middle 建两层，再验证 X1 因基础绑定冲突被拒
  await t.invoke("create_profile_layer", {
    profileId: pid,
    name: "层 X2",
    holdTrigger: mouse("X2"),
  });
  await t.invoke("create_profile_layer", {
    profileId: pid,
    name: "层 Middle",
    holdTrigger: mouse("Middle"),
  });
  await assert.rejects(
    () =>
      t.invoke("create_profile_layer", {
        profileId: pid,
        name: "层 X1",
        holdTrigger: mouse("X1"),
      }),
    (e) => e.code === "BINDING_TRIGGER_CONFLICT",
  );
});
