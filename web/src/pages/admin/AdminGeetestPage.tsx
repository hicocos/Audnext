import { useState, useEffect, type FormEvent } from "react";
import { Save, UserCheck } from "lucide-react";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassModal,
  GlassSelect,
  GlassSwitch,
  InfoCallout,
  RefreshButton,
  SectionHeader,
} from "@/components/glass";
import { GeetestCredentials } from "@/components/admin/GeetestCredentials";
import { PageLoading } from "@/components/layout/PageOutlet";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useActionResult } from "@/hooks/useActionResult";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import { challenge, type CaptchaMode } from "@/lib/geetest";
import {
  modes,
  availableScenes,
  needsInvisibleTest,
  testCaptcha,
  toggleAll,
  type Rules,
  type Settings,
  type CredentialInput,
  type Policy,
} from "@/lib/geetestSettings";
import "@/styles/geetest.css";

const endpoint = "/admin/geetest";
const hint = "text-sm leading-relaxed text-[var(--ink-secondary)]";
const languages = {
  auto: "跟随浏览器",
  zho: "简体中文",
  "zho-tw": "繁体中文（台湾）",
  "zho-hk": "繁体中文（香港）",
  eng: "英语",
  jpn: "日语",
  kor: "韩语",
};

interface SceneProps {
  policy: Policy;
  ready: boolean;
  change: (patch: Partial<Policy>) => void;
}

