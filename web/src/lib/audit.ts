import type { AuditEvent } from "./types";

export const eventLabels: Record<string, string> = {
  signed_in: "登录成功",
  signed_out: "退出登录",
  password_changed: "修改密码",
  device_revoked: "撤销设备",
  other_devices_revoked: "撤销其他设备",
  closure_requested: "申请注销",
  closure_declined: "驳回注销申请",
  closure_erased: "批准注销",
  account_joined: "新账号注册",
  password_reset_issued: "签发恢复码",
  account_created: "创建账号",
  account_disabled: "停用账号",
  account_restored: "恢复账号",
  administrator_revoked_devices: "管理员撤销全部设备",
  membership_renewed_with_points: "积分续期",
  membership_extended_by_administrator: "管理员延期",
  membership_points_adjusted: "调整积分",
  membership_reward_claimed: "领取积分奖励",
  membership_points_policy_updated: "修改积分策略",
  membership_account_erased: "到期注销",
  email_verified: "验证邮箱",
  email_removed: "移除邮箱",
  email_challenge: "申请邮箱验证",
  invite_created: "签发邀请",
  renewal_codes_created: "生成续期码",
  membership_codes_changed: "管理邀请码与续期码",
  renewal_code_redeemed: "兑换续期码",
  invite_revoked: "撤销邀请",
  invite_batch_revoked: "批量撤销邀请码",
  invite_history_removed: "删除邀请记录",
  library_grant_changed: "修改书库权限",
  download_group_changed: "调整下载组",
  job_submitted: "提交任务",
  job_cancelled: "取消任务",
  job_retried: "重试任务",
  scan_automation_changed: "修改自动扫描设置",
  operations_queue_changed: "调整任务队列",
  library_review_policy: "修改入库审核规则",
  metadata_updated: "编辑书目",
  entity_avatar_updated: "更新作者或演播者头像",
  entity_avatar_reset: "恢复作者或演播者默认头像",
  publication_changed: "更新发布状态",
  catalog_batch_item_saved: "替换书目标签",
  catalog_batch_submitted: "提交批量标签任务",
  site_message_future_users_changed: "修改站内消息的新用户接收设置",
  site_message_sent: "发送站内消息",
  site_message_recalled: "撤回站内消息",
  site_message_history_removed: "删除站内消息发送记录",
  feedback_reviewed: "处理反馈",
  feedback_history_removed: "移除已解决反馈",
  site_rules_updated: "修改站点规则",
  telegram_grace_started: "进入 Telegram 退群宽限期",
  telegram_grace_cancelled: "已重新加入 Telegram 社群",
  telegram_auto_renew: "修改到期自动续期授权",
  telegram_auto_renewed: "Telegram 积分自动续期",
  telegram_announcements: "修改 Telegram 站点通知订阅",
  telegram_operator_authorized: "授权 Telegram 工单管理",
  telegram_leaderboard: "修改匿名积分榜参与状态",
  telegram_pair_requested: "生成 Telegram 一次性绑定链接",
  telegram_referral_created: "领取好友邀请码",
  telegram_broadcast_queued: "提交 Telegram 广播",
  telegram_delivery_retry: "重新投递 Telegram 消息",
  telegram_voucher_created: "生成续期码",
  telegram_voucher_redeemed: "使用续期码",
  telegram_voucher_revoked: "撤销续期码",
  book_requested: "提交求书工单",
  telegram_community_configured: "修改 Telegram 加入规则",
  telegram_community_frozen: "未满足 Telegram 加入要求，账号冻结",
  telegram_community_restored: "通过 Telegram 加入验证，账号解冻",
  telegram_departure_erased: "离开 Telegram 社群超期，已清理账号",
  telegram_menu_updated: "修改 Telegram 菜单与提醒",
  telegram_expiry_subscription: "变更 Telegram 到期提醒订阅",
  telegram_configured: "修改 Telegram 机器人配置",
  telegram_removed: "清除 Telegram 机器人配置",
  telegram_test: "验证 Telegram 连接",
  telegram_bound: "绑定 Telegram",
  telegram_unbound: "解除 Telegram 绑定",
  plugin_changed: "切换内置插件",
  plugin_package_installed: "安装插件",
  plugin_package_updated: "更新插件",
  plugin_package_uninstalled: "卸载插件",
  plugin_package_configured: "修改插件配置",
  plugin_package_downloads_changed: "调整插件下载限制",
  plugin_package_enabled: "启用插件",
  plugin_package_disabled: "停用插件",
  geetest_settings_updated: "修改极验人机验证",
  smtp_settings_updated: "修改邮件设置",
  mail_template_changed: "修改邮件模板",
  administrator_initialized: "初始化管理员",
  audit_policy_changed: "调整日志保留时长",
  routine_events_cleared: "清理日常日志",
  devices_removed: "删除设备",
  access_group_created: "新建角色组",
  access_group_limits_updated: "修改角色组限额",
  access_group_updated: "修改角色组",
  access_group_deleted: "删除角色组",
  access_members_changed: "调整角色组成员",
  scan_root_bound: "绑定扫描目录",
  scan_root_detached: "解除目录绑定",
  scan_item_retry: "重新扫描书目",
};

