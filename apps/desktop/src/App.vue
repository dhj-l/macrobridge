<script setup lang="ts">
import {
  NConfigProvider,
  NDialogProvider,
  NMessageProvider,
  dateZhCN,
  zhCN,
  type GlobalThemeOverrides,
} from "naive-ui";
import AppShell from "./components/AppShell.vue";

const themeOverrides: GlobalThemeOverrides = {
  common: {
    primaryColor: "#0f766e",
    primaryColorHover: "#14857b",
    primaryColorPressed: "#0b5f58",
    primaryColorSuppl: "#0f766e",
    infoColor: "#2563eb",
    infoColorHover: "#3b82f6",
    infoColorPressed: "#1d4ed8",
    infoColorSuppl: "#2563eb",
    successColor: "#12a150",
    warningColor: "#d97706",
    errorColor: "#d92d20",
    borderRadius: "8px",
    fontFamily:
      '"Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", "PingFang SC", system-ui, sans-serif',
    textColor1: "#14171c",
    textColor2: "#2b3038",
    textColor3: "#6b7280",
    borderColor: "#e4e7ec",
    dividerColor: "#edf0f3",
    bodyColor: "#f2f3f5",
    cardColor: "#ffffff",
    modalColor: "#ffffff",
    popoverColor: "#ffffff",
    tableColor: "#ffffff",
    inputColor: "#ffffff",
    actionColor: "#f7f8fa",
    hoverColor: "#f4f6f8",
  },
  Button: {
    borderRadiusTiny: "7px",
    borderRadiusSmall: "8px",
    borderRadiusMedium: "8px",
    borderRadiusLarge: "10px",
    fontWeight: "500",
    heightSmall: "30px",
    heightMedium: "34px",
    heightTiny: "24px",
  },
  Card: {
    borderRadius: "14px",
  },
  Tabs: {
    tabFontWeight: "500",
    tabFontWeightActive: "600",
    tabFontSizeMedium: "13px",
  },
  Collapse: {
    titleFontSize: "13px",
    titleFontWeight: "600",
    titlePadding: "13px 0 0 0",
    itemMargin: "10px 0 0 0",
  },
};
</script>

<template>
  <NConfigProvider
    :locale="zhCN"
    :date-locale="dateZhCN"
    :theme-overrides="themeOverrides"
  >
    <NMessageProvider>
      <NDialogProvider>
        <AppShell />
      </NDialogProvider>
    </NMessageProvider>
  </NConfigProvider>
</template>
