import { ref } from "vue";

export const COMPLIANCE_STORAGE_KEY = "macrobridge.complianceAcknowledged";

export const complianceModalVisible = ref(false);

export function checkInitialCompliance(): void {
  try {
    if (localStorage.getItem(COMPLIANCE_STORAGE_KEY) === "1") return;
  } catch {
    // localStorage 不可用时仍在本次会话展示一次
  }
  complianceModalVisible.value = true;
}

export function acknowledgeCompliance(dontShowAgain: boolean): void {
  if (dontShowAgain) {
    try {
      localStorage.setItem(COMPLIANCE_STORAGE_KEY, "1");
    } catch {
      // 忽略存储异常
    }
  }
  complianceModalVisible.value = false;
}

export function openComplianceModal(): void {
  complianceModalVisible.value = true;
}
