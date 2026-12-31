<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { NAlert, NButton, NCheckbox, NModal, useMessage } from "naive-ui";
import { toApiError } from "../api";
import { useEngineStore } from "../stores/engine";
import {
  acknowledgeCompliance,
  checkInitialCompliance,
  complianceModalVisible,
} from "../utils/compliance";
import TopStatusBar from "./TopStatusBar.vue";
import UiIcon from "./UiIcon.vue";

const engineStore = useEngineStore();
const message = useMessage();

const dontShowAgain = ref(true);
const recovering = ref(false);

const navGroups = [
  {
    label: "工作台",
    items: [
      { to: "/profiles", label: "方案配置", icon: "profiles" },
      { to: "/macros", label: "宏库", icon: "macros" },
      { to: "/monitor", label: "运行监控", icon: "monitor" },
    ],
  },
  {
    label: "系统",
    items: [{ to: "/settings", label: "设置与自检", icon: "settings" }],
  },
];

const isEmergency = computed(
  () =>
    Boolean(engineStore.engineStatus?.emergencyStopped) ||
    engineStore.engineStatus?.runState === "emergencyStopped",
);

const isRateLimited = computed(
  () => engineStore.engineStatus?.runState === "rateLimited",
);

const masterOn = computed(
  () =>
    engineStore.engineStatus?.masterEnabled ??
    engineStore.profilesMasterEnabled ??
    false,
);

const engineStateLabel = computed(() => {
  if (isEmergency.value) return "已触发紧急停止";
  if (isRateLimited.value) return "保护停机中";
  return masterOn.value ? "宏已启用" : "宏已暂停";
});

onMounted(() => {
  void engineStore.init();
  checkInitialCompliance();
});

onBeforeUnmount(() => {
  engineStore.dispose();
});

function confirmCompliance() {
  acknowledgeCompliance(dontShowAgain.value);
}

async function recoverMaster() {
  recovering.value = true;
  try {
    await engineStore.setMasterEnabled(true);
    message.success("总开关已开启，急停/保护状态已解除");
  } catch (e) {
    const err = toApiError(e);
    message.error(`恢复总开关失败：${err.message}`);
  } finally {
    recovering.value = false;
  }
}
</script>

<template>
  <div class="app-shell">
    <aside class="app-sidebar">
      <div class="sidebar-brand">
        <div class="brand-mark">
          <svg
            viewBox="0 0 24 24"
            width="19"
            height="19"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <rect x="7" y="3" width="10" height="18" rx="5" />
            <path d="M12 3v7" />
          </svg>
        </div>
        <div>
          <div class="sidebar-title">MacroBridge</div>
          <div class="sidebar-subtitle">鼠标宏工作台</div>
        </div>
      </div>
      <nav class="sidebar-nav">
        <div v-for="group in navGroups" :key="group.label" class="nav-group">
          <div class="nav-group-label">{{ group.label }}</div>
          <RouterLink
            v-for="item in group.items"
            :key="item.to"
            :to="item.to"
            class="nav-item"
            :title="item.label"
          >
            <span class="nav-icon"><UiIcon :name="item.icon" :size="17" /></span>
            <span class="nav-label">{{ item.label }}</span>
          </RouterLink>
        </div>
      </nav>
      <div class="sidebar-footer">
        <div class="sidebar-status">
          <span
            class="status-dot"
            :class="{
              'is-on': masterOn && !isEmergency && !isRateLimited,
              'is-danger': isEmergency || isRateLimited,
            }"
          />
          <span>{{ engineStateLabel }}</span>
        </div>
        <div>v0.1.0 · 本地运行 · 无遥测</div>
      </div>
    </aside>

    <div class="app-body">
      <TopStatusBar />

      <div
        v-if="isEmergency || isRateLimited || engineStore.initError"
        class="global-banners"
      >
        <NAlert v-if="isEmergency" type="error" title="已触发紧急停止（Fail-Closed）" :bordered="false">
          <div class="row-between">
            <span>已触发紧急停止，所有宏已停止；需手动重新开启总开关恢复。</span>
            <NButton size="tiny" type="error" secondary :loading="recovering" @click="recoverMaster">
              恢复总开关（解除急停）
            </NButton>
          </div>
        </NAlert>
        <NAlert v-if="isRateLimited" type="warning" title="已触发超速率保护停机" :bordered="false">
          <div class="row-between">
            <span>模拟输入事件超过每秒速率上限，引擎已进入保护状态。请检查循环宏间隔后手动恢复总开关。</span>
            <NButton size="tiny" type="warning" :loading="recovering" @click="recoverMaster">
              手动恢复总开关
            </NButton>
          </div>
        </NAlert>
        <NAlert v-if="engineStore.initError" type="error" title="部分初始数据加载失败" :bordered="false">
          <div class="row-between">
            <span class="small-text">{{ engineStore.initError }}</span>
            <NButton size="tiny" @click="engineStore.init(true)">重试初始化</NButton>
          </div>
        </NAlert>
      </div>

      <main class="app-main">
        <RouterView />
      </main>
    </div>

    <!-- 非抢焦点方案切换提示（1.5 秒自动消失、pointer-events: none 不挡鼠标；原生置顶窗由阶段 2 壳层提供） -->
    <Transition name="fade">
      <div v-if="engineStore.profileNotice" class="profile-switch-toast">
        <span style="color: #4ade80">●</span>
        <span>已切换：{{ engineStore.profileNotice.name }}</span>
      </div>
    </Transition>

    <!-- 首次启动合规提示（PRD 17.2） -->
    <NModal
      :show="complianceModalVisible"
      preset="card"
      title="欢迎使用 MacroBridge · 合规与安全使用提示"
      style="width: 580px; max-width: 92vw"
      :mask-closable="false"
      :closable="false"
    >
      <div class="stack" style="gap: 14px">
        <div class="note-strip">
          <UiIcon name="info" :size="15" />
          <span>本软件完全在本地运行，监听键鼠仅用于在您按下触发键时执行宏，不上传任何数据，无云同步、无账号、无遥测。</span>
        </div>
        <div style="line-height: 1.75; font-size: 13px; color: var(--ink-700)">
          <p style="margin: 0 0 10px">
            <strong>1. 在线游戏与封号风险：</strong>在在线游戏（尤其是 VALORANT、CS2、三角洲等带反作弊的竞技游戏）中使用宏可能违反游戏服务条款并导致封号，后果由使用者自负。本软件面向办公效率与允许宏的单机环境，<strong>不提供任何绕过反作弊的功能</strong>。
          </p>
          <p style="margin: 0 0 10px">
            <strong>2. MVP 安全边界：</strong>不写入鼠标板载固件、不安装内核过滤驱动、不注入游戏进程或读写游戏内存、不做找图找色、不执行任意 Lua 代码或外部程序。所有宏导入后均需手动绑定且不会自动运行。
          </p>
          <p style="margin: 0">
            <strong>3. 紧急停止：</strong>默认急停热键为 <span class="kbd-badge">Ctrl + Alt + Shift + F12</span>，也可随时点击顶部红色「紧急停止」按钮，立即停止全部宏并释放所有持有的按键。
          </p>
        </div>
        <div class="row-between" style="margin-top: 2px">
          <NCheckbox v-model:checked="dontShowAgain">不再显示（记录于本地浏览器存储）</NCheckbox>
          <NButton type="primary" @click="confirmCompliance">我已了解</NButton>
        </div>
      </div>
    </NModal>
  </div>
</template>
