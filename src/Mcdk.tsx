import { AppWindow, Download, LoaderCircle, Play, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, desktop, errorMessage } from "./api";
import type { McdkStatus } from "./types";

function launchAllowed(status: McdkStatus | null) {
  return !!status?.available && (status.sessions.length === 0 || (status.supports_lanes && status.sessions.every(s => !!s.lane)));
}

export function useMcdk(onNotice: (message: string) => void) {
  const [status, setStatus] = useState<McdkStatus | null>(null);
  const [launching, setLaunching] = useState<string | null>(null);
  const [error, setError] = useState("");
  const pending = useRef(false);
  const currentStatus = useRef<McdkStatus | null>(null);
  const lastExit = useRef<string | null | undefined>(undefined);
  const revision = useRef(0);
  const accept = useCallback((next: McdkStatus) => {
    revision.current += 1;
    currentStatus.current = next;
    setStatus(next);
    setError("");
    if (lastExit.current !== undefined && next.last_exit && next.last_exit.id !== lastExit.current
      && next.last_exit.exit_code !== null && next.last_exit.exit_code !== 0) {
      onNotice("MCDK 启动器异常退出（代码 " + next.last_exit.exit_code + "），请查看控制台输出。");
    }
    lastExit.current = next.last_exit?.id ?? null;
  }, [onNotice]);

  const refresh = useCallback(async () => {
    const before = revision.current;
    try {
      const next = await api.mcdkStatus();
      if (revision.current === before) accept(next);
    } catch (cause) { if (revision.current === before) setError(errorMessage(cause)); }
  }, [accept]);

  useEffect(() => {
    if (!desktop) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void (async () => {
      try {
        const stop = await api.onMcdkStatus((next) => { if (active) accept(next); });
        if (!active) { stop(); return; }
        unlisten = stop;
        const before = revision.current;
        const next = await api.mcdkStatus();
        if (active && revision.current === before) accept(next);
      } catch (cause) { if (active) setError(errorMessage(cause)); }
    })();
    return () => { active = false; unlisten?.(); };
  }, [accept]);

  const launch = async (id: string | null) => {
    const current = currentStatus.current;
    if (pending.current || !desktop || !launchAllowed(current) || (id === null && !current?.supports_lanes)) return;
    pending.current = true;
    revision.current += 1;
    setLaunching(id ?? "blank");
    try {
      if (id === null) await api.launchBlankGame(); else await api.launchGame(id);
      onNotice("已打开 MCDK 启动器");
    } catch (cause) { onNotice(errorMessage(cause)); }
    finally { await refresh(); pending.current = false; setLaunching(null); }
  };

  const update = async (action: () => Promise<McdkStatus>) => {
    const before = revision.current;
    try {
      const next = await action();
      if (revision.current === before) accept(next); else await refresh();
    }
    catch (cause) { await refresh(); setError(errorMessage(cause)); }
  };
  const count = (id: string) => status?.sessions.filter(s => s.component_id === id).length ?? 0;
  return { status, launching, error, launch, update, refresh, count, canLaunch: launchAllowed(status) && !launching };
}

export type McdkController = ReturnType<typeof useMcdk>;

export function BlankGameButton({ mcdk, iconOnly = false }: { mcdk: McdkController; iconOnly?: boolean }) {
  const waiting = mcdk.launching === "blank";
  const title = "启动无模组游戏（不进入世界）";
  return <button type="button" className={iconOnly ? "icon-button" : "button secondary"}
    title={title} aria-label={iconOnly ? title : undefined} aria-busy={waiting}
    disabled={!desktop || !mcdk.canLaunch || !mcdk.status?.supports_lanes} onClick={() => void mcdk.launch(null)}>
    {waiting ? <LoaderCircle size={16} className="mcdk-spin" /> : iconOnly ? <Play size={17} /> : <AppWindow size={15} />}
    {!iconOnly && "启动空白游戏"}
  </button>;
}

