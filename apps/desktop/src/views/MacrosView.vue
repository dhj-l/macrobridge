<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import {
  NAlert,
  NButton,
  NDropdown,
  NEmpty,
  NInput,
  NSelect,
  NTabPane,
  NTabs,
  NTag,
  NTooltip,
  useDialog,
  useMessage,
} from "naive-ui";
import {
  invokeCommand,
  toApiError,
  type MacroDetailDto,
  type MacroSourceKind,
} from "../api";
import { useEngineStore } from "../stores/engine";
import { extractMacroReferences } from "../utils/diagnostics";
import { sourceKindLabel, validateMacroName } from "../utils/labels";
import ImportBundleModal from "../components/ImportBundleModal.vue";
import RecorderModal from "../components/RecorderModal.vue";
import XmbcConfigImportModal from "../components/XmbcConfigImportModal.vue";
import MacroSourceTab from "../components/MacroSourceTab.vue";
import MacroStepsTab from "../components/MacroStepsTab.vue";
import MacroXmbcTab from "../components/MacroXmbcTab.vue";
import MacroTestTab from "../components/MacroTestTab.vue";
import UiIcon from "../components/UiIcon.vue";

const route = useRoute();
const router = useRouter();
const engineStore = useEngineStore();
const message = useMessage();
const dialog = useDialog();

const searchText = ref("");
const sourceFilter = ref<"all" | MacroSourceKind>("all");

const mode = ref<"detail" | "import">("import");
const selectedMacroId = ref<string | null>(null);
const macroDetail = ref<MacroDetailDto | null>(null);
const detailLoading = ref(false);
let loadSeq = 0;

const activeTab = ref<string>("source");
const draftDirty = ref(false);
const manualTemplateHint = ref(false);

const sourcePresetText = ref("");
const sourcePresetAdapter = ref("auto");
const sourcePanelKey = ref(0);

const locateNodePath = ref<string | null>(null);
const locateNonce = ref(0);

const importBundleOpen = ref(false);
const xmbcConfigImportOpen = ref(false);
const recorderOpen = ref(false);

const moreImportOptions = [
  { label: "配置包导入（预览合并）", key: "bundle" },
  { label: "导入 XMBC 配置（XMBCSettings.xml）", key: "xmbc" },
  { label: "按键录制（录制为宏）", key: "record" },
];

function onMoreImportSelect(key: string) {
  if (key === "bundle") importBundleOpen.value = true;
  else if (key === "xmbc") xmbcConfigImportOpen.value = true;
  else if (key === "record") recorderOpen.value = true;
}

function onXmbcConfigImported() {
  void engineStore.refreshMacros();
  void engineStore.refreshProfiles();
}

function onRecordedMacroSaved() {
  void engineStore.refreshMacros();
  void engineStore.refreshProfiles();
}
const renameName = ref("");
const mutating = ref(false);

const isRuntimeMacro = computed(
  () => (macroDetail.value?.executionMode ?? "staticIr") === "luaRuntime",
);

const sourceFilterOptions = [
  { label: "全部来源", value: "all" },
  { label: "XMBC", value: "xmbc" },
  { label: "罗技 G HUB Lua", value: "ghubLua" },
  { label: "按键录制", value: "recorded" },
  { label: "手动编辑", value: "manual" },
];

const filteredMacros = computed(() => {
  const kw = searchText.value.trim().toLowerCase();
  return engineStore.macros.filter((m) => {
    if (sourceFilter.value !== "all" && m.sourceKind !== sourceFilter.value) {
      return false;
    }
    if (
      kw &&
      !m.name.toLowerCase().includes(kw) &&
      !(m.notes || "").toLowerCase().includes(kw)
    ) {
      return false;
    }
    return true;
  });
});

function macroTypeTagType(kind: MacroSourceKind): "info" | "warning" | "success" | "default" {
  if (kind === "xmbc") return "info";
  if (kind === "ghubLua") return "warning";
  if (kind === "recorded") return "success";
  if (kind === "manual") return "info";
  return "default";
}

