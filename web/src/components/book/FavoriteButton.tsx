import { useCallback, useEffect, useRef, useState, type MouseEvent } from "react";
import { SaveHeart } from "@/components/glass/SaveMark";
import { useActionResult } from "@/hooks/useActionResult";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError, identityScope } from "@/lib/api";
import { GlassButton } from "@/components/glass";
import { announceTrackFavorite } from "@/hooks/useTrackFavorites";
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
  const [override, setOverride] = useState<{ book: Book; saved: boolean }>();
  const saved =
    override?.book === book ? override.saved : (book.card?.favorite ?? ("favorite" in book && book.favorite));
  return (
    <FavoriteAction
      key={book.item_id}
      path={"/me/shelf/" + book.item_id}
      kind="专辑"
      compact={compact}
      title={title}
      saved={saved}
      onChange={(value) => {
        setOverride({ book, saved: value });
        onChange?.(value);
      }}
    />
  );
}

export function TrackFavoriteButton({
  itemId,
  version,
  trackId,
  title,
  saved,
}: {
  itemId: string;
  version: string;
  trackId: string;
  title?: string;
  saved: boolean;
}) {
  const { identity } = useApp();
  return (
    <FavoriteAction
      key={trackId}
      path={"/me/track-favorites/" + itemId + "/" + trackId}
      kind="音频"
      compact
      title={title}
      saved={saved}
      onChange={(value) => {
        if (identity) announceTrackFavorite(identityScope(identity), { itemId, version, trackId, saved: value });
      }}
    />
  );
}

function FavoriteAction({
  path,
  kind,
  compact,
  title,
  saved,
  onChange,
}: {
  path: string;
  kind: "专辑" | "音频";
  compact: boolean;
  title?: string;
  saved: boolean;
  onChange: (saved: boolean) => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [busy, setBusy] = useState(false);
  const dismissRetry = useRef<(() => void) | undefined>(undefined);
  const [result, report] = useActionResult();
  const finishRetry = useCallback(() => {
    dismissRetry.current?.();
    dismissRetry.current = undefined;
  }, []);
  useEffect(() => finishRetry, [path, saved, finishRetry]);

  const toggle = async (event: MouseEvent<HTMLButtonElement>) => {
    if (busy) return;
    const trigger = event.currentTarget;
    report();
    setBusy(true);
    try {
      await accountRequest(path, saved ? "DELETE" : "PUT");
      // Close the interactive toast first so its paused timer cannot be
      // inherited by the non-interactive confirmation on touch devices.
      finishRetry();
      report("success");
      onChange(!saved);
      notify(saved ? "已取消" + kind + "收藏" : "已收藏" + kind, "success");
    } catch (e) {
      finishRetry();
      report("error");
      const temporary =
        e instanceof TypeError ||
        (e instanceof DOMException && e.name === "TimeoutError") ||
        (e instanceof ApiError && e.status >= 500 && !e.retryAfter && e.code !== "SITE_MAINTENANCE");
      if (temporary) {
        // Both PUT/DELETE pairs are repeatable. Re-enter through the original
        // button so its current busy state and target identity still apply.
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
  const label = (saved ? "取消收藏" : "收藏") + kind;
  return (
    <GlassButton
      size={compact ? "icon" : "md"}
      title={label}
      aria-label={title ? label + "《" + title + "》" : label}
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
