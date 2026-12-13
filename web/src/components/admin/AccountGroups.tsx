import { useState } from "react";
import { Link } from "react-router";
import { CheckCircle2, UsersRound } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import { describeRights, freshMember, groupRights } from "@/lib/grants";
import type { AccessGroup, Member } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, InfoCallout } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

function RightsSummary({ group }: { group: AccessGroup }) {
  if (!group.grants.length) return <p className="text-sm text-[var(--ink-muted)]">暂未分配书库</p>;
  return (
    <ul className="space-y-1 text-[.8125rem] leading-relaxed text-[var(--ink-secondary)]">
      {group.grants.map((g) => (
        <li key={g.library_id}>
          {g.library_name} · {describeRights(groupRights(g))}
        </li>
      ))}
    </ul>
  );
}

export function AccountGroups({
  member,
  update,
  busy,
  setBusy,
  dirty,
}: {
  member: Member;
  update: (member: Member) => void;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  dirty: boolean;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const groups = useAccountData<AccessGroup[]>("/admin/groups");
  const [confirm, setConfirm] = useState<AccessGroup>();
  const [search, setSearch] = useState("");
  const [error, setError] = useState("");
  const isMember = (group: AccessGroup) =>
    member.groups?.some((row) => row.group_id === group.group_id) ?? false;
  const removing = !!confirm && isMember(confirm);
  const rows = (groups.data || [])
    .filter((g) => g.name.toLowerCase().includes(search.trim().toLowerCase()))
    .sort((a, b) => Number(isMember(b)) - Number(isMember(a)));
  async function change() {
    if (!confirm || busy || dirty) return;
    setBusy(true);
    setError("");
    let saved = false;
    try {
      await accountRequest<AccessGroup>("/admin/groups/" + confirm.group_id + "/members", "PUT", {
        revision: confirm.revision,
        [removing ? "remove" : "add"]: [member.user_id],
      });
      saved = true;
      const latest = await freshMember(accountRequest, member);
      if (!latest) throw new Error();
      update(latest);
      notify(removing ? "已移出角色组" : "已加入角色组", "success");
    } catch (error) {
      setError(saved ? "组成员已更新，请关闭窗口后刷新账号列表。" : describeError(error));
    } finally {
      groups.reload();
      setConfirm(undefined);
      setBusy(false);
    }
  }
  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-[var(--ink-secondary)]">成员同时获得各组和个人授权。</p>
        {!dirty && (
          <Link className="text-link" to="/admin/groups">
            <UsersRound size={15} />
            管理角色组
          </Link>
        )}
      </div>
      {dirty && <InfoCallout>请先保存个人授权，再调整分组。</InfoCallout>}
      {error && <InfoCallout tone="warning">{error}</InfoCallout>}
      {groups.error && <LoadError message={groups.error} retry={groups.reload} />}
      {groups.loading && !groups.data && (
        <p role="status" className="text-sm">
          正在读取角色组…
        </p>
      )}
      {(groups.data?.length ?? 0) > 4 && (
        <GlassInput
          aria-label="按组名查找"
          placeholder="搜索组名"
          type="search"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
        />
      )}
      {groups.data && !rows.length && (
        <p className="text-sm text-[var(--ink-muted)]">
          {search ? "没有匹配的角色组" : "还没有角色组。可在「管理角色组」中创建并分配权限。"}
        </p>
      )}
      {rows.map((group) => {
        const joined = isMember(group);
        return (
          <section
            key={group.group_id}
            className="space-y-2 rounded-xl border border-[var(--glass-border-subtle)] px-4 py-3"
          >
            <div className="flex items-center justify-between gap-2">
              <h3 className="flex min-w-0 items-center gap-2 text-[.9375rem] font-semibold">
                {joined && (
                  <CheckCircle2 size={16} aria-label="已加入" className="shrink-0 text-[var(--accent)]" />
                )}
                {group.name}
              </h3>
              <GlassButton
                size="sm"
                className="shrink-0"
                variant={joined ? "glass" : "subtle"}
                disabled={busy || dirty || groups.loading || !!error || !!groups.error}
                onClick={() => setConfirm(group)}
                aria-label={(joined ? "移出" : "加入") + group.name}
              >
                {joined ? "移出" : "加入"}
              </GlassButton>
            </div>
            <RightsSummary group={group} />
          </section>
        );
      })}
      {confirm && (
        <GlassModal
          open
          size="sm"
          title={removing ? "移出角色组" : "加入角色组"}
          onClose={() => !busy && setConfirm(undefined)}
          footer={
            <>
              <GlassButton onClick={() => setConfirm(undefined)} disabled={busy}>
                取消
              </GlassButton>
              <GlassButton onClick={change} loading={busy} variant={removing ? "danger" : "tinted"}>
                {removing ? "确认移出" : "确认加入"}
              </GlassButton>
            </>
          }
        >
          <div className="space-y-3 text-sm leading-relaxed">
            <p>
              将 <b>{member.username}</b> {removing ? "移出" : "加入"}「{confirm.name}」。
              {removing ? "撤回以下组权限，保留其他来源的权限。" : "以下组权限会立即生效。"}
            </p>
            <RightsSummary group={confirm} />
          </div>
        </GlassModal>
      )}
    </div>
  );
}
