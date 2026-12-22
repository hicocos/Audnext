import { useCallback, useEffect, useState } from "react";
import { useLocation, useNavigate } from "react-router";
import { Send } from "lucide-react";
import { GlassButton, GlassModal } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { identityScope } from "@/lib/api";
import {
  shouldSuggestBinding,
  telegramBindingPath,
  telegramPairEndpoint,
  telegramReminderKey,
  type TelegramPairStatus,
} from "@/lib/telegram";

export function TelegramBindingReminder() {
  const { identity, site, profile } = useApp();
  const { pathname } = useLocation();
  const navigate = useNavigate();
  const onBindingPage = pathname === telegramBindingPath;
  const bot = site?.telegram_bot;
  const scope = bot && identity && !profile?.administrator ? identityScope(identity) + ":" + bot : "";
  const [seen, setSeen] = useState(() => {
    try {
      return sessionStorage.getItem(telegramReminderKey);
    } catch {
      return null;
    }
  });
  const dismiss = useCallback(() => {
    if (!scope || seen === scope) return;
    setSeen(scope);
    try {
      sessionStorage.setItem(telegramReminderKey, scope);
    } catch {
      // Dismiss for the current page even when browser storage is disabled.
    }
  }, [scope, seen]);
  useEffect(() => {
    if (onBindingPage) dismiss();
  }, [onBindingPage, dismiss]);

  const check = !!scope && seen !== scope && !onBindingPage;
  const { data, error, loading, reload } = useAccountData<TelegramPairStatus>(
    check ? telegramPairEndpoint : null,
  );
  const open = check && shouldSuggestBinding(bot, !!profile?.administrator, data);
  useVisibleRefresh(
    open || !!error,
    () => {
      if (!loading) reload();
    },
    30_000,
    { onFocus: true, minInterval: 1500 },
  );
  if (!open) return null;
  return (
    <GlassModal
      open
      title="尚未绑定 Telegram"
      size="sm"
      onClose={dismiss}
      footer={
        <>
          <GlassButton variant="ghost" onClick={dismiss}>稍后再说</GlassButton>
          <GlassButton
            variant="tinted"
            onClick={() => {
              dismiss();
              navigate(telegramBindingPath);
            }}
          >
            <Send size={16} aria-hidden />去绑定
          </GlassButton>
        </>
      }
    >
      <div className="space-y-3 text-sm leading-relaxed">
        <p>当前账号 <strong className="break-all">{profile?.username}</strong></p>
        <p>本站要求新注册读者绑定 Telegram。你的账号可以继续使用，也可以现在绑定，无需退出登录。</p>
        <p className="text-[var(--ink-secondary)]">
          绑定后可在机器人私聊中查询收听进度。稍后可从「我的」进入绑定页。
        </p>
      </div>
    </GlassModal>
  );
}
