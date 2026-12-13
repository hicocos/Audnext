import { useState } from "react";
import { Link } from "react-router";
import { CalendarCheck, ChevronRight, Coins, Gift, Headphones, Save, Ticket, Users } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import { formatPoints } from "@/lib/format";
import { affordableDays, maximumWeek, noRewards, plans, presets, renewalCost } from "@/lib/membership";
import type { PointsPolicy, RewardRules } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassSwitch,
  GlassTabs,
  InfoCallout,
  RefreshButton,
  SectionHeader,
} from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import "@/styles/membership.css";

interface Overview {
  day: string;
  checkins: number;
  listening: number;
  awarded: number;
  redeemed: number;
  renewed_days: number;
  active: number;
  permanent: number;
  expiring: number;
  grace: number;
}

const fields = {
  points_per_day: ["每天所需积分", 1, 2147483647],
  checkin_points: ["每日签到", 0, 1000000],
  streak_bonus: ["每连签 7 天加赠", 0, 1000000],
  listen_minutes: ["每日听书分钟", 1, 1440],
  listen_points: ["达标奖励", 0, 1000000],
  weekly_bonus: ["本周达标 5 天加赠", 0, 1000000],
  week_discount: ["周卡减免", 0, 90],
  month_discount: ["月卡减免", 0, 90],
  year_discount: ["年卡减免", 0, 90],
} as const;
type Field = keyof typeof fields;
type Draft = Record<Field, string> & { enabled: boolean };
const keys = Object.keys(fields) as Field[];
const tabs = [
  { value: "rewards", label: "任务奖励", icon: <Gift size={16} /> },
  { value: "plans", label: "续期优惠", icon: <Ticket size={16} /> },
];
function draftOf(policy: PointsPolicy): Draft {
  const values = { points_per_day: policy.points_per_day, ...(policy.rewards ?? noRewards) };
  const strings = Object.fromEntries(keys.map((k) => [k, String(values[k])])) as Record<Field, string>;
  return { ...strings, enabled: policy.enabled };
}

function readRules(input: Draft) {
  const rewards = { ...noRewards };
  for (const key of Object.keys(noRewards) as (keyof RewardRules)[]) rewards[key] = Number(input[key]);
  return { enabled: input.enabled, points_per_day: Number(input.points_per_day), rewards };
}

function valid(input: Draft, key: Field) {
  const [, min, max] = fields[key];
  const value = Number(input[key]);
  return input[key] !== "" && Number.isInteger(value) && value >= min && value <= max;
}

