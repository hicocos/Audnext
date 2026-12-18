import { randomUUID } from "@/lib/browser";
import { useCallback, useEffect, useRef, useState } from "react";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { useListeningRefresh } from "@/hooks/useListeningRefresh";
import { Coins, Sparkles } from "lucide-react";
import { ApiError, describeError } from "@/lib/api";
import { CaptchaError } from "@/lib/geetest";
import { formatPoints, formatShortDateTime, formatTermLabel } from "@/lib/format";
import type { MembershipInfo, PointsReceipt } from "@/lib/types";
import { GlassBadge, GlassButton, GlassInput, GlassModal, RefreshButton } from "@/components/glass";

import { RewardTasks, type RewardTask } from "@/components/personal/RewardTasks";
import { affordableDays, plans, renewalCost } from "@/lib/membership";

const DAY_MS = 86_400_000;

const MEMBERSHIP_ERRORS: Record<string, string> = {
  REWARD_DAY_CHANGED: "已跨日，请核对新一天的任务。",
  REWARD_UNAVAILABLE: "管理员已暂停这项奖励。",
  LISTENING_GOAL_NOT_MET: "已同步的听书时长还未达标，请刷新后查看。",
  POINTS_DISABLED: "积分已关闭。需要续期时，请联系书库管理员手动办理。",
  INSUFFICIENT_POINTS: "积分余额不足。请减少续期天数，或联系书库管理员。",
  POINTS_PRICE_CHANGED: "兑换标准已变更，请核对新标准后重新确认。",
  POINTS_BALANCE_LIMIT: "调整后将超过积分余额上限。",
  IDEMPOTENCY_KEY_REUSED: "操作内容已变更，请刷新后重试。",
  STATE_CONFLICT: "账号当前无法办理此操作，请刷新账号状态。",
};

function membershipError(error: unknown, fallback: string): string {
  if (error instanceof CaptchaError) return error.message;
  if (!(error instanceof ApiError)) return fallback;
  if (error.code.startsWith("GEETEST_")) return describeError(error);
  if (Object.hasOwn(MEMBERSHIP_ERRORS, error.code)) return MEMBERSHIP_ERRORS[error.code];
  if (error.status === 401) return "验证未通过。请核对密码和账号状态。";
  if (error.status === 429) return "操作过于频繁，请稍后重试。";
  return fallback;
}

function withReceipt(membership: MembershipInfo, receipt: PointsReceipt): MembershipInfo {
  if (
    membership.items.some(
      (item) => item.kind === receipt.kind && item.idempotency_key === receipt.idempotency_key,
    )
  ) {
    return membership;
  }
  const expires = receipt.membership_expires_at;
  return {
    ...membership,
    balance: receipt.balance_after,
    membership_status: expires ? "active" : membership.membership_status,
    membership_expires_at: expires ?? membership.membership_expires_at,
    grace_ends_at: receipt.grace_ends_at ?? membership.grace_ends_at,
    items: [receipt, ...membership.items],
  };
}

interface MembershipRenewalCardProps {
  membership: MembershipInfo | null;
  loading?: boolean;
  grace?: boolean;
  syncWithBot?: boolean;
  onReload: (password?: string) => Promise<MembershipInfo | null>;
  onRenew: (
    quote: { days: number; max_points: number },
    password: string,
    key: string,
  ) => Promise<PointsReceipt>;
  onClaim?: (task: RewardTask, day: string) => Promise<MembershipInfo>;
  onUpdate?: (next: MembershipInfo) => void;
  onGraceRenewed?: (message: string) => void;
}

