import { useState } from "react";
import { Link } from "react-router";
import { ArrowUpRight, Check, KeyRound, PlugZap, Power, ShieldCheck } from "lucide-react";
import { GlassBadge, GlassButton, GlassCard, GlassInput, GlassModal, InfoCallout } from "@/components/glass";
import type { TelegramSettings } from "@/lib/telegram";
import { bindingScope, scopeNames, scopeImpact, telegramPath, type BindingScope } from "@/lib/telegramAdmin";
import { requiredRooms, roomLabel } from "@/lib/telegramCommunity";
import { BotIdentity } from "./TelegramOverview";

export type BotAction =
  | { kind: "start" | "stop" | "test" | "clear" }
  | { kind: "save"; token: string }
  | { kind: "scope"; scope: BindingScope };
interface Props {
  config: TelegramSettings;
  busy: boolean;
  pending?: BotAction["kind"] | "menu";
  perform: (action: BotAction) => Promise<boolean>;
}

const errors: Record<string, string> = {
  token: "令牌已失效，请更新令牌。",
  key: "无法读取令牌，请检查服务器密钥。",
  conflict: "另一个服务正在接收消息，请先停止冲突的服务。",
  limited: "Telegram 暂时限制了请求频率，系统会自动重试。",
};

export function TelegramConnection({ config, busy, pending, perform }: Props) {
  const [token, setToken] = useState("");
  const [editing, edit] = useState(false);
  const [confirm, setConfirm] = useState<"clear" | "stop">();
  const ready = config.configured && config.readable;
  const setup = editing || !config.configured;
  return (
    <div className="tg-narrow space-y-4">
      <GlassCard className="space-y-4">
        <div className="tg-line">
          <BotIdentity config={config} />
          {config.configured && !editing && (
            <GlassButton
              size="sm"
              disabled={!ready || busy}
              loading={pending === "test"}
              onClick={() => perform({ kind: "test" })}
            >
              <PlugZap size={16} />
              测试连接
            </GlassButton>
          )}
        </div>
        {!config.key_available || (config.configured && !config.readable) ? (
          <InfoCallout tone="warning">
            无法读取机器人令牌，请检查服务端密钥{config.key_available ? "或重新填写令牌" : ""}。
            <Link className="tg-inline-link" to={telegramPath("binding")}>
              调整绑定要求
            </Link>
          </InfoCallout>
        ) : (
          config.running &&
          config.last_error &&
          config.retry_at && (
            <InfoCallout tone="warning">
              {errors[config.last_error] ?? "连接失败，请检查服务器网络。系统会自动重试。"}
            </InfoCallout>
          )
        )}
        {setup ? (
          <form
            className="space-y-4 tg-border"
            onSubmit={async (e) => {
              e.preventDefault();
              if (await perform({ kind: "save", token: token.trim() })) {
                setToken("");
                edit(false);
              }
            }}
          >
            <p className="tg-note">
              {config.configured ? "只能更新同一机器人的令牌。" : "在 Telegram 中打开 "}
              <a
                className="tg-inline-link"
                target="_blank"
                rel="noopener noreferrer"
                href="https://t.me/BotFather"
              >
                BotFather <ArrowUpRight size={14} />
              </a>
              {config.configured ? " 可重新生成令牌。" : "，发送 /newbot 创建机器人，然后复制令牌。"}
            </p>
            <GlassInput
              label="机器人令牌"
              placeholder="粘贴 BotFather 提供的令牌"
              required
              type="password"
              autoComplete="off"
              spellCheck={false}
              maxLength={160}
              disabled={busy || !config.key_available}
              value={token}
              onChange={(e) => setToken(e.target.value)}
              hint={
                config.configured ? "更新后原有绑定和设置会保留。" : "验证并保存后，再点击「启动机器人」。"
              }
            />
            <div className="flex flex-wrap justify-end gap-2">
              {editing && (
                <GlassButton
                  disabled={busy}
                  onClick={() => {
                    edit(false);
                    setToken("");
                  }}
                >
                  取消
                </GlassButton>
              )}
              <GlassButton
                type="submit"
                variant="tinted"
                loading={pending === "save"}
                disabled={busy || !token.trim() || !config.key_available}
              >
                验证并保存
              </GlassButton>
            </div>
          </form>
        ) : (
          <>
            <div className="tg-line tg-border">
              <p className="tg-note flex-1">
                {config.enabled ? (
                  <>
                    停止前请先将
                    <Link className="tg-inline-link" to={telegramPath("binding")}>
                      登录与绑定
                    </Link>
                    改为自愿绑定。
                  </>
                ) : config.running ? (
                  "停止后私聊服务暂停，已有绑定会保留。"
                ) : (
                  "启动后即可使用私聊功能，默认自愿绑定。"
                )}
              </p>
              <GlassButton
                disabled={busy || config.enabled || (!ready && !config.running)}
                variant={config.running ? "glass" : "tinted"}
                loading={pending === "start"}
                onClick={() => (config.running ? setConfirm("stop") : perform({ kind: "start" }))}
              >
                <Power size={15} />
                {config.running ? "停止机器人" : "启动机器人"}
              </GlassButton>
            </div>
            <div className="tg-line tg-border">
              <span className="tg-small">测试连接不会给读者发送消息。</span>
              <GlassButton
                size="sm"
                variant="ghost"
                disabled={busy || !config.key_available}
                onClick={() => edit(true)}
              >
                <KeyRound size={15} />
                更新令牌
              </GlassButton>
            </div>
          </>
        )}
      </GlassCard>
      {config.configured && !editing && (
        <GlassCard className="space-y-3">
          <h2 className="tg-subtitle">运行记录</h2>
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
          {!config.running && (
            <div className="tg-line tg-border">
              <span className="tg-small">更换机器人前需要清除配置和已有绑定。</span>
              <GlassButton size="sm" variant="danger" disabled={busy} onClick={() => setConfirm("clear")}>
                清除配置
              </GlassButton>
            </div>
          )}
        </GlassCard>
      )}
      <GlassModal
        open={!!confirm}
        title={confirm === "clear" ? "清除机器人配置？" : "停止机器人？"}
        size="sm"
        onClose={() => !busy && setConfirm(undefined)}
        footer={
          <>
            <GlassButton disabled={busy} onClick={() => setConfirm(undefined)}>
              取消
            </GlassButton>
            <GlassButton
              variant="danger"
              loading={busy}
              onClick={async () => {
                if (confirm) await perform({ kind: confirm });
                setConfirm(undefined);
              }}
            >
              {confirm === "clear" ? "确认清除" : "确认停止"}
            </GlassButton>
          </>
        }
      >
        <p className="tg-note">
          {confirm === "clear"
            ? "将删除令牌、加入规则、菜单设置和 " +
              config.bound +
              " 条绑定记录，无法撤销。网站账号和收听记录会保留。"
            : "机器人将暂停接收消息、处理工单和发送提醒。原有设置及绑定会保留。"}
        </p>
      </GlassModal>
    </div>
  );
}

