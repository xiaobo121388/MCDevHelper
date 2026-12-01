import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { ModpcSettings } from "./ModpcSettings";
import * as dialogs from "./windows";

vi.mock(import("@tauri-apps/api/core"), async (original) => ({ ...await original(), invoke: vi.fn() }));
describe("ModPC management", () => {
  const root = "E:\\用户选择的目录\\game\\MinecraftPE_Netease";
  beforeEach(() => vi.mocked(invoke).mockReset());
  afterEach(cleanup);
  afterEach(() => vi.restoreAllMocks());
  it("uses the native MCS path and downloads only the selected missing channel", async () => {
    vi.mocked(invoke).mockImplementation(async command => {
      if (command === "modpc_local") return { root, installed: [{ version: "3.9.0.1", ready: true }] };
      if (command === "modpc_check") return [{ channel: "stable_x64", version: "3.9.0.1" }, { channel: "beta_haldra_x64", version: "3.10.0.2" }];
      return { active: false, version: "" };
    });
    render(<ModpcSettings />); await screen.findByText(root); fireEvent.click(screen.getByText("检查更新"));
    fireEvent.click(await screen.findByRole("button", { name: "下载Beta · 渲染龙 3.10.0.2" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("modpc_install", { root, version: "3.10.0.2", channel: "beta_haldra_x64" }));
    expect(screen.queryByRole("button", { name: /下载稳定版/ })).toBeNull();
  });
  it("does not claim to be current when sign-in is required",async () => {
    vi.spyOn(dialogs,"confirmAction").mockResolvedValue(false);
    vi.mocked(invoke).mockImplementation(async command => {
      if(command === "modpc_check") throw "MODPC_LOGIN_REQUIRED";
      if(command === "modpc_local") return { root, installed: [] };
      return { active:false,version:"" };
    });
    render(<ModpcSettings />); fireEvent.click(screen.getByText("检查更新")); expect(await screen.findByRole("alert")).toHaveTextContent("官方渠道查询需要登录"); expect(screen.queryByText("已是最新版本")).toBeNull();expect(invoke).not.toHaveBeenCalledWith("modpc_login");
  });
  it("downloads a known build without login or a channel lookup",async () => {
    vi.mocked(invoke).mockImplementation(async command => command === "modpc_local" ? {root,installed:[]} : {active:false,version:""});
    render(<ModpcSettings />); await screen.findByText(root);
    expect(screen.queryByRole("button",{name:/登录/})).toBeNull();
    fireEvent.change(screen.getByLabelText(/按版本号下载/),{target:{value:"3.9.0.401155"}});
    fireEvent.click(screen.getByText("直接下载"));await waitFor(()=>expect(invoke).toHaveBeenCalledWith("modpc_install",{root,version:"3.9.0.401155",channel:"direct"}));
    expect(invoke).not.toHaveBeenCalledWith("modpc_check");expect(invoke).not.toHaveBeenCalledWith("modpc_login");
  });
});
