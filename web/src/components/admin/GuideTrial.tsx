import { TrailPager } from "@/components/Pager";
import { useState } from "react";
import { ChevronRight, Search } from "lucide-react";
import { AppQr } from "@/components/book/AppLinks";
import { BookCover, CopyButton, GlassButton, GlassInput, GlassModal } from "@/components/glass";
import { useAccountData } from "@/hooks/useAccountData";
import { catalogQuery } from "@/lib/catalog";
import { formatDuration } from "@/lib/format";
import { guideLinks, type Guide } from "@/lib/mediaNotice";
import type { Book, Page } from "@/lib/types";

// The book is used only to expand the draft URL. Its identity is neither
// written into plugin settings nor resolved by contacting the destination.
export function GuideTrial({ draft, close }: { draft: Guide; close: () => void }) {
  const [book, setBook] = useState<Book>();
  const [input, setInput] = useState("");
  const [query, setQuery] = useState("");
  const [pages, setPages] = useState<string[]>([]);
  const filters = new URLSearchParams({
    q: query,
    page: pages.at(-1) ?? "",
    availability: "available",
    has_audio: "true",
  });
  const { params } = catalogQuery(filters, new URLSearchParams());
  params.set("limit", "8");
  params.set("include_total", "true");
  const { data, error, loading, reload } = useAccountData<Page<Book>>(book ? null : "/items?" + params);
  const link = book && guideLinks(draft, book.item_id).open;
  const cursor = data?.next_cursor;
  return (
    <GlassModal
      open
      onClose={close}
      title={link ? "扫码打开本书" : "选择试扫书目"}
      subtitle={link ? "仅在这里生成试用码，不会启用插件" : "只显示你能浏览且有可用音频的书目"}
      footer={
        link ? (
          <>
            <GlassButton onClick={() => setBook(undefined)}>更换书目</GlassButton>
            <CopyButton value={link.url} variant="tinted" kind="link">
              复制测试链接
            </CopyButton>
          </>
        ) : (cursor || pages.length > 0) ? (
          <TrailPager
            label="试扫书目翻页"
            trail={pages}
            setTrail={setPages}
            busy={loading}
            next={cursor}
            current={data?.current_page}
            total={data?.total_pages}
          />
        ) : null
      }
    >
      {book && link ? (
        <div className="flex flex-col items-center text-center gap-4 text-sm [overflow-wrap:anywhere]">
          <div className="max-w-full space-y-1">
            <h3 className="font-semibold line-clamp-2">{book.title}</h3>
            <p className="text-[var(--ink-secondary)]">请确认扫码后能进入这本书。</p>
          </div>
          <AppQr url={link.url} label="书目试扫二维码" />
          <div className="rounded-2xl glass-surface-subtle text-left p-3 max-w-full space-y-1">
            <p className="text-xs text-[var(--ink-muted)]">
              扫码将访问 <bdi>{link.host}</bdi>，请先确认域名。
            </p>
            <code className="text-xs select-text break-all">
              <bdi>{link.url}</bdi>
            </code>
          </div>
        </div>
      ) : (
        <div className="space-y-3">
          <form
            className="flex items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              setQuery(input.trim());
              setPages([]);
              e.currentTarget.querySelector("input")?.blur();
            }}
          >
            <div className="min-w-0 flex-1">
              <GlassInput
                type="search"
                enterKeyHint="search"
                value={input}
                aria-label="搜索试扫书目"
                autoComplete="off"
                placeholder="搜索书名、作者或演播者"
                maxLength={128}
                onChange={(e) => setInput(e.target.value)}
              />
            </div>
            <GlassButton variant="tinted" type="submit" aria-label="搜索书目">
              <Search size={17} aria-hidden="true" />
              搜索
            </GlassButton>
          </form>
          {loading && (
            <p role="status" className="text-sm">
              正在查询书目…
            </p>
          )}
          {error && (
            <p role="alert" className="text-sm text-[var(--danger)]">
              {error}{" "}
              <button className="text-link" onClick={reload}>
                重试
              </button>
            </p>
          )}
          {data && !data.items.length && (
            <p className="text-sm text-[var(--ink-muted)]" role="status">
              {query ? "没有匹配的可用书目，请换个关键词。" : "当前账号下没有可供试扫的有声书。"}
            </p>
          )}
          <ul className="divide-y divide-[var(--glass-border-subtle)]">
            {data?.items.map((item) => (
              <li key={item.item_id}>
                <button type="button" className="guide-pick" onClick={() => setBook(item)}>
                  <BookCover title={item.title} size="xs" url={item.cover?.url} />
                  <span className="min-w-0 flex-1 text-left">
                    <span className="block text-sm font-medium truncate">{item.title}</span>
                    <span className="block text-xs text-[var(--ink-secondary)] truncate">
                      {[item.card?.authors?.join("、"), formatDuration(item.duration_ms)]
                        .filter(Boolean)
                        .join(" · ")}
                    </span>
                  </span>
                  <ChevronRight size={17} aria-hidden="true" />
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
    </GlassModal>
  );
}
