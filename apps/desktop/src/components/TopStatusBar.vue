<script setup lang="ts">
import { computed, ref } from "vue";
import {
  NButton,
  NSelect,
  NSwitch,
  NTag,
  NTooltip,
  useDialog,
  useMessage,
} from "naive-ui";
import { invokeCommand, toApiError } from "../api";
import { useEngineStore } from "../stores/engine";
import { hookStatusInfo } from "../utils/labels";
import UiIcon from "./UiIcon.vue";

const engineStore = useEngineStore();
const message = useMessage();
const dialog = useDialog();

const busy = ref(false);

const sortedProfiles = computed(() =>
  [...engineStore.profiles].sort((a, b) => a.order - b.order),
);

const profileOptions = computed(() =>
  sortedProfiles.value.map((p) => ({ label: p.name, value: p.id })),
);

const activeId = computed(
  () =>
    engineStore.engineStatus?.activeProfileId ||
    engineStore.profilesActiveId ||
    null,
);

// 总开关以引擎运行时 engineStatus.masterEnabled 为准
const masterOn = computed(
  () =>
    engineStore.engineStatus?.masterEnabled ??
    engineStore.profilesMasterEnabled ??
    false,
);

const isEmergency = computed(
  () =>
    Boolean(engineStore.engineStatus?.emergencyStopped) ||
    engineStore.engineStatus?.runState === "emergencyStopped",
);

const hookInfo = computed(() =>
  hookStatusInfo(engineStore.engineStatus?.hookStatus),
);

const isAdmin = computed(() => Boolean(engineStore.engineStatus?.isAdmin));
const uiAccess = computed(() => engineStore.engineStatus?.uiAccess === true);
const activeLayerName = computed(() => engineStore.engineStatus?.activeLayerName || null);

async function runAction(fn: () => Promise<unknown>, okText?: string) {
  busy.value = true;
  try {
    await fn();
    if (okText) message.success(okText);
  } catch (e) {
    const err = toApiError(e);
    if (err.code === "UAC_CANCELLED") {
      message.info("已取消 UAC 提权，当前软件保持运行");
    } else {
      message.error(`${err.message}（${err.code}）`);
    }
  } finally {
    busy.value = false;
  }
}

function onProfileSelect(val: unknown) {
  if (typeof val !== "string" || !val) return;
  if (val === activeId.value) return;
  void runAction(() => engineStore.switchProfile(val));
}

function onPrev() {
  void runAction(() => engineStore.switchProfileRelative(-1));
}

function onNext() {
  void runAction(() => engineStore.switchProfileRelative(1));
}

function onMasterChange(val: boolean) {
  void runAction(async () => {
    await engineStore.setMasterEnabled(val);
  });
}

function onEmergency() {
  // 紧急停止绝不加二次确认，保证立即执行
  void runAction(async () => {
    await engineStore.emergencyStop();
  }, "紧急停止已执行：所有宏已停止，总开关已关闭");
}

function onRestartAsAdmin() {
  dialog.warning({
    title: "以管理员身份重启 MacroBridge（兜底方式）",
    content:
      "优先推荐按指引把签名版安装到 Program Files 以启用 UIAccess（日常普通权限即可向高权限窗口发送输入）。\n" +
      "管理员重启仅作为兜底：执行顺序：① 先弹出 Windows UAC 提权窗口请求启动管理员新实例（您在 UAC 点“取消”时，当前软件原样保持运行）；② 新实例启动成功后，旧实例才安全停宏释放按键、卸载钩子并退出。\n" +
      "如果您在 UAC 窗口点击“取消”，当前软件会继续保持运行，不会退出。是否继续？",
    positiveText: "确认并重启",
    negativeText: "取消",
    onPositiveClick: async () => {
      try {
        await invokeCommand("restart_as_admin", {});
        if (isAdmin.value) {
          message.info("已处于管理员权限");
        } else {
          message.info("提权重启请求已发送（若取消 UAC，当前软件将继续运行）");
        }
      } catch (e) {
        const err = toApiError(e);
        if (err.code === "UAC_CANCELLED") {
          message.info("已取消 UAC 提权，当前软件保持运行");
        } else {
          message.error(`提权重启失败：${err.message}`);
        }
      }
    },
  });
}
</script>

