import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { listen } from "@tauri-apps/api/event";
import {
  Archive,
  ArrowDownUp,
  Boxes,
  Box,
  ChevronRight,
  Code2,
  Copy,
  Eye,
  EyeOff,
  ExternalLink,
  Folder,
  FolderCog,
  FolderOpen,
  Hash,
  Import,
  Info,
  Map,
  MessageSquare,
  MoreHorizontal,
  PackagePlus,
  Palette,
  Puzzle,
  RefreshCw,
  Save,
  ScanSearch,
  Search,
  Settings,
  Sparkles,
  Star,
  Tag,
  Trash2,
  TriangleAlert,
  UserRound,
  X,
} from "lucide-react";
import { FormEvent, ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api, desktop, errorMessage } from "./api";
import { DirectoryInput, ExportSourceEditor } from "./ExportLocation";
import { ConfigHeading, ConfigPanel, ConfigTabs, type ConfigSection } from "./ComponentConfigLayout";
import { releaseNotesFor } from "./releaseNotes";
import { useAppUpdate, UpdateButton, UpdateProgress, type AppUpdater } from "./AppUpdate";
import { useMcdk, BlankGameButton, LaunchGameButton, McdkSettings, type McdkController } from "./Mcdk";
import { CustomExportSettings } from "./CustomExportSettings";
import { DEFAULT_QUICK_EXPORT, QuickExportButton, QuickExportOptions, useQuickExport, type QuickExportController } from "./QuickExport";
import { AppearanceSettings } from "./AppearanceSettings";
import { applyAppearance } from "./appearance";
import { mergeComponent } from "./workspace";
import { ComponentSlot } from "./ComponentSlot";
import { knownSize, useComponentSize, useSizeOrder } from "./componentSizes";
import { WindowChrome } from "./WindowChrome";
import { usePlugins } from "./usePlugins";
import { PluginSettings } from "./PluginManager";
import { PluginPanelHost } from "./PluginPanelHost";
import { PluginCommandMenu, PluginFeedback } from "./PluginCommands";
import { PluginCommandPrompt } from "./PluginForms";
import type { PluginPanelRequest } from "./pluginTypes";
import appIcon from "../src-tauri/icons/128x128.png";
import { DialogLauncher } from "./DialogLauncher";
import { confirmAction, dialogRequest, nativeWindows, openDialogWindow, SETTINGS_CHANGED, WORKSPACE_CHANGED, type StartupDialog, type WorkspaceChange } from "./windows";
import { useCustomExport, CustomExportButtons, CustomExportTaskPanel } from "./CustomExport";
import { isExportSourceCancelled, withExportSource } from "./exportSource";
import type {
  AppSettings,
  ComponentKind,
  ComponentSummary,
  DiscoveryResult,
  DiscoveryWarning,
  ExportConflictPolicy,
  IdentityPolicy,
  OperationResult,
  SourceRecord,
  UpdateCheckResult,
  ContentMode,
  VersionPart,
} from "./types";

const EMPTY_RESULT: DiscoveryResult = { components: [], sources: [], warnings: [] };
const IGNORED_WARNINGS_STORAGE_KEY = "mcdh.ignored-discovery-warnings";
const LAST_EXPORT_DESTINATION_STORAGE_KEY = "mcdh.last-export-destination";
const LAST_LAUNCHED_VERSION_STORAGE_KEY = "mcdh.last-launched-version";
export const DEFAULT_SETTINGS: AppSettings = {
  developer_nickname: "MCDH",
  developer_account: "mcdh@local.invalid",
  developer_user_id: "0",
  theme: "system",
  color_preset: "fluent",
  quick_export: DEFAULT_QUICK_EXPORT,
};
const kindText: Record<ComponentKind, string> = { addon: "模组", material: "材质", map: "地图" };
type SortKey = "updated" | "name" | "modified" | "created" | "size";
type SortDirection = "asc" | "desc";

