import { randomUUID } from "@/lib/browser";
import { RemoveRecords } from "@/components/RemoveRecords";
import { useActionResult } from "@/hooks/useActionResult";
import { RibbonMark } from "@/components/glass/SaveMark";
import { RefreshButton } from "@/components/glass";
import { useCallback, useEffect, useRef, useState } from "react";
import { Bookmark as BookmarkIcon, CheckCircle2, Clock, Edit3, Play, History, Trash2 } from "lucide-react";
import { usePlayerControls } from "@/contexts/PlayerContext";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { ProgressChoiceForm } from "./ProgressChoiceForm";
import { formatClock, formatFullDateTime } from "@/lib/format";
import type {
  Bookmark,
  BookDetail,
  Completion,
  HistoryEntry,
  Page,
  Position,
  SyncConflict,
} from "@/lib/types";
import { GlassBadge, GlassButton, GlassCard, GlassInput, GlassSwitch, GlassModal } from "@/components/glass";

function ReplayAt({ book, point }: { book: BookDetail; point: Position }) {
  const { playBook } = usePlayerControls();
  return (
    <GlassButton variant="subtle" size="sm" onClick={() => playBook(book, point.book_ms)}>
      <Play size={14} />
      从这里听
    </GlassButton>
  );
}

export function BookProgressSection({ book, playable }: { book: BookDetail; playable: boolean }) {
  const itemId = book.item_id;
  const [deleting, setDeleting] = useState<Bookmark>();
  const canReplay = (point: Position) =>
    playable && book.timeline?.media_version_id === point.media_version_id;
  const { accountRequest } = useApp();
  const { notify } = useToast();

  const [completion, setCompletion] = useState<Completion | null>(null);
  const [compLoading, setCompLoading] = useState(true);
  const [compBusy, setCompBusy] = useState(false);

  const [position, setPosition] = useState<Position | null>(null);
  const [bookmarks, setBookmarks] = useState<Bookmark[]>([]);
  const [bmCursor, setBmCursor] = useState<string | null>(null);
  const [bmOpen, setBmOpen] = useState(false);
  const [bmLoaded, setBmLoaded] = useState(false);
  const [bmFailed, setBmFailed] = useState(false);
  const [historyFailed, setHistoryFailed] = useState(false);
  const [bmBusy, setBmBusy] = useState(false);
  const [newNote, setNewNote] = useState("");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editValue, setEditValue] = useState("");
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [confirmBatch, setConfirmBatch] = useState(false);

  const [conflict, setConflict] = useState<SyncConflict | null>(null);
  const [conflictMsg, setConflictMsg] = useState("");

  const [historyOpen, setHistoryOpen] = useState(false);
  const [historyItems, setHistoryItems] = useState<HistoryEntry[]>([]);
  const [historyCursor, setHistoryCursor] = useState<string | null>(null);
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyLoaded, setHistoryLoaded] = useState(false);

  const receiptsRef = useRef(new Map<string, { fp: string; key: string }>());

  const idempotentWrite = useCallback(
    async <T,>(scope: string, path: string, method: string, payload?: object): Promise<T> => {
      const fp = JSON.stringify([path, method, payload]);
      let entry = receiptsRef.current.get(scope);
      if (!entry || entry.fp !== fp) {
        entry = { fp, key: randomUUID() };
        receiptsRef.current.set(scope, entry);
      }
      try {
        const res = await accountRequest<T>(path, method, payload, entry.key);
        receiptsRef.current.delete(scope);
        return res;
      } catch (error) {
        if (error instanceof ApiError && error.status < 500 && error.status !== 408) {
          receiptsRef.current.delete(scope);
        }
        throw error;
      }
    },
    [accountRequest],
  );

  const loadCompletion = useCallback(async () => {
    setCompLoading(true);
    try {
      const res = await accountRequest<Completion>(`/items/${itemId}/completion`);
      setCompletion(res);
    } catch {
      setCompletion(null);
    } finally {
      setCompLoading(false);
    }
  }, [accountRequest, itemId]);

  useEffect(() => {
    void loadCompletion();
  }, [loadCompletion]);

  const toggleCompletion = async (completed: boolean) => {
    if (!completion || compBusy) return;
    setCompBusy(true);
    try {
      const updated = await idempotentWrite<Completion>("completion", `/items/${itemId}/completion`, "PUT", {
        expected_revision: completion.revision,
        completed,
      });
      setCompletion(updated);
      notify(completed ? "已标为听完" : "已取消听完标记", "success");
    } catch (error) {
      await loadCompletion();
      notify(describeError(error), "error");
    } finally {
      setCompBusy(false);
    }
  };

  const loadProgressAndBookmarks = useCallback(
    async (after?: string | null) => {
      setBmBusy(true);
      try {
        const tasks = [
          !after
            ? accountRequest<{ position: Position | null }>(`/items/${itemId}/progress`).then((r) =>
                setPosition(r.position),
              )
            : Promise.resolve(),
          accountRequest<Page<Bookmark>>(
            `/items/${itemId}/bookmarks${after ? `?cursor=${encodeURIComponent(after)}` : ""}`,
          ).then((page) => {
            setBookmarks((prev) => (after ? [...prev, ...page.items] : page.items));
            setBmCursor(page.next_cursor);
            if (!after) {
              setSelectedIds(new Set());
              setConfirmBatch(false);
            }
          }),
        ];
        await Promise.all(tasks);
        setBmLoaded(true);
        setBmFailed(false);
      } catch (error) {
        setBmFailed(true);
        notify(describeError(error), "error");
      } finally {
        setBmBusy(false);
      }
    },
    [accountRequest, itemId, notify],
  );

  useEffect(() => {
    if (bmOpen && !bmLoaded) void loadProgressAndBookmarks(null);
    const update = (event: Event) => {
      if (
        (event as CustomEvent<Bookmark>).detail.position.media_version_id !== book.timeline?.media_version_id
      )
        return;
      if (bmOpen) void loadProgressAndBookmarks(null);
      else setBmLoaded(false);
    };
    window.addEventListener("audnext:bookmark", update);
    return () => window.removeEventListener("audnext:bookmark", update);
  }, [bmOpen, bmLoaded, book.timeline?.media_version_id, loadProgressAndBookmarks]);

  const [bookmarkResult, reportBookmark] = useActionResult();
  const [creating, setCreating] = useState(false);
  const createBookmark = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!position || !newNote.trim() || bmBusy) return;
    setBmBusy(true);
    reportBookmark();
    setCreating(true);
    try {
      const bm = await idempotentWrite<Bookmark>("new-bm", `/items/${itemId}/bookmarks`, "POST", {
        position,
        note: newNote.trim(),
      });
      setBookmarks((prev) => (prev.some((b) => b.bookmark_id === bm.bookmark_id) ? prev : [bm, ...prev]));
      setNewNote("");
      reportBookmark("success");
      notify("书签已保存", "success");
    } catch (error) {
      notify(describeError(error), "error");
    } finally {
      setCreating(false);
      setBmBusy(false);
    }
  };

  const saveEdit = async (bm: Bookmark) => {
    if (!editValue.trim() || bmBusy) return;
    setBmBusy(true);
    try {
      const updated = await idempotentWrite<Bookmark>(
        bm.bookmark_id,
        `/items/${itemId}/bookmarks/${bm.bookmark_id}`,
        "PATCH",
        {
          note: editValue.trim(),
          expected_revision: bm.revision,
        },
      );
      setBookmarks((prev) => prev.map((b) => (b.bookmark_id === bm.bookmark_id ? updated : b)));
      setEditingId(null);
      notify("书签备注已更新", "success");
    } catch (error) {
      if (error instanceof ApiError && ["REVISION_MISMATCH", "NOT_FOUND"].includes(error.code)) {
        await loadProgressAndBookmarks(null);
        notify("书签已在其他设备修改或删除，已刷新列表（你的编辑草稿已保留）", "info");
      } else {
        notify(describeError(error), "error");
      }
    } finally {
      setBmBusy(false);
    }
  };

  const deleteBookmark = async (bm: Bookmark) => {
    setBmBusy(true);
    try {
      await idempotentWrite(
        bm.bookmark_id,
        `/items/${itemId}/bookmarks/${bm.bookmark_id}?expected_revision=${bm.revision}`,
        "DELETE",
      );
      setBookmarks((prev) => prev.filter((b) => b.bookmark_id !== bm.bookmark_id));
      setSelectedIds((prev) => {
        const next = new Set(prev);
        next.delete(bm.bookmark_id);
        return next;
      });
      setDeleting(undefined);
      notify("书签已删除", "success");
    } catch (error) {
      notify(describeError(error), "error");
    } finally {
      setBmBusy(false);
    }
  };

  const deleteBatch = async () => {
    const targets = bookmarks.filter((b) => selectedIds.has(b.bookmark_id));
    if (!targets.length) return;
    setBmBusy(true);
    let ok = 0;
    for (const bm of targets) {
      try {
        await idempotentWrite(
          bm.bookmark_id,
          `/items/${itemId}/bookmarks/${bm.bookmark_id}?expected_revision=${bm.revision}`,
          "DELETE",
        );
        ok++;
      } catch {
        /* continue remaining */
      }
    }
    await loadProgressAndBookmarks(null);
    setConfirmBatch(false);
    notify(`已批量删除 ${ok} / ${targets.length} 个书签`, ok === targets.length ? "success" : "info");
    setBmBusy(false);
  };

  const checkConflicts = async () => {
    setConflictMsg("正在检查冲突…");
    try {
      const page = await accountRequest<Page<SyncConflict>>(
        `/sync/conflicts?state=pending&limit=1&item_id=${itemId}`,
      );
      const [first] = page.items;
      setConflict(first ?? null);
      setConflictMsg(first ? "" : "暂无待处理的进度冲突");
    } catch (error) {
      setConflictMsg(describeError(error));
    }
  };

  useEffect(() => {
    const onResolve = (event: Event) => {
      if ((event as CustomEvent<string>).detail !== itemId) return;
      setConflict(null);
      setConflictMsg("续播位置已保存");
      if (bmOpen) void loadProgressAndBookmarks(null);
      else setBmLoaded(false);
    };
    window.addEventListener("audnext:progress-resolved", onResolve);
    return () => window.removeEventListener("audnext:progress-resolved", onResolve);
  }, [bmOpen, itemId, loadProgressAndBookmarks]);

  useEffect(() => {
    const onSaved = (event: Event) => {
      if ((event as CustomEvent<string>).detail !== itemId) return;
      // Preserve the reader's bookmark selection and any unsaved note.
      if (bmOpen) {
        void accountRequest<{ position: Position | null }>("/items/" + itemId + "/progress")
          .then((result) => setPosition(result.position))
          .catch(() => undefined);
      } else setBmLoaded(false);
      if (!historyOpen) setHistoryLoaded(false);
    };
    window.addEventListener("audnext:progress-saved", onSaved);
    return () => window.removeEventListener("audnext:progress-saved", onSaved);
  }, [bmOpen, historyOpen, itemId, accountRequest]);

  const loadHistory = useCallback(
    async (after?: string | null) => {
      setHistoryLoading(true);
      try {
        const params = new URLSearchParams({ limit: "10" });
        if (after) params.set("cursor", after);
        const page = await accountRequest<Page<HistoryEntry>>(`/items/${itemId}/history?${params}`);
        setHistoryItems((prev) => {
          const map = new Map(after ? prev.map((e) => [e.event_id, e]) : []);
          for (const entry of page.items) map.set(entry.event_id, entry);
          return [...map.values()];
        });
        setHistoryCursor(page.next_cursor);
        setHistoryLoaded(true);
        setHistoryFailed(false);
      } catch (error) {
        setHistoryFailed(true);
        notify(describeError(error), "error");
      } finally {
        setHistoryLoading(false);
      }
    },
    [accountRequest, itemId, notify],
  );

  useEffect(() => {
    if (historyOpen && !historyLoaded) void loadHistory(null);
  }, [historyOpen, historyLoaded, loadHistory]);

  return (
    <div className="space-y-4">
      {/* Completion Toggle Row */}
      <GlassCard material="subtle" padding="sm" className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-3">
          <CheckCircle2 className="h-5 w-5 text-[var(--accent)]" />
          <GlassSwitch
            checked={completion?.completed ?? false}
            disabled={!completion || compBusy || compLoading}
            onChange={(val) => void toggleCompletion(val)}
            label={completion?.completed ? "已听完" : "标记为听完"}
            description={compLoading ? "正在读取状态…" : undefined}
          />
          {!completion && !compLoading && (
            <GlassButton variant="ghost" size="sm" onClick={loadCompletion}>
              重试
            </GlassButton>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <GlassButton
            variant={bmOpen ? "tinted" : "glass"}
            size="sm"
            aria-expanded={bmOpen}
            onClick={() => {
              setBmOpen((v) => !v);
              setHistoryOpen(false);
            }}
          >
            <BookmarkIcon className="h-3.5 w-3.5" />
            进度与书签
          </GlassButton>
          <GlassButton
            variant={historyOpen ? "tinted" : "glass"}
            size="sm"
            aria-expanded={historyOpen}
            onClick={() => {
              setHistoryOpen((v) => !v);
              setBmOpen(false);
            }}
          >
            <History className="h-3.5 w-3.5" />
            收听历史
          </GlassButton>
        </div>
      </GlassCard>

      {/* Bookmarks & Synced Progress Drawer */}
      {bmOpen && (
        <GlassCard material="frosted" className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Clock className="h-4 w-4 text-[var(--accent)]" />
              <span className="text-sm font-semibold text-[var(--ink-primary)] tabular-nums">
                {position ? `已同步至 ${formatClock(position.book_ms)}` : "暂无已同步的收听进度"}
              </span>
            </div>
            <div className="flex flex-wrap gap-2">
              <GlassButton variant="subtle" size="sm" onClick={() => void checkConflicts()}>
                检查进度冲突
              </GlassButton>
              <RefreshButton
                failed={!!bmFailed}
                variant="subtle"
                size="sm"
                loading={bmBusy}
                onClick={() => void loadProgressAndBookmarks(null)}
              >
                刷新
              </RefreshButton>
            </div>
          </div>

          {conflict && (
            <ProgressChoiceForm
              key={conflict.conflict_id + ":" + conflict.current.revision}
              record={conflict}
              timeline={book.timeline}
              refresh={checkConflicts}
            />
          )}
          {conflictMsg && <p className="text-xs text-[var(--ink-muted)]">{conflictMsg}</p>}

          {/* Add Bookmark Form */}
          <form
            onSubmit={createBookmark}
            className="flex flex-col sm:flex-row items-stretch sm:items-end gap-2.5"
          >
            <div className="min-w-0 flex-1">
              <GlassInput
                label="添加书签备注"
                maxLength={2048}
                required
                disabled={!position || creating}
                placeholder={position ? "输入书签备注" : "收听后即可添加书签"}
                value={newNote}
                onChange={(e) => {
                  reportBookmark();
                  setNewNote(e.target.value);
                }}
              />
            </div>
            <GlassButton
              type="submit"
              variant="tinted"
              disabled={!position || bmBusy}
              loading={creating}
              pendingLabel="正在保存"
              aria-label={bookmarkResult ? "书签已保存，保存为书签" : "保存为书签"}
            >
              <RibbonMark saved={!!bookmarkResult} />
              <span className="save-label" data-saved={!!bookmarkResult || undefined}>
                <span>保存为书签</span>
                <span>书签已保存</span>
              </span>
            </GlassButton>
          </form>

          {/* Batch Delete Preview */}
          {selectedIds.size > 0 && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-2xl border border-rose-500/30 bg-rose-500/10 px-4 py-2.5">
              <span className="text-xs font-medium text-rose-700 dark:text-rose-300">
                已选择 {selectedIds.size} 个书签（单次最多 25 个）
              </span>
              <div className="flex gap-2">
                {!confirmBatch ? (
                  <GlassButton variant="danger" size="sm" onClick={() => setConfirmBatch(true)}>
                    批量删除所选
                  </GlassButton>
                ) : (
                  <>
                    <GlassButton
                      variant="danger"
                      size="sm"
                      loading={bmBusy}
                      onClick={() => void deleteBatch()}
                    >
                      确认删除 {selectedIds.size} 个
                    </GlassButton>
                    <GlassButton variant="subtle" size="sm" onClick={() => setConfirmBatch(false)}>
                      取消
                    </GlassButton>
                  </>
                )}
              </div>
            </div>
          )}

          {/* Bookmarks List */}
          {bookmarks.length === 0 ? (
            <p className="text-xs text-[var(--ink-muted)] py-2">暂无书签</p>
          ) : (
            <ul className="space-y-2.5">
              {bookmarks.map((bm) => {
                const checked = selectedIds.has(bm.bookmark_id);
                const editing = editingId === bm.bookmark_id;
                return (
                  <li key={bm.bookmark_id} className="rounded-2xl glass-surface-subtle p-3.5 space-y-2">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <label className="flex items-center gap-2.5 cursor-pointer">
                        <input
                          type="checkbox"
                          aria-label={"选择书签 " + formatClock(bm.position.book_ms)}
                          disabled={bmBusy}
                          checked={checked}
                          onChange={(e) => {
                            if (e.target.checked && selectedIds.size >= 25) {
                              notify("一次最多选择 25 个书签", "error");
                              return;
                            }
                            setConfirmBatch(false);
                            setSelectedIds((prev) => {
                              const next = new Set(prev);
                              if (e.target.checked) next.add(bm.bookmark_id);
                              else next.delete(bm.bookmark_id);
                              return next;
                            });
                          }}
                          className="h-4 w-4 accent-[var(--accent)]"
                        />
                        <GlassBadge tone="accent" className="tabular-nums">
                          {formatClock(bm.position.book_ms)}
                        </GlassBadge>
                      </label>
                      <div className="flex flex-wrap items-center gap-1">
                        {canReplay(bm.position) && <ReplayAt book={book} point={bm.position} />}
                        <GlassButton
                          variant="ghost"
                          size="sm"
                          onClick={() => {
                            setEditingId(bm.bookmark_id);
                            setEditValue(bm.note);
                          }}
                        >
                          <Edit3 className="h-3.5 w-3.5" />
                          编辑
                        </GlassButton>
                        <GlassButton
                          variant="danger"
                          size="sm"
                          aria-label="删除书签"
                          disabled={bmBusy}
                          onClick={() => setDeleting(bm)}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </GlassButton>
                      </div>
                    </div>

                    {editing ? (
                      <form
                        className="flex flex-wrap items-center gap-2 pt-1"
                        onSubmit={(e) => {
                          e.preventDefault();
                          void saveEdit(bm);
                        }}
                      >
                        <input
                          aria-label="编辑书签备注"
                          value={editValue}
                          maxLength={2048}
                          required
                          onChange={(e) => setEditValue(e.target.value)}
                          className="flex-1 min-w-44 h-10 rounded-xl px-3 text-sm bg-[var(--input-bg)] border border-[var(--input-border)]"
                        />
                        <GlassButton type="submit" variant="tinted" size="sm" loading={bmBusy}>
                          保存
                        </GlassButton>
                        <GlassButton variant="subtle" size="sm" onClick={() => setEditingId(null)}>
                          取消
                        </GlassButton>
                      </form>
                    ) : (
                      <p className="text-sm text-[var(--ink-primary)] whitespace-pre-wrap break-words">
                        {bm.note}
                      </p>
                    )}
                  </li>
                );
              })}
            </ul>
          )}

          {bmCursor && (
            <GlassButton
              variant="subtle"
              size="sm"
              loading={bmBusy}
              onClick={() => void loadProgressAndBookmarks(bmCursor)}
            >
              加载更多书签
            </GlassButton>
          )}
        </GlassCard>
      )}

      <GlassModal
        open={!!deleting}
        title="删除书签"
        size="sm"
        onClose={() => setDeleting(undefined)}
        footer={
          <>
            <GlassButton onClick={() => setDeleting(undefined)}>取消</GlassButton>
            <GlassButton
              variant="danger"
              loading={bmBusy}
              onClick={() => deleting && deleteBookmark(deleting)}
            >
              确认删除
            </GlassButton>
          </>
        }
      >
        <p>这条书签和备注将一起删除。</p>
        <p className="mt-2 line-clamp-3 text-sm text-[var(--ink-muted)]">{deleting?.note}</p>
      </GlassModal>

      {/* Listening History Drawer */}
      {historyOpen && (
        <GlassCard material="frosted" className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold text-[var(--ink-primary)]">收听历史</h3>
            <div className="flex flex-wrap items-center gap-1">
              {historyItems.length > 0 && (
                <RemoveRecords
                  title="清理本书收听历史"
                  text="清理"
                  label="清理本书收听历史"
                  cleanup={{ path: "/items/" + itemId + "/history/cleanup", scope: {} }}
                  onRemoved={() => void loadHistory(null)}
                  disabled={historyLoading}
                >
                  清理《{book.title}
                  》的收听明细，包含尚未展开的记录。续播位置、书签、最近收听列表和统计不受影响。
                </RemoveRecords>
              )}
              <RefreshButton
                failed={!!historyFailed}
                variant="subtle"
                size="sm"
                loading={historyLoading}
                onClick={() => void loadHistory(null)}
              >
                刷新
              </RefreshButton>
            </div>
          </div>
          {historyItems.length === 0 ? (
            <p className="text-xs text-[var(--ink-muted)]">{historyLoading ? "正在读取…" : "暂无收听历史"}</p>
          ) : (
            <ol className="space-y-2">
              {historyItems.map((entry) => (
                <li
                  key={entry.event_id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-2xl glass-surface-subtle px-3.5 py-2.5 text-xs tabular-nums"
                >
                  <div>
                    <span className="font-semibold text-[var(--ink-primary)]">
                      收听 {formatClock(entry.listened_ms)}
                    </span>
                    <span className="ml-2 text-[var(--ink-muted)]">
                      {formatClock(entry.interval_start.book_ms)} → {formatClock(entry.position.book_ms)}
                    </span>
                  </div>
                  {canReplay(entry.interval_start) && <ReplayAt book={book} point={entry.interval_start} />}
                  <time className="text-[var(--ink-muted)]">
                    {entry.client_at ? "收听于 " : "同步于 "}
                    {formatFullDateTime(entry.client_at ?? entry.committed_at)}
                  </time>
                  <RemoveRecords
                    title="删除收听记录"
                    label={"删除收听记录 " + formatFullDateTime(entry.client_at ?? entry.committed_at)}
                    remove={() => accountRequest("/items/" + itemId + "/history/" + entry.event_id, "DELETE")}
                    disabled={historyLoading}
                    onRemoved={() => {
                      if (historyItems.length === 1) void loadHistory(null);
                      else setHistoryItems((rows) => rows.filter((r) => r.event_id !== entry.event_id));
                    }}
                  >
                    删除《{book.title}》在 {formatFullDateTime(entry.client_at ?? entry.committed_at)}{" "}
                    的收听明细？ 保留续播位置、书签和统计。
                  </RemoveRecords>
                </li>
              ))}
            </ol>
          )}
          {historyCursor && (
            <GlassButton
              variant="subtle"
              size="sm"
              loading={historyLoading}
              onClick={() => void loadHistory(historyCursor)}
            >
              加载更多历史
            </GlassButton>
          )}
        </GlassCard>
      )}
    </div>
  );
}