<template>
  <header class="top-status-bar">
    <div class="topbar-group">
      <span class="topbar-label">当前方案</span>
      <NTooltip>
        <template #trigger>
          <NButton
            size="small"
            quaternary
            circle
            :disabled="busy"
            aria-label="切换到上一套方案"
            @click="onPrev"
          >
            <template #icon><UiIcon name="chevron-left" :size="16" /></template>
          </NButton>
        </template>
        切换到上一套方案
      </NTooltip>
      <NSelect
        style="width: 170px"
        size="small"
        :value="activeId"
        :options="profileOptions"
        placeholder="选择方案"
        :loading="busy"
        @update:value="onProfileSelect"
      />
      <NTooltip>
        <template #trigger>
          <NButton
            size="small"
            quaternary
            circle
            :disabled="busy"
            aria-label="切换到下一套方案"
            @click="onNext"
          >
            <template #icon><UiIcon name="chevron-right" :size="16" /></template>
          </NButton>
        </template>
        切换到下一套方案
      </NTooltip>
      <NTag v-if="activeLayerName" type="info" size="small" :bordered="false">
        临时层：{{ activeLayerName }}
      </NTag>
    </div>

    <div class="topbar-divider" />

    <div class="topbar-group">
      <span class="topbar-label">宏触发总开关</span>
      <NSwitch
        :value="masterOn"
        size="small"
        :loading="busy"
        @update:value="onMasterChange"
      />
      <span class="master-status-text" :class="masterOn ? 'is-on' : 'is-off'">
        {{ masterOn ? "已启用" : "已暂停" }}
      </span>
      <NTooltip v-if="isEmergency">
        <template #trigger>
          <NTag type="error" size="small">已急停</NTag>
        </template>
        点击总开关可解除急停并恢复宏
      </NTooltip>
    </div>

    <div class="topbar-group">
      <NButton type="error" size="small" strong :loading="busy" @click="onEmergency">
        紧急停止
      </NButton>
    </div>

    <div class="topbar-spacer" />

    <div class="topbar-status">
      <NTooltip>
        <template #trigger>
          <NTag :type="hookInfo.type" size="small" :bordered="false">
            {{ hookInfo.label }}
          </NTag>
        </template>
        <div style="max-width: 260px; font-size: 12px; line-height: 1.5">
          低级键鼠钩子状态：
          {{
            engineStore.engineStatus?.hookStatus === "permissionLimited"
              ? "当前权限不足，可能无法监听管理员身份运行的目标程序，可考虑以管理员身份重启。"
              : engineStore.engineStatus?.hookStatus === "reconnecting"
                ? "钩子句柄已断开，引擎正在自动重装钩子。"
                : engineStore.engineStatus?.hookStatus === "failed"
                  ? "钩子安装失败，宏触发不可用；可尝试以管理员身份重启或重启软件。"
                  : "WH_MOUSE_LL / WH_KEYBOARD_LL 工作正常。"
          }}
        </div>
      </NTooltip>

      <NTag v-if="isAdmin" type="success" size="small" :bordered="false">
        管理员权限
      </NTag>
      <template v-else>
        <NTooltip v-if="uiAccess">
          <template #trigger>
            <NTag type="info" size="small" :bordered="false">
              普通权限 · UIAccess 已启用
            </NTag>
          </template>
          <div style="max-width: 260px; font-size: 12px; line-height: 1.5">
            已获得微软 UIAccess 豁免，无需管理员身份即可向高权限窗口发送输入。
          </div>
        </NTooltip>
        <NTooltip v-else>
          <template #trigger>
            <NTag size="small" :bordered="false">
              普通权限 · 未开启 UIAccess
            </NTag>
          </template>
          <div style="max-width: 260px; font-size: 12px; line-height: 1.5">
            未签名或不在 Program Files 目录时 UIAccess 不生效；如需跨权限运行可点「以管理员重启」，或按指引安装签名版。
          </div>
        </NTooltip>
        <NButton size="tiny" quaternary @click="onRestartAsAdmin">以管理员重启</NButton>
      </template>
    </div>
  </header>
</template>