export function App() {
  const [result, setResult] = useState(EMPTY_RESULT);
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<"all" | "favorites" | ComponentKind>("all");
  const [tag, setTag] = useState("all");
  const [sortKey, setSortKey] = useState<SortKey>("modified");
  const [sortDirection, setSortDirection] = useState<SortDirection>("desc");
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [modal, setModal] = useState<"create" | "import" | "settings" | "warnings" | null>(null);
  const [selected, setSelected] = useState<ComponentSummary | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [view, setView] = useState<"components" | "panel">("components");
  const [pluginPanel, setPluginPanel] = useState<PluginPanelRequest | null>(null);
  const openPluginPanel = useCallback((request: PluginPanelRequest) => { setPluginPanel(request); setView("panel"); }, []);
  const plugins = usePlugins(setNotice, openPluginPanel);
  const selectKind = (value: typeof kind) => { setKind(value); setView("components"); };
  const mcdk = useMcdk(setNotice);
  const updater = useAppUpdate();
  const [ignoredWarningKeys, setIgnoredWarningKeys] = useState<Set<string>>(readIgnoredWarningKeys);
  const [startupDialogs, setStartupDialogs] = useState<StartupDialog[]>([]);
  const revision = useRef(0);
  const changes = useRef(new globalThis.Map<string, { revision: number; component: ComponentSummary }>());
  const acceptComponent = useCallback((component: ComponentSummary) => {
    changes.current.set(component.id, { revision: ++revision.current, component });
    setResult((current) => mergeComponent(current, component));
  }, []);
  const quickExport = useQuickExport((operation, message) => {
    const updated = operation.component;
    if (updated) acceptComponent(updated);
    setNotice(message);
  }, setSettings, setNotice);
  const showModal = (value: "create" | "import" | "settings" | "warnings") => {
    if (nativeWindows) void openDialogWindow({ kind: value }).catch((error) => setNotice(errorMessage(error)));
    else setModal(value);
  };
  const showComponent = (component: ComponentSummary) => {
    if (nativeWindows) {
      const initialComponent = { ...component, size_bytes: knownSize(component) ?? null };
      void openDialogWindow({ kind: "component", componentId: component.id, initialComponent, initialSettings: settings }).catch((error) => setNotice(errorMessage(error)));
    } else setSelected(component);
  };

  const scanRevision = useRef(0);
  const refresh = useCallback(async () => {
    if (!desktop) {
      setLoading(false);
      return;
    }
    setLoading(true);
    const scan = ++scanRevision.current;
    const before = revision.current;
    try {
      let next = await api.refresh();
      if (scan !== scanRevision.current) return;
      for (const change of changes.current.values()) {
        if (change.revision > before) next = mergeComponent(next, change.component);
      }
      setResult(next);
      setIgnoredWarningKeys((current) => {
        const active = new Set(next.warnings.map(warningKey));
        const pruned = new Set([...current].filter((key) => active.has(key)));
        if (setsEqual(current, pruned)) return current;
        writeIgnoredWarningKeys(pruned);
        return pruned;
      });
    } catch (error) {
      if (scan === scanRevision.current) setNotice(errorMessage(error));
    } finally {
      if (scan === scanRevision.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!scanRevision.current) void refresh();
  }, [refresh]);

  useEffect(() => {
    if (!nativeWindows) return;
    let active = true;
    const workspace = listen<WorkspaceChange>(WORKSPACE_CHANGED, ({ payload }) => {
      if (!active) return;
      if (payload.message) setNotice(payload.message);
      if (payload.refreshAfter === false) {
        const updated = payload.operation?.component;
        if (updated) acceptComponent(updated);
        void api.sources().then((sources) => { if (active) setResult((current) => ({ ...current, sources })); }).catch((error) => { if (active) setNotice(errorMessage(error)); });
        return;
      }
      setIgnoredWarningKeys(readIgnoredWarningKeys());
      void refresh();
    });
    const appearance = listen(SETTINGS_CHANGED, () => {
      void api.settings().then((value) => { if (active) setSettings(value); }).catch((error) => setNotice(errorMessage(error)));
    });
    const panel = listen<PluginPanelRequest>("mcdh:plugin-open-panel", ({ payload }) => { if (active) openPluginPanel(payload); });
    return () => { active = false; void workspace.then((stop) => stop()); void appearance.then((stop) => stop()); void panel.then((stop) => stop()); };
  }, [refresh, acceptComponent, openPluginPanel]);

  useEffect(() => {
    if (!desktop) return;
    void api.settings().then(setSettings).catch((error) => setNotice(errorMessage(error)));
  }, []);

  useEffect(() => {
    if (!desktop) return;
    let active = true;
    void (async () => {
      try {
        const currentVersion = await api.version();
        const previousVersion = readLastLaunchedVersion();
        writeLastLaunchedVersion(currentVersion);
        if (active && shouldShowReleaseNotes(previousVersion, currentVersion)) {
          setStartupDialogs((current) => [...current, { kind: "updated", currentVersion, notes: releaseNotesFor(currentVersion) }]);
        }
      } catch {
        // Version detection must never block startup.
      }
      try {
        const update = await api.checkForUpdates();
        if (active && update.update_available) {
          setStartupDialogs((current) => [...current, { kind: "available", update }]);
        }
      } catch {
        // Offline startup remains fully usable; manual checking reports errors in Settings.
      }
    })();
    return () => { active = false; };
  }, []);

  useLayoutEffect(() => {
    applyAppearance(settings);
  }, [settings.theme, settings.color_preset]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 4200);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const tags = useMemo(
    () => [...new Set(result.components.flatMap((component) => component.tags))].sort(),
    [result.components],
  );
  const searchIndex = useMemo(() => result.components.map(component =>
    [component.name, component.path].join("\n").toLocaleLowerCase()), [result.components]);
  const matches = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    return result.components.filter((component, index) => {
      if (kind === "favorites" && !component.favorite) return false;
      if (kind !== "all" && kind !== "favorites" && component.kind !== kind) return false;
      if (tag !== "all" && !component.tags.includes(tag)) return false;
      return !needle || searchIndex[index].includes(needle);
    });
  }, [kind, query, result.components, searchIndex, tag]);
  const sizesReady = useSizeOrder(matches, sortKey === "size");
  const components = useMemo(() => {
    if (!sizesReady) return matches;
    const direction = sortDirection === "asc" ? 1 : -1;
    return [...matches].sort((left, right) => {
      if (sortKey === "size") {
        const a = knownSize(left);
        const b = knownSize(right);
        if (a == null || b == null) return Number(a == null) - Number(b == null);
        return (a - b) * direction || byName.compare(left.name, right.name);
      }
      const compared = compareComponents(left, right, sortKey);
      return compared * direction || byName.compare(left.name, right.name);
    });
  }, [matches, sizesReady, sortDirection, sortKey]);
  const visibleWarnings = useMemo(
    () => result.warnings.filter((warning) => !ignoredWarningKeys.has(warningKey(warning))),
    [ignoredWarningKeys, result.warnings],
  );
  const ignoredWarningCount = result.warnings.length - visibleWarnings.length;

  const setWarningIgnored = (warning: DiscoveryWarning, ignored: boolean) => {
    setIgnoredWarningKeys((current) => {
      const next = new Set(current);
      if (ignored) next.add(warningKey(warning));
      else next.delete(warningKey(warning));
      writeIgnoredWarningKeys(next);
      return next;
    });
  };

  const removeWarningSource = async (source: SourceRecord) => {
    if (!await confirmAction(`确定从 MCDH 中移除来源？\n${source.path}\n磁盘文件不会被删除。`)) return;
    await api.removeSource(source.id);
    if (settings.default_destination === source.path) {
      const saved = await api.setSettings({ ...settings, default_destination: undefined });
      setSettings(saved);
    }
    setNotice("来源记录已移除，磁盘文件未删除。");
    await refresh();
  };

  const done = async (message: string, operation?: OperationResult, refreshAfter = true) => {
    setNotice(message);
    if (refreshAfter) await refresh();
    else if (operation?.component) acceptComponent(operation.component);
  };

  const dismissStartupDialog = () => setStartupDialogs((current) => current.slice(1));

  return (
    <><WindowChrome busy={!!quickExport.busyId} status={quickExport.busyId ? quickExport.status : loading ? "正在扫描组件" : mcdk.status?.sessions.length ? `${mcdk.status.sessions.length} 个游戏实例运行中` : "本地工作区"} onError={setNotice} /><div className="app-shell" inert={updater.progress ? true : undefined}>
      <aside className="sidebar">
        <div className="brand">
          <span className="brand-mark"><img src={appIcon} alt="" /></span>
          <span><strong>MCDH</strong><small>MCDevHelper</small></span>
        </div>
        <nav className="category-nav" aria-label="组件分类">
          <NavItem active={view === "components" && kind === "all"} icon={<Boxes />} label="全部组件" count={result.components.length} onClick={() => selectKind("all")} />
          <NavItem active={view === "components" && kind === "addon"} icon={<Box />} label="模组" count={countKind(result.components, "addon")} onClick={() => selectKind("addon")} />
          <NavItem active={view === "components" && kind === "material"} icon={<Palette />} label="材质" count={countKind(result.components, "material")} onClick={() => selectKind("material")} />
          <NavItem active={view === "components" && kind === "map"} icon={<Map />} label="地图" count={countKind(result.components, "map")} onClick={() => selectKind("map")} />
          <NavItem active={view === "components" && kind === "favorites"} icon={<Star />} label="收藏" count={result.components.filter((component) => component.favorite).length} onClick={() => selectKind("favorites")} />
        </nav>
        <nav className="plugin-sidebar-tools" aria-label="插件面板">{plugins.items.filter((plugin) => plugin.enabled && plugin.trusted && plugin.compatible).flatMap((plugin) => plugin.manifest.panels.map((panel) => <button key={`${plugin.manifest.id}:${panel.id}`} className={view === "panel" && pluginPanel?.pluginId === plugin.manifest.id && pluginPanel.panelId === panel.id ? "nav-item active" : "nav-item"} title={plugin.manifest.name} onClick={() => openPluginPanel({ pluginId:plugin.manifest.id, panelId:panel.id, fingerprint:plugin.fingerprint })}><span><Puzzle size={16} /></span><span className="plugin-nav-title">{panel.title}</span></button>))}</nav>
        <div className="sidebar-spacer" />
        <button className="sidebar-action" aria-label="设置" title="设置" onClick={() => showModal("settings")}>
          <Settings size={18} /><span>设置</span><ChevronRight size={15} />
        </button>
      </aside>

      {view === "panel" && pluginPanel ? <PluginPanelHost request={pluginPanel} onOpenPanel={openPluginPanel} onClose={() => setView("components")} /> : <main className="workspace">
        <header className="topbar">
          <div>
            <p className="eyebrow">创作组件</p>
            <h1>{kind === "all" ? "全部组件" : kind === "favorites" ? "收藏" : kindText[kind]}</h1>
          </div>
          <div className="top-actions">
            <PluginCommandMenu controller={plugins} />
            <button className="button secondary" onClick={() => showModal("import")}><Import size={17} />导入</button>
            <button className="button primary" onClick={() => showModal("create")}><PackagePlus size={17} />新建组件</button>
          </div>
        </header>

        <section className="toolbar" aria-label="筛选工具">
          <label className="search-box"><Search size={17} /><input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="搜索名称或路径" />{query && <button className="input-clear" type="button" title="清空组件搜索" aria-label="清空组件搜索" onClick={(event) => { setQuery(""); event.currentTarget.parentElement?.querySelector("input")?.focus(); }}><X size={16} /></button>}</label>
          <label className="select-box"><Tag size={16} /><select value={tag} onChange={(event) => setTag(event.target.value)}><option value="all">全部标签</option>{tags.map((value) => <option key={value} value={value}>{value}</option>)}</select></label>
          <label className="select-box sort-box"><ArrowDownUp size={16} /><select aria-label="排序字段" value={sortKey} onChange={(event) => { const value = event.target.value as SortKey; setSortKey(value); setSortDirection(value === "name" ? "asc" : "desc"); }}><option value="updated">MCS 时间</option><option value="name">名称</option><option value="modified">修改日期</option><option value="created">创建日期</option><option value="size">大小</option></select></label>
          <button className="icon-button" aria-label="切换排序方向" title={sortDirection === "desc" ? "当前倒序" : "当前正序"} onClick={() => setSortDirection((value) => value === "desc" ? "asc" : "desc")}><span className={sortDirection === "desc" ? "sort-direction desc" : "sort-direction"}>↑</span></button>
          <div className="toolbar-launch-actions">
            <button className="icon-button" aria-label="刷新组件" title="刷新组件" disabled={loading} onClick={() => void refresh()}><RefreshCw size={17} className={loading ? "spin" : ""} /></button>
            <BlankGameButton mcdk={mcdk} iconOnly />
          </div>
          {ignoredWarningCount > 0 && <button className="ignored-warning-button" onClick={() => showModal("warnings")}><EyeOff size={14} />已忽略 {ignoredWarningCount} 个问题</button>}
          <span className="result-count">{components.length} 个组件{!sizesReady && " · 正在统计大小"}</span>
        </section>

        {visibleWarnings.length > 0 && <button className="warning-line" onClick={() => showModal("warnings")}><TriangleAlert size={17} /><span>有 {visibleWarnings.length} 个扫描问题，点击查看具体原因并处理。</span><ChevronRight size={16} /></button>}

        {quickExport.task && <div className="quick-export-task"><CustomExportTaskPanel controller={quickExport} /></div>}

        <section className="component-grid" aria-live="polite">
          {components.map((component, index) => <ComponentSlot key={component.id} initial={index < 12}>
            <ComponentCard component={component} pluginActions={<PluginCommandMenu controller={plugins} componentId={component.id} />} mcdk={mcdk} settings={settings} quickExport={quickExport} onOpen={() => showComponent(component)} onUpdate={(updated, message) => {
              acceptComponent(updated);
              setNotice(message);
            }} onNotice={setNotice} />
          </ComponentSlot>)}
          {!loading && components.length === 0 && (
            <div className="empty-state">
              <span><Boxes size={28} /></span>
              <h2>{result.components.length ? "没有匹配的组件" : "还没有发现组件"}</h2>
              <p>{result.components.length ? "调整搜索词、分类或标签筛选。" : "添加组件库、单个组件，或创建一个新项目。"}</p>
              {!result.components.length && <button className="button secondary" onClick={() => showModal("settings")}><FolderOpen size={17} />配置存放路径</button>}
            </div>
          )}
        </section>
      </main>}
      <PluginCommandPrompt controller={plugins} />
      <PluginFeedback controller={plugins} managerVisible={false} />

      {modal === "create" && <CreateDialog sources={result.sources} settings={settings} onConfigurePaths={() => showModal("settings")} onClose={() => setModal(null)} onDone={(message, operation) => { setModal(null); void done(message, operation, false); }} />}
      {modal === "import" && <ImportDialog onClose={() => setModal(null)} onDone={(message, operation) => { setModal(null); void done(message, operation, false); }} />}
      {modal === "settings" && <SettingsDialog updater={updater} mcdk={mcdk} settings={settings} onSettings={setSettings} onClose={() => setModal(null)} onChanged={() => void refresh()} onNotice={setNotice} onOpenPluginPanel={(request) => { setModal(null); openPluginPanel(request); }} />}
      {modal === "warnings" && <WarningsDialog warnings={result.warnings} sources={result.sources} ignoredKeys={ignoredWarningKeys} onIgnore={setWarningIgnored} onRemoveSource={removeWarningSource} onClose={() => setModal(null)} onNotice={setNotice} />}
      {selected && <ComponentDialog component={selected} running={mcdk.count(selected.id) > 0} onClose={() => setSelected(null)} onDone={(message, operation, refreshAfter) => {
        setSelected(null);
        const updated = operation.component;
        if (!refreshAfter) {
          if (updated) {
            acceptComponent(updated);
          }
          setNotice(message);
        } else {
          void done(message);
        }
      }} onNotice={setNotice} />}
      {startupDialogs[0] && !updater.progress && <DialogLauncher request={{ kind: "startup", dialog: startupDialogs[0] }} onClose={dismissStartupDialog}><StartupUpdateDialog updater={updater} dialog={startupDialogs[0]} onClose={dismissStartupDialog} /></DialogLauncher>}
      {updater.error && <div className="app-update-error" role="alert"><strong>更新未完成</strong><p>{updater.error}</p><button className="button secondary" onClick={updater.clearError}>知道了</button></div>}
      {notice && <div className="toast" role="status">{notice}</div>}
    </div>{updater.progress && <UpdateProgress progress={updater.progress} />}</>
  );
}

