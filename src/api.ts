import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { notifySettings } from "./windows";
import type {
  AppSettings,
  ComponentKind,
  ComponentSummary,
  ContentMode,
  DiscoveryResult,
  ExportConflictPolicy,
  IdentityPolicy,
  OperationResult,
  SourceRecord,
  UpdateCheckResult,
  AppUpdateProgress,
  VersionPart,
  McdkStatus,
  McdkSession,
  CustomExportProfile,
  CustomExportTask,
  QuickExportPhase,
  ExportSourceInfo,
} from "./types";

export const desktop = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export const api = {
  customExportProfiles: () => invoke<CustomExportProfile[]>("list_custom_export_profiles"),
  saveCustomExportProfiles: (profiles: CustomExportProfile[]) => invoke<CustomExportProfile[]>("save_custom_export_profiles", { profiles }),
  startCustomExport: (request: { component_id: string; profile_id: string; destination: string; conflict_policy: ExportConflictPolicy }) => invoke<CustomExportTask>("start_custom_export", { request }),
  customExportTask: (taskId: string, cursor = 0) => invoke<CustomExportTask>("get_custom_export_task", { taskId, cursor }),
  customExportTasks: () => invoke<CustomExportTask[]>("list_custom_export_tasks"),
  cancelCustomExport: (taskId: string) => invoke<CustomExportTask>("cancel_custom_export", { taskId }),
  resolveCustomExportConflict: (taskId: string, conflictPolicy: Exclude<ExportConflictPolicy, "error">) => invoke<CustomExportTask>("resolve_custom_export_conflict", { taskId, conflictPolicy }),
  mcdkStatus: () => invoke<McdkStatus>("mcdk_status"),
  onMcdkStatus: (handler: (status: McdkStatus) => void) => listen<McdkStatus>("mcdk-status-changed", (event) => handler(event.payload)),
  setMcdkAutoUpdate: (enabled: boolean) => invoke<McdkStatus>("set_mcdk_auto_update", { enabled }),
  checkMcdkUpdate: () => invoke<McdkStatus>("check_mcdk_update"),
  installMcdkUpdate: () => invoke<McdkStatus>("install_mcdk_update"),
  launchGame: (componentId: string) => invoke<McdkSession>("launch_component_game", { componentId }),
  launchBlankGame: (gameExecutablePath?: string, componentId?: string) => invoke<McdkSession>("launch_blank_game", { gameExecutablePath, componentId }),
  version: () => invoke<string>("app_version"),
  checkForUpdates: () => invoke<UpdateCheckResult>("check_for_updates"),
  appUpdateError: (clear = false) => invoke<string | null>("app_update_error", { clear }),
  installAppUpdate: (version: string, handler: (progress: AppUpdateProgress) => void) => {
    const onProgress = new Channel<AppUpdateProgress>();
    onProgress.onmessage = handler;
    return invoke<void>("install_app_update", { version, onProgress });
  },
  refresh: () => invoke<DiscoveryResult>("refresh_components"),
  componentSize: (componentId: string) => invoke<number | null>("component_size", { componentId }),
  sources: () => invoke<SourceRecord[]>("list_sources"),
  addSingle: (path: string) => invoke<SourceRecord>("add_single_component", { path }),
  addLibrary: (path: string) => invoke<SourceRecord>("add_library", { path }),
  addMcsPath: (path: string) => invoke<SourceRecord[]>("add_mcs_path", { path }),
  rescanMcsPaths: () => invoke<SourceRecord[]>("rescan_mcs_paths"),
  removeSource: (sourceId: string) => invoke<boolean>("remove_source", { sourceId }),
  settings: () => invoke<AppSettings>("get_settings"),
  setSettings: async (settings: AppSettings) => {
    const saved = await invoke<AppSettings>("set_settings", { settings });
    await notifySettings();
    return saved;
  },
  create: (request: {
    name: string;
    kind: ComponentKind;
    destination: string;
    mcs_compatible: boolean;
    namespace?: string;
  }) => invoke<OperationResult>("create_component", { request }),
  import: (request: {
    source: string;
    destination: string;
    mcs_compatible: boolean;
    identity_policy: IdentityPolicy;
    content_mode: ContentMode;
  }) => invoke<OperationResult>("import_component", { request }),
  copy: (request: {
    component_id: string;
    destination: string;
    mcs_compatible: boolean;
    identity_policy: Exclude<IdentityPolicy, "error">;
  }) => invoke<OperationResult>("copy_component", { request }),
  move: (request: { component_id: string; destination: string; mcs_compatible: boolean }) =>
    invoke<OperationResult>("move_component", { request }),
  export: (request: { component_id: string; destination: string; content_mode: ContentMode; conflict_policy: ExportConflictPolicy }) =>
    invoke<OperationResult>("export_component", { request }),
  quickExport: (componentId: string, destination: string, handler: (phase: QuickExportPhase) => void) => {
    const onProgress = new Channel<QuickExportPhase>();
    onProgress.onmessage = handler;
    return invoke<OperationResult>("quick_export_component", { request: { component_id: componentId, destination }, onProgress });
  },
  quickCustomExport: (componentId: string, destination: string) =>
    invoke<CustomExportTask>("start_quick_custom_export", { request: { component_id: componentId, destination } }),
  exportSource: (componentId: string) => invoke<ExportSourceInfo>("get_component_export_source", { componentId }),
  setExportSource: (componentId: string, source: string) => invoke<string>("set_component_export_source", { componentId, source }),
  setQuickExportDestination: async (destination: string) => {
    const saved = await invoke<AppSettings>("set_quick_export_destination", { destination });
    await notifySettings();
    return saved;
  },
  delete: (componentId: string) =>
    invoke<OperationResult>("delete_component", { componentId }),
  tags: (componentId: string, tags: string[]) =>
    invoke<OperationResult>("set_component_tags", {
      request: { component_id: componentId, tags },
    }),
  metadata: (componentId: string, displayName: string, tags: string[], favorite: boolean) =>
    invoke<OperationResult>("set_component_metadata", {
      request: { component_id: componentId, display_name: displayName, tags, favorite },
    }),
  regenerateUuids: (componentId: string) =>
    invoke<OperationResult>("regenerate_manifest_uuids", { componentId }),
  bumpVersion: (componentId: string, part: VersionPart) =>
    invoke<OperationResult>("bump_manifest_version", {
      request: { component_id: componentId, part },
    }),
  openDirectory: (componentId: string) => invoke<void>("open_component_directory", { componentId }),
  openWarningDirectory: (path: string) => invoke<void>("open_warning_directory", { path }),
  openVsCode: (componentId: string) => invoke<void>("open_component_in_vscode", { componentId }),
  vscodeStatus: () =>
    invoke<{ available: boolean; path?: string; custom: boolean }>("vscode_status"),
  setVsCodePath: (path?: string) => invoke<void>("set_vscode_path", { path: path ?? null }),
  mcpClientConfig: () => invoke<string>("mcp_client_config"),
  component: (componentId: string) =>
    invoke<ComponentSummary>("get_component", { componentId }),
};

export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error) return String(error.message);
  return "操作失败，请检查路径和组件内容。";
}