export function LaunchGameButton({ componentId, name, mcdk, disabled = false }: { componentId: string; name: string; mcdk: McdkController; disabled?: boolean }) {
  const running = mcdk.count(componentId) > 0;
  const waiting = mcdk.launching === componentId;
  const busy = disabled || !desktop || !mcdk.canLaunch;
  const title = running ? (mcdk.canLaunch ? "再开一个实例" : "MCDK 会话运行中")
    : mcdk.status?.sessions.some(s => !s.lane) ? "请先退出未隔离的旧版会话" : "启动游戏";
  return <button className={running ? "launch-game active" : "launch-game"} title={title}
    aria-label={"启动游戏 " + name} aria-busy={waiting}
    disabled={busy || !mcdk.status?.available}
    onClick={() => void mcdk.launch(componentId)}>
    {waiting ? <LoaderCircle size={16} className="mcdk-spin" /> : <Play size={16} />}
  </button>;
}

const phaseText: Record<McdkStatus["phase"], string> = {
  idle: "已是最新正式版", checking: "正在检查更新", downloading: "正在下载",
  available: "发现新版本", updated: "更新完成", error: "更新失败",
};

export function McdkSettings({ mcdk }: { mcdk: McdkController }) {
  const { status } = mcdk;
  const [busy, setBusy] = useState(false);
  const [saving, setSaving] = useState(false);
  const run = async (action: () => Promise<McdkStatus>) => {
    setBusy(true);
    try { await mcdk.update(action); } finally { setBusy(false); }
  };
  const toggle = async (enabled: boolean) => {
    setSaving(true);
    try { await mcdk.update(() => api.setMcdkAutoUpdate(enabled)); } finally { setSaving(false); }
  };
  const working = busy || status?.phase === "checking" || status?.phase === "downloading";
  const percent = status?.download_size ? Math.min(100, Math.floor(status.downloaded_bytes / status.download_size * 100)) : 0;
  return <div className="mcdk-settings">
    <div className="mcdk-heading"><strong>MCDK</strong><span>{status?.current_version ? "v" + status.current_version : "未就绪"}</span></div>
    <div className="mcdk-status" role="status">{status ? (status.last_checked_at ? phaseText[status.phase] : "尚未检查更新") : "正在读取状态"}{status?.latest_version && " · v" + status.latest_version}</div>
    {status?.phase === "downloading" && <progress aria-label="MCDK 下载进度" max={100} value={percent} />}
    {status?.last_checked_at && <p className="mcdk-checked">最近检查：{new Date(status.last_checked_at).toLocaleString()}</p>}
    {!!status?.sessions.length && <div><p>运行中 · {status.sessions.length} 个实例</p><ul className="mcdk-sessions">{status.sessions.map(s => <li key={`${s.pid}:${s.created_at}`}>
      <strong title={s.component_path}>{s.component_id ? s.component_path.split(/[\\/]/).filter(Boolean).pop() : "空白游戏"}</strong><span>{s.lane ?? "未隔离"} · v{s.version} · PID {s.pid}</span>
    </li>)}</ul></div>}
    {status?.sessions.some(s => !s.lane) && <p>旧版会话未隔离，退出后才能启动其他实例。</p>}
    {(mcdk.error || status?.error) && <p className="mcdk-error" role="alert">{mcdk.error || status?.error}</p>}
    <div className="mcdk-actions">
      <label className="mcdk-toggle"><input type="checkbox" role="switch" aria-label="MCDK 自动更新" checked={status?.auto_update ?? true} disabled={!status || saving} onChange={(event) => void toggle(event.target.checked)} /><span>自动更新</span></label>
      <div><button className="button secondary" disabled={!desktop || working} onClick={() => void run(api.checkMcdkUpdate)}><RefreshCw size={15} className={status?.phase === "checking" ? "mcdk-spin" : undefined} />检查更新</button>
        {status?.latest_version && <button className="button secondary" disabled={working} onClick={() => void run(api.installMcdkUpdate)}><Download size={15} />立即更新</button>}</div>
    </div>
    <div><BlankGameButton mcdk={mcdk} /></div>
  </div>;
}
