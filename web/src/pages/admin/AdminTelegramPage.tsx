import { useEffect, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { TelegramShare } from "@/components/admin/telegram/TelegramShare";
import { TelegramCommunity } from "@/components/admin/telegram/TelegramCommunity";
import { requiredRooms, roomLabel, type CommunityDraft } from "@/lib/telegramCommunity";
import { TelegramOperations } from "@/components/admin/telegram/TelegramOperations";
import { TelegramStudio } from "@/components/admin/telegram/TelegramStudio";
import type { TelegramMenu } from "@/lib/telegramMenu";
import { ArrowUpRight, Link2, PlugZap, Send, Users } from "lucide-react";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassSwitch,
  GlassTabs,
  InfoCallout,
  RefreshButton,
  SectionHeader,
} from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { ApiError, describeError } from "@/lib/api";
import { validBotToken, type TelegramSettings } from "@/lib/telegram";
import "@/styles/telegram.css";
import "@/styles/telegram-studio.css";

const endpoint = "/admin/telegram";
const tabs = [
  { value: "connection" as const, label: "连接与绑定", compactLabel: "连接" },
  { value: "services" as const, label: "读者服务", compactLabel: "服务" },
  { value: "menu" as const, label: "菜单与互动", compactLabel: "菜单" },
  { value: "messages" as const, label: "消息与提醒", compactLabel: "消息" },
  { value: "community" as const, label: "频道与群组", compactLabel: "群组" },
  { value: "operations" as const, label: "工单与运营", compactLabel: "运营" },
];
type Action = "menu" | "start" | "stop" | "enable" | "disable" | "save" | "test" | "clear";
const messages = {
  start: "机器人已启动，读者可自愿绑定",
  stop: "机器人已停止，已保留绑定和菜单",
  enable: "已开启 Telegram 强制绑定",
  disable: "已关闭强制绑定，读者可直接登录",
  save: "已验证并保存机器人",
  clear: "已清除机器人和绑定记录",
};
const errors: Record<string, string> = {
  token: "令牌已失效，请更新令牌。",
  key: "无法读取令牌，请检查服务器密钥。",
  conflict: "另一个服务正在接收消息，请先停止冲突的服务。",
  limited: "Telegram 暂时限制了请求频率，系统会自动重试。",
};

