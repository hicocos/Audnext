import { useState } from "react";
import { Check, ChevronDown, X } from "lucide-react";
import { useLibraryScope, useAccountData } from "@/hooks/useAccountData";
import { availability, entityTypes, listening, recordings, type EntityType } from "@/lib/catalog";
import type { EntityRow, Page } from "@/lib/types";
import { EntityImage } from "./EntityImage";
import { LibrarySearch } from "./LibrarySearch";
import { GlassButton, GlassModal, GlassSelect } from "./glass";
import { LoadError } from "./ReaderState";

export function CatalogFilters({
  initial,
  onClose,
  apply,
}: {
  initial: URLSearchParams;
  onClose: () => void;
  apply: (next: URLSearchParams) => void;
}) {
  const [draft, setDraft] = useState(new URLSearchParams(initial));
  const [open, setOpen] = useState("");
  const change = (key: string, value: string) => {
    const next = new URLSearchParams(draft);
    if (value) next.set(key, value);
    else next.delete(key);
    setDraft(next);
  };
  const select = (kind: EntityType, row?: EntityRow) => {
    const next = new URLSearchParams(draft);
    if (row) {
      next.set(kind.field, row.entity_id);
      next.set(kind.name, row.name);
    } else {
      next.delete(kind.field);
      next.delete(kind.name);
    }
    if (kind.kind === "series" && next.get("sort") === "volume") next.delete("sort");
    setDraft(next);
    setOpen("");
  };
  function submit() {
    // Typing can finish its debounce while this dialog is already open.
    const next = new URLSearchParams(draft);
    const q = initial.get("q");
    if (q) next.set("q", q);
    else next.delete("q");
    apply(next);
  }
  const reset = () => {
    setOpen("");
    setDraft(new URLSearchParams(initial.get("q") ? { q: initial.get("q")! } : {}));
  };
  return (
    <GlassModal
      open
      onClose={onClose}
      title="筛选书目"
      footer={
        <>
          <GlassButton variant="ghost" onClick={reset} className="mr-auto">
            重置
          </GlassButton>
          <GlassButton onClick={onClose}>取消</GlassButton>
          <GlassButton variant="tinted" onClick={submit}>
            应用筛选
          </GlassButton>
        </>
      }
    >
      <div className="grid gap-4">
        <div className="grid gap-3 sm:grid-cols-2">
          <GlassSelect
            label="收听状态"
            value={draft.get("listening") || ""}
            onChange={(e) => change("listening", e.target.value)}
          >
            <option value="">全部书目</option>
            {Object.entries(listening).map(([v, label]) => (
              <option key={v} value={v}>
                {label}
              </option>
            ))}
          </GlassSelect>
          <GlassSelect
            label="音频"
            value={draft.get("has_audio") || ""}
            onChange={(e) => change("has_audio", e.target.value)}
          >
            <option value="">不限</option>
            {Object.entries(recordings).map(([v, label]) => (
              <option key={v} value={v}>
                {label}
              </option>
            ))}
          </GlassSelect>
        </div>
        <GlassSelect
          label="媒体状态"
          value={draft.get("availability") || ""}
          onChange={(e) => change("availability", e.target.value)}
        >
          <option value="">全部状态</option>
          {Object.entries(availability).map(([v, label]) => (
            <option key={v} value={v}>
              {label}
            </option>
          ))}
        </GlassSelect>
        {entityTypes.map((entity) => {
          const selected = draft.get(entity.field);
          const expanded = open === entity.kind;
          return (
            <div key={entity.field} className="min-w-0">
              <div className="mb-1.5 text-[.8125rem] font-medium text-[var(--ink-secondary)]">
                {entity.label}
              </div>
              <div className="flex gap-2">
                <button
                  type="button"
                  className="flex min-h-11 min-w-0 flex-1 items-center justify-between gap-2 rounded-xl border border-[var(--input-border)] bg-[var(--input-bg)] px-3.5 text-left text-sm"
                  aria-expanded={expanded}
                  onClick={() => setOpen(expanded ? "" : entity.kind)}
                >
                  <span className="truncate">
                    {selected ? draft.get(entity.name) || "已选" + entity.label : "全部" + entity.label}
                  </span>
                  <ChevronDown size={16} className={expanded ? "rotate-180" : ""} />
                </button>
                {selected && (
                  <GlassButton size="icon" aria-label={"移除" + entity.label} onClick={() => select(entity)}>
                    <X size={15} />
                  </GlassButton>
                )}
              </div>
              {expanded && (
                <EntityPicker
                  key={draft.get("availability") || ""}
                  state={draft.get("availability")}
                  entity={entity}
                  value={selected}
                  choose={(row) => select(entity, row)}
                />
              )}
            </div>
          );
        })}
      </div>
    </GlassModal>
  );
}

function EntityPicker({
  entity,
  value,
  choose,
  state,
}: {
  entity: EntityType;
  state: string | null;
  value: string | null;
  choose: (row: EntityRow) => void;
}) {
  const { params } = useLibraryScope();
  const [previous, setPrevious] = useState<EntityRow[]>([]);
  const [cursor, setCursor] = useState("");
  const [term, setTerm] = useState("");
  params.set("kind", entity.kind);
  params.set("limit", "50");
  if (term) params.set("q", term);
  if (state && Object.hasOwn(availability, state)) params.set("availability", state);
  if (cursor) params.set("cursor", cursor);
  const { data, loading, error, reload } = useAccountData<Page<EntityRow>>("/discovery/entities?" + params);
  const all = [...previous, ...(data?.items || [])];
  function search(next: string) {
    if (next === term && !cursor) {
      if (error) reload();
      return;
    }
    setPrevious([]);
    setCursor("");
    setTerm(next);
  }
  return (
    <div className="mt-2 space-y-2 rounded-xl bg-[var(--glass-bg-subtle)] p-2 text-sm">
      <LibrarySearch live placeholder={entity.label + "名称"} onSearch={search} />
      <div className="glass-scroll max-h-52 overflow-y-auto overscroll-contain">
        {all.map((row) => (
          <button
            type="button"
            key={row.entity_id}
            aria-pressed={row.entity_id === value}
            onClick={() => choose(row)}
            className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2.5 text-left hover:bg-[var(--paper)]"
          >
            <EntityImage avatar={row.avatar} />
            <span className="min-w-0 flex-1 truncate">{row.name}</span>
            <span className="text-xs text-[var(--ink-muted)]">{row.item_count} 本</span>
            {row.entity_id === value && <Check size={16} />}
          </button>
        ))}
        {!all.length && !loading && !error && (
          <p className="p-3 text-center text-[var(--ink-muted)]">暂无匹配的{entity.label}</p>
        )}
      </div>
      {error && <LoadError message={error} retry={reload} />}
      {(loading || data?.next_cursor) && (
        <GlassButton
          loading={loading}
          className="w-full"
          size="sm"
          onClick={() => {
            setPrevious(all);
            setCursor(data?.next_cursor || "");
          }}
        >
          加载更多{entity.label}
        </GlassButton>
      )}
    </div>
  );
}
