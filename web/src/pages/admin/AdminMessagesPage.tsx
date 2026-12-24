import { useState } from "react";
import { useSearchParams } from "react-router";
import { ChevronRight, MailOpen, SquarePen, Undo2 } from "lucide-react";
import { MessageComposer } from "@/components/admin/MessageComposer";
import { noticeReadEvent } from "@/components/personal/Feedback";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useArrayPages } from "@/hooks/useArrayPages";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";
import { audienceName, type SentMessage } from "@/lib/messages";
import {
  GlassBadge, GlassButton, GlassCard, GlassModal, InfoCallout, RefreshButton, SectionHeader,
} from "@/components/glass";

function MessageDetails({ row, close, saved }: { row: SentMessage; close: () => void; saved: () => void }) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function recall() {
    if (!confirm || busy) return;
    setBusy(true);
    setError("");
    try {
      await accountRequest("/admin/messages/" + row.message_id, "DELETE");
      notify("已撤回站内消息", "success");
      saved();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open
      title={confirm ? "撤回这条消息？" : "发送详情"}
      onClose={() => !busy && close()}
      footer={
        <>
          <GlassButton disabled={busy} onClick={() => confirm ? setConfirm(false) : close()}>
            {confirm ? "取消" : "关闭"}
          </GlassButton>
          {!row.recalled_at && (
            <GlassButton variant={confirm ? "danger" : "subtle"} loading={busy} onClick={confirm ? recall : () => setConfirm(true)}>
              <Undo2 size={16} />
              {confirm ? "确认撤回" : "撤回消息"}
            </GlassButton>
          )}
        </>
      }
    >
      <article className="space-y-3 text-sm leading-relaxed [overflow-wrap:anywhere]">
        <h3 className="text-lg font-semibold">{row.title}</h3>
        <div className="space-y-1 text-xs text-[var(--ink-muted)]">
          <p>{row.sender} · {formatShortDateTime(row.created_at)}</p>
          <p>{audienceName(row.audience, row.targets)}</p>
          <p>已发送 {row.recipient_count} 人 · 已读 {row.read_count} 人</p>
          {row.recalled_at && <p>已于 {formatShortDateTime(row.recalled_at)} 撤回</p>}
        </div>
        {confirm ? (
          <InfoCallout tone="warning">
            消息会从所有收件箱移除，已经看过的内容无法收回。后台保留发送记录。
          </InfoCallout>
        ) : (
          <p className="select-text border-t border-[var(--glass-border-subtle)] pt-3 leading-7 whitespace-pre-wrap">
            {row.body}
          </p>
        )}
        {error && <InfoCallout tone="warning">{error}</InfoCallout>}
      </article>
    </GlassModal>
  );
}

export function AdminMessagesPage() {
  const [params, setParams] = useSearchParams();
  const compose = params.get("compose") === "1";
  const [current, setCurrent] = useState<string>();
  const history = useArrayPages<SentMessage>("/admin/messages", "message_id");
  const detail = history.rows.find((entry) => entry.message_id === current);
  const close = () => {
    if (compose) setParams({}, { replace: true });
    setCurrent(undefined);
  };
  const saved = () => {
    close();
    void history.reload();
    window.dispatchEvent(new CustomEvent(noticeReadEvent, { detail: null }));
  };
  useVisibleRefresh(!compose && !history.loading && history.rows.some((row) => !row.recalled_at), history.reload, 60_000);

  return (
    <div className="space-y-5">
      <SectionHeader
        title="站内消息"
        actions={
          <GlassButton variant="tinted" onClick={() => setParams({ compose: "1" }, { replace: true })}>
            <SquarePen size={17} />
            新建消息
          </GlassButton>
        }
      />
      <GlassCard padding="none">
        <header className="flex items-center justify-between gap-2 px-4 py-2 sm:px-5">
          <h2 className="font-semibold">发送记录</h2>
          <RefreshButton variant="ghost" size="sm" loading={history.loading} failed={!!history.error} onClick={history.reload}>
            刷新
          </RefreshButton>
        </header>
        {history.error && <InfoCallout tone="warning">{history.error}</InfoCallout>}
        {!history.rows.length && !history.error && (
          <div role="status" className="flex flex-col items-center gap-3 px-5 py-14 text-sm text-[var(--ink-muted)]">
            <MailOpen size={32} aria-hidden="true" />
            {history.loading ? "正在加载…" : "还没有发送过站内消息"}
          </div>
        )}
        <ul>
          {history.rows.map((row) => (
            <li key={row.message_id} className="border-t border-[var(--glass-border-subtle)]">
              <button
                type="button"
                className="flex min-h-20 w-full items-center gap-3 px-4 py-4 text-left text-sm hover:bg-[var(--glass-bg-hover)] sm:px-5"
                onClick={() => setCurrent(row.message_id)}
              >
                <span className="min-w-0 flex-1 space-y-1.5">
                  <span className="flex flex-wrap items-center gap-2">
                    {row.recalled_at && <GlassBadge>已撤回</GlassBadge>}
                    <strong className="line-clamp-2 font-semibold [overflow-wrap:anywhere]">{row.title}</strong>
                  </span>
                  <span className="block truncate text-xs text-[var(--ink-secondary)]">
                    {audienceName(row.audience, row.targets)}
                  </span>
                  <span className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-[var(--ink-muted)] tabular-nums">
                    <span>已读 {row.read_count} / {row.recipient_count} 人</span>
                    <time dateTime={row.created_at}>{formatShortDateTime(row.created_at)}</time>
                  </span>
                </span>
                <ChevronRight size={17} className="shrink-0 text-[var(--ink-muted)]" />
              </button>
            </li>
          ))}
        </ul>
        {history.more && (
          <GlassButton variant="ghost" className="w-full" loading={history.loading} onClick={history.next}>
            更多发送记录
          </GlassButton>
        )}
      </GlassCard>
      {compose && <MessageComposer close={close} sent={saved} />}
      {!compose && detail && <MessageDetails key={detail.message_id} row={detail} close={close} saved={saved} />}
    </div>
  );
}
