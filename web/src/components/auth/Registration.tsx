import { TelegramCode, TelegramRecheck } from "./TelegramCode";
import { bindingCode, botLink, type TelegramDraft, type TelegramTicket } from "@/lib/telegram";
import { CaptchaError, guardedRequest, prepareRegistration } from "@/lib/geetest";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { Check, Ticket } from "lucide-react";
import { GlassButton } from "@/components/glass/GlassButton";
import { GlassInput } from "@/components/glass/GlassFields";
import { useApp } from "@/contexts/AppContext";
import { ApiError, describeError, request } from "@/lib/api";
import { INVITE_CODE_RE, inviteDisplay, normalizeInvite } from "@/lib/format";
import { credentialsError } from "@/lib/registration";

interface Props {
  link?: string;
  ticket?: TelegramTicket;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onLoginNeeded: (name: string) => void;
}

export function Registration(props: Props) {
  const { site } = useApp();
  const ticket = props.ticket;
  const bot = site?.telegram_service ?? site?.telegram_bot;
  const [attempt, retry] = useState(0);
  const [checked, setChecked] = useState<{
    ticket: TelegramTicket;
    draft?: TelegramDraft;
    error?: string;
    community?: boolean;
  }>();
  useEffect(() => {
    if (!ticket) return;
    const controller = new AbortController();
    request<TelegramDraft>("/auth/telegram", "POST", ticket, undefined, controller.signal)
      .then((draft) => {
        if (!controller.signal.aborted) setChecked({ ticket, draft });
      })
      .catch((error) => {
        if (!controller.signal.aborted)
          setChecked({
            ticket,
            error: describeError(error),
            community: error instanceof ApiError && error.code.startsWith("TELEGRAM_COMMUNITY_"),
          });
      });
    return () => controller.abort();
  }, [ticket, attempt]);
  if (!ticket) return <Form {...props} />;
  if (checked?.ticket !== ticket) return <p role="status">正在读取 Telegram 注册信息…</p>;
  if (!checked.draft || !bot)
    return (
      <>
        <h1>无法继续注册</h1>
        <p className="auth-subtitle" role="alert">
          {checked.error ?? "Telegram 绑定已关闭，请返回登录页。"}
        </p>
        {checked.community && site?.telegram_bot ? (
          <>
            <TelegramRecheck bot={site.telegram_bot} />
            <GlassButton
              onClick={() => {
                setChecked(undefined);
                retry((n) => n + 1);
              }}
            >
              重新检查并继续
            </GlassButton>
          </>
        ) : (
          bot &&
          site?.telegram_registration !== false && (
            <a
              className="auth-link"
              href={botLink(bot, "register")}
              target="_blank"
              rel="noopener noreferrer"
            >
              重新获取注册链接
            </a>
          )
        )}
      </>
    );
  return <Form {...props} registration={checked.draft} />;
}

