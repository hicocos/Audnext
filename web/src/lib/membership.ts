import type { PointsPolicy, PointsReceipt, RewardProgress, RewardRules } from "./types";

export const noRewards: RewardRules = {
  checkin_points: 0,
  streak_bonus: 0,
  listen_minutes: 30,
  listen_points: 0,
  weekly_bonus: 0,
  week_discount: 0,
  month_discount: 0,
  year_discount: 0,
};

export const plans = [
  { title: "周卡", days: 7, discount: "week_discount" },
  { title: "月卡", days: 30, discount: "month_discount" },
  { title: "年卡", days: 365, discount: "year_discount" },
] as const;

export const presets = [
  {
    label: "轻松签到",
    rate: 10,
    rewards: {
      ...noRewards,
      checkin_points: 2,
      streak_bonus: 6,
      listen_minutes: 15,
      listen_points: 2,
      weekly_bonus: 5,
      month_discount: 5,
      year_discount: 10,
    },
  },
  {
    label: "听书挑战",
    rate: 10,
    rewards: {
      checkin_points: 1,
      streak_bonus: 5,
      listen_minutes: 30,
      listen_points: 5,
      weekly_bonus: 10,
      week_discount: 5,
      month_discount: 10,
      year_discount: 20,
    },
  },
  {
    label: "深度听友",
    rate: 15,
    rewards: {
      checkin_points: 2,
      streak_bonus: 10,
      listen_minutes: 60,
      listen_points: 8,
      weekly_bonus: 20,
      week_discount: 10,
      month_discount: 15,
      year_discount: 25,
    },
  },
];

export function renewalCost(policy: PointsPolicy, days: number) {
  const plan = plans.find((p) => p.days === days);
  const percent = plan && policy.rewards ? policy.rewards[plan.discount] : 0;
  return Math.ceil((policy.points_per_day * days * (100 - percent)) / 100);
}

// Discounts apply to exact plan lengths only, so the cost is not monotone.
export function affordableDays(policy: PointsPolicy, balance: number) {
  if (!policy.enabled || policy.points_per_day <= 0) return 0;
  const regular = Math.min(3650, Math.floor(balance / policy.points_per_day));
  return Math.max(regular, ...plans.map(({ days }) => (renewalCost(policy, days) <= balance ? days : 0)));
}

export function remainingRewards(r: RewardRules, p: RewardProgress) {
  const streakBonus = !p.checked_in && p.streak % 7 === 6 ? r.streak_bonus : 0;
  const weekBonus = !p.listening_claimed && p.week.length === 4 ? r.weekly_bonus : 0;
  const checkin = p.checked_in || !r.checkin_points ? 0 : r.checkin_points + streakBonus;
  const listening = p.listening_claimed || !r.listen_points ? 0 : r.listen_points + weekBonus;
  const seconds = Math.max(0, Math.ceil((r.listen_minutes * 60000 - p.listened_ms) / 1000));
  return { checkin, listening, seconds, streakBonus, weekBonus };
}

export function maximumWeek(r: RewardRules) {
  return 7 * (r.checkin_points + r.listen_points) + r.streak_bonus + r.weekly_bonus;
}

export const receiptLabels: Record<PointsReceipt["kind"], string> = {
  adjust: "积分调整",
  renew: "积分续期",
  extend: "免费延期",
  checkin: "每日签到",
  listening: "听书达标",
};

export const milestones = [
  { days: 1, label: "初闻" },
  { days: 7, label: "入耳" },
  { days: 30, label: "知音" },
  { days: 100, label: "百日听友" },
  { days: 365, label: "四季听友" },
];