function SceneSettings({ policy: p, ready, change }: SceneProps) {
  const scenes = availableScenes(p.scenes);
  const count = scenes.filter(({ id }) => p.scenes[id]).length;
  const all = count === scenes.length;
  return (
    <GlassCard className="geetest-scenes">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 font-semibold">
          验证场景
          <span className="text-xs font-normal tabular-nums text-[var(--ink-muted)]">
            {count} / {scenes.length}
          </span>
        </h2>
        <button
          className="min-h-11 text-sm font-medium text-[var(--accent)] disabled:opacity-50"
          type="button"
          disabled={!ready}
          onClick={() => change({ scenes: toggleAll(p.scenes, !all) })}
        >
          {all ? "全部关闭" : "全部开启"}
        </button>
      </div>
      <p className={hint}>
        {ready ? "每个场景可单独选择一种极验方法。" : "请先验证并保存极验，再开启场景。"}
      </p>
      <div className="geetest-choices">
        {scenes.map(({ id, label }) => {
          const selected = p.scenes[id];
          const update = (mode: CaptchaMode | null) => change({ scenes: { ...p.scenes, [id]: mode } });
          return (
            <div className="geetest-selection" key={id}>
              <GlassSwitch
                label={label}
                disabled={!ready}
                checked={!!selected}
                onChange={(on) => update(on ? "smart" : null)}
              />
              {selected && (
                <GlassSelect
                  aria-label={label + "验证方法"}
                  value={selected}
                  disabled={!ready}
                  onChange={(event) => update(event.target.value as CaptchaMode)}
                >
                  {modes.map(({ value, label }) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </GlassSelect>
              )}
            </div>
          );
        })}
      </div>
    </GlassCard>
  );
}

function AdvancedSettings({ policy: p, ready, change }: SceneProps) {
  return (
    <GlassCard>
      <details>
        <summary className="cursor-pointer font-semibold">高级设置</summary>
        <div className="mt-4 grid gap-4 sm:grid-cols-2">
          <GlassSelect
            label="验证界面语言"
            value={p.language}
            onChange={(e) => change({ language: e.target.value })}
          >
            {Object.entries(languages).map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </GlassSelect>
          <GlassSelect
            label="加载超时"
            value={p.timeout_ms}
            onChange={(e) => change({ timeout_ms: Number(e.target.value) })}
          >
            {Array.from({ length: 13 }, (_, i) => i + 3).map((s) => (
              <option key={s} value={s * 1000}>
                {s} 秒
              </option>
            ))}
          </GlassSelect>
          <GlassSwitch
            label="隐藏验证成功提示"
            checked={p.hide_success}
            onChange={(hide_success) => change({ hide_success })}
          />
          <GlassSwitch
            label="点击遮罩关闭"
            checked={p.outside_close}
            onChange={(outside_close) => change({ outside_close })}
          />
          {ready && (
            <GlassSwitch
              label="拦截高频 IP"
              checked={p.check_ip}
              onChange={(check_ip) => change({ check_ip })}
              description="仅对无感验证生效。请先在极验控制台开启 IP 检测结果返回。"
            />
          )}
        </div>
        {(p.scenes.login || p.scenes.invite) && (
          <div className="grid gap-4 mt-4 sm:grid-cols-2">
            {(["login", "invite"] as const).map((scene) => {
              const name = scene === "login" ? "login_after" : "invite_after";
              return (
                p.scenes[scene] && (
                  <GlassSelect
                    key={scene}
                    label={scene === "login" ? "同一账号登录" : "同一邀请码检查"}
                    value={p[name]}
                    onChange={(e) => change({ [name]: Number(e.target.value) })}
                  >
                    {[0, 1, 2, 3, 4, 5].map((n) => (
                      <option key={n} value={n}>
                        {n === 0 ? "每次验证" : "每分钟从第 " + (n + 1) + " 次开始"}
                      </option>
                    ))}
                  </GlassSelect>
                )
              );
            })}
          </div>
        )}
      </details>
    </GlassCard>
  );
}

export function AdminGeetestPage() {
  const { accountRequest, syncSite } = useApp();
  const { notify } = useToast();
  const [savedRules, reportRules] = useActionResult();
  const initial = useAccountData<Settings>(endpoint);
  const [base, setBase] = useState<Settings>();
  const [draft, setDraft] = useState<Rules>();
  const [saving, setSaving] = useState<"settings" | "credentials">();
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState(false);
  const busy = !!saving;
  const saved = base ?? initial.data;
  const rules = draft ?? saved;
  const ready = !!saved?.provider?.verified;
  const dirty = !!(
    saved &&
    draft &&
    (draft.enabled !== saved.enabled || JSON.stringify(draft.policy) !== JSON.stringify(saved.policy))
  );

  useEffect(() => {
    if (!dirty) return;
    function warn(e: BeforeUnloadEvent) {
      e.preventDefault();
      e.returnValue = true;
    }
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  function discard() {
    setDraft(undefined);
    setError("");
  }
  function changePolicy(patch: Partial<Policy>) {
    if (!rules) return;
    setError("");
    setDraft({ enabled: rules.enabled, policy: { ...rules.policy, ...patch } });
  }

  function apply(next: Settings) {
    setBase(next);
    setError("");
    syncSite({});
  }

  async function saveCredential(profile: CredentialInput | null) {
    if (!saved || busy) return;
    setSaving("credentials");
    try {
      const revision = saved.revision;
      const path = endpoint + "/credential";
      if (profile) {
        const geetest = await challenge(profile.captcha_id, saved.policy);
        apply(await accountRequest<Settings>(path, "POST", { revision, ...profile, geetest }));
      } else {
        apply(await accountRequest<Settings>(path, "DELETE", { revision }));
        setDraft((current) =>
          current
            ? {
                enabled: false,
                policy: { ...current.policy, scenes: toggleAll(current.policy.scenes, false) },
              }
            : undefined,
        );
      }
    } finally {
      setSaving(undefined);
    }
  }

  async function saveRules() {
    if (!saved || !rules || busy || !dirty) return;
    setSaving("settings");
    setConfirm(false);
    setError("");
    try {
      if (needsInvisibleTest(saved, rules)) {
        try {
          await testCaptcha(accountRequest, saved, "invisible");
        } catch (reason) {
          reportProblem(`未保存设置。无感验证测试未通过，${describeError(reason)}`);
          return;
        }
      }
      apply(
        await accountRequest<Settings>(endpoint, "PUT", {
          revision: saved.revision,
          enabled: rules.enabled,
          policy: rules.policy,
        }),
      );
      discard();
      reportRules("success");
    } catch (reason) {
      reportProblem(describeError(reason));
    } finally {
      setSaving(undefined);
    }
  }
  function reportProblem(message: string) {
    setError(message);
    notify(message, "error");
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!saved || !rules || !dirty || busy) return;
    const selected = Object.values(rules.policy.scenes);
    if (rules.enabled && !selected.some(Boolean)) return reportProblem("请至少开启一个验证场景");
    if (rules.enabled && !ready) return reportProblem("请先验证并保存极验");
    if (
      rules.enabled &&
      rules.policy.scenes.login &&
      (!saved.enabled ||
        saved.policy.scenes.login !== rules.policy.scenes.login ||
        saved.policy.login_after !== rules.policy.login_after)
    )
      return setConfirm(true);
    void saveRules();
  }
  const loginMode = modes.find((m) => m.value === rules?.policy.scenes.login);
  return (
    <div className="space-y-4">
      <SectionHeader
        title="人机验证"
        actions={
          <>
            {savedRules && !dirty && (
              <span role="status" className="text-sm text-[var(--positive)]">
                已保存
              </span>
            )}
            <RefreshButton
              loading={initial.loading}
              failed={!!initial.error}
              disabled={dirty || busy}
              onClick={() => {
                discard();
                setBase(undefined);
                initial.restart();
              }}
            >
              刷新
            </RefreshButton>
          </>
        }
      />
      {initial.error && <InfoCallout tone="warning">{initial.error}</InfoCallout>}
      {initial.loading && !saved && <PageLoading />}
      {saved && rules && (
        <>
          <fieldset disabled={saving === "settings"} className="min-w-0">
            <GeetestCredentials saved={saved} busy={saving === "credentials"} onCommit={saveCredential} />
          </fieldset>
          <form id="geetest-rules" className="space-y-4" onSubmit={submit}>
            <fieldset className="min-w-0 space-y-4" disabled={busy}>
              <GlassCard className="space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <GlassSwitch
                    label="启用人机验证"
                    checked={rules.enabled}
                    disabled={busy || (!ready && !rules.enabled)}
                    onChange={(enabled) => {
                      setDraft({ enabled, policy: rules.policy });
                      setError("");
                    }}
                  />
                  {rules.enabled !== saved.enabled ? (
                    <GlassBadge tone="warning">{rules.enabled ? "待启用" : "待关闭"}</GlassBadge>
                  ) : (
                    <GlassBadge tone={saved.enabled ? "success" : "neutral"}>
                      {saved.enabled ? "运行中" : "已关闭"}
                    </GlassBadge>
                  )}
                </div>
                <div className={"flex items-center gap-2 " + hint}>
                  <UserCheck size={16} aria-hidden="true" />
                  站点管理员自动免验
                </div>
              </GlassCard>
              <SceneSettings ready={ready} policy={rules.policy} change={changePolicy} />
              <AdvancedSettings ready={ready} policy={rules.policy} change={changePolicy} />
            </fieldset>
            {error && (
              <div role="alert">
                <InfoCallout tone="warning">{error}</InfoCallout>
              </div>
            )}
          </form>
          {dirty && (
            <div className="rule-submit">
              <GlassButton variant="ghost" onClick={discard} disabled={busy}>
                放弃更改
              </GlassButton>
              <GlassButton
                type="submit"
                form="geetest-rules"
                variant="tinted"
                loading={saving === "settings"}
                disabled={busy}
              >
                <Save size={16} />
                保存设置
              </GlassButton>
            </div>
          )}
          <GlassModal
            open={confirm}
            onClose={() => setConfirm(false)}
            title="确认登录验证"
            size="sm"
            footer={
              <>
                <GlassButton onClick={() => setConfirm(false)}>返回</GlassButton>
                <GlassButton variant="tinted" onClick={saveRules}>
                  确认保存
                </GlassButton>
              </>
            }
          >
            <p className={hint}>
              普通读者登录时将使用「{loginMode?.label}
              」。无法显示极验的客户端在触发验证时将无法登录。站点管理员自动免验。
            </p>
          </GlassModal>
        </>
      )}
    </div>
  );
}
