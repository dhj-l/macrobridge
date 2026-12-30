<script setup lang="ts">
import { computed } from "vue";
import { NButton, NTag, NTooltip } from "naive-ui";
import type { Binding, MacroMouseButton, MacroSummaryDto } from "../api";
import { PLAYBACK_MODE_LABELS } from "../utils/labels";

const props = defineProps<{
  title: string;
  button: MacroMouseButton;
  binding: Binding | null;
  macros: MacroSummaryDto[];
  danger?: boolean;
  pressFlash?: boolean;
}>();

const emit = defineEmits<{
  configure: [];
  unbind: [];
  editMacro: [macroId: string];
}>();

function macroName(id: string | null | undefined): string {
  if (!id) return "未分配";
  const found = props.macros.find((m) => m.id === id);
  return found ? found.name : `未知宏（${id.slice(0, 8)}…）`;
}

const primaryMacroId = computed(() => {
  const b = props.binding;
  if (!b) return null;
  return b.macroId || b.onPressMacroId || b.onReleaseMacroId || null;
});
</script>

<template>
  <div
    class="slot-card"
    :class="[
      binding ? '' : 'slot-unbound',
      danger ? 'slot-danger' : '',
      pressFlash ? 'is-press-flash' : '',
    ]"
  >
    <div class="slot-title">
      <span>
        <span v-if="danger" class="text-warning" title="防误触警示">⚠ </span>
        {{ title }}
      </span>
      <NTag v-if="binding" size="tiny" type="success" :bordered="false">已绑定</NTag>
      <NTag v-else size="tiny" :bordered="false">未分配</NTag>
    </div>

    <template v-if="binding">
      <div class="kv-row">
        <span class="kv-key">播放模式</span>
        <span class="kv-val">{{ PLAYBACK_MODE_LABELS[binding.mode] }}</span>
      </div>
      <div v-if="binding.mode === 'pressReleasePair'" class="small-text">
        <div class="kv-row">
          <span class="kv-key">按下宏</span>
          <span class="kv-val">{{ macroName(binding.onPressMacroId) }}</span>
        </div>
        <div class="kv-row">
          <span class="kv-key">松开宏</span>
          <span class="kv-val">{{ macroName(binding.onReleaseMacroId) }}</span>
        </div>
      </div>
      <div v-else class="kv-row">
        <span class="kv-key">执行宏</span>
        <span class="kv-val" style="font-weight: 600">{{ macroName(binding.macroId) }}</span>
      </div>
      <div class="row-between">
        <span class="kv-key small-text">是否拦截原键</span>
        <NTag size="tiny" :type="binding.blockOriginal ? 'warning' : 'default'" :bordered="false">
          {{ binding.blockOriginal ? "拦截原键" : "放行原键" }}
        </NTag>
      </div>
      <div class="btn-row" style="margin-top: 4px">
        <NButton size="tiny" type="primary" secondary @click="emit('configure')">更换</NButton>
        <NButton size="tiny" secondary @click="emit('unbind')">解绑</NButton>
        <NTooltip>
          <template #trigger>
            <span>
              <NButton
                size="tiny"
                quaternary
                :disabled="!primaryMacroId"
                @click="primaryMacroId && emit('editMacro', primaryMacroId)"
              >
                编辑此宏 →
              </NButton>
            </span>
          </template>
          跳转到宏库并定位该宏的步骤编辑
        </NTooltip>
      </div>
    </template>

    <template v-else>
      <div class="muted" style="padding: 8px 0">
        当前槽位未分配宏。绑定后按下物理按键即可触发宏。
      </div>
      <div>
        <NButton size="small" secondary @click="emit('configure')">+ 配置此按键</NButton>
      </div>
    </template>
  </div>
</template>
