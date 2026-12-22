import { CopyButton } from "@/components/glass";
import { useState } from "react";
import { Unlink, KeyRound, LogOut, UserCheck, UserX } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { closurePending } from "@/lib/grants";
import { missingRooms } from "@/lib/telegramCommunity";
import { formatFullDateTime } from "@/lib/format";
import type { Member } from "@/lib/types";
import { GlassButton, GlassModal, GlassSlideToConfirm, InfoCallout } from "@/components/glass";

const actions = {
  unbind: {
    title: "解除 Telegram 绑定",
    description: "请先核实账号归属。受强制绑定规则约束的账号会立即退出并冻结，完成新绑定后可恢复登录。",
  },
  recovery: {
    title: "签发恢复码",
    description: "先核实账号归属。签发后，之前的恢复码立即失效。新恢复码只显示一次，可供读者重设密码。",
  },
  devices: { title: "撤销全部设备", description: "此账号的所有设备都将退出，需要重新登录。" },
  disable: { title: "停用账号", description: "此账号将立即退出所有设备，无法登录或访问书库。可以稍后恢复。" },
  restore: { title: "恢复账号", description: "此账号将重新获得原有的书库权限，服务期限保持不变。" },
  decline: { title: "驳回注销申请", description: "保留账号和个人数据，将本次注销申请标为已处理。" },
  erase: { title: "批准注销", description: "永久清理此账号及其个人数据。此操作无法撤销。" },
};
type Action = keyof typeof actions;
interface Reset {
  code: string;
  expires_in_seconds: number;
}

