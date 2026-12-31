<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import {
  NAlert,
  NButton,
  NInput,
  NInputNumber,
  NModal,
  NSelect,
  NTag,
  useDialog,
  useMessage,
} from "naive-ui";
import {
  invokeCommand,
  toApiError,
  type CoordSpace,
  type Diagnostic,
  type IrNode,
  type IrProgram,
  type KeyRef,
  type LaunchStyle,
  type MacroDetailDto,
  type MacroMouseButton,
} from "../api";
import { useEngineStore } from "../stores/engine";
import {
  childPath,
  cloneIrProgram,
  cloneIrNode,
  copyIrNodeAtPath,
  createDefaultNode,
  cutIrNodeAtPath,
  insertAfterAtPath,
  insertIntoContainer,
  isContainerNode,
  isIrProgramEqual,
  moveAtPath,
  nodeAtPath,
  normalizeNodePath,
  parentPathOf,
  parsePathIndices,
  pasteIrAfter,
  pasteIrIntoContainer,
  removeAtPath,
  replaceNodeAtPath,
  flattenIr,
  validateIrDraftClient,
  type IrClipboard,
} from "../utils/irDraft";
import {
  IR_NODE_TYPE_LABELS,
  LAUNCH_STYLE_LABELS,
  irNodeLabel,
  mouseButtonLabel,
} from "../utils/labels";
import { extractDiagnostics } from "../utils/diagnostics";
import { raiseShortHoldMs } from "../utils/macroDuration";
import KeyRefEditor from "./KeyRefEditor.vue";
import DiagnosticList from "./DiagnosticList.vue";

const props = withDefaults(
  defineProps<{
    macro: MacroDetailDto;
    locatePath?: string | null;
    locateNonce?: number;
  }>(),
  {
    locatePath: null,
    locateNonce: 0,
  },
);

const emit = defineEmits<{
  "update:dirty": [value: boolean];
  applied: [detail: MacroDetailDto];
}>();

const message = useMessage();
const dialog = useDialog();
const engineStore = useEngineStore();

const draftProgram = ref<IrProgram>(cloneIrProgram(props.macro.program));
const selectedPath = ref<string>("");
const nodeForm = ref<IrNode>(createDefaultNode("delay_ms"));
const formSavedNote = ref(false);
const nodeFormErrors = ref<string[]>([]);

const applying = ref(false);
const applyError = ref<{
  code: string;
  message: string;
  diagnostics: Diagnostic[];
} | null>(null);

const dirty = computed(() => !isIrProgramEqual(draftProgram.value, props.macro.program));

watch(
  dirty,
  (v) => {
    emit("update:dirty", v);
  },
  { immediate: true },
);

const flatEntries = computed(() => flattenIr(draftProgram.value.root, true));

const selectedNode = computed(() =>
  nodeAtPath(draftProgram.value.root, selectedPath.value),
);

const isSelectedContainer = computed(() =>
  selectedNode.value ? isContainerNode(selectedNode.value) : false,
);

// ===== 块复制 / 剪切 / 粘贴（PRD V1.1-3；剪贴板仅存在组件内存中，不落盘） =====
const clipboard = ref<IrClipboard | null>(null);

const hasClipboard = computed(() => clipboard.value !== null);
const canPasteAfterSelected = computed(
  () => hasClipboard.value && selectedNode.value !== null,
);
const canPasteIntoSelected = computed(
  () => hasClipboard.value && isSelectedContainer.value,
);

const copyNodeTitle = computed(() =>
  selectedNode.value
    ? "复制所选节点及其全部子步骤到内存剪贴板（不修改草稿）"
    : "请先选中一个有效节点",
);
const cutNodeTitle = computed(() => {
  if (!selectedNode.value) return "请先选中一个有效节点";
  if (normalizeNodePath(selectedPath.value) === "") return "根节点不可剪切";
  return "剪切所选节点及其全部子步骤到内存剪贴板（从草稿中移除，可点击「放弃草稿」还原）";
});
const pasteAfterTitle = computed(() => {
  if (!hasClipboard.value) return "剪贴板为空：请先复制或剪切一个节点";
  if (!selectedNode.value) return "所选路径不存在，无法粘贴到其后";
  return clipboard.value?.mode === "cut"
    ? "将剪贴板（剪切，一次性）节点深拷贝后粘贴到所选节点之后（同父级同级插入），成功后清空剪贴板"
    : "将剪贴板节点深拷贝后粘贴到所选节点之后（同父级同级插入）";
});
const pasteIntoTitle = computed(() => {
  if (!hasClipboard.value) return "剪贴板为空：请先复制或剪切一个节点";
  if (!selectedNode.value) return "所选路径不存在，无法粘贴进容器";
  if (!isSelectedContainer.value) {
    return "所选节点不是容器节点（sequence / repeat_times），无法粘贴进容器";
  }
  return clipboard.value?.mode === "cut"
    ? "将剪贴板（剪切，一次性）节点深拷贝后粘贴到所选容器子步骤末尾，成功后清空剪贴板"
    : "将剪贴板节点深拷贝后粘贴到所选容器子步骤末尾";
});

