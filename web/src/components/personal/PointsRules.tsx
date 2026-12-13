import { useState } from "react";
import { CalendarCheck, ChevronRight, CircleHelp, Gift, Headphones, Ticket } from "lucide-react";
import { GlassModal, RefreshButton } from "@/components/glass";
import { formatPoints } from "@/lib/format";
import { maximumWeek, plans, renewalCost } from "@/lib/membership";
import type { PointsPolicy } from "@/lib/types";
import "@/styles/membership.css";

function EarningRules({ policy }: { policy: PointsPolicy }) {
  const r = policy.rewards;
  if (!r) return <p className="points-help">暂未读取到任务规则</p>;
  if (!r.checkin_points && !r.listen_points) return <p className="points-help">暂无积分任务</p>;
  return (
    <dl className="points-costs earning-rules">
      {r.checkin_points > 0 && (
        <div>
          <dt>
            <CalendarCheck size={17} />
            每日签到
          </dt>
          <dd>+{formatPoints(r.checkin_points)} 分</dd>
        </div>
      )}
      {r.streak_bonus > 0 && (
        <div>
          <dt>每连签 7 天</dt>
          <dd>额外 +{formatPoints(r.streak_bonus)} 分</dd>
        </div>
      )}
      {r.listen_points > 0 && (
        <div>
          <dt>
            <Headphones size={17} />
            每天听满 {r.listen_minutes} 分钟
          </dt>
          <dd>+{formatPoints(r.listen_points)} 分</dd>
        </div>
      )}
      {r.weekly_bonus > 0 && (
        <div>
          <dt>每周听书领奖 5 天</dt>
          <dd>额外 +{formatPoints(r.weekly_bonus)} 分</dd>
        </div>
      )}
    </dl>
  );
}

export function PointsRules({ policy }: { policy: PointsPolicy }) {
  const [open, setOpen] = useState(false);
  const r = policy.rewards;
  const weekly = r && maximumWeek(r);
  return (
    <>
      <button type="button" className="points-rule-link" onClick={() => setOpen(true)} aria-haspopup="dialog">
        <CircleHelp size={16} aria-hidden="true" />
        积分规则
        <ChevronRight size={15} aria-hidden="true" />
      </button>
      {open && (
        <GlassModal open title="积分规则" onClose={() => setOpen(false)}>
          <div className="points-guide space-y-5">
            <section>
              <div className="points-heading">
                <h3>
                  <Gift size={18} />
                  赚积分
                </h3>
                {!!weekly && <span>每周最多 {formatPoints(weekly)} 分</span>}
              </div>
              <EarningRules policy={policy} />
              {!!weekly && <p className="points-help">当天领取 · 北京时间 0 点重置</p>}
              {!!r?.listen_points && (
                <p className="points-help">
                  听书按已同步时长计算{r.weekly_bonus > 0 ? " · 每周一重新累计" : ""}
                </p>
              )}
            </section>
            <section>
              <div className="points-heading">
                <h3>
                  <Ticket size={18} />
                  积分续期
                </h3>
                <span>{formatPoints(policy.points_per_day)} 分 / 天</span>
              </div>
              <dl className="points-costs">
                {plans.map((plan) => (
                  <div key={plan.days}>
                    <dt>
                      {plan.title} · {plan.days} 天
                    </dt>
                    <dd>
                      {!!r?.[plan.discount] && <small>减 {r[plan.discount]}%</small>}
                      <strong>{formatPoints(renewalCost(policy, plan.days))} 分</strong>
                    </dd>
                  </div>
                ))}
              </dl>
              <p className="points-help">长期账号无需续期 · 其他天数按日计费</p>
            </section>
          </div>
        </GlassModal>
      )}
    </>
  );
}

export function AdminRewardPreview({
  policy,
  loading,
  reload,
}: {
  policy: PointsPolicy;
  loading: boolean;
  reload: () => void;
}) {
  const weekly = policy.rewards && maximumWeek(policy.rewards);
  return (
    <div>
      <div className="points-balance">
        <div className="points-heading">
          <h3 className="points-subhead">
            <Gift size={18} />
            读者奖励 · 管理员仅预览
          </h3>
          <RefreshButton
            size="icon"
            variant="ghost"
            aria-label="刷新积分"
            loading={loading}
            failed={false}
            onClick={reload}
          />
        </div>
        <div className="points-heading">
          {!!weekly && <strong>每周最多 {formatPoints(weekly)} 分</strong>}
          <span>{formatPoints(policy.points_per_day)} 分续 1 天</span>
        </div>
      </div>
      <EarningRules policy={policy} />
    </div>
  );
}
