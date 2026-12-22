import { useState } from "react";
import { Link } from "react-router";
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  SlidersHorizontal,
  LibraryBig,
  Pencil,
  Plus,
  Ticket,
  Trash2,
  UsersRound,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useAdminLibraries } from "@/hooks/useOperationLibraries";
import { describeError } from "@/lib/api";
import { describeRights, groupRights, canInviteToGroup } from "@/lib/grants";
import type { AccessGroup } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  InfoCallout,
  SectionHeader,
  RefreshButton,
} from "@/components/glass";
import { GroupEditor } from "@/components/admin/GroupEditor";
import { GroupMembers } from "@/components/admin/GroupMembers";
import { PageLoading } from "@/components/layout/PageOutlet";

function renderGrant(grant: AccessGroup["grants"][number]) {
  return (
    <div key={grant.library_id}>
      <LibraryBig size={16} className="mt-1 shrink-0 text-[var(--ink-muted)]" />
      <span className="min-w-0">
        {grant.library_name}
        <small>{describeRights(groupRights(grant))}</small>
      </span>
    </div>
  );
}

export function AdminGroupsPage() {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const groups = useAccountData<AccessGroup[]>("/admin/groups");
  const scope = useAdminLibraries();
  const [dialog, setDialog] = useState<
    { action: "new" } | { action: "edit" | "limits" | "copy" | "delete" | "members"; group: AccessGroup }
  >();
  const [busy, setBusy] = useState(false);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<"all" | "invite" | "manual" | "empty">("all");
  const canEdit =
    !groups.loading &&
    !scope.loading &&
    !scope.error &&
    !groups.error &&
    !!groups.data?.some((g) => g.is_default);
  const filters = [
    { id: "all" as const, title: "全部", test: (_: AccessGroup) => true },
    { id: "invite" as const, title: "可邀请", test: canInviteToGroup },
    { id: "manual" as const, title: "手动入组", test: (g: AccessGroup) => !canInviteToGroup(g) },
    { id: "empty" as const, title: "未分配书库", test: (g: AccessGroup) => !g.grants.length },
  ];
  const q = search.trim().toLowerCase();
  const matches =
    groups.data?.filter((g) =>
      [g.name, g.description, ...g.grants.map((r) => r.library_name)].some((s) =>
        s?.toLowerCase().includes(q),
      ),
    ) || [];
  const rows = matches.filter(filters.find((f) => f.id === filter)!.test);
  const close = () => {
    setDialog(undefined);
    if (dialog?.action === "delete") setFilter("all");
    groups.reload();
  };
  const remove = async () => {
    if (dialog?.action !== "delete" || busy) return;
    const { group } = dialog;
    setBusy(true);
    try {
      await accountRequest("/admin/groups/" + group.group_id + "?revision=" + group.revision, "DELETE");
      notify("已删除角色组", "success");
      close();
    } catch (e) {
      notify(describeError(e), "error");
      close();
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="space-y-5">
      <Link
        className="inline-flex min-h-11 items-center gap-1 text-sm text-[var(--ink-secondary)]"
        to="/admin/users"
      >
        <ChevronLeft size={16} />
        账号与权限
      </Link>
      <SectionHeader
        title="角色组"
        actions={
          <>
            <RefreshButton
              size="icon"
              aria-label="刷新角色组"
              loading={groups.loading || scope.loading}
              failed={!!scope.error || !!groups.error}
              onClick={() => {
                scope.reload();
                groups.reload();
              }}
            />
            <GlassButton variant="tinted" onClick={() => setDialog({ action: "new" })} disabled={!canEdit}>
              <Plus size={16} />
              新建角色组
            </GlassButton>
          </>
        }
      />
      <p className="text-sm leading-relaxed text-[var(--ink-muted)]">
        加入多个组时，书库权限合并，各项限额取最高值。个人授权会保留。
      </p>
      {scope.error && (
        <InfoCallout tone="warning">
          {scope.error}{" "}
          <button type="button" className="underline" onClick={scope.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {groups.error && (
        <InfoCallout tone="warning">
          {groups.error}{" "}
          <button type="button" className="underline" onClick={groups.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {groups.loading && !groups.data && <PageLoading />}
      {groups.data && groups.data.length > 1 && (
        <div className="role-filters" role="group" aria-label="筛选角色组">
          {filters.map(({ id, title, test }) => (
            <button type="button" key={id} aria-pressed={filter === id} onClick={() => setFilter(id)}>
              {title}
              <b>{matches.filter(test).length}</b>
            </button>
          ))}
        </div>
      )}
      {(!!search || (groups.data?.length ?? 0) > 4) && (
        <GlassInput
          type="search"
          placeholder="查找组名、书库或说明"
          aria-label="搜索角色组"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
        />
      )}
      {groups.data && !rows.length && (
        <GlassCard className="space-y-3 text-center">
          <UsersRound size={32} className="mx-auto mt-3 text-[var(--accent)]" />
          <h2 className="font-semibold">{q || filter !== "all" ? "没有匹配的角色组" : "还没有角色组"}</h2>
          {q || filter !== "all" ? (
            <GlassButton
              size="sm"
              onClick={() => {
                setSearch("");
                setFilter("all");
              }}
            >
              清除筛选
            </GlassButton>
          ) : (
            <p className="mx-auto max-w-md text-sm leading-relaxed text-[var(--ink-muted)]">
              例如，先创建“家庭听书组”，添加书库并选择“听书”。再从账号列表选入成员，或通过邀请自动入组。
            </p>
          )}
        </GlassCard>
      )}
      <div className="group-cards">
        {rows.map((g) => (
          <GlassCard key={g.group_id} className="group-card" data-default={g.is_default || undefined}>
            <div className="flex items-start gap-3">
              <span className="group-icon">
                <UsersRound size={22} />
              </span>
              <div className="min-w-0 flex-1">
                <h2 className="flex flex-wrap items-center gap-2 font-semibold">
                  {g.name}
                  {g.is_default && <GlassBadge tone="accent">系统默认</GlassBadge>}
                  {g.registration_default && !g.is_default && <GlassBadge>开放注册</GlassBadge>}
                </h2>
                <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-[var(--ink-muted)]">
                  <Link
                    className="inline-flex min-h-11 items-center underline underline-offset-4"
                    to={"/admin/users?group=" + g.group_id}
                  >
                    {g.member_count} 名成员
                  </Link>
                  <span>{g.grants.length} 座书库</span>
                  <span>{canInviteToGroup(g) ? "可邀请入组" : "仅可手动入组"}</span>
                  {g.pending_invites > 0 && <span>{g.pending_invites} 个未用完的邀请码</span>}
                </div>
              </div>
              <GlassButton
                variant="ghost"
                size="icon"
                className="-mt-2 shrink-0"
                title="复制为新组"
                aria-label={"复制为新组 " + g.name}
                onClick={() => setDialog({ action: "copy", group: g })}
                disabled={!canEdit}
              >
                <Copy size={16} />
              </GlassButton>
              {!g.is_default && !g.registration_default && (
                <GlassButton
                  variant="ghost"
                  size="icon"
                  className="-mt-2 shrink-0"
                  aria-label={"删除角色组" + g.name}
                  onClick={() => setDialog({ action: "delete", group: g })}
                >
                  <Trash2 size={16} />
                </GlassButton>
              )}
            </div>
            {g.description && <p className="text-sm text-[var(--ink-muted)]">{g.description}</p>}
            <div className="group-summary">
              {g.grants.length ? (
                <>
                  {g.grants.slice(0, 2).map(renderGrant)}
                  {g.grants.length > 2 && (
                    <details>
                      <summary>其余 {g.grants.length - 2} 座书库</summary>
                      {g.grants.slice(2).map(renderGrant)}
                    </details>
                  )}
                </>
              ) : (
                <div className="role-empty">
                  <span>
                    <b>尚未分配书库</b>
                    <small>目前只提供使用限额</small>
                  </span>
                  <GlassButton
                    size="sm"
                    variant="subtle"
                    disabled={!canEdit}
                    onClick={() => setDialog({ action: "edit", group: g })}
                  >
                    分配书库
                  </GlassButton>
                </div>
              )}
            </div>
            <button
              type="button"
              className="role-quotas"
              aria-label={g.name + "的使用限额"}
              onClick={() => setDialog({ action: "limits", group: g })}
              disabled={!canEdit}
            >
              <span>
                <SlidersHorizontal size={15} />
                使用限额 <ChevronRight size={15} />
              </span>
              {g.limits && (
                <small>
                  设备 {g.limits.device_limit} 台 · 同时播放 {g.limits.playback_limit} 路
                  {g.grants.some((grant) => grant.download) && " · 下载 " + g.limits.download_limit + " 项"}
                </small>
              )}
            </button>
            <div className="role-actions">
              <GlassButton
                onClick={() => setDialog({ action: "edit", group: g })}
                disabled={!canEdit}
                variant="subtle"
              >
                <Pencil size={15} />
                编辑权限
              </GlassButton>
              <GlassButton variant="subtle" onClick={() => setDialog({ action: "members", group: g })}>
                <UsersRound size={15} />
                管理成员
              </GlassButton>
              {canInviteToGroup(g) && (
                <Link
                  className="glass-button button-tinted button-md"
                  to={"/admin/invites?issue=1&group=" + g.group_id}
                >
                  <Ticket size={15} />
                  邀请入组
                </Link>
              )}
            </div>
          </GlassCard>
        ))}
      </div>
      {(dialog?.action === "new" ||
        dialog?.action === "edit" ||
        dialog?.action === "copy" ||
        dialog?.action === "limits") && (
        <GroupEditor
          initial={dialog.action === "edit" || dialog.action === "limits" ? dialog.group : undefined}
          template={dialog.action === "copy" ? dialog.group : undefined}
          start={dialog.action === "limits" ? "limits" : "libraries"}
          libraries={scope.libraries}
          all={groups.data ?? []}
          close={close}
          saved={(updated) => {
            const creating = dialog.action === "copy" || dialog.action === "new";
            groups.update((list) =>
              creating
                ? [...list, updated]
                : list.map((row) => (row.group_id === updated.group_id ? updated : row)),
            );
            if (creating) {
              setSearch("");
              setFilter("all");
            }
            close();
          }}
        />
      )}
      {dialog?.action === "members" && <GroupMembers group={dialog.group} close={close} changed={close} />}
      {dialog?.action === "delete" && (
        <GlassModal
          open
          title="删除角色组"
          onClose={() => !busy && close()}
          size="sm"
          footer={
            <>
              <GlassButton onClick={close} disabled={busy}>
                取消
              </GlassButton>
              <GlassButton loading={busy} onClick={remove} variant="danger">
                确认删除
              </GlassButton>
            </>
          }
        >
          <p className="text-sm leading-relaxed">
            删除「{dialog.group.name}」后，{dialog.group.member_count}{" "}
            名成员将失去该组的权限。账号、个人授权和其他组的权限会保留。
            {!!dialog.group.pending_invites &&
              "该组还有 " + dialog.group.pending_invites + " 个未用完的邀请码，也将立即失效。"}
          </p>
        </GlassModal>
      )}
    </div>
  );
}
