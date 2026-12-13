import { useState } from "react";
import { SaveHeart } from "@/components/glass/SaveMark";
import { useActionResult } from "@/hooks/useActionResult";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { GlassButton } from "@/components/glass";
import type { Book, BookDetail } from "@/lib/types";

export function FavoriteButton({
  book,
  compact = false,
  title,
  onChange,
}: {
  book: Book | BookDetail;
  compact?: boolean;
  title?: string;
  onChange?: (saved: boolean) => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [override, setOverride] = useState<{ book: Book; saved: boolean }>();
  const [busy, setBusy] = useState(false);
  const [result, report] = useActionResult();
  const saved =
    override?.book === book ? override.saved : (book.card?.favorite ?? ("favorite" in book && book.favorite));
  const toggle = async () => {
    if (busy) return;
    report();
    setBusy(true);
    try {
      await accountRequest("/me/shelf/" + book.item_id, saved ? "DELETE" : "PUT");
      setOverride({ book, saved: !saved });
      report("success");
      onChange?.(!saved);
      notify(saved ? "已取消收藏" : "已加入收藏", "success");
    } catch (e) {
      report("error");
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const label = saved ? "取消收藏" : "收藏";
  return (
    <GlassButton
      size={compact ? "icon" : "md"}
      title={label}
      aria-label={title ? label + "《" + title + "》" : saved && !compact ? "已收藏，取消收藏" : label}
      aria-pressed={saved}
      data-saved={saved || undefined}
      variant={title ? "ghost" : "glass"}
      loading={busy}
      result={result === "error" ? result : undefined}
      errorLabel="重试"
      onClick={toggle}
      className="favorite-action"
    >
      <SaveHeart saved={saved} changed={result === "success"} />
      {!compact && (
        <span className="save-label" data-saved={saved || undefined} aria-hidden="true">
          <span>收藏</span>
          <span>已收藏</span>
        </span>
      )}
    </GlassButton>
  );
}