export function MembershipRenewalCard({
  membership,
  loading = false,
  grace = false,
  syncWithBot = false,
  onReload,
  onRenew,
  onUpdate,
  onClaim,
  onGraceRenewed,
}: MembershipRenewalCardProps) {
  const [renewOpen, setRenewOpen] = useState(false);
  const [claiming, setClaiming] = useState<RewardTask>();
  const [taskMessage, setTaskMessage] = useState("");
  const [days, setDays] = useState("1");
  const [quote, setQuote] = useState<{ days: number; max_points: number; nextIso: string } | null>(null);
  const [password, setPassword] = useState("");
  const [status, setStatus] = useState("");
  const [statusError, setStatusError] = useState(false);
  const [busy, setBusy] = useState(false);
  const keysRef = useRef(new Map<string, string>());

  const daysValid = Number.isInteger(Number(days)) && Number(days) >= 1 && Number(days) <= 3650;
  const price = membership && daysValid ? renewalCost(membership, Number(days)) : null;
  const renewable = membership?.membership_status === "active" || membership?.membership_status === "grace";

  const showWallet =
    !grace &&
    membership?.enabled &&
    (membership.membership_status === "active" || membership.membership_status === "permanent");
  const capacity = membership ? affordableDays(membership, membership.balance) : 0;
  const trackListening = showWallet && !!membership?.rewards?.listen_points;
  const syncListening = useCallback(() => {
    if (trackListening && !busy && !loading && !claiming && !quote) void onReload();
  }, [trackListening, busy, loading, claiming, quote, onReload]);
  useListeningRefresh(syncListening);
  // A private check-in or renewal can update the same ledger while this
  // page is open. Never refresh through a CAPTCHA or a pending browser quote.
  useVisibleRefresh(
    syncWithBot && !grace,
    () => {
      if (!busy && !loading && !claiming && !renewOpen && !quote) void onReload();
    },
    30_000,
    { minInterval: 2000, onFocus: true },
  );
  const taskDay = membership?.progress?.day;
  useEffect(() => {
    if (!taskDay || busy || claiming || quote || loading) return;
    const tomorrow = Date.parse(taskDay + "T00:00:00+08:00") + DAY_MS;
    const delay = tomorrow - Date.now();
    // Only schedule the next known boundary. A misconfigured client clock
    // must not cause repeated refreshes.
    if (!(delay > 0 && delay <= DAY_MS)) return;
    const timer = window.setTimeout(() => {
      setTaskMessage("");
      void onReload();
    }, delay + 500);
    return () => window.clearTimeout(timer);
  }, [taskDay, busy, claiming, quote, loading, onReload]);

  async function claim(task: RewardTask) {
    if (!membership?.progress || !onClaim || busy || loading || claiming) return;
    setTaskMessage("");
    setClaiming(task);
    try {
      const updated = await onClaim(task, membership.progress.day);
      onUpdate?.(updated);
      setStatus("");
    } catch (error) {
      setTaskMessage(membershipError(error, "暂时无法确认领取结果，请刷新后查看。"));
      if (error instanceof ApiError && error.status === 409) await onReload();
    } finally {
      setClaiming(undefined);
    }
  }

  const handleQuote = (event: React.FormEvent) => {
    event.preventDefault();
    if (!membership?.enabled || busy) return;
    const numDays = Number(days);
    if (!Number.isInteger(numDays) || numDays < 1 || numDays > 3650) {
      setStatus("请输入 1 至 3650 之间的续期天数。");
      setStatusError(true);
      return;
    }
    const cost = renewalCost(membership, numDays);
    if (cost > membership.balance) {
      setStatus(
        `续期 ${numDays} 天需要 ${formatPoints(cost)} 分，余额不足（现有 ${formatPoints(membership.balance)} 分）。`,
      );
      setStatusError(true);
      return;
    }
    const now = Date.now();
    const expiry = membership.membership_expires_at ? Date.parse(membership.membership_expires_at) : now;
    const nextIso = new Date(Math.max(expiry, now) + numDays * DAY_MS).toISOString();
    setQuote({ days: numDays, max_points: cost, nextIso });
    setStatus("");
    setStatusError(false);
  };

  const handleConfirm = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!quote || !membership || busy) return;
    const secret = password;
    setPassword("");
    setBusy(true);
    setStatus("正在办理积分续期…");
    setStatusError(false);

    const payload = { days: quote.days, max_points: quote.max_points };
    const sig = JSON.stringify(payload);
    const key = keysRef.current.get(sig) ?? randomUUID();
    keysRef.current.set(sig, key);

    try {
      const receipt = await onRenew(payload, secret, key);
      keysRef.current.delete(sig);
      const updated = withReceipt(membership, receipt);
      const msg = `续期成功，扣除 ${formatPoints(-receipt.delta)} 分。服务截止 ${formatTermLabel(updated)}。`;
      if (onGraceRenewed) {
        onGraceRenewed(msg + "请重新登录。");
        return;
      }
      onUpdate?.(updated);
      setQuote(null);
      setTaskMessage("");
      setRenewOpen(false);
      setStatus("已续期 " + receipt.days + " 天，扣除 " + formatPoints(-receipt.delta) + " 分");
      setStatusError(false);
    } catch (error) {
      if (error instanceof ApiError && error.status < 500 && error.status !== 429) {
        keysRef.current.delete(sig);
      }
      const msg = membershipError(error, "暂时无法确认续期结果。可重试同一次续期。");
      if (
        error instanceof ApiError &&
        ["POINTS_DISABLED", "INSUFFICIENT_POINTS", "POINTS_PRICE_CHANGED", "STATE_CONFLICT"].includes(
          error.code,
        )
      ) {
        const latest = await onReload(secret).catch(() => null);
        if (latest) {
          onUpdate?.(latest);
          setQuote(null);
        } else if (error.code === "POINTS_DISABLED") {
          onUpdate?.({ ...membership, enabled: false });
          setQuote(null);
        } else {
          setQuote(null);
        }
      }
      setStatus(msg);
      setStatusError(true);
    } finally {
      setBusy(false);
    }
  };

  const statusTone =
    membership?.membership_status === "grace"
      ? "warning"
      : membership?.membership_status === "expired"
        ? "danger"
        : "success";

  const statusLabel =
    membership?.membership_status === "permanent"
      ? "长期有效"
      : membership?.membership_status === "grace"
        ? "宽限期"
        : membership?.membership_status === "expired"
          ? "已到期"
          : "正常有效";

  const notice = status && (
    <p
      role="status"
      className={
        statusError
          ? "rounded-2xl border border-rose-500/35 bg-rose-500/10 px-3.5 py-2.5 text-xs text-rose-700 dark:text-rose-300"
          : "rounded-2xl glass-surface-subtle px-3.5 py-2.5 text-xs text-[var(--ink-secondary)]"
      }
    >
      {status}
    </p>
  );
  const forms = membership && renewable && membership.enabled && (
    <>
      {!quote && (
        <form onSubmit={handleQuote} className="space-y-3">
          {grace && <h3 className="text-sm font-semibold">积分续期</h3>}
          <div className="renew-plans" role="group" aria-label="选择续期方案">
            {plans.map((plan) => {
              const cost = renewalCost(membership, plan.days);
              const saving = membership.points_per_day * plan.days - cost;
              return (
                <button
                  key={plan.days}
                  type="button"
                  aria-pressed={Number(days) === plan.days}
                  onClick={() => {
                    setDays(String(plan.days));
                    setStatus("");
                  }}
                >
                  <span>
                    {plan.title} · {plan.days} 天
                  </span>
                  <strong>{formatPoints(cost)} 分</strong>
                  {saving > 0 && <small>省 {formatPoints(saving)} 分</small>}
                </button>
              );
            })}
          </div>
          <div className="flex flex-wrap items-end gap-3">
            <div className="w-36">
              <GlassInput
                label="续期天数"
                type="number"
                inputMode="numeric"
                min={1}
                max={3650}
                required
                value={days}
                onChange={(e) => {
                  setDays(e.target.value);
                  setStatus("");
                }}
              />
            </div>
            <GlassButton
              type="submit"
              variant="tinted"
              disabled={!!claiming || loading || (price !== null && price > membership.balance)}
            >
              <Sparkles className="h-4 w-4" />
              核对续期费用
            </GlassButton>
          </div>
          {price !== null && (
            <p className="points-help">
              续期 {Number(days)} 天需 {formatPoints(price)} 分
              {price > membership.balance
                ? "，还差 " + formatPoints(price - membership.balance) + " 分"
                : "，续期后剩余 " + formatPoints(membership.balance - price) + " 分"}
              。
            </p>
          )}
        </form>
      )}

      {quote && (
        <form
          onSubmit={handleConfirm}
          className="rounded-2xl border border-[var(--accent-border)] bg-[var(--accent-soft)] p-4 space-y-3"
        >
          <p className="text-sm font-semibold text-[var(--ink-primary)]">确认积分续期</p>
          <p className="text-xs text-[var(--ink-secondary)] tabular-nums">
            续期 {quote.days} 天，最多扣除 {formatPoints(quote.max_points)} 分。预计服务截止{" "}
            {formatShortDateTime(quote.nextIso)}。
          </p>
          {grace && (
            <GlassInput
              label="再次输入账号密码确认"
              type="password"
              required
              autoComplete="off"
              maxLength={2048}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          )}
          <div className="flex flex-wrap gap-2">
            <GlassButton type="submit" variant="tinted" loading={busy}>
              确认扣分并续期
            </GlassButton>
            <GlassButton
              variant="subtle"
              disabled={busy}
              onClick={() => {
                setQuote(null);
                setPassword("");
                setStatus("");
              }}
            >
              返回修改
            </GlassButton>
          </div>
        </form>
      )}
    </>
  );

  return (
    <div className="space-y-4">
      {membership ? (
        <>
          {showWallet ? (
            <div className="points-balance">
              <div className="points-heading">
                <h3 className="points-subhead">
                  <Coins size={18} />
                  余额 <strong>{formatPoints(membership.balance)} 分</strong>
                </h3>
                <RefreshButton
                  size="icon"
                  variant="ghost"
                  aria-label="刷新积分"
                  loading={loading}
                  disabled={!!claiming || busy || !!quote}
                  failed={false}
                  onClick={() => void onReload()}
                />
              </div>
              {renewable ? (
                <div className="points-heading balance-renewal">
                  <div>
                    <p>
                      {capacity > 0
                        ? "单次最多可续 " + formatPoints(capacity) + " 天"
                        : "还差 " +
                          formatPoints(membership.points_per_day - membership.balance) +
                          " 分可续 1 天"}
                    </p>
                    <p className="points-help">{formatTermLabel(membership)} 到期</p>
                  </div>
                  <GlassButton
                    size="sm"
                    variant="tinted"
                    aria-haspopup="dialog"
                    disabled={!!claiming || busy || loading}
                    onClick={() => {
                      setDays("1");
                      setStatus("");
                      setRenewOpen(true);
                    }}
                  >
                    积分续期
                  </GlassButton>
                </div>
              ) : (
                <p className="points-help">长期有效 · 无需续期</p>
              )}
            </div>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <GlassBadge tone={statusTone}>{statusLabel}</GlassBadge>
                {!grace && (
                  <RefreshButton
                    variant="subtle"
                    size="sm"
                    loading={loading}
                    disabled={!!claiming || busy}
                    failed={!membership}
                    onClick={() => void onReload()}
                  >
                    刷新
                  </RefreshButton>
                )}
              </div>

              {(membership.enabled ||
                membership.balance > 0 ||
                renewable ||
                membership.membership_expires_at) && (
                <dl className="grid gap-3 [grid-template-columns:repeat(auto-fit,minmax(min(100%,8.5rem),1fr))]">
                  <div className="rounded-2xl glass-surface-subtle p-3">
                    <dt className="text-xs text-[var(--ink-muted)]">服务截止</dt>
                    <dd className="mt-1 text-sm font-semibold tabular-nums text-[var(--ink-primary)]">
                      {formatTermLabel(membership)}
                    </dd>
                  </div>
                  {(membership.enabled || membership.balance > 0) && (
                    <div className="rounded-2xl glass-surface-subtle p-3">
                      <dt className="text-xs text-[var(--ink-muted)]">积分余额</dt>
                      <dd className="mt-1 text-sm font-semibold tabular-nums text-[var(--accent)]">
                        {formatPoints(membership.balance)} 分
                      </dd>
                    </div>
                  )}
                  {membership.enabled && (
                    <div className="rounded-2xl glass-surface-subtle p-3">
                      <dt className="text-xs text-[var(--ink-muted)]">兑换标准</dt>
                      <dd className="mt-1 text-sm font-semibold tabular-nums text-[var(--ink-primary)]">
                        {formatPoints(membership.points_per_day)} 分 / 天
                      </dd>
                    </div>
                  )}
                  {membership.grace_ends_at && membership.membership_status !== "active" && (
                    <div className="rounded-2xl border border-amber-500/30 bg-amber-500/10 p-3">
                      <dt className="text-xs text-amber-700 dark:text-amber-300">宽限期注销日</dt>
                      <dd className="mt-1 text-sm font-semibold tabular-nums text-amber-800 dark:text-amber-200">
                        {formatShortDateTime(membership.grace_ends_at)}
                      </dd>
                    </div>
                  )}
                </dl>
              )}
            </>
          )}
          {!membership.enabled && (renewable || membership.balance > 0) && (
            <p className="text-xs text-[var(--ink-muted)]">
              {membership.membership_status === "grace"
                ? "积分已关闭。请在宽限期注销日期前联系书库管理员手动延期。"
                : renewable
                  ? MEMBERSHIP_ERRORS.POINTS_DISABLED
                  : "积分已关闭。"}
            </p>
          )}

          {onClaim &&
            showWallet &&
            membership.rewards &&
            !membership.rewards.checkin_points &&
            !membership.rewards.listen_points && <p className="points-help">暂无积分任务</p>}
          {taskMessage && !quote && (
            <p role="status" className="text-sm text-[var(--ink-secondary)]">
              {taskMessage}
            </p>
          )}
          {onClaim && showWallet && membership.progress && membership.rewards && (
            <RewardTasks
              rules={membership.rewards}
              progress={membership.progress}
              disabled={loading || !!claiming || busy}
              claiming={claiming}
              onClaim={claim}
            />
          )}
          {!showWallet
            ? forms
            : forms &&
              renewOpen && (
                <GlassModal
                  open
                  title="积分续期"
                  subtitle={
                    "余额 " +
                    formatPoints(membership.balance) +
                    " 分 · " +
                    formatPoints(membership.points_per_day) +
                    " 分 / 天"
                  }
                  onClose={() => {
                    if (busy) return;
                    setRenewOpen(false);
                    setStatus("");
                    setQuote(null);
                  }}
                >
                  <div className="space-y-3">
                    {forms}
                    {notice}
                  </div>
                </GlassModal>
              )}
        </>
      ) : (
        <div className="flex items-center justify-between gap-3">
          <p className="text-sm text-[var(--ink-muted)]">
            {loading ? "正在读取服务期限与积分…" : "暂未读取服务期限信息"}
          </p>
          {!grace && (
            <GlassButton variant="subtle" size="sm" loading={loading} onClick={() => void onReload()}>
              重试读取
            </GlassButton>
          )}
        </div>
      )}

      {(!renewOpen || !forms) && notice}
    </div>
  );
}
