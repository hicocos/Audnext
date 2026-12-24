import { useState } from "react";
import { useSearchParams } from "react-router";
import { ChevronRight, MailOpen, SquarePen, Trash2, Undo2 } from "lucide-react";
import { MessageComposer } from "@/components/admin/MessageComposer";
import { noticeReadEvent } from "@/components/personal/Feedback";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useArrayPages } from "@/hooks/useArrayPages";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { ApiError, describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";
import { audienceName, messageActionPath, type SentMessage } from "@/lib/messages";
import {
  GlassBadge, GlassButton, GlassCard, GlassModal, GlassSwitch, InfoCallout, RefreshButton, SectionHeader,
} from "@/components/glass";

function MessageDetails({
  row, deleting, close, saved,
}: {
  row: SentMessage;
  deleting: boolean;
  close: () => void;
  saved: (removedId?: string) => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [action, setAction] = useState<"recall" | "remove" | "future" | null>(deleting ? "remove" : null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const remove = action === "remove";
  const active = !row.recalled_at;
  const changeFuture = action === "future";
  const enable = !row.include_future_users;
  const title = changeFuture
    ? enable ? "让新用户接收这条消息？" : "停止发给新用户？"
    : remove ? (active ? "撤回并删除这条消息？" : "删除这条发送记录？") : "撤回这条消息？";

  function cancel() {
    if (busy) return;
    if (!action || deleting) close();
    else {
      setError("");
      setAction(null);
    }
  }

  async function confirm() {
    if (!action || busy) return;
    setBusy(true);
    setError("");
    try {
      if (action === "future") {
        await accountRequest("/admin/messages/" + row.message_id + "/future-users", "PUT", {
          enabled: enable,
          revision: row.future_users_revision,
        });
        notify(enable ? "以后注册的用户也会收到" : "已停止发给新用户", "success");
        saved();
        return;
      }
      await accountRequest(messageActionPath(row, action), "DELETE");
      notify(remove ? (active ? "消息已撤回，发送记录已删除" : "发送记录已删除") : "已撤回站内消息", "success");
      saved(remove ? row.message_id : undefined);
    } catch (e) {
      if (changeFuture && e instanceof ApiError && (e.status === 409 || e.status === 404)) {
        notify("消息或设置已变化，请重新核对", "info");
        saved();
      } else setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open
      title={action ? title : "发送详情"}
      onClose={() => !busy && close()}
      footer={
        <>
          <GlassButton disabled={busy} onClick={cancel}>
            {action ? "取消" : "关闭"}
          </GlassButton>
          {changeFuture ? (
            <GlassButton variant="tinted" loading={busy} onClick={confirm}>
              {enable ? "确认开启" : "确认关闭"}
            </GlassButton>
          ) : action ? (
            <GlassButton variant="danger" loading={busy} onClick={confirm}>
              {remove ? <Trash2 size={16} /> : <Undo2 size={16} />}
              {remove ? (active ? "撤回并删除" : "确认删除") : "确认撤回"}
            </GlassButton>
          ) : (
            <>
              {active && (
                <GlassButton variant="subtle" onClick={() => setAction("recall")}>
                  <Undo2 size={16} />
                  撤回消息
                </GlassButton>
              )}
              <GlassButton variant="ghost" className="remove-records" onClick={() => setAction("remove")}>
                <Trash2 size={16} />
                删除
              </GlassButton>
            </>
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
          {row.new_user_count > 0 && <p>其中 {row.new_user_count} 人在注册时收到</p>}
          {row.recalled_at && <p>已于 {formatShortDateTime(row.recalled_at)} 撤回</p>}
        </div>
        {!action && active && row.audience === "all" && (
          <GlassSwitch
            checked={row.include_future_users}
            label="以后注册的用户也接收"
            description={row.include_future_users ? "关闭后，已收到的消息会保留。" : "仅对开启后注册的新用户生效。"}
            onChange={() => setAction("future")}
          />
        )}
        {changeFuture ? (
          <InfoCallout>
            {enable
              ? "从现在起，新用户注册时会收到这条消息。现有账号不会补发。"
              : "关闭后，新注册的用户不会再收到这条消息。已经发出的消息会保留。"}
          </InfoCallout>
        ) : action ? (
          <InfoCallout tone="warning">
            {remove
              ? active
                ? "将从所有收件箱撤回消息，并删除后台发送记录和正文。删除后无法恢复。"
                : "消息已撤回。将删除后台发送记录和正文，删除后无法恢复。"
              : "消息会从所有收件箱移除，已经看过的内容无法收回。后台保留发送记录。"}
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
  const [current, setCurrent] = useState<{ id: string; deleting?: boolean }>();
  const history = useArrayPages<SentMessage>("/admin/messages", "message_id");
  const detail = history.rows.find((entry) => entry.message_id === current?.id);
  const close = () => {
    if (compose) setParams({}, { replace: true });
    setCurrent(undefined);
  };
  const saved = (removedId?: string) => {
    close();
    if (removedId) history.setRows((rows) => rows.filter((row) => row.message_id !== removedId));
    void history.reload();
    window.dispatchEvent(new CustomEvent(noticeReadEvent, { detail: null }));
  };
  useVisibleRefresh(!compose && !detail && !history.loading && history.rows.length > 0, history.reload, 60_000);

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
            {history.loading ? "正在加载…" : "暂无发送记录"}
          </div>
        )}
        <ul>
          {history.rows.map((row) => (
            <li key={row.message_id} className="record-line border-t border-[var(--glass-border-subtle)]">
              <button
                type="button"
                className="flex min-h-20 items-center gap-2 py-4 pr-1 pl-4 text-left text-sm hover:bg-[var(--glass-bg-hover)] sm:px-5"
                onClick={() => setCurrent({ id: row.message_id })}
              >
                <span className="min-w-0 flex-1 space-y-1.5">
                  <span className="flex flex-wrap items-center gap-2">
                    {row.recalled_at && <GlassBadge>已撤回</GlassBadge>}
                    {row.include_future_users && <GlassBadge tone="accent">新用户也接收</GlassBadge>}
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
              <GlassButton
                className="remove-records"
                variant="ghost"
                size="sm"
                aria-label={"删除发送记录「" + row.title + "」"}
                onClick={() => setCurrent({ id: row.message_id, deleting: true })}
              >
                <Trash2 size={16} />
                删除
              </GlassButton>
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
      {!compose && detail && (
        <MessageDetails key={detail.message_id} row={detail} deleting={!!current?.deleting} close={close} saved={saved} />
      )}
    </div>
  );
}
