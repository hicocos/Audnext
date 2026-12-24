import { useEffect, useRef, useState } from "react";
import { Link, useLocation } from "react-router";
import { Popover } from "@base-ui/react/popover";
import { ArrowRight, Bell, Check, ChevronRight, LoaderCircle, MailOpen, SquarePen, X } from "lucide-react";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { FEEDBACK_CATEGORIES, FEEDBACK_STATES, formatShortDateTime } from "@/lib/format";
import type { InAppNotification } from "@/lib/types";
import { useApp } from "@/contexts/AppContext";
import { NoticeDialog, noticeReadEvent, useNotice, ReadThroughButton } from "@/components/personal/Feedback";

interface InboxSummary {
  unread: number;
  items: InAppNotification[];
}

export function NotificationBell() {
  const { key } = useLocation();
  const [expanded, setExpanded] = useState(false);
  const { site, profile } = useApp();
  const { data, loading, error, reload } = useAccountData<InboxSummary>(
    "/me/notifications/summary" + (site?.site_messages ? "?include_messages=true" : ""),
  );
  const { open, opening, detail, close, cancel } = useNotice();
  const unread = data?.unread ?? 0;
  const latest = data?.items.find((item) => !item.read_at);
  const previous = useRef<number | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const [ring, setRing] = useState(false);
  const checkedAt = useRef(0);
  useVisibleRefresh(!detail, () => {
    if (!loading && !opening) reload();
  }, 90_000, { onFocus: true, minInterval: 10_000 });

  useEffect(() => {
    window.addEventListener(noticeReadEvent, reload);
    return () => window.removeEventListener(noticeReadEvent, reload);
  }, [reload]);
  useEffect(() => {
    if (!data) return;
    checkedAt.current = performance.now();
    if (previous.current !== null && unread > previous.current) setRing(true);
    previous.current = unread;
  }, [data, unread]);
  useEffect(() => {
    if (detail) setExpanded(false);
  }, [detail]);
  useEffect(() => {
    setExpanded(false);
    close();
    cancel();
  }, [key]);

  return (
    <>
      <Popover.Root
        open={expanded}
        onOpenChange={(next) => {
          setExpanded(next);
          // A quick reopen can reuse the just-received summary. Read events
          // still invalidate it immediately, even while the popover is open.
          if (next && !loading && (!data || error || performance.now() - checkedAt.current >= 10_000)) reload();
          if (!next && !detail) cancel();
        }}
      >
        <Popover.Trigger
          ref={trigger}
          className="notice-trigger"
          aria-label={unread ? `站内消息，${unread} 条未读` : "站内消息"}
          title="站内消息"
          onPointerDown={() => setRing(true)}
          data-ring={ring || undefined}
        >
          <Bell size={20} aria-hidden="true" onAnimationEnd={() => setRing(false)} />
          <span className="unread-dot" aria-hidden="true" data-empty={!unread || undefined}>
            <span key={unread}>{unread > 99 ? "99+" : unread || ""}</span>
          </span>
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Positioner
            positionMethod="fixed"
            className="liquid-positioner"
            sideOffset={7}
            align="end"
            collisionPadding={10}
          >
            <Popover.Popup className="liquid-popup notice-panel glass-scroll" finalFocus={!detail}>
              <div className="notice-head">
                <Popover.Title>站内消息</Popover.Title>
                {data && <span>{unread ? `${unread} 条未读` : "暂无未读"}</span>}
                {profile?.administrator && site?.site_messages && (
                  <Link
                    to="/admin/messages?compose=1"
                    className="notice-compose"
                    aria-label="新建站内消息"
                    title="新建站内消息"
                  >
                    <SquarePen size={17} />
                  </Link>
                )}
                <Popover.Close aria-label="关闭消息">
                  <X size={17} />
                </Popover.Close>
              </div>
              {error && (
                <button type="button" className="notice-retry" onClick={reload}>
                  消息更新失败，点此重试
                </button>
              )}
              {data?.items.length ? (
                <ol className="notice-list">
                  {data.items.map((row) => (
                    <li key={row.notification_id}>
                      <button
                        type="button"
                        onClick={() => open(row)}
                        disabled={!!opening}
                        aria-busy={opening === row.notification_id || undefined}
                      >
                        <span className="notice-indicator" data-read={row.read_at ? true : undefined}>
                          {row.read_at ? (
                            <Check size={13} aria-label="已读" />
                          ) : (
                            <span className="sr-only">未读</span>
                          )}
                        </span>
                        <span className="min-w-0 flex-1">
                          <strong className="line-clamp-2 [overflow-wrap:anywhere]">
                            {row.kind === "message"
                              ? row.title
                              : (FEEDBACK_CATEGORIES[row.category ?? ""] || "反馈") +
                                " · " + (FEEDBACK_STATES[row.status] || "有更新")}
                          </strong>
                          <time dateTime={row.created_at}>{formatShortDateTime(row.created_at)}</time>
                        </span>
                        {opening === row.notification_id ? (
                          <LoaderCircle size={16} className="animate-spin" />
                        ) : (
                          <ChevronRight size={16} />
                        )}
                      </button>
                    </li>
                  ))}
                </ol>
              ) : (
                !error && (
                  <div className="notice-empty" role="status">
                    <MailOpen size={24} aria-hidden="true" />
                    {loading && !data ? "正在读取消息…" : "暂无消息"}
                  </div>
                )
              )}
              {latest && !error && (
                <ReadThroughButton through={latest.notification_id} disabled={!!opening || loading} />
              )}
              <Link to="/reader/personal?tab=feedback" className="notice-all">
                查看全部消息与反馈
                <ArrowRight size={15} />
              </Link>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
      {detail && (
        <NoticeDialog
          row={detail}
          close={() => {
            close();
            requestAnimationFrame(() => trigger.current?.focus({ preventScroll: true }));
          }}
        />
      )}
    </>
  );
}
