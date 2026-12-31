import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const { createMockTransport } = await import("../src/api/mock.ts");

const BS = String.fromCharCode(92);
const RUN_EXE = "C:" + BS + "Tools" + BS + "App.exe";
const RUN_XML = "C:" + BS + "Mock" + BS + "XMBCSettings-RUN.xml";

test("Mock XMBC 配置预览包含方案/绑定/不支持报告与安全提示", async () => {
  const t = createMockTransport();
  const preview = await t.invoke("preview_xmbc_config_file", {
    path: "C:\\Users\\demo\\Documents\\XMBCSettings.xml",
  });
  assert.equal(preview.xmbcVersion, "2.20.5");
  assert.equal(preview.fileName, "XMBCSettings.xml");
  assert.equal(preview.summary.profiles, 3);
  assert.equal(preview.summary.bindings, 3);
  assert.equal(preview.summary.macros, 3);
  assert.equal(preview.summary.unsupported, preview.unsupported.length);
  const names = preview.profiles.map((p) => p.name);
  assert.deepEqual(names, ["默认方案（XMBC）", "原神（XMBC）", "原神 · 第 2 层（XMBC）"]);
  const app = preview.profiles[1];
  assert.deepEqual(app.processRule, ["yuanshen.exe"]);
  assert.equal(app.bindings[0].macroName, "冰神");
  assert.equal(app.bindings[0].trigger, "X1");
  assert.equal(app.bindings[0].disabledInXmbc, true);
  assert.equal(app.bindings[0].defaultSelected, false);
  assert.ok(app.bindings[0].diagnostics.some((d) => d.code === "XMBC_BUTTON_DISABLED"));
  assert.equal(preview.profiles[2].bindings[0].macroName, "火神 (2)");
  assert.ok(preview.unsupported.some((u) => u.category === "tiltWheel"));
  assert.ok(!preview.unsupported.some((u) => u.category === "mts"), "空 mts 占位不再计入不支持报告");
  assert.ok(preview.diagnostics.some((d) => d.code === "XMBC_IMPORT_SAFETY"));
  await assert.rejects(
    t.invoke("preview_xmbc_config_file", { path: "  " }),
    (err) => err?.code === "XMBC_XML_CONFIG_INVALID" || err?.code === "XMBC_CONFIG_XML_INVALID",
  );
});

