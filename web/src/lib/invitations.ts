import type { AccountRequestFn, Invite, InviteBatch, InviteProgress, InviteStatus } from "./types";

export const batchPath = (id: string) => "/admin/invites/batches/" + id;

export function accessName(batch: InviteBatch) {
  return batch.group_name || batch.library_name || "历史邀请";
}

export function serviceDays(days: number | null) {
  return days ? days + " 天" : "长期";
}

export function inviteLink(code: string, origin: string) {
  return origin + "/app/#invite=" + code;
}

export async function finishBatch(
  request: AccountRequestFn,
  initial: InviteProgress,
  signal: AbortSignal,
  onProgress: (progress: InviteProgress) => void,
) {
  let progress = initial;
  while (progress.generated < progress.quantity) {
    signal.throwIfAborted();
    const next = await request<InviteProgress>(
      batchPath(progress.batch_id) + "/generate",
      "POST",
      { offset: progress.generated },
      undefined,
      signal,
    );
    if (
      next.batch_id !== progress.batch_id ||
      next.generated <= progress.generated ||
      next.quantity !== progress.quantity
    )
      throw new Error("生成进度异常，请刷新后继续");
    progress = next;
    onProgress(progress);
  }
  return progress;
}

interface CodePage {
  items: Invite[];
  next_after: number | null;
  total_pages?: number;
}

export function readCodes(
  request: AccountRequestFn,
  id: string,
  after: number,
  status: InviteStatus | "",
  signal: AbortSignal,
  includeTotal = false,
) {
  const params = new URLSearchParams();
  if (includeTotal) params.set("include_total", "true");
  if (after) params.set("after", String(after));
  if (status) params.set("status", status);
  const url = batchPath(id) + "/codes" + (params.size ? "?" + params : "");
  return request<CodePage>(url, "POST", undefined, undefined, signal);
}

// Recheck availability on copy, including pages that have not been opened.
// A selection is identified by its immutable position within this batch.
export async function copyableInvites(
  request: AccountRequestFn,
  batch: string,
  selected: ReadonlySet<number>,
  signal: AbortSignal,
) {
  const codes: string[] = [];
  const positions = [...selected].sort((a, b) => a - b);
  let index = 0;
  let after = positions.length ? positions[0] - 1 : 0;
  while (true) {
    signal.throwIfAborted();
    const page = await readCodes(request, batch, after, "active", signal);
    for (const entry of page.items) {
      if (entry.status !== "active" || (selected.size && !selected.has(entry.position))) continue;
      if (!entry.code) throw new Error("这批邀请码无法重新读取，请重新生成");
      codes.push(entry.code);
    }
    const next = page.next_after;
    if (!next) break;
    if (next <= after) throw new Error("读取失败，请刷新后重试");
    after = next;
    if (positions.length) {
      while (index < positions.length && positions[index] <= next) index++;
      if (index >= positions.length) break;
      after = positions[index] - 1;
    }
  }
  if (!codes.length) throw new Error("没有可复制的邀请码，请刷新列表");
  return codes;
}
