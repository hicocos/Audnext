import type { CommunityPolicy, CommunityStats } from "./telegramCommunity";
import type { TelegramMenu, TelegramContext } from "./telegramMenu";

export interface TelegramSettings {
  community?: CommunityPolicy;
  community_stats?: CommunityStats;
  menu: TelegramMenu;
  defaults: TelegramMenu;
  context: TelegramContext;
  subscribed: number;
  revision: number;
  enabled: boolean;
  configured: boolean;
  key_available: boolean;
  readable: boolean;
  username: string | null;
  bound: number;
  unbound: number;
  has_invites: boolean;
  online: boolean;
  last_poll_at: string | null;
  last_command_at: string | null;
  last_sent_at: string | null;
  last_error: string | null;
  retry_at: string | null;
  commands: number;
  sent: number;
}

export interface TelegramTicket {
  ticket: string;
  init_data?: string;
}
export type TelegramProof = TelegramTicket | { code: string };
export interface TelegramDraft {
  username: string;
  invited: boolean;
  expires_at: string;
}
export type TelegramEntry = { kind: "bind" } | { kind: "register"; proof?: TelegramTicket };

export function takeTelegramLink(): TelegramEntry | undefined {
  return (
    window as Window & { __audnextTakeTelegram?: () => TelegramEntry | undefined }
  ).__audnextTakeTelegram?.();
}

export function botLink(bot: string, action: "register" | "bind" | "menu") {
  return `https://t.me/${encodeURIComponent(bot)}?start=${action}`;
}

export function bindingCode(raw: string) {
  const value = raw.replace(/[\s-]/g, "").toUpperCase();
  return /^[2-9A-HJ-NP-Z]{12}$/.test(value) ? value : "";
}

export function validBotToken(value: string) {
  return /^[1-9]\d{0,15}:[a-zA-Z0-9_-]{24,128}$/.test(value) && Number(value.split(":")[0]) <= 2 ** 52 - 1;
}
