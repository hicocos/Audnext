import { RefreshButton } from "@/components/glass";
import { useEffect, useState } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { ArrowUpRight, CheckSquare, FolderSync, SlidersHorizontal, Tags, X } from "lucide-react";
import { AdminSearch } from "@/components/admin/AdminSearch";
import { ScanSettings } from "@/components/admin/ScanSettings";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useOperationLibraries } from "@/hooks/useOperationLibraries";
import { useAccountData } from "@/hooks/useAccountData";
import { useArrayPages } from "@/hooks/useArrayPages";
import { AVAILABILITY_LABELS, UUID_RE } from "@/lib/format";
import {
  chooseLibrary,
  fieldLabels,
  fieldText,
  filterStatuses,
  itemHealth,
  statusLabels,
} from "@/lib/op-items";
import type { OpItem } from "@/lib/types";
import {
  BookCover,
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassModal,
  GlassSelect,
  InfoCallout,
  SectionHeader,
} from "@/components/glass";
import { CatalogBatch } from "@/components/admin/CatalogBatch";
import { CatalogInspector } from "@/components/admin/CatalogInspector";
import { PageLoading } from "@/components/layout/PageOutlet";

const qualities = [
  { value: "missing", name: "信息不全" },
  { value: "duplicate", name: "同库重名" },
  { value: "unrecorded", name: "暂无音频" },
];

function Publication({ item }: { item: OpItem }) {
  const label = statusLabels[item.status] || item.status;
  return (
    <GlassBadge
      tone={item.status === "published" ? "success" : item.status === "ready" ? "warning" : "neutral"}
    >
      {label}
    </GlassBadge>
  );
}

