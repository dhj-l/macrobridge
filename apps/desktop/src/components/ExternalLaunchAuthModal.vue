<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { NAlert, NButton, NCheckbox, NInput, NModal, NSwitch, NTag, useMessage } from "naive-ui";
import {
  invokeCommand,
  toApiError,
  type AppSettings,
  type ExternalLaunchAuthorizationPreviewDto,
} from "../api";

/**
 * 高风险「外部程序启动」两步确认授权弹窗（V1.2）。
 *
 * 步骤 1：输入/确认完整绝对 .exe 路径 → 调 `prepare_external_launch_authorization` 做后端校验与规范化（不落盘）。
 * 步骤 2：完整展示规范化路径、文件名、大小与风险提示，用户勾选「我已知晓风险」后再点确认 → 调
 * `authorize_external_launch`；可同时显式开启总开关（`set_external_launch_enabled`）。
 * 取消/关闭绝不调用任何后端写命令，绝不使用 `window.confirm`。
 */
const props = withDefaults(
  defineProps<{
    show: boolean;
    /** 需要授权的路径队列；为空时表示仅需用户确认开启总开关（不新增路径授权）。 */
    paths?: string[];
    /** 弹窗顶部说明（例如来自哪次导入尝试）。 */
    sourceHint?: string;
    /** true 且无待授权路径时进入「仅确认开启总开关」模式。 */
    enableOnly?: boolean;
  }>(),
  {
    paths: () => [],
    sourceHint: "",
    enableOnly: false,
  },
);

const emit = defineEmits<{
  "update:show": [value: boolean];
  authorized: [settings: AppSettings];
}>();

const message = useMessage();

const queue = ref<string[]>([]);
const currentPath = ref("");
const preview = ref<ExternalLaunchAuthorizationPreviewDto | null>(null);
const acknowledged = ref(false);
const enableMaster = ref(true);
const preparing = ref(false);
const authorizing = ref(false);
const errorText = ref("");
const latestSettings = ref<AppSettings | null>(null);

const enableOnly = computed(() => props.enableOnly && queue.value.length === 0);
const currentIndex = computed(() => Math.max(0, (props.paths?.length ?? 0) - queue.value.length + 1));
const canPrepare = computed(() => currentPath.value.trim().length > 0 && !preparing.value);
const canConfirm = computed(
  () =>
    acknowledged.value &&
    (enableOnly.value || preview.value !== null) &&
    !authorizing.value &&
    !preparing.value,
);

function resetState() {
  queue.value = [];
  currentPath.value = "";
  preview.value = null;
  acknowledged.value = false;
  enableMaster.value = true;
  errorText.value = "";
  latestSettings.value = null;
}

function initFromProps() {
  resetState();
  const list = (props.paths ?? []).map((p) => p.trim()).filter((p) => p.length > 0);
  queue.value = [...new Set(list)];
  if (queue.value.length > 0) {
    currentPath.value = queue.value[0];
  }
}

watch(
  () => props.show,
  (visible) => {
    if (visible) initFromProps();
  },
  { immediate: true },
);

function close() {
  emit("update:show", false);
}

async function doPrepare() {
  errorText.value = "";
  preview.value = null;
  acknowledged.value = false;
  preparing.value = true;
  try {
    const res = await invokeCommand("prepare_external_launch_authorization", {
      path: currentPath.value.trim(),
    });
    preview.value = res;
  } catch (e) {
    const err = toApiError(e);
    errorText.value = `${err.code}：${err.message}`;
  } finally {
    preparing.value = false;
  }
}

function backToEdit() {
  preview.value = null;
  acknowledged.value = false;
  errorText.value = "";
}

async function finalizeWithSettings(settings: AppSettings) {
  latestSettings.value = settings;
  if (queue.value.length === 0) {
    emit("authorized", settings);
    emit("update:show", false);
    resetState();
  } else {
    currentPath.value = queue.value[0];
    preview.value = null;
    acknowledged.value = false;
    errorText.value = "";
    enableMaster.value = true;
    message.info(`还剩 ${queue.value.length} 个路径需要逐个确认授权`);
  }
}