function loadNodeFormFromSelection() {
  const found = nodeAtPath(draftProgram.value.root, selectedPath.value);
  nodeForm.value = found ? cloneIrNode(found) : createDefaultNode("sequence");
  nodeFormErrors.value = [];
  formSavedNote.value = false;
}

function findFirstSelectablePath(root: IrNode): string {
  const flat = flattenIr(root, false);
  return flat[0]?.path ?? "";
}

function nearestExistingPath(root: IrNode, candidate: string): string {
  let p = normalizeNodePath(candidate);
  while (true) {
    if (nodeAtPath(root, p)) return p;
    const parent = parentPathOf(p);
    if (parent === null) return "";
    p = parent;
  }
}

function resetDraftFromMacro() {
  draftProgram.value = cloneIrProgram(props.macro.program);
  selectedPath.value = findFirstSelectablePath(draftProgram.value.root);
  loadNodeFormFromSelection();
  applyError.value = null;
}

watch(
  () => [props.macro.id, props.macro.revision] as const,
  () => {
    resetDraftFromMacro();
  },
  { immediate: true },
);

// 切换宏 / 组件卸载时清空内存剪贴板，避免跨宏粘贴
watch(
  () => props.macro.id,
  () => {
    clipboard.value = null;
  },
);

onBeforeUnmount(() => {
  clipboard.value = null;
});

watch(selectedPath, () => {
  loadNodeFormFromSelection();
});

watch(
  () => [props.locatePath, props.locateNonce] as const,
  ([lp]) => {
    if (lp === null || lp === undefined) return;
    const p = normalizeNodePath(lp);
    if (nodeAtPath(draftProgram.value.root, p)) {
      selectedPath.value = p;
      loadNodeFormFromSelection();
    }
  },
);

const clientIssues = computed(() =>
  dirty.value ? validateIrDraftClient(draftProgram.value) : [],
);

function updateDraftRoot(newRoot: IrNode, nextSelected?: string) {
  draftProgram.value = { irVersion: draftProgram.value.irVersion, root: newRoot };
  if (nextSelected !== undefined) selectedPath.value = nextSelected;
  else selectedPath.value = nearestExistingPath(newRoot, selectedPath.value);
  loadNodeFormFromSelection();
}

function selectRow(path: string) {
  selectedPath.value = path;
  loadNodeFormFromSelection();
}

function saveNodeFormToDraft() {
  nodeFormErrors.value = [];
  // 单节点参数预检
  const issues = validateIrDraftClient({ irVersion: 1, root: nodeForm.value }).map(
    (i) => i.message,
  );
  if (issues.length > 0) {
    nodeFormErrors.value = issues;
    return;
  }
  try {
    const newRoot = replaceNodeAtPath(
      draftProgram.value.root,
      selectedPath.value,
      nodeForm.value,
    );
    updateDraftRoot(newRoot, selectedPath.value);
    formSavedNote.value = true;
    message.success("节点参数已写入本地草稿（尚未应用到宏）");
  } catch (e) {
    nodeFormErrors.value = [toApiError(e).message];
  }
}

const insertType = ref<IrNode["type"]>("delay_ms");
const insertOptions: { label: string; value: IrNode["type"] }[] = [
  { label: "键盘点击（key_tap）", value: "key_tap" },
  { label: "键盘按下（key_down）", value: "key_down" },
  { label: "键盘松开（key_up）", value: "key_up" },
  { label: "鼠标点击（mouse_click）", value: "mouse_click" },
  { label: "鼠标按下（mouse_down）", value: "mouse_down" },
  { label: "鼠标松开（mouse_up）", value: "mouse_up" },
  { label: "相对移动（mouse_move_relative）", value: "mouse_move_relative" },
  { label: "绝对移动（mouse_move_absolute）", value: "mouse_move_absolute" },
  { label: "垂直滚轮（mouse_wheel_vertical）", value: "mouse_wheel_vertical" },
  { label: "水平滚轮（mouse_wheel_horizontal）", value: "mouse_wheel_horizontal" },
  { label: "固定延迟（delay_ms）", value: "delay_ms" },
  { label: "随机延迟（random_delay_ms）", value: "random_delay_ms" },
  { label: "文本输入（type_text）", value: "type_text" },
  { label: "有限循环（repeat_times）", value: "repeat_times" },
  { label: "释放修饰键（release_modifiers）", value: "release_modifiers" },
  { label: "顺序子组（sequence）", value: "sequence" },
];

