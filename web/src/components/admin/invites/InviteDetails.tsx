import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { Ban, ChevronRight } from "lucide-react";
import { CopyButton, GlassBadge, GlassButton, GlassModal, InfoCallout } from "@/components/glass";
import { RemoveRecords } from "@/components/RemoveRecords";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { formatShortDateTime, inviteDisplay } from "@/lib/format";
import { accessName, batchPath, inviteLink, readCodes, serviceDays } from "@/lib/invitations";
import type { Invite, InviteBatch, InviteStatus } from "@/lib/types";
import { CopyInvites, ManualCopy } from "./CopyInvites";
import { RedemptionLog } from "./RedemptionLog";

interface Props {
  batch: InviteBatch;
  onClose: () => void;
  onRemoved: () => void;
  onResume: () => void;
  reload: () => void;
}

const filters = [
  ["", "全部"],
  ["active", "可用"],
  ["used", "已使用"],
  ["revoked", "已撤销"],
] as const;

export function InviteDetails({ batch, onClose, onResume, onRemoved, reload }: Props) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [selected, setSelected] = useState(new Set<number>());
  const [filter, setFilter] = useState<InviteStatus | "">("");
  const [trail, setTrail] = useState<number[]>([]);
  const [rows, setRows] = useState<Invite[]>([]);
  const [next, setNext] = useState<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const [manual, setManual] = useState("");
  const [confirm, setConfirm] = useState<Invite | "all">();
  const [revoking, setRevoking] = useState(false);
  const [revokeError, setRevokeError] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const after = trail.at(-1) ?? 0;
  const multiple = batch.generated > 1;
  const single = multiple ? undefined : rows[0];

  function pageTo(nextTrail: number[]) {
    setTrail(nextTrail);
    list.current?.closest(".glass-scroll")?.scrollTo(0, 0);
  }

  function afterRemoval() {
    if (batch.active + batch.used + batch.revoked === 1) return onRemoved();
    if (rows.length === 1 && next === null) {
      if (trail.length) setTrail(trail.slice(0, -1));
      else setFilter("");
    }
    refresh();
  }

  function refresh() {
    setSelected(new Set());
    setRevision((n) => n + 1);
    reload();
  }

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError("");

    readCodes(accountRequest, batch.batch_id, after, filter, controller.signal).then(
      (page) => {
        if (controller.signal.aborted) return;
        setRows(page.items);
        setNext(page.next_after);
        setLoading(false);
      },
      (reason) => {
        if (controller.signal.aborted) return;
        setLoading(false);
        setRows([]);
        setNext(null);
        setError(describeError(reason));
      },
    );
    return () => controller.abort();
  }, [accountRequest, after, batch.batch_id, filter, revision]);

  function toggle(position: number) {
    setSelected((previous) => {
      const updated = new Set(previous);
      if (updated.has(position)) updated.delete(position);
      else updated.add(position);
      return updated;
    });
  }

  async function revoke() {
    if (!confirm || revoking) return;
    setRevoking(true);
    setRevokeError("");
    try {
      if (confirm === "all") {
        const { revoked } = await accountRequest<{ revoked: number }>(
          batchPath(batch.batch_id) + "/revoke",
          "POST",
        );
        notify("已撤销 " + revoked + " 个邀请码", "success");
      } else {
        await accountRequest("/admin/invites/" + confirm.invite_id + "/revoke", "POST");
        notify("邀请码已撤销", "success");
      }
      setConfirm(undefined);
      if (confirm === "all" || !multiple) {
        reload();
        onClose();
      } else {
        setTrail([]);
        refresh();
      }
    } catch (reason) {
      setRevokeError(describeError(reason));
      refresh();
    } finally {
      setRevoking(false);
    }
  }

  function removeButton(entry: Invite) {
    if (batch.pending) return null;
    const active = entry.status === "active";
    return (
      <RemoveRecords
        label={"删除第 " + entry.position + " 个邀请码记录"}
        title="删除邀请记录"
        text={active && entry.code && multiple ? undefined : "删除"}
        remove={() =>
          accountRequest("/admin/invites/" + entry.invite_id + (active ? "?revoke=true" : ""), "DELETE")
        }
        onRemoved={afterRemoval}
      >
        删除{multiple ? "第 " + entry.position + " 个邀请码" : "这个邀请码"}的记录？
        {active && <strong className="block text-[var(--danger)]">该邀请码和链接会立即失效。</strong>}
        {entry.username ? "「" + entry.username + "」的" : "已注册账号的"}
        服务期限和权限均保留。删除后无法恢复。
      </RemoveRecords>
    );
  }

  const canCopy = multiple ? batch.active > 0 : !!single?.code;
  const available = multiple ? batch.active > 0 || batch.pending : single?.status === "active";
  return (
    <>
      <GlassModal
        open
        title={batch.note || (multiple ? "邀请码" : "邀请码详情")}
        subtitle={accessName(batch) + " · " + serviceDays(batch.membership_days)}
        size={multiple ? "md" : "sm"}
        className={multiple ? "invite-details invite-many" : "invite-details"}
        onClose={onClose}
        footer={
          canCopy && (
            <div className="invite-copy-bar">
              {selected.size > 0 && (
                <div className="invite-selection">
                  已选 {selected.size} 个
                  <button type="button" onClick={() => setSelected(new Set())}>
                    取消选择
                  </button>
                </div>
              )}
              <CopyInvites
                batch={batch.batch_id}
                multiple={multiple}
                selected={selected}
                onChange={refresh}
              />
            </div>
          )
        }
      >
        <div ref={list} className="space-y-3">
          {batch.pending && batch.mine && (
            <GlassButton variant="tinted" onClick={onResume}>
              继续生成 · 已完成 {batch.generated}/{batch.quantity}
            </GlassButton>
          )}
          {multiple && (
            <div className="invite-filters" role="group" aria-label="按邀请码状态筛选">
              {filters.map(([id, name]) => (
                <button
                  type="button"
                  key={id}
                  aria-pressed={filter === id}
                  onClick={() => {
                    if (filter === id) return;
                    setSelected(new Set());
                    setFilter(id);
                    setTrail([]);
                  }}
                >
                  {name}
                </button>
              ))}
            </div>
          )}
          {loading && (
            <span role="status" className="sr-only">
              正在更新邀请码
            </span>
          )}
          {error && (
            <InfoCallout tone="warning">
              {error}{" "}
              <button type="button" className="underline" onClick={refresh}>
                重新加载
              </button>
            </InfoCallout>
          )}
          {!loading && !error && !rows.length && <p className="invite-empty">暂无符合条件的邀请码</p>}
          {single?.code && (
            <div className="invite-single">
              <code className="ticket-code">{inviteDisplay(single.code)}</code>
              {typeof navigator.share === "function" && (
                <CopyButton
                  size="sm"
                  variant="ghost"
                  value={inviteLink(single.code, window.location.origin)}
                  share={{ title: "邀请注册" }}
                >
                  分享
                </CopyButton>
              )}
            </div>
          )}
          <ul className="invite-code-list" aria-busy={loading} inert={loading}>
            {rows.map((entry) =>
              !multiple && entry.code ? null : (
                <li key={entry.invite_id} data-state={entry.status}>
                  {entry.code && multiple && (
                    <>
                      <label className="invite-select">
                        <input
                          type="checkbox"
                          checked={selected.has(entry.position)}
                          onChange={() => toggle(entry.position)}
                          aria-label={"选择第 " + entry.position + " 个邀请码"}
                        />
                        <code className="ticket-code">{inviteDisplay(entry.code)}</code>
                      </label>
                      <div className="invite-line-actions">
                        <CopyButton
                          variant="ghost"
                          size="icon"
                          aria-label={"复制第 " + entry.position + " 个邀请码"}
                          title="复制邀请码"
                          value={entry.code}
                          onManual={setManual}
                        />
                        <CopyButton
                          variant="ghost"
                          size="icon"
                          kind="link"
                          aria-label={"复制第 " + entry.position + " 条链接"}
                          title="复制链接"
                          value={inviteLink(entry.code, window.location.origin)}
                          onManual={setManual}
                        />
                        <GlassButton
                          size="icon"
                          variant="ghost"
                          className="invite-revoke"
                          aria-label={"撤销第 " + entry.position + " 个邀请码"}
                          title="撤销邀请码"
                          onClick={() => {
                            setConfirm(entry);
                            setRevokeError("");
                          }}
                        >
                          <Ban size={16} aria-hidden="true" />
                        </GlassButton>
                        {removeButton(entry)}
                      </div>
                    </>
                  )}
                  {!entry.code && (
                    <>
                      <div className="flex min-w-0 flex-wrap items-center gap-2">
                        {multiple && (
                          <span className="text-sm text-[var(--ink-muted)]">#{entry.position}</span>
                        )}
                        <GlassBadge tone={entry.status === "used" ? "accent" : "neutral"}>
                          {entry.status === "active" ? "可用" : entry.status === "used" ? "已使用" : "已撤销"}
                        </GlassBadge>
                        {entry.status === "active" && <span className="text-xs">原码无法重新读取</span>}
                        {entry.username && (
                          <Link
                            className="invite-member"
                            to={"/admin/users?q=" + encodeURIComponent(entry.username)}
                          >
                            {entry.username}
                            <ChevronRight size={14} />
                          </Link>
                        )}
                      </div>
                      {entry.redeemed_at && (
                        <span className="text-xs text-[var(--ink-muted)]">
                          {formatShortDateTime(entry.redeemed_at)}
                        </span>
                      )}
                      {removeButton(entry)}
                      {multiple && entry.status === "active" && (
                        <GlassButton
                          variant="ghost"
                          size="sm"
                          className="invite-revoke"
                          onClick={() => {
                            setConfirm(entry);
                            setRevokeError("");
                          }}
                        >
                          撤销
                        </GlassButton>
                      )}
                    </>
                  )}
                </li>
              ),
            )}
          </ul>
          {single && single.max_uses > 1 && single.uses > 0 && <RedemptionLog invite={single} />}
          {(next !== null || trail.length > 0) && (
            <div className="invite-pagination">
              {trail.length > 0 && (
                <GlassButton size="sm" disabled={loading} onClick={() => pageTo(trail.slice(0, -1))}>
                  上一页
                </GlassButton>
              )}
              <span>第 {trail.length + 1} 页</span>
              {next !== null && (
                <GlassButton size="sm" disabled={loading} onClick={() => pageTo([...trail, next])}>
                  下一页
                </GlassButton>
              )}
            </div>
          )}
          {available && (
            <div className="invite-end">
              <GlassButton
                variant="ghost"
                size="sm"
                className="invite-revoke"
                onClick={() => {
                  setRevokeError("");
                  setConfirm(multiple ? "all" : single);
                }}
              >
                <Ban size={15} />
                {multiple ? "撤销本批可用码" : "撤销邀请码"}
              </GlassButton>
              {single?.code && removeButton(single)}
            </div>
          )}
        </div>
      </GlassModal>
      <ManualCopy manual={manual} onClose={() => setManual("")} />
      <GlassModal
        open={!!confirm}
        onClose={() => {
          if (!revoking) setConfirm(undefined);
        }}
        size="sm"
        title={confirm === "all" ? "撤销本批可用码？" : "撤销邀请码？"}
        footer={
          <>
            <GlassButton variant="ghost" disabled={revoking} onClick={() => setConfirm(undefined)}>
              取消
            </GlassButton>
            <GlassButton variant="danger" loading={revoking} pendingLabel="撤销中" onClick={revoke}>
              确认撤销
            </GlassButton>
          </>
        }
      >
        <p className="text-sm leading-6">
          {confirm === "all"
            ? "本批所有未使用的邀请码和链接将立即失效。"
            : "此邀请码和对应的链接将立即失效。"}
          {confirm === "all" && batch.pending && "未完成的生成任务也会结束。"}
          已注册账号不受影响。
        </p>
        {revokeError && (
          <p role="alert" className="mt-2 text-sm text-[var(--danger)]">
            {revokeError}
          </p>
        )}
      </GlassModal>
    </>
  );
}
