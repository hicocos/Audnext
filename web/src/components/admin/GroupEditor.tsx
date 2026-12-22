import { useState } from "react";
import { BookOpen, Copy, RotateCcw, SlidersHorizontal } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { canInviteToGroup, groupChanges, groupGrant, groupRights } from "@/lib/grants";
import { quotas } from "@/lib/rules";
import type { AccessGroup, Library, GroupGrant } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, GlassTabs, InfoCallout } from "@/components/glass";
import { GroupLibraries } from "./GroupLibraries";
import { GroupLimitFields } from "./GroupLimitFields";
import { CopyLimits } from "./CopyLimits";
import "@/styles/role-groups.css";

type Tab = "libraries" | "limits";
type Limits = AccessGroup["limits"];
interface Props {
  initial?: AccessGroup;
  template?: AccessGroup;
  all: AccessGroup[];
  libraries: Library[];
  start?: Tab;
  close: () => void;
  saved: (group: AccessGroup) => void;
}

export function GroupEditor({ initial, template, all, libraries, start = "libraries", close, saved }: Props) {
  const { accountRequest, refreshProfile } = useApp();
  const { notify } = useToast();
  const [tab, show] = useState<Tab>(start);
  const [name, setName] = useState(initial?.name ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const source = initial ?? template;
  const [grants, setGrants] = useState<GroupGrant[]>(
    () => source?.grants.map((g) => groupGrant(g.library_id, groupRights(g))) ?? [],
  );
  const [base] = useState(() => initial?.limits ?? all.find((g) => g.is_default)?.limits);
  const [limits, update] = useState(() => template?.limits ?? base);
  const [copy, setCopy] = useState(false);
  const [error, fail] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<"apply" | "discard">();
  const [conflict, setConflict] = useState(false);
  const modified = quotas.filter(({ field }) => limits && base && base[field] !== limits[field]);
  const invalid = quotas.find(
    ({ field, min, max }) =>
      limits && (!Number.isInteger(limits[field]) || limits[field] < min || limits[field] > max),
  );
  const changes = groupChanges(initial?.grants ?? [], grants);
  const profileChanged =
    changes.length > 0 ||
    name.trim() !== (initial?.name ?? "") ||
    description.trim() !== (initial?.description ?? "");
  const dirty = profileChanged || modified.length > 0;
  const protectedGroup = !!(initial?.is_default || initial?.registration_default);
  const needsLibrary = initial?.registration_default && !initial.is_default && !grants.length;
  const missingRights = grants.some((g) => !Object.values(groupRights(g)).some(Boolean));
  const eligible = canInviteToGroup({ grants });
  const sources = all.filter((g) => g.group_id !== initial?.group_id);
  const assigned = new Set(libraries.map((l) => l.library_id));
  const available = [
    ...libraries,
    ...(initial?.grants ?? template?.grants ?? [])
      .filter((g) => !assigned.has(g.library_id))
      .map((g) => ({
        library_id: g.library_id,
        name: g.library_name || "书库 " + g.library_id.slice(0, 8),
        availability: "unknown" as const,
      })),
  ];
  const tabs = [
    { value: "libraries" as const, label: "书库权限", icon: <BookOpen size={16} /> },
    {
      value: "limits" as const,
      label: "使用限额",
      icon: <SlidersHorizontal size={16} />,
      badge: modified.length || undefined,
    },
  ];
  const requestClose = () => {
    if (!busy) dirty ? setConfirm("discard") : close();
  };
  async function submit(confirmed = false) {
    if (busy || !dirty || conflict) return;
    fail("");
    if (!name.trim() || needsLibrary || missingRights) {
      show("libraries");
      fail(
        !name.trim()
          ? "请填写组名"
          : needsLibrary
            ? "用于开放注册的自定义组必须保留至少一座书库。"
            : "请为已开放的每座书库设置权限。",
      );
      return;
    }
    if (invalid) {
      show("limits");
      fail(invalid.label + "应为 " + invalid.min + " 至 " + invalid.max + " 的整数");
      requestAnimationFrame(() => document.getElementById("limit-" + invalid.field)?.focus());
      return;
    }
    if (
      !confirmed &&
      initial &&
      ((changes.length > 0 && (initial.member_count || initial.pending_invites)) ||
        (modified.length > 0 && (initial.member_count || initial.is_default)))
    ) {
      setConfirm("apply");
      return;
    }
    setConfirm(undefined);
    setBusy(true);
    try {
      let data: AccessGroup;
      if (initial && !profileChanged && limits) {
        const value = await accountRequest<Limits>(
          "/admin/groups/" + initial.group_id + "/limits",
          "PUT",
          limits,
        );
        data = { ...initial, limits: value };
      } else {
        data = await accountRequest<AccessGroup>(
          "/admin/groups" + (initial ? "/" + initial.group_id : ""),
          initial ? "PUT" : "POST",
          {
            name: name.trim(),
            description: description.trim(),
            grants,
            revision: initial?.revision,
            limits:
              limits && (modified.length || template)
                ? { ...limits, revision: initial ? limits.revision : 1 }
                : undefined,
          },
        );
      }
      if (modified.length) void refreshProfile().catch(() => notify("请刷新页面查看最新限额", "info"));
      notify(initial ? "已保存「" + data.name + "」" : "已创建「" + data.name + "」", "success");
      saved(data);
    } catch (e) {
      if (e instanceof ApiError && (e.code === "REVISION_MISMATCH" || e.status === 404)) {
        setConflict(true);
        fail("角色组、书库或限额已变化，本次未保存。请关闭后重新打开，核对最新设置。");
      } else fail(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <GlassModal
        open
        size="lg"
        title={initial ? "编辑角色组" : "新建角色组"}
        subtitle={
          initial
            ? initial.name + " · " + initial.member_count + " 名成员"
            : template
              ? "复制「" + template.name + "」的书库权限与限额，不复制成员和邀请码。"
              : undefined
        }
        className="role-editor"
        onClose={requestClose}
        footer={
          <>
            <GlassButton disabled={busy} onClick={requestClose}>
              取消
            </GlassButton>
            <GlassButton
              variant="tinted"
              type="submit"
              form="group-editor"
              loading={busy}
              disabled={!dirty || conflict}
            >
              {initial ? "保存修改" : "创建角色组"}
            </GlassButton>
          </>
        }
      >
        <form
          id="group-editor"
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            e.stopPropagation();
            void submit();
          }}
          className="role-form"
        >
          <fieldset disabled={busy} className="role-name-fields">
            <GlassInput
              label="组名"
              autoComplete="off"
              maxLength={64}
              required
              placeholder="例如 VIP 听书组"
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
            <GlassInput
              label="说明（选填）"
              autoComplete="off"
              maxLength={256}
              placeholder="适用成员或用途"
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </fieldset>
          {error && (
            <p className="text-sm text-[var(--danger)]" role="alert">
              {error}
            </p>
          )}
          <GlassTabs
            items={tabs}
            value={tab}
            onChange={(v) => {
              show(v);
              if (!conflict) fail("");
            }}
            ariaLabel="角色组设置"
            className="w-full"
          />
          {tab === "libraries" ? (
            <fieldset disabled={busy} className="role-pane">
              {protectedGroup && (
                <p className="role-hint">开启书库后，成员可浏览和收听。关闭仅撤回本组授予的权限。</p>
              )}
              <GroupLibraries
                libraries={available}
                grants={grants}
                readerOnly={protectedGroup}
                apply={setGrants}
              />
              {needsLibrary ? (
                <InfoCallout tone="warning">本组用于开放注册，请保留至少一座书库。</InfoCallout>
              ) : !grants.length ? (
                <InfoCallout>目前只设置使用限额。新读者加入本组后暂时无法浏览或收听书籍。</InfoCallout>
              ) : !eligible ? (
                <InfoCallout tone="warning">
                  包含编辑、发布或管理权限，请手动添加成员。此组不能通过邀请码加入。
                </InfoCallout>
              ) : grants.some((g) => g.download) ? (
                <InfoCallout>本组可邀请注册，受邀读者也会获得已开启的书库下载权限。</InfoCallout>
              ) : (
                !protectedGroup && (
                  <p className="role-hint">本组可通过邀请码加入。个人和其他组的书库权限会保留。</p>
                )
              )}
              {!!changes.length && !!initial?.pending_invites && (
                <InfoCallout tone="warning">
                  保存权限更改后，本组 {initial.pending_invites} 个未用完的邀请码将失效。
                </InfoCallout>
              )}
            </fieldset>
          ) : limits && base ? (
            <div className="role-pane limit-panel">
              <div className="limit-description">
                <p>
                  {initial?.is_default ? "未入组账号沿用本组限额。" : ""}
                  加入多个组时，各项取最高值。下载限额不会授予下载权限。
                </p>
                {!!sources.length && (
                  <GlassButton size="sm" variant="subtle" disabled={busy} onClick={() => setCopy(true)}>
                    <Copy size={15} />
                    从其他组复制
                  </GlassButton>
                )}
              </div>
              <GroupLimitFields original={base} value={limits} disabled={busy} update={update} />
              {!!modified.length && (
                <GlassButton variant="ghost" size="sm" disabled={busy} onClick={() => update(base)}>
                  <RotateCcw size={14} />
                  还原本次限额修改
                </GlassButton>
              )}
            </div>
          ) : (
            <InfoCallout tone="warning">暂时无法获取限额，请重新打开。</InfoCallout>
          )}
        </form>
      </GlassModal>
      {copy && limits && (
        <CopyLimits
          sources={sources}
          target={name.trim() || "新角色组"}
          value={limits}
          close={() => setCopy(false)}
          apply={update}
        />
      )}
      <GlassModal
        open={!!confirm}
        size="sm"
        title={confirm === "discard" ? "放弃本次修改？" : "确认角色组变更"}
        onClose={() => setConfirm(undefined)}
        footer={
          <>
            <GlassButton onClick={() => setConfirm(undefined)}>继续编辑</GlassButton>
            {confirm === "discard" ? (
              <GlassButton variant="danger" onClick={close}>
                放弃修改
              </GlassButton>
            ) : (
              <GlassButton variant="tinted" onClick={() => submit(true)}>
                确认应用
              </GlassButton>
            )}
          </>
        }
      >
        {confirm === "discard" ? (
          <p>关闭后未保存的设置将丢失。</p>
        ) : (
          initial && (
            <div className="role-impact">
              <p>
                将更新「{initial.name}」的设置，影响 {initial.member_count} 名成员。
              </p>
              {!!modified.length && initial.is_default && <p>未入组的账号也会沿用新的默认限额。</p>}
              {changes.map(({ id, from, to }) => (
                <div key={id}>
                  <b>{available.find((l) => l.library_id === id)?.name}</b>
                  <span>
                    {from} → {to}
                  </span>
                </div>
              ))}
              {modified.map(({ field, label, unit }) => (
                <div key={field}>
                  <b>{label}</b>
                  <span>
                    {base?.[field]} → {limits?.[field]} {unit}
                  </span>
                </div>
              ))}
              {!!changes.length && !!initial.pending_invites && (
                <InfoCallout tone="warning">
                  {initial.pending_invites} 个未用完的邀请码将失效。已注册的账号会保留。
                </InfoCallout>
              )}
            </div>
          )
        )}
      </GlassModal>
    </>
  );
}
