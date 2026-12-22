import { useState, type FormEvent } from "react";
import { Link } from "react-router";
import { ArrowLeft, ArrowUpRight, CheckCircle2, Link2, Send, ShieldCheck } from "lucide-react";
import { GlassButton, GlassCard, GlassInput, RefreshButton } from "@/components/glass";
import { useTelegramPairing } from "@/components/TelegramPairing";
import { useApp } from "@/contexts/AppContext";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { ApiError, describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";
import { bindingCode, botLink, telegramPairEndpoint } from "@/lib/telegram";

const security = "/reader/personal?tab=security";

export function TelegramBindingPage() {
  const { profile } = useApp();
  return (
    <div className="mx-auto max-w-lg space-y-4 sm:pt-6">
      <Link
        to="/reader/personal"
        className="inline-flex min-h-10 items-center gap-1 text-sm font-medium text-[var(--ink-secondary)]"
      >
        <ArrowLeft size={16} aria-hidden />我的
      </Link>
      <GlassCard className="space-y-5">
        <div className="flex items-center gap-3">
          <span className="grid size-12 shrink-0 place-items-center rounded-2xl bg-[var(--accent-soft)] text-[var(--accent)]">
            <Send size={23} aria-hidden />
          </span>
          <div className="min-w-0">
            <h1 className="page-heading">绑定 Telegram</h1>
            <p className="mt-1 text-sm text-[var(--ink-secondary)]">
              当前账号 <strong className="break-all text-[var(--ink-primary)]">{profile?.username}</strong>
            </p>
          </div>
        </div>
        {profile?.administrator ? (
          <div className="space-y-4 text-sm">
            <p>管理员无需绑定读者账号。如需在 Telegram 处理工单，请在管理后台单独授权。</p>
            <Link className="glass-button button-tinted button-md" to="/admin/telegram?tab=operations">
              前往工单授权 <ArrowUpRight size={16} aria-hidden />
            </Link>
          </div>
        ) : (
          <ReaderBinding />
        )}
      </GlassCard>
    </div>
  );
}

function ReaderBinding() {
  const { accountRequest, profile } = useApp();
  const { data, error, loading, reload, update } = useTelegramPairing();
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  const [failure, setFailure] = useState("");
  const [busy, setBusy] = useState(false);
  useVisibleRefresh(
    !busy && !data?.bound,
    () => {
      if (!loading) reload();
    },
    30_000,
    { onFocus: true, minInterval: 1500 },
  );

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy || !data?.running || data.bound || !password) return;
    const normalized = bindingCode(code);
    if (!normalized) {
      setFailure("请粘贴机器人提供的 12 位绑定码，可以包含短横线。");
      document.getElementById("telegram-binding-code")?.focus();
      return;
    }
    setBusy(true);
    setFailure("");
    try {
      const result = await accountRequest<{ bound: boolean }>(telegramPairEndpoint, "POST", {
        action: "bind",
        code: normalized,
        password,
      });
      if (!result.bound) throw new Error("未能确认绑定状态，请重新检查。");
      setCode("");
      update((previous) => ({ ...previous, bound: true }));
      reload();
    } catch (reason) {
      if (reason instanceof ApiError && reason.code === "TELEGRAM_PROOF_INVALID") {
        setCode("");
        document.getElementById("telegram-binding-code")?.focus();
      }
      setFailure(describeError(reason));
      // A concurrent binding or a lost response may already have completed it.
      reload();
    } finally {
      setPassword("");
      setBusy(false);
    }
  }

  if (!data)
    return error ? (
      <div className="flex flex-wrap items-center gap-3 text-sm">
        <p role="alert">{error}</p>
        <RefreshButton failed loading={loading} onClick={reload}>重试</RefreshButton>
      </div>
    ) : (
      <p role="status" className="text-sm">正在读取绑定状态…</p>
    );
  if (data.bound)
    return (
      <div className="space-y-4 text-sm">
        <div role="status" className="space-y-2">
          <p className="flex items-center gap-2 text-base font-semibold text-[var(--positive)]">
            <CheckCircle2 size={20} aria-hidden />已绑定 Telegram
          </p>
          {data.registered_at && <p>绑定时间 · {formatShortDateTime(data.registered_at)}</p>}
          <p className="text-[var(--ink-secondary)]">
            {data.required ? "如需换绑，请联系管理员。" : "可在设备安全中管理绑定和通知。"}
          </p>
        </div>
        <div className="flex flex-wrap gap-3">
          <Link className="glass-button button-tinted button-md" to="/reader">返回首页</Link>
          <Link className="glass-button button-glass button-md" to={security}>管理绑定</Link>
        </div>
      </div>
    );
  if (!data.running || !data.username)
    return <p role="status" className="text-sm">本站暂未开放 Telegram 绑定，请联系管理员。</p>;
  return (
    <form className="space-y-4" onSubmit={submit}>
      <a
        href={botLink(data.username, "bind")}
        className="flex items-center gap-3 rounded-xl bg-[var(--accent-soft)] p-3.5 text-sm text-[var(--accent-strong)]"
        target="_blank"
        rel="noopener noreferrer"
      >
        <div className="min-w-0 flex-1">
          <span className="font-semibold">获取绑定码</span>
          <span className="ml-2 inline-block text-xs">10 分钟内有效</span>
          <p className="mt-1 text-xs">前往 <span className="break-all">@{data.username}</span> 私聊复制</p>
        </div>
        <ArrowUpRight size={18} aria-hidden />
      </a>
      <input type="hidden" name="username" autoComplete="username" value={profile?.username} />
      <GlassInput
        id="telegram-binding-code"
        label="Telegram 绑定码"
        placeholder="粘贴 12 位绑定码"
        autoComplete="off"
        autoCapitalize="characters"
        autoCorrect="off"
        spellCheck={false}
        maxLength={32}
        required
        readOnly={busy}
        value={code}
        onChange={(event) => {
          setCode(event.target.value);
          setFailure("");
        }}
      />
      <GlassInput
        label="当前网站密码"
        type="password"
        name="password"
        autoComplete="current-password"
        placeholder="输入密码确认是你本人"
        required
        maxLength={2048}
        readOnly={busy}
        value={password}
        onChange={(event) => {
          setPassword(event.target.value);
          setFailure("");
        }}
      />
      {failure && <p role="alert" className="text-sm text-[var(--danger)]">{failure}</p>}
      <GlassButton type="submit" size="lg" variant="tinted" loading={busy} pendingLabel="正在绑定" className="w-full">
        <Link2 size={18} aria-hidden />确认绑定
      </GlassButton>
      <p className="flex items-start gap-2 text-xs leading-relaxed text-[var(--ink-secondary)]">
        <ShieldCheck size={16} aria-hidden className="mt-0.5 shrink-0" />
        只使用本人从机器人获取的绑定码。请勿转发绑定码或向机器人发送密码。
      </p>
    </form>
  );
}
