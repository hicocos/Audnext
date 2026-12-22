import type { AccessGroup, AccountRequestFn, Grant, Member, GroupGrant } from "./types";

/** Empty access flags on legacy grants inherit from read or manage. */
export function rightsFor(grant?: Grant) {
  const read = !!grant?.can_read;
  const manage = !!grant?.can_manage;
  return {
    read,
    play: read && (grant?.can_play ?? read),
    edit: grant?.can_edit ?? manage,
    manage,
    publish: grant?.can_publish ?? manage,
    group: read && !!grant?.download_group_member,
  };
}
export type Rights = ReturnType<typeof rightsFor>;

export function updateRights(current: Rights, key: keyof Rights, enabled: boolean): Rights {
  if (key === "read" && !enabled) return { ...current, read: false, play: false, group: false };
  if ((key === "play" || key === "group") && enabled && !current.read) return current;
  return { ...current, [key]: enabled };
}

export function changedRights(before: Rights, after: Rights) {
  const fields: (keyof Rights)[] = ["read", "play", "edit", "manage", "publish"];
  return {
    grant: fields.some((key) => before[key] !== after[key]),
    // Removing read access also removes download group membership in the database.
    group: after.read && before.group !== after.group,
  };
}

export function closurePending(member: Member) {
  return !!member.closure_requested_at && !member.closure_decided_at;
}

export async function freshMember(request: AccountRequestFn, member: Member) {
  const params = new URLSearchParams({
    q: Array.from(member.username).slice(0, 128).join(""),
    include_membership: "true",
    include_groups: "true",
  });
  for (;;) {
    const rows = await request<Member[]>("/admin/users?" + params);
    const found = rows.find((row) => row.user_id === member.user_id);
    if (found) return found;
    if (rows.length < 50) return undefined;
    const after = rows.at(-1)!.user_id;
    if (params.get("after") === after) throw new Error("账号分页未更新，请刷新重试");
    params.set("after", after);
  }
}

export const rightLabels: Record<keyof Rights, string> = {
  read: "浏览",
  play: "收听",
  group: "下载",
  edit: "编辑",
  publish: "发布",
  manage: "管理",
};

export function describeRights(rights: Rights): string {
  return (
    (Object.keys(rightLabels) as (keyof Rights)[])
      .filter((key) => rights[key])
      .map((key) => rightLabels[key])
      .join("、") || "无"
  );
}

export function groupRights({ read, play, manage, edit, publish, download }: GroupGrant): Rights {
  return { read, play, manage, edit, publish, group: download };
}

export function groupGrant(id: string, { group, ...rights }: Rights): GroupGrant {
  return { library_id: id, ...rights, download: group };
}

/** An explicitly invited group can set account limits without granting any library. */
export function canInviteToGroup(group: Pick<AccessGroup, "grants">) {
  return group.grants.every((g) => g.read && !g.edit && !g.manage && !g.publish);
}

export function canBeRegistrationDefault(group: AccessGroup) {
  return (
    (group.is_default || group.grants.length > 0) &&
    canInviteToGroup(group) &&
    group.grants.every((g) => !g.download)
  );
}

export const personalRights = (member: Member, library: string) =>
  rightsFor((member.individual_grants ?? member.grants).find((g) => g.library_id === library));

/** Keep the order of current grants and append new libraries in selection order. */
export function applyGroupRights(grants: GroupGrant[], selected: ReadonlySet<string>, rights: Rights) {
  const pending = new Set(selected);
  const updated = grants.map((grant) =>
    pending.delete(grant.library_id) ? groupGrant(grant.library_id, rights) : grant,
  );
  for (const id of pending) updated.push(groupGrant(id, rights));
  return updated;
}

export const GROUP_LIBRARY_LIMIT = 256;

/** A reordered library list is not a change to member access. */
export function groupChanges(previous: GroupGrant[], next: GroupGrant[]) {
  const before = new Map(previous.map((g) => [g.library_id, g]));
  const after = new Map(next.map((g) => [g.library_id, g]));
  const changes = [];
  for (const id of new Set([...before.keys(), ...after.keys()])) {
    const oldGrant = before.get(id);
    const newGrant = after.get(id);
    const from = oldGrant ? describeRights(groupRights(oldGrant)) : "未授权";
    const to = newGrant ? describeRights(groupRights(newGrant)) : "未授权";
    if (from !== to) changes.push({ id, from, to });
  }
  return changes;
}
