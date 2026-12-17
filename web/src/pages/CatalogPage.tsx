import { historyScope, readQueries, rememberQuery, writeQueries } from "@/lib/searchHistory";
import { useListeningRefresh } from "@/hooks/useListeningRefresh";
import { useCallback, useState } from "react";
import { Link, useSearchParams } from "react-router";
import {
  ArrowRight,
  ChevronRight,
  Feather,
  LibraryBig,
  Mic2,
  History,
  Search,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useLibraryScope, useAccountData } from "@/hooks/useAccountData";
import { catalogQuery, entityTypes } from "@/lib/catalog";
import { withFavorite } from "@/lib/books";
import type { Book, Page, LibraryHome } from "@/lib/types";
import { GlassButton } from "@/components/glass";
import { LibrarySearch } from "@/components/LibrarySearch";
import type { SearchExplorer } from "@/components/SearchExplorer";
import { BookCard, ShelfLoading } from "@/components/BookCard";
import { EmptyState, LibraryState, LoadError } from "@/components/ReaderState";
import { CursorPager } from "@/components/CursorPager";
import { readLayout, type Layout } from "@/lib/wall";
import { BookWall } from "@/components/book/BookWall";
import { CatalogDisplay } from "@/components/CatalogDisplay";
import { CatalogNav } from "@/components/CatalogNav";
import { CatalogFilters } from "@/components/CatalogFilters";

interface CatalogProps {
  explorer?: typeof SearchExplorer;
}

export function CatalogPage({ explorer }: CatalogProps) {
  const { activeLibrary, identity } = useApp();
  const scope = historyScope(identity, activeLibrary);
  return <Catalog key={scope} explorer={explorer} scope={scope} />;
}

function Catalog({ explorer: Explorer, scope }: CatalogProps & { scope: string }) {
  const searchMode = !!Explorer;
  const [search, setSearch] = useSearchParams();
  const { allowed, params: library } = useLibraryScope();
  const { params, q, filters, options, sort } = catalogQuery(search, library);
  const [filterOpen, setFilterOpen] = useState(false);
  const [history, setHistory] = useState(() => readQueries(scope));
  const [preference, setPreference] = useState(readLayout);
  const query = params.toString();
  // Reuse the loaded grid/list when switching to the wall. Appended wall
  // pages always use the plain query and never need to recount the library.
  const [wallSeed, setWallSeed] = useState<string>();
  const layout = params.has("cursor") && preference === "wall" ? "grid" : preference;
  const setLayout = (next: Layout) => {
    if (next !== layout) setWallSeed(next === "wall" ? query : undefined);
    setPreference(next);
    if (next === "wall" && params.has("cursor")) change(new URLSearchParams(search), true);
    try {
      localStorage.setItem("audnext:layout", next);
    } catch {
      /* The choice remains available in this tab. */
    }
  };
  const searching = !searchMode || !!q || filters.length > 0;
  if (layout !== "wall" || wallSeed === query) params.set("include_total", "true");
  const { data, error, loading, reload, restart, update } = useAccountData<Page<Book>>(
    allowed && searching ? "/items?" + params : null,
  );
  const favoriteChanged = useCallback(
    (id: string, favorite: boolean) => update((page) => withFavorite(page, id, favorite)),
    [update],
  );
  useListeningRefresh((itemId) => {
    // A listening filter can gain or lose an item anywhere in the catalog.
    // Otherwise an appended wall page refreshes its own cursor.
    if (!data || params.has("listening") || data.items.some((book) => book.item_id === itemId)) reload();
  });
  const clearHistory = () => {
    setHistory([]);
    writeQueries(scope, []);
  };
  const change = (params: URLSearchParams, replace = false) => {
    params.delete("page");
    if (!replace) setFilterOpen(false);
    if (params.toString() !== search.toString()) setSearch(params, { replace });
    else if (error) reload();
  };
  const submit = (value: string, live = false) => {
    const next = new URLSearchParams(search);
    if (value) next.set("q", value);
    else next.delete("q");
    if (!live && searchMode && value) setHistory(rememberQuery(scope, value, history));
    if (value !== q) next.delete("sort");
    change(next, live);
  };
  const remove = (field: string) => {
    const next = new URLSearchParams(search);
    next.delete(field);
    const entity = entityTypes.find((e) => e.field === field);
    if (entity) next.delete(entity.name);
    if (field === "series_id" && sort === "volume") next.delete("sort");
    change(next);
  };
  const clearFilters = () => change(new URLSearchParams(q ? { q } : {}));

  return (
    <div className="catalog-page" data-search-page={searchMode || undefined}>
      <div className="catalog-heading">
        <h1>{searchMode ? "搜索" : "书架"}</h1>
        {!searchMode && <CatalogNav />}
      </div>
      {!allowed ? (
        <LibraryState />
      ) : (
        <>
          <div className="catalog-tools">
            {Explorer && !filters.length ? (
              <Explorer
                initial={q}
                onChoose={(text) => setHistory(rememberQuery(scope, text, history))}
                matches={{ books: data?.items || [], loading, error, reload }}
                autoFocus={!q}
                onSearch={submit}
                live
              />
            ) : (
              <LibrarySearch initial={q} onSearch={submit} live />
            )}
            <GlassButton
              onClick={() => setFilterOpen(true)}
              variant={filters.length ? "tinted" : "glass"}
              className="catalog-filter"
              title="筛选"
            >
              <SlidersHorizontal size={18} />
              <span>筛选{filters.length > 0 && " " + filters.length}</span>
            </GlassButton>
            {searching && (
              <CatalogDisplay
                count={
                  loading
                    ? "正在查找…"
                    : !data || layout === "wall"
                      ? ""
                      : (data.next_cursor || params.has("cursor") ? "本页 " : "找到 ") +
                        data.items.length +
                        " 本"
                }
                layout={layout}
                setLayout={setLayout}
                options={options}
                sort={sort}
                setSort={(value) => {
                  const next = new URLSearchParams(search);
                  next.set("sort", value);
                  change(next);
                }}
              />
            )}
          </div>
          {filters.length > 0 && (
            <div className="catalog-chips">
              {filters.map((filter) => (
                <button
                  key={filter.field}
                  type="button"
                  title={"移除" + filter.label}
                  onClick={() => remove(filter.field)}
                >
                  <span className="truncate">{filter.label}</span>
                  <X size={14} />
                </button>
              ))}
              {filters.length > 1 && (
                <GlassButton variant="ghost" size="sm" onClick={clearFilters}>
                  清空筛选
                </GlassButton>
              )}
            </div>
          )}
          {!searching ? (
            <Discover history={history} clear={clearHistory} search={submit} />
          ) : (
            <>
              {error && <LoadError message={error} retry={reload} />}
              {loading && !data && <ShelfLoading count={12} />}
              {data && !data.items.length && (
                <EmptyState
                  title={q ? "没有找到匹配的书目" : "当前范围内暂无书目"}
                  icon={<Search size={22} />}
                >
                  {filters.length > 0 ? (
                    <GlassButton onClick={clearFilters}>清空筛选</GlassButton>
                  ) : q ? (
                    <>
                      <p>可以试试更短的书名、作者或演播者姓名。</p>
                      <GlassButton onClick={() => submit("")}>清空关键词</GlassButton>
                    </>
                  ) : (
                    <GlassButton onClick={reload}>刷新书架</GlassButton>
                  )}
                </EmptyState>
              )}
              {data &&
                data.items.length > 0 &&
                (layout === "wall" ? (
                  <BookWall
                    key={JSON.stringify([query, data.next_cursor])}
                    first={data}
                    query={query}
                    reload={restart}
                    onFavorite={favoriteChanged}
                  />
                ) : (
                  <>
                    <h2 className="sr-only">书目列表</h2>
                    <p role="status" className="sr-only">
                      本页有 {data.items.length} 本书{data.next_cursor && "，还有下一页"}
                    </p>
                    <div className={layout === "grid" ? "shelf-grid" : "book-list"}>
                      {data.items.map((book) => (
                        <BookCard
                          key={book.item_id}
                          book={book}
                          layout={layout}
                          onFavorite={(saved) => favoriteChanged(book.item_id, saved)}
                        />
                      ))}
                    </div>
                  </>
                ))}
              {layout !== "wall" && <CursorPager data={data} busy={loading} />}
            </>
          )}
          {filterOpen && (
            <CatalogFilters initial={search} onClose={() => setFilterOpen(false)} apply={change} />
          )}
        </>
      )}
    </div>
  );
}

