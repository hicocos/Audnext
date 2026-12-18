import { randomUUID } from "@/lib/browser";
import { useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { ApiError, describeError } from "@/lib/api";
import { formatPoints, formatShortDateTime, formatTermLabel } from "@/lib/format";
import { receiptLabels } from "@/lib/membership";
import type { Member, MembershipInfo, PointsReceipt } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, GlassSelect, InfoCallout } from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";

type Operation = { delta: number; reason: string } | { days: number };
interface Pending {
  key: string;
  body: Operation;
  uncertain?: boolean;
}

export function MemberWallet({
  member,
  close,
  update,
}: {
  member: Member;
  close: () => void;
  update: (next: Member) => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const base = "/admin/users/" + member.user_id;
  const { data: info, loading, error, reload } = useAccountData<MembershipInfo>(base + "/points");
  const [mode, setMode] = useState("add");
  const [amount, setAmount] = useState("10");
  const [reason, setReason] = useState("");
  const [days, setDays] = useState("30");
  const [pending, setPending] = useState<Pending>();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const blocked = member.disabled_at || info?.membership_status === "expired" || member.administrator;
  const canExtend = !!info?.membership_expires_at && !blocked;

  function prepare(event: React.FormEvent) {
    event.preventDefault();
    if (busy || !info || blocked) return;
    let body: Operation;
    if (mode === "extend" || !info.enabled) {
      const n = Number(days);
      if (!canExtend || !Number.isInteger(n) || n < 1 || n > 3650) return;
      body = { days: n };
    } else {
      const n = Number(amount);
      if (!Number.isSafeInteger(n) || n < 1 || !reason.trim() || Array.from(reason.trim()).length > 200) {
        notify("请填写正整数积分和 1 至 200 字的原因", "error");
        return;
      }
      const delta = mode === "add" ? n : -n;
      if (info.balance + delta < 0 || !Number.isSafeInteger(info.balance + delta)) {
        notify(delta < 0 ? "账号积分不足" : "调整后将超过余额上限", "error");
        return;
      }
      body = { delta, reason: reason.trim() };
    }
    setMessage("");
    setPending({ key: randomUUID(), body });
  }
  async function submit() {
    if (!pending || busy) return;
    setBusy(true);
    setMessage("");
    try {
      const extend = "days" in pending.body;
      const receipt = await accountRequest<PointsReceipt>(
        base + (extend ? "/extend-membership" : "/points"),
        "POST",
        pending.body,
        pending.key,
      );
      if (extend)
        update({
          ...member,
          membership_expires_at: receipt.membership_expires_at,
          grace_ends_at: receipt.grace_ends_at,
          membership_status: "active",
        });
      notify(
        extend ? "已延长账号有效期" : "积分已调整，当前余额 " + formatPoints(receipt.balance_after) + " 分",
        "success",
      );
      setPending(undefined);
      setReason("");
      reload();
    } catch (e) {
      if (e instanceof ApiError && e.status < 500 && e.status !== 429) {
        notify(describeError(e), "error");
        setPending(undefined);
        reload();
      } else {
        // Retrying the identical request with the same key returns the original receipt.
        setPending({ ...pending, uncertain: true });
        setMessage("暂时无法确认操作结果。可安全重试本次请求，或返回核对最新账单。");
      }
    } finally {
      setBusy(false);
    }
  }
  function cancel() {
    if (busy) return;
    if (pending?.uncertain) reload();
    setPending(undefined);
  }
  const action = pending?.body;
  return (
    <GlassModal open onClose={() => !busy && close()} title="积分与会员" subtitle={member.username}>
      <div className="space-y-5 text-sm">
        {loading && !info && <PageLoading />}
        {error && (
          <InfoCallout tone="warning">
            {error}{" "}
            <button type="button" className="underline" onClick={reload}>
              重试
            </button>
          </InfoCallout>
        )}
        {info && (
          <>
            <div className="flex flex-wrap gap-5 rounded-xl bg-[var(--glass-bg-subtle)] p-4">
              <div className="grid gap-1">
                <span className="text-xs text-[var(--ink-muted)]">积分余额</span>
                <strong>{formatPoints(info.balance)} 分</strong>
              </div>
              <div className="grid gap-1">
                <span className="text-xs text-[var(--ink-muted)]">服务期限</span>
                <strong>{formatTermLabel(info)}</strong>
              </div>
            </div>
            {blocked ? (
              <InfoCallout>账号处于停用或已过期状态，暂时只能查看账单。</InfoCallout>
            ) : (
              <>
                {!info.enabled && (
                  <InfoCallout>站点暂未开放积分调整。限时账号仍可由管理员免费延期。</InfoCallout>
                )}
                {(info.enabled || canExtend) && (
                  <form className="space-y-3" onSubmit={prepare}>
                    {info.enabled && (
                      <GlassSelect
                        label="操作"
                        value={mode}
                        onChange={(event) => setMode(event.target.value)}
                      >
                        <option value="add">增加积分</option>
                        <option value="subtract">扣除积分</option>
                        {canExtend && <option value="extend">免费延期</option>}
                      </GlassSelect>
                    )}
                    {mode === "extend" || !info.enabled ? (
                      <GlassInput
                        type="number"
                        label="延长天数"
                        min={1}
                        max={3650}
                        value={days}
                        onChange={(event) => setDays(event.target.value)}
                        required
                        hint="从到期时间或当前时间中较晚的一个开始延长。"
                      />
                    ) : (
                      <>
                        <GlassInput
                          type="number"
                          label="调整积分数"
                          min={1}
                          max={Number.MAX_SAFE_INTEGER}
                          value={amount}
                          onChange={(event) => setAmount(event.target.value)}
                          required
                        />
                        <GlassInput
                          label="调整原因"
                          value={reason}
                          onChange={(event) => setReason(event.target.value)}
                          maxLength={200}
                          required
                          hint="会显示在读者的积分账单中。"
                        />
                      </>
                    )}
                    <GlassButton variant="tinted" type="submit" disabled={loading || !!error}>
                      核对变更
                    </GlassButton>
                  </form>
                )}
              </>
            )}
            <section className="space-y-2 border-t border-[var(--glass-border-subtle)] pt-4">
              <h3 className="font-semibold">最近账单</h3>
              {!info.items.length && <p className="text-xs text-[var(--ink-muted)]">暂无记录。</p>}
              {info.items.map((row) => (
                <div key={row.kind + row.idempotency_key} className="space-y-1 py-1.5">
                  <div className="flex flex-wrap justify-between gap-2">
                    <span>
                      {receiptLabels[row.kind]}
                      {row.days ? " · " + row.days + " 天" : ""}
                      {row.reason ? " · " + row.reason : ""}
                    </span>
                    <strong className="tabular-nums">
                      {row.delta > 0 ? "+" : ""}
                      {formatPoints(row.delta)} 分
                    </strong>
                  </div>
                  <p className="text-xs text-[var(--ink-muted)]">
                    {formatShortDateTime(row.created_at)} · 余额 {formatPoints(row.balance_after)} 分
                  </p>
                </div>
              ))}
            </section>
          </>
        )}
      </div>
      <GlassModal
        open={!!action}
        title="核对变更"
        onClose={cancel}
        size="sm"
        footer={
          <>
            <GlassButton onClick={cancel} disabled={busy}>
              {pending?.uncertain ? "返回账单" : "取消"}
            </GlassButton>
            <GlassButton onClick={submit} variant="tinted" loading={busy}>
              {pending?.uncertain ? "重试本次请求" : "确认提交"}
            </GlassButton>
          </>
        }
      >
        {action && (
          <div className="space-y-3 text-sm leading-7">
            {"days" in action ? (
              <p>
                将为 {member.username} 免费延长 {action.days} 天。
              </p>
            ) : (
              <>
                <p>
                  将为 {member.username} {action.delta > 0 ? "增加" : "扣除"}{" "}
                  {formatPoints(Math.abs(action.delta))} 分。
                </p>
                <p>原因 · {action.reason}</p>
              </>
            )}
            {message && <InfoCallout tone="warning">{message}</InfoCallout>}
          </div>
        )}
      </GlassModal>
    </GlassModal>
  );
}
