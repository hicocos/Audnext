import { useEffect, useRef, useState } from "react";
import { Search, X } from "lucide-react";

interface AdminSearchProps {
  label: string;
  placeholder: string;
  value: string;
  onSearch: (term: string) => void;
  onSubmit?: (term: string) => void;
}

/** Submit immediately on Enter or clear, and wait for IME composition to finish when typing. */
export function AdminSearch({ label, placeholder, value, onSearch, onSubmit = onSearch }: AdminSearchProps) {
  const field = useRef<HTMLInputElement>(null);
  const [draft, setDraft] = useState(value);
  const composing = useRef(false);
  const submit = useRef(onSearch);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => {
    submit.current = onSearch;
  }, [onSearch]);
  useEffect(() => {
    setDraft(value);
    return () => window.clearTimeout(timer.current);
  }, [value]);

  function search(text: string, immediate = false) {
    window.clearTimeout(timer.current);
    const term = text.trim();
    if (composing.current || term === value) return;
    if (immediate || !term) submit.current(term);
    else timer.current = window.setTimeout(() => submit.current(term), 300);
  }

  return (
    <form
      className="admin-search"
      role="search"
      aria-label={label}
      onSubmit={(event) => {
        event.preventDefault();
        if (composing.current) return;
        window.clearTimeout(timer.current);
        onSubmit(draft.trim());
        field.current?.blur();
      }}
    >
      <button type="submit" aria-label="搜索">
        <Search size={18} />
      </button>
      <input
        ref={field}
        type="search"
        aria-label={label}
        placeholder={placeholder}
        enterKeyHint="search"
        autoComplete="off"
        maxLength={128}
        value={draft}
        onChange={(event) => {
          setDraft(event.currentTarget.value);
          search(event.currentTarget.value);
        }}
        onCompositionStart={() => {
          composing.current = true;
          window.clearTimeout(timer.current);
        }}
        onCompositionEnd={(event) => {
          composing.current = false;
          search(event.currentTarget.value);
        }}
      />
      {draft && (
        <button
          type="button"
          aria-label="清空搜索"
          onClick={() => {
            setDraft("");
            composing.current = false;
            search("", true);
            field.current?.focus();
          }}
        >
          <X size={17} />
        </button>
      )}
    </form>
  );
}
