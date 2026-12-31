<script setup lang="ts">
import { computed, reactive, ref, watch } from "vue";
import {
  NAlert,
  NButton,
  NCheckbox,
  NInput,
  NModal,
  NTag,
  useMessage,
} from "naive-ui";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  invokeCommand,
  toApiError,
  type XmbcConfigPreviewDto,
  type XmbcPreviewBindingDto,
} from "../api";
import { useEngineStore } from "../stores/engine";
import { mouseButtonLabel } from "../utils/labels";
import { isTauriEnv } from "../utils/platform";
import DiagnosticList from "./DiagnosticList.vue";

const props = defineProps<{
  show: boolean;
}>();

const emit = defineEmits<{
  "update:show": [value: boolean];
  imported: [];
}>();

const message = useMessage();
const engineStore = useEngineStore();

const path = ref("");
const preview = ref<XmbcConfigPreviewDto | null>(null);
const previewing = ref(false);
const committing = ref(false);
const errorInfo = ref<{ code: string; message: string } | null>(null);
const selected = reactive<Record<string, boolean>>({});

watch(
  () => props.show,
  (v) => {
    if (v) {
      preview.value = null;
      errorInfo.value = null;
      for (const key of Object.keys(selected)) delete selected[key];
    }
  },
);

const selectedKeys = computed(() => {
  if (!preview.value) return [];
  const keys: string[] = [];
  for (const p of preview.value.profiles) {
    for (const b of p.bindings) {
      if (b.importable && selected[b.key]) keys.push(b.key);
    }
  }
  return keys;
});

const allImportableCount = computed(() => {
  if (!preview.value) return 0;
  let n = 0;
  for (const p of preview.value.profiles) {
    for (const b of p.bindings) if (b.importable) n += 1;
  }
  return n;
});

function bindingTags(b: XmbcPreviewBindingDto): { label: string; type: "default" | "info" | "warning" | "error" }[] {
  const tags: { label: string; type: "default" | "info" | "warning" | "error" }[] = [];
  tags.push({
    label: b.trigger ? `鼠标 ${mouseButtonLabel(b.trigger)}` : "无对应触发器",
    type: b.trigger ? "info" : "error",
  });
  tags.push({ label: b.playbackMode === "onPress" ? "onPress 单击" : b.playbackMode, type: "default" });
  if (b.blockOriginal) tags.push({ label: "拦截原键", type: "warning" });
  if (b.disabledInXmbc) tags.push({ label: "XMBC 中已禁用 active=false（默认不勾选）", type: "warning" });
  if (!b.importable) tags.push({ label: "校验未通过（阻塞）", type: "error" });
  return tags;
}

async function chooseFile() {
  if (!isTauriEnv()) {
    message.info("浏览器 Mock 模式可手填路径；桌面版使用系统文件对话框");
    if (!path.value.trim()) path.value = "C:\\Mock\\XMBCSettings.xml";
    return;
  }
  try {
    const picked = await openDialog({
      multiple: false,
      directory: false,
      filters: [{ name: "XMBC 配置文件（XML）", extensions: ["xml"] }],
    });
    if (typeof picked === "string" && picked) {
      path.value = picked;
      preview.value = null;
      errorInfo.value = null;
    }
  } catch (e) {
    const err = toApiError(e);
    message.error(`打开文件对话框失败：${err.message}`);
  }
}

async function runPreview() {
  if (!path.value.trim()) {
    errorInfo.value = { code: "XMBC_CONFIG_XML_INVALID", message: "请输入或选择 XMBC 配置文件（XMBCSettings.xml）路径" };
    return;
  }
  previewing.value = true;
  errorInfo.value = null;
  preview.value = null;
  for (const key of Object.keys(selected)) delete selected[key];
  try {
    const p = await invokeCommand("preview_xmbc_config_file", { path: path.value.trim() });
    preview.value = p;
    // 默认只勾选可导入且未在 XMBC 中禁用（active="false"）的绑定；禁用项保留展示，需用户手动勾选
    for (const prof of p.profiles) {
      for (const b of prof.bindings) {
        selected[b.key] = b.importable && !b.disabledInXmbc && b.defaultSelected !== false;
      }
    }
  } catch (e) {
    const err = toApiError(e);
    errorInfo.value = { code: err.code, message: err.message };
  } finally {
    previewing.value = false;
  }
}

function selectAllImportable() {
  if (!preview.value) return;
  for (const p of preview.value.profiles) {
    for (const b of p.bindings) selected[b.key] = b.importable;
  }
}

function selectEnabledOnly() {
  if (!preview.value) return;
  for (const p of preview.value.profiles) {
    for (const b of p.bindings) {
      selected[b.key] = b.importable && !b.disabledInXmbc && b.defaultSelected !== false;
    }
  }
}

