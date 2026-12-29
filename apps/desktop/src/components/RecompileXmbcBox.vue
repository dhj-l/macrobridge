<script setup lang="ts">
import { ref, watch } from "vue";
import { NAlert, NButton, useDialog, useMessage } from "naive-ui";
import { invokeCommand, toApiError, type Diagnostic, type MacroDetailDto } from "../api";
import { extractDiagnostics } from "../utils/diagnostics";
import DiagnosticList from "./DiagnosticList.vue";

const props = withDefaults(
  defineProps<{
    macroId: string;
    initialSource: string;
    hasDraftChanges?: boolean;
    buttonLabel?: string;
  }>(),
  {
    hasDraftChanges: false,
    buttonLabel: "从 XMBC 文本重新编译",
  },
);

const emit = defineEmits<{
  recompiled: [detail: MacroDetailDto];
}>();

const dialog = useDialog();
const message = useMessage();

const source = ref(props.initialSource);
const loading = ref(false);
const errorInfo = ref<{ code: string; message: string; diagnostics: Diagnostic[] } | null>(null);

watch(
  () => [props.macroId, props.initialSource] as const,
  () => {
    source.value = props.initialSource;
    errorInfo.value = null;
  },
);

async function doRecompile() {
  if (!source.value.trim()) {
    message.warning("请输入 XMBC SimKeys 文本后再编译");
    return;
  }
  loading.value = true;
  errorInfo.value = null;
  try {
    const detail = await invokeCommand("recompile_macro_from_xmbc", {
      id: props.macroId,
      source: source.value,
    });
    source.value = detail.sourceText ?? source.value;
    emit("recompiled", detail);
    message.success(`重新编译成功，revision 已更新为 ${detail.revision}（所有引用此宏的方案共享新正文）`);
  } catch (e) {
    const err = toApiError(e);
    errorInfo.value = {
      code: err.code,
      message: err.message,
      diagnostics: extractDiagnostics(err.details),
    };
  } finally {
    loading.value = false;
  }
}

function onClickRecompile() {
  if (props.hasDraftChanges) {
    dialog.warning({
      title: "覆盖当前未应用的步骤草稿？",
      content:
        "将以文本内容重新编译 IR，覆盖当前未应用步骤草稿（仅在重新编译成功时生效；若编译失败，当前草稿与已保存旧版本均保持不变）。是否继续？",
      positiveText: "确认重新编译",
      negativeText: "取消",
      onPositiveClick: () => {
        void doRecompile();
      },
    });
  } else {
    void doRecompile();
  }
}
</script>

<template>
  <div class="stack" style="gap: 8px">
    <textarea
      v-model="source"
      class="mono-textarea"
      style="
        width: 100%;
        min-height: 110px;
        padding: 10px 12px;
        border: 1px solid #cbd5e1;
        border-radius: 8px;
        font: 13px/1.6 Consolas, monospace;
        resize: vertical;
      "
      placeholder="输入 XMBC SimKeys 文本，例如：{CTRL}C{WAITMS:100}{CTRL}V"
      spellcheck="false"
    />
    <div class="row-between">
      <span class="muted small-text">
        重新编译会直接替换宏 IR 并递增 revision；若成功，所有引用此宏的方案将使用新版本。
      </span>
      <NButton size="small" type="primary" secondary :loading="loading" @click="onClickRecompile">
        {{ buttonLabel }}
      </NButton>
    </div>
    <NAlert
      v-if="errorInfo"
      type="error"
      :title="`重新编译失败（${errorInfo.code}）— 已保留旧运行版本`"
      :bordered="false"
    >
      <div>{{ errorInfo.message }}</div>
      <DiagnosticList :diagnostics="errorInfo.diagnostics" />
    </NAlert>
  </div>
</template>