async function selectMacroById(id: string, targetTab?: string) {
  mode.value = "detail";
  selectedMacroId.value = id;
  manualTemplateHint.value = false;
  if (targetTab) activeTab.value = targetTab;
  detailLoading.value = true;
  const seq = ++loadSeq;
  try {
    const detail = await invokeCommand("get_macro", { id });
    if (seq !== loadSeq || selectedMacroId.value !== id) return;
    macroDetail.value = detail;
    renameName.value = detail.name;
  } catch (e) {
    const err = toApiError(e);
    message.error(`加载宏详情失败（${err.code}）：${err.message}`);
    if (selectedMacroId.value === id) {
      mode.value = "import";
      macroDetail.value = null;
      selectedMacroId.value = null;
    }
  } finally {
    if (seq === loadSeq) detailLoading.value = false;
  }
}

function onSelectMacroInList(id: string) {
  void selectMacroById(id, activeTab.value === "source" ? undefined : activeTab.value);
  void router.replace({ path: "/macros", query: { id } });
}

function enterImportMode(presetText: string, presetAdapter: string, manualGuide: boolean) {
  mode.value = "import";
  selectedMacroId.value = null;
  macroDetail.value = null;
  draftDirty.value = false;
  loadSeq += 1;
  manualTemplateHint.value = manualGuide;
  sourcePresetText.value = presetText;
  sourcePresetAdapter.value = presetAdapter;
  sourcePanelKey.value += 1;
  activeTab.value = "source";
  void router.replace({ path: "/macros" });
}

onMounted(async () => {
  if (!engineStore.initialized && !engineStore.initializing) {
    await engineStore.init();
  }
  const qid = route.query.id;
  if (typeof qid === "string" && qid) {
    await selectMacroById(qid, "steps");
  } else {
    // 默认进入导入/源码页（Tab A）
    mode.value = "import";
    activeTab.value = "source";
  }
});

watch(
  () => route.query.id,
  (qid) => {
    if (typeof qid === "string" && qid) {
      if (mode.value !== "detail" || selectedMacroId.value !== qid) {
        void selectMacroById(qid, "steps");
      }
    }
  },
);

function onMacroUpdated(detail: MacroDetailDto) {
  macroDetail.value = detail;
  renameName.value = detail.name;
  draftDirty.value = false;
  void engineStore.refreshMacros();
  void engineStore.refreshProfiles();
}

function onLocateNode(nodePath: string) {
  locateNodePath.value = nodePath;
  locateNonce.value += 1;
  activeTab.value = "steps";
}

async function renameCurrentMacro() {
  if (!macroDetail.value) return;
  const errText = validateMacroName(renameName.value);
  if (errText) {
    message.warning(errText);
    return;
  }
  mutating.value = true;
  try {
    const detail = await invokeCommand("rename_macro", {
      id: macroDetail.value.id,
      name: renameName.value.trim(),
    });
    macroDetail.value = detail;
    renameName.value = detail.name;
    await engineStore.refreshMacros();
    message.success("宏名称已保存");
  } catch (e) {
    const err = toApiError(e);
    message.error(`重命名失败（${err.code}）：${err.message}`);
  } finally {
    mutating.value = false;
  }
}

async function duplicateCurrentMacro() {
  if (!macroDetail.value) return;
  mutating.value = true;
  try {
    const copy = await invokeCommand("duplicate_macro", {
      id: macroDetail.value.id,
      newName: `${macroDetail.value.name} 副本`,
    });
    await engineStore.refreshMacros();
    await selectMacroById(copy.id, "steps");
    message.success(`已复制为独立宏副本「${copy.name}」（独立 UUID，与原宏互不影响）`);
  } catch (e) {
    const err = toApiError(e);
    message.error(`复制宏失败（${err.code}）：${err.message}`);
  } finally {
    mutating.value = false;
  }
}