function Discover({
  history,
  clear,
  search,
}: {
  history: string[];
  clear: () => void;
  search: (q: string) => void;
}) {
  const { params } = useLibraryScope();
  const { data, loading, error, reload } = useAccountData<LibraryHome>("/me/library-home?" + params);
  const fallback = useAccountData<Page<Book>>(
    data?.counts.readable_items && !data.recently_added.length
      ? "/items?cards=true&limit=6&sort=title&" + params
      : null,
  );
  const fresh = data?.recently_added.length
    ? data.recently_added
        .slice(0, 6)
        .map((book) => ({ book, author: book.authors.map((a) => a.name).join("、") }))
    : (fallback.data?.items || []).map((book) => ({ book, author: "" }));
  return (
    <>
      {history.length > 0 && (
        <section>
          <div className="shelf-heading">
            <h2>最近搜索</h2>
            <GlassButton variant="ghost" size="sm" onClick={clear} aria-label="清空最近搜索">
              清空
            </GlassButton>
          </div>
          <div className="catalog-chips">
            {history.map((term) => (
              <button type="button" key={term} onClick={() => search(term)}>
                <History size={15} />
                <span className="truncate">{term}</span>
              </button>
            ))}
          </div>
        </section>
      )}
      <nav className="discovery-links" aria-label="分类查找">
        {entityTypes.map((entity) => {
          const Icon = entity.kind === "authors" ? Feather : entity.kind === "narrators" ? Mic2 : LibraryBig;
          return (
            <Link key={entity.field} to={"/reader/entities/" + entity.kind}>
              <Icon size={17} />找{entity.label}
              <ChevronRight className="ml-auto" size={16} />
            </Link>
          );
        })}
      </nav>
      {error || fallback.error ? (
        <LoadError message={error || fallback.error!} retry={error ? reload : fallback.reload} />
      ) : loading || fallback.loading ? (
        <ShelfLoading />
      ) : fresh.length ? (
        <section>
          <div className="shelf-heading">
            <h2>{data?.recently_added.length ? "最近入库" : "书库选读"}</h2>
            <Link to="/reader/catalog" className="text-link">
              全部书目
              <ArrowRight size={15} />
            </Link>
          </div>
          <div className="book-list discovery-list">
            {fresh.map(({ book, author }) => (
              <BookCard
                layout="list"
                key={book.item_id}
                book={book}
                metaLines={book.card?.authors.length ? [] : [author]}
              />
            ))}
          </div>
        </section>
      ) : (
        <Link to="/reader/catalog" className="text-link">
          浏览全部书目
          <ArrowRight size={15} />
        </Link>
      )}
    </>
  );
}
