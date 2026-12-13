import { Check, Flame, Gift, Headphones, Medal } from "lucide-react";
import { Link } from "react-router";
import { GlassButton } from "@/components/glass";
import { formatPoints } from "@/lib/format";
import { milestones, remainingRewards } from "@/lib/membership";
import type { RewardProgress, RewardRules } from "@/lib/types";
import "@/styles/membership.css";

export type RewardTask = "checkin" | "listening";

interface Props {
  rules: RewardRules;
  progress: RewardProgress;
  disabled: boolean;
  claiming?: RewardTask;
  onClaim: (task: RewardTask) => void;
}

export function RewardTasks({ rules: r, progress: p, disabled, claiming, onClaim }: Props) {
  const { checkin, listening, seconds, streakBonus, weekBonus } = remainingRewards(r, p);
  const left = seconds < 60 ? seconds + " 秒" : Math.ceil(seconds / 60) + " 分钟";
  const pending = checkin + listening;
  const next = milestones.find((m) => m.days > p.listening_days);
  const current = milestones.filter((m) => m.days <= p.listening_days).at(-1);
  const hasTasks = r.checkin_points > 0 || r.listen_points > 0;
  if (!hasTasks && !current) return null;
  return (
    <section className="reader-rewards" aria-label="积分任务">
      {hasTasks && (
        <div className="points-heading">
          <h3>今日任务</h3>
          <span className="reward-total" role="status">
            {pending ? "还可得 " + formatPoints(pending) + " 分" : "已全部领取"}
          </span>
        </div>
      )}
      {r.checkin_points > 0 && (
        <div className="reward-title">
          <span className="reward-icon">
            <Flame size={19} />
          </span>
          <div>
            <h4>每日签到</h4>
            <p>
              {streakBonus
                ? "连签第 " + (p.streak + 1) + " 天 · 含加赠 " + formatPoints(streakBonus) + " 分"
                : !r.streak_bonus
                  ? "已连签 " + p.streak + " 天"
                  : p.streak
                    ? "已签 " +
                      p.streak +
                      " 天 · 再签 " +
                      (7 - (p.streak % 7)) +
                      " 天加 " +
                      formatPoints(r.streak_bonus) +
                      " 分"
                    : "连签 7 天加 " + formatPoints(r.streak_bonus) + " 分"}
            </p>
          </div>
          <GlassButton
            variant={p.checked_in ? "subtle" : "tinted"}
            size="sm"
            disabled={disabled || p.checked_in}
            loading={claiming === "checkin"}
            pendingLabel="签到中"
            onClick={() => onClaim("checkin")}
          >
            {p.checked_in ? (
              <>
                <Check size={16} />
                已签到
              </>
            ) : (
              <>签到 +{formatPoints(checkin)} 分</>
            )}
          </GlassButton>
        </div>
      )}
      {r.listen_points > 0 && (
        <div className="reward-title">
          <span className="reward-icon">
            <Headphones size={19} />
          </span>
          <div>
            <h4>每日听书</h4>
            <p>
              {p.listening_claimed
                ? "已听 " + Math.floor(p.listened_ms / 60000) + " 分钟"
                : seconds > 0
                  ? "再听 " + left + "领 " + formatPoints(r.listen_points) + " 分"
                  : weekBonus
                    ? "含周奖励 " + formatPoints(weekBonus) + " 分"
                    : "已达标，今天领取"}
            </p>
            <progress
              className="reward-meter"
              aria-label="听书目标进度"
              value={Math.min(p.listened_ms, r.listen_minutes * 60000)}
              max={r.listen_minutes * 60000}
            />
          </div>
          {seconds === 0 || p.listening_claimed ? (
            <GlassButton
              size="sm"
              variant={p.listening_claimed ? "subtle" : "tinted"}
              disabled={disabled || p.listening_claimed}
              loading={claiming === "listening"}
              pendingLabel="领取中"
              onClick={() => onClaim("listening")}
            >
              {p.listening_claimed ? (
                <>
                  <Check size={16} />
                  已领取
                </>
              ) : (
                <>领取 +{formatPoints(listening)} 分</>
              )}
            </GlassButton>
          ) : (
            <Link className="glass-button button-subtle button-sm" to="/reader/catalog">
              去听书
            </Link>
          )}
        </div>
      )}
      {r.weekly_bonus > 0 && r.listen_points > 0 && (
        <div className="reward-week">
          <Gift size={16} aria-hidden="true" />
          <span>本周听书领奖 {p.week.length} 天</span>
          <strong>
            {p.week.length >= 5
              ? "已达标"
              : weekBonus
                ? "今天加 " + formatPoints(weekBonus) + " 分"
                : "满 5 天加 " + formatPoints(r.weekly_bonus) + " 分"}
          </strong>
        </div>
      )}
      {(r.listen_points > 0 || current) && (
        <details className="reward-medal">
          <summary>
            <Medal size={16} aria-hidden="true" />
            听书勋章
            <strong>{current?.label ?? "待解锁"}</strong>
          </summary>
          <p>
            累计领奖 {p.listening_days} 天
            {next
              ? " · 再领 " + (next.days - p.listening_days) + " 天解锁「" + next.label + "」"
              : " · 已集齐"}
          </p>
        </details>
      )}
    </section>
  );
}
