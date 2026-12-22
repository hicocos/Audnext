import { useState } from "react";
import { Check, ChevronDown, LibraryBig, ListChecks } from "lucide-react";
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
import type { Library, GroupGrant } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, GlassSwitch, InfoCallout } from "@/components/glass";

const listen: Rights = { read: true, play: true, group: false, edit: false, publish: false, manage: false };
const levels = [
  { label: "听书", rights: listen },
  { label: "可下载", rights: { ...listen, group: true } },
  { label: "书库运营", rights: { ...listen, edit: true, publish: true, manage: true } },
];
const keys = Object.keys(rightLabels) as (keyof Rights)[];

function PermissionChoices({
  label,
  rights,
  change,
}: {
  label: string;
  rights: Rights;
  change: (rights: Rights) => void;
}) {
  const current = levels.find(({ rights: preset }) => keys.every((key) => rights[key] === preset[key]));
  const [open, expand] = useState(!current);
  return (
    <>
      <div className="role-levels" role="group" aria-label={label + "权限模板"}>
        {levels.map((level) => (
          <button
            type="button"
            key={level.label}
            aria-pressed={current === level}
            onClick={() => {
              change(level.rights);
              expand(false);
            }}
          >
            {level.label}
          </button>
        ))}
        <button type="button" aria-expanded={open} aria-pressed={!current} onClick={() => expand(!open)}>
          自定义 <ChevronDown size={14} className={open ? "-rotate-180" : ""} />
        </button>
      </div>
      {open && (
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
        <p className="text-xs text-[var(--warning)]">请至少选择一项权限，或关闭这座书库。</p>
      )}
    </>
  );
}

interface EditorProps {
  libraries: Library[];
  grants: GroupGrant[];
  readerOnly: boolean;
  apply: (next: GroupGrant[]) => void;
}

export function GroupLibraries({ libraries, grants, readerOnly, apply }: EditorProps) {
  const [bulk, setBulk] = useState(false);
  const [query, search] = useState("");
  const term = query.trim().toLowerCase();
  const assigned = new Map(grants.map((row) => [row.library_id, row]));
  const matching = libraries.filter((l) => l.name.toLowerCase().includes(term));
  const max = grants.length >= GROUP_LIBRARY_LIMIT;
  function set(id: string, rights?: Rights) {
    if (!rights) return apply(grants.filter((row) => row.library_id !== id));
    if (assigned.has(id))
      return apply(grants.map((row) => (row.library_id === id ? groupGrant(id, rights) : row)));
    if (!max) apply([...grants, groupGrant(id, rights)]);
  }
  return (
    <section className="role-libraries">
      <div className="role-line">
        <h3>
          已开放 {grants.length} / {libraries.length} 座书库
        </h3>
        {libraries.length > 1 && (
          <GlassButton variant="subtle" size="sm" onClick={() => setBulk(true)}>
            <ListChecks size={15} />
            批量设置
          </GlassButton>
        )}
      </div>
      {libraries.length > 6 && (
        <GlassInput
          type="search"
          onKeyDown={(e) => {
            if (e.key === "Enter") e.preventDefault();
          }}
          aria-label="查找书库"
          value={query}
          onChange={(e) => search(e.target.value)}
          placeholder="搜索书库名称"
        />
      )}
      {max && <InfoCallout tone="warning">已达到每组 {GROUP_LIBRARY_LIMIT} 座书库的上限。</InfoCallout>}
      {!libraries.length && <p className="role-hint">还没有书库。可以先设置组名和限额，创建书库后再分配。</p>}
      {!matching.length && !!libraries.length && <p className="role-hint">没有找到匹配的书库。</p>}
      {matching.map((lib) => {
        const grant = assigned.get(lib.library_id);
        const rights = grant ? groupRights(grant) : undefined;
        const id = lib.library_id;
        return (
          <div key={id} className="role-library" data-access={!!grant}>
            <div className="role-line">
              <span className="role-library-icon">
                <LibraryBig size={18} />
              </span>
              <span className="min-w-0 flex-1">
                <strong>{lib.name}</strong>
                <small>{rights ? describeRights(rights) : "未开放"}</small>
              </span>
              <GlassSwitch
                ariaLabel={"开放书库 " + lib.name}
                checked={!!grant}
                disabled={!grant && max}
                onChange={(on) => set(id, on ? listen : undefined)}
              />
            </div>
            {rights && !readerOnly && (
              <PermissionChoices label={lib.name} rights={rights} change={(value) => set(id, value)} />
            )}
            {rights && readerOnly && !rights.play && (
              <GlassButton size="sm" variant="subtle" onClick={() => set(id, listen)}>
                同时开放收听
              </GlassButton>
            )}
          </div>
        );
      })}
      {bulk && (
        <BulkPermissions
          readerOnly={readerOnly}
          libraries={libraries}
          grants={grants}
          apply={(next) => {
            apply(next);
            setBulk(false);
          }}
          close={() => setBulk(false)}
        />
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
  const [remove, setRemove] = useState(false);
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
            disabled={
              !selected.size || (remove ? !existing : overLimit || !Object.values(rights).some(Boolean))
            }
            onClick={() =>
              apply(
                remove
                  ? grants.filter((row) => !selected.has(row.library_id))
                  : applyGroupRights(grants, selected, rights),
              )
            }
          >
            {remove ? "关闭 " + existing + " 座书库" : "应用到 " + selected.size + " 座书库"}
          </GlassButton>
        </>
      }
    >
      <div className="space-y-4">
        <div className="choice-strip" role="group" aria-label="批量操作">
          <button type="button" aria-pressed={!remove} onClick={() => setRemove(false)}>
            开放书库
          </button>
          <button type="button" aria-pressed={remove} onClick={() => setRemove(true)}>
            关闭书库
          </button>
        </div>
        {remove ? (
          <InfoCallout tone="warning">仅撤回本组对所选书库的授权，个人和其他组的授权保留。</InfoCallout>
        ) : readerOnly ? (
          <p className="role-hint">所选书库将同时开放浏览和收听。</p>
        ) : (
          <div className="role-library">
            <PermissionChoices label="批量" rights={rights} change={setRights} />
            <p className="role-hint">{describeRights(rights)}</p>
          </div>
        )}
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
              已选 {selected.size} 座
              {existing > 0 ? (remove ? " · 将关闭 " : " · 将覆盖 ") + existing + " 座" : ""}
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
          {!remove && overLimit && (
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
