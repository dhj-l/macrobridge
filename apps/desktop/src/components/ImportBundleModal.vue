<script setup lang="ts">
import { ref, watch } from "vue";
import { NAlert, NButton, NInput, NModal, NSwitch, useMessage } from "naive-ui";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  invokeCommand,
  toApiError,
  type ImportPreviewDto,
} from "../api";
import { useEngineStore } from "../stores/engine";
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
const preview = ref<ImportPreviewDto | null>(null);
const previewing = ref(false);
const committing = ref(false);
const errorInfo = ref<{ code: string; message: string } | null>(null);

const regenerateIds = ref(true);
const includeReferencedMacros = ref(false);
const switchToImportedProfile = ref(false);

watch(
  () => props.show,
  (v) => {
    if (v) {
      preview.value = null;
      errorInfo.value = null;
      regenerateIds.value = true;
      includeReferencedMacros.value = false;
      switchToImportedProfile.value = false;
    }
  },
);

async function chooseFile() {
  if (!isTauriEnv()) {
    message.info("浏览器 Mock 模式可手填路径；桌面版使用系统文件对话框");
    if (!path.value.trim()) path.value = "C:\\Mock\\macrobridge-bundle.json";
    return;
  }
  try {
    const selected = await openDialog({
      multiple: false,
      directory: false,
      filters: [{ name: "MacroBridge 配置包（JSON）", extensions: ["json"] }],
    });
    if (typeof selected === "string" && selected) {
      path.value = selected;
      preview.value = null;
    }
  } catch (e) {
    const err = toApiError(e);
    message.error(`打开文件对话框失败：${err.message}`);
  }
}

async function runPreview() {
  if (!path.value.trim()) {
    errorInfo.value = { code: "INPUT_FILE_IO", message: "请输入或选择配置包文件路径" };
    return;
  }
  previewing.value = true;
  errorInfo.value = null;
  preview.value = null;
  try {
    preview.value = await invokeCommand("preview_import_bundle", {
      path: path.value.trim(),
    });
  } catch (e) {
    const err = toApiError(e);
    errorInfo.value = { code: err.code, message: err.message };
  } finally {
    previewing.value = false;
  }
}

