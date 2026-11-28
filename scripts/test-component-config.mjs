import { chromium, expect } from "@playwright/test";
import { mkdir } from "node:fs/promises";
import path from "node:path";

const output = path.resolve("target/component-config-qa");
const dist = path.resolve("dist");
const sections = ["基本信息", "版本清单", "打包导出", "文件管理"];
await mkdir(output, { recursive: true });
const browser = await chromium.launch({ channel: "msedge", headless: true });
try {
  for (const [name, width, height, theme, standalone] of [
    ["desktop", 820, 665, "dark", true], ["narrow", 360, 640, "light", true], ["overlay", 1120, 750, "light", false],
  ]) {
    const page = await browser.newPage({ viewport: { width, height }, colorScheme: theme });
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.route("http://mcdh.test/**", async route => {
      const file = new URL(route.request().url()).pathname.slice(1) || "index.html";
      if (file === "index.html" || /^assets\/[\w.-]+$/.test(file)) await route.fulfill({ path: path.join(dist, file) });
      else await route.fulfill({ status: 404, body: "" });
    });
    await page.addInitScript(({ standalone, theme }) => {
      const project = "D:\\Documents\\mc模组\\天基炮";
      const component = { id: "fixture", name: "天基炮", kind: "addon", origin: { kind: "single" }, path: project,
        favorite: true, tags: ["开发", "测试"], version: [1, 2, 0], size_bytes: 2457400, modified_at: "2026-11-26T09:15:00Z",
        manifests: ["行为包", "资源包"].map((name, i) => ({ name, path: project + "\\" + ["behavior_pack", "resource_pack"][i] + "\\manifest.json", version: [1, 2, 0], module_types: [] })) };
      const settings = { theme, color_preset: "fluent", quick_export: { destination: null } };
      const replies = { get_settings: settings, get_component: component, refresh_components: { components: [component], sources: [], warnings: [] },
        get_component_export_source: { path: project, configured: false, valid: true, issue: null }, mcdk_status: { sessions: [], available: true, supports_lanes: true },
        list_custom_export_profiles: [], list_custom_export_tasks: [], app_version: "1.5.0", check_for_updates: { update_available: false } };
      window.isTauri = standalone;
      if (standalone) window.__MCDH_DIALOG__ = { kind: "component", componentId: component.id, initialComponent: component, initialSettings: settings };
      let id = 0;
      window.__TAURI_INTERNALS__ = { metadata: { currentWindow: { label: standalone ? "dialog-component-fixture" : "main" }, currentWebview: { label: "main" } },
        transformCallback: () => ++id, unregisterCallback() {}, invoke: async cmd => replies[cmd] ?? null };
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
      localStorage.setItem("mcdh.last-launched-version", "1.5.0");
    }, { standalone, theme });
    await page.goto("http://mcdh.test/");
    if (!standalone) await page.getByRole("button", { name: "配置 天基炮" }).click();
    const dialog = page.getByRole("dialog", { name: "天基炮" });
    const editor = dialog.getByRole("button", { name: "MCDK 可视化编辑" });
    await expect(dialog.getByRole("tabpanel", { name: sections[0] })).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    for (const [index, section] of sections.entries()) {
      await dialog.getByRole("tab", { name: section }).click();
      const panel = dialog.getByRole("tabpanel", { name: section });
      await expect(panel).toBeVisible();
      await expect(editor).toBeInViewport();
      expect(await panel.evaluate(n => n.scrollWidth <= n.clientWidth + 1)).toBe(true);
      expect(await dialog.evaluate(n => { const b = n.getBoundingClientRect(); return b.left >= 0 && b.right <= innerWidth + 1 && b.bottom <= innerHeight + 1; })).toBe(true);
      if (section === "基本信息") await expect(dialog.getByRole("button", { name: "保存组件信息" })).toBeInViewport();
      if (section === "打包导出") await expect(panel.getByText("自动使用项目目录 · 已识别包体")).toBeVisible();
      await page.screenshot({ path: path.join(output, `${name}-${index}.png`) });
    }
    expect(errors).toEqual([]);
    await page.close();
  }
  console.log("Verified all four sections at three window sizes. Screenshots: " + output);
} finally { await browser.close(); }
