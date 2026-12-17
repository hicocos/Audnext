import { ScanAutomationButton } from "@/components/admin/ScanAutomation";
import { RefreshButton } from "@/components/glass";
import { useEffect, useState } from "react";
import { useMediaQuery } from "@/hooks/useMediaQuery";
import { useSearchParams } from "react-router";
import { Save } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { GroupLimits } from "@/components/admin/GroupLimits";
import { readerGroup } from "@/lib/grants";
import { ApiError, describeError } from "@/lib/api";
import { REGISTRATION_MODE_LABELS } from "@/lib/format";
import { changes, reconcileRules, ruleLabels } from "@/lib/rules";
import type { AdminRules, AccessGroup } from "@/lib/types";
import {
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassSelect,
  GlassSwitch,
  GlassTabs,
  GlassTextarea,
  InfoCallout,
} from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";

type Key = keyof AdminRules;
const ruleSections = [
  { id: "site", label: "站点信息" },
  { id: "access", label: "注册维护" },
  { id: "scan", label: "扫描设置" },
  { id: "limits", label: "使用限额" },
] as const;

export function AdminSettingsPage() {
  const compact = useMediaQuery("(width < 22.5rem)");
  const { accountRequest, syncSite } = useApp();
  const { notify } = useToast();
  const path = "/admin/rules";
  const [params, setParams] = useSearchParams();
  const section = ruleSections.find((s) => s.id === params.get("tab"))?.id || "site";
  function switchTo(tab: string, focus?: string) {
    const next = new URLSearchParams(params);
    next.set("tab", tab);
    setParams(next, { replace: true });
    if (focus) requestAnimationFrame(() => document.getElementById(focus)?.focus());
  }
  const initial = useAccountData<AdminRules>(path);
  const scope = useAccountData<AccessGroup[]>("/admin/groups");
  const [base, setBase] = useState<AdminRules>();
  const [draft, setDraft] = useState<AdminRules>();
  const [latest, setLatest] = useState<AdminRules>();
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState("");
  const saved = base ?? initial.data;
  const rules = draft ?? saved;
  const changed = saved && rules ? changes(saved, rules) : [];
  const dirty = changed.length > 0;
  const conflict = saved && rules && latest ? reconcileRules(saved, rules, latest) : undefined;
  const eligible = scope.data?.filter(readerGroup) ?? [];
  const labels = new Map(eligible.map((group) => [group.group_id, group.name]));

  useEffect(() => {
    if (!dirty) return;
    function warn(e: BeforeUnloadEvent) {
      e.preventDefault();
      e.returnValue = true;
    }
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  function field(key: Key, value: AdminRules[Key]) {
    if (rules) setDraft({ ...rules, [key]: value });
  }
  function text(key: Key, values: AdminRules) {
    if (key === "registration") return REGISTRATION_MODE_LABELS[values.registration];
    if (key === "maintenance" || key === "scanner_parse_subtitle")
      return values[key] ? "已开启" : "已关闭";
    if (key === "default_group_id")
      return values.default_group_id
        ? labels.get(values.default_group_id) || values.default_group_id
        : "未指定";
    return String(values[key] || "未填写");
  }
  function discard() {
    setDraft(undefined);
    setLatest(undefined);
    setConfirm(false);
    setError("");
  }
  async function load() {
    if (!saved) {
      initial.reload();
      scope.reload();
      return;
    }
    setBusy(true);
    setError("");
    try {
      const current = await accountRequest<AdminRules>(path);
      scope.reload();
      if (dirty) setLatest(current);
      else setBase(current);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }
  async function save() {
    if (!rules || !dirty || busy) return;
    setBusy(true);
    setError("");
    try {
      const updated = await accountRequest<AdminRules>(path, "PUT", {
        ...rules,
        name: rules.name.trim(),
      });
      setBase(updated);
      discard();
      const { name, version, announcement, contact, help, registration, maintenance } = updated;
      syncSite({ name, version, announcement, contact, help, registration, maintenance });
      notify("站点规则已更新", "success");
    } catch (e) {
      setConfirm(false);
      if (e instanceof ApiError && e.status === 409) {
        try {
          setLatest(await accountRequest<AdminRules>(path));
        } catch {
          setError("站点规则有更新。暂时无法读取最新版本，请刷新核对，草稿会保留。");
        }
      } else {
        setError(describeError(e));
        notify(describeError(e), "error");
      }
    } finally {
      setBusy(false);
    }
  }
  function merge(keep: boolean) {
    if (!conflict || !latest) return;
    const merged = { ...conflict.merged };
    if (!keep) for (const key of conflict.conflicts) Object.assign(merged, { [key]: latest[key] });
    setBase(latest);
    setDraft(merged);
    setLatest(undefined);
    setConfirm(false);
    notify("已合并最新规则，请核对后再保存", "info");
  }
  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!rules?.name.trim()) {
      notify("请填写站点名称", "error");
      switchTo("site", "rule-name");
      return;
    }
    if (
      changed.includes("maintenance") ||
      changed.includes("registration") ||
      changed.includes("default_group_id")
    )
      setConfirm(true);
    else void save();
  }

  return (
    <div className="space-y-5">
      <header className="rules-heading">
        <h1 className="page-heading">站点规则与配额</h1>
        <RefreshButton
          aria-label="刷新"
          size={compact ? "icon" : "md"}
          failed={!!(error || initial.error || scope.error)}
          onClick={load}
          loading={busy || initial.loading || scope.loading}
        >
          {compact ? undefined : "刷新"}
        </RefreshButton>
      </header>
      {(error || initial.error) && <InfoCallout tone="warning">{error || initial.error}</InfoCallout>}
      {initial.loading && !rules && <PageLoading />}
      {rules && (
        <>
          <GlassTabs
            ariaLabel="设置分类"
            className="settings-tabs w-full"
            items={ruleSections.map(({ id, label }) => ({ value: id, label }))}
            value={section}
            onChange={switchTo}
          />
          <GroupLimits visible={section === "limits"} scope={scope} />
          <form hidden={section === "limits"} noValidate onSubmit={submit} className="space-y-4">
            <fieldset disabled={busy} className="min-w-0">
              {section === "site" && (
                <GlassCard className="space-y-4">
                  <h2 className="sr-only">站点信息</h2>
                  <div className="grid gap-4 md:grid-cols-2">
                    <GlassInput
                      label="站点名称"
                      id="rule-name"
                      required
                      maxLength={100}
                      value={rules.name}
                      onChange={(event) => field("name", event.target.value)}
                    />
                    <GlassInput
                      label="联系方式（选填）"
                      maxLength={200}
                      value={rules.contact}
                      onChange={(event) => field("contact", event.target.value)}
                    />
                    <GlassTextarea
                      label="全站公告"
                      maxLength={500}
                      hint="展示在登录页和读者首页，最多 500 字。"
                      value={rules.announcement}
                      onChange={(event) => field("announcement", event.target.value)}
                    />
                    <GlassTextarea
                      label="帮助说明或文档链接"
                      maxLength={300}
                      hint="最多 300 字。"
                      value={rules.help}
                      onChange={(event) => field("help", event.target.value)}
                    />
                  </div>
                </GlassCard>
              )}
              {section === "scan" && (
                <GlassCard className="space-y-4">
                  <h2 className="font-semibold">全站有声书扫描</h2>
                  <ScanAutomationButton />
                  <GlassSwitch
                    label="从书名目录拆分副标题"
                    description="默认关闭。开启后，按两侧都有空格的连字符「 - 」拆分。保存后对所有书库的下次扫描生效。"
                    checked={rules.scanner_parse_subtitle}
                    disabled={busy}
                    onChange={(value) => field("scanner_parse_subtitle", value)}
                  />
                  <div className="space-y-1 rounded-xl bg-[var(--accent-soft)] p-4 text-sm leading-relaxed">
                    <p className="break-all font-medium">{"刘慈欣/三体 - 地球往事{张三}/"}</p>
                    <p role="status" className="text-[var(--ink-secondary)]">
                      {rules.scanner_parse_subtitle
                        ? "书名「三体」，副标题「地球往事」，演播者「张三」。"
                        : "书名「三体 - 地球往事」，演播者「张三」。"}
                    </p>
                  </div>
                  <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
                    这里只拆分目录里的书名。音频标签和其他文件的取值顺序可在各书库的「有声书识别」中调整。
                  </p>
                </GlassCard>
              )}
              {section === "access" && (
                <GlassCard className="space-y-4">
                  <h2 className="font-semibold">注册与维护</h2>
                  <div className="grid items-start gap-4 md:grid-cols-2">
                    <GlassSelect
                      label="新账号注册模式"
                      value={rules.registration}
                      onChange={(event) => field("registration", event.target.value)}
                    >
                      {Object.entries(REGISTRATION_MODE_LABELS).map(([name, label]) => (
                        <option key={name} value={name}>
                          {label}
                        </option>
                      ))}
                    </GlassSelect>
                    <GlassSelect
                      label="默认授权角色组"
                      value={rules.default_group_id}
                      onChange={(event) => field("default_group_id", event.target.value)}
                      disabled={scope.loading || !!scope.error}
                      hint="开放注册时自动入组。使用邀请码时以邀请码指定的角色组为准。"
                    >
                      {!labels.has(rules.default_group_id) && (
                        <option value={rules.default_group_id} disabled>
                          {scope.loading ? "正在读取…" : "请重新选择角色组"}
                        </option>
                      )}
                      {eligible.map((group) => (
                        <option key={group.group_id} value={group.group_id}>
                          {group.name}
                        </option>
                      ))}
                    </GlassSelect>
                  </div>
                  {scope.error && (
                    <InfoCallout tone="warning">
                      角色组读取失败。
                      <button type="button" className="underline" onClick={scope.reload}>
                        重试
                      </button>
                    </InfoCallout>
                  )}
                  <GlassSwitch
                    label="开启全站维护模式"
                    description="维护期间暂停新账号注册、音频播放和原始文件下载。"
                    disabled={busy}
                    checked={rules.maintenance}
                    onChange={(value) => field("maintenance", value)}
                  />
                </GlassCard>
              )}
            </fieldset>
            {dirty && (
              <div className="rule-submit">
                <span className="mr-auto text-[.8125rem] text-[var(--ink-secondary)]" role="status">
                  {changed.length} 项未保存
                </span>
                <GlassButton onClick={discard} variant="ghost" disabled={busy}>
                  放弃更改
                </GlassButton>
                <GlassButton type="submit" variant="tinted" loading={busy} aria-label="保存站点规则">
                  <Save size={16} />
                  保存<span className="-ml-2 hidden sm:inline">站点规则</span>
                </GlassButton>
              </div>
            )}
          </form>
        </>
      )}
      <GlassModal
        open={confirm}
        onClose={() => !busy && setConfirm(false)}
        title="确认全站变更"
        footer={
          <>
            <GlassButton onClick={() => setConfirm(false)} disabled={busy}>
              返回修改
            </GlassButton>
            <GlassButton variant="tinted" onClick={save} loading={busy}>
              确认保存
            </GlassButton>
          </>
        }
      >
        <div className="space-y-3 text-sm">
          {rules &&
            changed.map((key) => (
              <p key={key}>
                <strong>{ruleLabels[key]}</strong> · {text(key, rules)}
              </p>
            ))}
          {rules?.maintenance && <InfoCallout tone="warning">维护期间暂停注册、播放和下载。</InfoCallout>}
        </div>
      </GlassModal>
      <GlassModal
        open={!!latest}
        onClose={() => setLatest(undefined)}
        title="核对最新规则"
        footer={
          <>
            {conflict?.conflicts.length ? (
              <GlassButton onClick={() => merge(false)}>冲突项采用线上值</GlassButton>
            ) : null}
            <GlassButton variant="tinted" onClick={() => merge(true)}>
              {conflict?.conflicts.length ? "冲突项保留我的修改" : "合并到草稿"}
            </GlassButton>
          </>
        }
      >
        {latest && conflict && rules && (
          <div className="space-y-4 text-sm">
            <p>合并时会保留双方修改的不同字段，合并后仍需手动保存。</p>
            {conflict.conflicts.map((key) => (
              <div key={key} className="space-y-1 rounded-xl bg-[var(--glass-bg-subtle)] p-3">
                <strong>{ruleLabels[key]}</strong>
                <p>线上 · {text(key, latest)}</p>
                <p>我的修改 · {text(key, rules)}</p>
              </div>
            ))}
          </div>
        )}
      </GlassModal>
    </div>
  );
}