function effectiveInsertAnchor(): string {
  if (nodeAtPath(draftProgram.value.root, selectedPath.value)) {
    return selectedPath.value;
  }
  const flat = flattenIr(draftProgram.value.root, false);
  return flat[flat.length - 1]?.path ?? "";
}

function doInsertAfter() {
  try {
    const res = insertAfterAtPath(
      draftProgram.value.root,
      effectiveInsertAnchor(),
      createDefaultNode(insertType.value),
    );
    updateDraftRoot(res.root, res.path);
  } catch (e) {
    message.error(toApiError(e).message);
  }
}

function doInsertIntoContainer() {
  try {
    const target = isSelectedContainer.value ? selectedPath.value : "";
    const res = insertIntoContainer(
      draftProgram.value.root,
      target,
      createDefaultNode(insertType.value),
    );
    updateDraftRoot(res.root, res.path);
  } catch (e) {
    message.error(toApiError(e).message);
  }
}

/** 删除/剪切后挑选合理相邻路径：优先同父级前一个兄弟，否则父容器末尾，再否则首个可选节点。 */
function selectionAfterRemove(root: IrNode, normalizedRemovedPath: string): string {
  const idxList = parsePathIndices(normalizedRemovedPath);
  const lastIdx = idxList[idxList.length - 1];
  const parent = parentPathOf(normalizedRemovedPath) ?? "";
  const parentNode = nodeAtPath(root, parent);
  if (parentNode && isContainerNode(parentNode) && parentNode.steps.length > 0) {
    return childPath(parent, Math.min(Math.max(0, lastIdx - 1), parentNode.steps.length - 1));
  }
  return findFirstSelectablePath(root);
}

function doRemove(path: string) {
  const normalized = normalizeNodePath(path);
  if (normalized === "") {
    message.warning("根节点不可删除");
    return;
  }
  try {
    const res = removeAtPath(draftProgram.value.root, normalized);
    updateDraftRoot(res.root, selectionAfterRemove(res.root, normalized));
  } catch (e) {
    message.error(toApiError(e).message);
  }
}

function doCopyNode() {
  const target = normalizeNodePath(selectedPath.value);
  const res = copyIrNodeAtPath(draftProgram.value.root, target);
  if (!res.ok) {
    message.warning(res.error);
    return;
  }
  clipboard.value = res.clipboard;
  message.success(`已复制节点（路径 ${target || "根"}）及全部子步骤到内存剪贴板`);
}

function doCutNode() {
  const target = normalizeNodePath(selectedPath.value);
  const res = cutIrNodeAtPath(draftProgram.value.root, target);
  if (!res.ok) {
    message.warning(res.error);
    return;
  }
  const nextSelected = selectionAfterRemove(res.root, target);
  clipboard.value = res.clipboard;
  updateDraftRoot(res.root, nextSelected);
  message.success(`已剪切节点（原路径 ${target}）到内存剪贴板`);
}

function doPasteAfter() {
  const wasCut = clipboard.value?.mode === "cut";
  const res = pasteIrAfter(draftProgram.value.root, clipboard.value, selectedPath.value);
  if (!res.ok) {
    message.error(res.error);
    return;
  }
  // 剪切剪贴板一次性语义：粘贴成功后清空剪贴板（复制模式保留以便连续粘贴）
  clipboard.value = res.nextClipboard;
  updateDraftRoot(res.root, res.insertedPath);
  message.success(
    wasCut
      ? `已粘贴剪切内容到所选节点之后（新路径 ${res.insertedPath}），剪贴板已清空`
      : `已粘贴到所选节点之后（新路径 ${res.insertedPath}）`,
  );
}

function doPasteIntoContainer() {
  const wasCut = clipboard.value?.mode === "cut";
  const res = pasteIrIntoContainer(
    draftProgram.value.root,
    clipboard.value,
    selectedPath.value,
  );
  if (!res.ok) {
    message.error(res.error);
    return;
  }
  clipboard.value = res.nextClipboard;
  updateDraftRoot(res.root, res.insertedPath);
  message.success(
    wasCut
      ? `已粘贴剪切内容到所选容器末尾（新路径 ${res.insertedPath}），剪贴板已清空`
      : `已粘贴到所选容器末尾（新路径 ${res.insertedPath}）`,
  );
}

