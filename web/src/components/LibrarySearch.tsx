import { useSearchPlaceholder } from "@/hooks/useSearchPlaceholder";
import { useEffect, useRef, useState } from "react";
import { useLocation } from "react-router";
import { ArrowRight, Search, X } from "lucide-react";

export interface LibrarySearchProps {
  initial?: string;
  autoFocus?: boolean;
  onSearch: (q: string, live?: boolean) => void;
  live?: boolean;
  placeholder?: string;
}

// Single-source filters keep their current field and keyboard semantics.
export function LibrarySearch({
  initial = "",
  autoFocus,
  onSearch,
  live = false,
  placeholder = "书名、作者或演播者",
}: LibrarySearchProps) {
  const [query, setQuery] = useState(initial);
  const composing = useRef(false);
  const ref = useRef<HTMLInputElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const { key } = useLocation();
  const hint = useSearchPlaceholder(ref, placeholder);
  const cancel = () => window.clearTimeout(timer.current);
  useEffect(() => cancel, [key]);
  useEffect(() => {
    if (!composing.current) setQuery(initial);
  }, [initial]);

  function update(value: string) {
    setQuery(value);
    cancel();
    if (!live || composing.current) return;
    const term = value.trim();
    timer.current = window.setTimeout(() => onSearch(term, true), term ? 370 : 0);
  }

  return (
    <form
      className="library-search"
      role="search"
      aria-label={placeholder}
      onSubmit={(e) => {
        e.preventDefault();
        if (composing.current) return;
        cancel();
        onSearch(query.trim());
        ref.current?.blur();
      }}
    >
      <Search className="search-symbol" size={18} strokeWidth={2} aria-hidden="true" />
      <input
        ref={ref}
        autoFocus={autoFocus}
        data-library-search=""
        value={query}
        type="search"
        enterKeyHint="search"
        autoComplete="off"
        maxLength={128}
        aria-label={"搜索" + placeholder}
        placeholder={hint}
        onCompositionStart={() => {
          composing.current = true;
          cancel();
        }}
        onCompositionEnd={(e) => {
          composing.current = false;
          update(e.currentTarget.value);
        }}
        onChange={(e) => update(e.target.value)}
      />
      {query && (
        <button
          type="button"
          className="search-clear"
          aria-label="清空搜索"
          onClick={() => {
            update("");
            ref.current?.focus();
          }}
        >
          <X size={17} />
        </button>
      )}
      <button type="submit" className="search-submit" aria-label="搜索">
        <ArrowRight size={18} />
        <Search className="search-mobile" size={18} aria-hidden="true" />
      </button>
    </form>
  );
}
