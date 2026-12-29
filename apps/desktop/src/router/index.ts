import { createRouter, createWebHashHistory } from "vue-router";

export const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: "/", redirect: "/profiles" },
    {
      path: "/profiles",
      name: "profiles",
      component: () => import("../views/ProfilesView.vue"),
      meta: { title: "方案配置" },
    },
    {
      path: "/macros",
      name: "macros",
      component: () => import("../views/MacrosView.vue"),
      meta: { title: "宏库" },
    },
    {
      path: "/monitor",
      name: "monitor",
      component: () => import("../views/MonitorView.vue"),
      meta: { title: "运行监控" },
    },
    {
      path: "/settings",
      name: "settings",
      component: () => import("../views/SettingsView.vue"),
      meta: { title: "设置与自检" },
    },
    { path: "/:pathMatch(.*)*", redirect: "/profiles" },
  ],
});
