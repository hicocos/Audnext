export type RoomName = "channel" | "group";
export const roomNames: RoomName[] = ["channel", "group"];
export const roomLabel: Record<RoomName, string> = { channel: "频道", group: "群组" };

interface Room {
  enabled: boolean;
  label: string;
  url: string;
}
export interface SavedRoom extends Room {
  title: string;
  chat_id: number;
}
export interface CommunityPolicy {
  channel: SavedRoom | null;
  group: SavedRoom | null;
  prompt: string;
  notify: boolean;
  delete_after_days: number | null;
  grace_hours: number;
}
export interface CommunityStats {
  frozen: number;
  grace: number;
  deleting: number;
  pending: number;
  failed: number;
}
export interface RoomInput extends Room {
  target: string;
}
export interface CommunityDraft {
  revision: number;
  prompt: string;
  channel: RoomInput;
  group: RoomInput;
  notify: boolean;
  deletion: boolean;
  days: string;
  graceHours: string;
}
export function requiredRooms(policy?: CommunityPolicy) {
  return roomNames.filter((key) => policy?.[key]?.enabled);
}
export function initialCommunity(revision: number, saved?: CommunityPolicy): CommunityDraft {
  const room = (key: RoomName): RoomInput => {
    const value = saved?.[key];
    return {
      enabled: !!value?.enabled,
      target: value ? String(value.chat_id) : "",
      label: value?.label ?? "加入" + roomLabel[key],
      url: value?.url ?? "",
    };
  };
  return {
    revision,
    channel: room("channel"),
    group: room("group"),
    prompt: saved?.prompt ?? "请先加入下方所有必选社群，再回来检查加入状态。",
    notify: !!saved?.notify,
    deletion: !!saved?.delete_after_days,
    days: String(saved?.delete_after_days ?? 7),
    graceHours: String(saved?.grace_hours ?? 0),
  };
}

export function communityPayload(d: CommunityDraft) {
  const target = ({ enabled, label, url, target }: RoomInput) =>
    enabled || target.trim()
      ? { enabled, label: label.trim(), url: url.trim(), target: target.trim() }
      : null;
  const active = d.channel.enabled || d.group.enabled;
  return {
    revision: d.revision,
    prompt: d.prompt.trim(),
    channel: target(d.channel),
    group: target(d.group),
    notify: active && d.notify,
    grace_hours: active ? Number(d.graceHours) : 0,
    delete_after_days: active && d.deletion ? Number(d.days) : null,
  };
}
export function communityProblem(d: CommunityDraft) {
  const body = communityPayload(d);
  for (const key of roomNames) {
    const value = body[key];
    if (!value) continue;
    const room = roomLabel[key];
    if (!value.target) return "请填写" + room + "标识。";
    if (
      !/^(?:@[A-Za-z0-9_]{1,32}|(?:https:\/\/)?t\.me\/[A-Za-z0-9_]{1,32}\/?|-[1-9]\d{0,15})$/.test(
        value.target,
      ) ||
      (value.target.startsWith("-") && Number(value.target) < -(2 ** 52 - 1))
    )
      return room + "标识可填写 @用户名、公开链接或负数 ID。私密社群请使用 ID。";
    if (
      value.url &&
      !/^https:\/\/t\.me\/(?:[A-Za-z0-9_]{1,32}\/?|(?:\+|joinchat\/)[A-Za-z0-9_-]{8,128})$/.test(value.url)
    )
      return "请填写有效的 " + room + " Telegram 加入链接。";
    if (!value.label || [...value.label].length > 18) return room + "按钮文字需要 1 至 18 个字符。";
  }
  if (!body.prompt || [...body.prompt].length > 240) return "加入提示需要 1 至 240 个字符。";
  if (
    (body.channel?.enabled || body.group?.enabled) &&
    (!/^(0|[1-9]\d{0,2})$/.test(d.graceHours) || Number(d.graceHours) > 720)
  )
    return "退群宽限可填 0 至 720 小时的整数。";
  if (body.delete_after_days !== null && (!/^[1-9]\d?$/.test(d.days) || Number(d.days) > 90))
    return "宽限期可填 1 至 90 天的整数。";
  return "";
}
export function missingRooms(mask: number) {
  return mask === 3 ? "频道和群组" : mask === 2 ? "群组" : "频道";
}
