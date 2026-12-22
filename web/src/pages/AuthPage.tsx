import { CaptchaError, guardedRequest } from "@/lib/geetest";
import { TelegramCode, TelegramRecheck } from "@/components/auth/TelegramCode";
import { SetupForm } from "@/components/auth/SetupForm";
import {
  bindingCode,
  botLink,
  takeTelegramLink,
  telegramBindingPath,
  type TelegramTicket,
} from "@/lib/telegram";
import { Waveform } from "@/components/Waveform";
import { lazy, Suspense, useEffect, useRef, useState, type FormEvent } from "react";
import { ArrowLeft, CheckCircle2, KeyRound, LockKeyhole, Moon, Sun, UserRound } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { useActionResult } from "@/hooks/useActionResult";
import { PasswordToggle } from "@/components/glass/PasswordToggle";
import { takeCapturedInviteLink } from "@/lib/format";
import type { MembershipInfo, PointsReceipt } from "@/lib/types";
import { GlassButton } from "@/components/glass/GlassButton";
import { GlassInput } from "@/components/glass/GlassFields";
import { BrandMark, siteTitle } from "@/components/Brand";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { MaintenanceNotice, SiteLinks } from "@/components/SiteInfo";
import "@/styles/auth.css";

type AuthMode = "login" | "register" | "recover";

const Registration = lazy(() =>
  import("@/components/auth/Registration").then((m) => ({ default: m.Registration })),
);
const RenewalCode = lazy(() => import("@/components/RenewalCode").then((m) => ({ default: m.RenewalCode })));
const MembershipRenewalCard = lazy(() =>
  import("@/components/MembershipRenewalCard").then((m) => ({ default: m.MembershipRenewalCard })),
);

// Concentric rings are decorative. Keep their geometry stable through input,
// theme and authentication state changes.
const rings = [20, 26, 32, 38].map((count, i) => {
  const radius = 33 + i * 8;
  return (
    <g key={count}>
      {Array.from({ length: count }, (_, n) => {
        const angle = (n * 2 * Math.PI) / count + i;
        return (
          <circle
            key={n}
            cx={60 + Math.cos(angle) * radius}
            cy={60 + Math.sin(angle) * radius}
            r={1.05 - i * 0.06}
            opacity={0.75 - i * 0.15}
          />
        );
      })}
    </g>
  );
});

function HaloMark() {
  return (
    <div className="auth-halo" aria-hidden="true">
      <svg viewBox="0 0 120 120" className="auth-orbit" fill="currentColor">
        {rings}
      </svg>
      <BrandMark className="auth-emblem" />
    </div>
  );
}

function FormFailure() {
  return (
    <div className="space-y-4">
      <p role="alert">表单加载失败，请检查网络后重新加载。</p>
      <GlassButton variant="tinted" onClick={() => window.location.reload()}>
        重新加载
      </GlassButton>
    </div>
  );
}

function GraceRenewal() {
  const { graceSession, clearGraceSession, site } = useApp();
  const { notify } = useToast();
  const [membership, setMembership] = useState(graceSession?.membership ?? null);
  if (!graceSession) return null;
  const { username } = graceSession;
  return (
    <div className="space-y-5">
      <h1>账号已到期</h1>
      <p className="text-sm text-[var(--ink-secondary)]">
        账号「{username}」仍在宽限期内，可使用续期码{membership?.enabled ? "或积分" : ""}恢复访问。
      </p>
      <ErrorBoundary fallback={<FormFailure />}>
        <RenewalCode
          username={username}
          onRedeemed={(message) => {
            clearGraceSession();
            notify(message + "，请重新登录", "success");
          }}
        />
        <MembershipRenewalCard
          grace
          membership={membership}
          onReload={async (password) =>
            password
              ? guardedRequest<MembershipInfo>(site, "login", "/auth/membership-points", {
                  username,
                  password,
                })
              : null
          }
          onRenew={(quote, password, key) =>
            guardedRequest<PointsReceipt>(
              site,
              "login",
              "/auth/renew-membership",
              { username, password, ...quote },
              key,
            )
          }
          onUpdate={setMembership}
          onGraceRenewed={(message) => {
            clearGraceSession();
            notify(message, "success");
          }}
        />
      </ErrorBoundary>
      <GlassButton variant="ghost" className="w-full" onClick={clearGraceSession}>
        <ArrowLeft size={16} />
        返回登录
      </GlassButton>
    </div>
  );
}