async function doDeleteMacro(unbindReferences: boolean) {
  const current = macroDetail.value;
  if (!current) return;
  const id = current.id;
  try {
    await invokeCommand("delete_macro", { id, unbindReferences });
    await Promise.all([engineStore.refreshMacros(), engineStore.refreshProfiles()]);
    message.success(unbindReferences ? "已解除相关绑定引用并删除宏" : "宏已删除");
    macroDetail.value = null;
    selectedMacroId.value = null;
    mode.value = "import";
    draftDirty.value = false;
    await router.replace({ path: "/macros" });
  } catch (e) {
    const err = toApiError(e);
    if (err.code === "MACRO_IN_USE" && !unbindReferences) {
      const info = extractMacroReferences(err.details);
      const names =
        info.names.length > 0
          ? info.names.join("、")
          : current.referencingProfileNames.join("、") || "若干方案";
      dialog.warning({
        title: "该宏仍被方案绑定引用（MACRO_IN_USE）",
        content: `引用位置：${names}。为避免留下悬空宏引用，后端默认拒绝删除。\n\n您可以取消删除，或选择“解除这些引用并删除”（后台将事务性清理引用它的绑定规则后删除宏）。`,
        positiveText: "解除引用并删除",
        negativeText: "取消",
        onPositiveClick: () => {
          void doDeleteMacro(true);
        },
      });
    } else {
      message.error(`删除宏失败（${err.code}）：${err.message}`);
    }
  }
}
</script>

