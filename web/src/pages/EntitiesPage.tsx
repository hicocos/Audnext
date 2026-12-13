import { useParams, Link, useSearchParams } from "react-router";
import { ChevronRight, Layers3, Mic2, PenLine } from "lucide-react";
import { useLibraryScope, useAccountData } from "@/hooks/useAccountData";
import { entityTypes, linkToEntity } from "@/lib/catalog";
import { LibrarySearch } from "@/components/LibrarySearch";
import { CatalogNav } from "@/components/CatalogNav";
import { EmptyState, LibraryState, LoadError } from "@/components/ReaderState";
import { CursorPager } from "@/components/CursorPager";
import type { EntityRow, Page } from "@/lib/types";

export function EntitiesPage() {
  const { kind } = useParams();
  const [search, setSearch] = useSearchParams();
  const entity = entityTypes.find((e) => e.kind === kind) || entityTypes[0];
  const { allowed, params } = useLibraryScope();
  const Icon = entity.kind === "authors" ? PenLine : entity.kind === "series" ? Layers3 : Mic2;
  params.set("kind", entity.kind);
  params.set("limit", "48");
  const q = [...(search.get("q") || "").trim()].slice(0, 128).join("");
  if (q) params.set("q", q);
  const cursor = search.get("page");
  if (cursor && cursor.length <= 1024) params.set("cursor", cursor);
  const { data, error, loading, reload } = useAccountData<Page<EntityRow>>(
    allowed ? "/discovery/entities?" + params : null,
  );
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
            <div role="status" className="catalog-index animate-pulse">
              <span className="sr-only">正在加载{entity.label}…</span>
              {Array.from({ length: 12 }, (_, i) => (
                <div key={i} className="h-20 rounded-xl bg-[var(--glass-border-subtle)]" />
              ))}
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
            <div className="catalog-index">
              {data.items.map((row) => (
                <Link
                  key={row.entity_id}
                  to={linkToEntity(entity.field, row.entity_id, row.name)}
                  className="index-link"
                >
                  <span className="index-icon">
                    <Icon size={20} strokeWidth={1.7} />
                  </span>
                  <div className="min-w-0 flex-1">
                    <h2 className="line-clamp-2 font-semibold" title={row.name}>
                      {row.name}
                    </h2>
                    <p className="mt-1 text-[.8125rem] text-[var(--ink-muted)]">{row.item_count} 本书</p>
                  </div>
                  <ChevronRight className="text-[var(--ink-muted)]" size={16} />
                </Link>
              ))}
            </div>
          )}
          <CursorPager next={data?.next_cursor} busy={loading} />
        </>
      )}
    </div>
  );
}
