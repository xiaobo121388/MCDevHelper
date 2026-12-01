import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Download, Folder, RefreshCw, Square } from "lucide-react";
import { errorMessage } from "./api";
import { confirmAction } from "./windows";

type Local = { root: string; installed: { version: string; ready: boolean }[] };
type Release = { version: string; channel: string };
type Job = { active: boolean; phase: string; version: string; done: number; total: number; error: string | null };
const labels: Record<string, string> = { stable_x64: "稳定版", beta_x64: "Beta", stable_haldra_x64: "稳定版 · 渲染龙", beta_haldra_x64: "Beta · 渲染龙" };

export function ModpcSettings() {
  const [local, setLocal] = useState<Local | null>(null);
  const [rows, setRows] = useState<Release[] | null>(null);
  const [job, setJob] = useState<Job | null>(null);
  const [pending, setPending] = useState("");
  const [error, setError] = useState("");
  const [pathError, setPathError] = useState("");
  const [refresh, setRefresh] = useState(0);
  const [version, setVersion] = useState("");
  useEffect(() => {
    let active = true;
    void invoke<Local>("modpc_local").then(x => { if (active) { setLocal(x); setPathError(""); } }).catch(e => { if (active) { setLocal(null); setPathError(errorMessage(e)); } });
    return () => { active = false; };
  }, [refresh, job?.active]);
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try { const next = await invoke<Job>("modpc_progress"); if (active) setJob(next); }
      catch (e) { if (active) setError(errorMessage(e)); }
      if (active) timer = setTimeout(() => void poll(), 900);
    }
    void poll(); return () => { active = false; clearTimeout(timer); };
  }, []);
  const run = async (id: string, action: () => Promise<void>) => {
    setPending(id); setError("");
    try { await action(); } catch (e) { setError(errorMessage(e)); } finally { setPending(""); }
  };
  const check = () => run("check", async () => {
    setRows(null); setRefresh(n => n + 1);
    try { setRows(await invoke<Release[]>("modpc_check")); }
    catch (e) {
      if (errorMessage(e) !== "MODPC_LOGIN_REQUIRED") throw e;
      if (await confirmAction("网易要求登录才能查询稳定版和 Beta 的当前版本。打开网易开发者页面？按已知版本号下载不需要登录。")) {
        await invoke("modpc_login"); setError("完成网易登录后，返回这里再次检查更新。");
      } else setError("官方渠道查询需要登录；仍可按已知版本号下载。");
    }
  });
  const install = (r: Release) => run("install", async () => {
    await invoke("modpc_install", { ...r, root: local!.root });
    setJob(await invoke<Job>("modpc_progress"));
  });
  const busy = !!pending || !!job?.active;
  const existing = local?.installed.find(v => v.version === version.trim());
  return <section className="modpc-settings">
    <div className="section-heading"><h3>ModPC 管理</h3></div>
    <div className="settings-tool"><div><strong><Folder size={15} /> MCS 下载目录</strong><p>{local?.root || pathError || "正在读取…"}</p></div></div>
    <form onSubmit={event => { event.preventDefault(); if (!busy && local && !existing && /^\d+(\.\d+){3}$/.test(version.trim())) void install({ channel: "direct", version: version.trim() }); }}>
      <label className="modpc-version-label" htmlFor="modpc-version">按版本号下载 · Win64 渲染龙</label>
      <div className="modpc-direct"><input id="modpc-version" value={version} onChange={e => setVersion(e.target.value)} maxLength={48} list="modpc-known-versions" placeholder="例如 3.10.0.467018" autoComplete="off" /><datalist id="modpc-known-versions"><option value="3.10.0.467018" /><option value="3.9.0.401155" /></datalist>
      <button className="button primary" type="submit" disabled={busy || !local || !!existing || !/^\d+(\.\d+){3}$/.test(version.trim())}><Download size={15} />{existing ? (existing.ready ? "已安装" : "目录已占用") : "直接下载"}</button></div>
    </form>
    <div className="section-heading"><h4>本机版本</h4><button type="button" className="icon-button" title="刷新本机版本" aria-label="刷新本机版本" onClick={() => setRefresh(n => n + 1)}><RefreshCw size={15} /></button></div>
    {local?.installed.map(v => <div className="modpc-row" key={v.version}><span>{v.version}</span><small>{v.ready ? "已安装" : "安装记录不完整"}</small></div>)}
    {local && !local.installed.length && <p className="source-empty">此 MCS 目录尚无 ModPC 版本。</p>}
    <div className="section-heading"><h4>官方渠道 · Windows x64</h4><button type="button" className="button secondary" disabled={busy} onClick={() => void check()}><RefreshCw size={15} className={pending === "check" ? "mcdk-spin" : ""} />{pending === "check" ? "查询中…" : "检查更新"}</button></div>
    {!rows && !error && <p className="source-empty">{pending === "check" ? "正在读取官方版本清单…" : "尚未检查渠道版本。"}</p>}
    {rows?.map(r => { const found = local?.installed.find(v => v.version === r.version); return <div className="modpc-row" key={r.channel}><div><strong>{labels[r.channel]}</strong><small>{r.version}</small></div>
      {found ? <small>{found.ready ? "已安装" : "目录已占用"}</small> : <button type="button" className="button secondary" disabled={busy || !local} aria-label={`下载${labels[r.channel]} ${r.version}`} onClick={() => void install(r)}><Download size={15} />下载</button>}</div>; })}
    {error && <p role="alert" className="mcdk-error">{error}</p>}
    {job?.version && <div className="mcdk-settings" aria-live="polite"><div className="modpc-row"><strong>{job.version} · {job.phase}</strong>{job.active && <button type="button" className="button secondary" disabled={!!pending} onClick={() => void run("cancel", () => invoke("modpc_cancel"))}><Square size={13} />取消</button>}</div>
      {job.active && <progress aria-label={job.phase} max={job.total || undefined} value={job.total ? job.done : undefined} />}
      {job.error && <p role="alert" className="mcdk-error">{job.error}</p>}</div>}
  </section>;
}