export function StartupUpdateDialog({ dialog, onClose, updater }: { dialog: StartupDialog; onClose: () => void; updater: AppUpdater }) {
  if (dialog.kind === "updated") {
    return (
      <Modal title={`已更新至 ${displayVersion(dialog.currentVersion)}`} subtitle="首次启动更新日志" onClose={onClose}>
        <div className="release-dialog">
          <div className="release-heading"><Sparkles size={21} /><div><strong>更新已完成</strong><p>以下是此版本的主要变化。</p></div></div>
          <ul className="release-notes">{dialog.notes.map((note) => <li key={note}>{note}</li>)}</ul>
          <div className="dialog-actions"><button className="button primary" onClick={onClose}>知道了</button></div>
        </div>
      </Modal>
    );
  }

  const update = dialog.update;
  return (
    <Modal title={`发现新版本 ${displayVersion(update.latest_version ?? "")}`} subtitle={`当前版本 ${displayVersion(update.current_version)}`} onClose={onClose}>
      <div className="release-dialog">
        <div className="release-heading available"><Sparkles size={21} /><div><strong>{update.release_name || update.latest_version}</strong><p>{update.published_at ? `发布于 ${formatDate(update.published_at)}` : "GitHub 已发布新的正式版本。"}</p></div></div>
        {update.release_notes && <p className="remote-release-notes">{update.release_notes}</p>}
        <p className="release-download-note">更新包下载并校验完成后，将自动安装并重启 MCDH，无需操作安装向导。</p>
        <div className="dialog-actions"><button className="button secondary" onClick={onClose}>稍后提醒</button><UpdateButton updater={updater} version={update.latest_version} /></div>
      </div>
    </Modal>
  );
}

function NavItem({ active, icon, label, count, onClick }: { active: boolean; icon: ReactNode; label: string; count: number; onClick: () => void }) {
  return <button className={active ? "nav-item active" : "nav-item"} onClick={onClick}><span>{icon}</span>{label}<small>{count}</small></button>;
}

export function WarningsDialog({ warnings, sources, ignoredKeys, onIgnore, onRemoveSource, onClose, onNotice }: {
  warnings: DiscoveryWarning[];
  sources: SourceRecord[];
  ignoredKeys: Set<string>;
  onIgnore: (warning: DiscoveryWarning, ignored: boolean) => void;
  onRemoveSource: (source: SourceRecord) => Promise<void>;
  onClose: () => void;
  onNotice: (message: string) => void;
}) {
  const [busy, setBusy] = useState("");
  const openDirectory = async (warning: DiscoveryWarning) => {
    setBusy(`open:${warningKey(warning)}`);
    try {
      await api.openWarningDirectory(warning.path);
    } catch (error) {
      onNotice(errorMessage(error));
    } finally {
      setBusy("");
    }
  };
  const removeSource = async (source: SourceRecord) => {
    setBusy(`remove:${source.id}`);
    try {
      await onRemoveSource(source);
    } catch (error) {
      onNotice(errorMessage(error));
    } finally {
      setBusy("");
    }
  };
  return (
    <Modal title="扫描问题" subtitle="查看无法读取的路径并直接处理" onClose={onClose} wide>
      <div className="warnings-dialog">
        <div className="warnings-help"><TriangleAlert size={18} /><p>移除来源只会删除 MCDH 中的路径记录，不会删除磁盘文件。忽略状态保存在本机，可随时重新显示。</p></div>
        {warnings.length ? <div className="warning-list">{warnings.map((warning) => {
          const key = warningKey(warning);
          const source = sourceForWarning(warning, sources);
          const ignored = ignoredKeys.has(key);
          return (
            <article className={ignored ? "warning-item ignored" : "warning-item"} key={key}>
              <div className="warning-item-heading"><div><strong>{warning.message}</strong><p title={warning.path}>{warning.path || "未知路径"}</p></div>{ignored && <span><EyeOff size={12} />已忽略</span>}</div>
              <div className="warning-source">{source ? `${sourceText(source)}：${source.path}` : "未关联到可移除的来源记录"}</div>
              <div className="warning-actions">
                <button className="button secondary" disabled={!!busy || !warning.path} onClick={() => void openDirectory(warning)}><FolderOpen size={15} />打开文件夹</button>
                <button className="button danger" disabled={!!busy || !source} title={source ? "只移除 MCDH 来源记录" : "该问题未关联到来源记录"} onClick={() => source && void removeSource(source)}><Trash2 size={15} />移除来源</button>
                <button className="button secondary" disabled={!!busy} onClick={() => onIgnore(warning, !ignored)}>{ignored ? <Eye size={15} /> : <EyeOff size={15} />}{ignored ? "重新显示" : "忽略"}</button>
              </div>
            </article>
          );
        })}</div> : <div className="warnings-empty"><span><Eye size={22} /></span><strong>当前没有扫描问题</strong><p>刷新组件后，新问题会继续显示在主界面。</p></div>}
        <div className="dialog-actions"><button className="button primary" onClick={onClose}>完成</button></div>
      </div>
    </Modal>
  );
}