const choices: { id: BindingScope; note: string }[] = [
  { id: "optional", note: "不要求绑定。读者可以直接注册、登录，之后自行绑定。" },
  { id: "new", note: "强制绑定期间注册的读者必须绑定。其他读者登录网页时只收到提醒。" },
  { id: "all", note: "所有普通读者都必须绑定 Telegram，已有账号也一样。" },
];

export function TelegramBindingRules({
  config,
  busy,
  pending,
  perform,
  reload,
  loading,
  error,
}: Props & { reload: () => void; loading: boolean; error?: string }) {
  const current = bindingScope(config);
  const [selection, choose] = useState<BindingScope>();
  const [review, setReview] = useState<number>();
  const scope = selection ?? current;
  const ready = config.configured && config.readable && config.running;
  const targets = requiredRooms(config.community)
    .map((key) => roomLabel[key])
    .join("和");
  const impact = scopeImpact(config, scope);
  const invalid = current === scope || (scope !== "optional" && !ready);
  const stale = review !== undefined && config.revision !== review;
  return (
    <div className="tg-narrow space-y-4">
      <GlassCard className="space-y-4">
        <h2 className="tg-subtitle">
          <ShieldCheck size={18} />
          哪些读者必须绑定 Telegram？
        </h2>
        {!ready && (
          <InfoCallout tone="warning">
            开启强制绑定需要先
            <Link to={telegramPath("connection")} className="tg-inline-link">
              连接并启动机器人
            </Link>
            。
          </InfoCallout>
        )}
        <fieldset disabled={busy} className="tg-scope-options">
          <legend className="sr-only">绑定范围</legend>
          {choices.map(({ id, note }) => (
            <label key={id} data-selected={scope === id} className="tg-scope-choice">
              <input
                type="radio"
                name="telegram-scope"
                value={id}
                checked={scope === id}
                aria-label={scopeNames[id]}
                disabled={id !== "optional" && !ready}
                onChange={() => choose(id)}
              />
              <span>
                <span className="tg-row-title">
                  {scopeNames[id]}
                  {current === id && <GlassBadge tone="success">当前生效</GlassBadge>}
                </span>
                <span className="tg-row-description">{note}</span>
              </span>
            </label>
          ))}
        </fieldset>
        <div className="tg-line">
          <span className="tg-small">站点管理员始终可登录管理后台。</span>
          <GlassButton
            variant="tinted"
            disabled={busy || invalid}
            onClick={() => {
              setReview(config.revision);
              reload();
            }}
          >
            检查并保存
          </GlassButton>
        </div>
      </GlassCard>
      <GlassCard className="space-y-3">
        <h2 className="tg-subtitle">当前账号情况</h2>
        <div className="tg-counts">
          <div>
            已绑定 <strong>{config.bound}</strong>
          </div>
          <div>
            {config.enabled ? "待绑定" : "未绑定"}{" "}
            <strong>{config.enabled ? scopeImpact(config, current) : config.unbound}</strong>
          </div>
          {current === "new" && (
            <div>
              仅提醒 <strong>{Math.max(0, config.unbound - config.unbound_new)}</strong>
            </div>
          )}
          <Link
            className="tg-link"
            to={config.enabled ? "/admin/users?status=telegramBlocked" : "/admin/users"}
          >
            {config.enabled ? "查看受限账号" : "查看账号"} <ArrowUpRight size={14} />
          </Link>
        </div>
        <p className="tg-note">
          {targets
            ? config.enabled
              ? "须绑定的读者还要加入" + targets + "。"
              : "已设置加入" + targets + "，开启强制绑定后生效。"
            : "当前没有入群要求。"}
          <Link className="tg-inline-link" to={telegramPath("community")}>
            设置频道与群组
          </Link>
        </p>
      </GlassCard>
      <GlassModal
        open={review !== undefined}
        size="sm"
        title="确认修改绑定要求？"
        onClose={() => !busy && setReview(undefined)}
        footer={
          <>
            <GlassButton disabled={busy} onClick={() => setReview(undefined)}>
              取消
            </GlassButton>
            <GlassButton
              variant="danger"
              loading={pending === "scope"}
              disabled={busy || loading || !!error || stale || invalid}
              onClick={async () => {
                if (await perform({ kind: "scope", scope })) choose(undefined);
                setReview(undefined);
              }}
            >
              <Check size={16} />
              确认修改
            </GlassButton>
          </>
        }
      >
        <div className="space-y-3 text-sm leading-relaxed">
          <p>
            {scopeNames[current]} → <strong>{scopeNames[scope]}</strong>
          </p>
          {loading ? (
            <p role="status">正在核对影响人数…</p>
          ) : stale || error ? (
            <p role="alert" className="tg-invalid">
              {error || "设置已变化，请返回后重新核对。"}
            </p>
          ) : scope === "optional" ? (
            <p>解除强制绑定和入群限制，取消退群删除倒计时。已绑定账号会保留，已退出的设备需重新登录。</p>
          ) : (
            <>
              <p>
                <strong>{impact} 个未绑定账号</strong>{" "}
                将无法使用书库。受限账号会退出所有设备，停止播放和下载。管理员不受影响。
              </p>
              <p>读者可向 @{config.username} 获取绑定码，在网站绑定并登录。</p>
              {targets && (
                <InfoCallout tone="warning">
                  将重新核验{scope === "all" ? config.bound + " 个已绑定账号" : "适用的已绑定账号"}。 未加入
                  {targets}的账号会被冻结，首次未加入不会自动删除。
                  {config.community?.delete_after_days &&
                    "已通过验证后退群，冻结满 " +
                      config.community.delete_after_days +
                      " 天仍未返回会删除账号和个人记录。"}
                </InfoCallout>
              )}
            </>
          )}
        </div>
      </GlassModal>
    </div>
  );
}