export function AdminPointsPage() {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const path = "/admin/membership-points/policy";
  const { data: policy, error, loading, reload } = useAccountData<PointsPolicy>(path);
  const overview = useAccountData<Overview>("/admin/membership-points/overview");
  const [draft, setDraft] = useState<Draft>();
  const [tab, setTab] = useState("rewards");
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const saved = draftOf(policy ?? { enabled: false, points_per_day: 1 });
  const input = draft ?? saved;
  const dirty = policy && (input.enabled !== saved.enabled || keys.some((k) => saved[k] !== input[k]));
  const invalid = keys.find((k) => !valid(input, k));
  const next = readRules(input);
  const r = next.rewards;
  const maxWeek = maximumWeek(r);
  const preset = presets.find(
    (p) =>
      next.points_per_day === p.rate && keys.every((k) => k === "points_per_day" || p.rewards[k] === r[k]),
  );
  function edit(changes: Partial<Draft>) {
    setSaveError("");
    setDraft({ ...input, ...changes });
  }
  async function save(event: React.FormEvent) {
    event.preventDefault();
    if (!dirty || invalid || saving || loading || error) return;
    setSaveError("");
    setSaving(true);
    try {
      await accountRequest(path, "PUT", next);
      notify("积分策略已保存", "success");
      setDraft(undefined);
      reload();
      overview.reload();
    } catch (e) {
      setSaveError(describeError(e));
    } finally {
      setSaving(false);
    }
  }

  function field(key: Field) {
    const [label, min, max] = fields[key];
    const off = (key === "weekly_bonus" && !r.listen_points) || (key === "streak_bonus" && !r.checkin_points);
    return (
      <GlassInput
        label={label}
        type="number"
        inputMode="numeric"
        min={min}
        max={max}
        required
        aria-invalid={!valid(input, key) || undefined}
        value={input[key]}
        onChange={(event) => {
          const value = event.target.value;
          const changes: Partial<Draft> = { [key]: value };
          if (key === "listen_points" && value !== "" && Number(value) === 0) changes.weekly_bonus = "0";
          if (key === "checkin_points" && value !== "" && Number(value) === 0) changes.streak_bonus = "0";
          edit(changes);
        }}
        disabled={saving || off}
      />
    );
  }

  return (
    <div className="space-y-4 points-admin">
      <SectionHeader
        title="积分与会员"
        actions={
          <RefreshButton
            failed={!!error || !!overview.error}
            aria-label="刷新积分与会员"
            size="icon"
            onClick={() => {
              reload();
              overview.reload();
            }}
            loading={loading || overview.loading}
            disabled={saving || !!dirty}
          />
        }
      />
      {error && <InfoCallout tone="warning">{error}</InfoCallout>}
      {loading && !policy && <PageLoading />}
      {policy && (
        <>
          <GlassCard className="points-pulse">
            <div className="points-heading">
              <h2>今日动态</h2>
              <GlassBadge tone={policy.enabled ? "success" : "neutral"}>
                {policy.enabled ? "积分已启用" : "积分已暂停"}
              </GlassBadge>
            </div>
            <Activity data={overview.data} loading={overview.loading} />
            {overview.error && (
              <button className="text-sm underline" onClick={overview.reload}>
                重新读取统计
              </button>
            )}
          </GlassCard>
          <div className="points-layout">
            <GlassCard>
              <form className="space-y-5" noValidate onSubmit={save}>
                <GlassSwitch
                  label="启用积分"
                  description="开放任务奖励、管理员调分和读者自助续期。"
                  checked={input.enabled}
                  onChange={(enabled) => edit({ enabled })}
                  disabled={saving}
                />
                <div className="space-y-2">
                  <div className="points-heading">
                    <h2>快捷方案</h2>
                    <span className="points-help">{preset?.label ?? "自定义"}</span>
                  </div>
                  <div role="group" aria-label="选择积分方案" className="points-presets">
                    {presets.map((p) => (
                      <button
                        type="button"
                        key={p.label}
                        disabled={saving}
                        aria-pressed={p === preset}
                        onClick={() => {
                          setSaveError("");
                          setDraft(
                            draftOf({ enabled: input.enabled, points_per_day: p.rate, rewards: p.rewards }),
                          );
                        }}
                      >
                        <strong>{p.label}</strong>
                        <span>听 {p.rewards.listen_minutes} 分钟</span>
                      </button>
                    ))}
                  </div>
                  <p className="points-help">
                    选择方案会填入奖励、费率和优惠，保存后生效。积分开关保持不变。
                  </p>
                </div>
                {field("points_per_day")}
                <GlassTabs
                  items={tabs}
                  value={tab}
                  onChange={setTab}
                  ariaLabel="积分规则"
                  className="w-full"
                />
                {tab === "rewards" ? (
                  <>
                    <section className="space-y-2">
                      <h3 className="points-subhead">
                        <CalendarCheck size={17} /> 签到奖励
                      </h3>
                      <div className="points-inputs">
                        {field("checkin_points")}
                        {field("streak_bonus")}
                      </div>
                      <p className="points-help">连续签到每满 7 天再奖励一次，漏签后重新累计。</p>
                    </section>
                    <section className="space-y-2">
                      <h3 className="points-subhead">
                        <Headphones size={17} /> 听书挑战
                      </h3>
                      <div className="points-inputs">
                        {field("listen_minutes")}
                        {field("listen_points")}
                      </div>
                      {field("weekly_bonus")}
                      <p className="points-help">
                        按北京时间每日结算。周一至周日领满 5 天听书奖励，自动加赠一次。每日奖励填 0
                        可关闭对应任务。
                      </p>
                    </section>
                  </>
                ) : (
                  <section className="space-y-3">
                    <h3 className="points-subhead">
                      <Ticket size={17} /> 续期减免（%）
                    </h3>
                    {plans.map((plan) => (
                      <div key={plan.days} className="points-plan-edit">
                        {field(plan.discount)}
                        <div>
                          <small>{plan.days} 天</small>
                          <strong>
                            {invalid ? "—" : formatPoints(renewalCost(next, plan.days)) + " 分"}
                          </strong>
                        </div>
                      </div>
                    ))}
                    <p className="points-help">
                      可填 0 至 90，填 10 即减免
                      10%。只有天数恰好匹配才享受优惠，折后积分向上取整。其他天数按日计费。
                    </p>
                  </section>
                )}
                {invalid && (
                  <p role="alert" className="points-error">
                    {fields[invalid][0]}应为 {fields[invalid][1]} 至 {formatPoints(fields[invalid][2])}{" "}
                    之间的整数。
                  </p>
                )}
                {saveError && (
                  <p role="alert" className="points-error">
                    {saveError}
                  </p>
                )}
                <div className="flex flex-wrap gap-2">
                  <GlassButton
                    type="submit"
                    variant="tinted"
                    loading={saving}
                    disabled={!dirty || !!invalid || loading || !!error}
                  >
                    <Save size={16} />
                    保存积分策略
                  </GlassButton>
                  {dirty && (
                    <GlassButton
                      disabled={saving}
                      onClick={() => {
                        setSaveError("");
                        setDraft(undefined);
                      }}
                    >
                      撤销修改
                    </GlassButton>
                  )}
                </div>
                {!input.enabled && (
                  <p className="points-help">
                    暂停后保留已有积分和账单，会员期限照常计算，管理员仍能免费延期。
                  </p>
                )}
              </form>
            </GlassCard>
            <div className="min-w-0 space-y-4">
              <GlassCard className="space-y-3">
                <div className="points-heading">
                  <h2>读者收益预览</h2>
                  {dirty && <GlassBadge tone="warning">未保存</GlassBadge>}
                </div>
                <div className="points-estimate">
                  <span>一周最高可得</span>
                  <strong>{invalid ? "—" : formatPoints(maxWeek)} 分</strong>
                  <p>
                    {!invalid && maxWeek
                      ? "单次最多可续 " +
                        formatPoints(affordableDays({ ...next, enabled: true }, maxWeek)) +
                        " 天"
                      : "设置每日奖励后查看可续天数。"}
                  </p>
                </div>
                <dl className="points-costs">
                  {plans.map((plan) => {
                    const cost = renewalCost(next, plan.days);
                    const saved = next.points_per_day * plan.days - cost;
                    return (
                      <div key={plan.days}>
                        <dt>
                          {plan.title} · {plan.days} 天
                        </dt>
                        <dd>
                          {!invalid && saved > 0 && <small>省 {formatPoints(saved)} 分</small>}
                          <strong>{invalid ? "—" : formatPoints(cost) + " 分"}</strong>
                        </dd>
                      </div>
                    );
                  })}
                </dl>
              </GlassCard>
              <GlassCard className="space-y-3">
                <h2 className="points-subhead">
                  <Users size={18} />
                  会员概况
                </h2>
                <dl className="points-costs" aria-busy={overview.loading}>
                    {(
                      [
                        ["长期有效", overview.data?.permanent],
                        ["限时有效", overview.data?.active],
                        ["7 天内到期", overview.data?.expiring],
                        ["宽限期内", overview.data?.grace],
                      ] as const
                    ).map(([label, count]) => (
                      <div key={label}>
                        <dt>{label}</dt>
                        <dd>{count === undefined ? "—" : formatPoints(count)} 人</dd>
                      </div>
                    ))}
                </dl>
                <Link className="text-link min-h-11" to="/admin/users">
                  调整积分与期限
                  <ChevronRight size={16} />
                </Link>
              </GlassCard>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

function Activity({ data, loading }: { data?: Overview; loading: boolean }) {
  return (
    <>
      <dl aria-busy={loading}>
        {(
          [
            ["签到", data?.checkins, CalendarCheck],
            ["听书领奖", data?.listening, Headphones],
            ["奖励发放", data?.awarded, Gift],
            ["续期消耗", data?.redeemed, Coins],
          ] as const
        ).map(([title, value, Icon], i) => (
          <div key={title}>
            <dt>
              <Icon size={15} />
              {title}
            </dt>
            <dd>
              {value === undefined ? "—" : formatPoints(value)} <span>{i < 2 ? "人" : "分"}</span>
            </dd>
          </div>
        ))}
      </dl>
      <p className="points-help" role="status">
        {data
          ? `${data.day} · 北京时间 · 今日积分续期 ${formatPoints(data.renewed_days)} 天`
          : loading ? "正在读取今日动态…" : "暂时无法读取今日数据"}
      </p>
    </>
  );
}