function ComponentCard({ component, pluginActions, mcdk, settings, quickExport, onOpen, onUpdate, onNotice }: { component: ComponentSummary; pluginActions?: ReactNode; mcdk: McdkController; settings: AppSettings; quickExport: QuickExportController; onOpen: () => void; onUpdate: (component: ComponentSummary, message: string) => void; onNotice: (text: string) => void }) {
  const [favoriteBusy, setFavoriteBusy] = useState(false);
  const size = useComponentSize(component);
  const icon = component.kind === "addon" ? <Box /> : component.kind === "material" ? <Palette /> : <Map />;
  const openDirectory = async () => {
    try { await api.openDirectory(component.id); } catch (error) { onNotice(errorMessage(error)); }
  };
  const openCode = async () => {
    try { await api.openVsCode(component.id); } catch (error) { onNotice(errorMessage(error)); }
  };
  const toggleFavorite = async () => {
    setFavoriteBusy(true);
    try {
      const favorite = !component.favorite;
      const operation = await api.metadata(component.id, component.name, component.tags, favorite);
      onUpdate(operation.component ?? { ...component, favorite }, favorite ? "已加入收藏" : "已取消收藏");
    } catch (error) {
      onNotice(errorMessage(error));
    } finally {
      setFavoriteBusy(false);
    }
  };
  return (
    <>
      <div className={`component-icon ${component.kind}`}>{icon}</div>
      <div className="component-heading">
        <div><h2 title={component.name}>{component.name}</h2><p title={component.path}>{component.path}</p></div>
        <div className="card-heading-actions"><button className={component.favorite ? "favorite-button active" : "favorite-button"} disabled={favoriteBusy || !!quickExport.busyId} aria-label={`${component.favorite ? "取消收藏" : "收藏"} ${component.name}`} aria-pressed={component.favorite} onClick={() => void toggleFavorite()}><Star size={18} fill={component.favorite ? "currentColor" : "none"} /></button><button className="card-menu" disabled={!!quickExport.busyId} title="配置组件" aria-label={`配置 ${component.name}`} onClick={onOpen}><MoreHorizontal size={19} /></button></div>
      </div>
      <div className="badges">
        <span>{kindText[component.kind]}</span>
        {component.version && <span>v{component.version.join(".")}</span>}
        {component.mcs && <span className="mcs-badge">MCS</span>}
        <span>{originText(component)}</span>
      </div>
      <div className="tag-row">{component.tags.length ? component.tags.map((value) => <span key={value}><Hash size={11} />{value}</span>) : <em>暂无标签</em>}</div>
      <footer>
        <span>{formatDate(component.modified_at)} · {formatBytes(size)}</span>
        <div>{pluginActions}<LaunchGameButton componentId={component.id} name={component.name} mcdk={mcdk} disabled={!!quickExport.busyId} /><button title="打开目录" onClick={() => void openDirectory()}><FolderOpen size={16} /></button><button title="用 VS Code 打开" onClick={() => void openCode()}><Code2 size={16} /></button><QuickExportButton component={component} settings={settings} controller={quickExport} running={mcdk.count(component.id) > 0} /></div>
      </footer>
    </>
  );
}

export function CreateDialog({ sources, settings, onConfigurePaths, onClose, onDone }: DialogProps & { sources: SourceRecord[]; settings: AppSettings; onConfigurePaths: () => void }) {
  const [name, setName] = useState("");
  const [kind, setKind] = useState<ComponentKind>("addon");
  const [destination, setDestination] = useState("");
  const [mcs, setMcs] = useState(false);
  const [namespace, setNamespace] = useState("mcdh");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const destinations = useMemo(
    () => sources.filter((source) => mcs ? source.kind === "mcs_auto" && mcsPathMatchesKind(source.path, kind) : source.kind === "library"),
    [kind, mcs, sources],
  );
  useEffect(() => {
    setDestination((current) => {
      if (destinations.some((source) => source.path === current)) return current;
      const preferred = destinations.find((source) => source.path === settings.default_destination);
      return preferred?.path ?? destinations[0]?.path ?? "";
    });
  }, [destinations, settings.default_destination]);
  const submit = async (event: FormEvent) => {
    event.preventDefault(); setBusy(true); setError("");
    try { const result = await api.create({ name, kind, destination, mcs_compatible: mcs, namespace: mcs ? namespace : undefined }); onDone(`已创建到 ${result.actual_path}${result.warnings?.length ? "；" + result.warnings.join("；") : ""}`, result, false); }
    catch (reason) { setError(errorMessage(reason)); } finally { setBusy(false); }
  };
  return (
    <Modal title="新建组件" subtitle="从本地参数化模板生成干净项目" onClose={onClose}>
      <form onSubmit={submit} className="dialog-form">
        <Field label="组件名称"><input required autoFocus value={name} onChange={(event) => setName(event.target.value)} placeholder="例如：冒险工具包" /></Field>
        <Field label="组件类型"><div className="kind-picker">{(["addon", "material", "map"] as ComponentKind[]).map((value) => <button type="button" className={kind === value ? "selected" : ""} key={value} onClick={() => setKind(value)}>{value === "addon" ? <Box /> : value === "material" ? <Palette /> : <Map />}<span>{kindText[value]}</span></button>)}</div></Field>
        <CheckRow checked={mcs} onChange={setMcs} label="生成 MCS 兼容配置" hint="启用后只显示与组件类型匹配的 MCStudio 分类目录" />
        {mcs && <Field label="命名空间"><input required pattern="[a-z][a-z0-9_]{0,63}" value={namespace} onChange={(event) => setNamespace(event.target.value)} placeholder="mcdh" /></Field>}
        <Field label="生成位置">{destinations.length ? <select required value={destination} onChange={(event) => setDestination(event.target.value)}>{destinations.map((source) => <option key={source.id} value={source.path}>{destinationLabel(source)}</option>)}</select> : <div className="empty-destination"><span>{mcs ? "尚未配置匹配的 MCS 作品目录。" : "尚未配置组件库目录。"}</span><button type="button" className="button secondary" aria-label="前往设置" onClick={onConfigurePaths}>前往设置</button></div>}</Field>
        {error && <FormError>{error}</FormError>}
        <DialogActions busy={busy} disabled={!destination} onClose={onClose} submit="创建组件" />
      </form>
    </Modal>
  );
}

