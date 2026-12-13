import { useEffect, useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useArrayPages } from "@/hooks/useArrayPages";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import { describeRights, groupRights } from "@/lib/grants";
import type { Member, AccessGroup, Profile } from "@/lib/types";
import { GlassButton, GlassBadge, GlassInput, GlassModal, InfoCallout } from "@/components/glass";

export function GroupMembers({
  group,
  close,
  changed,
}: {
  group: AccessGroup;
  close: () => void;
  changed: (updated: AccessGroup) => void;
}) {
  const { accountRequest, profile } = useApp();
  const { notify } = useToast();
  const me = useAccountData<Profile>("/me");
  const cap = me.data?.limits?.admin_batch ?? profile?.limits?.admin_batch ?? 1;
  const [mode, setMode] = useState<"members" | "add">(group.member_count ? "members" : "add");
  const [term, setTerm] = useState("");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<Map<string, string>>(() => new Map());
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const adding = mode === "add";
  useEffect(() => {
    const timer = setTimeout(() => setQuery(term.trim()), 240);
    return () => clearTimeout(timer);
  }, [term]);
  const params = new URLSearchParams({ include_groups: "true" });
  if (!adding) params.set("group_id", group.group_id);
  if (query) params.set("q", query);
  const list = useArrayPages<Member>("/admin/users?" + params, "user_id");
  const searching = query !== term.trim();
  const rows = searching
    ? []
    : list.rows.filter(
        (m) => !m.administrator && (!adding || !m.groups?.some((g) => g.group_id === group.group_id)),
      );
  const select = (person: Member) => {
    const next = new Map(selected);
    if (next.has(person.user_id)) next.delete(person.user_id);
    else if (next.size < cap) next.set(person.user_id, person.username);
    setSelected(next);
  };
  const save = async () => {
    if (!selected.size || busy) return;
    setBusy(true);
    setError("");
    try {
      const updated = await accountRequest<AccessGroup>(
        "/admin/groups/" + group.group_id + "/members",
        "PUT",
        {
          revision: group.revision,
          [adding ? "add" : "remove"]: [...selected.keys()],
        },
      );
      notify("已" + (adding ? "添加" : "移出") + selected.size + " 名成员", "success");
      changed(updated);
    } catch (e) {
      setError(describeError(e));
      setConfirm(false);
    } finally {
      setBusy(false);
    }
  };
  const action = adding ? "添加成员" : "移出成员";
  return (
    <GlassModal
      open
      title="管理成员"
      subtitle={group.name + " · " + group.member_count + " 人"}
      onClose={() => !busy && close()}
      footer={
        <>
          <GlassButton disabled={busy} onClick={close}>
            关闭
          </GlassButton>
          <GlassButton
            disabled={busy || !selected.size || selected.size > cap}
            variant={adding ? "tinted" : "danger"}
            onClick={() => setConfirm(true)}
          >
            {action}
            {selected.size ? " · " + selected.size : ""}
          </GlassButton>
        </>
      }
    >
      <div className="space-y-3">
        <div className="choice-strip">
          {(["members", "add"] as const).map((tab) => (
            <button
              key={tab}
              type="button"
              aria-pressed={mode === tab}
              onClick={() => {
                if (mode !== tab) {
                  setSelected(new Map());
                  setMode(tab);
                  setTerm("");
                  setQuery("");
                  setError("");
                }
              }}
            >
              {tab === "members" ? "本组成员" : "添加账号"}
            </button>
          ))}
        </div>
        <GlassInput
          type="search"
          enterKeyHint="search"
          aria-label="按账号名查找"
          placeholder="搜索账号名"
          value={term}
          maxLength={128}
          onChange={(e) => setTerm(e.target.value)}
        />
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-[var(--ink-muted)]">
          <span>
            已选 {selected.size} / {cap} 人
          </span>
          {selected.size > 0 ? (
            <button
              type="button"
              className="min-h-10 text-[var(--accent)]"
              onClick={() => setSelected(new Map())}
            >
              取消选择
            </button>
          ) : (
            !!rows.length && (
              <button
                type="button"
                className="min-h-10 text-[var(--accent)]"
                onClick={() => setSelected(new Map(rows.slice(0, cap).map((m) => [m.user_id, m.username])))}
              >
                选择{rows.length > cap ? "前 " + cap + " 个" : "当前结果"}
              </button>
            )
          )}
        </div>
        {error && (
          <p className="text-sm text-[var(--danger)]" role="alert">
            {error}
          </p>
        )}
        {list.error && (
          <InfoCallout tone="warning">
            {list.error}
            <button className="underline" onClick={list.reload}>
              重试
            </button>
          </InfoCallout>
        )}
        <div className="divide-y divide-[var(--glass-border-subtle)]">
          {rows.map((m) => (
            <label key={m.user_id} className="member-pick">
              <input
                type="checkbox"
                className="size-5 shrink-0 accent-[var(--accent)]"
                checked={selected.has(m.user_id)}
                disabled={!selected.has(m.user_id) && selected.size >= cap}
                onChange={() => select(m)}
              />
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2">
                  <strong className="min-w-0 font-semibold">{m.username}</strong>
                  {m.disabled_at && <GlassBadge tone="warning">已停用</GlassBadge>}
                </div>
                <p className="mt-1 truncate text-xs text-[var(--ink-muted)]">
                  {m.groups?.map((g) => g.name).join(" · ") || "暂未加入角色组"}
                </p>
              </div>
            </label>
          ))}
        </div>
        {list.loading || searching ? (
          <p role="status" className="py-5 text-center text-sm">
            正在读取账号…
          </p>
        ) : (
          !rows.length &&
          !list.error && (
            <p className="py-5 text-center text-sm text-[var(--ink-muted)]">
              {list.more
                ? "当前页没有符合条件的账号，可继续加载。"
                : adding
                  ? "暂无可添加的普通账号"
                  : "暂无匹配的组成员"}
            </p>
          )
        )}
        {!searching && list.more && (
          <GlassButton onClick={list.next} loading={list.loading}>
            加载更多
          </GlassButton>
        )}
      </div>
      <GlassModal
        open={confirm}
        onClose={() => !busy && setConfirm(false)}
        title={action}
        size="sm"
        footer={
          <>
            <GlassButton disabled={busy} onClick={() => setConfirm(false)}>
              取消
            </GlassButton>
            <GlassButton loading={busy} onClick={save} variant={adding ? "tinted" : "danger"}>
              {adding ? "确认添加" : "确认移出"}
            </GlassButton>
          </>
        }
      >
        <div className="space-y-3 text-sm leading-relaxed">
          <p>
            将 <b>{[...selected.values()].join("、")}</b> {adding ? "加入" : "移出"}「{group.name}」。
          </p>
          <p>{adding ? "将获得以下书库权限。" : "仅撤回该组提供的权限，保留个人授权和其他组的权限。"}</p>
          {group.grants.length ? (
            group.grants.map((g) => (
              <p key={g.library_id} className="text-[var(--ink-secondary)]">
                {g.library_name} · {describeRights(groupRights(g))}
              </p>
            ))
          ) : (
            <p>本组尚未配置书库权限。</p>
          )}
        </div>
      </GlassModal>
    </GlassModal>
  );
}