test("Mock XMBC 配置提交一次性 token、追加新批次与名称去重", async () => {
  const t = createMockTransport();
  const before = await t.invoke("list_profiles", {});
  const preview = await t.invoke("preview_xmbc_config_file", { path: "C:\\Mock\\XMBCSettings.xml" });
  // 真实样本 3 条绑定均为 active=false：默认（不传 selections）不勾选任何绑定并明确报错
  await assert.rejects(
    t.invoke("commit_xmbc_config_import", {
      previewToken: preview.previewToken,
      selections: undefined,
    }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID" && err.message.includes("默认不勾选"),
  );
  const previewAll = await t.invoke("preview_xmbc_config_file", { path: "C:\\Mock\\XMBCSettings.xml" });
  const allKeys = previewAll.profiles.flatMap((p) => p.bindings.map((b) => b.key));
  assert.equal(allKeys.length, 3);
  const result = await t.invoke("commit_xmbc_config_import", {
    previewToken: previewAll.previewToken,
    selections: allKeys,
  });
  // 显式勾选 3 条绑定：导入 2 个有内容的方案（空占位默认方案仅在默认导入时保留）
  assert.equal(result.importedProfileIds.length, 2);
  assert.equal(result.importedMacroIds.length, 3);
  assert.equal(result.importedBindingCount, 3);
  assert.deepEqual(result.skippedBindings, []);
  const profiles = await t.invoke("list_profiles", {});
  assert.equal(profiles.profiles.length, before.profiles.length + 2);
  assert.equal(profiles.activeProfileId, before.activeProfileId, "导入不得自动切换方案");
  const app = profiles.profiles.find((p) => p.name === "原神（XMBC）");
  assert.ok(app);
  assert.deepEqual(app.autoSwitchRule.processNames, ["yuanshen.exe"]);
  assert.equal(app.bindings.length, 2);
  assert.equal(app.bindings[0].blockOriginal, true);
  const detail = await t.invoke("get_macro", { id: app.bindings[0].macroId });
  assert.equal(detail.name, "冰神");
  assert.equal(detail.origin.adapterId, "xmbc.config");
  assert.equal(detail.origin.sourceKind, "xmbc");
  assert.equal(detail.executionMode, "staticIr");
  const exp = await t.invoke("export_macro_xmbc", { id: detail.id });
  assert.equal(exp.ok, true);

  // 同一 token 重复提交失败
  await assert.rejects(
    t.invoke("commit_xmbc_config_import", { previewToken: preview.previewToken }),
    (err) => err?.code === "IMPORT_PREVIEW_NOT_FOUND",
  );

  // 再预览并只勾选一个绑定：追加新批次名称自动去重
  const preview2 = await t.invoke("preview_xmbc_config_file", { path: "C:\\Mock\\XMBCSettings.xml" });
  const key = preview2.profiles[1].bindings[0].key;
  const result2 = await t.invoke("commit_xmbc_config_import", {
    previewToken: preview2.previewToken,
    selections: [key],
  });
  assert.equal(result2.importedProfileIds.length, 1);
  assert.equal(result2.importedBindingCount, 1);
  assert.equal(result2.skippedBindings.length, 2);
  const profiles2 = await t.invoke("list_profiles", {});
  assert.ok(profiles2.profiles.some((p) => p.name === "原神（XMBC） (2)"));
  const macro2 = await t.invoke("get_macro", { id: result2.importedMacroIds[0] });
  assert.equal(macro2.name, "冰神 (2)");

  // 未知键与空选择被拒绝
  const preview3 = await t.invoke("preview_xmbc_config_file", { path: "C:\\Mock\\XMBCSettings.xml" });
  await assert.rejects(
    t.invoke("commit_xmbc_config_import", {
      previewToken: preview3.previewToken,
      selections: ["no-such-key"],
    }),
    (err) => err?.code === "CONFIG_SCHEMA_INVALID",
  );
  await assert.rejects(
    t.invoke("commit_xmbc_config_import", { previewToken: preview3.previewToken }),
    (err) => err?.code === "IMPORT_PREVIEW_NOT_FOUND",
  );
});


test("Mock XMBC 配置导入：RUN 绑定预览含授权 Warning，未授权整笔拒绝，授权后可导入", async () => {
  const t = createMockTransport();
  const preview = await t.invoke("preview_xmbc_config_file", {
    path: RUN_XML,
  });
  const allBindings = preview.profiles.flatMap((p) => p.bindings);
  const runBinding = allBindings.find((b) => (b.keysSource || "").includes("{RUN:"));
  assert.ok(runBinding, "含 RUN 路径的 Mock 预览应包含 RUN 演示绑定");
  assert.equal(runBinding.importable, true, "Warning 不得让绑定变为不可导入");
  assert.ok(
    runBinding.diagnostics.some(
      (d) => d.code === "XMBC_RUN_REQUIRES_AUTHORIZATION" && d.severity === "warning",
    ),
  );
  const runPath = runBinding.keysSource.slice("{RUN:".length, -1);
  assert.equal(runPath, RUN_EXE);

  const profilesBefore = (await t.invoke("list_profiles", {})).profiles.length;
  const macrosBefore = (await t.invoke("list_macros", {})).length;

  // 未授权直接提交：EXTERNAL_LAUNCH_NOT_AUTHORIZED 且不新增任何方案/宏
  await assert.rejects(
    t.invoke("commit_xmbc_config_import", {
      previewToken: preview.previewToken,
      selections: [runBinding.key],
    }),
    (err) =>
      err?.code === "EXTERNAL_LAUNCH_NOT_AUTHORIZED" &&
      Array.isArray(err?.details?.unauthorizedPaths) &&
      err.details.unauthorizedPaths.some((p) => p.toLowerCase() === runPath.toLowerCase()) &&
      err.details.externalLaunchEnabled === false &&
      err.message.includes("总开关"),
  );
  assert.equal((await t.invoke("list_profiles", {})).profiles.length, profilesBefore);
  assert.equal((await t.invoke("list_macros", {})).length, macrosBefore);

  // 仅授权但未开启总开关仍拒绝
  await t.invoke("authorize_external_launch", { path: runPath });
  const previewTokenOnly = await t.invoke("preview_xmbc_config_file", {
    path: RUN_XML,
  });
  await assert.rejects(
    t.invoke("commit_xmbc_config_import", {
      previewToken: previewTokenOnly.previewToken,
      selections: [runBinding.key],
    }),
    (err) => err?.code === "EXTERNAL_LAUNCH_NOT_AUTHORIZED" && err.details?.externalLaunchEnabled === false,
  );

  // 授权 + 开启总开关后提交成功，宏含 launch_app
  await t.invoke("set_external_launch_enabled", { enabled: true });
  const previewOk = await t.invoke("preview_xmbc_config_file", {
    path: RUN_XML,
  });
  const result = await t.invoke("commit_xmbc_config_import", {
    previewToken: previewOk.previewToken,
    selections: [runBinding.key],
  });
  assert.equal(result.importedBindingCount, 1);
  assert.equal(result.importedMacroIds.length, 1);
  const macro = await t.invoke("get_macro", { id: result.importedMacroIds[0] });
  assert.equal(macro.program.root.steps[0].type, "launch_app");
  assert.equal(macro.program.root.steps[0].path, RUN_EXE);
  assert.equal((await t.invoke("list_macros", {})).length, macrosBefore + 1);
});
