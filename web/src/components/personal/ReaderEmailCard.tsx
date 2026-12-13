import { RefreshButton } from "@/components/glass";
import { useCallback, useEffect, useState } from "react";
import { Mail, ShieldCheck, Trash2, Bell } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import type { ReaderEmail } from "@/lib/types";
import { GlassBadge, GlassButton, GlassCard, GlassInput, GlassSlideToConfirm } from "@/components/glass";

export function ReaderEmailCard() {
  const { accountRequest } = useApp();
  const { notify } = useToast();

  const [emailState, setEmailState] = useState<ReaderEmail | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [address, setAddress] = useState("");
  const [code, setCode] = useState("");
  const [status, setStatus] = useState("");
  const [statusError, setStatusError] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await accountRequest<ReaderEmail>("/me/email");
      setEmailState(res);
      setStatus("");
      setStatusError(false);
    } catch {
      setEmailState(null);
      setStatus("暂时无法读取邮箱状态，请重试。");
      setStatusError(true);
    } finally {
      setLoading(false);
    }
  }, [accountRequest]);

  useEffect(() => {
    void load();
  }, [load]);

  const sendError = (error: unknown): string => {
    if (error instanceof ApiError && error.status === 429) {
      return error.retryAfter
        ? `请在 ${error.retryAfter} 秒后再申请验证码。`
        : "申请验证码过于频繁，请稍后重试。";
    }
    if (error instanceof ApiError && error.code === "VALIDATION_FAILED") return "请核对邮箱地址。";
    if (error instanceof ApiError && error.code === "EMAIL_RESTRICTED") return describeError(error);
    if (error instanceof ApiError && error.code === "SMTP_DISABLED")
      return "书库暂无法发送邮件，请稍后刷新发送状态。";
    return "暂时无法确认验证码发送请求，请先查看邮箱，稍后可重试。";
  };

  const handleBind = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!emailState || busy) return;
    const raw = address.trim();
    const at = raw.lastIndexOf("@") + 1;
    const normalized = raw.slice(0, at) + raw.slice(at).toLowerCase();
    if (normalized === emailState.pending_email) {
      setStatus("此邮箱已在等待验证。如需新验证码，请点击重发验证码。");
      setStatusError(false);
      return;
    }
    if (normalized === emailState.email) {
      setStatus("此邮箱已经验证，请填写其他邮箱地址。");
      setStatusError(true);
      return;
    }
    setBusy(true);
    setStatus("正在申请发送验证码…");
    setStatusError(false);
    try {
      const enabled = emailState.email || emailState.pending_email ? emailState.enabled : true;
      const next = await accountRequest<ReaderEmail>("/me/email", "PUT", { email: normalized, enabled });
      setEmailState(next);
      setAddress("");
      setCode("");
      const msg = next.delivery_available
        ? "已申请发送验证码，请查收邮件。"
        : "待验证邮箱已保存。书库恢复发送后，可重发验证码。";
      setStatus(msg);
      notify(msg, "success");
    } catch (error) {
      setStatus(sendError(error));
      setStatusError(true);
    } finally {
      setBusy(false);
    }
  };

  const handleResend = async () => {
    if (busy) return;
    setBusy(true);
    setStatus("正在申请新验证码…");
    setStatusError(false);
    try {
      await accountRequest("/me/email/resend", "POST");
      setCode("");
      setStatus("已申请发送新验证码，请使用最新收到的验证码。");
      notify("验证码已重发", "success");
    } catch (error) {
      if (error instanceof ApiError && error.status === 409) {
        await load();
        setStatus("待验证邮箱状态已更新，请核对后重试。");
      } else {
        setStatus(sendError(error));
        setStatusError(true);
      }
    } finally {
      setBusy(false);
    }
  };

  const handleVerify = async (event: React.FormEvent) => {
    event.preventDefault();
    if (busy || !code.trim()) return;
    const secretCode = code.trim();
    setCode("");
    setBusy(true);
    setStatus("正在验证邮箱…");
    setStatusError(false);
    try {
      await accountRequest("/me/email/verify", "POST", { code: secretCode });
      await load();
      setStatus("邮箱已验证。");
      notify("邮箱已验证", "success");
    } catch (error) {
      if (error instanceof ApiError && error.code === "EMAIL_RESTRICTED") {
        setStatus(describeError(error));
      } else if (error instanceof ApiError && error.code === "EMAIL_VERIFICATION_INVALID") {
        setStatus("验证码错误、过期或已失效。请核对验证码，或申请新的验证码。");
      } else {
        setStatus("暂时无法确认验证结果，请刷新邮箱状态核对。");
      }
      setStatusError(true);
    } finally {
      setBusy(false);
    }
  };

  const handleToggleNotify = async () => {
    if (!emailState?.email || busy) return;
    setBusy(true);
    try {
      const next = await accountRequest<ReaderEmail>("/me/email", "PUT", {
        email: emailState.pending_email ?? emailState.email,
        enabled: !emailState.enabled,
      });
      setEmailState(next);
      notify(next.enabled ? "已恢复接收邮件通知" : "已停收邮件通知，邮箱仍保留", "success");
    } catch {
      setStatus("暂时无法确认邮件通知设置是否保存，请刷新核对。");
      setStatusError(true);
    } finally {
      setBusy(false);
    }
  };

  const handleRemove = async () => {
    setBusy(true);
    try {
      const next = await accountRequest<ReaderEmail>("/me/email", "PUT", { email: null, enabled: false });
      setEmailState(next);
      setAddress("");
      setCode("");
      setStatus("邮箱已移除。");
      notify("邮箱已移除", "success");
    } catch {
      setStatus("暂时无法确认邮箱是否移除，请刷新核对。");
      setStatusError(true);
    } finally {
      setBusy(false);
    }
  };

  // Keep the controls available for a pending or verified address even
  // if delivery was disabled afterwards, so it can still be removed.
  if (
    (!emailState && loading) ||
    (emailState && !emailState.delivery_available && !emailState.email && !emailState.pending_email)
  )
    return null;

  return (
    <GlassCard material="frosted" className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Mail className="h-5 w-5 text-[var(--accent)]" />
          <h2 className="text-base font-semibold text-[var(--ink-primary)]">邮箱与邮件通知</h2>
        </div>
        <RefreshButton
          failed={!!statusError}
          variant="subtle"
          size="sm"
          loading={loading}
          onClick={() => void load()}
        >
          刷新状态
        </RefreshButton>
      </div>

      {emailState && (
        <>
          {(emailState.email || emailState.pending_email || emailState.delivery_available) && (
            <dl className="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div className="rounded-2xl glass-surface-subtle p-3">
                <dt className="text-xs text-[var(--ink-muted)]">当前邮箱</dt>
                <dd className="mt-1 text-sm font-semibold text-[var(--ink-primary)] break-all">
                  {emailState.email ?? "未绑定"}
                </dd>
              </div>
              {emailState.pending_email && (
                <div className="rounded-2xl glass-surface-subtle p-3">
                  <dt className="text-xs text-[var(--ink-muted)]">待验证邮箱</dt>
                  <dd className="mt-1 text-sm font-semibold text-amber-600 dark:text-amber-300 break-all">
                    {emailState.pending_email}
                  </dd>
                </div>
              )}
              {emailState.email && (
                <div className="rounded-2xl glass-surface-subtle p-3">
                  <dt className="text-xs text-[var(--ink-muted)]">邮件通知</dt>
                  <dd className="mt-1">
                    <GlassBadge tone={emailState.enabled ? "success" : "neutral"}>
                      {emailState.enabled ? "接收中" : "已停收"}
                    </GlassBadge>
                  </dd>
                </div>
              )}
            </dl>
          )}

          {!emailState.delivery_available && (
            <p className="text-sm leading-relaxed text-[var(--ink-muted)]">
              书库暂未开放邮件发送。{emailState.pending_email && "已收到的有效验证码仍可验证。"}
            </p>
          )}

          {/* Bind / Change Email */}
          {emailState.delivery_available && (
            <form
              onSubmit={handleBind}
              className="flex flex-col sm:flex-row items-stretch sm:items-end gap-2.5"
            >
              <div className="flex-1">
                <GlassInput
                  label={emailState.email || emailState.pending_email ? "更换邮箱地址" : "绑定邮箱地址"}
                  type="email"
                  required
                  maxLength={254}
                  disabled={busy || !emailState.delivery_available}
                  value={address}
                  onChange={(e) => setAddress(e.target.value)}
                />
              </div>
              <GlassButton
                type="submit"
                variant="tinted"
                disabled={busy || !emailState.delivery_available}
                loading={busy}
              >
                发送验证码
              </GlassButton>
            </form>
          )}

          {/* Verify Pending Email */}
          {emailState.pending_email && (
            <div className="rounded-2xl glass-surface-subtle p-4 space-y-3">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--ink-primary)]">
                <ShieldCheck className="h-4 w-4 text-[var(--accent)]" />
                <span>验证待绑定邮箱</span>
              </div>
              <p className="text-xs text-[var(--ink-muted)]">
                请使用最新收到的 6 位验证码，有效期 15 分钟。换绑成功前，当前邮箱继续保留。
              </p>
              <form onSubmit={handleVerify} className="flex flex-wrap items-end gap-2.5">
                <div className="w-44">
                  <GlassInput
                    label="6 位验证码"
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    pattern="[0-9]{6}"
                    maxLength={6}
                    required
                    value={code}
                    onChange={(e) => setCode(e.target.value)}
                  />
                </div>
                <GlassButton type="submit" variant="tinted" loading={busy}>
                  验证邮箱
                </GlassButton>
                <GlassButton
                  variant="glass"
                  disabled={busy || !emailState.delivery_available}
                  onClick={() => void handleResend()}
                >
                  重发验证码
                </GlassButton>
              </form>
            </div>
          )}

          {/* Toggle & Remove */}
          {(emailState.email || emailState.pending_email) && (
            <div className="flex flex-wrap items-center justify-between gap-4 pt-3 border-t border-[var(--glass-border-subtle)]">
              {emailState.email && (
                <GlassButton
                  variant="glass"
                  size="sm"
                  disabled={busy}
                  onClick={() => void handleToggleNotify()}
                >
                  <Bell className="h-3.5 w-3.5" />
                  {emailState.enabled ? "停收邮件通知" : "恢复邮件通知"}
                </GlassButton>
              )}
              <div className="flex items-center gap-2">
                <Trash2 className="h-4 w-4 text-rose-500 shrink-0" />
                <GlassSlideToConfirm
                  label={emailState.email ? "滑动移除邮箱" : "滑动取消待验证邮箱"}
                  disabled={busy}
                  onConfirm={handleRemove}
                />
              </div>
            </div>
          )}
        </>
      )}

      {status && (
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
      )}
    </GlassCard>
  );
}