async function runCommit() {
  if (!preview.value) return;
  committing.value = true;
  errorInfo.value = null;
  try {
    await invokeCommand("commit_import_bundle", {
      previewToken: preview.value.previewToken,
      resolution: {
        regenerateIds: regenerateIds.value,
        includeReferencedMacros: includeReferencedMacros.value,
        switchToImportedProfile: switchToImportedProfile.value,
      },
    });
    await Promise.all([engineStore.refreshMacros(), engineStore.refreshProfiles()]);
    message.success("配置包已导入（未自动覆盖现有同名方案；默认不自动播放宏）");
    emit("imported");
    emit("update:show", false);
  } catch (e) {
    const err = toApiError(e);
    if (err.code === "IMPORT_PREVIEW_NOT_FOUND") {
      preview.value = null;
      errorInfo.value = {
        code: err.code,
        message: "预览 Token 不存在、已过期或已消费，请重新点击“预览配置包”后再确认导入。",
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
    title="导入 MacroBridge 配置包"
    style="width: 720px; max-width: 94vw"
    :mask-closable="false"
    @update:show="(v: boolean) => emit('update:show', v)"
  >
    <div class="stack" style="gap: 12px">
      <div>
        <div class="field-label">配置包文件路径（.json，包含 exportFormat = macrobridge.bundle）</div>
        <div class="form-row" style="margin-bottom: 4px">
          <NInput
            v-model:value="path"
            style="flex: 1 1 220px; min-width: 0"
            placeholder="例如：C:\Users\你的用户名\Documents\macrobridge-bundle.json"
            clearable
            @keyup.enter="runPreview"
          />
          <NButton secondary style="flex-shrink: 0" @click="chooseFile">选择文件…</NButton>
        </div>
        <div class="muted">
          {{
            isTauriEnv()
              ? "桌面版通过系统文件对话框选择路径，后端后台读取并校验快照。"
              : "浏览器 Mock 模式可手填路径；桌面版使用系统文件对话框（Mock 下可点击右侧按钮填入示例路径）。"
          }}
        </div>
      </div>

      <div class="btn-row">
        <NButton type="primary" secondary :loading="previewing" @click="runPreview">
          预览配置包
        </NButton>
        <span class="muted">先预览确认内容后再原子导入；导入只读取后端缓存的预览快照，不会重新读磁盘文件（防替换攻击）。</span>
      </div>

      <NAlert v-if="errorInfo" type="error" :title="`操作未完成（${errorInfo.code}）`" :bordered="false">
        {{ errorInfo.message }}
      </NAlert>

      <template v-if="preview">
        <div class="panel" style="background: #f8fafc; padding: 12px 14px">
          <div class="row-between">
            <strong>预览结果</strong>
            <span class="muted small-text">导出时间：{{ preview.exportedAt }}</span>
          </div>
          <div class="stats-grid" style="margin-top: 10px">
            <div class="stat-card" style="padding: 10px">
              <div class="stat-label">宏数量</div>
              <div class="stat-value" style="font-size: 20px">{{ preview.macroCount }}</div>
            </div>
            <div class="stat-card" style="padding: 10px">
              <div class="stat-label">方案数量</div>
              <div class="stat-value" style="font-size: 20px">{{ preview.profileCount }}</div>
            </div>
            <div class="stat-card" style="padding: 10px">
              <div class="stat-label">绑定数量</div>
              <div class="stat-value" style="font-size: 20px">{{ preview.bindingCount }}</div>
            </div>
            <div class="stat-card" style="padding: 10px">
              <div class="stat-label">重复宏数（与现有同名/同内容）</div>
              <div class="stat-value" style="font-size: 20px">{{ preview.duplicateMacroCount }}</div>
            </div>
          </div>

          <div class="field-block" style="margin-top: 10px; margin-bottom: 0">
            <div class="small-text muted">将导入方案：</div>
            <div class="tag-row" style="margin-top: 4px">
              <span v-for="p in preview.profiles" :key="p.id" class="kbd-badge">
                {{ p.name }}（{{ p.bindingCount }} 条绑定）
              </span>
            </div>
          </div>

          <div class="field-block" style="margin-top: 8px; margin-bottom: 0">
            <div class="small-text muted">宏列表：</div>
            <div class="small-text">{{ preview.macroNames.join("、") || "无" }}</div>
          </div>
        </div>

        <NAlert
          v-if="preview.missingMacroRefs.length > 0"
          type="warning"
          title="存在缺失的宏引用"
          :bordered="false"
        >
          <div class="small-text">
            以下宏 ID 既不在配置包中，也不存在于本机宏库；导入时相关悬空绑定将被自动移除，绝不保留无效引用：
          </div>
          <ul class="mono small-text" style="margin: 4px 0 0; padding-left: 20px">
            <li v-for="id in preview.missingMacroRefs" :key="id">{{ id }}</li>
          </ul>
        </NAlert>

        <NAlert
          v-if="preview.resolvableExternalMacroRefs.length > 0"
          type="info"
          title="包外引用可关联到本机已有宏"
          :bordered="false"
        >
          {{ preview.resolvableExternalMacroRefs.length }} 个包外宏 ID 在本机宏库中已存在，将按设置决定是否保留关联。
        </NAlert>

        <DiagnosticList v-if="preview.diagnostics.length > 0" :diagnostics="preview.diagnostics" />

        <div class="panel" style="padding: 12px 14px; box-shadow: none">
          <div class="kv-row" style="align-items: center">
            <div>
              <div style="font-weight: 600; font-size: 13px">生成新 ID 合并（regenerateIds，默认开启）</div>
              <div class="muted">为导入宏与方案生成新 UUID 并改写内部引用，绝不覆盖现有同名方案或已有宏本体</div>
            </div>
            <NSwitch v-model:value="regenerateIds" />
          </div>
          <div class="kv-row" style="align-items: center; margin-top: 10px">
            <div>
              <div style="font-weight: 600; font-size: 13px">连带导入/关联引用的外部宏</div>
              <div class="muted">包含方案引用但未直接列入主体的外部宏引用（默认关闭）</div>
            </div>
            <NSwitch v-model:value="includeReferencedMacros" />
          </div>
          <div class="kv-row" style="align-items: center; margin-top: 10px">
            <div>
              <div style="font-weight: 600; font-size: 13px">导入后切换激活到导入方案（默认关闭）</div>
              <div class="muted">默认不自动切换当前激活方案，也不自动运行任何宏</div>
            </div>
            <NSwitch v-model:value="switchToImportedProfile" />
          </div>
        </div>
      </template>

      <div class="row-between">
        <span class="muted small-text">导入全程在事务中执行，失败时原配置一个字节都不会改变。</span>
        <div class="btn-row">
          <NButton secondary @click="emit('update:show', false)">关闭</NButton>
          <NButton type="primary" :disabled="!preview" :loading="committing" @click="runCommit">
            确认导入到本机
          </NButton>
        </div>
      </div>
    </div>
  </NModal>
</template>
