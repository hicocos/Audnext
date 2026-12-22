import type { AccountRequestFn, InviteProgress } from "./types";

export type CodeKind = "invite" | "renewal";
export type CodeAction = "disable" | "enable" | "revoke" | "delete";
export const kindLabels = { invite: "邀请码", renewal: "续期码" };
export const states = {
  active: "可用",
  disabled: "已停用",
  used: "已用完",
  expired: "已过期",
  revoked: "已撤销",
};
export type CodeStatus = keyof typeof states;
export const actions = { disable: "停用", enable: "启用", revoke: "撤销", delete: "删除" };
export const endpoint = "/admin/codes";

export interface CodeBatch extends InviteProgress {
  kind: CodeKind;
  membership_days: number | null;
  group_name: string | null;
  target: string | null;
  restricted: boolean;
  pending: boolean;
  mine: boolean;
  issuer: string;
  note: string;
  created_at: string;
  expires_at: string | null;
  max_uses: number;
  per_user_limit: number;
  uses: number;
}
export interface BatchSummary extends CodeBatch {
  total: number;
  active: number;
  disabled: number;
  unused: number;
  capacity: number;
}
export interface CodeEntry extends CodeBatch {
  code_id: string;
  position: number;
  revision: number;
  status: CodeStatus;
  suffix: string | null;
}
export type Selection = { kind: CodeKind } & (
  { batch_id: string; ids?: never } | { ids: string[]; batch_id?: never }
);
export interface Ledger {
  items: (CodeEntry | BatchSummary)[];
  statistics: Record<CodeStatus | "total" | "redemptions" | "matches" | "batches", number>;
  page: number;
  total: number;
  total_pages: number;
}
export function grantLabel(batch: Pick<CodeBatch, "membership_days" | "kind">) {
  if (batch.membership_days === null) return batch.kind === "invite" ? "长期会员" : "转为长期会员";
  return (batch.kind === "renewal" ? "延长 " : "") + batch.membership_days + " 天";
}
export function targetLabel(b: CodeBatch) {
  return b.target || (b.restricted ? "指定账号已注销" : b.kind === "invite" ? "新读者" : "限时会员");
}
export function maskedCode(row: CodeEntry) {
  return row.suffix
    ? (row.kind === "renewal" ? "R-" : "") + "••••-••••-" + row.suffix
    : "历史码 · " + row.code_id.slice(0, 8);
}
export function supports(item: CodeEntry, action: CodeAction) {
  if (item.pending) return false;
  if (action === "delete") return item.uses === 0;
  if (action === "revoke") return item.status === "active" || item.status === "disabled";
  return item.status === (action === "enable" ? "disabled" : "active");
}
export function inviteLink(code: string, origin: string) {
  return origin + "/app/#invite=" + code;
}
export function renewalValue(raw: string) {
  const v = raw.trim().toUpperCase();
  if (!v.startsWith("R-")) return "";
  const body = v.slice(2).replace(/[\s-]/g, "");
  return /^[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{12}$/.test(body) ? "R-" + body : "";
}
export function displayCode(value: string, kind: CodeKind) {
  const tail = kind === "renewal" ? value.slice(2) : value;
  if (tail.length !== 12) return value;
  return (kind === "renewal" ? "R-" : "") + tail.match(/.{4}/g)!.join("-");
}
export async function finishBatch(
  request: AccountRequestFn,
  initial: InviteProgress,
  signal: AbortSignal,
  onProgress: (progress: InviteProgress) => void,
) {
  let progress = initial;
  if (
    !progress.batch_id ||
    !Number.isSafeInteger(progress.generated) ||
    !Number.isSafeInteger(progress.quantity) ||
    progress.generated < 0 ||
    progress.quantity < 1 ||
    progress.generated > progress.quantity
  )
    throw new Error("生成进度异常，请刷新后继续");
  while (progress.generated < progress.quantity) {
    signal.throwIfAborted();
    const next = await request<InviteProgress>(
      endpoint + "/batches/" + progress.batch_id + "/generate",
      "POST",
      { offset: progress.generated },
      undefined,
      signal,
    );
    signal.throwIfAborted();
    if (
      next.batch_id !== progress.batch_id ||
      !Number.isSafeInteger(next.generated) ||
      next.generated <= progress.generated ||
      next.generated > progress.quantity ||
      next.quantity !== progress.quantity
    )
      throw new Error("生成进度异常，请刷新后继续");
    progress = next;
    onProgress(progress);
  }
  return progress;
}

export interface Revealed {
  code_id: string;
  code: string;
}
export async function receiveCodes(request: AccountRequestFn, selection: Selection, signal: AbortSignal) {
  const result: Revealed[] = [];
  const seen = new Set<string>();
  let after: number | undefined;
  do {
    signal.throwIfAborted();
    const page: { items: Revealed[]; next_after: number | null } = await request(
      endpoint + "/reveal",
      "POST",
      { ...selection, after },
      undefined,
      signal,
    );
    if (
      page.next_after !== null &&
      (!selection.batch_id ||
        !page.items.length ||
        !Number.isSafeInteger(page.next_after) ||
        page.next_after <= (after ?? 0))
    )
      throw new Error("页码异常，请刷新后重试");
    for (const item of page.items) {
      if (!item.code || seen.has(item.code_id) || (selection.ids && !selection.ids.includes(item.code_id)))
        throw new Error("可用码已变化，请刷新后重试");
      seen.add(item.code_id);
    }
    result.push(...page.items);
    after = page.next_after ?? undefined;
  } while (after);
  signal.throwIfAborted();
  if (!result.length || (selection.ids && selection.ids.length !== result.length))
    throw new Error("可用码已变化，请刷新后重试");
  return result;
}
