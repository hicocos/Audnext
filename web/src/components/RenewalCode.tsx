import { useState, useEffect, type FormEvent } from "react";
import { Ticket, CheckCircle2, ArrowDown } from "lucide-react";
import { GlassButton, GlassModal, GlassInput, InfoCallout } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { ApiError, describeError } from "@/lib/api";
import { CaptchaError, guardedRequest } from "@/lib/geetest";
import { formatFullDateTime } from "@/lib/format";
import { renewalValue } from "@/lib/invitations";

interface Receipt {
  redeemed_at: string;
  days: number | null;
  previous_expiry: string;
  membership_expires_at: string | null;
}
interface Preview extends Omit<Receipt, "redeemed_at"> {
  preview_id: string;
  valid_until: string;
}
interface Props {
  username?: string;
  onRedeemed: (message: string) => void;
}
export function RenewalCode({ username, onRedeemed }: Props) {
  const { accountRequest, site, profile } = useApp();
  const [open, show] = useState(false);
  const [raw, edit] = useState("");
  const [password, setPassword] = useState("");
  const [preview, setPreview] = useState<Preview>();
  const [busy, work] = useState(false);
  const [error, fail] = useState("");
  const [expired, setExpired] = useState(false);
  const code = renewalValue(raw);
  useEffect(() => {
    setExpired(false);
    if (!preview) return;
    const timer = setTimeout(
      () => setExpired(true),
      Math.max(0, Date.parse(preview.valid_until) - Date.now()),
    );
    return () => clearTimeout(timer);
  }, [preview]);
  function reset() {
    setPassword("");
    setPreview(undefined);
    fail("");
    setExpired(false);
  }
  function close() {
    if (busy) return;
    reset();
    edit("");
    show(false);
  }
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !code || expired || (username && !password)) return;
    work(true);
    fail("");
    const action = preview ? "confirm" : "preview";
    const body = preview ? { preview_id: preview.preview_id } : { code };
    try {
      const data = username
        ? await guardedRequest<Preview | Receipt>(site, "login", "/auth/renewal-code/" + action, {
            username,
            password,
            ...body,
          })
        : await accountRequest<Preview | Receipt>("/me/renewal-code/" + action, "POST", body);
      if ("preview_id" in data) {
        setPreview(data);
        return;
      }
      reset();
      show(false);
      edit("");
      const message = data.membership_expires_at
        ? "续期成功，有效期至 " + formatFullDateTime(data.membership_expires_at)
        : "兑换成功，会员已长期有效";
      onRedeemed(message);
    } catch (err) {
      if (err instanceof CaptchaError) fail(err.message);
      else if (err instanceof ApiError && err.status === 401 && username) {
        reset();
        fail("密码有误或账号状态已变，请重新验证。");
      } else if (err instanceof ApiError && err.status < 500) {
        if (err.code.startsWith("RENEWAL_") || err.code === "MEMBERSHIP_PERMANENT") setPreview(undefined);
        fail(describeError(err));
      } else fail(preview ? "暂未收到兑换回执，请重试本次确认。重复确认不会多扣次数。" : describeError(err));
    } finally {
      work(false);
    }
  }
  return (
    <>
      <GlassButton size="sm" variant="tinted" aria-haspopup="dialog" onClick={() => show(true)}>
        <Ticket size={16} />
        兑换续期码
      </GlassButton>
      {open && (
        <GlassModal
          open
          title={preview ? "确认续期" : "兑换续期码"}
          subtitle={"当前账号 · " + (username ?? profile?.username ?? "")}
          onClose={close}
          size="sm"
          footer={
            <>
              <GlassButton variant="ghost" disabled={busy} onClick={() => (preview ? reset() : close())}>
                {preview ? "重新输入" : "取消"}
              </GlassButton>
              <GlassButton
                variant="tinted"
                type="submit"
                form="renew-code"
                loading={busy}
                disabled={!code || (!!username && !password) || expired}
              >
                {preview ? "确认兑换" : "预览续期"}
              </GlassButton>
            </>
          }
        >
          <form className="space-y-4" id="renew-code" onSubmit={submit}>
            {!preview ? (
              <>
                <GlassInput
                  label="续期码"
                  value={raw}
                  autoComplete="off"
                  autoCapitalize="characters"
                  spellCheck={false}
                  placeholder="R-XXXX-XXXX-XXXX"
                  maxLength={64}
                  disabled={busy}
                  required
                  onChange={(e) => {
                    edit(e.target.value);
                    fail("");
                  }}
                  hint={
                    raw && !code
                      ? "请填写 R- 开头的完整续期码。"
                      : "由管理员发放。预览不会消耗次数，无需积分。"
                  }
                />
                {username && (
                  <GlassInput
                    label="当前网站密码"
                    type="password"
                    value={password}
                    autoComplete="current-password"
                    maxLength={1024}
                    disabled={busy}
                    onChange={(e) => setPassword(e.target.value)}
                    required
                  />
                )}
              </>
            ) : (
              <>
                <div className="space-y-3 rounded-xl glass-surface-subtle p-4 text-sm">
                  <div className="text-[var(--ink-secondary)]">当前服务截止</div>
                  <strong className="block tabular-nums">
                    {formatFullDateTime(preview.previous_expiry)}
                  </strong>
                  <div className="flex items-center gap-2 text-[var(--accent)]">
                    <ArrowDown size={16} />
                    {preview.days ? "延长 " + preview.days + " 天" : "转为长期会员"}
                  </div>
                  <div className="text-[var(--ink-secondary)]">兑换后预计有效期</div>
                  <strong className="flex items-center gap-2 text-[var(--accent-strong)] tabular-nums">
                    <CheckCircle2 size={17} />
                    {preview.membership_expires_at
                      ? formatFullDateTime(preview.membership_expires_at)
                      : "长期有效"}
                  </strong>
                </div>
                <p className="text-sm leading-6 text-[var(--ink-secondary)]">
                  将使用尾号 {code.slice(-4)} 的续期码 1 次，不扣积分。
                  {username && "到期账号从确认时起计算，成功后请重新登录。"}请在{" "}
                  {formatFullDateTime(preview.valid_until)} 前确认。
                </p>
              </>
            )}
            {expired && <InfoCallout tone="warning">预览已过期，请重新输入。</InfoCallout>}
            {error && (
              <p role="alert" className="text-sm text-[var(--danger)]">
                {error}
              </p>
            )}
          </form>
        </GlassModal>
      )}
    </>
  );
}
