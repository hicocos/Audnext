import { useEffect, useState, type FormEvent } from "react";
import { useSearchParams } from "react-router";
import { Copy, ListChecks, Save, Smartphone } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { GlassButton, GlassCard, GlassInput, GlassSelect, InfoCallout } from "@/components/glass";
import { ApiError, describeError } from "@/lib/api";
import { CopyLimits } from "./CopyLimits";
import { quotas } from "@/lib/rules";
import type { AccessGroup } from "@/lib/types";

const sections = [
  { title: "设备与收听", Icon: Smartphone, fields: quotas.slice(0, 4) },
  { title: "任务与同步", Icon: ListChecks, fields: quotas.slice(4) },
];

type Limits = AccessGroup["limits"];
interface Draft {
  original: Limits;
  value: Limits;
}

export function GroupLimits({
  visible,
  scope,
}: {
  visible: boolean;
  scope: { data?: AccessGroup[]; loading: boolean; error?: string; reload: () => void };
}) {
  const { accountRequest, refreshProfile } = useApp();
  const { notify } = useToast();
  const [params, setParams] = useSearchParams();
  const [copyTo, setCopyTo] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [saved, setSaved] = useState<Record<string, Limits>>({});
  const groups = scope.data ?? [];
  const selected = params.get("group");
  const role = groups.find((g) => (selected ? g.group_id === selected : g.is_default));
  const id = role?.group_id ?? "";
  const latest = saved[id]?.revision > (role?.limits.revision ?? 0) ? saved[id] : role?.limits;
  const draft = drafts[id];
  const value = draft?.value ?? latest;
  const stale = draft && draft.original.revision !== latest?.revision;
  const modified = draft && quotas.filter(({ field }) => draft.original[field] !== draft.value[field]);
  const dirty = Object.keys(drafts).length > 0;
  useEffect(() => {
    if (!dirty) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = true;
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  function update(next?: Limits) {
    setError("");
    setDrafts((old) => {
      const result = { ...old };
      const original = old[id]?.original ?? latest;
      if (next && original && quotas.some(({ field }) => next[field] !== original[field])) {
        result[id] = { original, value: next };
      } else {
        delete result[id];
      }
      return result;
    });
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!role || !draft || stale || saving || scope.loading || scope.error) return;
    const invalid = quotas.find(({ field, min, max }) => {
      const n = draft.value[field];
      return !Number.isInteger(n) || n < min || n > max;
    });
    if (invalid) {
      setError(invalid.label + "应为 " + invalid.min + " 至 " + invalid.max + " 的整数");
      document.getElementById("limit-" + invalid.field)?.focus();
      return;
    }
    setSaving(true);
    setError("");
    try {
      const result = await accountRequest<Limits>("/admin/groups/" + id + "/limits", "PUT", draft.value);
      setSaved((all) => ({ ...all, [id]: result }));
      update();
      scope.reload();
      void refreshProfile().catch(() => notify("账户限额刷新失败，请稍后刷新页面", "info"));
      notify("已保存「" + role.name + "」的使用限额", "success");
    } catch (reason) {
      if (reason instanceof ApiError && [404, 409].includes(reason.status)) {
        scope.reload();
        setError("角色组已更新，请核对后再保存");
      } else {
        setError(describeError(reason));
      }
    } finally {
      setSaving(false);
    }
  }

  if (!visible) return null;
  return (
    <form noValidate onSubmit={submit} className="space-y-4">
      {scope.error && (
        <InfoCallout tone="warning">
          角色组读取失败。{" "}
          <button type="button" className="underline" onClick={scope.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      <GlassCard className="space-y-4 limit-panel">
        <GlassSelect
          label="角色组"
          value={id}
          disabled={saving || scope.loading}
          onChange={(event) => {
            setError("");
            setParams({ tab: "limits", group: event.target.value }, { replace: true });
          }}
        >
          {!role && (
            <option value="" disabled>
              {scope.loading ? "正在读取…" : "请重新选择角色组"}
            </option>
          )}
          {groups.map((g) => (
            <option key={g.group_id} value={g.group_id}>
              {g.name}
              {drafts[g.group_id] ? " · 未保存" : ""}
            </option>
          ))}
        </GlassSelect>
        {role && value && (
          <>
            <div className="limit-description">
              <p>{role.is_default && "未入组的账号沿用此组限额。"}加入多个角色组时，各项取最高值。</p>
              {groups.length > 1 && (
                <GlassButton
                  variant="subtle"
                  size="sm"
                  onClick={() => setCopyTo(id)}
                  disabled={saving || scope.loading || !!scope.error || !!stale}
                >
                  <Copy size={15} />
                  从其他组复制
                </GlassButton>
              )}
            </div>
            {sections.map(({ title, Icon, fields }) => (
              <fieldset key={title} disabled={saving} className="limit-section">
                <legend>
                  <Icon size={16} />
                  {title}
                </legend>
                <div className="limit-grid">
                  {fields.map(({ field, label, min, max, unit }) => {
                    const changed = draft && draft.original[field] !== value[field];
                    const invalid =
                      !!changed &&
                      (!Number.isInteger(value[field]) || value[field] < min || value[field] > max);
                    return (
                      <GlassInput
                        key={field}
                        type="number"
                        id={"limit-" + field}
                        inputMode="numeric"
                        label={label}
                        min={min}
                        max={max}
                        required
                        data-changed={changed || undefined}
                        aria-invalid={invalid || undefined}
                        value={value[field] || ""}
                        onChange={(event) => update({ ...value, [field]: Number(event.target.value) })}
                        hint={
                          invalid
                            ? "请输入 " + min + "–" + max + " 的整数"
                            : changed
                              ? "原值 " + draft.original[field] + " " + unit
                              : min + "–" + max + " " + unit
                        }
                      />
                    );
                  })}
                </div>
              </fieldset>
            ))}
            {copyTo === id && !stale && (
              <CopyLimits
                sources={groups
                  .filter((g) => g.group_id !== id)
                  .map((g) =>
                    saved[g.group_id]?.revision > g.limits.revision ? { ...g, limits: saved[g.group_id] } : g,
                  )}
                target={role.name}
                value={value}
                apply={update}
                close={() => setCopyTo("")}
              />
            )}
          </>
        )}
        {stale && (
          <InfoCallout tone="warning">
            其他管理员已更新该组限额。当前保留了你的草稿，
            <button type="button" className="underline" onClick={() => update()}>
              载入最新值
            </button>
          </InfoCallout>
        )}
        {error && !stale && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {error}
          </p>
        )}
      </GlassCard>
      {draft && role && (
        <div className="rule-submit">
          <span className="limit-summary" role="status">
            已修改 {modified?.length} 项
          </span>
          <GlassButton variant="ghost" onClick={() => update()} disabled={saving}>
            放弃更改
          </GlassButton>
          <GlassButton
            type="submit"
            variant="tinted"
            loading={saving}
            disabled={stale || scope.loading || !!scope.error}
          >
            <Save size={16} />
            保存限额
          </GlassButton>
        </div>
      )}
    </form>
  );
}