export function AdminCatalogPage() {
  const { notify } = useToast();
  const navigate = useNavigate();
  const { profile } = useApp();
  const batchLimit = profile?.limits?.admin_batch ?? 50;
  const [search, setSearch] = useSearchParams();
  const [chosen, setChosen] = useState(search.get("library") || "");
  const [filters, setFilters] = useState(false);
  const [bulk, setBulk] = useState(false);
  const status = filterStatuses.find((s) => s === search.get("status")) || "";
  const quality = qualities.find((q) => q.value === search.get("quality"))?.value || "";
  const filterCount = [status, quality].filter(Boolean).length;
  function setFilter(values: Record<string, string>) {
    const next = new URLSearchParams(search);
    for (const [key, value] of Object.entries(values)) {
      if (value) next.set(key, value);
      else next.delete(key);
    }
    setSearch(next, { replace: true });
  }
  const [query, setQuery] = useState("");
  const [selection, setSelection] = useState<OpItem[]>([]);
  const [batch, setBatch] = useState(false);
  const [scanOpen, setScanOpen] = useState(false);
  const scope = useOperationLibraries();
  const focused = search.get("item");
  const item = useAccountData<OpItem>(
    focused && UUID_RE.test(focused) ? "/operations/items/" + focused + "?include_audio=true" : null,
  );
  const requested = item.data?.library_id || chosen;
  const library = chooseLibrary(scope.libraries, requested);
  const libraryId = library?.library_id;
  const filter = new URLSearchParams({ include_audio: "true", include_cover: "true" });
  if (query) filter.set("q", query);
  if (status) filter.set("status", status);
  if (quality) filter.set("quality", quality);
  if (libraryId) filter.set("library_id", libraryId);
  const path = libraryId ? "/operations/items?" + filter : null;
  const { rows, next, more, reload, error, loading } = useArrayPages<OpItem>(path, "item_id");

  useEffect(() => {
    setSelection([]);
    setBatch(false);
    setBulk(false);
  }, [path]);
  useEffect(() => {
    if (item.data) setChosen(item.data.library_id);
  }, [item.data]);
  function select(book: OpItem, checked: boolean) {
    if (checked && selection.length >= batchLimit) {
      notify("单次最多选择 " + batchLimit + " 本书", "info");
      return;
    }
    setSelection((previous) =>
      checked ? [...previous, book] : previous.filter((i) => i.item_id !== book.item_id),
    );
  }
  function inspect(id: string) {
    setFilter({ item: id });
  }
  function clear() {
    setFilter({ item: "", library: libraryId || chosen });
  }
  function refresh() {
    if (item.data) select(item.data, false);
    item.reload();
    void reload();
  }

  return (
    <div className="space-y-5">
      <SectionHeader
        title="书目管理"
        actions={
          <>
            <RefreshButton
              failed={!!(error || scope.error)}
              onClick={() => {
                setSelection([]);
                setBulk(false);
                scope.reload();
                void reload();
              }}
              loading={loading || scope.loading}
              size="icon"
              aria-label="刷新书目"
            />
            {(library?.manage || (scope.loading && !library)) && (
              <GlassButton
                variant="tinted"
                className={!library?.manage ? "invisible" : undefined}
                disabled={!library?.manage}
                onClick={() => setScanOpen(true)}
              >
                <FolderSync size={16} />
                扫描入库
              </GlassButton>
            )}
          </>
        }
      />
      {scope.error && (
        <InfoCallout tone="warning">
          {scope.error}{" "}
          <button type="button" onClick={scope.reload} className="underline">
            重试
          </button>
        </InfoCallout>
      )}
      {scope.loading && !library && <PageLoading />}
      {!scope.loading && !scope.error && !library && <GlassCard>还没有可以管理的书库。</GlassCard>}
      {library && (
        <>
          <section aria-label="管理书目" className="op-toolbar">
            <div className="op-tools">
              {scope.libraries.length > 1 ? (
                <GlassSelect
                  aria-label="管理书库"
                  value={libraryId}
                  onChange={(event) => {
                    setChosen(event.target.value);
                    setFilter({ library: event.target.value });
                  }}
                >
                  {scope.libraries.map((lib) => (
                    <option key={lib.library_id} value={lib.library_id}>
                      {lib.name}
                      {lib.item_count !== undefined ? " · " + lib.item_count + " 本" : ""}
                    </option>
                  ))}
                </GlassSelect>
              ) : (
                <h2 className="min-w-0 text-[.9375rem] font-semibold">
                  {library.name}
                  {library.item_count !== undefined ? " · " + library.item_count + " 本" : ""}
                </h2>
              )}
              <div className="op-search flex min-w-0 items-center gap-2">
                <AdminSearch
                  label="搜索书名、作者、标签或编号"
                  value={query}
                  placeholder="书名、作者、标签或编号"
                  onSearch={setQuery}
                  onSubmit={(term) => {
                    if (UUID_RE.test(term)) inspect(term);
                    else if (term === query && error) void reload();
                    else setQuery(term);
                  }}
                />
                <GlassButton
                  size="icon"
                  aria-label="筛选书目"
                  aria-expanded={filters}
                  variant={filters || filterCount ? "tinted" : "glass"}
                  onClick={() => setFilters(!filters)}
                >
                  <SlidersHorizontal size={17} />
                </GlassButton>
              </div>
            </div>
            {filters && (
              <div className="op-filters">
                <GlassSelect
                  label="发布或媒体状态"
                  value={status}
                  onChange={(event) => setFilter({ status: event.target.value })}
                >
                  <option value="">全部状态</option>
                  {filterStatuses.map((key) => (
                    <option key={key} value={key}>
                      {statusLabels[key]}
                    </option>
                  ))}
                </GlassSelect>
                <GlassSelect
                  label="信息质量"
                  value={quality}
                  onChange={(event) => setFilter({ quality: event.target.value })}
                >
                  <option value="">全部书目</option>
                  {qualities.map((q) => (
                    <option key={q.value} value={q.value}>
                      {q.name}
                    </option>
                  ))}
                </GlassSelect>
              </div>
            )}
            <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-[.8125rem] text-[var(--ink-muted)]">
              <div className="flex min-h-9 flex-1 flex-wrap items-center gap-x-2 gap-y-1">
                {status && (
                  <button type="button" className="op-filter" onClick={() => setFilter({ status: "" })}>
                    {statusLabels[status]}
                    <X size={14} />
                  </button>
                )}
                {quality && (
                  <button type="button" className="op-filter" onClick={() => setFilter({ quality: "" })}>
                    {qualities.find((q) => q.value === quality)?.name}
                    <X size={14} />
                  </button>
                )}
                {!filterCount && !query && (
                  <span>
                    {AVAILABILITY_LABELS[library.availability] || library.availability}
                    {library.review_new_items && " · 新书需审核"}
                    {!library.edit && " · 无编辑权"}
                  </span>
                )}
                {UUID_RE.test(query) ? (
                  <GlassButton size="sm" onClick={() => inspect(query)}>
                    按 ID 打开
                  </GlassButton>
                ) : (
                  <span role="status">
                    {loading
                      ? "读取中…"
                      : query || filterCount || more
                        ? (more ? "已加载 " : "共 ") + rows.length + " 本"
                        : ""}
                  </span>
                )}
              </div>
              {library.edit && (rows.length > 0 || bulk) && (
                <GlassButton
                  variant={bulk ? "subtle" : "ghost"}
                  size="sm"
                  aria-pressed={bulk}
                  onClick={() => {
                    setSelection([]);
                    setBulk(!bulk);
                  }}
                >
                  <CheckSquare size={16} />
                  {bulk ? "退出多选" : "多选"}
                </GlassButton>
              )}
            </div>
          </section>
          {bulk && (
            <div className="op-selection flex flex-wrap items-center gap-2 rounded-xl border border-[var(--accent-border)] bg-[var(--paper)] px-3 py-2 shadow-md">
              <span className="mr-auto text-sm font-medium">已选 {selection.length} 本</span>
              <GlassButton
                size="sm"
                variant="ghost"
                onClick={() =>
                  setSelection(selection.length ? [] : rows.filter((r) => r.can_edit).slice(0, batchLimit))
                }
              >
                {selection.length
                  ? "清空选择"
                  : rows.filter((r) => r.can_edit).length > batchLimit
                    ? "选前 " + batchLimit + " 本"
                    : "全选"}
              </GlassButton>
              <GlassButton
                size="sm"
                variant="tinted"
                disabled={!selection.length || selection.length > batchLimit}
                onClick={() => setBatch(true)}
              >
                <Tags size={15} />
                批量标签
              </GlassButton>
            </div>
          )}
          {error && (
            <InfoCallout tone="warning">
              {error}{" "}
              <button type="button" className="underline" onClick={reload}>
                重试
              </button>
            </InfoCallout>
          )}
          {rows.length > 0 ? (
            <GlassCard padding="none" className="overflow-hidden">
              <ul data-selecting={bulk || undefined} className="divide-y divide-[var(--glass-border-subtle)]">
                {rows.map((book) => {
                  const checked = selection.some((entry) => entry.item_id === book.item_id);
                  const authors = fieldText(book.fields.authors);
                  return (
                    <li className="op-item" key={book.item_id} data-selected={checked || undefined}>
                      {book.can_edit && bulk && (
                        <label className="op-check">
                          <input
                            className="size-4 accent-[var(--accent)]"
                            type="checkbox"
                            checked={checked}
                            aria-label={"选择《" + book.title + "》"}
                            onChange={(event) => select(book, event.target.checked)}
                          />
                        </label>
                      )}
                      <button
                        type="button"
                        className="op-entry"
                        aria-pressed={bulk && book.can_edit ? checked : undefined}
                        onClick={() =>
                          bulk && book.can_edit ? select(book, !checked) : inspect(book.item_id)
                        }
                      >
                        {!bulk && <BookCover size="xs" title={book.title} url={book.cover_url} />}
                        <span className="op-caption min-w-0 space-y-1">
                          <strong className="line-clamp-2 font-semibold" title={book.title}>
                            {book.title}
                          </strong>
                          {authors && (
                            <span className="block truncate text-[var(--ink-secondary)]">{authors}</span>
                          )}
                          {book.missing_fields.length > 0 && (
                            <span className="block text-xs text-[var(--warning)]">
                              缺少{book.missing_fields.map((key) => fieldLabels[key] || key).join("、")}
                            </span>
                          )}
                          {book.duplicate_candidate && (
                            <span className="block text-xs text-[var(--warning)]">同库重名</span>
                          )}
                        </span>
                        <span className="op-state">
                          <span>
                            <Publication item={book} />
                          </span>
                          <span
                            className={
                              book.health === "available"
                                ? "text-[var(--ink-muted)]"
                                : "text-[var(--warning)]"
                            }
                          >
                            {itemHealth(book)}
                          </span>
                        </span>
                        {(!bulk || !book.can_edit) && (
                          <span className="op-open">
                            <span>查看详情</span>
                            <ArrowUpRight size={16} />
                          </span>
                        )}
                      </button>
                    </li>
                  );
                })}
              </ul>
            </GlassCard>
          ) : loading ? (
            <PageLoading />
          ) : (
            !error && (
              <GlassCard className="text-center text-sm text-[var(--ink-muted)]">
                {query || filterCount ? "当前书库中没有匹配的书目" : "这座书库里还没有书目"}
                {!query && !filterCount && library.manage && (
                  <div className="mt-4">
                    <GlassButton variant="subtle" onClick={() => setScanOpen(true)}>
                      <FolderSync size={16} />
                      {library.root_count ? "查看入库目录" : "设置入库目录"}
                    </GlassButton>
                  </div>
                )}
                {(query || status || quality) && (
                  <GlassButton
                    className="ml-1"
                    variant="ghost"
                    onClick={() => {
                      setQuery("");
                      setFilter({ status: "", quality: "" });
                    }}
                  >
                    清除筛选
                  </GlassButton>
                )}
              </GlassCard>
            )
          )}
          {more && (
            <div className="flex justify-center">
              <GlassButton loading={loading} onClick={next}>
                加载更多书目
              </GlassButton>
            </div>
          )}
          {batch && selection.length > 0 && (
            <CatalogBatch
              items={selection}
              library={libraryId}
              filter={JSON.stringify({ status, quality, q: query })}
              close={() => setBatch(false)}
            />
          )}
          {scanOpen && library.manage && (
            <ScanSettings
              options={[library]}
              onReload={scope.reload}
              close={() => setScanOpen(false)}
              onSaved={(id, changes) =>
                scope.setLibraries((previous) =>
                  previous.map((lib) => (lib.library_id === id ? { ...lib, ...changes } : lib)),
                )
              }
            />
          )}
        </>
      )}
      {focused && !item.data && (
        <GlassModal open onClose={clear} title="书目详情" size="sm">
          {item.loading ? (
            <PageLoading />
          ) : (
            <div className="space-y-3">
              <InfoCallout tone="warning">{item.error || "无效的书目编号"}</InfoCallout>
              {item.error && <GlassButton onClick={item.reload}>重新加载</GlassButton>}
            </div>
          )}
        </GlassModal>
      )}
      {item.data && (
        <CatalogInspector
          key={item.data.item_id}
          book={item.data}
          library={library?.name || "书库"}
          close={clear}
          refresh={refresh}
          refreshing={item.loading}
          refreshError={item.error}
          onJob={(id) => navigate("/admin/jobs?job=" + id)}
        />
      )}
    </div>
  );
}
