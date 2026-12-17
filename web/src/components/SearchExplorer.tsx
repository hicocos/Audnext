import { useSearchPlaceholder } from "@/hooks/useSearchPlaceholder";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router";
import { Autocomplete } from "@base-ui/react/autocomplete";
import { ArrowRight, BookOpen, ChevronRight, Feather, LibraryBig, Mic2, Search, X } from "lucide-react";
import { useAccountData, useLibraryScope } from "@/hooks/useAccountData";
import { entityTypes, linkToEntity, type EntityKind } from "@/lib/catalog";
import type { Book, EntityRow, Page } from "@/lib/types";
import { EntityImage } from "./EntityImage";
import type { LibrarySearchProps } from "./LibrarySearch";
import "@/styles/search.css";

interface ExplorerProps extends LibrarySearchProps {
  matches?: { books: Book[]; loading: boolean; error?: string; reload: () => void };
  onChoose?: (q: string) => void;
  compact?: boolean;
}

const layers = {
  books: { title: "书目", Icon: BookOpen },
  authors: { title: "作者", Icon: Feather },
  narrators: { title: "演播者", Icon: Mic2 },
  series: { title: "系列", Icon: LibraryBig },
};
type Source = keyof typeof layers;
const sources = Object.keys(layers) as Source[];

interface Suggestion {
  label: string;
  to: string;
  source: Source;
  detail: string;
  avatar?: EntityRow["avatar"];
}

function entityPath(kind: EntityKind, filter: URLSearchParams) {
  return "/discovery/entities?kind=" + kind + "&" + filter;
}

function useSuggestions(term: string, scope: Source | null, matches: ExplorerProps["matches"]) {
  const { allowed, params } = useLibraryScope();
  const active = (key: Source) => allowed && term && (!scope || scope === key);
  params.set("q", term);
  params.set("limit", scope ? "6" : "3");
  const authors = useAccountData<Page<EntityRow>>(active("authors") ? entityPath("authors", params) : null);
  const narrators = useAccountData<Page<EntityRow>>(
    active("narrators") ? entityPath("narrators", params) : null,
  );
  const series = useAccountData<Page<EntityRow>>(active("series") ? entityPath("series", params) : null);
  // On the main search page the underlying shelf already owns the book request.
  const books = useAccountData<Page<Book>>(
    active("books") && !matches ? "/items?cards=true&sort=relevance&" + params : null,
  );

  const suggestions: Suggestion[] = [];
  if (active("books")) {
    for (const book of (matches?.books ?? books.data?.items ?? []).slice(0, scope ? 6 : 3)) {
      suggestions.push({
        label: book.title,
        source: "books",
        to: "/reader/book/" + book.item_id,
        detail: book.card?.authors.join("、") || "书目",
      });
    }
  }
  for (const entity of entityTypes) {
    if (!active(entity.kind)) continue;
    const result = { authors, narrators, series }[entity.kind];
    for (const row of result.data?.items ?? []) {
      suggestions.push({
        label: row.name,
        avatar: row.avatar,
        source: entity.kind,
        to: linkToEntity(entity.field, row.entity_id, row.name),
        detail: entity.label + " · " + row.item_count + " 本",
      });
    }
  }
  const results = [active("books") && matches ? matches : books, authors, narrators, series];
  const failed = results.filter((item) => item.error);
  return {
    suggestions,
    loading: results.some((item) => item.loading),
    incomplete: failed.length > 0,
    retry: () => failed.forEach((item) => item.reload()),
  };
}

// On iOS the keyboard covers part of the layout viewport. Keep the scope
// controls and the last action reachable, and let the options scroll between.
function useLookupSpace(open: boolean) {
  const panel = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = panel.current;
    if (!element || !open) return;
    const viewport = window.visualViewport;
    const field = element.closest("form");
    function fit() {
      if (!element) return;
      const bottom = viewport ? viewport.offsetTop + viewport.height : window.innerHeight;
      const room = Math.floor(bottom - element.getBoundingClientRect().top - 12);
      const size = parseFloat(getComputedStyle(element).fontSize);
      element.style.setProperty("--lookup-space", Math.max(100, room) + "px");
      element.toggleAttribute("data-compact-height", room < Math.max(165, size * 9));
    }
    const observer = new ResizeObserver(fit);
    if (field) observer.observe(field);
    const stage = element.closest("main");
    if (stage) observer.observe(stage);
    fit();
    viewport?.addEventListener("resize", fit);
    viewport?.addEventListener("scroll", fit);
    window.addEventListener("resize", fit);
    window.addEventListener("scroll", fit, { passive: true });
    return () => {
      observer.disconnect();
      viewport?.removeEventListener("resize", fit);
      viewport?.removeEventListener("scroll", fit);
      window.removeEventListener("resize", fit);
      window.removeEventListener("scroll", fit);
    };
  }, [open]);
  return panel;
}

