import { Send } from "lucide-react";
import { botLink } from "@/lib/telegram";

export function TelegramRecheck({ bot }: { bot: string }) {
  return (
    <a className="auth-link" href={botLink(bot, "menu")} target="_blank" rel="noopener noreferrer">
      <Send size={15} aria-hidden="true" />
      返回机器人检查加入状态
    </a>
  );
}

interface Props {
  bot: string;
  value: string;
  disabled: boolean;
  onChange: (value: string) => void;
}

export function TelegramCode({ bot, value, disabled, onChange }: Props) {
  return (
    <div className="auth-field">
      <div className="flex items-center justify-between gap-2">
        <label htmlFor="auth-telegram">Telegram 绑定码</label>
        <a className="auth-link" href={botLink(bot, "bind")} target="_blank" rel="noopener noreferrer">
          <Send size={15} aria-hidden="true" />
          获取绑定码
        </a>
      </div>
      <input
        id="auth-telegram"
        className="px-3.5"
        required
        autoComplete="off"
        placeholder="粘贴 12 位绑定码"
        spellCheck={false}
        maxLength={32}
        autoCorrect="off"
        autoCapitalize="characters"
        value={value}
        readOnly={disabled}
        onChange={(e) => onChange(e.target.value)}
      />
    </div>
  );
}