export function ImportDialog({ onClose, onDone }: DialogProps) {
  const [source, setSource] = useState("");
  const [destination, setDestination] = useState("");
  const [mcs, setMcs] = useState(false);
  const [full, setFull] = useState(false);
  const [policy, setPolicy] = useState<IdentityPolicy>("error");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const chooseSource = async (directory: boolean) => {
    const chosen = await open(directory ? { directory: true, multiple: false } : { multiple: false, filters: [{ name: "组件包", extensions: ["zip", "mcpack", "mcaddon"] }] });
    if (typeof chosen === "string") setSource(chosen);
  };
  const submit = async (event: FormEvent) => {
    event.preventDefault(); setBusy(true); setError("");
    try { const result = await api.import({ source, destination, mcs_compatible: mcs, identity_policy: policy, content_mode: full ? "full" : "clean" }); onDone(`已导入到 ${result.actual_path}${result.warnings?.length ? "；" + result.warnings.join("；") : ""}`, result, false); }
    catch (reason) { setError(errorMessage(reason)); } finally { setBusy(false); }
  };
  return <Modal title="导入组件" subtitle="支持文件夹、ZIP、mcpack 和 mcaddon" onClose={onClose}><form onSubmit={submit} className="dialog-form"><Field label="导入来源"><div className="path-row"><input required value={source} onChange={(event) => setSource(event.target.value)} placeholder="选择组件包或文件夹" /><button type="button" onClick={() => void chooseSource(false)}>选文件</button><button type="button" onClick={() => void chooseSource(true)}>选文件夹</button></div></Field><PathField label="存放位置" value={destination} onChange={setDestination} /><Field label="遇到重复 UUID"><select value={policy} onChange={(event) => setPolicy(event.target.value as IdentityPolicy)}><option value="error">停止并提示</option><option value="regenerate">生成全新 UUID</option><option value="preserve">保留原 UUID</option></select></Field><CheckRow checked={full} onChange={setFull} label="完整恢复" hint="保留点号项、MCS 配置和开发辅助文件；关闭时按游戏内容清洁导入" /><CheckRow checked={mcs} onChange={setMcs} label="导入为 MCS 组件" hint="将生成新的 MCS UID 与兼容配置" />{error && <FormError>{error}</FormError>}<DialogActions busy={busy} onClose={onClose} submit="开始导入" /></form></Modal>;
}

type SettingsSection = "paths" | "identity" | "appearance" | "tools" | "plugins" | "quickExport" | "exports" | "about";

const FEEDBACK_URL = "https://github.com/xiaobo121388/MCDevHelper/issues/new";

export function SettingsDialog({ settings: initialSettings, mcdk, updater, onSettings, onClose, onChanged, onNotice, onOpenPluginPanel }: { settings: AppSettings; mcdk: McdkController; updater: AppUpdater; onSettings: (settings: AppSettings) => void; onClose: () => void; onChanged: () => void; onNotice: (message: string) => void; onOpenPluginPanel: (request: PluginPanelRequest) => void }) {
  const [sources, setSources] = useState<SourceRecord[]>([]);
  const [settings, setSettings] = useState(initialSettings);
  const [vscode, setVscode] = useState<{ available: boolean; path?: string; custom: boolean } | null>(null);
  const [section, setSection] = useState<SettingsSection>("paths");
  const [appVersion, setAppVersion] = useState("");
  const [updateResult, setUpdateResult] = useState<UpdateCheckResult | null>(null);
  const [updateError, setUpdateError] = useState("");
  const [busy, setBusy] = useState("");
  const load = useCallback(async () => {
    try {
      const [nextSources, nextSettings, nextVersion] = await Promise.all([
        api.sources(), api.settings(), api.version(),
      ]);
      setSources(nextSources);
      setSettings(nextSettings);
      setAppVersion(nextVersion);
      onSettings(nextSettings);
    } catch (error) {
      onNotice(errorMessage(error));
    }
  }, [onNotice, onSettings]);
  useEffect(() => { void load(); }, [load]);
  useEffect(() => {
    if (section !== "tools") return;
    let active = true;
    void api.vscodeStatus().then((value) => { if (active) setVscode(value); }).catch((error) => { if (active) onNotice(errorMessage(error)); });
    return () => { active = false; };
  }, [section, onNotice]);
  const add = async (kind: "library" | "single" | "mcs") => {
    const path = await open({ directory: true, multiple: false });
    if (typeof path !== "string") return;
    setBusy(kind);
    try {
      if (kind === "library") await api.addLibrary(path);
      else if (kind === "single") await api.addSingle(path);
      else await api.addMcsPath(path);
      await load();
      onChanged();
    } catch (error) {
      onNotice(errorMessage(error));
    } finally {
      setBusy("");
    }
  };
  const rescanMcs = async () => {
    setBusy("scan");
    try {
      const found = await api.rescanMcsPaths();
      await load();
      onChanged();
      onNotice(`已保存 ${found.length} 个 MCS 分类目录。`);
    } catch (error) {
      onNotice(errorMessage(error));
    } finally {
      setBusy("");
    }
  };
  const remove = async (source: SourceRecord) => {
    try {
      await api.removeSource(source.id);
      if (settings.default_destination === source.path) {
        const saved = await api.setSettings({ ...settings, default_destination: undefined });
        setSettings(saved);
        onSettings(saved);
      }
      await load();
      onChanged();
    } catch (error) {
      onNotice(errorMessage(error));
    }
  };
  const save = async () => {
    setBusy("save");
    try {
      const saved = await api.setSettings(settings);
      setSettings(saved);
      onSettings(saved);
      onNotice("设置已保存。");
    } catch (error) {
      onNotice(errorMessage(error));
    } finally {
      setBusy("");
    }
  };
  const chooseVsCode = async () => { const path = await open({ multiple: false, filters: [{ name: "Visual Studio Code", extensions: ["exe"] }] }); if (typeof path !== "string") return; try { await api.setVsCodePath(path); setVscode(await api.vscodeStatus()); } catch (error) { onNotice(errorMessage(error)); } };
  const clearVsCode = async () => { try { await api.setVsCodePath(); setVscode(await api.vscodeStatus()); } catch (error) { onNotice(errorMessage(error)); } };
  const copyMcpConfig = async () => { try { await navigator.clipboard.writeText(await api.mcpClientConfig()); onNotice("MCP 客户端配置已复制。" ); } catch (error) { onNotice(errorMessage(error)); } };
  const checkForUpdates = async () => {
    setBusy("update");
    setUpdateError("");
    try {
      setUpdateResult(await api.checkForUpdates());
    } catch (error) {
      setUpdateResult(null);
      setUpdateError(errorMessage(error));
    } finally {
      setBusy("");
    }
  };
  const openGitHub = async (url: string) => {
    if (!isOfficialMcdhUrl(url)) {
      onNotice("拒绝打开非官方 MCDH 链接。");
      return;
    }
    try {
      await openUrl(url);
    } catch (error) {
      onNotice(errorMessage(error));
    }
  };
  const close = () => { applyAppearance(initialSettings); onClose(); };
  const destinationSources = sources.filter((source) => source.kind !== "single");
  const settingsNavigation: { id: SettingsSection; label: string; icon: ReactNode }[] = [
    { id: "paths", label: "路径管理", icon: <FolderCog size={17} /> },
    { id: "identity", label: "MCS 身份", icon: <UserRound size={17} /> },
    { id: "appearance", label: "外观", icon: <Palette size={17} /> },
    { id: "tools", label: "开发工具", icon: <Code2 size={17} /> },
    { id: "plugins", label: "插件", icon: <Puzzle size={17} /> },
    { id: "quickExport", label: "一键导出", icon: <Archive size={17} /> },
    { id: "exports", label: "自定义导出", icon: <Archive size={17} /> },
    { id: "about", label: "关于", icon: <Info size={17} /> },
  ];
  return (
    <Modal title="设置" subtitle="按类别管理路径、身份、外观与开发工具" onClose={close} wide className="settings-modal">
      <div className="settings-layout">
        <nav className="settings-nav" aria-label="设置分类">
          {settingsNavigation.map((item) => (
            <button
              key={item.id}
              title={item.label}
              className={section === item.id ? "active" : ""}
              aria-current={section === item.id ? "page" : undefined}
              onClick={() => setSection(item.id)}
            >
              {item.icon}<span>{item.label}</span><ChevronRight size={14} />
            </button>
          ))}
        </nav>

        <div className="settings-panel">
          <div className="settings-panel-body">
            {section === "plugins" && <PluginSettings onNotice={onNotice} onOpenPanel={(request) => { if (!nativeWindows) applyAppearance(initialSettings); onOpenPluginPanel(request); }} />}
            {section === "quickExport" && <QuickExportOptions value={settings.quick_export ?? DEFAULT_QUICK_EXPORT} disabled={!!busy} onChange={(quick_export) => setSettings((current) => ({ ...current, quick_export }))} />}
            {section === "exports" && <CustomExportSettings />}
            {section === "paths" && <section>
              <div className="section-heading"><div><h3>路径管理</h3><p>首次无记录时自动发现 MCS；之后只使用这里保存的目录。</p></div><button className="button secondary" disabled={!!busy} onClick={() => void rescanMcs()}><ScanSearch size={16} />重新扫描 MCS</button></div>
              <div className="source-actions"><button className="button secondary" disabled={!!busy} onClick={() => void add("library")}><Folder size={17} />添加组件库</button><button className="button secondary" disabled={!!busy} onClick={() => void add("single")}><Box size={17} />添加单个组件</button><button className="button secondary" disabled={!!busy} onClick={() => void add("mcs")}><Sparkles size={17} />添加 MCS 路径</button></div>
              <div className="source-list">{sources.map((source) => <div className="source-row" key={source.id}><span>{source.kind === "mcs_auto" ? <Sparkles size={17} /> : source.kind === "library" ? <Folder size={17} /> : <Box size={17} />}</span><div><strong>{sourceText(source)}</strong><p title={source.path}>{source.path}</p></div><button aria-label={`移除 ${source.path}`} onClick={() => void remove(source)}><X size={16} /></button></div>)}{!sources.length && <p className="source-empty">尚未保存来源目录。</p>}</div>
              <Field label="新建组件默认位置"><select value={settings.default_destination ?? ""} onChange={(event) => setSettings((value) => ({ ...value, default_destination: event.target.value || undefined }))}><option value="">不指定（使用可用列表第一项）</option>{destinationSources.map((source) => <option key={source.id} value={source.path}>{destinationLabel(source)}</option>)}</select></Field>
            </section>}

            {section === "identity" && <section>
              <div className="section-heading"><div><h3>MCStudio 开发者身份</h3><p>这些信息只用于生成本地 MCS 兼容文件，不用于登录。</p></div><UserRound size={19} /></div>
              <div className="settings-grid"><Field label="开发者昵称"><input value={settings.developer_nickname} onChange={(event) => setSettings((value) => ({ ...value, developer_nickname: event.target.value }))} /></Field><Field label="开发者账号"><input value={settings.developer_account} onChange={(event) => setSettings((value) => ({ ...value, developer_account: event.target.value }))} /></Field><Field label="用户 ID"><input value={settings.developer_user_id} onChange={(event) => setSettings((value) => ({ ...value, developer_user_id: event.target.value }))} /></Field></div>
            </section>}

            {section === "appearance" && <AppearanceSettings value={settings} disabled={!!busy} onChange={(appearance) => {
              setSettings((current) => ({ ...current, ...appearance }));
              applyAppearance(appearance);
            }} />}

            {section === "tools" && <section>
              <div className="section-heading"><div><h3>开发工具</h3><p>配置编辑器，以及供 AI 使用的本地 MCP 服务。</p></div><Code2 size={19} /></div>
              <McdkSettings mcdk={mcdk} />
              <div className="settings-tool"><div><strong>Visual Studio Code</strong><p>{vscode?.available ? vscode.path : "未检测到 Code.exe，可手动指定。"}</p></div><div className="settings-tool-actions"><button className="button secondary" onClick={() => void chooseVsCode()}>选择程序</button>{vscode?.custom && <button className="button secondary" onClick={() => void clearVsCode()}>恢复自动检测</button>}</div></div>
              <div className="settings-tool"><div><strong>AI / MCP</strong><p>独立 stdio 服务，只读写本机组件，不监听网络端口。</p></div><div className="settings-tool-actions"><button className="button secondary" onClick={() => void copyMcpConfig()}>复制客户端配置</button></div></div>
            </section>}

            {section === "about" && <section>
              <div className="about-product"><span className="brand-mark"><Boxes size={21} /></span><div><h3>MCDH · MCDevHelper</h3><p>网易中国版 PE 创作者的本地组件管理工具</p></div><strong>v{appVersion || "…"}</strong></div>
              <div className="about-note"><Info size={17} /><p>启动时检查正式版本。确认更新后在应用内下载，校验完成后自动安装并重启，保留现有设置和组件。</p></div>
              <div className="settings-tool"><div><strong>检查更新</strong><p>启动时会自动检查，也可以在这里立即重新查询最新正式 Release。</p></div><div className="settings-tool-actions"><button className="button primary" disabled={busy === "update"} onClick={() => void checkForUpdates()}><RefreshCw className={busy === "update" ? "spin" : ""} size={16} />{busy === "update" ? "检查中…" : "检查更新"}</button></div></div>
              {updateError && <div className="update-result error"><TriangleAlert size={17} /><div><strong>检查失败</strong><p>{updateError}</p></div></div>}
              {updateResult && <div className={`update-result ${updateResult.update_available ? "available" : "current"}`}>
                <Info size={17} />
                <div>
                  <strong>{updateResult.no_release ? "未找到公开 Release" : updateResult.update_available ? `发现新版本 ${updateResult.latest_version}` : "当前已是最新版本"}</strong>
                  <p>{updateResult.no_release ? "仓库可能尚未发布正式版本，或当前未公开。" : `${updateResult.release_name || updateResult.latest_version}${updateResult.published_at ? ` · ${formatDate(updateResult.published_at)}` : ""}`}</p>
                </div>
                <div className="settings-tool-actions">{updateResult.update_available && <UpdateButton updater={updater} version={updateResult.latest_version} />}{updateResult.release_url && <button className="button secondary" onClick={() => void openGitHub(updateResult.release_url!)}>查看 Release<ExternalLink size={14} /></button>}</div>
              </div>}
              <div className="settings-tool"><div><strong>反馈问题</strong><p>在 GitHub 新建 Issue；提交内容前由你自行确认。</p></div><div className="settings-tool-actions"><button className="button secondary" onClick={() => void openGitHub(FEEDBACK_URL)}><MessageSquare size={16} />打开反馈页面<ExternalLink size={14} /></button></div></div>
            </section>}
          </div>
          <div className="settings-footer"><button className="button secondary" onClick={close}>关闭</button>{section !== "exports" && section !== "plugins" && <button className="button primary" disabled={!!busy} onClick={() => void save()}><Save size={16} />{busy === "save" ? "保存中…" : "保存设置"}</button>}</div>
        </div>
      </div>
    </Modal>
  );
}