function clearSelection() {
  for (const key of Object.keys(selected)) selected[key] = false;
}

async function runCommit() {
  if (!preview.value) return;
  const keys = selectedKeys.value;
  if (keys.length === 0) {
    errorInfo.value = { code: "CONFIG_SCHEMA_INVALID", message: "请至少勾选 1 个可导入的绑定" };
    return;
  }
  committing.value = true;
  errorInfo.value = null;
  try {
    const result = await invokeCommand("commit_xmbc_config_import", {
      previewToken: preview.value.previewToken,
      selections: keys,
    });
    await Promise.all([engineStore.refreshMacros(), engineStore.refreshProfiles()]);
    message.success(
      `XMBC 配置已导入：新增 ${result.importedProfileIds.length} 个方案、${result.importedMacroIds.length} 个宏、${result.importedBindingCount} 个绑定（未自动切换或运行）`,
    );
    emit("imported");
    emit("update:show", false);
  } catch (e) {
    const err = toApiError(e);
    if (err.code === "IMPORT_PREVIEW_NOT_FOUND") {
      preview.value = null;
      errorInfo.value = {
        code: err.code,
        message: "预览 Token 已过期或已消费，请重新选择文件并点击「预览 XMBC 配置」。",
      };
    } else if (err.code === "EXTERNAL_LAUNCH_NOT_AUTHORIZED") {
      errorInfo.value = {
        code: err.code,
        message: `${err.message}（请先到「设置 → 外部程序启动（高风险）」完成两步确认授权并开启总开关，然后重新预览并提交）`,
      };
    } else {
      errorInfo.value = { code: err.code, message: err.message };
    }
  } finally {
    committing.value = false;
  }
}
</script>

