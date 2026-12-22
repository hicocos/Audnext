import { TrailPager } from "@/components/Pager";
import { useState } from "react";
import { Check, ChevronRight, Search, X } from "lucide-react";
import { useAccountData } from "@/hooks/useAccountData";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { appendBooks, currentKey, episodeSelection, type NamedList } from "@/lib/collections";
import { catalogQuery } from "@/lib/catalog";
import type { Book, Page, Track } from "@/lib/types";
import { BookCover, GlassButton, GlassInput, GlassModal } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

import { EpisodePicker } from "./EpisodePicker";

type Choice = Book & { selectedTracks: Track[] };

export function AddBooks({
  list,
  onClose,
  onSaved,
}: {
  list: NamedList;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { accountRequest, site } = useApp();
  const { notify } = useToast();
  const [draft, setDraft] = useState("");
  const [query, setQuery] = useState("");
  const [pages, setPages] = useState<string[]>([]);
  const [basket, setBasket] = useState<Choice[]>([]);
  const [picking, setPicking] = useState<Book>();
  const [review, setReview] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const existing = new Set(list.items.map(currentKey));
  const filter = new URLSearchParams({ q: query, page: pages.at(-1) || "" });
  const { params } = catalogQuery(filter, new URLSearchParams());
  params.set("limit", "12");
  params.set("include_total", "true");
  const results = useAccountData<Page<Book>>("/items?" + params);
  const selected = new Map(basket.map((book) => [book.item_id, book]));
  const keys = basket.flatMap((book) => book.selectedTracks.length
    ? book.selectedTracks.map((track) => book.item_id + "/" + track.track_id)
    : [book.item_id]);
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
        keys,
      );
      notify(count ? "已加入 " + count + " 项" : "所选内容已在书单中", "success");
      onSaved();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setSaving(false);
    }
  };
  const remove = (book: Book) => {
    if (basket.length === 1) setReview(false);
    setBasket(basket.filter((b) => b.item_id !== book.item_id));
  };
  const choose = (book: Book, selectedTracks: Track[]) => {
    const choice = { ...book, selectedTracks };
    setBasket(selected.has(book.item_id)
      ? basket.map((row) => row.item_id === book.item_id ? choice : row)
      : [...basket, choice]);
    setPicking(undefined);
  };
  const next = results.data?.next_cursor;
  if (picking) {
    const saved = new Set(list.items.filter((i) => i.item_id === picking.item_id && i.track)
      .map((i) => i.track!.track_id));
    return (
      <EpisodePicker book={picking} existing={saved} wholeAdded={existing.has(picking.item_id)}
        initial={selected.get(picking.item_id)?.selectedTracks} onBack={() => setPicking(undefined)}
        onPick={(tracks) => choose(picking, tracks)} />
    );
  }
  return (
    <GlassModal
      open
      onClose={() => !saving && onClose()}
      title={review ? "核对已选内容" : "选择专辑"} subtitle={"添加到「" + list.name + "」"}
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
            {review ? "返回选书" : "已选 " + keys.length + " 项"}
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
          {review ? "按专辑选择顺序和集数顺序添加" : query ? "“" + query + "” 的结果" : "从所有书库选择"}
        </span>
        <span>已选 {basket.length} 张专辑</span>
      </div>
      {error && (
        <p role="alert" className="text-sm text-[var(--danger)]">
          {error}
        </p>
      )}
      <div className="glass-scroll picker-books" key={review ? "review" : params.toString()}>
        {!review && results.error && <LoadError message={results.error} retry={results.reload} />}
        {!review && results.loading && !results.data && (
          <p className="py-5 text-center text-sm" role="status">
            正在加载书目…
          </p>
        )}
        {!review && !results.loading && results.data && !results.data.items.length && (
          <p className="py-5 text-center text-sm text-[var(--ink-muted)]">
            {query ? "没有找到相关书目，试试其他关键词。" : "暂无可添加的书目。"}
          </p>
        )}
        {(review ? basket : results.data?.items || []).map((book) => {
          const choice = selected.get(book.item_id);
          const canPick = site?.collection_tracks && book.card?.has_audio !== false;
          const saved = existing.has(book.item_id);
          const byline = [...(book.card?.authors || []), ...(book.card?.narrators || [])].join(" · ");
          return (
            <div className="flex items-center gap-1" key={book.item_id}>
              <button type="button" className="picker-book min-w-0 flex-1"
                aria-label={(canPick ? "选集 · " : "选择 · ") + book.title}
                aria-pressed={!!choice} disabled={(saved && !canPick) || saving}
                onClick={() => canPick ? setPicking(book) : choice ? remove(book) : choose(book, [])}>
                <BookCover title={book.title} url={book.cover?.url} size="xs" />
                <span className="min-w-0 flex-1">
                  <span className="line-clamp-2 text-sm font-semibold">{book.title}</span>
                  {choice ? (
                    <span className="mt-1 block line-clamp-2 text-xs text-[var(--accent)]">
                      {episodeSelection(choice.selectedTracks)}
                    </span>
                  ) : (saved || byline) && (
                    <span className="mt-1 block truncate text-xs text-[var(--ink-muted)]">
                      {saved ? "已加入整本" : byline}
                    </span>
                  )}
                </span>
                {canPick ? <ChevronRight size={17} /> : choice && <Check size={17} />}
              </button>
              {choice && <GlassButton variant="ghost" size="icon" aria-label={"取消选择 · " + book.title}
                disabled={saving} onClick={() => remove(book)}><X size={16} /></GlassButton>}
            </div>
          );
        })}
      </div>
      {!review && (
        <TrailPager
          label="书目翻页"
          trail={pages}
          setTrail={setPages}
          busy={results.loading || saving}
          next={next}
          current={results.data?.current_page}
          total={results.data?.total_pages}
        />
      )}
    </GlassModal>
  );
}