export const objectLabels: Record<string, string> = {
  item_id: "书目",
  entity_id: "作者或演播者",
  job_id: "任务",
  feedback_id: "反馈",
  library_id: "书库",
  notification_id: "通知",
  request_id: "请求",
  device_id: "设备",
  invite_id: "邀请码",
  batch_id: "邀请批次",
  group_id: "角色组",
  root_id: "扫描目录",
};

export const routineActions = [
  "signed_in",
  "signed_out",
  "device_revoked",
  "devices_removed",
  "email_challenge",
  "job_submitted",
  "catalog_batch_item_saved",
  "feedback_reviewed",
];

export interface AuditPolicy {
  revision: number;
  routine_days: number;
  important_days: number;
  routine: number;
  important: number;
}

export function auditTitle({ action, details }: Pick<AuditEvent, "action" | "details">) {
  const count = details.count;
  if (action.startsWith("plugin_package_") && eventLabels[action]) {
    const label =
      action === "plugin_package_downloads_changed"
        ? details.downloads_disabled
          ? "设置暂停音频下载"
          : "恢复插件下载规则"
        : eventLabels[action];
    const name = typeof details.plugin_id === "string" ? " · " + details.plugin_id : "";
    return (
      label +
      name +
      (details.confirmed_access_risk === true ? " · 已确认播放风险" : "") +
      (details.confirmed_expansion === true ? " · 已确认扩大音频权限" : "")
    );
  }
  if (action === "membership_reward_claimed" && typeof details.delta === "number")
    return (details.task === "checkin" ? "每日签到" : "听书达标") + " · +" + details.delta + " 分";
  if (action === "invite_created" && typeof details.quantity === "number" && details.quantity > 1) {
    return "批量签发 " + details.quantity + " 份邀请";
  }
  if (action === "membership_codes_changed") {
    const op =
      ({ disable: "停用", enable: "启用", revoke: "撤销", delete: "删除" } as Record<string, string>)[
        String(details.action)
      ] ?? "管理";
    return (
      op +
      (details.kind === "renewal" ? "续期码" : "邀请码") +
      (typeof count === "number" ? " · " + count + " 个" : "")
    );
  }
  if (action === "renewal_code_redeemed")
    return "兑换续期码 · " + (details.days ? details.days + " 天" : "长期有效");
  if (action === "invite_history_removed" && typeof count === "number")
    return "删除 " + count.toLocaleString("zh-CN") + " 条邀请记录";
  if (action === "routine_events_cleared" && typeof count === "number")
    return "清理 " + count.toLocaleString("zh-CN") + " 条日常日志";
  if (action === "audit_policy_changed" && typeof details.routine_days === "number")
    return "日常日志保留 " + details.routine_days + " 天";
  if (action === "access_members_changed") {
    const add = Array.isArray(details.added) ? details.added.length : 0;
    const remove = Array.isArray(details.removed) ? details.removed.length : 0;
    if (add || remove)
      return [add ? "加入 " + add + " 人" : "", remove ? "移出 " + remove + " 人" : ""]
        .filter(Boolean)
        .join("、");
  }
  if (action === "device_revoked" && details.removed) return "删除并撤销设备";
  return eventLabels[action] || action;
}
