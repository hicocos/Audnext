import { useState } from "react";
import { AccountGroups } from "./AccountGroups";
import { Save } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import {
  changedRights,
  freshMember,
  rightsFor,
  updateRights,
  personalRights,
  describeRights,
  type Rights,
} from "@/lib/grants";
import type { Library, Member } from "@/lib/types";
import { GlassButton, GlassModal, GlassSelect, GlassSwitch, InfoCallout } from "@/components/glass";

const options: { key: keyof Rights; label: string; help: string }[] = [
  { key: "read", label: "浏览书库", help: "查看书目和封面。关闭时一并取消收听和下载权限。" },
  { key: "play", label: "在线收听", help: "允许在已授权的设备上播放录音。" },
  { key: "group", label: "加入下载组", help: "允许下载该书库的原始音频文件。" },
  { key: "edit", label: "编辑书目", help: "调整书目信息，批量替换标签。" },
  { key: "publish", label: "审核与发布", help: "管理书目的发布状态。" },
  { key: "manage", label: "管理书库", help: "调整审核规则，执行扫描并处理媒体任务。" },
];

export function MemberAccess({
  member,
  libraries,
  close,
  update,
}: {
  member: Member;
  libraries: Library[];
  close: () => void;
  update: (member: Member) => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [library, setLibrary] = useState(
    () =>
      member.grants.find((grant) => libraries.some((lib) => lib.library_id === grant.library_id))
        ?.library_id ||
      libraries[0]?.library_id ||
      "",
  );
  const [showGroups, setShowGroups] = useState(false);
  const [draft, setDraft] = useState<Rights>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [discard, setDiscard] = useState<string>();
  const actual = rightsFor(member.grants.find((grant) => grant.library_id === library));
  const before = personalRights(member, library);
  const rights = draft ?? before;
  const changed = changedRights(before, rights);
  const dirty = changed.grant || changed.group;
  const target = libraries.find((lib) => lib.library_id === library);

  function switchLibrary(id: string) {
    if (busy) return;
    if (dirty && discard === undefined) {
      setDiscard(id);
      return;
    }
    if (!id) {
      close();
      return;
    }
    setLibrary(id);
    setDraft(undefined);
    setDiscard(undefined);
    setError("");
  }

  async function save() {
    if (busy || !dirty || !target) return;
    setBusy(true);
    setError("");
    const base = "/admin/users/" + member.user_id;
    let wroteGrant = false;
    let completed = false;
    try {
      const current = await freshMember(accountRequest, member);
      if (!current) throw new Error("找不到该账号，请刷新账号列表。");
      const latest = personalRights(current, library);
      const stale = changedRights(before, latest);
      if (stale.grant || stale.group || current.disabled_at !== member.disabled_at) {
        update(current);
        setDraft(undefined);
        setError("账号或权限刚刚发生变化，已载入最新状态，请重新确认。");
        return;
      }
      if (changed.grant) {
        const { read, play, edit, publish, manage } = rights;
        await accountRequest(base + "/grants/" + library, "PUT", {
          read,
          play,
          edit,
          publish,
          manage,
          download: false,
        });
        wroteGrant = true;
      }
      if (changed.group) {
        await accountRequest(base + "/download-groups/" + library, "PUT", { enabled: rights.group });
      }
      completed = true;
      const saved = await freshMember(accountRequest, member);
      if (!saved) throw new Error("账号不再可用");
      update(saved);
      setDraft(undefined);
      notify("已保存「" + target.name + "」的权限", "success");
    } catch (e) {
      const latest = await freshMember(accountRequest, member).catch(() => undefined);
      if (latest) update(latest);
      setError(
        (completed
          ? "写入已完成，但刷新状态失败。"
          : wroteGrant
            ? "基础权限已保存，下载组变更未能确认。"
            : "") +
          describeError(e) +
          (latest ? " 已重新读取账号状态。" : " 请刷新账号列表后核对。"),
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open
      onClose={() => switchLibrary("")}
      title="书库权限"
      subtitle={member.username}
      footer={
        <>
          <GlassButton disabled={busy} onClick={() => switchLibrary("")}>
            关闭
          </GlassButton>
          {!showGroups && (
            <GlassButton variant="tinted" loading={busy} disabled={!dirty || !target} onClick={save}>
              <Save size={16} />
              保存权限
            </GlassButton>
          )}
        </>
      }
    >
      {!member.administrator && (
        <div className="choice-strip mb-4" role="group" aria-label="授权方式">
          <button
            type="button"
            aria-pressed={!showGroups}
            disabled={busy}
            onClick={() => setShowGroups(false)}
          >
            个人授权{dirty ? " · 未保存" : ""}
          </button>
          <button type="button" aria-pressed={showGroups} disabled={busy} onClick={() => setShowGroups(true)}>
            角色组 · {member.groups?.length || 0}
          </button>
        </div>
      )}
      {showGroups ? (
        <AccountGroups member={member} update={update} busy={busy} setBusy={setBusy} dirty={dirty} />
      ) : target ? (
        <div className="space-y-4">
          <GlassSelect
            label="授权书库"
            value={library}
            disabled={busy}
            onChange={(event) => switchLibrary(event.target.value)}
          >
            {libraries.map((lib) => (
              <option value={lib.library_id} key={lib.library_id}>
                {lib.name}
              </option>
            ))}
          </GlassSelect>
          {!!member.groups?.length && (
            <InfoCallout title={"当前权限 · " + describeRights(actual)}>
              已加入 {member.groups.map((g) => g.name).join("、")}
              。下方仅修改个人授权，角色组仍可提供相同权限。
              <button
                type="button"
                className="ml-1 underline"
                disabled={busy}
                onClick={() => setShowGroups(true)}
              >
                查看分组
              </button>
            </InfoCallout>
          )}
          {member.disabled_at && (
            <InfoCallout tone="warning">
              账号已停用。可以预先设置权限，恢复账号后才能使用。当前无法新增下载组成员。
            </InfoCallout>
          )}
          <div className="grid gap-3">
            {options.map(({ key, label, help }) => (
              <div
                key={key}
                className={key === "edit" ? "border-t border-[var(--glass-border-subtle)] pt-3" : ""}
              >
                <GlassSwitch
                  label={label}
                  description={help}
                  checked={rights[key]}
                  disabled={
                    busy ||
                    ((key === "group" || key === "play") && !rights.read) ||
                    (key === "group" && !!member.disabled_at && !before.group)
                  }
                  onChange={(enabled) => setDraft(updateRights(rights, key, enabled))}
                />
              </div>
            ))}
          </div>
          {dirty && (
            <p className="text-sm text-[var(--ink-secondary)]">
              保存后，{member.username} 在这座书库的个人授权为
              {options
                .filter((option) => rights[option.key])
                .map((option) => option.label)
                .join("、") || "无"}
              。
            </p>
          )}
          {error && <InfoCallout tone="warning">{error}</InfoCallout>}
        </div>
      ) : (
        <p className="text-sm">暂无可授权的书库。</p>
      )}
      <GlassModal
        open={discard !== undefined}
        title="放弃权限修改"
        size="sm"
        onClose={() => setDiscard(undefined)}
        footer={
          <>
            <GlassButton onClick={() => setDiscard(undefined)}>继续编辑</GlassButton>
            <GlassButton variant="danger" onClick={() => switchLibrary(discard || "")}>
              放弃修改
            </GlassButton>
          </>
        }
      >
        <p className="text-sm">当前书库的权限尚未保存，离开后本次修改会丢失。</p>
      </GlassModal>
    </GlassModal>
  );
}
