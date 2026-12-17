import { useCallback, useEffect, useRef, useState, type MouseEvent } from "react";
import { SaveHeart } from "@/components/glass/SaveMark";
import { useActionResult } from "@/hooks/useActionResult";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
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
  const dismissRetry = useRef<(() => void) | undefined>(undefined);
  const [result, report] = useActionResult();
  const saved =
    override?.book === book ? override.saved : (book.card?.favorite ?? ("favorite" in book && book.favorite));
  const finishRetry = useCallback(() => {
    dismissRetry.current?.();
    dismissRetry.current = undefined;
  }, []);
  useEffect(() => finishRetry, [book.item_id, saved, finishRetry]);

  const toggle = async (event: MouseEvent<HTMLButtonElement>) => {
    if (busy) return;
    const trigger = event.currentTarget;
    report();
    setBusy(true);
    try {
      await accountRequest("/me/shelf/" + book.item_id, saved ? "DELETE" : "PUT");
      // Close the interactive toast first so its paused timer cannot be
      // inherited by the non-interactive confirmation on touch devices.
      finishRetry();
      setOverride({ book, saved: !saved });
      report("success");
      onChange?.(!saved);
      notify(saved ? "已取消收藏" : "已加入收藏", "success");
    } catch (e) {
      finishRetry();
      report("error");
      const temporary =
        e instanceof TypeError ||
        (e instanceof DOMException && e.name === "TimeoutError") ||
        (e instanceof ApiError && e.status >= 500 && !e.retryAfter && e.code !== "SITE_MAINTENANCE");
      if (temporary) {
        // The shelf PUT/DELETE is repeatable. Re-enter through the original
        // button so its current busy state and book identity still apply.
        if (trigger.isConnected && trigger.getAttribute("aria-pressed") === String(saved)) {
          dismissRetry.current = notify(saved ? "取消收藏失败" : "收藏失败", "error", (keyboard) => {
            if (keyboard) trigger.focus({ preventScroll: true });
            trigger.click();
          });
        }
      } else notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const label = saved ? "取消收藏" : "收藏";
  return (
    <GlassButton
      key={book.item_id}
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