export function AdminTelegramPage() {
  const { accountRequest, syncSite, registrationMode } = useApp();
  const { notify } = useToast();
  const { data: config, loading, reload, error, update } = useAccountData<TelegramSettings>(endpoint);
  const [token, setToken] = useState("");
  const [editing, setEditing] = useState(false);
  const [newOnly, setNewOnly] = useState(true);
  const [dialog, setDialog] = useState<"enable" | "clear">();
  const [pending, setPending] = useState<Action>();
  const [failure, setFailure] = useState("");
  const [params, setParams] = useSearchParams();
  const active = tabs.find((t) => t.value === params.get("tab"))?.value ?? "connection";
  const [draft, setDraft] = useState<{ revision: number; menu: TelegramMenu }>();
  const [menuError, setMenuError] = useState("");
  const [communityDraft, setCommunityDraft] = useState<CommunityDraft>();
  const [communityBusy, setCommunityBusy] = useState(false);
  const dirty = !!draft || !!communityDraft;
  const targets = requiredRooms(config?.community)
    .map((key) => roomLabel[key])
    .join("和");
  const busy = !!pending || communityBusy;
  const registration = registrationMode === "open" || registrationMode === "invite";

  useEffect(() => {
    if (!dirty) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = true;
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  useEffect(() => {
    if (!config?.running || busy || editing || dialog || dirty) return;
    const id = window.setInterval(() => {
      if (document.visibilityState === "visible") reload();
    }, 15000);
    return () => window.clearInterval(id);
  }, [config?.running, busy, editing, dialog, reload, dirty]);

  function syncTelegram(next: TelegramSettings) {
    const { site } = next.context;
    syncSite({
      telegram_bot: next.enabled ? (next.username ?? undefined) : undefined,
      telegram_service: next.running ? (next.username ?? undefined) : undefined,
      book_requests: next.running && next.menu.services.requests,
      telegram_registration: next.running
        ? site.registration !== "closed" &&
          !site.maintenance &&
          next.menu.buttons.some((b) => b.id === "register" && b.enabled)
        : undefined,
    });
  }

  async function saveMenu() {
    if (!config || !draft || busy || draft.revision !== config.revision) return;
    setMenuError("");
    setPending("menu");
    try {
      const next = await accountRequest<TelegramSettings>(endpoint + "/menu", "PUT", draft);
      update(() => next);
      syncTelegram(next);
      setDraft(undefined);
      setCommunityDraft((d) => (d?.revision === config.revision ? { ...d, revision: next.revision } : d));
      notify(next.running ? "已保存机器人服务、菜单和提醒" : "已保存菜单，机器人仍处于关闭状态", "success");
    } catch (reason) {
      if (reason instanceof ApiError && reason.code === "TELEGRAM_CHANGED") reload();
      setMenuError(describeError(reason));
    } finally {
      setPending(undefined);
    }
  }

  async function perform(action: Exclude<Action, "menu">) {
    if (!config || busy) return;
    const value = token.trim();
    if (action === "save" && !validBotToken(value)) {
      setFailure("令牌格式有误，请粘贴 BotFather 提供的完整令牌。");
      return;
    }
    setFailure("");
    setPending(action);
    try {
      const revision = config.revision;
      if (action === "test") {
        const me = await accountRequest<{ username: string }>(endpoint + "/test", "POST", { revision });
        notify("连接正常 · @" + me.username, "success");
        return;
      }
      const next =
        action === "clear"
          ? await accountRequest<TelegramSettings>(endpoint, "DELETE", { revision })
          : await accountRequest<TelegramSettings>(endpoint, "PUT", {
              revision,
              enabled: action === "save" ? config.enabled : action === "enable",
              running: action === "save" ? config.running : action !== "stop",
              ...(action === "save" ? { token: value } : {}),
              ...(action === "enable"
                ? {
                    confirm_freeze: true,
                    new_users_only: newOnly,
                    expected_unbound: newOnly ? config.unbound_new : config.unbound,
                  }
                : {}),
            });
      update(() => next);
      syncTelegram(next);
      setDraft((d) =>
        action === "clear" ? undefined : d?.revision === revision ? { ...d, revision: next.revision } : d,
      );
      setCommunityDraft((d) =>
        action === "clear" ? undefined : d?.revision === revision ? { ...d, revision: next.revision } : d,
      );
      setToken("");
      setEditing(false);
      notify(action === "enable" && config.enabled ? "已更新强制绑定范围" : messages[action], "success");
    } catch (reason) {
      if (reason instanceof ApiError && reason.code === "TELEGRAM_CHANGED") reload();
      setFailure(describeError(reason));
    } finally {
      setPending(undefined);
      setDialog(undefined);
    }
  }

  const viaBot =
    registration &&
    config?.menu.buttons.some((b) => b.id === "register" && b.enabled) &&
    !config.context.site.maintenance;
  const ready = config?.configured && config.readable;
  return (
    <div className="space-y-4 tg-settings" data-tab={active}>
      <SectionHeader
        title="Telegram 机器人"
        actions={
          <RefreshButton
            disabled={busy || editing || dirty}
            failed={!!error}
            loading={loading}
            onClick={() => {
              setFailure("");
              reload();
            }}
          >
            刷新
          </RefreshButton>
        }
      />
      {config && (
        <GlassTabs
          items={tabs}
          className="tg-main-tabs"
          value={active}
          ariaLabel="Telegram 管理"
          onChange={(tab) => {
            if (!busy) {
              setFailure("");
              setParams(tab === "connection" ? {} : { tab }, { replace: true });
            }
          }}
        />
      )}
      {(error || failure) && (
        <div role="alert">
          <InfoCallout tone="warning">{failure || error}</InfoCallout>
        </div>
      )}
      {loading && !config && <PageLoading />}
      {config && active === "community" && (
        <TelegramCommunity
          config={config}
          busy={busy}
          draft={communityDraft}
          change={setCommunityDraft}
          setBusy={setCommunityBusy}
          reload={reload}
          saved={(next) => {
            update(() => next);
            setDraft((d) => (d?.revision === config.revision ? { ...d, revision: next.revision } : d));
            setCommunityDraft(undefined);
          }}
        />
      )}
      {config && active === "operations" && <TelegramOperations config={config} dirty={dirty} />}
      {config && (active === "menu" || active === "messages" || active === "services") && (
        <TelegramStudio
          key={active}
          config={config}
          menu={draft?.menu ?? config.menu}
          messages={active === "messages"}
          services={active === "services"}
          dirty={!!draft}
          stale={!!draft && draft.revision !== config.revision}
          busy={busy}
          error={menuError}
          save={saveMenu}
          discard={() => {
            setDraft(undefined);
            setMenuError("");
          }}
          change={(menu) => {
            setMenuError("");
            setDraft(
              JSON.stringify(menu) === JSON.stringify(config.menu)
                ? undefined
                : { menu, revision: draft?.revision ?? config.revision },
            );
          }}
        />
      )}
      {config && active === "connection" && (
        <>
          {dirty && (
            <div className="tg-line tg-soft">
              <p className="tg-small">
                {communityDraft ? "加入规则" : "菜单"}有未保存的修改，连接操作不会发布草稿。
              </p>
              <GlassButton
                size="sm"
                onClick={() => setParams({ tab: communityDraft ? "community" : "menu" }, { replace: true })}
              >
                继续编辑
              </GlassButton>
            </div>
          )}
          <GlassCard className="space-y-4">
            <div className="tg-line">
              <div className="flex min-w-0 items-center gap-3">
                <span aria-hidden="true" className="tg-icon">
                  <Send size={21} />
                </span>
                <div className="min-w-0">
                  <h2 className="break-all font-semibold">
                    {config.username ? "@" + config.username : "连接机器人"}
                  </h2>
                  <p className="tg-note">
                    {!config.configured
                      ? "请使用 BotFather 创建的机器人。"
                      : !config.running
                        ? "已配置，当前不接收消息"
                        : config.online
                          ? "正在接收私聊消息"
                          : config.retry_at
                            ? "暂未连接，正在重试"
                            : "正在连接…"}
                  </p>
                </div>
              </div>
              {config.configured && !editing && (
                <div className="flex flex-wrap gap-2">
                  <GlassButton
                    disabled={busy || !ready}
                    size="sm"
                    loading={pending === "test"}
                    onClick={() => perform("test")}
                  >
                    <PlugZap size={16} />
                    测试连接
                  </GlassButton>
                  <GlassButton
                    disabled={busy || !config.key_available}
                    size="sm"
                    onClick={() => {
                      setEditing(true);
                      setFailure("");
                    }}
                  >
                    更新令牌
                  </GlassButton>
                </div>
              )}
            </div>
            {!config.key_available || (config.configured && !config.readable) ? (
              <InfoCallout tone="warning">
                无法读取机器人令牌，请检查服务端密钥{config.key_available ? "或重新填写令牌" : ""}
                。仍可关闭强制绑定。
              </InfoCallout>
            ) : (
              config.running &&
              config.last_error &&
              config.retry_at && (
                <InfoCallout tone="warning">
                  {errors[config.last_error] ?? "连接 Telegram 失败，请检查服务器网络。系统会自动重试。"}
                </InfoCallout>
              )
            )}
            {(editing || !config.configured) && (
              <form
                className="space-y-3"
                onSubmit={(e) => {
                  e.preventDefault();
                  void perform("save");
                }}
              >
                <GlassInput
                  label="机器人令牌"
                  type="password"
                  required
                  autoComplete="off"
                  spellCheck={false}
                  placeholder="粘贴 BotFather 提供的令牌"
                  disabled={busy || !config.key_available}
                  maxLength={160}
                  value={token}
                  onChange={(e) => {
                    setToken(e.target.value);
                    setFailure("");
                  }}
                />
                <div className="tg-line">
                  <p className="tg-note">
                    {config.configured ? "仅可更换同一机器人的令牌。" : "保存凭据后可自愿启动机器人。"}
                  </p>
                  <div className="flex flex-wrap gap-2">
                    {editing && (
                      <GlassButton
                        type="button"
                        disabled={busy}
                        onClick={() => {
                          setEditing(false);
                          setToken("");
                          setFailure("");
                        }}
                      >
                        取消
                      </GlassButton>
                    )}
                    <GlassButton
                      type="submit"
                      variant="tinted"
                      disabled={busy || !token.trim()}
                      loading={pending === "save"}
                    >
                      验证并保存
                    </GlassButton>
                  </div>
                </div>
              </form>
            )}
            {config.configured && !editing && (
              <div className="tg-line tg-border">
                <GlassSwitch
                  label="启动机器人"
                  description={
                    config.enabled
                      ? "请先关闭强制绑定，再停止机器人。"
                      : "接收私聊和处理订阅，不影响现有读者登录。"
                  }
                  checked={config.running}
                  disabled={busy || config.enabled || (!ready && !config.running)}
                  onChange={(running) => void perform(running ? "start" : "stop")}
                />
                <GlassBadge tone={config.online ? "success" : "neutral"}>
                  {config.running ? (config.online ? "在线" : "连接中") : "已停止"}
                </GlassBadge>
              </div>
            )}
            {config.running && config.username && (
              <>
                <div className="tg-counts">
                  <div>
                    已处理 <strong>{config.commands}</strong>
                  </div>
                  <div>
                    已发送 <strong>{config.sent}</strong>
                  </div>
                  <div>
                    订阅提醒 <strong>{config.subscribed}</strong>
                  </div>
                </div>
                <TelegramShare username={config.username} registration={!!viaBot} />
              </>
            )}
            {config.configured && !editing && !config.running && (
              <div className="tg-line tg-border">
                <p className="tg-note">测试不会向读者发消息。</p>
                <GlassButton size="sm" variant="ghost" disabled={busy} onClick={() => setDialog("clear")}>
                  清除配置
                </GlassButton>
              </div>
            )}
          </GlassCard>
          <GlassCard className="space-y-4">
            <div className="tg-line">
              <GlassSwitch
                label="强制绑定 Telegram"
                checked={config.enabled}
                disabled={busy || (!config.enabled && (!config.running || !ready || editing))}
                onChange={(enabled) => {
                  if (enabled) {
                    setNewOnly(true);
                    setDialog("enable");
                    reload();
                  } else void perform("disable");
                }}
              />
              <GlassBadge tone={config.enabled ? "success" : "neutral"}>
                {config.enabled ? (config.new_users_only ? "仅新注册" : "全部读者") : "已关闭"}
              </GlassBadge>
            </div>
            {config.enabled ? (
              <>
                <div className="tg-line">
                  <p className="tg-note">
                    {config.new_users_only
                      ? "强制绑定期间注册的读者必须绑定。其他未绑定读者可正常登录，网页会提醒绑定。"
                      : "所有普通读者都须绑定 Telegram，未绑定时须先完成绑定才能登录。"}
                  </p>
                  <GlassButton
                    size="sm"
                    disabled={busy || !ready || editing}
                    onClick={() => {
                      setNewOnly(config.new_users_only);
                      setDialog("enable");
                      reload();
                    }}
                  >
                    调整绑定范围
                  </GlassButton>
                </div>
                <p className="tg-note">
                  {targets && "受限制的读者还须加入" + targets + "。"}
                  关闭后解除冻结并取消待删除任务，保留绑定记录。
                </p>
              </>
            ) : (
              <p className="tg-note">
                {config.running
                  ? "当前可自愿绑定。开启时可选择只要求新账号，或要求全部读者绑定。"
                  : "先启动机器人。强制绑定会限制未绑定账号登录，可按需单独开启。"}
              </p>
            )}
            {targets && (
              <Link className="tg-link" to="/admin/telegram?tab=community">
                {targets} ·{" "}
                {config.enabled
                  ? "已冻结 " + (config.community_stats?.frozen ?? 0) + " 个账号"
                  : "开启后生效"}{" "}
                <ArrowUpRight size={15} />
              </Link>
            )}
            <div className="tg-counts">
              <div>
                <Link2 aria-hidden="true" size={18} />
                已绑定 <strong>{config.bound}</strong>
              </div>
              <div>
                <Users aria-hidden="true" size={18} />
                {config.enabled ? "须绑定" : "未绑定"}{" "}
                <strong>
                  {config.enabled && config.new_users_only ? config.unbound_new : config.unbound}
                </strong>
              </div>
              {config.enabled && config.new_users_only && (
                <div>
                  仅提醒 <strong>{Math.max(0, config.unbound - config.unbound_new)}</strong>
                </div>
              )}
              <Link
                to={config.enabled ? "/admin/users?status=telegramBlocked" : "/admin/users"}
                className="tg-link"
              >
                {config.enabled ? "查看待绑定账号" : "账号与权限"}
                <ArrowUpRight size={15} aria-hidden="true" />
              </Link>
            </div>
          </GlassCard>
          <div className="tg-line px-1">
            <p className="tg-note">
              {registrationMode === "invite"
                ? config.has_invites
                  ? "邀请注册"
                  : "暂无可用邀请码。"
                : registration
                  ? "开放注册"
                  : "当前暂停注册，已有账号仍可绑定。"}
            </p>
            {registrationMode === "invite" && (
              <Link className="tg-link" to="/admin/invites">
                管理邀请码
                <ArrowUpRight size={15} aria-hidden="true" />
              </Link>
            )}
          </div>
          <GlassModal
            open={!!dialog}
            size="sm"
            onClose={() => !busy && setDialog(undefined)}
            title={dialog === "enable" ? (config.enabled ? "调整强制绑定范围" : "开启强制绑定？") : "清除机器人配置？"}
            footer={
              <>
                <GlassButton disabled={busy} onClick={() => setDialog(undefined)}>
                  取消
                </GlassButton>
                <GlassButton
                  variant="danger"
                  loading={busy}
                  disabled={!dialog || busy || loading || !!error ||
                    (dialog === "enable" && config.enabled && newOnly === config.new_users_only)}
                  onClick={() => dialog && perform(dialog)}
                >
                  {dialog === "enable" ? (config.enabled ? "确认调整" : "确认开启") : "确认清除"}
                </GlassButton>
              </>
            }
          >
            {dialog === "enable" ? (
              <div className="space-y-3 text-sm leading-relaxed">
                <GlassSwitch
                  label="仅要求新注册读者"
                  checked={newOnly}
                  onChange={setNewOnly}
                  description={newOnly
                    ? "强制绑定期间注册的账号须绑定。其他未绑定读者登录后仅收到网页提醒。"
                    : "全部普通读者均须绑定，包括之前注册的账号。"}
                />
                <p>
                  <strong>{newOnly ? config.unbound_new : config.unbound} 个未绑定读者账号</strong>{" "}
                  将处于冻结状态，退出所有设备并停止播放和下载。站点管理员不受影响。
                </p>
                <p>
                  读者向 @{config.username} 获取绑定码，在网页完成绑定并登录即可恢复。每个 Telegram
                  账号只能绑定一个网站账号。
                </p>
                {targets && (
                  <InfoCallout tone="warning">
                    {newOnly
                      ? "还将核验受规则约束的已绑定账号。"
                      : "还将核验 " + config.bound + " 个已绑定账号。"}
                    未加入{targets}
                    的读者会被冻结，首次未加入不会自动删除。
                    {config.community?.delete_after_days &&
                      "已通过验证后退出，冻结超过 " +
                        config.community.delete_after_days +
                        " 天仍未返回会删除账号及个人记录。"}
                  </InfoCallout>
                )}
              </div>
            ) : (
              <p className="tg-note">
                将删除令牌、加入规则、菜单设置和 {config.bound}{" "}
                条绑定记录，无法撤销。网站账号和阅读记录会保留。
              </p>
            )}
          </GlassModal>
        </>
      )}
    </div>
  );
}
