import { useEffect, useState } from "react";
import { Link } from "react-router";
import {
  ArrowUpRight,
  CircleCheck,
  Megaphone,
  MessagesSquare,
  Save,
  Send,
  ShieldCheck,
  UsersRound,
} from "lucide-react";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassSwitch,
  GlassTextarea,
  GlassModal,
  InfoCallout,
} from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import type { TelegramSettings } from "@/lib/telegram";
import {
  communityPayload,
  communityProblem,
  initialCommunity,
  requiredRooms,
  roomLabel,
  roomNames,
  type CommunityDraft,
  type CommunityPolicy,
  type RoomInput,
  type RoomName,
  type SavedRoom,
} from "@/lib/telegramCommunity";

interface Props {
  config: TelegramSettings;
  item: string;
  draft?: CommunityDraft;
  busy: boolean;
  setBusy: (value: boolean) => void;
  change: (value?: CommunityDraft) => void;
  saved: (next: TelegramSettings) => void;
  reload: () => void;
}

function Target({
  name,
  room,
  checked,
  saved,
  change,
}: {
  name: RoomName;
  room: RoomInput;
  checked?: SavedRoom | null;
  saved?: SavedRoom | null;
  change: (value: RoomInput) => void;
}) {
  const [editing, setEditing] = useState(false);
  const label = roomLabel[name];
  const Icon = name === "channel" ? Megaphone : MessagesSquare;
  const title = checked?.title ?? (saved?.chat_id.toString() === room.target ? saved.title : undefined);
  return (
    <div className="tg-room space-y-3">
      <div className="tg-line">
        <div className="tg-subtitle">
          <Icon size={19} aria-hidden="true" />
          <span>{name === "channel" ? "公告频道" : "聊天群组"}</span>
        </div>
        <GlassSwitch
          label={"必须加入" + label}
          checked={room.enabled}
          onChange={(enabled) => {
            if (enabled && !room.target) setEditing(true);
            change({ ...room, enabled });
          }}
        />
      </div>
      {(room.enabled || room.target || room.url) && (
        <div className="tg-line">
          <span className="tg-small">{title || room.target || "请填写" + label + "信息"}</span>
          <GlassButton size="sm" aria-expanded={editing} variant="ghost" onClick={() => setEditing(!editing)}>
            {editing ? "收起" : "编辑" + label}
          </GlassButton>
        </div>
      )}
      {checked && !editing && (
        <p className="tg-checked">
          <CircleCheck size={16} />
          权限检查通过
        </p>
      )}
      {editing && (
        <>
          <div className="tg-target-grid">
            <GlassInput
              label={label + "用户名或 ID"}
              placeholder="@用户名、公开链接或数字 ID"
              value={room.target}
              maxLength={128}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) =>
                change({ ...room, target: e.target.value, url: room.url === saved?.url ? "" : room.url })
              }
            />
            <GlassInput
              label={label + "按钮文字"}
              value={room.label}
              maxLength={36}
              onChange={(e) => change({ ...room, label: e.target.value })}
            />
          </div>
          <GlassInput
            label={label + "加入链接"}
            placeholder="https://t.me/+…"
            value={room.url}
            maxLength={180}
            autoComplete="off"
            spellCheck={false}
            hint="公开社群可留空。私密社群请填写邀请链接。"
            onChange={(e) => change({ ...room, url: e.target.value })}
          />
          <div className="tg-line">
            {checked ? (
              <span className="tg-checked">
                <CircleCheck size={16} aria-hidden="true" />
                {checked.title} · 管理员权限正常
              </span>
            ) : (
              <span className="tg-small">{title ? "已保存 · " + title : ""}</span>
            )}
            {!room.enabled && (
              <GlassButton
                size="sm"
                variant="ghost"
                onClick={() => change({ enabled: false, target: "", label: "加入" + label, url: "" })}
              >
                清空{label}
              </GlassButton>
            )}
          </div>
        </>
      )}
    </div>
  );
}

