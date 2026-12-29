<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref, watch } from "vue";
import { NAlert, NButton, NModal } from "naive-ui";
import type { HotkeyCombo } from "../api";
import {
  hasAnyModifier,
  isFunctionLikeKey,
  isPureModifierKeyEvent,
  keyboardEventToHotkeyCombo,
  validateHotkeyCombo,
} from "../utils/bindingRules";
import { hotkeyComboLabel } from "../utils/labels";

const props = withDefaults(
  defineProps<{
    show: boolean;
    title?: string;
    initial?: HotkeyCombo | null;
    allowClear?: boolean;
  }>(),
  {
    title: "捕获键盘组合热键",
    initial: null,
    allowClear: false,
  },
);

const emit = defineEmits<{
  "update:show": [value: boolean];
  confirm: [combo: HotkeyCombo | null];
}>();

const captured = ref<HotkeyCombo | null>(null);
const modifierOnlyHint = ref(false);
const pressedMods = reactive(new Set<string>());

let sawModifierOnlyDown = false;
let sawMainKeyAfterMod = false;
let listening = false;

const errors = computed(() => validateHotkeyCombo(captured.value));

const livePreview = computed(() => {
  const parts: string[] = [];
  if (pressedMods.has("ControlLeft") || pressedMods.has("ControlRight")) parts.push("Ctrl");
  if (pressedMods.has("AltLeft") || pressedMods.has("AltRight")) parts.push("Alt");
  if (pressedMods.has("ShiftLeft") || pressedMods.has("ShiftRight")) parts.push("Shift");
  if (pressedMods.has("MetaLeft") || pressedMods.has("MetaRight")) parts.push("Win");
  if (parts.length === 0) return "请直接在键盘上按下组合键…";
  return `${parts.join(" + ")} + …`;
});

function onKeyDown(e: KeyboardEvent) {
  e.preventDefault();
  e.stopPropagation();

  if (e.code) pressedMods.add(e.code);
  if (e.key === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
    closeModal();
    return;
  }
  if (isPureModifierKeyEvent(e)) {
    if (!sawModifierOnlyDown) {
      sawModifierOnlyDown = true;
      sawMainKeyAfterMod = false;
    }
    return;
  }
  const combo = keyboardEventToHotkeyCombo(e);
  if (combo) {
    captured.value = combo;
    sawMainKeyAfterMod = true;
    modifierOnlyHint.value = false;
  }
}

function onKeyUp(e: KeyboardEvent) {
  e.preventDefault();
  e.stopPropagation();
  if (e.code) pressedMods.delete(e.code);
  if (isPureModifierKeyEvent(e) && sawModifierOnlyDown && !sawMainKeyAfterMod) {
    modifierOnlyHint.value = true;
  }
  if (
    pressedMods.size === 0 &&
    !captured.value &&
    !sawMainKeyAfterMod &&
    sawModifierOnlyDown
  ) {
    modifierOnlyHint.value = true;
  }
}

function attach() {
  if (listening || typeof window === "undefined") return;
  window.addEventListener("keydown", onKeyDown, true);
  window.addEventListener("keyup", onKeyUp, true);
  listening = true;
}

function detach() {
  if (!listening || typeof window === "undefined") return;
  window.removeEventListener("keydown", onKeyDown, true);
  window.removeEventListener("keyup", onKeyUp, true);
  listening = false;
  pressedMods.clear();
}

watch(
  () => props.show,
  (visible) => {
    if (visible) {
      captured.value = props.initial ? JSON.parse(JSON.stringify(props.initial)) : null;
      modifierOnlyHint.value = false;
      pressedMods.clear();
      sawModifierOnlyDown = false;
      sawMainKeyAfterMod = false;
      attach();
    } else {
      detach();
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  detach();
});

function closeModal() {
  detach();
  emit("update:show", false);
}

function onShowUpdate(v: boolean) {
  if (!v) closeModal();
}

function resetCapture() {
  captured.value = null;
  modifierOnlyHint.value = false;
  sawModifierOnlyDown = false;
  sawMainKeyAfterMod = false;
}

function confirmCapture() {
  if (!captured.value || errors.value.length > 0) return;
  emit("confirm", JSON.parse(JSON.stringify(captured.value)) as HotkeyCombo);
  closeModal();
}

function clearCombo() {
  emit("confirm", null);
  closeModal();
}
</script>

<template>
  <NModal
    :show="show"
    preset="card"
    :title="title"
    style="width: 480px; max-width: 92vw"
    :mask-closable="false"
    @update:show="onShowUpdate"
  >
    <div class="stack" style="gap: 12px">
      <div class="muted">
        请按下组合键（如 <span class="mono">Ctrl + Alt + F8</span>）。
        捕获期间 Esc 取消；纯修饰键（只按 Ctrl / Alt / Shift / Win）会被自动忽略，不会直接当作主键。
      </div>

      <div
        style="
          background: #f8fafc;
          border: 1px dashed #94a3b8;
          border-radius: 10px;
          padding: 22px 14px;
          text-align: center;
        "
      >
        <div class="small-text muted" style="margin-bottom: 8px">
          正在按住：{{ livePreview }}
        </div>
        <div v-if="captured" class="kbd-badge" style="font-size: 18px; padding: 6px 16px">
          {{ hotkeyComboLabel(captured) }}
        </div>
        <div v-else class="muted">尚未捕获到完整热键组合</div>
      </div>

      <NAlert v-if="modifierOnlyHint" type="warning" :bordered="false">
        请配合主键（如字母、F 功能键）使用：刚才只按下了修饰键，未生成新的组合。
      </NAlert>

      <NAlert v-if="captured && errors.length > 0" type="error" title="该热键不符合安全规则" :bordered="false">
        <ul style="margin: 0; padding-left: 18px">
          <li v-for="(msg, i) in errors" :key="i">{{ msg }}</li>
        </ul>
      </NAlert>

      <NAlert
        v-if="captured && !hasAnyModifier(captured) && isFunctionLikeKey(captured.key)"
        type="info"
        :bordered="false"
      >
        无修饰键的功能键允许作为热键，但属于高级用法：绑定中默认不拦截原按键（blockOriginal = false）。
      </NAlert>

      <div class="row-between" style="margin-top: 4px">
        <div class="btn-row">
          <NButton v-if="allowClear" size="small" secondary @click="clearCombo">
            清除绑定（禁用）
          </NButton>
          <NButton size="small" quaternary @click="resetCapture">重新捕获</NButton>
        </div>
        <div class="btn-row">
          <NButton secondary @click="closeModal">取消（Esc）</NButton>
          <NButton
            type="primary"
            :disabled="!captured || errors.length > 0"
            @click="confirmCapture"
          >
            确定
          </NButton>
        </div>
      </div>
    </div>
  </NModal>
</template>