function doMove(delta: -1 | 1, path?: string) {
  const targetPath = normalizeNodePath(path ?? selectedPath.value);
  if (targetPath === "") return;
  const indices = parsePathIndices(targetPath);
  const idx = indices[indices.length - 1];
  const parentPath = parentPathOf(targetPath) ?? "";
  const parentNode = nodeAtPath(draftProgram.value.root, parentPath);
  let nextSelected = targetPath;
  if (parentNode && isContainerNode(parentNode)) {
    const nextIdx = idx + delta;
    if (nextIdx >= 0 && nextIdx < parentNode.steps.length) {
      nextSelected = childPath(parentPath, nextIdx);
    }
  }
  try {
    const newRoot = moveAtPath(draftProgram.value.root, targetPath, delta);
    updateDraftRoot(newRoot, nextSelected);
  } catch (e) {
    message.error(toApiError(e).message);
  }
}

async function applyDraft() {
  applyError.value = null;
  applying.value = true;
  try {
    const detail = await invokeCommand("apply_macro_ir_draft", {
      id: props.macro.id,
      draftIr: cloneIrProgram(draftProgram.value),
    });
    draftProgram.value = cloneIrProgram(detail.program);
    loadNodeFormFromSelection();
    await engineStore.refreshMacros();
    message.success(`草稿已通过后端校验并原子生效，revision 更新为 ${detail.revision}`);
    emit("applied", detail);
  } catch (e) {
    const err = toApiError(e);
    applyError.value = {
      code: err.code,
      message: err.message,
      diagnostics: extractDiagnostics(err.details),
    };
  } finally {
    applying.value = false;
  }
}

function discardDraft() {
  resetDraftFromMacro();
  message.info("已放弃本地草稿修改，恢复为当前生效版本");
}

// ===== 批量调整保持时长（只提升 key_tap / mouse_click 中过短或为空的 holdMs） =====
const holdAdjustOpen = ref(false);
const holdAdjustMinMs = ref<number | null>(30);

const holdAdjustResult = computed(() => {
  const minMs = holdAdjustMinMs.value;
  if (typeof minMs !== "number" || !Number.isInteger(minMs) || minMs < 1 || minMs > 500) {
    return null;
  }
  return raiseShortHoldMs(draftProgram.value, minMs);
});

function confirmHoldAdjust() {
  const res = holdAdjustResult.value;
  const minMs = holdAdjustMinMs.value;
  if (!res || typeof minMs !== "number" || res.changedCount === 0) return;
  dialog.warning({
    title: "确认批量调整保持时长？",
    content: `将把当前草稿中 ${res.changedCount} 处 key_tap / mouse_click 的 holdMs 提升到至少 ${minMs} ms，并直接通过 apply_macro_ir_draft 原子保存为新 revision（不可撤销，可随后手动改回）。`,
    positiveText: "确认调整并保存",
    negativeText: "取消",
    onPositiveClick: async () => {
      applying.value = true;
      applyError.value = null;
      try {
        const detail = await invokeCommand("apply_macro_ir_draft", {
          id: props.macro.id,
          draftIr: res.program,
        });
        draftProgram.value = cloneIrProgram(detail.program);
        loadNodeFormFromSelection();
        await engineStore.refreshMacros();
        holdAdjustOpen.value = false;
        message.success(
          `已批量调整 ${res.changedCount} 处保持时长，revision 更新为 ${detail.revision}`,
        );
        emit("applied", detail);
      } catch (e) {
        const err = toApiError(e);
        applyError.value = {
          code: err.code,
          message: err.message,
          diagnostics: extractDiagnostics(err.details),
        };
      } finally {
        applying.value = false;
      }
    },
  });
}

// 表单安全读取辅助（避免模板联合类型收窄歧义）
function numProp(name: string): number | null {
  const v = (nodeForm.value as unknown as Record<string, unknown>)[name];
  return typeof v === "number" ? v : null;
}

function keyProp(): KeyRef {
  const k = (nodeForm.value as unknown as { key?: KeyRef }).key;
  return k ?? { kind: "named", name: "A" };
}

function buttonProp(): MacroMouseButton {
  return (nodeForm.value as unknown as { button?: MacroMouseButton }).button ?? "Left";
}

function spaceProp(): CoordSpace {
  return (
    (nodeForm.value as unknown as { space?: CoordSpace }).space ??
    "gHubNormalized65535"
  );
}

function textProp(): string {
  return (nodeForm.value as unknown as { text?: string }).text ?? "";
}

function updateFormField(name: string, value: unknown) {
  const next = cloneIrNode(nodeForm.value) as unknown as Record<string, unknown>;
  next[name] = value;
  nodeForm.value = next as unknown as IrNode;
}

const mouseButtonOptions: { label: string; value: MacroMouseButton }[] = (
  ["Left", "Middle", "Right", "X1", "X2"] as MacroMouseButton[]
).map((b) => ({ label: mouseButtonLabel(b), value: b }));

