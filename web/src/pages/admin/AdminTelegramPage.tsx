import { useEffect, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { ArrowLeft, ChevronRight } from "lucide-react";
import { InfoCallout, RefreshButton, SectionHeader } from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import { TelegramOverview } from "@/components/admin/telegram/TelegramOverview";
import {
  TelegramBindingRules,
  TelegramConnection,
  type BotAction,
} from "@/components/admin/telegram/TelegramAccess";
import { TelegramCommunity } from "@/components/admin/telegram/TelegramCommunity";
import { TelegramOperations } from "@/components/admin/telegram/TelegramOperations";
import { TelegramStudio } from "@/components/admin/telegram/TelegramStudio";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { ApiError, describeError } from "@/lib/api";
import { validBotToken, type TelegramSettings } from "@/lib/telegram";
import type { CommunityDraft } from "@/lib/telegramCommunity";
import { menuProblem, savedAction, type TelegramMenu } from "@/lib/telegramMenu";
import { bindingUpdate, menuChanges, sectionFrom, telegramPath, telegramSections } from "@/lib/telegramAdmin";
import "@/styles/telegram.css";
import "@/styles/telegram-studio.css";
import "@/styles/telegram-admin.css";

const endpoint = "/admin/telegram";
const messages = {
  start: "已启动机器人",
  stop: "已停止机器人，保留原设置和绑定",
  scope: "已更新登录与绑定要求",
  save: "已验证并保存机器人令牌",
  clear: "已清除机器人和绑定记录",
};

export function AdminTelegramPage() {
  const { accountRequest, syncSite, registrationMode } = useApp();
  const { notify } = useToast();
  const { data: config, loading, reload, error, update } = useAccountData<TelegramSettings>(endpoint);
  const [pending, setPending] = useState<BotAction["kind"] | "menu">();
  const [failure, setFailure] = useState("");
  const [params] = useSearchParams();
  const active = sectionFrom(params.get("tab"));
  const item = params.get("item") ?? "";
  const studio = active === "menu" || active === "messages" || active === "services";
  const [draft, setDraft] = useState<{ revision: number; menu: TelegramMenu }>();
  const [menuError, setMenuError] = useState("");
  const [communityDraft, setCommunityDraft] = useState<CommunityDraft>();
  const [communityBusy, setCommunityBusy] = useState(false);
  const dirty = !!draft || !!communityDraft;
  const busy = !!pending || communityBusy;
  const changes = config && draft ? menuChanges(config.menu, draft.menu) : [];
  const first = changes[0];

  useEffect(() => setFailure(""), [active]);
  useEffect(() => {
    if (!dirty) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = true;
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  useVisibleRefresh(
    !!config?.running && !busy && !dirty && active === "overview",
    () => {
      if (!loading) reload();
    },
    15_000,
    { onFocus: true, minInterval: 2000 },
  );

  // Only rebase local changes after a successful write against the exact
  // revision they were edited on. A competing admin's edits must be reviewed.
  function applySaved(
    next: TelegramSettings,
    revision: number,
    source: "menu" | "community" | "clear" | "access",
  ) {
    update(() => next);
    setDraft((d) =>
      source === "menu" || source === "clear"
        ? undefined
        : d?.revision === revision
          ? { ...d, revision: next.revision }
          : d,
    );
    setCommunityDraft((d) =>
      source === "community" || source === "clear"
        ? undefined
        : d?.revision === revision
          ? { ...d, revision: next.revision }
          : d,
    );
    if (source === "community") return;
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
    if (!config || !draft || busy || draft.revision !== config.revision || menuProblem(draft.menu)) return;
    setMenuError("");
    setPending("menu");
    try {
      const buttons = draft.menu.buttons.map(savedAction);
      const next = await accountRequest<TelegramSettings>(endpoint + "/menu", "PUT", {
        ...draft,
        menu: { ...draft.menu, buttons },
      });
      applySaved(next, draft.revision, "menu");
      notify(next.running ? "已保存，读者下次打开菜单即可看到更新" : "已保存，启动机器人后生效", "success");
    } catch (reason) {
      if (reason instanceof ApiError && reason.code === "TELEGRAM_CHANGED") reload();
      setMenuError(describeError(reason));
    } finally {
      setPending(undefined);
    }
  }

  async function perform(action: BotAction): Promise<boolean> {
    if (!config || busy) return false;
    if (action.kind === "save" && !validBotToken(action.token)) {
      setFailure("令牌格式有误，请粘贴 BotFather 提供的完整令牌。");
      return false;
    }
    setFailure("");
    setPending(action.kind);
    try {
      const revision = config.revision;
      if (action.kind === "test") {
        const me = await accountRequest<{ username: string }>(endpoint + "/test", "POST", { revision });
        notify("连接正常 · @" + me.username, "success");
        return true;
      }
      const next =
        action.kind === "clear"
          ? await accountRequest<TelegramSettings>(endpoint, "DELETE", { revision })
          : await accountRequest<TelegramSettings>(endpoint, "PUT", {
              revision,
              ...(action.kind === "scope"
                ? bindingUpdate(config, action.scope)
                : action.kind === "save"
                  ? { enabled: config.enabled, running: config.running, token: action.token }
                  : { enabled: false, running: action.kind === "start" }),
            });
      applySaved(next, revision, action.kind === "clear" ? "clear" : "access");
      notify(messages[action.kind], "success");
      return true;
    } catch (reason) {
      if (reason instanceof ApiError && reason.code === "TELEGRAM_CHANGED") reload();
      setFailure(describeError(reason));
      return false;
    } finally {
      setPending(undefined);
    }
  }

  const registration = registrationMode === "open" || registrationMode === "invite";
  const canRegister =
    registration &&
    !!config?.menu.buttons.some((b) => b.id === "register" && b.enabled) &&
    !config.context.site.maintenance;
  return (
    <div className="tg-settings space-y-4" data-tab={active}>
      {active !== "overview" && (
        <Link className="tg-back" to={telegramPath("overview")}>
          <ArrowLeft size={16} aria-hidden />
          Telegram 机器人
        </Link>
      )}
      <SectionHeader
        title={telegramSections[active]}
        actions={
          (!config || active === "overview" || !!error) && (
            <RefreshButton
              disabled={busy || (dirty && !error)}
              failed={!!error}
              loading={loading}
              onClick={() => {
                setFailure("");
                reload();
              }}
            >
              刷新
            </RefreshButton>
          )
        }
      />
      {(error || failure) && (
        <div role="alert">
          <InfoCallout tone="warning">{failure || error}</InfoCallout>
        </div>
      )}
      {loading && !config && <PageLoading />}
      {config && (
        <>
          {draft && !studio && (
            <Link className="tg-resume" to={telegramPath(first?.tab ?? "menu", first?.item)}>
              <span>
                待保存 ·{" "}
                {changes
                  .slice(0, 3)
                  .map((change) => change.name)
                  .join("、") || "菜单按钮"}
                {changes.length > 3 && "等 " + changes.length + " 项"}
              </span>
              <span>
                继续编辑 <ChevronRight size={15} />
              </span>
            </Link>
          )}
          {communityDraft && active !== "community" && (
            <Link className="tg-resume" to={telegramPath("community")}>
              <span>入群规则尚未保存</span>
              <span>
                继续编辑 <ChevronRight size={15} />
              </span>
            </Link>
          )}
          {active === "overview" && (
            <TelegramOverview config={config} menu={draft?.menu ?? config.menu} canRegister={canRegister} />
          )}
          {active === "connection" && (
            <TelegramConnection config={config} busy={busy} pending={pending} perform={perform} />
          )}
          {active === "binding" && (
            <TelegramBindingRules
              config={config}
              busy={busy}
              pending={pending}
              perform={perform}
              loading={loading}
              error={error}
              reload={reload}
            />
          )}
          {active === "community" && (
            <TelegramCommunity
              config={config}
              item={item}
              busy={busy}
              draft={communityDraft}
              change={setCommunityDraft}
              setBusy={setCommunityBusy}
              saved={(next) => applySaved(next, config.revision, "community")}
              reload={reload}
            />
          )}
          {active === "operations" && <TelegramOperations config={config} dirty={dirty} item={item} />}
          {studio && (
            <TelegramStudio
              key={active + "/" + item}
              config={config}
              menu={draft?.menu ?? config.menu}
              tab={active}
              item={item}
              changes={changes}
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
        </>
      )}
    </div>
  );
}
