import { Archive, Box, FileSliders, FolderCog, Map, Palette, SlidersHorizontal, SquareTerminal } from "lucide-react";
import type { KeyboardEvent, ReactNode } from "react";
import type { ComponentSummary } from "./types";

const sections = [
  { id: "info", label: "基本信息", icon: SlidersHorizontal },
  { id: "manifest", label: "版本清单", icon: FileSliders },
  { id: "export", label: "打包导出", icon: Archive },
  { id: "files", label: "文件管理", icon: FolderCog },
] as const;
export type ConfigSection = typeof sections[number]["id"];

export function ConfigHeading({ component, kind, source, disabled, onEdit }: { component: ComponentSummary; kind: string; source: string; disabled: boolean; onEdit: () => void }) {
  const Icon = component.kind === "addon" ? Box : component.kind === "material" ? Palette : Map;
  return <div className="config-identity">
    <span className={`component-icon ${component.kind}`}><Icon aria-hidden="true" /></span>
    <div className="config-title"><span>{kind}<i aria-hidden="true">/</i>{source}</span><h2 id="modal-title" title={component.name}>{component.name}</h2><p title={component.path}>{component.path}</p></div>
    <button type="button" className="button secondary config-debug" title="打开 MCDK 可视化编辑器" disabled={disabled} onClick={onEdit}><SquareTerminal size={16} />MCDK 可视化编辑</button>
  </div>;
}

export function ConfigTabs({ selected, onSelect, exportBusy }: { selected: ConfigSection; onSelect: (id: ConfigSection) => void; exportBusy: boolean }) {
  const navigate = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const next = { ArrowLeft: (index + sections.length - 1) % sections.length, ArrowRight: (index + 1) % sections.length, Home: 0, End: sections.length - 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    const tab = sections[next].id;
    onSelect(tab);
    event.currentTarget.parentElement?.querySelector<HTMLButtonElement>(`#config-tab-${tab}`)?.focus();
  };
  return <div className="config-tabs" role="tablist" aria-label="组件配置分类">{sections.map(({ id, label, icon: Icon }, index) =>
    <button key={id} type="button" role="tab" id={`config-tab-${id}`} aria-controls={`config-panel-${id}`} aria-selected={id === selected} tabIndex={id === selected ? 0 : -1} onClick={() => onSelect(id)} onKeyDown={e => navigate(e, index)}>
      <Icon size={16} aria-hidden="true" />{label}{id === "export" && exportBusy && <span className="config-task-dot" aria-label="导出进行中" />}
    </button>)}</div>;
}

export function ConfigPanel({ id, selected, children }: { id: ConfigSection; selected: ConfigSection; children: ReactNode }) {
  return <section role="tabpanel" id={`config-panel-${id}`} aria-labelledby={`config-tab-${id}`} hidden={selected !== id} tabIndex={0} className="config-panel"><div className="config-panel-inner">{children}</div></section>;
}
