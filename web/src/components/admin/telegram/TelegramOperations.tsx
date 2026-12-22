import { useState } from "react";
import { Link } from "react-router";
import { ArrowUpRight, Check, Inbox, Megaphone, ShieldCheck } from "lucide-react";
import { TelegramPairing, useTelegramPairing } from "@/components/TelegramPairing";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassSelect,
  GlassTabs,
  GlassTextarea,
  InfoCallout,
  RefreshButton,
} from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { formatShortDateTime as date } from "@/lib/format";
import type { TelegramSettings } from "@/lib/telegram";

const endpoint = "/admin/telegram/operations";
const groups = { active: "全部有效会员", expiring: "7 天内到期", permanent: "长期会员" };
type Audience = keyof typeof groups;
type Preview = {
  broadcast_id: string;
  recipients: number;
  audience: Audience;
  body: string;
  expires_at: string;
};
type Broadcast = Pick<Preview, "broadcast_id" | "recipients" | "audience"> & {
  message: string;
  sent: number;
  failed: number;
  skipped: number;
  confirmed_at: string;
};
const kinds = {
  operator: "新工单",
  reader: "工单进度",
  broadcast: "站点通知",
  renewed: "续期回执",
  referral: "邀请奖励",
  expiry: "到期提醒",
};
type Failure = {
  delivery_id: string;
  kind: keyof typeof kinds;
  error_code: string;
  attempts: number;
  created_at: string;
};
interface Operations {
  operators: number;
  open_requests: number;
  subscribers: number;
  auto_renewals: number;
  broadcasts: Broadcast[];
  queue: { pending: number; sent: number; failed: number; skipped: number };
  failures: Failure[];
}
const failureText: Record<string, string> = {
  blocked: "已屏蔽机器人",
  chat: "私聊不可用",
  token: "令牌失效",
  network: "连接失败",
  limited: "发送限流",
  timeout: "请求超时，送达情况未知",
  unconfirmed: "未收到回执",
  community: "无法验证社群资格",
  rejected: "Telegram 未接受消息",
  upstream: "Telegram 服务不可用",
};
const tabs = [
  { value: "tickets" as const, label: "工单授权" },
  { value: "broadcast" as const, label: "公告广播" },
  { value: "delivery" as const, label: "投递记录" },
];
type Dialog = { kind: "confirm"; preview: Preview } | { kind: "retry"; item: Failure };