export function MemberSecurity({
  member,
  close,
  refresh,
}: {
  member: Member;
  close: () => void;
  refresh: (erase: boolean) => Promise<void>;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [action, setAction] = useState<Action>();
  const [reset, setReset] = useState<Reset>();
  const [busy, setBusy] = useState(false);
  const [visible, setVisible] = useState(false);
  const base = "/admin/users/" + member.user_id;

  async function submit() {
    if (!action || busy) return;
    setBusy(true);
    try {
      if (action === "recovery") {
        setReset(await accountRequest<Reset>(base + "/recovery", "POST"));
        setAction(undefined);
        return;
      }
      if (action === "disable" || action === "restore") {
        await accountRequest(base + "/state", "PUT", { disabled: action === "disable" });
      } else if (action === "unbind" && member.telegram_binding) {
        await accountRequest("/admin/telegram/bindings/" + member.telegram_binding, "DELETE");
      } else if (action === "devices") {
        await accountRequest(base + "/revoke-devices", "POST");
      } else if (action === "erase" || action === "decline")
        await accountRequest(base + "/closure", "POST", { erase: action === "erase" });
      notify(actions[action].title + "成功", "success");
      await refresh(action === "erase");
      close();
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open
      onClose={() => !busy && close()}
      size="sm"
      title={reset ? "密码恢复码" : "账号安全"}
      subtitle={member.username}
    >
      {reset ? (
        <div className="space-y-4">
          <InfoCallout tone="warning">
            请将恢复码安全地交给账号本人。恢复码在 {Math.floor(reset.expires_in_seconds / 60)}{" "}
            分钟内有效，关闭后无法再次查看。
          </InfoCallout>
          {visible && (
            <code className="block select-all break-all rounded-lg bg-[var(--glass-bg-subtle)] p-3 text-sm">
              {reset.code}
            </code>
          )}
          <div className="flex flex-wrap gap-2">
            <GlassButton onClick={() => setVisible(!visible)}>
              {visible ? "隐藏明文" : "显示明文"}
            </GlassButton>
            <CopyButton
              variant="tinted"
              value={reset.code}
              fallback="请手动选择并复制恢复码"
              onManual={() => setVisible(true)}
            >
              复制恢复码
            </CopyButton>
          </div>
        </div>
      ) : (
        <div className="space-y-4 text-sm">
          <p className="select-text break-all text-xs text-[var(--ink-muted)]">账号 ID · {member.user_id}</p>
          <p>
            {member.devices} 台设备 · {member.active_playback} 个播放会话 · {member.active_downloads} 项下载
          </p>
          {member.telegram_grace_until && member.telegram_missing && !member.disabled_at && (
            <InfoCallout tone="warning">
              等待重新加入{missingRooms(member.telegram_missing)}。网站访问宽限至{" "}
              {formatFullDateTime(member.telegram_grace_until)}，私聊自助已暂停。
            </InfoCallout>
          )}
          {member.telegram_frozen && !member.disabled_at && (
            <InfoCallout tone="warning">
              {member.telegram_missing ? (
                <div className="space-y-1">
                  <p>
                    已绑定 Telegram，仍需加入{missingRooms(member.telegram_missing)}
                    。回到机器人重新检查，通过后可重新登录。
                  </p>
                  <p>冻结于 {formatFullDateTime(member.telegram_frozen_at)}</p>
                  <p>
                    {member.telegram_delete_at
                      ? "删除前复查时间为 " +
                        formatFullDateTime(member.telegram_delete_at) +
                        "，仍未加入将删除账号和个人记录。"
                      : "当前没有自动删除计划。"}
                  </p>
                  {member.telegram_check_failed && <p>最近一次核验失败，系统将自动重试。</p>}
                </div>
              ) : (
                "读者需在网页登录时填写 Telegram 绑定码，绑定后自动解除冻结。"
              )}
            </InfoCallout>
          )}
          {member.disabled_at && <p>停用于 {formatFullDateTime(member.disabled_at)}</p>}
          <div className="grid gap-3">
            {!member.disabled_at && (
              <GlassButton onClick={() => setAction("recovery")}>
                <KeyRound size={16} />
                签发恢复码
              </GlassButton>
            )}
            {member.telegram_binding && (
              <GlassButton onClick={() => setAction("unbind")}>
                <Unlink size={16} />
                解除 Telegram 绑定
              </GlassButton>
            )}
            <GlassButton onClick={() => setAction("devices")} disabled={!member.devices}>
              <LogOut size={16} />
              撤销全部设备
            </GlassButton>
            {member.disabled_at ? (
              <GlassButton variant="tinted" onClick={() => setAction("restore")}>
                <UserCheck size={16} />
                恢复账号
              </GlassButton>
            ) : (
              <GlassButton variant="danger" onClick={() => setAction("disable")}>
                <UserX size={16} />
                停用账号
              </GlassButton>
            )}
          </div>
          {closurePending(member) && (
            <div className="space-y-3 border-t border-[var(--glass-border-subtle)] pt-4">
              <h3 className="font-semibold">待审核的注销申请</h3>
              <p>申请时间 · {formatFullDateTime(member.closure_requested_at)}</p>
              <div className="flex flex-wrap gap-2">
                <GlassButton onClick={() => setAction("decline")}>驳回注销申请</GlassButton>
                <GlassButton variant="danger" onClick={() => setAction("erase")}>
                  批准注销
                </GlassButton>
              </div>
            </div>
          )}
        </div>
      )}
      <GlassModal
        open={!!action}
        title={action ? actions[action].title : ""}
        onClose={() => !busy && setAction(undefined)}
        size="sm"
        footer={
          action &&
          action !== "erase" && (
            <>
              <GlassButton disabled={busy} onClick={() => setAction(undefined)}>
                取消
              </GlassButton>
              <GlassButton
                variant={
                  action === "unbind" || action === "devices" || action === "disable" ? "danger" : "tinted"
                }
                loading={busy}
                onClick={submit}
              >
                确认{actions[action].title}
              </GlassButton>
            </>
          )
        }
      >
        {action && (
          <div className="space-y-4 text-sm leading-7">
            <strong>{member.username}</strong>
            <p>{actions[action].description}</p>
            {action === "erase" && (
              <GlassSlideToConfirm label="向右滑动以确认永久清理数据" onConfirm={submit} disabled={busy} />
            )}
          </div>
        )}
      </GlassModal>
    </GlassModal>
  );
}