export function ComponentDialog({ component, running = false, onClose, onDone, onNotice }: { component: ComponentSummary; running?: boolean; onClose: () => void; onDone: (message: string, operation: OperationResult, refreshAfter: boolean) => void; onNotice: (message: string) => void }) {
  const [section, setSection] = useState<ConfigSection>("info");
  const size = useComponentSize(component);
  const [displayName, setDisplayName] = useState(component.name);
  const [tags, setTags] = useState(component.tags.join(", "));
  const [favorite, setFavorite] = useState(component.favorite);
  const edited = useRef({ name: false, tags: false, favorite: false });
  useEffect(() => {
    if (!edited.current.name) setDisplayName(component.name);
    if (!edited.current.tags) setTags(component.tags.join(", "));
    if (!edited.current.favorite) setFavorite(component.favorite);
  }, [component.name, component.tags, component.favorite]);
  const [destination, setDestination] = useState("");
  const [exportDestination, setExportDestination] = useState(readLastExportDestination);
  const [exportConflict, setExportConflict] = useState<{ contentMode: ContentMode; destination: string; path: string } | null>(null);
  const [mcs, setMcs] = useState(false);
  const [identity, setIdentity] = useState<"preserve" | "regenerate">("regenerate");
  const [part, setPart] = useState<VersionPart>("patch");
  const [operationBusy, setBusy] = useState("");
  const customExport = useCustomExport(component, exportDestination, (operation, selectedDestination) => {
    writeLastExportDestination(selectedDestination);
    onDone("自定义导出已完成", operation, false);
  }, onNotice);
  const busy = operationBusy || (customExport.busy ? "custom-export" : "");
  const run = async (label: string, action: () => Promise<OperationResult>, message: string, refreshAfter = true) => { setBusy(label); try { onDone(message, await action(), refreshAfter); } catch (error) { if (!isExportSourceCancelled(error)) onNotice(errorMessage(error)); } finally { setBusy(""); } };
  const needDestination = () => { if (destination) return true; onNotice("请先选择目标目录。" ); return false; };
  const runExport = async (contentMode: ContentMode, conflictPolicy: ExportConflictPolicy = "error", selectedDestination = exportDestination) => {
    if (!selectedDestination) { onNotice("请先选择导出目录。"); return; }
    setBusy(`export-${contentMode}`);
    try {
      const operation = await withExportSource(component, () => api.export({ component_id: component.id, destination: selectedDestination, content_mode: contentMode, conflict_policy: conflictPolicy }));
      writeLastExportDestination(selectedDestination);
      setExportConflict(null);
      onDone(contentMode === "clean" ? "游戏 ZIP 已导出" : "完整 ZIP 已导出", operation, false);
    } catch (error) {
      if (isExportSourceCancelled(error)) return;
      const conflictPath = destinationExistsPath(error);
      if (conflictPolicy === "error" && conflictPath !== undefined) {
        setExportConflict({ contentMode, destination: selectedDestination, path: conflictPath });
      } else {
        onNotice(errorMessage(error));
      }
    } finally {
      setBusy("");
    }
  };
  const remove = async () => {
    if (!await confirmAction(`确定删除“${component.name}”吗？`)) return;
    if (!await confirmAction(`再次确认：将永久删除磁盘目录\n${component.path}\n此操作无法撤销。`)) return;
    void run("delete", () => api.delete(component.id), "组件已删除");
  };
  return (
    <Modal title={component.name} onClose={onClose} wide className="component-config-modal" heading={<ConfigHeading component={component} kind={kindText[component.kind]} source={originText(component)} disabled={!desktop || !!busy} onEdit={() => void openDialogWindow({ kind: "mcdk_editor", componentId: component.id }).catch(error => onNotice(errorMessage(error)))} />}>
      <ConfigTabs selected={section} onSelect={setSection} exportBusy={customExport.busy || operationBusy.startsWith("export-")} />
      <ConfigPanel id="info" selected={section}>
        <div className="config-info-layout">
          <div className="config-block"><h3>组件资料</h3>
            <Field label="显示名称"><input required value={displayName} onChange={event => { edited.current.name = true; setDisplayName(event.target.value); }} placeholder="组件显示名称" /></Field>
            <Field label="标签（使用逗号分隔）"><input value={tags} onChange={event => { edited.current.tags = true; setTags(event.target.value); }} placeholder="开发, 测试" /></Field>
            <CheckRow checked={favorite} onChange={value => { edited.current.favorite = true; setFavorite(value); }} label="收藏组件" />
            <div className="config-actions"><button className="button primary" disabled={!!busy || !displayName.trim() || (running && !!component.mcs)} onClick={() => void run("metadata", () => api.metadata(component.id, displayName, tags.split(/[,，]/), favorite), "组件信息已保存", false)}><Save size={15} />{busy === "metadata" ? "保存中…" : "保存组件信息"}</button></div>
          </div>
          <aside className="config-summary" aria-label="项目概览"><h3>项目概览</h3><dl>
            <dt>包版本</dt><dd>{component.version?.join(".") ?? "未声明"}</dd>
            <dt>清单文件</dt><dd>{component.manifests.length} 个</dd>
            <dt>组件大小</dt><dd>{formatBytes(size)}</dd>
            <dt>修改时间</dt><dd>{formatDate(component.modified_at)}</dd>
          </dl>{running && <p className="config-running">MCDK 运行中</p>}</aside>
        </div>
      </ConfigPanel>
      <ConfigPanel id="manifest" selected={section}>
        <div className="config-block"><h3>版本与标识</h3>
          <div className="config-action-row"><div><strong>包版本</strong><p>当前版本：{component.version?.join(".") ?? "未声明"}</p></div><div className="config-actions"><select aria-label="版本提升级别" value={part} onChange={event => setPart(event.target.value as VersionPart)}><option value="patch">修订 · Patch</option><option value="minor">次版本 · Minor</option><option value="major">主版本 · Major</option></select><button className="button secondary" disabled={!!busy || running} onClick={() => void run("version", () => withExportSource(component, () => api.bumpVersion(component.id, part)), "版本已提升", false)}>提升版本</button></div></div>
          <div className="config-action-row"><div><strong>Manifest UUID</strong><p>重新生成包和模块标识，并同步内部依赖。</p></div><button className="button secondary" disabled={!!busy || running} onClick={() => void run("uuid", () => withExportSource(component, () => api.regenerateUuids(component.id)), "UUID 已重新生成", false)}>随机重生</button></div>
        </div>
        <div className="config-block"><h3>清单文件 <small>{component.manifests.length}</small></h3>{component.manifests.length ? <ul className="config-manifests">{component.manifests.map(m => <li key={m.path}><div><strong>{m.name || "Manifest"}</strong><span>{m.version?.join(".")}</span></div><code>{m.path}</code></li>)}</ul> : <p className="config-muted">未识别到清单文件</p>}</div>
      </ConfigPanel>
      <ConfigPanel id="export" selected={section}>
        <div className="config-block"><h3>打包来源</h3><ExportSourceEditor componentId={component.id} projectPath={component.path} disabled={!!busy} onBusy={value => setBusy(value ? "source" : "")} onNotice={onNotice} /></div>
        <div className="config-block"><h3>导出文件</h3>
          <DirectoryInput label="导出目录" value={exportDestination} disabled={!!busy} onError={onNotice} onChange={value => { setExportDestination(value); setExportConflict(null); }} />
          <div className="config-actions"><button className="button primary" disabled={!!busy} onClick={() => void runExport("clean")}><Archive size={16} />{busy === "export-clean" ? "导出中…" : "导出游戏 ZIP"}</button><button className="button secondary" disabled={!!busy} title="保留点号项、MCS 配置和开发辅助文件" onClick={() => void runExport("full")}><Archive size={16} />{busy === "export-full" ? "导出中…" : "导出完整 ZIP"}</button></div>
        </div>
        {customExport.profiles.length > 0 && <div className="config-block"><h3>自定义导出</h3><div className="config-actions"><CustomExportButtons controller={customExport} disabled={!!busy} gameRunning={running} /></div></div>}
        <CustomExportTaskPanel controller={customExport} />
        {exportConflict && <div className="export-conflict" role="alert"><div><strong>导出文件已存在</strong><p title={exportConflict.path}>{exportConflict.path}</p></div><div className="export-conflict-actions"><button className="button secondary" disabled={!!busy} onClick={() => setExportConflict(null)}>取消</button><button className="button secondary" disabled={!!busy} onClick={() => void runExport(exportConflict.contentMode, "rename", exportConflict.destination)}>添加后缀</button><button className="button danger" disabled={!!busy} onClick={() => void runExport(exportConflict.contentMode, "overwrite", exportConflict.destination)}>覆盖原文件</button></div></div>}
      </ConfigPanel>
      <ConfigPanel id="files" selected={section}>
        <div className="config-block"><h3>复制与移动</h3>
          <DirectoryInput label="目标目录" value={destination} disabled={!!busy} onError={onNotice} onChange={setDestination} />
          <div className="config-transfer-options"><Field label="复制 UUID"><select value={identity} onChange={event => setIdentity(event.target.value as typeof identity)}><option value="regenerate">生成新的</option><option value="preserve">保留</option></select></Field><CheckRow checked={mcs} onChange={setMcs} label="目标为 MCS 分类目录" /></div>
          <div className="config-actions"><button className="button secondary" disabled={!!busy} onClick={() => needDestination() && void run("copy", () => api.copy({ component_id: component.id, destination, mcs_compatible: mcs, identity_policy: identity }), "组件已复制")}><Copy size={16} />复制</button><button className="button secondary" disabled={!!busy || running} onClick={async () => needDestination() && await confirmAction("移动完成后原目录将被移除，是否继续？") && void run("move", () => api.move({ component_id: component.id, destination, mcs_compatible: mcs }), "组件已移动")}><FolderCog size={16} />移动</button></div>
        </div>
        <div className="config-block"><div className="config-action-row config-delete"><div><strong>永久删除组件</strong><p>将删除磁盘上的组件目录，此操作无法撤销。</p></div><button className="button danger" disabled={!!busy || running} onClick={remove}><Trash2 size={16} />删除</button></div></div>
      </ConfigPanel>
    </Modal>
  );
}