function Preview({
  value,
  config,
  checked,
}: {
  value: CommunityDraft;
  config: TelegramSettings;
  checked?: CommunityPolicy;
}) {
  const active = roomNames.filter((k) => value[k].enabled);
  return (
    <section className="tg-preview" aria-label="加入提示预览">
      <h3 className="tg-subtitle">私聊预览</h3>
      <div className="tg-preview-thread" tabIndex={0} role="region" aria-label="机器人消息与加入按钮">
        <div className="tg-preview-profile">
          <span>
            <Send size={16} aria-hidden="true" />
          </span>
          {config.username ? "@" + config.username : "Telegram 机器人"}
        </div>
        <div className="tg-bubble">
          {active.length ? value.prompt : "无需加入社群"}
          {active.map((k) => (
            <div key={k}>
              {roomLabel[k]} ·{" "}
              {checked?.[k]?.title ??
                (String(config.community?.[k]?.chat_id) === value[k].target
                  ? config.community?.[k]?.title
                  : value[k].target || "待配置")}
              　待加入
            </div>
          ))}
        </div>
        {active.length > 0 && (
          <div className="tg-keyboard tg-room-keys">
            {active.map((k) => (
              <span key={k}>
                {value[k].label || "加入" + roomLabel[k]}
                <ArrowUpRight size={14} aria-hidden="true" />
              </span>
            ))}
            <span>我已加入，重新检查</span>
          </div>
        )}
      </div>
    </section>
  );
}

