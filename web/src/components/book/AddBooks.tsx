import { useState } from "react";
import { Check, ChevronLeft, ChevronRight, Search } from "lucide-react";
import { useAccountData } from "@/hooks/useAccountData";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { appendBooks, bookLimit } from "@/lib/collections";
import { catalogQuery } from "@/lib/catalog";
import type { Book, Collection, Page } from "@/lib/types";
import { BookCover, GlassButton, GlassInput, GlassModal } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

export function AddBooks({
  list,
  onClose,
  onSaved,
}: {
  list: Collection;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [draft, setDraft] = useState("");
  const [query, setQuery] = useState("");
  const [pages, setPages] = useState<string[]>([]);
  const [basket, setBasket] = useState<Book[]>([]);
  const [review, setReview] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const existing = new Set(list.items.map((row) => row.item_id));
  const queue = list.name === null;
  const filter = new URLSearchParams({ q: query, page: pages.at(-1) || "" });
  if (queue) {
    filter.set("has_audio", "true");
    filter.set("availability", "available");
  }
  const { params } = catalogQuery(filter, new URLSearchParams());
  params.set("limit", "12");
  const results = useAccountData<Page<Book>>("/items?" + params);
  const available = bookLimit - existing.size;
  const full = basket.length >= available;
  const changeQuery = (q: string) => {
    setQuery(q.trim());
    setReview(false);
    setPages([]);
  };
  const submit = async () => {
    if (saving || !basket.length) return;
    setSaving(true);
    setError("");
    try {
      const count = await appendBooks(
        accountRequest,
        list.collection_id,
        basket.map((b) => b.item_id),
      );
      notify(count ? "已加入 " + count + " 本书" : "所选书目已在列表中", "success");
      onSaved();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setSaving(false);
    }
  };
  const toggle = (book: Book) => {
    const selected = basket.some((b) => b.item_id === book.item_id);
    if (selected) {
      if (basket.length === 1) setReview(false);
      setBasket(basket.filter((b) => b.item_id !== book.item_id));
    } else if (!full) setBasket([...basket, book]);
  };
  const next = results.data?.next_cursor;
  return (
    <GlassModal
      open
      onClose={() => !saving && onClose()}
      title={queue ? "添加到收听队列" : "添加到「" + list.name + "」"}
      className="book-picker"
      footer={
        <>
          <GlassButton
            variant="ghost"
            className="mr-auto"
            aria-pressed={review}
            disabled={saving || !basket.length}
            onClick={() => setReview(!review)}
          >
            {review ? "返回选书" : "已选 " + basket.length + " 本"}
          </GlassButton>
          <GlassButton variant="tinted" loading={saving} disabled={!basket.length} onClick={submit}>
            <Check size={16} />
            确认添加
          </GlassButton>
        </>
      }
    >
      {!review && (
        <form
          className="flex items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            changeQuery(draft);
            e.currentTarget.querySelector("input")?.blur();
          }}
        >
          <div className="min-w-0 flex-1">
            <GlassInput
              aria-label="搜索可添加的书"
              type="search"
              enterKeyHint="search"
              placeholder="搜索书名、作者或演播者"
              maxLength={128}
              value={draft}
              onChange={(e) => {
                setDraft(e.target.value);
                if (!e.target.value) changeQuery("");
              }}
            />
          </div>
          <GlassButton type="submit" variant="subtle" size="icon" aria-label="搜索书目">
            <Search size={18} />
          </GlassButton>
        </form>
      )}
      <div
        className="flex flex-wrap items-center justify-between gap-1 py-3 text-xs text-[var(--ink-muted)]"
        role="status"
      >
        <span>
          {review
            ? "将按选中顺序添加"
            : queue
              ? "仅显示有录音且可用的书"
              : query
                ? "“" + query + "” 的结果"
                : "从所有书库选择"}
        </span>
        <span>{full ? "数量已达上限" : "还可选 " + (available - basket.length) + " 本"}</span>
      </div>
      {error && (
        <p role="alert" className="text-sm text-[var(--danger)]">
          {error}
        </p>
      )}
      <div className="glass-scroll picker-books" key={review ? "review" : params.toString()}>
        {!review && results.error && <LoadError message={results.error} retry={results.reload} />}
        {!review && results.loading && (
          <p className="py-5 text-center text-sm" role="status">
            正在加载书目…
          </p>
        )}
        {!review && !results.loading && results.data && !results.data.items.length && (
          <p className="py-5 text-center text-sm text-[var(--ink-muted)]">
            {query
              ? "没有找到相关书目，试试其他关键词。"
              : queue
                ? "还没有可用的录音。"
                : "暂无可添加的书目。"}
          </p>
        )}
        {(review ? basket : results.data?.items || []).map((book) => {
          const i = basket.findIndex((b) => b.item_id === book.item_id);
          const saved = existing.has(book.item_id);
          const byline = [
            ...(book.card?.authors || []),
            ...(book.card?.narrators || []).map((n) => n + " 演播"),
          ].join(" · ");
          return (
            <button
              type="button"
              className="picker-book"
              aria-pressed={i >= 0 || saved}
              key={book.item_id}
              disabled={saved || saving || (full && i < 0)}
              onClick={() => toggle(book)}
            >
              <BookCover title={book.title} url={book.cover?.url} size="xs" />
              <span className="min-w-0 flex-1">
                <span className="line-clamp-2 text-sm font-semibold">{book.title}</span>
                {byline && (
                  <span className="mt-1 block truncate text-xs text-[var(--ink-muted)]">{byline}</span>
                )}
              </span>
              {saved ? (
                <span className="text-xs">已加入</span>
              ) : (
                <span className="picker-count">{i >= 0 && i + 1}</span>
              )}
            </button>
          );
        })}
      </div>
      {!review && (next || pages.length > 0) && (
        <nav className="flex items-center justify-center gap-4 pt-2" aria-label="书目翻页">
          <GlassButton
            variant="subtle"
            size="icon"
            aria-label="上一页"
            disabled={!pages.length || results.loading}
            onClick={() => setPages(pages.slice(0, -1))}
          >
            <ChevronLeft size={17} />
          </GlassButton>
          <span className="text-sm">第 {pages.length + 1} 页</span>
          <GlassButton
            variant="subtle"
            size="icon"
            aria-label="下一页"
            disabled={!next || results.loading}
            onClick={() => next && setPages([...pages, next])}
          >
            <ChevronRight size={17} />
          </GlassButton>
        </nav>
      )}
    </GlassModal>
  );
}