export function AuthPage() {
  const {
    site,
    sitePending,
    registrationMode,
    resolvedTheme,
    toggleQuickTheme,
    login,
    refreshSite,
    graceSession,
  } = useApp();
  const { notify } = useToast();
  const [mode, setMode] = useState<AuthMode>("login");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [reveal, setReveal] = useState(false);
  const [inviteLink, setInviteLink] = useState<{ value: string; version: number }>();
  const [ticket, setTicket] = useState<TelegramTicket>();
  const [communityError, setCommunityError] = useState("");
  const [bind, setBind] = useState(() => window.location.hash === "#" + telegramBindingPath);
  const [codeInput, setCodeInput] = useState("");
  const [recoverCode, setRecoverCode] = useState("");
  const [result, report] = useActionResult();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);
  const canRegister = registrationMode === "open" || registrationMode === "invite";
  const registering = mode === "register";
  const recovering = mode === "recover";
  const bot = site?.telegram_service ?? site?.telegram_bot;
  const binding = mode === "login" && !!bot && bind;
  const inviteRequired = registrationMode === "invite";
  const siteName = siteTitle(site?.name);
  const setup = !!site?.setup_required;
  const title = recovering
    ? "重设密码"
    : binding
      ? "绑定 Telegram"
      : siteName.length <= 9
        ? "登录" + siteName
        : "登录书库";

  function changeMode(next: AuthMode) {
    if (busy) return;
    report();
    setError("");
    setMessage("");
    setPassword("");
    setReveal(false);
    setRecoverCode("");
    setTicket(undefined);
    setCodeInput("");
    setBind(false);
    setInviteLink(undefined);
    setMode(next);
    requestAnimationFrame(() => heading.current?.focus({ preventScroll: true }));
  }

  useEffect(() => {
    // The public site rules and refresh cookie are fetched concurrently. Leave the
    // scrubbed invite in memory until the registration policy actually arrives.
    const consume = () => {
      // An incoming link during sign-in belongs to the resulting session.
      // Leave it pending until this attempt succeeds or the form is idle.
      if (busy || registrationMode === "unavailable") return;
      const entry = takeTelegramLink();
      const code = takeCapturedInviteLink();
      if (code === undefined && !entry) return;
      setPassword("");
      setReveal(false);
      setMessage("");
      setError("");
      setTicket(undefined);
      setCodeInput("");
      setBind(false);
      setRecoverCode("");
      if (entry) {
        setInviteLink(undefined);
        setMode("login");
        if (entry.kind === "reset") {
          if (!entry.code) return setError("重置链接不完整，请回到 Telegram 重新获取。");
          setMode("recover");
          setRecoverCode(entry.code);
          setMessage("已填入 Telegram 一次性重置码。请核对用户名并设置新密码。");
          return;
        }
        if (!bot) return setError("本站暂未开启 Telegram 绑定，请直接登录。");
        if (entry.kind === "bind") {
          setBind(true);
          return;
        }
        if (!entry.proof) return setError("注册链接不完整，请回到机器人重新获取。");
        if (!canRegister) return setError("站点暂未开放注册，请联系管理员。");
        setMode("register");
        setTicket(entry.proof);
        return;
      }
      if (code === undefined) return;
      if (!canRegister) {
        setError("站点暂未开放注册，请联系管理员。");
        return;
      }
      setMode("register");
      setInviteLink((previous) => ({ value: code, version: (previous?.version ?? 0) + 1 }));
    };
    consume();
    window.addEventListener("audiobook-invite-link", consume);
    return () => window.removeEventListener("audiobook-invite-link", consume);
  }, [busy, canRegister, registrationMode, bot]);

  useEffect(() => {
    if (registering && !canRegister && registrationMode !== "unavailable") {
      setMode("login");
      setInviteLink(undefined);
      setTicket(undefined);
      setPassword("");
      setMessage("");
      setError("站点暂时停止注册。");
    }
  }, [registering, canRegister, registrationMode]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    report();
    setError("");
    setMessage("");
    const name = username.trim();
    const minimum = recovering ? 9 : 1;
    if (!name || [...name].length > 128) return setError("账号名须为 1 至 128 个字符。");
    if ([...password].length < minimum || [...password].length > 1024)
      return setError(`密码须为 ${minimum} 至 1024 个字符。`);
    if (recovering && /\p{Script=Han}/u.test(password)) return setError("新密码不能包含中文");
    if (recovering && !/^[A-Za-z0-9_-]{43}$/.test(recoverCode.trim()))
      return setError("请输入管理员提供的完整恢复码。");
    const code = bindingCode(codeInput);
    if (binding && !code) return setError("请填写机器人提供的 12 位绑定码。");
    setBusy(true);
    setPassword("");
    setReveal(false);
    try {
      if (recovering) {
        await guardedRequest(site, "recover", "/auth/recover", {
          username: name,
          code: recoverCode.trim(),
          password,
        });
        setRecoverCode("");
        setMessage("密码已重设，请使用新密码登录。");
      } else {
        return await login({ username: name, password, telegram: binding ? { code } : undefined });
      }
      setUsername(name);
      setMode("login");
    } catch (reason) {
      if (!recovering && reason instanceof ApiError && reason.code.startsWith("TELEGRAM_")) {
        setPassword(password);
        if (reason.code.startsWith("TELEGRAM_COMMUNITY_")) {
          const text = describeError(reason);
          setCommunityError(text);
          setError(text);
          return;
        }
        setCodeInput("");
        const required = reason.code !== "TELEGRAM_ALREADY_BOUND";
        setBind(required);
        if (required) requestAnimationFrame(() => document.getElementById("auth-telegram")?.focus());
        setError(
          reason.code === "TELEGRAM_BINDING_REQUIRED"
            ? "此账号须先绑定 Telegram。获取绑定码后，点击「绑定并登录」即可继续。"
            : describeError(reason),
        );
        return;
      }
      if (reason instanceof CaptchaError) setPassword(password);
      report("error");
      if (recovering && reason instanceof ApiError && [401, 409].includes(reason.status)) {
        setError("账号或恢复码无效，请联系管理员获取新的恢复码。");
        setRecoverCode("");
      } else {
        setError(describeError(reason));
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <main
      className="auth-page"
      data-mode={setup ? "setup" : graceSession ? "renew" : binding ? "bind" : mode}
    >
      <div className="auth-atmosphere" aria-hidden="true">
        <Waveform />
      </div>
      <header className="auth-header">
        <GlassButton
          size="icon"
          variant="ghost"
          onClick={toggleQuickTheme}
          aria-label={resolvedTheme === "light" ? "切换深色模式" : "切换浅色模式"}
        >
          {resolvedTheme === "light" ? <Moon size={19} /> : <Sun size={20} />}
        </GlassButton>
      </header>
      <div className="auth-stage">
        <section className="auth-tray" aria-label="账号">
          <div className="auth-card">
            <HaloMark />
            <MaintenanceNotice />
            {setup ? (
              <SetupForm
                onLoginNeeded={(name, message) => {
                  changeMode("login");
                  setUsername(name);
                  setMessage(message);
                  void refreshSite();
                }}
              />
            ) : graceSession ? (
              <Suspense fallback={<p role="status">正在加载续期信息…</p>}>
                <GraceRenewal />
              </Suspense>
            ) : registering ? (
              <ErrorBoundary fallback={<FormFailure />}>
                <Suspense fallback={<p role="status">正在加载注册表单…</p>}>
                  <Registration
                    key={inviteLink?.version ?? 0}
                    link={inviteLink?.value}
                    ticket={ticket}
                    busy={busy}
                    setBusy={setBusy}
                    onLoginNeeded={(name) => {
                      setUsername(name);
                      setTicket(undefined);
                      setInviteLink(undefined);
                      setMode("login");
                      setMessage("账号已创建，请使用刚设置的密码登录。");
                    }}
                  />
                </Suspense>
              </ErrorBoundary>
            ) : (
              <>
                <h1 ref={heading} tabIndex={-1}>
                  {title}
                </h1>
                <p className="auth-subtitle">
                  {recovering
                    ? "使用管理员或 Telegram 机器人提供的一次性恢复码。"
                    : binding
                      ? "使用已有网站账号绑定并登录，无需邀请码"
                      : siteName.length > 9
                        ? siteName
                        : "同步收听进度、书签和收藏"}
                </p>
                {message && (
                  <p role="status" className="mb-4 flex items-start gap-2 text-sm text-[var(--positive)]">
                    <CheckCircle2 size={17} className="mt-0.5" />
                    {message}
                  </p>
                )}
                <form key={mode} onSubmit={submit} className="auth-form">
                  <div className="auth-field">
                    <label className={mode === "login" ? "sr-only" : undefined} htmlFor="auth-name">
                      账号
                    </label>
                    <div className="auth-input">
                      <UserRound size={17} aria-hidden="true" />
                      <input
                        id="auth-name"
                        name="username"
                        required
                        autoComplete="username"
                        autoCapitalize="none"
                        autoCorrect="off"
                        spellCheck={false}
                        enterKeyHint="next"
                        maxLength={256}
                        placeholder="请输入账号"
                        readOnly={busy}
                        value={username}
                        onChange={(e) => setUsername(e.target.value)}
                      />
                    </div>
                  </div>
                  {recovering && (
                    <GlassInput
                      label="密码恢复码"
                      readOnly={busy}
                      name="code"
                      type="password"
                      autoComplete="off"
                      required
                      placeholder="输入一次性恢复码"
                      value={recoverCode}
                      onChange={(e) => setRecoverCode(e.target.value)}
                    />
                  )}
                  <div className="auth-field">
                    <label className={mode === "login" ? "sr-only" : undefined} htmlFor="auth-pass">
                      {recovering ? "新密码" : "密码"}
                    </label>
                    <div className="auth-input">
                      <LockKeyhole size={17} aria-hidden="true" />
                      <input
                        id="auth-pass"
                        type={reveal ? "text" : "password"}
                        name="password"
                        required
                        autoComplete={mode === "login" ? "current-password" : "new-password"}
                        autoCapitalize="none"
                        autoCorrect="off"
                        spellCheck={false}
                        maxLength={2048}
                        minLength={recovering ? 9 : 1}
                        placeholder={recovering ? "至少 9 个字符" : "请输入密码"}
                        readOnly={busy}
                        value={password}
                        onChange={(e) => setPassword(e.target.value)}
                      />
                      <PasswordToggle fieldId="auth-pass" shown={reveal} onChange={setReveal} />
                    </div>
                  </div>
                  {binding && bot && (
                    <TelegramCode
                      bot={bot}
                      disabled={busy}
                      value={codeInput}
                      onChange={(value) => {
                        setCodeInput(value);
                        setError("");
                      }}
                    />
                  )}
                  {binding && (
                    <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">
                      绑定码 10 分钟内有效，仅限本人使用。请勿向机器人发送密码。
                    </p>
                  )}
                  {error && (
                    <p role="alert" className="text-sm leading-relaxed text-[var(--danger)]">
                      {error}
                    </p>
                  )}
                  {error && error === communityError && site?.telegram_bot && (
                    <TelegramRecheck bot={site.telegram_bot} />
                  )}
                  <GlassButton
                    type="submit"
                    variant="tinted"
                    size="lg"
                    loading={busy}
                    pendingLabel={recovering ? "正在重设" : "正在登录"}
                    result={result}
                    errorLabel="请重试"
                    className="auth-submit"
                  >
                    {recovering ? "重设密码" : binding ? "绑定并登录" : "登录"}
                  </GlassButton>
                  {mode === "login" && (
                    <div className="auth-options" data-telegram={!!bot || undefined}>
                      {bot && (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => {
                            setBind(!bind);
                            setCodeInput("");
                            setError("");
                          }}
                        >
                          {binding ? "返回普通登录" : "首次绑定 Telegram"}
                        </button>
                      )}
                      <button type="button" disabled={busy} onClick={() => changeMode("recover")}>
                        <KeyRound size={16} aria-hidden="true" />
                        忘记密码？
                      </button>
                    </div>
                  )}
                </form>
              </>
            )}
          </div>
          {!graceSession && !setup && (
            <div className="auth-tail">
              {mode !== "login" ? (
                <button className="auth-link" disabled={busy} onClick={() => changeMode("login")}>
                  <ArrowLeft size={16} aria-hidden="true" />
                  返回登录
                </button>
              ) : canRegister ? (
                <>
                  {bot && site?.telegram_registration !== false ? (
                    <a
                      className="auth-link"
                      target="_blank"
                      rel="noopener noreferrer"
                      href={botLink(bot, "register")}
                    >
                      Telegram 注册
                    </a>
                  ) : (
                    <span>还没有账号？</span>
                  )}
                  <button disabled={busy} className="auth-link" onClick={() => changeMode("register")}>
                    {bot ? "网页注册" : inviteRequired ? "使用邀请码注册" : "创建新账号"}
                  </button>
                </>
              ) : registrationMode === "unavailable" ? (
                <button
                  className="auth-link"
                  disabled={sitePending}
                  onClick={async () => {
                    if ((await refreshSite()) === "unavailable")
                      notify("站点信息暂时无法获取，请稍后再试", "error");
                  }}
                >
                  {sitePending ? "正在读取站点信息…" : "重新读取注册状态"}
                </button>
              ) : (
                <span>{registrationMode === "maintenance" ? "维护期间暂停注册" : "当前未开放注册"}</span>
              )}
            </div>
          )}
        </section>
        <SiteLinks />
      </div>
      <div className="auth-bottom" aria-hidden="true" />
    </main>
  );
}
