import { useState } from "react";
import { useParams, Link, useSearchParams } from "react-router";
import { BookOpen, Camera, ChevronRight, Layers3, Mic2, PenLine } from "lucide-react";
import { useLibraryScope, useAccountData } from "@/hooks/useAccountData";
import { entityTypes, linkToEntity } from "@/lib/catalog";
import { LibrarySearch } from "@/components/LibrarySearch";
import { CatalogNav } from "@/components/CatalogNav";
import { EmptyState, LibraryState, LoadError } from "@/components/ReaderState";
import { CursorPager } from "@/components/CursorPager";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { AvatarDialog } from "@/components/AvatarDialog";
import { EntityImage } from "@/components/EntityImage";
import type { EntityAvatar, EntityRow, Page } from "@/lib/types";

function initial(name: string) {
  const letter = name
    .trim()
    .replace(/^cv(?=\s*[\p{Script=Han}])/iu, "")
    .match(/[\p{L}\p{N}]/u)?.[0];
  return (
    letter && (
      <span
        className="index-initial"
        data-tone={(letter.codePointAt(0) ?? 0) % 5}
        data-initial={letter.toUpperCase()}
        aria-hidden="true"
      />
    )
  );
}

export function EntitiesPage() {
  const { kind } = useParams();
  const { profile, accountRequest } = useApp();
  const { notify } = useToast();
  const [editing, setEditing] = useState<EntityRow>();
  const [search, setSearch] = useSearchParams();
  const entity = entityTypes.find((e) => e.kind === kind) || entityTypes[0];
  const { allowed, params } = useLibraryScope();
  const Icon = entity.kind === "authors" ? PenLine : entity.kind === "series" ? Layers3 : Mic2;
  params.set("kind", entity.kind);
  params.set("limit", "48");
  params.set("include_total", "true");
  const q = [...(search.get("q") || "").trim()].slice(0, 128).join("");
  if (q) params.set("q", q);
  const cursor = search.get("page");
  if (cursor && cursor.length <= 1024) params.set("cursor", cursor);
  const { data, error, loading, reload, update } = useAccountData<Page<EntityRow>>(
    allowed ? "/discovery/entities?" + params : null,
  );
  const people = entity.kind !== "series";
  const editable = profile?.administrator && people;
  const layout = people ? "catalog-index people-index" : "catalog-index";
  const plugins = useAccountData<{ items: { id: string; enabled: boolean }[] }>(
    editable && allowed && editing ? "/admin/plugins" : null,
  );
  const searchEnabled = plugins.data?.items.some((item) => item.id === "avatar-search" && item.enabled);
  const portrait = (row: EntityRow, reset = false) => (
    <span className="index-icon" aria-hidden="true">
      <EntityImage
        avatar={reset ? undefined : row.avatar}
        fallback={(people && initial(row.name)) || <Icon size={20} strokeWidth={1.7} />}
        className="size-full"
      />
    </span>
  );

  async function save(row: EntityRow, change: Blob | { url: string } | null) {
    try {
      const avatar = await accountRequest<EntityAvatar | undefined>(
        "/admin/entities/" + row.entity_id + "/avatar",
        change ? "PUT" : "DELETE",
        change ?? undefined,
        undefined,
        undefined,
        '"' + (row.avatar?.avatar_id ?? "default") + '"',
      );
      update((page) => ({
        ...page,
        items: page.items.map((item) => (item.entity_id === row.entity_id ? { ...item, avatar } : item)),
      }));
    } catch (error) {
      if (error instanceof ApiError && [403, 404, 409].includes(error.status)) {
        setEditing(undefined);
        notify(describeError(error), "error");
        reload();
      }
      throw error;
    }
  }

  return (
    <div className="catalog-page">
      <div className="catalog-heading">
        <h1>
          书架<span className="sr-only"> · {entity.label}</span>
        </h1>
        <CatalogNav active={entity.kind} />
      </div>
      {!allowed ? (
        <LibraryState />
      ) : (
        <>
          <div className="catalog-tools">
            <LibrarySearch
              key={entity.kind}
              initial={q}
              placeholder={entity.label + "名称"}
              live
              onSearch={(value, live) => {
                if (value === q && !cursor) {
                  if (error) reload();
                  return;
                }
                setSearch(value ? { q: value } : {}, { replace: live });
              }}
            />
          </div>
          {error && <LoadError message={error} retry={reload} />}
          {loading && (
            <div role="status" className={layout + " animate-pulse"}>
              <span className="sr-only">正在加载{entity.label}…</span>
              {Array.from({ length: 12 }, (_, i) =>
                people ? (
                  <div key={i} className="index-entry">
                    <span className="index-icon" />
                    <span className="h-4 w-3/5 rounded-full bg-[var(--glass-border-subtle)]" />
                    <span className="h-3 w-2/5 rounded-full bg-[var(--glass-border-subtle)]" />
                  </div>
                ) : (
                  <div key={i} className="h-20 rounded-xl bg-[var(--glass-border-subtle)]" />
                ),
              )}
            </div>
          )}
          {data && !data.items.length && (
            <EmptyState title={q ? "没有找到匹配的" + entity.label : "暂无" + entity.label}>
              {q && (
                <Link className="text-link" to={"/reader/entities/" + entity.kind}>
                  查看全部{entity.label}
                </Link>
              )}
            </EmptyState>
          )}
          {data && data.items.length > 0 && (
            <div className={layout}>
              {data.items.map((row) => (
                <div key={row.entity_id} className="index-entry">
                  {editable && (
                    <button
                      type="button"
                      className="index-edit"
                      title={"修改" + entity.label + "头像"}
                      aria-label={"修改" + entity.label + "「" + row.name + "」的头像"}
                      aria-haspopup="dialog"
                      onClick={() => setEditing(row)}
                    >
                      {portrait(row)}
                      <span className="index-camera" aria-hidden="true">
                        <Camera size={14} strokeWidth={2.2} />
                      </span>
                    </button>
                  )}
                  <Link to={linkToEntity(entity.field, row.entity_id, row.name)} className="index-link">
                    {!editable && portrait(row)}
                    <div className="index-info min-w-0 flex-1">
                      <h2 className="line-clamp-2 font-semibold" title={row.name}>
                        {row.name}
                      </h2>
                      <p className="mt-1 text-[.8125rem] text-[var(--ink-muted)]">
                        {people && <BookOpen size={14} aria-hidden="true" />}
                        {row.item_count} 本书
                      </p>
                    </div>
                    {!people && <ChevronRight className="text-[var(--ink-muted)]" size={16} />}
                  </Link>
                </div>
              ))}
            </div>
          )}
          <CursorPager data={data} busy={loading} />
          {editable && editing && data?.items.some((row) => row.entity_id === editing.entity_id) && (
            <AvatarDialog
              key={editing.entity_id}
              finder={
                searchEnabled
                  ? { id: editing.entity_id, name: editing.name, narrator: entity.kind === "narrators" }
                  : undefined
              }
              title={"修改" + entity.label + "头像"}
              subtitle={editing.name + " · 所有书库共用"}
              current={(reset) => portrait(editing, reset)}
              resetHint={editing.avatar ? "将恢复为默认的" + entity.label + "图标" : undefined}
              onClose={() => setEditing(undefined)}
              onSave={(image) => save(editing, image)}
              link={{ url: editing.avatar?.url ?? null, save: (url) => save(editing, { url }) }}
            />
          )}
        </>
      )}
    </div>
  );
}
