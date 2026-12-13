import { useState } from "react";
import { Check, ChevronDown, ListChecks, Plus, Trash2 } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import {
  GROUP_LIBRARY_LIMIT,
  applyGroupRights,
  describeRights,
  groupGrant,
  groupRights,
  rightLabels,
  updateRights,
  type Rights,
} from "@/lib/grants";
import type { AccessGroup, Library, GroupGrant } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, GlassSelect, InfoCallout } from "@/components/glass";

const browse: Rights = { read: true, play: false, group: false, edit: false, publish: false, manage: false };
const listen = { ...browse, play: true };
const presets = [
  { label: "仅浏览", rights: browse },
  { label: "听书", rights: listen },
  { label: "可下载", rights: { ...listen, group: true } },
  { label: "书库运营", rights: { ...listen, edit: true, publish: true, manage: true } },
];

function PermissionChoices({
  readerOnly,
  label,
  rights,
  change,
}: {
  readerOnly?: boolean;
  label: string;
  rights: Rights;
  change: (rights: Rights) => void;
}) {
  const keys = Object.keys(rightLabels) as (keyof Rights)[];
  return (
    <>
      <div className="choice-strip" role="group" aria-label={label + "权限模板"}>
        {(readerOnly ? presets.slice(0, 2) : presets).map(({ label, rights: preset }) => (
          <button
            type="button"
            key={label}
            aria-pressed={keys.every((key) => rights[key] === preset[key])}
            onClick={() => change(preset)}
          >
            {label}
          </button>
        ))}
      </div>
      {!readerOnly && (
        <div className="grant-toggles" role="group" aria-label={label + "详细权限"}>
          {keys.map((key) => (
            <button
              type="button"
              key={key}
              aria-pressed={rights[key]}
              disabled={!rights.read && (key === "play" || key === "group")}
              onClick={() => change(updateRights(rights, key, !rights[key]))}
            >
              <span>{rights[key] && <Check size={14} strokeWidth={2.5} />}</span>
              {rightLabels[key]}
            </button>
          ))}
        </div>
      )}
      {!keys.some((k) => rights[k]) && (
        <p className="text-xs text-[var(--warning)]">请勾选至少一项权限，或移除这座书库。</p>
      )}
    </>
  );
}

function LibraryGrant({
  readerOnly,
  library,
  rights,
  change,
  remove,
  expanded,
  toggle,
}: {
  readerOnly?: boolean;
  library: Library;
  rights: Rights;
  change: (rights: Rights) => void;
  remove: () => void;
  expanded: boolean;
  toggle?: () => void;
}) {
  return (
    <section className="group-grant">
      <div className="flex items-center justify-between gap-2">
        {toggle ? (
          <button
            type="button"
            className="flex min-h-11 min-w-0 flex-1 items-center gap-2 text-left"
            aria-expanded={expanded}
            onClick={toggle}
          >
            <ChevronDown size={16} className={expanded ? "shrink-0 -rotate-180" : "shrink-0"} />
            <span className="min-w-0">
              <strong className="text-sm font-semibold">{library.name}</strong>
              <span
                className={
                  "mt-0.5 block text-xs " +
                  (Object.values(rights).some(Boolean) ? "text-[var(--ink-muted)]" : "text-[var(--warning)]")
                }
              >
                {Object.values(rights).some(Boolean) ? describeRights(rights) : "请至少选择一项权限"}
              </span>
            </span>
          </button>
        ) : (
          <h3 className="min-w-0 text-[.95rem] font-semibold">{library.name}</h3>
        )}
        <GlassButton
          size="icon"
          variant="ghost"
          className="shrink-0"
          aria-label={"移除" + library.name}
          onClick={remove}
        >
          <Trash2 size={16} />
        </GlassButton>
      </div>
      {expanded && (
        <PermissionChoices readerOnly={readerOnly} label={library.name} rights={rights} change={change} />
      )}
    </section>
  );
}

