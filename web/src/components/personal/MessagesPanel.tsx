import { RemoveRecords } from "@/components/RemoveRecords";
import { useApp } from "@/contexts/AppContext";
import { RefreshButton } from "@/components/glass";
import { useEffect, useState } from "react";
import { Bell, ChevronRight } from "lucide-react";
import { FEEDBACK_STATES, formatShortDateTime } from "@/lib/format";
import type { FeedbackRecord, InAppNotification } from "@/lib/types";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { useArrayPages } from "@/hooks/useArrayPages";
import { FeedbackComposer } from "@/components/FeedbackModal";
import { LoadError } from "@/components/ReaderState";
import { GlassBadge, GlassButton, GlassCard } from "@/components/glass";

import { Feedback, NoticeDialog, useNotice, noticeReadEvent, ReadThroughButton } from "./Feedback";

export function MessagesPanel() {
  const { accountRequest, site } = useApp();
  const messages = !!site?.site_messages;
  const refreshNotices = () => window.dispatchEvent(new CustomEvent(noticeReadEvent, { detail: null }));
  const [unreadOnly, setUnreadOnly] = useState(false);
  const inbox = useArrayPages<InAppNotification>(
    "/me/notifications?recent=true" + (messages ? "&include_messages=true" : "") + (unreadOnly ? "&unread=true" : ""),
    "notification_id",
  );
  const feed = useArrayPages<FeedbackRecord>("/me/feedback?recent=true", "feedback_id");
  const { opening, open, detail, close } = useNotice();
  const { setRows, reload: reloadInbox } = inbox;
  useVisibleRefresh(messages && !opening && !detail, () => {
    if (!inbox.loading) void reloadInbox();
  }, 90_000, { onFocus: true, minInterval: 10_000 });
  useEffect(() => {
    const mark = (event: Event) => {
      const id = (event as CustomEvent<string | null>).detail;
      if (!id || unreadOnly) {
        void reloadInbox();
        return;
      }
      const read_at = new Date().toISOString();
      setRows((rows) => rows.map((row) => (row.notification_id === id ? { ...row, read_at } : row)));
    };
    window.addEventListener(noticeReadEvent, mark);
    return () => window.removeEventListener(noticeReadEvent, mark);
  }, [setRows, unreadOnly, reloadInbox]);
  useEffect(() => {
    if (detail && "feedback_id" in detail) {
      feed.setRows((rows) => rows.map((row) => (row.feedback_id === detail.feedback_id ? detail : row)));
    }
  }, [detail, feed.setRows]);
  return (
    <>
      <GlassCard className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="flex items-center gap-2">
            <Bell size={18} className="text-[var(--accent)]" />
            站内消息
          </h2>
          <div className="flex flex-wrap items-center gap-1">
            {inbox.rows.length > 0 && (
              <RemoveRecords
                label={unreadOnly ? "清理未读消息" : "清理站内消息"}
                text="清理"
                title={unreadOnly ? "清理未读消息" : "清理站内消息"}
                disabled={inbox.loading || !!opening}
                cleanup={{ path: "/me/notifications/cleanup", scope: { unread: unreadOnly, ...(messages ? { include_messages: true } : {}) } }}
                onRemoved={refreshNotices}
              >
                {unreadOnly ? "删除全部未读消息。" : "删除全部已读和未读消息。"}
                含未展开的消息，保留反馈和回复。
              </RemoveRecords>
            )}
            <RefreshButton
              failed={!!inbox.error}
              variant="ghost"
              size="sm"
              onClick={inbox.reload}
              loading={inbox.loading}
            >
              刷新
            </RefreshButton>
          </div>
        </div>
        {(unreadOnly || inbox.more || inbox.rows.some((row) => !row.read_at)) && (
          <div className="flex flex-wrap items-center justify-between gap-1">
            <GlassButton
              size="sm"
              aria-pressed={unreadOnly}
              variant={unreadOnly ? "tinted" : "subtle"}
              onClick={() => setUnreadOnly(!unreadOnly)}
            >
              只看未读
            </GlassButton>
            {inbox.rows.length > 0 && (
              <ReadThroughButton
                through={inbox.rows[0].notification_id}
                disabled={inbox.loading || !!opening}
              />
            )}
          </div>
        )}
        {inbox.error && <LoadError message={inbox.error} retry={inbox.reload} />}
        {!inbox.rows.length && !inbox.error && (
          <p role="status" className="text-sm text-[var(--ink-muted)]">
            {inbox.loading
              ? "正在加载…"
              : unreadOnly
                ? "暂无未读消息"
                : "暂无消息"}
          </p>
        )}
        <ul className="divide-y divide-[var(--glass-border-subtle)]">
          {inbox.rows.map((row) => (
            <li className="record-line" key={row.notification_id}>
              <button
                type="button"
                className="flex w-full flex-wrap items-center gap-2 py-3 text-left text-sm hover:text-[var(--accent)]"
                disabled={!!opening}
                onClick={() => open(row)}
              >
                {!row.read_at && <GlassBadge tone="accent">未读</GlassBadge>}
                <span className="line-clamp-2 min-w-28 flex-1 [overflow-wrap:anywhere]">
                  {row.kind === "message" ? row.title : "反馈" + (FEEDBACK_STATES[row.status] || "有更新")}
                </span>
                <time className="text-xs tabular-nums text-[var(--ink-muted)]">
                  {formatShortDateTime(row.created_at)}
                </time>
                <ChevronRight size={16} />
              </button>
              <RemoveRecords
                title="删除站内消息"
                label={"删除消息 " + formatShortDateTime(row.created_at)}
                disabled={inbox.loading || !!opening}
                remove={() => accountRequest("/me/notifications/" + row.notification_id, "DELETE")}
                onRemoved={refreshNotices}
              >
                {row.kind === "message"
                  ? "从收件箱删除「" + row.title + "」？删除后无法恢复。"
                  : "删除 " + formatShortDateTime(row.created_at) + " 的这条消息？仍可在「我的反馈」查看回复。"}
              </RemoveRecords>
            </li>
          ))}
        </ul>
        {inbox.more && (
          <GlassButton size="sm" loading={inbox.loading} onClick={inbox.next}>
            更多消息
          </GlassButton>
        )}
      </GlassCard>
      <GlassCard className="space-y-4">
        <h2>意见反馈</h2>
        <FeedbackComposer
          onSent={(row) =>
            feed.setRows((prev) => [row, ...prev.filter((i) => i.feedback_id !== row.feedback_id)])
          }
        />
      </GlassCard>
      <GlassCard className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2>我的反馈</h2>
          <RefreshButton
            failed={!!feed.error}
            variant="ghost"
            size="sm"
            onClick={feed.reload}
            loading={feed.loading}
          >
            刷新
          </RefreshButton>
        </div>
        {feed.error && <LoadError message={feed.error} retry={feed.reload} />}
        {!feed.rows.length && !feed.error && (
          <p role="status" className="text-sm text-[var(--ink-muted)]">
            {feed.loading ? "正在加载…" : "暂无反馈"}
          </p>
        )}
        <ol className="divide-y divide-[var(--glass-border-subtle)]">
          {feed.rows.map((row) => (
            <li key={row.feedback_id} className="py-4 first:pt-0 last:pb-0">
              <Feedback row={row} />
              <div className="flex justify-end">
                <RemoveRecords
                  title="删除反馈记录"
                  label={"删除我的反馈 " + formatShortDateTime(row.created_at)}
                  text="删除"
                  disabled={feed.loading}
                  remove={() =>
                    accountRequest("/me/feedback/" + row.feedback_id + "?revision=" + row.revision, "DELETE")
                  }
                  onRemoved={() => {
                    if (feed.rows.length === 1) void feed.reload();
                    else feed.setRows((rows) => rows.filter((item) => item.feedback_id !== row.feedback_id));
                  }}
                >
                  <p className="mb-2 line-clamp-2 font-semibold">{row.message}</p>
                  移除这条反馈？后台仍可处理，更新后会重新显示。站内消息保留。
                </RemoveRecords>
              </div>
            </li>
          ))}
        </ol>
        {feed.more && (
          <GlassButton size="sm" loading={feed.loading} onClick={feed.next}>
            更多反馈
          </GlassButton>
        )}
      </GlassCard>
      {detail && <NoticeDialog row={detail} close={close} />}
    </>
  );
}
