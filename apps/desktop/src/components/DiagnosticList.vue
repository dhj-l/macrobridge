<script setup lang="ts">
import { NTag } from "naive-ui";
import type { Diagnostic } from "../api";
import { diagnosticLocation, suggestedFixLabel } from "../utils/diagnostics";
import { severityLabel, severityTagType } from "../utils/labels";

defineProps<{
  diagnostics: Diagnostic[];
  compact?: boolean;
}>();

const emit = defineEmits<{
  locate: [nodePath: string];
}>();

function locText(d: Diagnostic): string | null {
  return diagnosticLocation(d);
}

function onLocClick(d: Diagnostic) {
  if (d.nodePath !== undefined && d.nodePath !== null) {
    emit("locate", d.nodePath);
  }
}
</script>

<template>
  <div v-if="diagnostics.length > 0">
    <div
      v-for="(d, idx) in diagnostics"
      :key="`${d.code}-${idx}`"
      class="diag-item"
      :class="d.severity === 'error' ? 'diag-error' : d.severity === 'warning' ? 'diag-warning' : ''"
    >
      <div class="tag-row">
        <NTag size="tiny" :type="severityTagType(d.severity)" :bordered="false">
          {{ severityLabel(d.severity) }}
        </NTag>
        <span class="mono" style="font-weight: 600">{{ d.code }}</span>
        <span
          v-if="locText(d)"
          class="small-text"
          :style="{
            color: '#2563eb',
            cursor: d.nodePath != null ? 'pointer' : 'default',
            textDecoration: d.nodePath != null ? 'underline' : 'none',
          }"
          @click="onLocClick(d)"
        >
          {{ locText(d) }}
        </span>
      </div>
      <div style="margin-top: 4px; line-height: 1.55">{{ d.message }}</div>
      <pre v-if="!compact && d.sourceExcerpt" class="excerpt-pre">{{ d.sourceExcerpt }}</pre>
      <div v-if="d.suggestion" class="small-text" style="margin-top: 4px; color: #1d4ed8">
        建议：{{ d.suggestion }}
      </div>
      <div v-if="d.suggestedFix" class="small-text muted" style="margin-top: 2px">
        可修复项：{{ suggestedFixLabel(d.suggestedFix.kind) }}
      </div>
    </div>
  </div>
</template>