const launchStyleOptions: { label: string; value: LaunchStyle }[] = (
  ["normal", "hidden", "maximized", "minimized", "noActivate"] as LaunchStyle[]
).map((v) => ({ label: `${LAUNCH_STYLE_LABELS[v]}（${v}）`, value: v }));

function launchStyleProp(): LaunchStyle {
  return (nodeForm.value as unknown as { style?: LaunchStyle }).style ?? "normal";
}

function launchPathProp(): string {
  return (nodeForm.value as unknown as { path?: string }).path ?? "";
}

const spaceOptions: { label: string; value: CoordSpace }[] = [
  { label: "G HUB 归一化坐标 0..65535（gHubNormalized65535）", value: "gHubNormalized65535" },
  { label: "虚拟桌面像素坐标（virtualDesktopPixels，允许负坐标）", value: "virtualDesktopPixels" },
];

function onLocateDiagnostic(nodePath: string) {
  const p = normalizeNodePath(nodePath);
  if (nodeAtPath(draftProgram.value.root, p)) {
    selectRow(p);
  } else {
    message.warning(`草稿中未找到路径 ${p} 对应的节点（可能来自导出器的展开坐标）`);
  }
}
</script>

<template>
  <div class="stack">
    <div class="row-between">
      <div class="tag-row">
        <NTag v-if="dirty" type="warning" size="medium">有未应用的草稿修改</NTag>
        <NTag v-else type="success" size="medium">
          与已编译生效版本一致（revision {{ macro.revision }}）
        </NTag>
        <span class="muted small-text">节点总数：{{ macro.nodeCount }}</span>
      </div>
      <div class="btn-row">
        <NButton size="small" secondary @click="holdAdjustOpen = true">批量调整保持时长…</NButton>
        <NButton size="small" secondary :disabled="!dirty" @click="discardDraft">放弃草稿</NButton>
        <NButton type="primary" size="small" :disabled="!dirty" :loading="applying" @click="applyDraft">
          应用修改
        </NButton>
      </div>
    </div>

    <NAlert type="info" :bordered="false">
      所有编辑只修改本地草稿 <span class="mono">draftIr</span>，点击「应用修改」并通过后端 Schema 与 ProgramValidator 校验后才递增 revision 并原子替换运行时缓存；失败时旧版本继续可用，草稿不会被清空。根路径为 <span class="mono">""</span>，子节点路径为 <span class="mono">"0"</span>、<span class="mono">"2.0"</span>。
    </NAlert>

    <NAlert
      v-if="clientIssues.length > 0"
      type="warning"
      :title="`本地预检发现 ${clientIssues.length} 个参数问题（可点击定位；应用时仍以后端权威校验为准）`"
      :bordered="false"
    >
      <ul style="margin: 0; padding-left: 18px" class="small-text">
        <li v-for="(it, i) in clientIssues.slice(0, 8)" :key="i">
          <a
            href="javascript:void(0)"
            style="color: #b45309"
            @click.prevent="selectRow(normalizeNodePath(it.nodePath))"
          >
            [路径 {{ normalizeNodePath(it.nodePath) || "根" }}]
          </a>
          {{ it.message }}
        </li>
      </ul>
    </NAlert>

    <NAlert
      v-if="applyError"
      type="error"
      :title="`应用草稿失败（${applyError.code}）— 已保留旧运行版本（当前生效 revision = ${macro.revision}）`"
      :bordered="false"
    >
      <div>{{ applyError.message }}</div>
      <DiagnosticList
        v-if="applyError.diagnostics.length > 0"
        :diagnostics="applyError.diagnostics"
        @locate="onLocateDiagnostic"
      />
    </NAlert>

    <!-- 插入工具栏 -->
    <div class="panel" style="padding: 10px 12px; box-shadow: none">
      <div class="form-row" style="margin-bottom: 0">
        <span class="small-text muted">插入动作：</span>
        <NSelect
          v-model:value="insertType"
          size="small"
          style="width: 250px"
          :options="insertOptions"
        />
        <NButton size="small" secondary @click="doInsertAfter">在所选节点后插入</NButton>
        <NButton
          size="small"
          secondary
          :disabled="!isSelectedContainer && selectedPath !== ''"
          @click="doInsertIntoContainer"
        >
          {{ isSelectedContainer ? "在所选容器末尾插入" : "在根序列末尾插入" }}
        </NButton>
      </div>
      <div class="form-row" style="margin-bottom: 0; margin-top: 8px">
        <span class="small-text muted">块操作：</span>
        <NButton
          size="small"
          secondary
          :disabled="!selectedNode"
          :title="copyNodeTitle"
          @click="doCopyNode"
        >
          复制节点
        </NButton>
        <NButton
          size="small"
          secondary
          :disabled="!selectedNode || normalizeNodePath(selectedPath) === ''"
          :title="cutNodeTitle"
          @click="doCutNode"
        >
          剪切节点
        </NButton>
        <NButton
          size="small"
          secondary
          :disabled="!canPasteAfterSelected"
          :title="pasteAfterTitle"
          @click="doPasteAfter"
        >
          粘贴到所选后
        </NButton>
        <NButton
          size="small"
          secondary
          :disabled="!canPasteIntoSelected"
          :title="pasteIntoTitle"
          @click="doPasteIntoContainer"
        >
          粘贴到容器内
        </NButton>
        <span class="small-text muted">
          {{ clipboard ? `剪贴板：${clipboard.mode === "cut" ? "剪切" : "复制"}自路径 ${clipboard.sourcePath || "根"}` : "剪贴板为空" }}
        </span>
      </div>
    </div>

    <div class="steps-layout">
      <!-- 左：IR 树 -->
      <div>
        <div class="small-text muted" style="margin-bottom: 6px">
          IR 步骤树（点击行选中编辑；type_text 仅显示字符数保护隐私）：
        </div>
        <div class="steps-tree">
          <div
            v-for="entry in flatEntries"
            :key="entry.path || 'root'"
            class="step-row"
            :class="{ 'is-selected': selectedPath === entry.path }"
            @click="selectRow(entry.path)"
          >
            <div
              class="step-label"
              :style="{ paddingLeft: (entry.path === '' ? 0 : entry.depth * 18) + 'px' }"
            >
              <NTag size="tiny" :bordered="false" style="margin-right: 6px">
                {{ IR_NODE_TYPE_LABELS[entry.node.type] }}
              </NTag>
              <span v-if="entry.path === ''" class="muted">根 · </span>
              <span>{{ irNodeLabel(entry.node) }}</span>
            </div>
            <span class="mono muted small-text" style="flex-shrink: 0">
              {{ entry.path === "" ? "根" : entry.path }}
            </span>
            <div class="btn-row" style="gap: 2px; flex-shrink: 0" @click.stop>
              <NButton
                size="tiny"
                quaternary
                :disabled="entry.path === '' || entry.index === 0"
                title="上移"
                @click="doMove(-1, entry.path)"
              >
                ↑
              </NButton>
              <NButton
                size="tiny"
                quaternary
                :disabled="entry.path === '' || entry.index >= entry.siblingCount - 1"
                title="下移"
                @click="doMove(1, entry.path)"
              >
                ↓
              </NButton>
              <NButton
                size="tiny"
                quaternary
                type="error"
                :disabled="entry.path === ''"
                title="删除"
                @click="doRemove(entry.path)"
              >
                ✕
              </NButton>
            </div>
          </div>
          <div v-if="flatEntries.length === 0" class="muted" style="padding: 16px">（空步骤树）</div>
        </div>
      </div>

      <!-- 右：选中节点参数表单 -->
      <div class="panel" style="box-shadow: none">
        <div class="panel-header">
          <h3 class="panel-title">
            节点参数编辑
            <span class="mono muted small-text">（路径 {{ selectedPath || "根" }}）</span>
          </h3>
          <NTag size="tiny" type="info" :bordered="false">{{ IR_NODE_TYPE_LABELS[nodeForm.type] }}</NTag>
        </div>

        <div v-if="nodeForm.type === 'sequence'" class="muted small-text" style="margin-bottom: 10px">
          顺序容器：子步骤按从上到下顺序执行。可使用上方“插入”按钮向其内部添加子动作。
        </div>

        <div
          v-if="nodeForm.type === 'key_down' || nodeForm.type === 'key_up' || nodeForm.type === 'key_tap'"
          class="field-block"
        >
          <span class="field-label">按键 KeyRef</span>
          <KeyRefEditor :value="keyProp()" @update:value="(k: KeyRef) => updateFormField('key', k)" />
          <div v-if="nodeForm.type === 'key_tap'" style="margin-top: 10px">
            <span class="field-label">单击保持时长 holdMs（ms，默认取全局 clickHoldMs=10）</span>
            <NInputNumber
              :value="numProp('holdMs')"
              :min="0"
              :max="600000"
              :precision="0"
              size="small"
              clearable
              @update:value="(v: number | null) => updateFormField('holdMs', v)"
            />
          </div>
        </div>

        <div v-if="nodeForm.type === 'type_text'" class="field-block">
          <span class="field-label">输入文本内容（最多 64 KiB UTF-8）</span>
          <NInput
            :value="textProp()"
            type="textarea"
            placeholder="输入要按 Unicode 直接输入的文本（不受输入法影响）"
            @update:value="(v: string) => updateFormField('text', v)"
          />
          <div class="muted small-text" style="margin-top: 4px">
            隐私保护：步骤列表、预览与运行日志中仅显示“输入文本（N 字符）”，不展示明文；只有在此编辑表单中展示具体文本供修改。
          </div>
        </div>

        <div
          v-if="nodeForm.type === 'mouse_down' || nodeForm.type === 'mouse_up' || nodeForm.type === 'mouse_click'"
          class="field-block"
        >
          <span class="field-label">鼠标按键</span>
          <NSelect
            :value="buttonProp()"
            size="small"
            :options="mouseButtonOptions"
            @update:value="(v: unknown) => (v === 'Left' || v === 'Middle' || v === 'Right' || v === 'X1' || v === 'X2') && updateFormField('button', v)"
          />
          <div v-if="nodeForm.type === 'mouse_click'" style="margin-top: 10px">
            <span class="field-label">点击保持时长 holdMs（ms）</span>
            <NInputNumber
              :value="numProp('holdMs')"
              :min="0"
              :max="600000"
              :precision="0"
              size="small"
              clearable
              @update:value="(v: number | null) => updateFormField('holdMs', v)"
            />
          </div>
        </div>

        <div v-if="nodeForm.type === 'mouse_move_relative'" class="field-block">
          <div class="form-row">
            <div>
              <span class="field-label">dx（向右为正，±1,000,000）</span>
              <NInputNumber
                :value="numProp('dx')"
                size="small"
                :min="-1000000"
                :max="1000000"
                :precision="0"
                @update:value="(v: number | null) => updateFormField('dx', v ?? 0)"
              />
            </div>
            <div>
              <span class="field-label">dy（向下为正，±1,000,000）</span>
              <NInputNumber
                :value="numProp('dy')"
                size="small"
                :min="-1000000"
                :max="1000000"
                :precision="0"
                @update:value="(v: number | null) => updateFormField('dy', v ?? 0)"
              />
            </div>
          </div>
        </div>

        <div v-if="nodeForm.type === 'mouse_move_absolute'" class="field-block">
          <div class="field-block">
            <span class="field-label">坐标空间 space</span>
            <NSelect
              :value="spaceProp()"
              size="small"
              :options="spaceOptions"
              @update:value="(v: unknown) => (v === 'gHubNormalized65535' || v === 'virtualDesktopPixels') && updateFormField('space', v)"
            />
          </div>
          <div class="form-row">
            <div>
              <span class="field-label">x</span>
              <NInputNumber
                :value="numProp('x')"
                size="small"
                @update:value="(v: number | null) => updateFormField('x', v ?? 0)"
              />
            </div>
            <div>
              <span class="field-label">y</span>
              <NInputNumber
                :value="numProp('y')"
                size="small"
                @update:value="(v: number | null) => updateFormField('y', v ?? 0)"
              />
            </div>
          </div>
        </div>

        <div v-if="nodeForm.type === 'mouse_wheel_vertical' || nodeForm.type === 'mouse_wheel_horizontal'" class="field-block">
          <span class="field-label">
            滚轮格数 clicks（非 0，绝对值 ≤ 120；{{ nodeForm.type === 'mouse_wheel_vertical' ? "正数向上 / 负数向下" : "正数向右 / 负数向左" }}）
          </span>
          <NInputNumber
            :value="numProp('clicks')"
            size="small"
            :min="-120"
            :max="120"
            :precision="0"
            @update:value="(v: number | null) => updateFormField('clicks', v ?? 1)"
          />
        </div>

        <div v-if="nodeForm.type === 'delay_ms'" class="field-block">
          <span class="field-label">固定延迟 ms（0～600,000 ms）</span>
          <NInputNumber
            :value="numProp('ms')"
            size="small"
            :min="0"
            :max="600000"
            :precision="0"
            @update:value="(v: number | null) => updateFormField('ms', v ?? 0)"
          />
        </div>

        <div v-if="nodeForm.type === 'random_delay_ms'" class="field-block">
          <div class="form-row">
            <div>
              <span class="field-label">最小延迟 minMs（0～600,000）</span>
              <NInputNumber
                :value="numProp('minMs')"
                size="small"
                :min="0"
                :max="600000"
                :precision="0"
                @update:value="(v: number | null) => updateFormField('minMs', v ?? 0)"
              />
            </div>
            <div>
              <span class="field-label">最大延迟 maxMs（需 ≥ minMs）</span>
              <NInputNumber
                :value="numProp('maxMs')"
                size="small"
                :min="0"
                :max="600000"
                :precision="0"
                @update:value="(v: number | null) => updateFormField('maxMs', v ?? 0)"
              />
            </div>
          </div>
        </div>

        <div v-if="nodeForm.type === 'repeat_times'" class="field-block">
          <span class="field-label">循环次数 count（1～100,000）</span>
          <NInputNumber
            :value="numProp('count')"
            size="small"
            :min="1"
            :max="100000"
            :precision="0"
            @update:value="(v: number | null) => updateFormField('count', v ?? 1)"
          />
          <div class="muted small-text" style="margin-top: 4px">
            子步骤在左侧缩进显示；选中该循环节点后可用上方「在所选容器末尾插入」向循环内添加子动作。
          </div>
        </div>

        <div v-if="nodeForm.type === 'launch_app'" class="field-block">
          <span class="field-label">外部程序绝对路径 path（仅带盘符本地绝对 .exe，无参数，保存前须在设置中显式授权）</span>
          <NInput
            :value="launchPathProp()"
            size="small"
            placeholder="C:/Tools/App.exe"
            @update:value="(v: string) => updateFormField('path', v)"
          />
          <span class="field-label" style="margin-top: 8px">窗口样式 style（LaunchStyle）</span>
          <NSelect
            size="small"
            :value="launchStyleProp()"
            :options="launchStyleOptions"
            @update:value="(v: LaunchStyle) => updateFormField('style', v)"
          />
          <div class="muted small-text" style="margin-top: 4px">
            该节点只会在总开关开启、路径已授权且运行时文件校验通过时由后台线程启动；{RUNADM} 管理员启动永远不支持。
          </div>
        </div>

        <div v-if="nodeForm.type === 'release_modifiers'" class="muted small-text" style="margin-bottom: 10px">
          释放当前由本任务持有的 Ctrl / Alt / Shift / Win 修饰键，避免跨步骤残留的修饰状态影响后续动作。
        </div>

        <NAlert v-if="nodeFormErrors.length > 0" type="error" title="节点参数预检未通过" :bordered="false" style="margin-bottom: 10px">
          <ul style="margin: 0; padding-left: 18px" class="small-text">
            <li v-for="(e, i) in nodeFormErrors" :key="i">{{ e }}</li>
          </ul>
        </NAlert>

        <div class="btn-row" style="margin-top: 10px">
          <NButton type="primary" size="small" @click="saveNodeFormToDraft">保存节点参数到草稿</NButton>
          <NButton size="small" secondary :disabled="selectedPath === ''" @click="doMove(-1)">上移</NButton>
          <NButton size="small" secondary :disabled="selectedPath === ''" @click="doMove(1)">下移</NButton>
          <NButton size="small" type="error" secondary :disabled="selectedPath === ''" @click="doRemove(selectedPath)">
            删除此节点
          </NButton>
        </div>
        <div v-if="formSavedNote" class="text-success small-text" style="margin-top: 8px">
          ✓ 当前节点参数已写入上方本地草稿树；如需生效到宏库请继续点击右上角「应用修改」。
        </div>
      </div>
    </div>

    <NModal
      :show="holdAdjustOpen"
      preset="card"
      title="批量调整保持时长"
      style="width: 460px; max-width: 94vw"
      @update:show="(v: boolean) => (holdAdjustOpen = v)"
    >
      <div class="stack" style="gap: 12px">
        <div>
          <div class="field-label">最小保持时长 minHoldMs（1～500 ms）</div>
          <NInputNumber
            v-model:value="holdAdjustMinMs"
            :min="1"
            :max="500"
            :precision="0"
            style="width: 200px"
          />
        </div>
        <NAlert type="info" :bordered="false">
          只调整 key_tap 与 mouse_click 中 holdMs 为空或小于该值的节点，不改 delay_ms 和 key_down / mouse_down 等节点；包含嵌套 sequence / repeat_times。
        </NAlert>
        <div v-if="holdAdjustResult" class="small-text">
          当前草稿预计影响
          <strong>{{ holdAdjustResult.changedCount }}</strong>
          处节点。
          <span v-if="holdAdjustResult.changedCount === 0">（无需调整，可直接关闭）</span>
        </div>
        <div v-else class="text-warning small-text">请输入 1～500 的整数毫秒。</div>
        <div class="btn-row" style="justify-content: flex-end">
          <NButton secondary @click="holdAdjustOpen = false">取消</NButton>
          <NButton
            type="primary"
            :loading="applying"
            :disabled="!holdAdjustResult || holdAdjustResult.changedCount === 0"
            @click="confirmHoldAdjust"
          >
            确认调整并保存
          </NButton>
        </div>
      </div>
    </NModal>
  </div>
</template>
