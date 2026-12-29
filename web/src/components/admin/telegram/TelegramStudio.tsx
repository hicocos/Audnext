import { useState } from "react";
import { Link } from "react-router";
import { Eye, RotateCcw, Save } from "lucide-react";
import { GlassBadge, GlassButton, GlassModal } from "@/components/glass";
import type { TelegramSettings } from "@/lib/telegram";
import {
  menuChanges,
  serviceGroups,
  telegramPath,
  type Editor,
  type ServiceGroup,
} from "@/lib/telegramAdmin";
import { menuIssue, textNames, type TelegramMenu, type TelegramTemplate } from "@/lib/telegramMenu";
import { TelegramServices } from "./TelegramServices";
import { TelegramButtons } from "./TelegramButtons";
import { TelegramMessages } from "./TelegramMessages";
import { TelegramPreview } from "./TelegramPreview";

interface Props {
  config: TelegramSettings;
  tab: Editor;
  item: string;
  changes: ReturnType<typeof menuChanges>;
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
  tab,
  item,
  changes,
  menu,
  busy,
  dirty,
  stale,
  error,
  change,
  save,
  discard,
}: Props) {
  const initial: TelegramTemplate =
    tab === "messages"
      ? Object.hasOwn(textNames, item)
        ? (item as TelegramTemplate)
        : "welcome"
      : item === "register" || item === "bind"
        ? "welcome"
        : "greeting";
  const [view, preview] = useState<TelegramTemplate>(initial);
  const [showLines, previewLines] = useState(item === "lines");
  const [group, setGroup] = useState<ServiceGroup | undefined>(
    tab === "services" && Object.hasOwn(serviceGroups, item) ? (item as ServiceGroup) : undefined,
  );
  const [mobile, show] = useState(false);
  const [generation, reset] = useState(0);
  const [restore, setRestore] = useState(false);
  function update(value: TelegramMenu, screen?: TelegramTemplate | "lines") {
    if (busy) return;
    if (screen) {
      previewLines(screen === "lines");
      preview(screen === "lines" ? "greeting" : screen);
    }
    reset((n) => n + 1);
    change(value);
  }
  const sample = (
    <TelegramPreview
      initial={showLines ? "lines" : group}
      key={generation}
      config={config}
      menu={menu}
      view={view}
      setView={preview}
    />
  );
  const invalid = menuIssue(menu);
  const warning = stale ? "配置已被更新，草稿仍在。请载入最新设置后重新编辑。" : error || invalid?.message;
  const wasOpen = (id: string) => config.menu.buttons.some((b) => b.id === id && b.enabled);
  const isOpen = (id: string) => menu.buttons.some((b) => b.id === id && b.enabled);
  return (
    <>
      {!dirty && !warning && (
        <div className="tg-preview-toolbar">
          <GlassButton size="sm" onClick={() => show(true)}>
            <Eye size={15} />
            预览
          </GlassButton>
        </div>
      )}
      <div className="tg-studio">
        <fieldset disabled={busy} className="min-w-0 space-y-4">
          {tab === "services" ? (
            <TelegramServices
              menu={menu}
              item={item}
              context={config.context}
              change={update}
              onGroup={(next) => {
                setGroup(next);
                preview("greeting");
                reset((n) => n + 1);
              }}
            />
          ) : tab === "messages" ? (
            <TelegramMessages
              initial={initial}
              config={config}
              menu={menu}
              change={update}
              preview={(v) => {
                preview(v);
                reset((n) => n + 1);
              }}
            />
          ) : (
            <TelegramButtons item={item} menu={menu} context={config.context} change={update} />
          )}
        </fieldset>
        <aside className="tg-preview-sticky">
          {sample}
          <div className="tg-live-state">
            <GlassBadge tone={config.running ? "success" : "neutral"}>
              {config.running ? "机器人已开启" : "机器人已关闭"}
            </GlassBadge>
            <p className="tg-small">
              {config.running ? "保存后旧菜单失效，下次操作时更新。" : "启动机器人后菜单生效"}
            </p>
          </div>
        </aside>
      </div>
      {tab === "menu" && !item && (
        <div className="tg-line px-1">
          <span className="tg-small">保存只影响私聊菜单、服务和消息，登录要求单独设置。</span>
          <GlassButton size="sm" disabled={busy} variant="ghost" onClick={() => setRestore(true)}>
            <RotateCcw size={14} />
            恢复默认设置
          </GlassButton>
        </div>
      )}
      {(dirty || warning) && (
        <div className="rule-submit tg-save">
          {warning && (
            <p role="alert" className="tg-invalid w-full">
              {warning}
              {!stale && !error && invalid && (tab !== invalid.tab || item !== invalid.item) && (
                <Link className="tg-inline-link" to={telegramPath(invalid.tab, invalid.item)}>
                  前往修改
                </Link>
              )}
            </p>
          )}
          {dirty && config.running && wasOpen("register") && !isOpen("register") && (
            <p className="tg-small w-full">保存将取消未完成的私聊注册，已有绑定码仍有效。</p>
          )}
          {dirty && config.running && !wasOpen("remind") && isOpen("remind") && config.subscribed > 0 && (
            <p className="tg-small w-full">保存会恢复 {config.subscribed} 位读者的提醒订阅。</p>
          )}
          {dirty && (
            <div className="tg-change-summary">
              <span>待保存</span>
              {changes.slice(0, 3).map((entry) => (
                <Link key={entry.name} to={telegramPath(entry.tab, entry.item)}>
                  {entry.name}
                </Link>
              ))}
              {changes.length > 3 && <span>共 {changes.length} 项</span>}
            </div>
          )}
          <GlassButton size="sm" className="tg-mobile-preview" onClick={() => show(true)}>
            <Eye size={15} />
            预览
          </GlassButton>
          {dirty && (
            <GlassButton variant="ghost" size="sm" onClick={discard} disabled={busy}>
              {stale ? "载入最新" : changes.length > 1 ? "放弃全部" : "放弃修改"}
            </GlassButton>
          )}
          {dirty && (
            <GlassButton
              variant="tinted"
              size="sm"
              loading={busy}
              disabled={!dirty || stale || !!invalid || busy}
              onClick={save}
            >
              <Save size={15} />
              {changes.length > 1 ? "保存全部修改" : "保存设置"}
            </GlassButton>
          )}
        </div>
      )}
      <GlassModal open={mobile} title="菜单体验" size="sm" onClose={() => show(false)}>
        {mobile && sample}
      </GlassModal>
      <GlassModal
        open={restore}
        title="恢复所有私聊设置？"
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
          应用到草稿后，服务、按钮、线路网址、链接、文案和提醒将恢复默认。点击保存才会生效，账号绑定和令牌不受影响。
        </p>
      </GlassModal>
    </>
  );
}