<template>
  <div class="page page--fixed">
    <div class="page-header">
      <div class="page-heading">
        <h1 class="page-title">宏库</h1>
        <p class="page-subtitle">
          宏是可复用的动作序列，不绑定固定按键；导入后在「方案配置」里绑定到鼠标按键或键盘热键即可使用。
        </p>
      </div>
    </div>

    <div class="macro-pane-layout">
      <!-- 左栏：宏列表 -->
      <aside class="pane macro-list-pane">
        <div class="pane-head">
          <h2 class="pane-title">
            宏列表
            <span class="pane-sub">{{ filteredMacros.length }} 个</span>
          </h2>
          <NButton size="small" type="primary" @click="enterImportMode('', 'auto', false)">
            <template #icon><UiIcon name="plus" :size="15" /></template>
            导入
          </NButton>
        </div>
        <div class="pane-tools">
          <NInput v-model:value="searchText" size="small" clearable placeholder="搜索宏名称 / 备注">
            <template #prefix><UiIcon name="search" :size="14" /></template>
          </NInput>
          <NSelect v-model:value="sourceFilter" size="small" :options="sourceFilterOptions" />
        </div>
        <div class="pane-body">
          <NEmpty
            v-if="filteredMacros.length === 0"
            description="没有匹配的宏"
            style="padding: 28px 0"
          />
          <div
            v-for="m in filteredMacros"
            :key="m.id"
            class="list-item-card"
            :class="{ 'is-selected': mode === 'detail' && selectedMacroId === m.id }"
            @click="onSelectMacroInList(m.id)"
          >
            <div class="row-between" style="gap: 6px">
              <strong class="macro-name">{{ m.name }}</strong>
            </div>
            <div class="macro-item-meta">
              <span v-if="m.executionMode === 'luaRuntime'">Lua 运行时</span>
              <span v-else>{{ m.nodeCount }} 节点</span>
              <span> · 被引用 {{ m.referenceCount }} 次</span>
              <span> · r{{ m.revision }}</span>
            </div>
            <div class="tag-row" style="margin-top: 6px">
              <NTag
                v-if="m.executionMode === 'luaRuntime'"
                size="tiny"
                type="warning"
                :bordered="false"
              >
                沙箱运行时
              </NTag>
              <NTag size="tiny" :type="macroTypeTagType(m.sourceKind)" :bordered="false">
                {{ sourceKindLabel(m.sourceKind) }}
              </NTag>
            </div>
          </div>
        </div>
        <div class="pane-foot macro-foot">
          <NButton size="small" secondary block @click="enterImportMode('{LMB}', 'xmbc.simkeys', true)">
            新建手动宏
          </NButton>
          <NDropdown :options="moreImportOptions" trigger="click" @select="onMoreImportSelect">
            <NButton size="small" quaternary block>更多导入方式</NButton>
          </NDropdown>
        </div>
      </aside>

      <!-- 右栏：详情 / 导入 -->
      <section class="pane macro-detail-pane">
        <div class="pane-body macro-detail-scroll">
          <!-- 导入模式头部 -->
          <div v-if="mode === 'import'" class="detail-head">
            <div class="detail-head-main">
              <h2 class="detail-title">导入新宏</h2>
              <p class="section-desc">
                粘贴源码并解析预览，确认后保存到宏库。预览不会运行，也不会改动现有宏。
              </p>
            </div>
          </div>

          <NAlert
            v-if="mode === 'import' && manualTemplateHint"
            type="info"
            title="新建手动宏：已预填基础模板"
            :bordered="false"
            style="margin-bottom: 12px"
          >
            下方已预填基础模板 <span class="mono">{LMB}</span> 并指定 XMBC SimKeys 适配器。先点击「解析预览」导入该模板，再进入「步骤编辑」自由增删、修改动作。
          </NAlert>

          <!-- 详情模式头部 -->
          <template v-else-if="mode === 'detail' && macroDetail">
            <div class="detail-head">
              <div class="detail-head-main">
                <div class="detail-title-row">
                  <h2 class="detail-title">{{ macroDetail.name }}</h2>
                  <NTag v-if="isRuntimeMacro" size="small" type="warning" :bordered="false">
                    Lua 运行时
                  </NTag>
                  <NTag size="small" type="info" :bordered="false">
                    revision {{ macroDetail.revision }}
                  </NTag>
                  <NTooltip>
                    <template #trigger>
                      <NTag size="small" :type="macroDetail.referenceCount > 0 ? 'warning' : 'default'" :bordered="false">
                        被引用 {{ macroDetail.referenceCount }} 次
                      </NTag>
                    </template>
                    <div style="max-width: 260px">
                      {{
                        macroDetail.referencingProfileNames.length > 0
                          ? "引用它的方案：" + macroDetail.referencingProfileNames.join("、")
                          : "当前未被任何方案引用"
                      }}
                    </div>
                  </NTooltip>
                </div>
                <p class="section-desc">
                  <template v-if="isRuntimeMacro">Lua 5.1 沙箱运行时，按事件动态执行，不转换为静态 IR</template>
                  <template v-else>IR 版本 v{{ macroDetail.irVersion }} · 节点数 {{ macroDetail.nodeCount }}</template>
                </p>
              </div>
              <div class="btn-row">
                <NButton size="small" secondary :loading="mutating" @click="duplicateCurrentMacro">
                  复制副本
                </NButton>
                <NButton size="small" type="error" secondary :loading="mutating" @click="doDeleteMacro(false)">
                  删除
                </NButton>
              </div>
            </div>

            <div class="detail-rename-row">
              <NInput
                v-model:value="renameName"
                size="small"
                style="width: 280px"
                placeholder="宏名称（≤128 字符）"
                @keyup.enter="renameCurrentMacro"
              />
              <NButton size="small" secondary :loading="mutating" @click="renameCurrentMacro">
                重命名
              </NButton>
            </div>
          </template>

          <div v-if="detailLoading" class="muted" style="padding: 24px; text-align: center">
            正在加载宏详情…
          </div>

          <NTabs v-else v-model:value="activeTab" type="line" animated>
            <NTabPane name="source" tab="源码与导入" display-directive="show:lazy">
              <MacroSourceTab
                :key="sourcePanelKey"
                :macro="mode === 'detail' ? macroDetail : null"
                :initial-source="sourcePresetText"
                :initial-adapter-mode="sourcePresetAdapter"
                :has-draft-changes="draftDirty"
                :adapters="engineStore.adapters"
                @imported="engineStore.refreshMacros()"
                @recompiled="onMacroUpdated"
                @select-macro="(id) => selectMacroById(id, 'steps')"
              />
            </NTabPane>

            <NTabPane name="steps" tab="步骤编辑" display-directive="show:lazy">
              <NAlert
                v-if="isRuntimeMacro"
                type="info"
                title="沙箱运行时脚本不支持静态步骤编辑"
                :bordered="false"
              >
                该宏为 G HUB Lua 运行时脚本（Lua 5.1 隔离沙箱），按 OnEvent 事件动态执行，不转换为静态 IR。
                请在「方案配置」中绑定触发键（如 X1/X2）后真机触发验证；脚本 OutputLogMessage 输出会显示在「运行监控」。
              </NAlert>
              <MacroStepsTab
                v-else-if="mode === 'detail' && macroDetail"
                :key="'steps-' + macroDetail.id"
                :macro="macroDetail"
                :locate-path="locateNodePath"
                :locate-nonce="locateNonce"
                @update:dirty="(v: boolean) => (draftDirty = v)"
                @applied="onMacroUpdated"
              />
              <NEmpty
                v-else
                description="当前处于导入模式，请先在左侧选择一个已导入的宏"
                style="padding: 32px 0"
              />
            </NTabPane>

            <NTabPane name="xmbc" tab="XMBC 预览" display-directive="show:lazy">
              <NAlert
                v-if="isRuntimeMacro"
                type="info"
                title="沙箱运行时脚本不支持 XMBC 导出"
                :bordered="false"
              >
                该宏按事件动态执行（含状态机/动态循环等），不是固定线性指令，无法无损导出为 XMBC 文本。
              </NAlert>
              <MacroXmbcTab
                v-else-if="mode === 'detail' && macroDetail"
                :key="'xmbc-' + macroDetail.id"
                :macro="macroDetail"
                :has-draft-changes="draftDirty"
                @recompiled="onMacroUpdated"
                @locate-node="onLocateNode"
              />
              <NEmpty v-else description="请先在左侧选择一个已导入的宏" style="padding: 32px 0" />
            </NTabPane>

            <NTabPane name="test" tab="测试与记录" display-directive="show:lazy">
              <NAlert
                v-if="isRuntimeMacro"
                type="info"
                title="运行时脚本请通过绑定触发键在目标窗口真机验证"
                :bordered="false"
              >
                沙箱运行时脚本依赖真实物理按键状态与 OnEvent 事件流，无法静态 DryRun 推演；
                请在「方案配置」绑定 X1/X2 等触发键后，开启总开关在目标窗口直接触发验证。
              </NAlert>
              <MacroTestTab
                v-else-if="mode === 'detail' && macroDetail"
                :key="'test-' + macroDetail.id"
                :macro="macroDetail"
              />
              <NEmpty v-else description="请先在左侧选择一个已导入的宏" style="padding: 32px 0" />
            </NTabPane>
          </NTabs>
        </div>
      </section>
    </div>

    <ImportBundleModal
      :show="importBundleOpen"
      @update:show="(v: boolean) => (importBundleOpen = v)"
      @imported="() => {}"
    />

    <XmbcConfigImportModal
      :show="xmbcConfigImportOpen"
      @update:show="(v: boolean) => (xmbcConfigImportOpen = v)"
      @imported="onXmbcConfigImported"
    />

    <RecorderModal
      :show="recorderOpen"
      @update:show="(v: boolean) => (recorderOpen = v)"
      @recorded="onRecordedMacroSaved"
    />
  </div>
</template>
