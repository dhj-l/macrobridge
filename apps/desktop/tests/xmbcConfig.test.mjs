import "./helpers.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";

const { createMockTransport } = await import("../src/api/mock.ts");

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
  assert.ok(app.bindings[0].diagnostics.some((d) => d.code === "XMBC_BUTTON_DISABLED"));
  assert.equal(preview.profiles[2].bindings[0].macroName, "火神 (2)");
  assert.ok(preview.unsupported.some((u) => u.category === "tiltWheel"));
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
  const result = await t.invoke("commit_xmbc_config_import", {
    previewToken: preview.previewToken,
    selections: undefined,
  });
  assert.equal(result.importedProfileIds.length, 3);
  assert.equal(result.importedMacroIds.length, 3);
  assert.equal(result.importedBindingCount, 3);
  assert.deepEqual(result.skippedBindings, []);
  const profiles = await t.invoke("list_profiles", {});
  assert.equal(profiles.profiles.length, before.profiles.length + 3);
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