export function TelegramCommunity({ config, item, draft, busy, setBusy, change, saved, reload }: Props) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [pending, setPending] = useState<"check" | "save">();
  const [result, setResult] = useState<{ revision: number; policy: CommunityPolicy }>();
  const [failure, setFailure] = useState("");
  const [confirm, setConfirm] = useState(false);
  const [departure, showDeparture] = useState(item === "departure");
  const [prompt, showPrompt] = useState(item === "prompt");
  useEffect(() => {
    if (item !== "departure" && item !== "prompt") return;
    const frame = requestAnimationFrame(() =>
      document.getElementById("tg-" + item)?.scrollIntoView({ block: "center" }),
    );
    return () => cancelAnimationFrame(frame);
  }, [item]);
  const current = initialCommunity(config.revision, config.community);
  const value = draft ?? current;
  const stale = value.revision !== config.revision;
  const ready = !!config.configured && config.readable;
  const active = roomNames.filter((k) => value[k].enabled);
  const required = requiredRooms(config.community);
  const stats = config.community_stats;
  const policy = communityPayload(value);
  const invalid = communityProblem(value);
  const checked = !stale && result?.revision === config.revision ? result.policy : undefined;
  const changed =
    policy.grace_hours !== (config.community?.grace_hours ?? 0) ||
    roomNames.some(
      (k) =>
        value[k].enabled !== current[k].enabled ||
        (value[k].enabled && value[k].target !== current[k].target),
    );
  const deletion = policy.delete_after_days;
  const deleteChanged = deletion !== (config.community?.delete_after_days ?? null);
  const caution = active.length > 0 && (changed || (!!deletion && deleteChanged));
  const problem = stale ? "其他管理员已更新设置，请载入最新规则后重试。" : failure || (draft && invalid);
  function update(next: CommunityDraft) {
    setFailure("");
    setResult(undefined);
    change(JSON.stringify(next) === JSON.stringify(current) ? undefined : next);
  }
  function discard() {
    setFailure("");
    setResult(undefined);
    change(undefined);
  }
  async function send(check: boolean) {
    if (busy || stale || invalid) return;
    setFailure("");
    setPending(check ? "check" : "save");
    setBusy(true);
    try {
      if (check) {
        const { community } = await accountRequest<{ community: CommunityPolicy }>(
          "/admin/telegram/community/check",
          "POST",
          policy,
        );
        setResult({ revision: value.revision, policy: community });
        notify("目标类型和机器人管理员权限已核实", "success");
      } else {
        const next = await accountRequest<TelegramSettings>("/admin/telegram/community", "PUT", {
          ...policy,
          confirm_freeze: confirm && changed,
          confirm_delete: confirm && !!deletion,
        });
        saved(next);
        setResult(undefined);
        notify(
          !active.length
            ? "已关闭加入验证并取消删除倒计时"
            : next.enabled
              ? "加入规则已生效"
              : "已保存入群规则，开启强制绑定后生效",
          "success",
        );
      }
    } catch (reason) {
      setResult(undefined);
      if (reason instanceof ApiError && reason.code === "TELEGRAM_CHANGED") reload();
      setFailure(describeError(reason));
    } finally {
      setPending(undefined);
      setBusy(false);
      setConfirm(false);
    }
  }
  const preview = <Preview value={value} config={config} checked={checked} />;
  return (
    <>
      <GlassCard className="space-y-3">
        <div className="tg-line">
          <h2 className="tg-subtitle">
            <ShieldCheck size={19} aria-hidden="true" />
            加入验证
          </h2>
          <GlassBadge tone={config.enabled && required.length ? "success" : "neutral"}>
            {!required.length
              ? "未开启"
              : config.enabled
                ? "已生效 · " + required.map((k) => roomLabel[k]).join("和")
                : "已保存 · 强制绑定未开启"}
          </GlassBadge>
        </div>
        <p className="tg-note">
          {config.enabled && !active.length
            ? "当前未要求加入社群。选择频道或群组后，请检查机器人权限。"
            : config.enabled
              ? (config.new_users_only ? "强制绑定期间注册的读者" : "全部普通读者") +
                "须加入勾选的频道和群组。"
              : "当前为自愿绑定。要求读者加入社群前，先开启强制绑定。"}
          <Link className="tg-inline-link" to="/admin/telegram?tab=binding">
            登录与绑定
          </Link>
        </p>
        {config.enabled && required.length > 0 && stats && (
          <>
            <div className="tg-counts">
              <div>
                宽限中 <strong>{stats.grace}</strong>
              </div>
              <div>
                已冻结 <strong>{stats.frozen}</strong>
              </div>
              <div>
                待删除 <strong>{stats.deleting}</strong>
              </div>
              <div>
                待核验 <strong>{stats.pending}</strong>
              </div>
              <div>
                核验异常 <strong>{stats.failed}</strong>
              </div>
              <Link className="tg-link" to="/admin/users?status=telegramCommunity">
                <UsersRound size={16} />
                查看未加入账号
                <ArrowUpRight size={15} />
              </Link>
            </div>
            {stats.failed > 0 && (
              <InfoCallout tone="warning">
                部分账号核验失败，自动重试期间暂停删除。请检查机器人权限。
              </InfoCallout>
            )}
          </>
        )}
        {!ready && (
          <InfoCallout tone="warning">
            请先到
            <Link className="tg-inline-link" to="/admin/telegram?tab=connection">
              机器人连接
            </Link>
            配置可用的机器人令牌。
          </InfoCallout>
        )}
      </GlassCard>
      <div className="tg-studio">
        <fieldset className="min-w-0 space-y-4" disabled={busy}>
          <GlassCard className="space-y-4">
            {roomNames.map((k) => (
              <Target
                key={k}
                name={k}
                room={value[k]}
                checked={checked?.[k]}
                saved={config.community?.[k]}
                change={(room) => update({ ...value, [k]: room })}
              />
            ))}
            <div className="tg-line tg-border">
              <p className="tg-small flex-1">请先将机器人设为管理员。私密社群使用负数 ID。</p>
              <GlassButton
                size="sm"
                onClick={() => send(true)}
                loading={pending === "check"}
                disabled={busy || stale || !ready || !!invalid || !(policy.channel || policy.group)}
              >
                <ShieldCheck size={15} />
                检查权限
              </GlassButton>
            </div>
          </GlassCard>
          {!active.length && (item === "departure" || item === "prompt") && (
            <p className="tg-note">先选择需要加入的频道或群组，再设置退群处理和提示文案。</p>
          )}
          {active.length > 0 && (
            <>
              <GlassCard className="space-y-3">
                <div className="tg-line">
                  <h3 id="tg-departure" className="tg-subtitle">
                    退群后的处理
                  </h3>
                  <GlassButton
                    size="sm"
                    variant="ghost"
                    aria-expanded={departure}
                    onClick={() => showDeparture(!departure)}
                  >
                    {departure ? "收起" : "修改规则"}
                  </GlassButton>
                </div>
                <p className="tg-note">
                  {value.graceHours === "0" ? "退群后立即冻结" : "退群 " + value.graceHours + " 小时后冻结"}
                  {value.deletion
                    ? "，冻结满 " + value.days + " 天仍未返回会删除账号。"
                    : "，保留账号和收听记录。"}
                </p>
                {departure && (
                  <div className="space-y-3 tg-border">
                    <p className="tg-note">
                      退出任一必选社群即暂停私聊自助。宽限期后仍未加入，将冻结账号并停止播放和下载。
                    </p>
                    <GlassInput
                      label="退群后保留网站访问（小时）"
                      inputMode="numeric"
                      maxLength={3}
                      value={value.graceHours}
                      onChange={(e) => update({ ...value, graceHours: e.target.value })}
                      hint="仅限验证后退出者。0 立即冻结，最长 720 小时。修改后重算现有宽限期。"
                    />
                    <div className="flex flex-wrap gap-2">
                      {["0", "24", "72", "168"].map((valueHours) => (
                        <GlassButton
                          key={valueHours}
                          size="sm"
                          variant={value.graceHours === valueHours ? "tinted" : "subtle"}
                          onClick={() => update({ ...value, graceHours: valueHours })}
                        >
                          {valueHours === "0" ? "立即冻结" : valueHours + " 小时"}
                        </GlassButton>
                      ))}
                    </div>
                    <GlassSwitch
                      label="发送退群提醒"
                      checked={value.notify}
                      onChange={(notify) => update({ ...value, notify })}
                      description="退出时私聊发送加入链接和恢复期限，冻结时再次提醒。"
                    />
                    <div className="tg-border space-y-3">
                      <GlassSwitch
                        label="冻结后自动删除账号"
                        checked={value.deletion}
                        onChange={(deletion) => update({ ...value, deletion })}
                        description="首次核验未加入的老账号只冻结，不删除。"
                      />
                      {value.deletion && (
                        <>
                          <GlassInput
                            label="冻结后保留天数"
                            inputMode="numeric"
                            maxLength={2}
                            value={value.days}
                            onChange={(e) => update({ ...value, days: e.target.value })}
                            hint="1–90 天。修改后待删除账号从保存时重新计时。"
                          />
                          <InfoCallout tone="warning">
                            到期仍未加入将永久删除账号和个人记录，核验失败时顺延。管理员和手动停用的账号不会自动删除。
                          </InfoCallout>
                        </>
                      )}
                    </div>
                  </div>
                )}
              </GlassCard>
              <GlassCard className="space-y-3">
                <div className="tg-line">
                  <h3 id="tg-prompt" className="tg-subtitle">
                    加入社群提示
                  </h3>
                  <GlassButton
                    size="sm"
                    variant="ghost"
                    aria-expanded={prompt}
                    onClick={() => showPrompt(!prompt)}
                  >
                    {prompt ? "收起" : "编辑提示"}
                  </GlassButton>
                </div>
                {prompt ? (
                  <GlassTextarea
                    label="加入提示"
                    rows={3}
                    value={value.prompt}
                    onChange={(e) => update({ ...value, prompt: e.target.value })}
                    hint={Array.from(value.prompt).length + " / 240 · 自动附加加入状态和按钮"}
                  />
                ) : (
                  <p className="tg-small">{value.prompt}</p>
                )}
              </GlassCard>
            </>
          )}
        </fieldset>
        <aside className="tg-preview-sticky">{preview}</aside>
        <details className="tg-compact-preview">
          <summary className="tg-link">查看私聊预览</summary>
          {preview}
        </details>
      </div>
      {(draft || stale || problem) && (
        <div className="rule-submit tg-save">
          {problem && (
            <p role="alert" className="tg-invalid w-full">
              {problem}
            </p>
          )}
          {draft && !active.length && required.length > 0 && (
            <p className="tg-small w-full">保存后解除加入限制并取消所有自动删除倒计时。强制绑定设置保留。</p>
          )}
          <span className="tg-small mr-auto">
            {draft ? "有未保存的修改" : config.enabled ? "已与后台同步" : "开启强制绑定后生效"}
          </span>
          {(draft || stale) && (
            <GlassButton variant="ghost" size="sm" disabled={busy} onClick={discard}>
              {stale ? "载入最新" : "放弃修改"}
            </GlassButton>
          )}
          <GlassButton
            variant="tinted"
            size="sm"
            loading={pending === "save"}
            disabled={busy || stale || !draft || !!invalid || (!ready && active.length > 0)}
            onClick={() => (caution ? setConfirm(true) : send(false))}
          >
            <Save size={15} />
            保存加入规则
          </GlassButton>
        </div>
      )}
      <GlassModal
        open={confirm}
        size="sm"
        title={deletion ? "确认开启自动删除？" : "确认加入要求？"}
        onClose={() => !busy && setConfirm(false)}
        footer={
          <>
            <GlassButton disabled={busy} onClick={() => setConfirm(false)}>
              取消
            </GlassButton>
            <GlassButton
              variant="danger"
              loading={busy}
              disabled={!confirm || busy || stale}
              onClick={() => send(false)}
            >
              {deletion ? "确认规则及删除期限" : "确认保存"}
            </GlassButton>
          </>
        }
      >
        <div className="space-y-3 text-sm leading-relaxed">
          <p>
            读者必须加入{active.map((k) => roomLabel[k]).join("和")}才能使用机器人。
            {config.enabled ? "当前规则保存后生效。" : "开启强制绑定后生效。"}
          </p>
          {changed && (
            <p>
              更换必选社群将重新核验适用账号，取消旧的删除倒计时并使待用绑定码和注册链接失效。退出后的访问宽限为{" "}
              {policy.grace_hours} 小时。
            </p>
          )}
          {deletion && (
            <InfoCallout tone="warning">
              已通过验证后退出并冻结的读者有 {deletion}{" "}
              天重新加入。到期复查仍未加入，账号和个人记录将被删除，无法恢复。首次未加入的老账号只冻结。
            </InfoCallout>
          )}
        </div>
      </GlassModal>
    </>
  );
}