export function Modal({ title, subtitle, heading, onClose, children, wide = false, className = "" }: { title: string; subtitle?: string; heading?: ReactNode; onClose: () => void; children: ReactNode; wide?: boolean; className?: string }) {
  return <div className={dialogRequest ? "standalone-modal" : "modal-backdrop"} role="presentation" onMouseDown={(event) => event.target === event.currentTarget && onClose()}><section className={["modal", wide ? "wide" : "", className].filter(Boolean).join(" ")} role="dialog" aria-modal={dialogRequest ? undefined : true} aria-labelledby="modal-title"><header>{heading ?? <div><h2 id="modal-title">{title}</h2>{subtitle && <p title={subtitle}>{subtitle}</p>}</div>}{!dialogRequest && <button aria-label="关闭" onClick={onClose}><X size={19} /></button>}</header><div className="modal-content">{children}</div></section></div>;
}

function Field({ label, children }: { label: string; children: ReactNode }) { return <label className="field"><span>{label}</span>{children}</label>; }
function PathField({ label, value, onChange }: { label: string; value: string; onChange: (value: string) => void }) { const choose = async () => { const path = await open({ directory: true, multiple: false }); if (typeof path === "string") onChange(path); }; return <Field label={label}><div className="path-row"><input required value={value} onChange={(event) => onChange(event.target.value)} placeholder="选择一个可写目录" /><button type="button" onClick={() => void choose()}>浏览</button></div></Field>; }
function CheckRow({ checked, onChange, label, hint }: { checked: boolean; onChange: (value: boolean) => void; label: string; hint?: string }) { return <label className="check-row"><input type="checkbox" checked={checked} onChange={(event) => onChange(event.target.checked)} /><span><strong>{label}</strong>{hint && <small>{hint}</small>}</span></label>; }
function FormError({ children }: { children: ReactNode }) { return <p className="form-error">{children}</p>; }
function DialogActions({ busy, disabled = false, onClose, submit }: { busy: boolean; disabled?: boolean; onClose: () => void; submit: string }) { return <div className="dialog-actions"><button type="button" className="button secondary" onClick={onClose}>取消</button><button type="submit" className="button primary" disabled={busy || disabled}>{busy ? "处理中…" : submit}</button></div>; }
interface DialogProps { onClose: () => void; onDone: (message: string, operation?: OperationResult, refreshAfter?: boolean) => void; }
function countKind(components: ComponentSummary[], kind: ComponentKind) { return components.filter((component) => component.kind === kind).length; }
function originText(component: ComponentSummary) { if (component.mcs) return "MCStudio"; if (component.origin.kind === "single") return "单独路径"; return "组件库"; }
const dateFormatter = new Intl.DateTimeFormat("zh-CN", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
const byName = new Intl.Collator("zh-CN");
const byNumericName = new Intl.Collator("zh-CN", { numeric: true, sensitivity: "base" });
function formatDate(value?: string) { return value ? dateFormatter.format(new Date(value)) : "时间未知"; }
function formatBytes(value: number | null | undefined) {
  if (value === undefined) return "大小计算中";
  if (value === null) return "大小未知";
  if (value < 1024) return `${value} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let size = value / 1024;
  let unit = units[0];
  for (let index = 1; size >= 1024 && index < units.length; index += 1) {
    size /= 1024;
    unit = units[index];
  }
  return `${size >= 10 ? size.toFixed(0) : size.toFixed(1)} ${unit}`;
}
function compareComponents(left: ComponentSummary, right: ComponentSummary, key: Exclude<SortKey, "size">) {
  if (key === "name") return byNumericName.compare(left.name, right.name);
  const field = key === "updated" ? "updated_at" : key === "created" ? "created_at" : "modified_at";
  return Date.parse(left[field] ?? "1970-01-01") - Date.parse(right[field] ?? "1970-01-01");
}
function mcsPathMatchesKind(path: string, kind: ComponentKind) { const category = path.split(/[\\/]/).filter(Boolean).at(-1)?.toLocaleLowerCase(); if (kind === "addon") return category === "addon"; if (kind === "map") return category === "map"; return category === "material" || category === "light"; }
function sourceText(source: SourceRecord) { if (source.kind === "mcs_auto") return "MCS 作品目录"; if (source.kind === "library") return "组件库"; return "单个组件"; }
function destinationLabel(source: SourceRecord) { const name = source.path.split(/[\\/]/).filter(Boolean).at(-1) ?? source.path; return `${source.kind === "mcs_auto" ? `MCStudio · ${name}` : "组件库"} — ${source.path}`; }
export function warningKey(warning: DiscoveryWarning) { return `${normalizeWarningPath(warning.path)}\n${warning.message}`; }
function normalizeWarningPath(path: string) { return path.replace(/\//g, "\\").replace(/\\+$/, "").toLocaleLowerCase(); }
function sourceForWarning(warning: DiscoveryWarning, sources: SourceRecord[]) {
  const warningPath = normalizeWarningPath(warning.path);
  return sources
    .filter((source) => { const sourcePath = normalizeWarningPath(source.path); return warningPath === sourcePath || warningPath.startsWith(`${sourcePath}\\`); })
    .sort((left, right) => right.path.length - left.path.length)[0];
}
export function readIgnoredWarningKeys() {
  if (typeof window === "undefined") return new Set<string>();
  try {
    const stored = JSON.parse(window.localStorage.getItem(IGNORED_WARNINGS_STORAGE_KEY) ?? "[]");
    return new Set<string>(Array.isArray(stored) ? stored.filter((value): value is string => typeof value === "string") : []);
  } catch {
    return new Set<string>();
  }
}
export function writeIgnoredWarningKeys(keys: Set<string>) {
  if (typeof window === "undefined") return;
  try { window.localStorage.setItem(IGNORED_WARNINGS_STORAGE_KEY, JSON.stringify([...keys].sort())); } catch { /* Storage can be unavailable in restricted WebViews. */ }
}
function readLastExportDestination() {
  if (typeof window === "undefined") return "";
  try { return window.localStorage.getItem(LAST_EXPORT_DESTINATION_STORAGE_KEY) ?? ""; } catch { return ""; }
}
function writeLastExportDestination(destination: string) {
  if (typeof window === "undefined") return;
  try { window.localStorage.setItem(LAST_EXPORT_DESTINATION_STORAGE_KEY, destination); } catch { /* Storage can be unavailable in restricted WebViews. */ }
}
function readLastLaunchedVersion() {
  if (typeof window === "undefined") return null;
  try { return window.localStorage.getItem(LAST_LAUNCHED_VERSION_STORAGE_KEY); } catch { return null; }
}
function writeLastLaunchedVersion(version: string) {
  if (typeof window === "undefined") return;
  try { window.localStorage.setItem(LAST_LAUNCHED_VERSION_STORAGE_KEY, version); } catch { /* Storage can be unavailable in restricted WebViews. */ }
}
function shouldShowReleaseNotes(previousVersion: string | null, currentVersion: string) {
  if (!previousVersion) return true;
  const previous = parseVersion(previousVersion);
  const current = parseVersion(currentVersion);
  if (!previous || !current) return previousVersion.trim() !== currentVersion.trim();
  return current.some((part, index) => part > previous[index] && current.slice(0, index).every((value, before) => value === previous[before]));
}
function parseVersion(version: string): [number, number, number] | null {
  const match = version.trim().match(/^[vV]?(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/);
  return match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null;
}
function displayVersion(version: string) { const normalized = version.trim().replace(/^[vV]/, ""); return normalized ? `v${normalized}` : "未知版本"; }
function isOfficialMcdhUrl(url: string) {
  try { const parsed = new URL(url); return parsed.protocol === "https:" && parsed.hostname === "github.com" && parsed.pathname.startsWith("/xiaobo121388/MCDevHelper/"); } catch { return false; }
}
function destinationExistsPath(error: unknown): string | undefined {
  let payload = error;
  if (typeof payload === "string") {
    try { payload = JSON.parse(payload); } catch { return undefined; }
  }
  if (!payload || typeof payload !== "object" || !("code" in payload) || payload.code !== "destination_exists") return undefined;
  return "path" in payload && typeof payload.path === "string" ? payload.path : "导出目录中的同名 ZIP";
}
function setsEqual(left: Set<string>, right: Set<string>) { return left.size === right.size && [...left].every((value) => right.has(value)); }
