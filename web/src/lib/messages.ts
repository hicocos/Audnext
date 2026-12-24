import type { SiteMessage } from "./types";

export type Audience = "all" | "groups" | "users";

export interface MessageDraft {
  title: string;
  body: string;
  audience: Audience;
  target_ids: string[];
  include_future_users?: boolean;
}

export interface SentMessage extends SiteMessage {
  audience: Audience;
  targets: string[];
  sender: string;
  recipient_count: number;
  read_count: number;
  new_user_count: number;
  include_future_users: boolean;
  future_users_revision: number;
  recalled_at: string | null;
}

export const audiences = [
  { value: "all", label: "全站用户" },
  { value: "groups", label: "角色组" },
  { value: "users", label: "指定用户" },
] as const;

export function audienceName(audience: Audience, targets: string[]) {
  if (audience === "all") return "全站用户";
  return (audience === "groups" ? "角色组 · " : "指定用户 · ") + targets.join("、");
}

export function messageDraft(
  title: string,
  body: string,
  audience: Audience,
  selected: Map<string, string>,
  limit: number,
  includeFutureUsers = false,
): MessageDraft | undefined {
  const target_ids = audience === "all" ? [] : [...selected.keys()].sort();
  if (audience !== "all" && (!target_ids.length || target_ids.length > limit)) return;
  if (!title.trim() || !body.trim() || title.length > 100 || body.length > 4000) return;
  return {
    title: title.trim(), body: body.trim(), audience, target_ids,
    ...(audience === "all" && includeFutureUsers ? { include_future_users: true } : {}),
  };
}

// Only a confirmed combined action may retract a still-visible message.
export function messageActionPath(
  row: Pick<SentMessage, "message_id" | "recalled_at">,
  action: "recall" | "remove",
) {
  const path = "/admin/messages/" + row.message_id;
  if (action === "recall") return path;
  return path + "/history" + (row.recalled_at ? "" : "?recall=true");
}