async function doConfirmAuthorize() {
  if (!canConfirm.value) return;
  errorText.value = "";
  authorizing.value = true;
  try {
    let settings: AppSettings;
    if (enableOnly.value) {
      settings = await invokeCommand("set_external_launch_enabled", { enabled: true });
    } else {
      const p = preview.value;
      if (!p) return;
      settings = await invokeCommand("authorize_external_launch", {
        path: p.normalizedPath,
      });
      if (enableMaster.value && !settings.externalLaunchEnabled) {
        settings = await invokeCommand("set_external_launch_enabled", { enabled: true });
      }
      queue.value = queue.value.slice(1);
    }
    await finalizeWithSettings(settings);
  } catch (e) {
    const err = toApiError(e);
    errorText.value = `${err.code}：${err.message}`;
  } finally {
    authorizing.value = false;
  }
}

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} 字节`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}
</script>

<template>
  <NModal
    :show="show"
    preset="card"
    style="width: 680px; max-width: 94vw"
    :title="enableOnly ? '开启外部程序启动总开关（高风险）' : '授权外部程序启动（两步确认）'"
    :mask-closable="false"
    :close-on-esc="false"
    @update:show="(v: boolean) => emit('update:show', v)"
  >
    <div class="stack" style="gap: 10px">
      <NAlert type="warning" :bordered="false">
        <div>
          外部程序启动能力默认关闭，且必须同时满足「总开关开启 + 路径在允许列表 + 运行时文件校验通过」。
          授权的路径会被任何已保存的宏在运行时启动（不会再次弹窗确认），请仅授权你完全信任的固定路径 `.exe`。
        </div>
        <div v-if="sourceHint" class="small-text" style="margin-top: 4px">{{ sourceHint }}</div>
      </NAlert>

      <!-- 模式 A：仅需确认开启总开关 -->
      <template v-if="enableOnly">
        <NAlert type="info" :bordered="false">
          「外部程序启动」总开关当前处于关闭状态。开启后，宏中已授权路径的
          <span class="mono">launch_app</span> 节点才会被允许执行；未授权路径仍会被运行时拒绝。
        </NAlert>
        <NCheckbox v-model:checked="acknowledged">
          我已知晓风险：开启后，已授权路径的外部程序会在宏运行时被启动，且不再逐次确认
        </NCheckbox>
      </template>

      <!-- 模式 B：逐个路径两步确认 -->
      <template v-else>
        <div class="tag-row">
          <NTag type="error" size="small" :bordered="false">高风险</NTag>
          <span class="small-text muted">
            {{
              queue.length > 1 || currentIndex > 1
                ? `第 ${currentIndex} 个 / 共需确认 ${currentIndex + queue.length - 1} 个路径`
                : "新增授权路径"
            }}
          </span>
        </div>

        <template v-if="!preview">
          <div class="field-label">步骤 1 / 2：填写完整绝对 .exe 路径并校验（不会落盘）</div>
          <div class="btn-row" style="align-items: center">
            <NInput
              v-model:value="currentPath"
              size="small"
              placeholder="例如 C:\Tools\App.exe（不支持相对路径、裸 exe 名、命令行参数、UNC 路径）"
              style="flex: 1; min-width: 0"
              @keyup.enter="doPrepare"
            />
            <NButton
              type="primary"
              size="small"
              :loading="preparing"
              :disabled="!canPrepare"
              @click="doPrepare"
            >
              校验路径
            </NButton>
          </div>
        </template>

        <template v-else>
          <div class="field-label">步骤 2 / 2：核对完整规范化路径与风险，勾选后再次确认</div>
          <div class="panel" style="box-shadow: none; padding: 10px 12px; margin: 0">
            <div class="kv-row"><span class="kv-key">完整规范化路径</span><span class="kv-val mono">{{ preview.normalizedPath }}</span></div>
            <div class="kv-row"><span class="kv-key">文件名</span><span class="kv-val">{{ preview.fileName }}</span></div>
            <div class="kv-row"><span class="kv-key">文件大小</span><span class="kv-val">{{ formatSize(preview.fileSizeBytes) }}</span></div>
          </div>
          <NAlert type="error" :bordered="false">
            <div style="font-weight: 600">风险提示</div>
            <div>{{ preview.warning }}</div>
            <div style="margin-top: 4px">
              确认后，该程序可被任何已保存的宏在你不知情时启动；如不再需要，可在「设置 → 外部程序启动（高风险）」中逐条撤销。
            </div>
          </NAlert>
          <NCheckbox v-model:checked="acknowledged">
            我已知晓风险，确认将上述完整路径加入「允许启动的外部程序」列表
          </NCheckbox>
          <div class="tag-row" style="align-items: center">
            <NSwitch v-model:value="enableMaster" size="small" />
            <span class="small-text">同时开启「外部程序启动」总开关（否则仅加入列表、运行时仍会被拒绝）</span>
          </div>
          <div class="btn-row">
            <NButton size="small" secondary :disabled="authorizing" @click="backToEdit">
              返回修改路径
            </NButton>
          </div>
        </template>
      </template>

      <NAlert v-if="errorText" type="error" :bordered="false">{{ errorText }}</NAlert>

      <div class="btn-row" style="justify-content: flex-end; margin-top: 4px">
        <NButton size="small" secondary :disabled="authorizing" @click="close">取消（不做任何更改）</NButton>
        <NButton
          type="error"
          size="small"
          :loading="authorizing"
          :disabled="!canConfirm"
          @click="doConfirmAuthorize"
        >
          {{ enableOnly ? "确认开启总开关" : "第二步：确认授权该路径" }}
        </NButton>
      </div>
    </div>
  </NModal>
</template>