export function SearchExplorer({
  initial = "",
  compact,
  autoFocus,
  onSearch,
  onChoose,
  live,
  matches,
  placeholder = "书名、作者或演播者",
}: ExplorerProps) {
  const [query, setQuery] = useState(initial);
  const [settled, setSettled] = useState(initial);
  const [source, setSource] = useState<Source | null>(null);
  const [expanded, setExpanded] = useState(false);
  const [drops, setDrops] = useState(false);
  const [composing, setComposing] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const navigate = useNavigate();
  const { key } = useLocation();
  const hint = useSearchPlaceholder(input, source ? "搜索" + layers[source].title : placeholder);
  const text = query.trim();
  const includeBooks = !source || source === "books";
  const ready =
    expanded && !composing && !!text && text === settled && (!includeBooks || !matches || text === initial);
  const { suggestions, loading, incomplete, retry } = useSuggestions(ready ? text : "", source, matches);
  const showResults =
    expanded &&
    !!text &&
    !composing &&
    (!!compact || !!source || !ready || loading || incomplete || suggestions.length > 0);

  const panel = useLookupSpace(!!showResults);
  const showDrops = !text && !composing && (drops || !!source) && expanded;

  useEffect(() => {
    if (!composing) {
      setQuery(initial);
      setSettled(initial);
    }
    // Changes to the URL (including browser back/forward) replace the field.
    // Composition alone must never reset a partially typed Chinese term.
  }, [initial]);

  useEffect(() => () => window.clearTimeout(timer.current), [key]);
  useEffect(() => {
    if (!expanded || text || composing) {
      setDrops(false);
      return;
    }
    const timeout = window.setTimeout(() => setDrops(true), 550);
    return () => window.clearTimeout(timeout);
  }, [expanded, text, composing]);

  const update = (value: string) => {
    setQuery(value);
    window.clearTimeout(timer.current);
    const term = value.trim();
    setExpanded(true);
    timer.current = window.setTimeout(
      () => {
        setSettled(term);
        if (live && (includeBooks || !term) && term !== initial) onSearch(term, true);
      },
      term ? 320 : 0,
    );
  };

  function dismiss() {
    setExpanded(false);
    setDrops(false);
  }

  function go(to?: string) {
    if (composing) return;
    window.clearTimeout(timer.current);
    dismiss();
    input.current?.blur();
    if (to || (source && source !== "books")) onChoose?.(text);
    if (to) navigate(to);
    else if (source && source !== "books") {
      navigate("/reader/entities/" + source + (text ? "?" + new URLSearchParams({ q: text }) : ""));
    } else {
      onSearch(text);
    }
  }

  const toggleSource = (key: Source) => {
    const next = source === key ? null : key;
    window.clearTimeout(timer.current);
    setSource(next);
    if (!composing) {
      setSettled(text);
      if (live && (!next || next === "books") && text !== initial) onSearch(text, true);
    }
    input.current?.focus({ preventScroll: true });
    setExpanded(true);
  };
  const chooser = (round: boolean) => (
    <div
      className={round ? "search-drops" : "search-scopes"}
      role="group"
      aria-label="搜索范围"
      inert={round && !showDrops}
      aria-hidden={(round && !showDrops) || undefined}
    >
      {sources.map((key) => {
        const { Icon, title } = layers[key];
        return (
          <button
            key={key}
            type="button"
            aria-label={title}
            title={title}
            aria-pressed={key === source}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => toggleSource(key)}
          >
            <Icon size={16} aria-hidden="true" />
            {!round && <span>{title}</span>}
          </button>
        );
      })}
    </div>
  );

  return (
    <form
      className={"library-search search-explorer" + (compact ? " compact-search" : "")}
      role="search"
      aria-label={placeholder}
      data-showing={showResults || undefined}
      data-droplets={showDrops || undefined}
      onSubmit={(event) => {
        event.preventDefault();
        go();
      }}
      onKeyDownCapture={(event) => {
        if (event.nativeEvent.isComposing || event.keyCode === 229) return;
        if (event.key === "Escape" && expanded) {
          event.preventDefault();
          event.stopPropagation();
          dismiss();
          if (matches && !includeBooks) {
            window.clearTimeout(timer.current);
            setQuery(initial);
            setSettled(initial);
          }
          setSource(null);
          input.current?.focus({ preventScroll: true });
        }
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) dismiss();
      }}
    >
      <span className="search-glass" aria-hidden="true" />
      <Autocomplete.Root
        inline
        open={!!showResults}
        mode="list"
        locale="zh-CN"
        value={query}
        filter={null}
        itemToStringValue={(item: Suggestion) => item.label}
        onValueChange={(value, details) => {
          if (details.reason === "item-press" || details.reason === "escape-key") return;
          if (!composing) update(value);
        }}
      >
        <Search className="search-symbol" size={18} aria-hidden="true" />
        <Autocomplete.Input
          ref={input}
          data-library-search=""
          type="search"
          enterKeyHint="search"
          autoComplete="off"
          autoFocus={autoFocus}
          aria-label={"搜索" + placeholder}
          aria-expanded={!!showResults}
          placeholder={showDrops && !source ? "搜索" : hint}
          maxLength={128}
          onClick={() => setExpanded(true)}
          onFocus={() => setExpanded(true)}
          onCompositionStart={() => {
            window.clearTimeout(timer.current);
            setComposing(true);
          }}
          onCompositionEnd={(event) => {
            setComposing(false);
            update(event.currentTarget.value);
          }}
        />
        {query && (
          <button
            type="button"
            className="search-clear"
            aria-label="清空搜索"
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => {
              update("");
              setSource(null);
              input.current?.focus();
            }}
          >
            <X size={17} />
          </button>
        )}
        {compact && !text ? (
          <kbd aria-hidden="true" className="hidden lg:block">
            /
          </kbd>
        ) : (
          <button type="submit" className="search-submit" aria-label="搜索">
            <ArrowRight size={18} />
            <Search className="search-mobile" size={18} aria-hidden="true" />
          </button>
        )}
        {chooser(true)}
        {showResults && (
          <div ref={panel} className="lookup-sheet">
            {chooser(false)}
            <Autocomplete.List className="lookup-list glass-scroll" aria-label="搜索建议">
              {suggestions.map((item, index) => {
                const { Icon } = layers[item.source];
                return (
                  <Autocomplete.Item
                    key={item.to}
                    value={item}
                    index={index}
                    className="lookup-row"
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => go(item.to)}
                  >
                    <EntityImage avatar={item.avatar} fallback={<Icon size={17} aria-hidden="true" />} />
                    <strong>{item.label}</strong>
                    <span>{item.detail}</span>
                    <ChevronRight size={14} aria-hidden="true" />
                  </Autocomplete.Item>
                );
              })}
            </Autocomplete.List>
            <p className="lookup-status" role="status">
              {(!ready || loading) && !suggestions.length ? (
                "正在查找…"
              ) : incomplete ? (
                <>
                  {suggestions.length ? "部分建议暂时无法读取" : "暂时无法读取搜索建议"}
                  <button
                    type="button"
                    className="lookup-retry"
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={retry}
                  >
                    重试
                  </button>
                </>
              ) : !suggestions.length ? (
                "暂无匹配的" + (source ? layers[source].title : "建议")
              ) : (
                <span className="sr-only">找到 {suggestions.length} 条建议，可用上下方向键选择</span>
              )}
            </p>
            <button type="submit" className="lookup-all" onMouseDown={(event) => event.preventDefault()}>
              <Search size={15} aria-hidden="true" />
              <span>
                {source && source !== "books"
                  ? "查看全部" + layers[source].title + "结果"
                  : "查看全部搜索结果"}
              </span>
              <ArrowRight size={15} aria-hidden="true" />
            </button>
          </div>
        )}
      </Autocomplete.Root>
    </form>
  );
}
