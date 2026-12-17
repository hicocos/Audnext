import { RefreshButton } from "@/components/glass";
import { useState } from "react";
import { Link, useSearchParams } from "react-router";
import { BookOpen, RotateCcw, UsersRound } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useArrayPages } from "@/hooks/useArrayPages";
import { useAdminLibraries } from "@/hooks/useOperationLibraries";
import { closurePending, freshMember, rightsFor } from "@/lib/grants";
import { missingRooms } from "@/lib/telegramCommunity";
import { formatTermLabel, formatFullDateTime, UUID_RE } from "@/lib/format";
import type { AccessGroup, Member } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassSelect,
  InfoCallout,
  SectionHeader,
} from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import { AdminSearch } from "@/components/admin/AdminSearch";
import { MemberAccess } from "@/components/admin/MemberAccess";
import { MemberSecurity } from "@/components/admin/MemberSecurity";
import { MemberWallet } from "@/components/admin/MemberWallet";

const filters: Record<string, { label: string; matches: (member: Member) => boolean }> = {
  all: { label: "全部账号", matches: () => true },
  disabled: { label: "已停用", matches: (member) => !!member.disabled_at },
  telegramBlocked: {
    label: "待绑定 Telegram",
    matches: (m) => !!m.telegram_frozen && !m.telegram_binding && !m.disabled_at,
  },
  telegramCommunity: { label: "未加入频道或群组", matches: (m) => !!m.telegram_missing && !m.disabled_at },
  closure: { label: "待注销审核", matches: closurePending },
  limited: { label: "限时账号", matches: (member) => !!member.membership_expires_at },
  admin: { label: "管理员", matches: (member) => member.administrator },
  operator: {
    label: "书库运营员",
    matches: (member) =>
      !member.administrator && member.grants.some((g) => !!(g.can_manage || g.can_publish || g.can_edit)),
  },
  noRead: { label: "未授权浏览", matches: (member) => !member.grants.some((g) => g.can_read) },
};

function AccountRow({
  member,
  names,
  open,
}: {
  member: Member;
  names: Map<string, string>;
  open: (dialog: "access" | "security" | "wallet") => void;
}) {
  const grants = member.grants
    .map((grant) => ({
      ...rightsFor(grant),
      name: names.get(grant.library_id) || "书库 #" + grant.library_id.slice(0, 8),
    }))
    .filter((grant) => grant.read || grant.edit || grant.publish || grant.manage);
  const operator = filters.operator.matches(member);
  return (
    <article className="account-row" aria-label={member.username}>
      <div className="account-person">
        <span className="account-initial" aria-hidden="true">
          {Array.from(member.username)[0]?.toUpperCase()}
        </span>
        <div className="min-w-0 space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="font-semibold">{member.username}</h2>
            {member.administrator && <GlassBadge tone="accent">管理员</GlassBadge>}
            {operator && <GlassBadge tone="accent">书库运营员</GlassBadge>}
            {member.telegram_binding && !member.telegram_missing && (
              <GlassBadge tone="success">已绑定 Telegram</GlassBadge>
            )}
            {member.telegram_frozen && !member.disabled_at && (
              <GlassBadge tone="warning">
                已冻结 ·{" "}
                {member.telegram_missing
                  ? "待加入" + missingRooms(member.telegram_missing)
                  : "待绑定 Telegram"}
              </GlassBadge>
            )}
            {member.disabled_at && <GlassBadge tone="danger">已停用</GlassBadge>}
            {closurePending(member) && <GlassBadge tone="warning">待注销审核</GlassBadge>}
            {member.membership_status === "grace" && <GlassBadge tone="warning">宽限期</GlassBadge>}
            {member.membership_status === "expired" && <GlassBadge tone="danger">已过期</GlassBadge>}
          </div>
          {member.telegram_delete_at && !member.disabled_at && (
            <p className="text-xs leading-relaxed text-[var(--danger)]">
              自动删除复查 · {formatFullDateTime(member.telegram_delete_at)}
            </p>
          )}
          {!!member.groups?.length && (
            <div className="flex flex-wrap gap-1">
              {member.groups.map((g) => (
                <GlassBadge key={g.group_id} tone="accent">
                  {g.name}
                </GlassBadge>
              ))}
            </div>
          )}
          <p className="text-xs leading-relaxed text-[var(--ink-muted)]">
            {member.membership_expires_at ? formatTermLabel(member) + " 到期" : "长期账号"} · {member.devices}{" "}
            台设备
            {member.active_playback > 0 && " · " + member.active_playback + " 个播放会话"}
            {member.active_downloads > 0 && " · " + member.active_downloads + " 项下载"}
          </p>
        </div>
      </div>
      <div className="account-libraries min-w-0 text-[var(--ink-secondary)]">
        <BookOpen size={16} aria-hidden="true" />
        <div className="min-w-0">
          {grants.length === 0 ? (
            <span className="text-xs text-[var(--ink-muted)]">尚未分配书库</span>
          ) : (
            <>
              <p className="truncate" title={grants.map((grant) => grant.name).join("、")}>
                {grants[0].name}
                {grants.length > 1 && " 等 " + grants.length + " 个书库"}
              </p>
              <p className="mt-1 text-xs text-[var(--ink-muted)]">
                可浏览 {grants.filter((g) => g.read).length} · 可听 {grants.filter((g) => g.play).length} ·
                下载组 {grants.filter((g) => g.group).length}
              </p>
            </>
          )}
        </div>
      </div>
      <div
        className="account-actions flex flex-wrap items-center gap-2"
        role="group"
        aria-label={member.username + " 的账号操作"}
      >
        <GlassButton variant="subtle" size="sm" onClick={() => open("access")}>
          权限
        </GlassButton>
        {!member.administrator && (
          <>
            <GlassButton size="sm" onClick={() => open("wallet")}>
              积分与会员
            </GlassButton>
            <GlassButton
              size="sm"
              variant={closurePending(member) ? "tinted" : "subtle"}
              onClick={() => open("security")}
            >
              {closurePending(member) ? "审核注销" : "安全"}
            </GlassButton>
          </>
        )}
      </div>
    </article>
  );
}