function BulkPermissions({
  readerOnly,
  libraries,
  grants,
  apply,
  close,
}: {
  readerOnly?: boolean;
  libraries: Library[];
  grants: GroupGrant[];
  apply: (grants: GroupGrant[]) => void;
  close: () => void;
}) {
  const [selected, setSelected] = useState(() => new Set<string>());
  const [rights, setRights] = useState<Rights>(listen);
  const [term, setTerm] = useState("");
  const assignment = new Map(grants.map((row) => [row.library_id, row]));
  const matches = libraries.filter((lib) =>
    lib.name.toLocaleLowerCase().includes(term.trim().toLocaleLowerCase()),
  );
  const all = matches.length > 0 && matches.every((lib) => selected.has(lib.library_id));
  const existing = [...selected].filter((id) => assignment.has(id)).length;
  const overLimit = grants.length + selected.size - existing > GROUP_LIBRARY_LIMIT;
  function select(rows: Library[], add: boolean) {
    const next = new Set(selected);
    for (const row of rows) {
      if (add) next.add(row.library_id);
      else next.delete(row.library_id);
    }
    setSelected(next);
  }
  return (
    <GlassModal
      open
      size="lg"
      title="批量设置书库权限"
      subtitle="设置会加入草稿，保存角色组后生效"
      onClose={close}
      footer={
        <>
          <GlassButton onClick={close}>取消</GlassButton>
          <GlassButton
            variant="tinted"
            disabled={!selected.size || overLimit || !Object.values(rights).some(Boolean)}
            onClick={() => apply(applyGroupRights(grants, selected, rights))}
          >
            应用到 {selected.size} 座书库
          </GlassButton>
        </>
      }
    >
      <div className="space-y-4">
        <section className="group-grant">
          <PermissionChoices readerOnly={readerOnly} label="批量" rights={rights} change={setRights} />
        </section>
        {libraries.length > 6 && (
          <GlassInput
            aria-label="搜索书库"
            type="search"
            placeholder="搜索书库"
            value={term}
            onChange={(event) => setTerm(event.target.value)}
          />
        )}
        <div>
          <div className="flex flex-wrap items-center justify-between gap-x-3 text-sm">
            <span className="text-[var(--ink-secondary)]" role="status">
              已选 {selected.size} 座{existing > 0 ? " · 将覆盖其中 " + existing + " 座的权限" : ""}
            </span>
            <div className="flex gap-3 text-[var(--accent)]">
              {!!selected.size && (
                <button type="button" className="min-h-11" onClick={() => setSelected(new Set())}>
                  清空
                </button>
              )}
              {!!matches.length && (
                <button type="button" className="min-h-11 font-medium" onClick={() => select(matches, !all)}>
                  {all ? "取消全选" : term.trim() ? "全选结果" : "全选书库"}
                </button>
              )}
            </div>
          </div>
          {overLimit && (
            <p role="alert" className="mb-1 text-sm text-[var(--danger)]">
              每个角色组最多可配置 {GROUP_LIBRARY_LIMIT} 座书库。
            </p>
          )}
          <div className="divide-y divide-[var(--glass-border-subtle)]">
            {matches.map((lib) => {
              const grant = assignment.get(lib.library_id);
              return (
                <label key={lib.library_id} className="member-pick">
                  <input
                    type="checkbox"
                    className="size-5 shrink-0 accent-[var(--accent)]"
                    checked={selected.has(lib.library_id)}
                    onChange={(event) => select([lib], event.target.checked)}
                  />
                  <span className="min-w-0">
                    <strong className="font-medium">{lib.name}</strong>
                    <span className="mt-1 block text-xs text-[var(--ink-muted)]">
                      {grant ? "已设置 · " + describeRights(groupRights(grant)) : "尚未设置"}
                    </span>
                  </span>
                </label>
              );
            })}
            {!matches.length && (
              <p className="py-5 text-center text-sm text-[var(--ink-muted)]">未找到匹配的书库</p>
            )}
          </div>
        </div>
      </div>
    </GlassModal>
  );
}