function Form({
  link,
  ticket,
  registration,
  busy,
  setBusy,
  onLoginNeeded,
}: Props & { registration?: TelegramDraft }) {
  const { site, registrationMode, refreshSite, register } = useApp();
  const required = registrationMode === "invite";
  const verifyEmail = Boolean(site?.registration_email_required);
  const [useInvite, setUseInvite] = useState(required || link !== undefined);
  const [draft, setDraft] = useState(() => {
    const code = normalizeInvite(link ?? "", window.location.origin);
    return INVITE_CODE_RE.test(code) ? inviteDisplay(code) : "";
  });
  const [valid, setValid] = useState("");
  const [inviteError, setInviteError] = useState(
    link !== undefined && !draft ? "邀请链接有误，请重新输入邀请码" : "",
  );
  const [username, setUsername] = useState(registration?.username ?? "");
  const [communityError, setCommunityError] = useState("");
  const [binding, setBinding] = useState("");
  const code = bindingCode(binding);
  const [optIn, setOptIn] = useState(false);
  const bot = site?.telegram_service ?? site?.telegram_bot;
  const needsCode = !!bot && (!!site?.telegram_bot || optIn) && !ticket;
  const telegram = ticket ?? (needsCode ? { code } : undefined);
  function checkBinding() {
    if (!needsCode || code) return true;
    setError("请填写机器人提供的 12 位绑定码。");
    document.getElementById("auth-telegram")?.focus();
    return false;
  }
  const [password, setPassword] = useState("");
  const [email, setEmail] = useState("");
  const [emailCode, setEmailCode] = useState("");
  const [sending, setSending] = useState(false);
  const [resend, setResend] = useState<{ address: string; at: number; sent: boolean } | null>(null);
  const [seconds, setSeconds] = useState(0);
  const [error, setError] = useState("");
  const emailField = useRef<HTMLInputElement>(null);
  const codeField = useRef<HTMLInputElement>(null);
  const nameField = useRef<HTMLInputElement>(null);
  const showInvite = !registration?.invited && (required || useInvite);
  const invitation = showInvite ? normalizeInvite(draft, window.location.origin) : "";
  const inviteField = useRef<HTMLInputElement>(null);
  const waiting = resend?.address === email.trim().toLowerCase() ? seconds : 0;
  const [checking, setChecking] = useState(false);
  const protectedInvite = !!site?.geetest?.scenes.invite;
  const locked = busy || sending || checking;

  const editing = Boolean(username || password || email);
  const nextStep = verifyEmail && !resend?.sent ? "registration_code" : "join";
  useEffect(() => {
    if (editing && site?.geetest) return prepareRegistration(site.geetest, nextStep);
  }, [editing, site?.geetest, nextStep]);

  // The check is advisory only. Sending mail and joining each validate the
  // credential again, and the public endpoint never returns account rights.
  useEffect(() => {
    // A late probe could report "used" after our own join just redeemed it.
    if (busy || protectedInvite || valid === invitation || !INVITE_CODE_RE.test(invitation)) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      request<void>("/auth/invite", "POST", { invite: invitation }, undefined, controller.signal)
        .then(() => {
          if (!controller.signal.aborted) setValid(invitation);
        })
        .catch((reason) => {
          if (controller.signal.aborted || !(reason instanceof ApiError)) return;
          if (reason.code.startsWith("INVITE_")) setInviteError(describeError(reason));
          if (["REGISTRATION_CLOSED", "SITE_MAINTENANCE"].includes(reason.code)) void refreshSite();
        });
    }, 300);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [busy, invitation, refreshSite, protectedInvite, valid]);

  async function checkProtectedInvite() {
    if (locked || !checkInvite()) return;
    setChecking(true);
    setError("");
    setInviteError("");
    try {
      await guardedRequest(site, "invite", "/auth/invite", { invite: invitation });
      setValid(invitation);
    } catch (reason) {
      handleError(reason);
    } finally {
      setChecking(false);
    }
  }

  function checkInvite() {
    if (!showInvite || INVITE_CODE_RE.test(invitation)) return true;
    setInviteError("请输入有效的邀请码或本站邀请链接");
    inviteField.current?.focus();
    return false;
  }

  function editInvite(value: string) {
    setDraft(value);
    setValid("");
    setInviteError("");
    setError("");
  }

  useEffect(() => {
    if (!resend) return;
    const tick = () => {
      const remaining = Math.max(0, Math.ceil((resend.at - Date.now()) / 1000));
      setSeconds(remaining);
      if (!remaining) window.clearInterval(timer);
    };
    const timer = window.setInterval(tick, 1000);
    tick();
    return () => window.clearInterval(timer);
  }, [resend]);

  function handleError(reason: unknown, joining = false) {
    if (reason instanceof ApiError) {
      if (reason.code.startsWith("GEETEST_") || reason.code.startsWith("TELEGRAM_")) void refreshSite();
      if (reason.code.startsWith("TELEGRAM_COMMUNITY_")) setCommunityError(describeError(reason));
      if (reason.code === "TELEGRAM_PROOF_INVALID" && !ticket) {
        setBinding("");
        document.getElementById("auth-telegram")?.focus();
      }
      if (
        registration &&
        (reason.code === "USERNAME_TAKEN" || (registration.invited && reason.code.startsWith("INVITE_")))
      ) {
        setError(describeError(reason) + "，请回到机器人重新注册。");
        return;
      }
      if (reason.code.startsWith("INVITE_")) {
        setValid("");
        setInviteError(describeError(reason));
        inviteField.current?.focus();
        return;
      }
      if (
        [
          "REGISTRATION_CLOSED",
          "SITE_MAINTENANCE",
          "EMAIL_CODE_REQUIRED",
          "EMAIL_VERIFICATION_DISABLED",
        ].includes(reason.code)
      )
        void refreshSite();
      if (reason.code === "EMAIL_CODE_INVALID") {
        setEmailCode("");
        codeField.current?.focus();
      }
      if (reason.code === "EMAIL_RESTRICTED") {
        setEmailCode("");
        setResend(null);
        emailField.current?.focus();
      }
      if (reason.code === "USERNAME_TAKEN") nameField.current?.focus();
      if (reason.reason === "email_verification_resend")
        setResend({
          address: email.trim().toLowerCase(),
          sent: false,
          at: Date.now() + 1000 * reason.retryAfter,
        });
      setError(describeError(reason));
    } else {
      setError(
        joining && !(reason instanceof CaptchaError)
          ? "未能确认注册结果，请先用刚才的用户名和密码尝试登录"
          : describeError(reason),
      );
    }
  }

  async function sendCode() {
    if (locked || waiting || !checkInvite() || !checkBinding() || !emailField.current?.reportValidity())
      return;
    const address = email.trim();
    setError("");
    setSending(true);
    try {
      await guardedRequest(site, "registration_code", "/auth/registration-code", {
        email: address,
        invite: invitation || undefined,
        telegram,
      });
      setResend({ address: address.toLowerCase(), sent: true, at: Date.now() + 60_000 });
      setEmailCode("");
      requestAnimationFrame(() => codeField.current?.focus());
    } catch (reason) {
      handleError(reason);
    } finally {
      setSending(false);
    }
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (locked) return;
    setError("");
    const name = username.trim();
    const problem = credentialsError(name, password);
    if (problem) return setError(problem);
    if (!checkInvite() || !checkBinding()) return;
    if (verifyEmail && (!email.trim() || !/^\d{6}$/.test(emailCode)))
      return setError("请输入邮箱和 6 位邮箱验证码");
    if (!["invite", "open"].includes(registrationMode)) return setError("暂时无法注册，请刷新后重试");
    setBusy(true);
    try {
      const signedIn = await register({
        username: name,
        password,
        invite: invitation || undefined,
        telegram,
        ...(verifyEmail ? { email: email.trim(), email_code: emailCode } : {}),
      });
      setPassword("");
      setEmailCode("");
      if (!signedIn) onLoginNeeded(name);
    } catch (reason) {
      handleError(reason, true);
    } finally {
      setBusy(false);
    }
  }

  const alert = error && (
    <p role="alert" className="text-sm leading-relaxed text-[var(--danger)]">
      {error}
    </p>
  );
  return (
    <>
      <h1>{registration ? "完成注册" : required ? "邀请注册" : "创建账号"}</h1>
      <p className="auth-subtitle">
        {registration
          ? registration.invited
            ? "邀请码已验证，注册后自动绑定 Telegram。"
            : "注册后自动绑定当前 Telegram 账号。"
          : "用户名和密码至少 6 个字符，不能包含中文"}
      </p>
      <form className="auth-form" onSubmit={submit}>
        <div className="auth-field">
          <label htmlFor="auth-name">用户名</label>
          <input
            ref={nameField}
            className="px-3.5"
            id="auth-name"
            name="username"
            required
            autoComplete="username"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            enterKeyHint="next"
            minLength={6}
            maxLength={256}
            placeholder="不区分大小写"
            value={username}
            readOnly={busy || !!registration}
            onChange={(event) => {
              setUsername(event.target.value);
              setError("");
            }}
          />
        </div>
        <GlassInput
          label="密码"
          id="auth-pass"
          type="password"
          name="password"
          required
          autoComplete="new-password"
          minLength={6}
          maxLength={2048}
          placeholder={registration ? "至少 6 个字符，不能含中文" : "至少 6 个字符"}
          readOnly={busy}
          value={password}
          onChange={(event) => {
            setPassword(event.target.value);
            setError("");
          }}
        />
        {registration?.invited ? null : showInvite ? (
          <div className="auth-field">
            <div className="flex items-center justify-between gap-2">
              <label htmlFor="signup-invite">邀请码</label>
              {!required && (
                <button
                  type="button"
                  className="auth-link"
                  disabled={locked}
                  onClick={() => {
                    editInvite("");
                    setUseInvite(false);
                  }}
                >
                  移除
                </button>
              )}
            </div>
            <div className="signup-invite-field">
              <input
                ref={inviteField}
                id="signup-invite"
                name="invite"
                required
                type={draft.length > 16 ? "password" : "text"}
                autoComplete="off"
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                className="pl-3.5 pr-10"
                placeholder="邀请码或邀请链接"
                maxLength={1024}
                value={draft}
                readOnly={locked}
                aria-invalid={Boolean(inviteError)}
                onChange={(event) => editInvite(event.target.value)}
                onPaste={(event) => {
                  const value = normalizeInvite(event.clipboardData.getData("text"), window.location.origin);
                  if (INVITE_CODE_RE.test(value)) {
                    event.preventDefault();
                    editInvite(inviteDisplay(value));
                  }
                }}
              />
              {valid && valid === invitation && !inviteError && (
                <span role="status">
                  <Check size={18} aria-hidden="true" />
                  <span className="sr-only">邀请码有效</span>
                </span>
              )}
            </div>
            {protectedInvite && INVITE_CODE_RE.test(invitation) && valid !== invitation && (
              <button
                type="button"
                className="auth-link justify-self-start"
                disabled={locked}
                onClick={checkProtectedInvite}
              >
                {checking ? "检查中…" : "检查邀请码"}
              </button>
            )}
            {inviteError && (
              <p role="alert" className="text-sm text-[var(--danger)]">
                {inviteError}
              </p>
            )}
          </div>
        ) : (
          <button
            type="button"
            className="auth-link justify-self-start"
            disabled={locked}
            onClick={() => {
              setUseInvite(true);
              setError("");
            }}
          >
            <Ticket size={16} />
            我有邀请码
          </button>
        )}
        {bot && !ticket && !site?.telegram_bot && (
          <button
            type="button"
            aria-expanded={optIn}
            className="auth-link justify-self-start"
            disabled={locked}
            onClick={() => {
              setOptIn(!optIn);
              setBinding("");
              setError("");
            }}
          >
            {optIn ? "取消绑定 Telegram" : "同时绑定 Telegram（可选）"}
          </button>
        )}
        {needsCode && bot && (
          <TelegramCode
            bot={bot}
            value={binding}
            disabled={locked}
            onChange={(value) => {
              setBinding(value);
              setError("");
            }}
          />
        )}
        {verifyEmail && (
          <>
            <div className="auth-field">
              <label htmlFor="signup-email">邮箱</label>
              <input
                ref={emailField}
                className="px-3.5"
                id="signup-email"
                type="email"
                name="email"
                required
                autoComplete="email"
                inputMode="email"
                autoCapitalize="none"
                spellCheck={false}
                placeholder="注册成功后自动绑定"
                maxLength={254}
                readOnly={locked}
                value={email}
                onChange={(event) => {
                  setEmail(event.target.value);
                  setEmailCode("");
                  setError("");
                }}
              />
            </div>
            <div className="auth-field">
              <label htmlFor="signup-code">邮箱验证码</label>
              <div className="signup-verification">
                <input
                  ref={codeField}
                  id="signup-code"
                  className="px-3.5"
                  name="email_code"
                  required
                  autoComplete="one-time-code"
                  inputMode="numeric"
                  placeholder="6 位数字"
                  maxLength={6}
                  value={emailCode}
                  readOnly={locked}
                  onChange={(event) => {
                    setEmailCode(event.target.value.replace(/\D/g, ""));
                    setError("");
                  }}
                />
                <button type="button" disabled={locked || waiting > 0} onClick={sendCode}>
                  {sending ? "发送中…" : waiting ? waiting + " 秒后重发" : resend ? "重新发送" : "发送验证码"}
                </button>
              </div>
              {waiting > 0 && resend?.sent && (
                <p role="status" className="text-xs text-[var(--auth-muted)]">
                  验证码已发送，15 分钟内有效
                </p>
              )}
            </div>
          </>
        )}
        {alert}
        {error && error === communityError && site?.telegram_bot ? (
          <TelegramRecheck bot={site.telegram_bot} />
        ) : (
          error &&
          registration &&
          bot &&
          site?.telegram_registration !== false && (
            <a
              className="auth-link"
              target="_blank"
              rel="noopener noreferrer"
              href={botLink(bot, "register")}
            >
              返回 Telegram 重新注册
            </a>
          )
        )}
        <GlassButton
          className="auth-submit"
          type="submit"
          size="lg"
          variant="tinted"
          disabled={sending}
          loading={busy}
          pendingLabel="正在创建"
        >
          {needsCode || ticket ? "注册并绑定" : "注册并登录"}
        </GlassButton>
      </form>
    </>
  );
}