export function AdminUsersPage() {
  const { accountRequest, site } = useApp();
  const { notify } = useToast();
  const [search, setSearch] = useSearchParams();
  const q = (search.get("q") || "").trim().slice(0, 128);
  const status = search.get("status") || "all";
  const filter = Object.hasOwn(filters, status) ? status : "all";
  const [current, setCurrent] = useState<{ id: string; dialog: "access" | "wallet" | "security" }>();
  const scope = useAdminLibraries();
  const groups = useAccountData<AccessGroup[]>("/admin/groups");
  const group = UUID_RE.test(search.get("group") || "") ? search.get("group")! : "";
  const params = new URLSearchParams({ include_membership: "true", include_groups: "true" });
  if (q) params.set("q", q);
  if (group) params.set("group_id", group);
  if (filter !== "all") params.set("status", filter);
  const { rows, setRows, more, loading, error, next, reload } = useArrayPages<Member>(
    "/admin/users?" + params,
    "user_id",
  );
  const member = current && rows.find((row) => row.user_id === current.id);
  const filtered = rows.filter(filters[filter].matches);
  const names = new Map(scope.libraries.map((lib) => [lib.library_id, lib.name]));
  const close = () => {
    if (group && current?.dialog === "access") reload();
    setCurrent(undefined);
  };
  const update = (result: Member) =>
    setRows((before) => before.map((row) => (row.user_id === result.user_id ? result : row)));

  async function refreshMember(erase: boolean) {
    if (!member) return;
    if (erase) {
      setRows((before) => before.filter((row) => row.user_id !== member.user_id));
      return;
    }
    try {
      const current = await freshMember(accountRequest, member);
      if (current) update(current);
      else void reload();
    } catch {
      void reload();
    }
  }

  function apply(key: "q" | "group" | "status", value: string) {
    const next = new URLSearchParams(search);
    if (value) next.set(key, value);
    else next.delete(key);
    if (next.toString() !== search.toString()) setSearch(next, { replace: true });
    else void reload();
  }

  return (
    <div className="space-y-5">
      <SectionHeader
        title="账号与权限"
        actions={
          <>
            <Link className="glass-button button-tinted button-md" to="/admin/groups">
              <UsersRound size={16} />
              角色组
            </Link>
            <RefreshButton
              failed={!!(error || scope.error || groups.error)}
              size="icon"
              aria-label="刷新账号列表"
              onClick={() => {
                void reload();
                scope.reload();
                groups.reload();
              }}
              loading={loading || scope.loading || groups.loading}
            />
          </>
        }
      />
      <div className="admin-list-tools">
        <AdminSearch
          label="搜索账号"
          placeholder="搜索账号名"
          value={q}
          onSearch={(term) => apply("q", term)}
        />
        <div className="admin-list-filters">
          <GlassSelect
            aria-label="筛选账号状态"
            value={filter}
            data-filtered={filter !== "all" || undefined}
            onChange={(event) => apply("status", event.target.value === "all" ? "" : event.target.value)}
          >
            {Object.entries(filters)
              .filter(([key]) => !key.startsWith("telegram") || site?.telegram_bot || filter === key)
              .map(([key, f]) => (
                <option value={key} key={key}>
                  {f.label}
                </option>
              ))}
          </GlassSelect>
          {(group || !!groups.data?.length) && (
            <GlassSelect
              aria-label="按角色组筛选"
              value={group}
              data-filtered={!!group || undefined}
              onChange={(event) => apply("group", event.target.value)}
            >
              <option value="">全部角色组</option>
              {group && !groups.data?.some((row) => row.group_id === group) && (
                <option value={group} disabled>
                  {groups.loading ? "正在读取…" : "角色组已不可用"}
                </option>
              )}
              {groups.data?.map((row) => (
                <option key={row.group_id} value={row.group_id}>
                  {row.name}
                </option>
              ))}
            </GlassSelect>
          )}
          <p role="status">
            {error
              ? ""
              : loading && !rows.length
                ? "查询中…"
                : (more ? "已加载 " : "共 ") + filtered.length + " 个账号"}
          </p>
        </div>
      </div>
      {groups.error && (
        <InfoCallout tone="warning">
          角色组读取失败。{" "}
          <button type="button" className="underline" onClick={groups.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {scope.error && (
        <InfoCallout tone="warning">
          书库读取失败。
          <button type="button" className="underline" onClick={scope.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {!rows.length && loading ? (
        <PageLoading />
      ) : filtered.length ? (
        <GlassCard padding="none" className="divide-y divide-[var(--glass-border-subtle)]">
          {filtered.map((row) => (
            <AccountRow
              key={row.user_id}
              member={row}
              names={names}
              open={(dialog) => {
                if (dialog === "access" && (scope.error || scope.loading)) {
                  notify(scope.error || "正在读取书库，请稍候", "info");
                  return;
                }
                setCurrent({ id: row.user_id, dialog });
              }}
            />
          ))}
        </GlassCard>
      ) : (
        !error && (
          <GlassCard className="admin-blank">
            <UsersRound size={28} aria-hidden="true" />
            <p>{group || q || filter !== "all" ? "没有符合条件的账号" : "暂无账号"}</p>
            {(group || q || filter !== "all") && (
              <GlassButton variant="subtle" onClick={() => setSearch({}, { replace: true })}>
                <RotateCcw size={15} />
                清除筛选
              </GlassButton>
            )}
          </GlassCard>
        )
      )}
      {more && (
        <div className="flex justify-center">
          <GlassButton onClick={next} loading={loading}>
            加载更多账号
          </GlassButton>
        </div>
      )}
      {member && current?.dialog === "access" && (
        <MemberAccess member={member} libraries={scope.libraries} close={close} update={update} />
      )}
      {member && !member.administrator && current?.dialog === "security" && (
        <MemberSecurity member={member} close={close} refresh={refreshMember} />
      )}
      {member && !member.administrator && current?.dialog === "wallet" && (
        <MemberWallet member={member} close={close} update={update} />
      )}
    </div>
  );
}