function asDraft(grant: GroupGrant) {
  return groupGrant(grant.library_id, groupRights(grant));
}

export function GroupEditor({
  initial,
  libraries,
  close,
  saved,
}: {
  initial?: AccessGroup;
  libraries: Library[];
  close: () => void;
  saved: (group: AccessGroup) => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [name, setName] = useState(initial?.name || "");
  const [description, setDescription] = useState(initial?.description || "");
  const [grants, setGrants] = useState<GroupGrant[]>(() => initial?.grants.map(asDraft) ?? []);
  const [selected, setSelected] = useState("");
  const [bulk, setBulk] = useState(false);
  const [opened, setOpened] = useState("");
  const compact = grants.length > 3;
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<"apply" | "discard">();
  const remaining = libraries.filter((lib) => !grants.some((g) => g.library_id === lib.library_id));
  const pending = selected || remaining[0]?.library_id;
  const changed = JSON.stringify(initial?.grants.map(asDraft) ?? []) !== JSON.stringify(grants);
  const dirty = changed || name !== (initial?.name || "") || description !== (initial?.description || "");
  const readerOnly = initial?.is_default || initial?.registration_default;
  const needsLibrary = initial?.registration_default && !initial?.is_default;
  const valid =
    (!needsLibrary || grants.length > 0) &&
    !!name.trim() &&
    grants.every((g) => Object.values(groupRights(g)).some(Boolean));
  const closeEditor = () => {
    if (!busy) dirty ? setConfirm("discard") : close();
  };
  const submit = async (confirmed = false) => {
    if (!dirty || !valid || busy) return;
    if (!confirmed && changed && initial && (initial.member_count || initial.pending_invites)) {
      setConfirm("apply");
      return;
    }
    setConfirm(undefined);
    setError("");
    setBusy(true);
    try {
      const data = await accountRequest<AccessGroup>(
        "/admin/groups" + (initial ? "/" + initial.group_id : ""),
        initial ? "PUT" : "POST",
        {
          name: name.trim(),
          description: description.trim(),
          grants,
          revision: initial?.revision,
        },
      );
      notify(initial ? "角色组已更新" : "已创建「" + data.name + "」", "success");
      saved(data);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <GlassModal
      open
      onClose={closeEditor}
      size="lg"
      title={initial ? "编辑角色组" : "新建角色组"}
      footer={
        <>
          <GlassButton disabled={busy} onClick={closeEditor}>
            取消
          </GlassButton>
          <GlassButton
            type="submit"
            form="group-editor"
            loading={busy}
            disabled={!dirty || !valid}
            variant="tinted"
          >
            {initial ? "保存修改" : "创建角色组"}
          </GlassButton>
        </>
      }
    >
      <form
        id="group-editor"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
        className="space-y-4"
      >
        <fieldset disabled={busy} className="grid min-w-0 gap-4 sm:grid-cols-2">
          <GlassInput
            label="组名"
            autoComplete="off"
            maxLength={64}
            required
            placeholder="例如 家庭听书组"
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
          <GlassInput
            label="说明（选填）"
            maxLength={256}
            placeholder="适用成员或用途"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
          />
        </fieldset>
        <div>
          <div className="flex flex-wrap items-center justify-between gap-x-3">
            <h3 className="text-sm font-semibold">书库权限{grants.length ? " · " + grants.length : ""}</h3>
            {libraries.length > 1 && (
              <GlassButton disabled={busy} size="sm" variant="subtle" onClick={() => setBulk(true)}>
                <ListChecks size={16} />
                批量设置
              </GlassButton>
            )}
          </div>
          <p className="mt-1 text-[.8125rem] leading-relaxed text-[var(--ink-muted)]">
            每座书库可单独设置。成员同时保留个人授权和其他角色组的权限。
          </p>
        </div>
        <fieldset className="grid min-w-0 gap-3" disabled={busy}>
          {grants.map((g) => {
            const library = libraries.find((l) => l.library_id === g.library_id) ?? {
              library_id: g.library_id,
              name: "书库 #" + g.library_id.slice(0, 8),
              availability: "unknown" as const,
            };
            return (
              <LibraryGrant
                readerOnly={readerOnly}
                key={g.library_id}
                library={library}
                rights={groupRights(g)}
                expanded={!compact || opened === g.library_id}
                toggle={compact ? () => setOpened(opened === g.library_id ? "" : g.library_id) : undefined}
                change={(value) =>
                  setGrants(grants.map((row) => (row === g ? groupGrant(g.library_id, value) : row)))
                }
                remove={() => setGrants(grants.filter((row) => row !== g))}
              />
            );
          })}
          {!!remaining.length && (
            <div className="flex flex-wrap gap-2">
              <div className="min-w-0 flex-[1_1_9rem]">
                <GlassSelect
                  aria-label="选择书库"
                  value={pending}
                  onChange={(e) => setSelected(e.target.value)}
                >
                  {remaining.map((lib) => (
                    <option value={lib.library_id} key={lib.library_id}>
                      {lib.name}
                    </option>
                  ))}
                </GlassSelect>
              </div>
              <GlassButton
                disabled={!pending || grants.length >= GROUP_LIBRARY_LIMIT}
                onClick={() => {
                  setGrants([...grants, groupGrant(pending, listen)]);
                  setSelected("");
                  setOpened(pending);
                }}
              >
                <Plus size={16} />
                添加书库
              </GlassButton>
            </div>
          )}
        </fieldset>
        {grants.length === 0 ? (
          <InfoCallout>
            {needsLibrary
              ? "该组用于开放注册，请保留至少一座书库，或先修改开放注册的默认角色组。"
              : "未添加书库，组内成员将不会获得额外权限。"}
          </InfoCallout>
        ) : grants.some((g) => g.manage || g.edit || g.publish || g.download) ? (
          <InfoCallout tone="warning">
            下载允许保存原始音频，管理允许提交扫描、调整入库审核。含下载或运营权限的组只能由管理员添加成员。
          </InfoCallout>
        ) : (
          <InfoCallout tone="success">
            {readerOnly
              ? "注册使用的角色组仅支持浏览和收听。"
              : "生成邀请码时可选中此组，新账号会自动获得组内权限。"}
          </InfoCallout>
        )}
        {error && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {error}
          </p>
        )}
      </form>
      {bulk && (
        <BulkPermissions
          readerOnly={readerOnly}
          libraries={libraries}
          grants={grants}
          close={() => setBulk(false)}
          apply={(next) => {
            setGrants(next);
            setBulk(false);
            setSelected("");
            setOpened("");
          }}
        />
      )}
      <GlassModal
        open={!!confirm}
        onClose={() => setConfirm(undefined)}
        size="sm"
        title={confirm === "discard" ? "放弃本次修改" : "将新权限应用到全组"}
        footer={
          <>
            <GlassButton onClick={() => setConfirm(undefined)}>继续编辑</GlassButton>
            {confirm === "discard" ? (
              <GlassButton onClick={close} variant="danger">
                放弃修改
              </GlassButton>
            ) : (
              <GlassButton onClick={() => submit(true)} variant="tinted">
                确认应用
              </GlassButton>
            )}
          </>
        }
      >
        <p className="text-sm leading-relaxed">
          {confirm === "discard"
            ? "组名和权限设置还未保存。"
            : "「" +
              initial?.name +
              "」的 " +
              initial?.member_count +
              " 名成员会立即使用新的权限。" +
              (initial?.pending_invites
                ? "该组还有 " + initial.pending_invites + " 份可领取的邀请，权限变更会使这些邀请失效。"
                : "")}
        </p>
      </GlassModal>
    </GlassModal>
  );
}
