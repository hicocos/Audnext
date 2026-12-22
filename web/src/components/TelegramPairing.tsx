import { useEffect, useState } from "react";
import { Link } from "react-router";
import { ArrowUpRight, Link2, ShieldCheck } from "lucide-react";
import { CopyButton, GlassButton, GlassInput, GlassModal, RefreshButton } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";
import {
  bindingCode,
  botLink,
  telegramBindingPath,
  telegramPairEndpoint as endpoint,
  type TelegramPairStatus,
} from "@/lib/telegram";

type Code = { code: string; username: string; expires_at: string };
type Action = "issue" | "authorize" | "unlink";

export function useTelegramPairing() {
  return useAccountData<TelegramPairStatus>(endpoint);
}

export function TelegramPairing({
  status,
  operator = false,
  enabled = true,
  changed,
}: {
  status: ReturnType<typeof useTelegramPairing>;
  operator?: boolean;
  enabled?: boolean;
  changed?: (bound: boolean) => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const { data, error, loading, reload, update } = status;
  const [action, open] = useState<Action>();
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [generated, setGenerated] = useState<Code>();
  const [busy, setBusy] = useState(false);
  const [failure, fail] = useState("");
  const pending = !!generated && !data?.bound;
  useVisibleRefresh(
    !busy && !action,
    () => {
      if (!loading) reload();
    },
    pending ? 4000 : 30000,
    { onFocus: true, minInterval: 1500 },
  );
  useEffect(() => {
    if (!generated) return;
    if (data?.bound) {
      setGenerated(undefined);
      notify("已完成 Telegram 绑定", "success");
      return;
    }
    const timer = setTimeout(
      () => setGenerated(undefined),
      Math.max(0, Date.parse(generated.expires_at) - Date.now()),
    );
    return () => clearTimeout(timer);
  }, [generated, data?.bound, notify]);
  useEffect(() => {
    if (data) changed?.(data.bound);
  }, [data?.bound, changed]);
  function close() {
    setPassword("");
    setCode("");
    fail("");
    open(undefined);
  }
  async function submit() {
    if (!action || busy || !password || (action === "authorize" && !bindingCode(code))) return;
    setBusy(true);
    fail("");
    try {
      const result = await accountRequest<Code | { bound: boolean }>(endpoint, "POST", {
        action,
        password,
        ...(action === "authorize" ? { code: bindingCode(code) } : {}),
      });
      if ("code" in result) setGenerated(result);
      else {
        update((previous) => ({ ...previous, bound: result.bound, operator: operator && result.bound }));
        setGenerated(undefined);
        notify(result.bound ? "已授权 Telegram 工单管理" : "已解除 Telegram 绑定", "success");
        reload();
      }
      close();
    } catch (reason) {
      fail(describeError(reason));
      setPassword("");
    } finally {
      setBusy(false);
    }
  }
  const manage = operator ? "工单管理" : "Telegram";
  const title =
    action === "authorize"
      ? "授权我的 Telegram"
      : action === "unlink"
        ? "解除" + manage + "绑定"
        : "获取一次性绑定链接";
  if (!data)
    return (
      <div className="flex flex-wrap items-center gap-2 text-sm">
        {error || "正在读取绑定状态…"}
        {error && (
          <RefreshButton failed loading={loading} onClick={reload}>
            重试
          </RefreshButton>
        )}
      </div>
    );
  return (
    <div className="space-y-3 text-sm">
      {data.bound ? (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="leading-relaxed text-[var(--ink-secondary)]">
            {operator ? (data.operator ? "本账号已授权工单管理" : "本账号已绑定") : "已绑定 Telegram"}
            {data.registered_at && " · " + formatShortDateTime(data.registered_at)}
            {data.required && "。如需换绑，请联系管理员。"}
          </p>
          {!data.required && (
            <GlassButton size="sm" variant="ghost" onClick={() => open("unlink")}>
              {operator ? "撤销授权" : "解除绑定"}
            </GlassButton>
          )}
        </div>
      ) : (
        <>
          <p className="leading-relaxed text-[var(--ink-secondary)]">
            {operator
              ? "请用自己的 Telegram 私聊机器人获取绑定码。授权仅允许处理求书工单，账号管理仍在网页完成。"
              : "绑定后可以在私聊中查询账号、收听进度和工单。每个 Telegram 账号仅可绑定一个网站账号。"}
          </p>
          {pending && generated && (
            <div className="space-y-2 rounded-xl bg-[var(--glass-bg-subtle)] p-3">
              <p>链接有效至 {formatShortDateTime(generated.expires_at)}，仅限本人使用，请勿转发。</p>
              <div className="flex flex-wrap items-center gap-3">
                <a
                  className="inline-flex items-center gap-1 font-medium text-[var(--accent-strong)]"
                  href={botLink(generated.username, "bind") + "_" + generated.code}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  打开 Telegram 完成绑定 <ArrowUpRight size={15} />
                </a>
                <CopyButton value={"/bind " + generated.code} size="sm">
                  复制绑定命令
                </CopyButton>
                <RefreshButton failed={!!error} loading={loading} onClick={reload}>
                  检查绑定
                </RefreshButton>
              </div>
            </div>
          )}
          <div className="flex flex-wrap items-center gap-3">
            {!operator && data.running && (
              <Link className="glass-button button-tinted button-sm" to={telegramBindingPath}>
                <Link2 size={15} aria-hidden />绑定 Telegram
              </Link>
            )}
            {operator && data.username && enabled && data.running && (
              <a
                className="tg-link"
                href={botLink(data.username, "bind")}
                target="_blank"
                rel="noopener noreferrer"
              >
                获取绑定码 <ArrowUpRight size={15} />
              </a>
            )}
            {!data.required && (
              <GlassButton
                size="sm"
                variant={operator ? "tinted" : "ghost"}
                disabled={!enabled || !data.running || loading}
                onClick={() => open(operator ? "authorize" : "issue")}
              >
                {operator && <ShieldCheck size={15} />}
                {operator ? "验证并授权" : pending ? "重新生成" : "生成一次性链接"}
              </GlassButton>
            )}
          </div>
        </>
      )}
      {error && (
        <p role="alert" className="text-[var(--danger)]">
          {error}
        </p>
      )}
      <GlassModal open={!!action} title={title} size="sm" onClose={() => !busy && close()}>
        <form
          className="space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          {action === "authorize" && (
            <>
              <p className="text-sm leading-relaxed">
                仅填写自己在 @{data.username} 获取的绑定码。请勿使用他人提供的验证码。
              </p>
              <GlassInput
                label="Telegram 绑定码"
                value={code}
                autoComplete="off"
                required
                maxLength={32}
                onChange={(event) => setCode(event.target.value)}
              />
            </>
          )}
          {action === "unlink" && (
            <p className="text-sm leading-relaxed">
              解绑后，私聊自助及通知将停止，未使用的 Telegram 密码重置链接失效。网站账号和收听记录会保留。
            </p>
          )}
          <GlassInput
            label="当前网站密码"
            type="password"
            value={password}
            required
            autoComplete="current-password"
            maxLength={1024}
            disabled={busy}
            onChange={(event) => setPassword(event.target.value)}
          />
          {failure && (
            <p role="alert" className="text-sm text-[var(--danger)]">
              {failure}
            </p>
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <GlassButton disabled={busy} onClick={close}>
              取消
            </GlassButton>
            <GlassButton
              variant={action === "unlink" ? "danger" : "tinted"}
              type="submit"
              loading={busy}
              disabled={!password || (action === "authorize" && !bindingCode(code))}
            >
              {action === "authorize" ? "确认授权" : action === "unlink" ? "确认解除" : "生成绑定链接"}
            </GlassButton>
          </div>
        </form>
      </GlassModal>
    </div>
  );
}
