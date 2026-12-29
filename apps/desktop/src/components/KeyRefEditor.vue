<script setup lang="ts">
import { computed } from "vue";
import { NInputNumber, NSelect, NSwitch } from "naive-ui";
import type { KeyRef } from "../api";

const props = defineProps<{
  value: KeyRef;
}>();

const emit = defineEmits<{
  "update:value": [value: KeyRef];
}>();

const kindOptions = [
  { label: "键名 named（推荐，如 LCTRL / A / F8）", value: "named" },
  { label: "虚拟键码 virtualKey（VK 数值 1～254）", value: "virtualKey" },
  { label: "扫描码 scanCode（Set 1 码值 + 扩展位）", value: "scanCode" },
];

const commonNames = computed(() => {
  const list: string[] = [];
  for (let i = 65; i <= 90; i += 1) list.push(String.fromCharCode(i));
  for (let i = 0; i <= 9; i += 1) list.push(String(i));
  for (let i = 1; i <= 24; i += 1) list.push(`F${i}`);
  list.push(
    "LCTRL", "RCTRL", "LALT", "RALT", "LSHIFT", "RSHIFT", "LWIN", "RWIN",
    "SPACE", "RETURN", "ESCAPE", "TAB", "BACKSPACE", "DEL", "INS",
    "HOME", "END", "PGUP", "PGDN", "UP", "DOWN", "LEFT", "RIGHT",
    "CAPSLOCK", "NUMLOCK", "SCROLLLOCK", "PAUSE", "PRTSCN", "APPS",
  );
  for (let i = 0; i <= 9; i += 1) list.push(`NUM${i}`);
  list.push("NUMADD", "NUMSUB", "NUMMUL", "NUMDEC", "NUMDIV", "NUMENTER");
  return list.map((n) => ({ label: n, value: n }));
});

const kind = computed({
  get: () => props.value.kind,
  set: (k: KeyRef["kind"]) => {
    if (k === props.value.kind) return;
    if (k === "named") emit("update:value", { kind: "named", name: "A" });
    else if (k === "virtualKey") emit("update:value", { kind: "virtualKey", code: 65 });
    else emit("update:value", { kind: "scanCode", code: 30, extended: false });
  },
});

const namedValue = computed(() => (props.value.kind === "named" ? props.value.name : ""));
const vkValue = computed(() => (props.value.kind === "virtualKey" ? props.value.code : null));
const scanCodeValue = computed(() => (props.value.kind === "scanCode" ? props.value.code : null));
const extendedValue = computed(() => (props.value.kind === "scanCode" ? props.value.extended : false));
</script>

<template>
  <div class="stack" style="gap: 8px">
    <NSelect v-model:value="kind" size="small" :options="kindOptions" />
    <div v-if="value.kind === 'named'" class="form-row" style="margin-bottom: 0">
      <NSelect
        :value="namedValue"
        size="small"
        filterable
        tag
        placeholder="选择或直接输入大写键名（如 LCTRL）"
        :options="commonNames"
        @update:value="(v: unknown) => typeof v === 'string' && emit('update:value', { kind: 'named', name: v.trim().toUpperCase() })"
      />
    </div>
    <div v-else-if="value.kind === 'virtualKey'" class="form-row" style="margin-bottom: 0">
      <span class="small-text muted">VK 码（1～254）：</span>
      <NInputNumber
        :value="vkValue"
        size="small"
        :min="1"
        :max="254"
        :precision="0"
        style="width: 140px"
        @update:value="(v: number | null) => emit('update:value', { kind: 'virtualKey', code: v ?? 65 })"
      />
      <span class="muted small-text">例如 65 = A，13 = Enter</span>
    </div>
    <div v-else class="form-row" style="margin-bottom: 0">
      <span class="small-text muted">扫描码（1～255）：</span>
      <NInputNumber
        :value="scanCodeValue"
        size="small"
        :min="1"
        :max="255"
        :precision="0"
        style="width: 120px"
        @update:value="(v: number | null) => emit('update:value', { kind: 'scanCode', code: v ?? 1, extended: extendedValue })"
      />
      <span class="small-text muted">扩展键 E0 标志：</span>
      <NSwitch
        :value="extendedValue"
        size="small"
        @update:value="(v: boolean) => emit('update:value', { kind: 'scanCode', code: scanCodeValue ?? 1, extended: v })"
      />
      <span class="muted small-text">（显式扫描码始终按扫描码发送，不受全局 VK/扫描码模式覆盖）</span>
    </div>
  </div>
</template>