export function TelegramOperations({ config, dirty }: { config: TelegramSettings; dirty: boolean }) {
  const { accountRequest } = useApp();
  const pairing = useTelegramPairing();
  const { notify } = useToast();
  const { data, error, loading, reload } = useAccountData<Operations>(endpoint);
  const [view, show] = useState<(typeof tabs)[number]["value"]>("tickets");
  const [audience, target] = useState<Audience>("active");
  const [body, write] = useState("");
  const [dialog, open] = useState<Dialog>();
  const [count, confirm] = useState("");
  const [busy, setBusy] = useState(false);
  const [failure, fail] = useState("");
  const services = config.menu.services;
  const allowed = config.running && services.announcements;
  useVisibleRefresh(
    !dialog && !busy && view !== "tickets",
    () => {
      if (!loading) reload();
    },
    15000,
    { onFocus: true, minInterval: 2500 },
  );
  async function execute<T>(input: Record<string, unknown>, done: (result: T) => void) {
    if (busy) return;
    setBusy(true);
    fail("");
    try {
      const result = await accountRequest<T>(endpoint, "POST", input);
      done(result);
      reload();
    } catch (reason) {
      fail(describeError(reason));
    } finally {
      setBusy(false);
    }
  }
  const preview = () =>
    execute<Preview>({ action: "preview", audience, body: body.trim() }, (result) => {
      confirm("");
      open({ kind: "confirm", preview: result });
    });
  const send = () => {
    if (!dialog) return;
    const input =
      dialog.kind === "confirm"
        ? { action: "confirm", broadcast_id: dialog.preview.broadcast_id, recipients: Number(count) }
        : { action: "retry", delivery_id: dialog.item.delivery_id };
    void execute(input, () => {
      if (dialog.kind === "confirm") write("");
      notify(dialog.kind === "confirm" ? "已加入广播队列" : "已重新排队", "success");
      open(undefined);
    });
  };
  const notice = (tip: string) => (
    <p className="tg-note">
      {tip}{" "}
      <Link className="tg-link" to="/admin/telegram?tab=services">
        前往读者服务 <ArrowUpRight size={14} />
      </Link>
    </p>
  );
  return (
    <div className="space-y-4">
      {dirty && <InfoCallout>此处按已保存的设置执行，尚未保存的修改不会生效。</InfoCallout>}
      <div className="tg-line">
        <GlassTabs
          ariaLabel="运营工具"
          size="sm"
          items={tabs}
          value={view}
          onChange={(tab) => {
            show(tab);
            fail("");
          }}
        />
        <RefreshButton failed={!!error} loading={loading} disabled={busy} onClick={reload}>
          刷新统计
        </RefreshButton>
      </div>
      {(error || (!dialog && failure)) && (
        <p role="alert" className="tg-invalid">
          {failure || error}
        </p>
      )}
      {data && view === "tickets" && (
        <>
          <GlassCard className="space-y-4">
            <div className="tg-line">
              <h2 className="tg-subtitle">
                <Inbox size={18} />
                求书工单
              </h2>
              <Link className="tg-link" to="/admin/feedback?category=request">
                打开网页工单 <ArrowUpRight size={15} />
              </Link>
            </div>
            <div className="tg-counts">
              <div>
                待处理及已受理 <strong>{data.open_requests}</strong>
              </div>
              <div>
                已授权管理员 <strong>{data.operators}</strong>
              </div>
            </div>
            <p className="tg-note">
              读者在个人中心选择「求有声书」，或私聊发送 /request。授权后，机器人会把新工单发到你的私聊。发送
              /admin 可查看队列。
            </p>
          </GlassCard>
          <GlassCard className="space-y-4">
            <h2 className="tg-subtitle">
              <ShieldCheck size={18} />
              我的工单权限
            </h2>
            {(!services.requests || !services.ticket_admin) && notice("请先开启求书和私聊工单管理。")}
            {!config.running && <p className="tg-note">机器人已停止。启动后可获取绑定码。</p>}
            <TelegramPairing
              status={pairing}
              operator
              enabled={services.requests && services.ticket_admin}
              changed={reload}
            />
          </GlassCard>
        </>
      )}
      {data && view === "broadcast" && (
        <>
          <GlassCard className="space-y-4">
            <div className="tg-line">
              <h2 className="tg-subtitle">
                <Megaphone size={18} />
                站点通知
              </h2>
              <GlassBadge>{data.subscribers} 人订阅</GlassBadge>
            </div>
            {allowed ? (
              <>
                <GlassSelect
                  label="发送给"
                  value={audience}
                  onChange={(e) => target(e.target.value as Audience)}
                >
                  {Object.entries(groups).map(([id, label]) => (
                    <option key={id} value={id}>
                      {label}
                    </option>
                  ))}
                </GlassSelect>
                <GlassTextarea
                  label="公告正文"
                  value={body}
                  rows={5}
                  maxLength={1500}
                  onChange={(e) => write(e.target.value)}
                  placeholder="填写要发给已订阅读者的通知…"
                  hint="只发送给主动订阅且状态正常的读者。请勿填写令牌、密码或私人信息。"
                />
                <div className="tg-line">
                  <p className="tg-small">{body.length} / 1500 · 预览不会发出私信</p>
                  <GlassButton
                    variant="tinted"
                    loading={busy && !dialog}
                    disabled={!body.trim() || busy}
                    onClick={preview}
                  >
                    预览收件人数
                  </GlassButton>
                </div>
              </>
            ) : (
              notice("请先启动机器人并开放站点通知订阅。")
            )}
          </GlassCard>
          <GlassCard className="space-y-3">
            <h2 className="tg-subtitle">最近广播</h2>
            {!data.broadcasts.length && <p className="tg-note">近 30 天没有发送过广播。</p>}
            {data.broadcasts.map((item) => (
              <div key={item.broadcast_id} className="tg-border space-y-1">
                <div className="tg-line">
                  <strong className="text-sm">
                    {groups[item.audience]} · {item.recipients} 人
                  </strong>
                  <span className="tg-small">{date(item.confirmed_at)}</span>
                </div>
                <p className="tg-note">{item.message}</p>
                <p className="tg-small">
                  已发送 {item.sent} · 失败 {item.failed} · 已跳过 {item.skipped}
                </p>
              </div>
            ))}
          </GlassCard>
        </>
      )}
      {data && view === "delivery" && (
        <GlassCard className="space-y-4">
          <h2 className="tg-subtitle">
            <Check size={18} />近 30 天投递记录
          </h2>
          <p className="tg-small">
            统计工单、公告、邀请奖励、到期提醒和自动续期回执。退订、权限变化或工单已更新时，过时消息会跳过。
          </p>
          <p className="tg-small">已开启积分自动续期的读者共 {data.auto_renewals} 人。</p>
          <div className="tg-counts">
            <div>
              排队中 <strong>{data.queue.pending}</strong>
            </div>
            <div>
              已发送 <strong>{data.queue.sent}</strong>
            </div>
            <div>
              已跳过 <strong>{data.queue.skipped}</strong>
            </div>
            <div>
              失败 <strong>{data.queue.failed}</strong>
            </div>
          </div>
          {data.failures.length === 0 && <p className="tg-note">暂无失败记录。</p>}
          {data.failures.map((item) => (
            <div className="tg-line tg-border" key={item.delivery_id}>
              <div>
                <strong className="text-sm">
                  {kinds[item.kind]} · {failureText[item.error_code] || "发送失败"}
                </strong>
                <p className="tg-small">
                  {date(item.created_at)} · 尝试 {item.attempts} 次
                </p>
              </div>
              <GlassButton
                size="sm"
                disabled={busy || !config.running || Date.parse(item.created_at) < Date.now() - 7 * 86400000}
                onClick={() => open({ kind: "retry", item })}
              >
                重新投递
              </GlassButton>
            </div>
          ))}
        </GlassCard>
      )}
      <GlassModal
        open={!!dialog}
        size="sm"
        title={dialog?.kind === "retry" ? "重新投递？" : "核对广播"}
        onClose={() => {
          if (!busy) {
            open(undefined);
            fail("");
          }
        }}
        footer={
          <>
            <GlassButton
              disabled={busy}
              onClick={() => {
                open(undefined);
                fail("");
              }}
            >
              取消
            </GlassButton>
            {dialog && (
              <GlassButton
                loading={busy}
                disabled={
                  busy ||
                  (dialog.kind === "confirm" &&
                    (!dialog.preview.recipients || count !== String(dialog.preview.recipients)))
                }
                onClick={send}
                variant="tinted"
              >
                {dialog.kind === "confirm" ? "确认发送" : "确认投递"}
              </GlassButton>
            )}
          </>
        }
      >
        <div className="space-y-3">
          {dialog?.kind === "retry" && (
            <p className="text-sm">
              将再次尝试发送这条{kinds[dialog.item.kind]}消息。上次如果已送达，收件人可能重复收到。
            </p>
          )}
          {dialog?.kind === "confirm" && (
            <>
              <p className="text-sm font-medium">
                {groups[dialog.preview.audience]} · 已订阅 {dialog.preview.recipients} 人
              </p>
              <p className="tg-soft max-h-60 overflow-y-auto text-sm whitespace-pre-wrap break-words">
                {dialog.preview.body}
              </p>
              {dialog.preview.recipients > 0 ? (
                <GlassInput
                  label="输入收件人数确认发送"
                  inputMode="numeric"
                  value={count}
                  onChange={(e) => confirm(e.target.value)}
                  hint={"预览有效至 " + date(dialog.preview.expires_at) + "。收件人变化后需重新预览。"}
                />
              ) : (
                <p className="tg-note">当前没有符合条件的订阅读者。</p>
              )}
            </>
          )}
          {failure && (
            <p className="tg-invalid" role="alert">
              {failure}
            </p>
          )}
        </div>
      </GlassModal>
    </div>
  );
}
