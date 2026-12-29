<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { NAlert, NButton, NSwitch, NTag, useMessage } from "naive-ui";
import { invokeCommand, toApiError, type ExportXmbcDto, type MacroDetailDto } from "../api";
import { copyTextToClipboard, downloadUtf8Text } from "../utils/platform";
import RecompileXmbcBox from "./RecompileXmbcBox.vue";
import DiagnosticList from "./DiagnosticList.vue";

const props = defineProps<{
  macro: MacroDetailDto;
  hasDraftChanges?: boolean;
}>();

const emit = defineEmits<{
  recompiled: [detail: MacroDetailDto];
  locateNode: [nodePath: string];
}>();

const message = useMessage();

const loading = ref(false);
const result = ref<ExportXmbcDto | null>(null);
const editMode = ref(false);
const editableText = ref("");

const liveByteLength = computed(
  () => new TextEncoder().encode(editableText.value).length,
);

async function loadExport() {
  loading.value = true;
  try {
    const r = await invokeCommand("export_macro_xmbc", { id: props.macro.id });
    result.value = r;
    editableText.value = r.text ?? "";
  } catch (e) {
    const err = toApiError(e);
    message.error(`导出预览失败（${err.code}）：${err.message}`);
    result.value = null;
  } finally {
    loading.value = false;
  }
}

onMounted(() => {
  void loadExport();
});

watch(
  () => [props.macro.id, props.macro.revision] as const,
  () => {
    editMode.value = false;
    void loadExport();
  },
);

async function onCopy() {
  const ok = await copyTextToClipboard(editableText.value);
  if (ok) message.success("XMBC 文本已复制到剪贴板");
  else message.warning("自动复制受浏览器权限限制，请全选文本手动复制（Ctrl+C）");
}

function onDownloadTxt() {
  // 纯前端 Blob + <a download> 导出 UTF-8 文本文件，无需新增任何 IPC 命令（浏览器与 WebView2 均支持）
  const safeName = props.macro.name.replace(/[\\/:*?"<>|]/g, "_");
  downloadUtf8Text(`${safeName}.txt`, editableText.value);
  message.success(`已触发 .txt（UTF-8）下载：${safeName}.txt`);
}
</script>

<template>
  <div class="stack">
    <NAlert v-if="hasDraftChanges" type="warning" :bordered="false">
      当前步骤编辑器中存在未应用的草稿修改。XMBC 导出基于已保存生效版本（revision {{ macro.revision }}）生成，请先在「步骤编辑」中应用修改。
    </NAlert>

    <div class="row-between">
      <div class="tag-row">
        <NTag v-if="result?.ok" type="success">可导出为纯 XMBC SimKeys</NTag>
        <NTag v-else-if="result && !result.ok" type="warning">部分节点超出纯 XMBC 表达能力</NTag>
        <span class="muted small-text">按需调用 export_macro_xmbc 生成，绝不截断循环导出一半</span>
      </div>
      <NButton size="small" secondary :loading="loading" @click="loadExport">刷新导出预览</NButton>
    </div>

    <div v-if="loading" class="panel muted" style="text-align: center">正在生成 XMBC 导出预览…</div>

    <template v-else-if="result">
      <!-- 可导出 -->
      <template v-if="result.ok">
        <div class="field-block" style="margin-bottom: 0">
          <div class="row-between" style="margin-bottom: 6px">
            <div class="tag-row">
              <span class="field-label" style="margin-bottom: 0">XMBC SimKeys 文本</span>
              <span class="muted small-text">
                原始 {{ result.byteLength }} 字节 · 当前文本 {{ liveByteLength }} 字节（UTF-8）
              </span>
            </div>
            <div class="tag-row">
              <span class="small-text muted">允许编辑文本</span>
              <NSwitch v-model:value="editMode" size="small" />
            </div>
          </div>
          <NInput
            v-model:value="editableText"
            type="textarea"
            class="mono-textarea"
            :readonly="!editMode"
            :autosize="{ minRows: 6, maxRows: 16 }"
          />
        </div>

        <div class="btn-row">
          <NButton size="small" secondary @click="onCopy">复制到剪贴板</NButton>
          <NButton size="small" type="primary" secondary @click="onDownloadTxt">
            导出 .txt（UTF-8）
          </NButton>
          <NButton
            v-if="editMode"
            size="small"
            quaternary
            @click="editableText = result.text ?? ''"
          >
            还原为导出文本
          </NButton>
        </div>

        <DiagnosticList
          v-if="result.diagnostics.filter((d) => d.code !== 'MOCK_PREVIEW_NOTE').length > 0"
          :diagnostics="result.diagnostics.filter((d) => d.code !== 'MOCK_PREVIEW_NOTE')"
        />
        <div v-if="result.diagnostics.some((d) => d.code === 'MOCK_PREVIEW_NOTE')" class="muted small-text">
          注：浏览器 Mock 下展示的是简化导出预览；连接 Rust 后端后由 source-xmbc 导出器按官方白名单生成确定性文本。
        </div>

        <div class="panel" style="background: #f8fafc">
          <div class="field-label">从编辑后的 XMBC 重新编译</div>
          <RecompileXmbcBox
            :macro-id="macro.id"
            :initial-source="editableText"
            :has-draft-changes="hasDraftChanges"
            button-label="从编辑后的 XMBC 重新编译"
            @recompiled="(d) => emit('recompiled', d)"
          />
        </div>
      </template>

      <!-- 不可导出 -->
      <template v-else>
        <NAlert type="warning" title="无法完整导出为纯 XMBC 文本 — 不影响本软件直接运行" :bordered="false">
          {{ result.message || "以下 IR 节点超出纯 XMBC SimKeys 文本表达能力，导出器已拒绝生成不完整文本（绝不截断导出一半）。您可以继续在 MacroBridge 中正常绑定与运行此宏。" }}
        </NAlert>
        <div class="panel" style="padding: 12px 14px">
          <div class="field-label">不可导出节点列表（点击节点路径可在步骤编辑器中定位）</div>
          <DiagnosticList :diagnostics="result.diagnostics" />
          <div class="btn-row" style="margin-top: 10px">
            <NButton
              v-for="(d, i) in result.diagnostics.filter((x) => x.nodePath != null)"
              :key="i"
              size="tiny"
              secondary
              @click="emit('locateNode', d.nodePath ?? '')"
            >
              在步骤编辑器中定位 {{ d.nodePath === "" || d.nodePath === "root" ? "根节点" : d.nodePath }}
            </NButton>
          </div>
        </div>
      </template>
    </template>
  </div>
</template>
