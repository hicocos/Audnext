import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { ArrowRight, CheckCheck } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { FEEDBACK_CATEGORIES, FEEDBACK_STATES, formatShortDateTime } from "@/lib/format";
import type { FeedbackRecord, InAppNotification, SiteMessage } from "@/lib/types";
import { GlassBadge, GlassButton, GlassModal } from "@/components/glass";

export const noticeReadEvent = "audnext:notice-read";

export function ReadThroughButton({ through, disabled }: { through: string; disabled?: boolean }) {
  const { accountRequest, site } = useApp();
  const { notify } = useToast();
  const [busy, setBusy] = useState(false);
  async function mark() {
    if (busy) return;
    setBusy(true);
    try {
      const result = await accountRequest<{ updated: number }>(
        "/me/notifications/" + through + "/read-through" + (site?.site_messages ? "?include_messages=true" : ""),
        "PUT",
      );
      window.dispatchEvent(new CustomEvent(noticeReadEvent, { detail: null }));
      notify(result.updated ? "已将 " + result.updated + " 条消息标为已读" : "没有待标记的消息", "success");
    } catch (reason) {
      notify(describeError(reason), "error");
    } finally {
      setBusy(false);
    }
  }
  return (
    <GlassButton
      variant="ghost"
      size="sm"
      onClick={mark}
      loading={busy}
      disabled={disabled}
      aria-label="全部标为已读"
      className="notice-mark"
    >
      <CheckCheck size={16} />
      全部标为已读
    </GlassButton>
  );
}

// The bell and the full inbox use the same path. Never mark a notification
// as read if the user could not actually load the response.
export function useNotice() {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [opening, setOpening] = useState("");
  const [detail, setDetail] = useState<FeedbackRecord | SiteMessage>();
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  const cancel = () => {
    request.current?.abort();
    request.current = null;
    setOpening("");
  };
  const open = async (notice: InAppNotification) => {
    if (request.current) return;
    const controller = new AbortController();
    request.current = controller;
    setOpening(notice.notification_id);
    try {
      const row = await accountRequest<FeedbackRecord | SiteMessage>(
        notice.kind === "message"
          ? "/me/messages/" + notice.notification_id
          : "/me/feedback/" + notice.feedback_id,
        "GET",
        undefined,
        undefined,
        controller.signal,
      );
      if (controller.signal.aborted) return;
      setDetail(row);
      if (!notice.read_at) {
        await accountRequest("/me/notifications/" + notice.notification_id + "/read", "PUT");
        window.dispatchEvent(new CustomEvent(noticeReadEvent, { detail: notice.notification_id }));
      }
    } catch (e) {
      if (controller.signal.aborted) return;
      if (notice.kind === "message" && e instanceof ApiError && e.status === 404) {
        setDetail(undefined);
        window.dispatchEvent(new CustomEvent(noticeReadEvent, { detail: null }));
        notify("消息已撤回或删除", "info");
      } else notify(describeError(e), "error");
    } finally {
      if (request.current === controller) {
        request.current = null;
        setOpening("");
      }
    }
  };
  return { opening, open, detail, cancel, close: () => setDetail(undefined) };
}

export function NoticeDialog({ row, close }: { row: FeedbackRecord | SiteMessage; close: () => void }) {
  const message = "message_id" in row;
  return (
    <GlassModal open title={message ? "站内消息" : "反馈详情"} onClose={close}>
      {message ? (
        <article className="space-y-3 [overflow-wrap:anywhere]">
          <h3 className="text-lg font-semibold">{row.title}</h3>
          <time className="block text-xs text-[var(--ink-muted)]" dateTime={row.created_at}>
            站点管理员 · {formatShortDateTime(row.created_at)}
          </time>
          <p className="select-text text-sm leading-7 whitespace-pre-wrap">{row.body}</p>
        </article>
      ) : (
        <Feedback row={row} />
      )}
    </GlassModal>
  );
}

export function Feedback({ row }: { row: FeedbackRecord }) {
  return (
    <div className="space-y-2.5 text-sm leading-relaxed">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium">{FEEDBACK_CATEGORIES[row.category] || row.category}</span>
        <GlassBadge
          tone={row.status === "resolved" ? "success" : row.status === "working" ? "accent" : "neutral"}
        >
          {FEEDBACK_STATES[row.status] || row.status}
        </GlassBadge>
      </div>
      <p className="whitespace-pre-wrap">{row.message}</p>
      {row.reply && (
        <div className="rounded-xl bg-[var(--accent-soft)] p-3.5">
          <h3 className="mb-1 text-[.8125rem] font-semibold text-[var(--accent-strong)]">管理员回复</h3>
          <p className="whitespace-pre-wrap">{row.reply}</p>
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <time className="text-xs tabular-nums text-[var(--ink-muted)]">
          {formatShortDateTime(row.created_at)} 提交
        </time>
        {row.item_id && (
          <Link className="text-link" to={"/reader/book/" + row.item_id}>
            查看书目
            <ArrowRight size={14} />
          </Link>
        )}
      </div>
      <details className="text-xs text-[var(--ink-muted)]">
        <summary>反馈编号</summary>
        <code className="mt-1 block select-all">{row.feedback_id}</code>
      </details>
    </div>
  );
}
