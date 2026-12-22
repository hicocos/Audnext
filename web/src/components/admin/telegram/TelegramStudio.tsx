import { useState } from "react";
import { Eye, RotateCcw, Save } from "lucide-react";
import { GlassBadge, GlassButton, GlassModal } from "@/components/glass";
import type { TelegramSettings } from "@/lib/telegram";
import { menuProblem, type TelegramMenu, type TelegramTemplate } from "@/lib/telegramMenu";
import { TelegramServices } from "./TelegramServices";
import { TelegramButtons } from "./TelegramButtons";
import { TelegramMessages } from "./TelegramMessages";
import { TelegramPreview } from "./TelegramPreview";

interface Props {
  config: TelegramSettings;
  messages: boolean;
  services: boolean;
  menu: TelegramMenu;
  busy: boolean;
  dirty: boolean;
  stale: boolean;
  error: string;
  change: (menu: TelegramMenu) => void;
  save: () => void;
  discard: () => void;
}

export function TelegramStudio({
  config,
  messages,
  services,
  menu,
  busy,
  dirty,
  stale,
  error,
  change,
  save,
  discard,
}: Props) {
  const [view, preview] = useState<TelegramTemplate>(messages ? "welcome" : "greeting");
  const [mobile, show] = useState(false);
  const [generation, reset] = useState(0);
  const [restore, setRestore] = useState(false);
  function update(value: TelegramMenu, screen?: TelegramTemplate) {
    if (busy) return;
    if (screen) preview(screen);
    reset((n) => n + 1);
    change(value);
  }
  const sample = (
    <TelegramPreview key={generation} config={config} menu={menu} view={view} setView={preview} />
  );
  const invalid = menuProblem(menu);
  const warning = stale ? "配置已被更新，草稿仍在。请载入最新设置后重新编辑。" : error || invalid;
  const wasOpen = (id: string) => config.menu.buttons.some((b) => b.id === id && b.enabled);
  const isOpen = (id: string) => menu.buttons.some((b) => b.id === id && b.enabled);
  return (
    <>
      <div className="tg-studio">
        <fieldset disabled={busy} className="min-w-0 space-y-4">
          {services ? (
            <TelegramServices menu={menu} context={config.context} change={update} />
          ) : messages ? (
            <TelegramMessages
              config={config}
              menu={menu}
              change={update}
              preview={(v) => {
                preview(v);
                reset((n) => n + 1);
              }}
            />
          ) : (
            <TelegramButtons menu={menu} context={config.context} change={update} />
          )}
        </fieldset>
        <aside className="tg-preview-sticky">
          {sample}
          <div className="tg-live-state">
            <GlassBadge tone={config.running ? "success" : "neutral"}>
              {config.running ? "机器人已开启" : "机器人已关闭"}
            </GlassBadge>
            <p className="tg-small">
              {config.running
                ? "保存后旧菜单失效，下一次操作会载入新菜单。"
                : "可先编辑和保存。启动机器人后，读者才会看到菜单。"}
            </p>
          </div>
        </aside>
      </div>
      <div className="tg-line px-1">
        <span className="tg-small">服务、菜单、文案和提醒一起保存。保存不会改变强制绑定状态。</span>
        <GlassButton size="sm" disabled={busy} variant="ghost" onClick={() => setRestore(true)}>
          <RotateCcw size={14} />
          恢复全部默认
        </GlassButton>
      </div>
      <div className="rule-submit tg-save">
        {warning && (
          <p role="alert" className="tg-invalid w-full">
            {warning}
          </p>
        )}
        {dirty && config.running && wasOpen("register") && !isOpen("register") && (
          <p className="tg-small w-full">保存会取消尚未完成的私聊注册，已有账号的绑定码仍然有效。</p>
        )}
        {dirty && config.running && !wasOpen("remind") && isOpen("remind") && config.subscribed > 0 && (
          <p className="tg-small w-full">保存会恢复 {config.subscribed} 位读者的提醒订阅。</p>
        )}
        <span className="tg-small mr-auto tg-save-text">{dirty ? "有未保存的修改" : "与已保存设置一致"}</span>
        <GlassButton size="sm" className="tg-mobile-preview" onClick={() => show(true)}>
          <Eye size={15} />
          预览
        </GlassButton>
        {dirty && (
          <GlassButton variant="ghost" size="sm" onClick={discard} disabled={busy}>
            {stale ? "载入最新" : "放弃修改"}
          </GlassButton>
        )}
        <GlassButton
          variant="tinted"
          size="sm"
          loading={busy}
          disabled={!dirty || stale || !!invalid || busy}
          onClick={save}
        >
          <Save size={15} />
          保存设置
        </GlassButton>
      </div>
      <GlassModal open={mobile} title="菜单体验" size="sm" onClose={() => show(false)}>
        {mobile && sample}
      </GlassModal>
      <GlassModal
        open={restore}
        title="恢复默认菜单？"
        size="sm"
        onClose={() => setRestore(false)}
        footer={
          <>
            <GlassButton onClick={() => setRestore(false)}>取消</GlassButton>
            <GlassButton
              variant="tinted"
              onClick={() => {
                setRestore(false);
                update(config.defaults, "greeting");
              }}
            >
              应用到草稿
            </GlassButton>
          </>
        }
      >
        <p className="tg-note">
          服务、按钮、链接、消息和提醒将恢复为默认值。保存后生效，账号绑定和令牌会保留。
        </p>
      </GlassModal>
    </>
  );
}