<template>
  <NModal
    :show="show"
    preset="card"
    title="导入 XMBC 完整配置（XMBCSettings.xml）"
    style="width: 880px; max-width: 95vw"
    :mask-closable="false"
    @update:show="(v: boolean) => emit('update:show', v)"
  >
    <div class="stack" style="gap: 12px">
      <div>
        <div class="field-label">XMBC 配置文件路径（.xml，支持 2.x 版本如 2.20.5）</div>
        <div class="form-row" style="margin-bottom: 4px">
          <NInput
            v-model:value="path"
            style="flex: 1 1 220px; min-width: 0"
            placeholder="例如：C:\Users\你的用户名\Documents\XMBCSettings.xml"
            clearable
            @keyup.enter="runPreview"
          />
          <NButton secondary style="flex-shrink: 0" @click="chooseFile">选择文件…</NButton>
        </div>
        <div class="muted small-text">
          只读解析 XML（禁用 DTD/外部实体，大小上限 10 MiB）；&lt;Default&gt; 与各应用/层拆分为独立方案，应用进程名自动写入「按应用自动切换」规则；不会自动切换方案或运行宏。
        </div>
      </div>

      <div class="btn-row">
        <NButton type="primary" secondary :loading="previewing" @click="runPreview">
          预览 XMBC 配置
        </NButton>
        <span class="muted small-text">先预览确认后导入；导入仅消费后端缓存的预览快照，不重读磁盘文件。</span>
      </div>

      <NAlert v-if="errorInfo" type="error" :title="`操作未完成（${errorInfo.code}）`" :bordered="false">
        {{ errorInfo.message }}
      </NAlert>

      <template v-if="preview">
        <div style="max-height: 62vh; overflow: auto; padding-right: 4px" class="stack">
          <div class="panel" style="background: #f8fafc; padding: 12px 14px">
            <div class="row-between" style="flex-wrap: wrap; gap: 6px">
              <strong>预览结果 · XMBC {{ preview.xmbcVersion }}</strong>
              <span class="muted small-text">{{ preview.fileName }}</span>
            </div>
            <div class="stats-grid" style="margin-top: 10px">
              <div class="stat-card" style="padding: 8px">
                <div class="stat-label">方案</div>
                <div class="stat-value" style="font-size: 18px">{{ preview.summary.profiles }}</div>
              </div>
              <div class="stat-card" style="padding: 8px">
                <div class="stat-label">绑定</div>
                <div class="stat-value" style="font-size: 18px">{{ preview.summary.bindings }}</div>
              </div>
              <div class="stat-card" style="padding: 8px">
                <div class="stat-label">可导入宏</div>
                <div class="stat-value" style="font-size: 18px">{{ preview.summary.macros }}</div>
              </div>
              <div class="stat-card" style="padding: 8px">
                <div class="stat-label">阻塞</div>
                <div class="stat-value" style="font-size: 18px">{{ preview.summary.blocked }}</div>
              </div>
              <div class="stat-card" style="padding: 8px">
                <div class="stat-label">不支持条目</div>
                <div class="stat-value" style="font-size: 18px">{{ preview.summary.unsupported }}</div>
              </div>
            </div>
            <div class="btn-row" style="margin-top: 8px">
              <NButton size="tiny" secondary @click="selectAllImportable">
                全选可导入（{{ allImportableCount }}）
              </NButton>
              <NButton size="tiny" secondary @click="selectEnabledOnly">仅选 XMBC 启用项</NButton>
              <NButton size="tiny" secondary @click="clearSelection">全不选</NButton>
              <span class="muted small-text">已选 {{ selectedKeys.length }} 项</span>
            </div>
          </div>

          <DiagnosticList v-if="preview.diagnostics.length > 0" :diagnostics="preview.diagnostics" />

          <div v-for="p in preview.profiles" :key="p.key" class="panel" style="padding: 10px 12px; box-shadow: none">
            <div class="row-between" style="flex-wrap: wrap; gap: 6px">
              <div class="tag-row">
                <strong class="small-text">{{ p.name }}</strong>
                <NTag size="tiny" type="info">第 {{ p.sourceLayer + 1 }} 层</NTag>
                <NTag v-if="p.sourceApplication" size="tiny">{{ p.sourceApplication }}</NTag>
                <NTag size="tiny" :type="p.importable ? 'success' : 'default'">
                  {{ p.macroCount }} 个可导入宏
                </NTag>
              </div>
              <span v-if="p.processRule.length > 0" class="muted small-text">
                进程规则：{{ p.processRule.join(" / ") }}
              </span>
            </div>

            <div v-if="p.bindings.length === 0" class="muted small-text" style="margin-top: 6px">
              该方案没有模拟按键绑定（导入时将保留空方案占位，可在方案页自行添加绑定）
            </div>

            <div v-for="b in p.bindings" :key="b.key" style="margin-top: 8px; padding: 8px; background: #f8fafc; border-radius: 6px">
              <div class="row-between" style="align-items: flex-start; gap: 8px">
                <NCheckbox v-model:checked="selected[b.key]" :disabled="!b.importable">
                  <span class="small-text" style="font-weight: 600">
                    {{ b.button }} → 宏「{{ b.macroName }}」{{ b.desc ? `（${b.desc}）` : "" }}
                  </span>
                </NCheckbox>
                <div class="tag-row" style="gap: 4px; flex-wrap: wrap">
                  <NTag
                    v-for="(t, idx) in bindingTags(b)"
                    :key="idx"
                    size="tiny"
                    :type="t.type"
                    :bordered="false"
                  >
                    {{ t.label }}
                  </NTag>
                </div>
              </div>
              <div class="mono small-text" style="margin-top: 4px; word-break: break-all">
                原 keys：{{ b.keysSource || "（空）" }}
              </div>
              <DiagnosticList v-if="b.diagnostics.length > 0" :diagnostics="b.diagnostics" />
            </div>

            <DiagnosticList v-if="p.diagnostics.length > 0" :diagnostics="p.diagnostics" />
          </div>

          <div v-if="preview.unsupported.length > 0" class="panel" style="padding: 10px 12px; box-shadow: none">
            <details>
              <summary class="small-text" style="cursor: pointer; font-weight: 600">
                兼容报告：{{ preview.unsupported.length }} 个不支持条目（Tilt/Wheel、原生动作码、mts 等，未导入）
              </summary>
              <div style="max-height: 220px; overflow: auto; margin-top: 8px">
                <div
                  v-for="(u, idx) in preview.unsupported"
                  :key="idx"
                  class="small-text"
                  style="padding: 4px 0; border-bottom: 1px solid #eef2f7"
                >
                  <NTag size="tiny" :bordered="false">{{ u.category }}</NTag>
                  <span style="margin-left: 6px">
                    {{ u.profileName }} · 第 {{ u.sourceLayer + 1 }} 层 · {{ u.button }}
                    <template v-if="u.actionCode !== undefined && u.actionCode !== null">
                      · action={{ u.actionCode }}
                    </template>
                    <template v-if="u.desc"> · {{ u.desc }}</template>
                  </span>
                  <div class="muted">{{ u.reason }}</div>
                </div>
              </div>
            </details>
          </div>
        </div>

        <div class="btn-row">
          <NButton
            type="primary"
            :loading="committing"
            :disabled="selectedKeys.length === 0"
            @click="runCommit"
          >
            导入选中项（{{ selectedKeys.length }} 个绑定）
          </NButton>
          <NButton secondary :disabled="committing" @click="emit('update:show', false)">取消</NButton>
          <span class="muted small-text">导入为事务性追加新批次（不覆盖现有方案/宏，名称自动去重），不自动切换或运行。</span>
        </div>
      </template>
    </div>
  </NModal>
</template>
