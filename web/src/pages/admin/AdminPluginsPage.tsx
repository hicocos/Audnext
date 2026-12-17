import { Suspense, lazy, type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import {
  Link2,
  UserSearch,
  ShieldCheck,
  Search,
  Upload,
  Settings2,
  ListChecks,
  AlertTriangle,
} from "lucide-react";
import { Link } from "react-router";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError } from "@/lib/api";
import type { InstalledPlugin } from "@/lib/types";
import { packagePath as PACKAGES_PATH } from "@/lib/pluginLoader";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import type { PluginSource } from "@/components/admin/PluginInstaller";
import {
  CopyButton,
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassModal,
  GlassSwitch,
  GlassTabs,
  InfoCallout,
  RefreshButton,
  SectionHeader,
} from "@/components/glass";

import "@/styles/plugins.css";

const PluginInstaller = lazy(() =>
  import("@/components/admin/PluginInstaller").then((m) => ({ default: m.PluginInstaller })),
);
const PluginDetails = lazy(() =>
  import("@/components/admin/PluginDetails").then((m) => ({ default: m.PluginDetails })),
);
const EnableCheck = lazy(() =>
  import("@/components/admin/MediaPolicy").then((m) => ({ default: m.EnableCheck })),
);

function PluginPanel({ children, close }: { children: ReactNode; close: () => void }) {
  return (
    <ErrorBoundary
      fallback={
        <GlassModal
          title="插件界面加载失败"
          open
          onClose={close}
          footer={<GlassButton onClick={() => location.reload()}>重新加载</GlassButton>}
        >
          <p role="alert">请检查网络连接，关闭此弹窗仍可查看列表。</p>
        </GlassModal>
      }
    >
      <Suspense
        fallback={
          <GlassModal title="插件中心" open onClose={close}>
            <p role="status">正在加载…</p>
          </GlassModal>
        }
      >
        {children}
      </Suspense>
    </ErrorBoundary>
  );
}

interface PluginCardModel {
  id: string;
  name: string;
  description: string;
  author: string;
  enabled: boolean;
  installed?: InstalledPlugin;
}

const builtins = new Map([
  [
    "audiobookshelf",
    {
      name: "Audiobookshelf 协议兼容层",
      description: "读者可用 Audiobookshelf 客户端收听，同步进度、书签和单库书单。下载需要书库授权。",
    },
  ],
  [
    "avatar-search",
    {
      name: "人物头像搜索",
      description: "为作者和演播者找头像，支持姓名、主播主页和专辑链接。管理员点击搜索后才会联网。",
    },
  ],
]);

function AvatarSearchDetails() {
  return (
    <div className="space-y-4 text-sm leading-relaxed text-[var(--ink-secondary)]">
      <p>
        在书架点人物卡片上的头像，切到“找头像”。按作品和来源核对同名人物，选中图片后可以裁剪，点“保存头像”才会更新所有书库共用的头像。
      </p>
      <div className="flex flex-wrap gap-4">
        <Link className="text-link" to="/reader/entities/authors">
          查看作者
        </Link>
        <Link className="text-link" to="/reader/entities/narrators">
          查看演播者
        </Link>
      </div>
      <p>
        作者综合搜索会按笔名查阅文书库（潇湘书院）、七猫、黑岩、纵横、快懂百科、Bangumi、维基百科和 Open
        Library，也会比对塔读、酷匠、17K
        的推荐或榜单及阅文专题。支持粘贴起点、潇湘书院的作品链接或作家主页，以及 QQ 阅读作家主页。
      </p>
      <p>
        演播者综合搜索会查询喜马拉雅热门主播、快懂百科和
        Bangumi。也可粘贴喜马拉雅主播主页、专辑链接、懒人听书或蜻蜓 FM 主播主页。多人专辑请核对所属主播。
      </p>
      <p>
        作者和演播者都支持微博数字 UID
        或主页链接。仅在指定此来源后从新浪公开资料读取头像，部分图片分辨率较低。
      </p>
      <InfoCallout title="只在点击搜索时联网">
        可单独选择一个来源。搜索后，本站或浏览器会读取候选图片，只有能显示并裁剪的图片才可选用。书名只在本站核对。不会批量发送书库名单或自动替换头像。请确认有权使用图片，并遵守来源的署名要求。
      </InfoCallout>
    </div>
  );
}

export function AdminPluginsPage() {
  const { accountRequest, syncSite } = useApp();
  const { notify } = useToast();

  const [cards, setCards] = useState<PluginCardModel[]>([]);
  const [filter, setFilter] = useState<"all" | "enabled" | "disabled">("all");
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);

  const [confirm, setConfirm] = useState<{ card: PluginCardModel; uninstall: boolean }>();
  const [loadError, setLoadError] = useState("");
  const [detailCard, setDetailCard] = useState<PluginCardModel | null>(null);
  const [source, setSource] = useState<PluginSource>();
  const [listener, setListener] = useState(false);

  const [guideFirst, setGuideFirst] = useState(false);
  const loadingRequest = useRef<AbortController | undefined>(undefined);
  const loadPlugins = useCallback(async () => {
    loadingRequest.current?.abort();
    const controller = new AbortController();
    const { signal } = controller;
    loadingRequest.current = controller;
    setLoading(true);
    setLoadError("");
    try {
      const [builtinList, thirdParty] = await Promise.all([
        accountRequest<{ items: { id: string; enabled: boolean }[] }>(
          "/admin/plugins",
          "GET",
          undefined,
          undefined,
          signal,
        ),
        accountRequest<{ items: InstalledPlugin[]; app_listener?: boolean }>(
          PACKAGES_PATH,
          "GET",
          undefined,
          undefined,
          signal,
        ),
      ]);
      if (signal.aborted) return;
      setListener(!!thirdParty.app_listener);
      setCards([
        ...builtinList.items.flatMap((item) => {
          const info = builtins.get(item.id);
          return info ? [{ ...item, ...info, author: "Audnext 内置" }] : [];
        }),
        ...thirdParty.items.map((installed) => ({ ...installed, installed })),
      ]);
    } catch (error) {
      if (signal.aborted) return;
      setLoadError(error instanceof ApiError ? error.message : "无法读取插件列表");
    } finally {
      if (!signal.aborted) setLoading(false);
    }
  }, [accountRequest]);

  useEffect(() => {
    void loadPlugins();
    return () => loadingRequest.current?.abort();
  }, [loadPlugins]);

  function installedRow(row: InstalledPlugin) {
    const next = { ...row, installed: row };
    setCards((previous) =>
      previous.some((c) => c.installed && c.id === row.id)
        ? previous.map((c) => (c.installed && c.id === row.id ? next : c))
        : [...previous, next],
    );
    void loadPlugins();
  }

  const toEnable =
    confirm && !confirm.uninstall && !confirm.card.enabled && confirm.card.installed?.media
      ? confirm.card.installed
      : undefined;

  const togglePlugin = async (card: PluginCardModel) => {
    if (busy) return;
    setBusy(true);
    let feedback: [string, "success" | "error"];
    try {
      if (card.installed) {
        await accountRequest(`${PACKAGES_PATH}/${card.id}`, "PUT", {
          enabled: !card.enabled,
          expected_revision: card.installed.revision,
        });
      } else {
        await accountRequest("/admin/plugins/" + card.id, "PUT", { enabled: !card.enabled });
      }
      feedback = [`${card.name}已${card.enabled ? "停用" : "启用"}`, "success"];
    } catch (error) {
      feedback = [error instanceof ApiError ? error.message : "未收到状态切换回执，请核对插件列表", "error"];
    }
    if (card.installed?.media) syncSite({});
    // Let the dialog release its live region before mounting the toast.
    // WebKit can otherwise resize a toast on a detached dialog during refresh.
    setConfirm(undefined);
    try {
      await loadPlugins();
    } finally {
      setBusy(false);
      notify(...feedback);
    }
  };

  const uninstallPlugin = async (card: PluginCardModel) => {
    if (!card.installed || busy) return;
    setBusy(true);
    try {
      await accountRequest(
        `${PACKAGES_PATH}/${card.installed.id}`,
        "DELETE",
        undefined,
        undefined,
        undefined,
        `"${card.installed.revision}"`,
      );
      setDetailCard(null);
      notify(`${card.name} 已卸载`, "success");
      await loadPlugins();
    } catch (error) {
      notify(error instanceof ApiError ? error.message : "未收到卸载回执，请核对插件列表", "error");
      setDetailCard(null);
      await loadPlugins();
    } finally {
      setConfirm(undefined);
      setBusy(false);
    }
  };

  const visible = cards.filter((card) => {
    if (filter === "enabled" && !card.enabled) return false;
    if (filter === "disabled" && card.enabled) return false;
    if (!query.trim()) return true;
    const q = query.trim().toLowerCase();
    return [card.name, card.author, card.id].some((v) => v.toLowerCase().includes(q));
  });

  const absUrl = `${window.location.origin}/abs`;

  return (
    <div className="space-y-6">
      <SectionHeader
        title="插件中心"
        description="可通过 HTTPS 直链或本地文件安装外部插件。新插件默认停用，确认后再启用。"
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <RefreshButton
              failed={!!loadError}
              variant="subtle"
              size="sm"
              disabled={busy}
              loading={loading}
              onClick={() => void loadPlugins()}
            >
              刷新
            </RefreshButton>
            <GlassButton
              variant="tinted"
              size="sm"
              disabled={busy || loading}
              onClick={() => setSource({ mode: "link" })}
            >
              <Link2 size={15} aria-hidden="true" />
              直链加载
            </GlassButton>
            <GlassButton
              variant="glass"
              size="sm"
              disabled={busy || loading}
              onClick={() => setSource({ mode: "file" })}
            >
              <Upload className="h-3.5 w-3.5" />
              上传插件包
            </GlassButton>
          </div>
        }
      />

      {loadError && <InfoCallout tone="warning">{loadError}</InfoCallout>}
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-3">
        <GlassTabs
          ariaLabel="插件状态筛选"
          className="plugin-tabs"
          value={filter}
          onChange={setFilter}
          items={[
            { value: "all", label: "全部", badge: cards.length },
            { value: "enabled", label: "已启用", badge: cards.filter((c) => c.enabled).length },
            { value: "disabled", label: "已停用", badge: cards.filter((c) => !c.enabled).length },
          ]}
        />
        <div className="relative w-full min-w-0 sm:w-64">
          <Search className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 h-4 w-4 text-[var(--ink-muted)]" />
          <input
            type="search"
            aria-label="搜索插件"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索插件名称、ID 或作者…"
            className="w-full min-h-12 rounded-full pl-10 pr-4 text-sm bg-[var(--input-bg)] border border-[var(--input-border)] text-[var(--ink-primary)] placeholder:text-[var(--ink-muted)]"
          />
        </div>
      </div>

      {/* Cards */}
      <div className="space-y-3">
        {visible.length === 0 ? (
          <GlassCard
            material="subtle"
            className="flex flex-col items-center gap-2 py-8 text-center text-sm text-[var(--ink-muted)]"
          >
            <p role="status">
              {loading
                ? "正在读取插件…"
                : loadError
                  ? "插件列表暂不可用"
                  : query
                    ? "没有匹配的插件"
                    : "此状态下暂无插件"}
            </p>
            {!loading && !loadError && (query || filter !== "all") && (
              <button
                type="button"
                className="text-link"
                onClick={() => {
                  setQuery("");
                  setFilter("all");
                }}
              >
                查看全部插件
              </button>
            )}
          </GlassCard>
        ) : (
          visible.map((card) => (
            <GlassCard
              key={(card.installed ? "package:" : "builtin:") + card.id}
              material="frosted"
              className="plugin-row"
            >
              <div className="flex h-14 w-14 shrink-0 items-center justify-center rounded-2xl bg-[var(--accent-soft)] border border-[var(--accent-border)] text-lg font-bold text-[var(--accent)]">
                {card.installed?.media ? (
                  <ShieldCheck aria-hidden="true" />
                ) : card.installed ? (
                  Array.from(card.name.trim())[0]
                ) : card.id === "avatar-search" ? (
                  <UserSearch aria-hidden="true" />
                ) : (
                  "ABS"
                )}
              </div>
              <div className="min-w-0 flex-1 space-y-1 [overflow-wrap:anywhere]">
                <div className="flex flex-wrap items-center gap-2">
                  <h2 className="text-base font-bold text-[var(--ink-primary)]">{card.name}</h2>
                  <GlassBadge tone={card.installed ? "neutral" : "accent"}>
                    {card.installed
                      ? `第三方 · ${card.author} · v${card.installed.version}`
                      : card.id === "avatar-search"
                        ? "内置插件"
                        : "内置协议"}
                  </GlassBadge>
                  {card.installed?.media && <GlassBadge tone="accent">媒体策略</GlassBadge>}
                  <GlassBadge tone={card.enabled ? "success" : "neutral"}>
                    {card.enabled ? "运行中" : "已停用"}
                  </GlassBadge>
                </div>
                <p className="text-xs sm:text-sm text-[var(--ink-secondary)]">{card.description}</p>
                {card.installed?.media && !card.installed.media.playback.includes("web") && (
                  <div className="plugin-shortcuts">
                    {!listener && card.installed.media.playback.some((channel) => channel === "app" || channel === "bound_app") && (
                      <span className="inline-flex gap-1 items-center text-[var(--warning)]">
                        <AlertTriangle size={14} aria-hidden="true" />
                        本节点未配置 App 入口
                      </span>
                    )}
                    <button
                      type="button"
                      disabled={busy || loading}
                      onClick={() => {
                        setGuideFirst(true);
                        setDetailCard(card);
                      }}
                    >
                      <Settings2 size={14} aria-hidden="true" />
                      设置网页引导
                    </button>
                    {!card.enabled && (
                      <button
                        type="button"
                        disabled={busy || loading}
                        onClick={() => setConfirm({ card, uninstall: false })}
                      >
                        <ListChecks size={15} aria-hidden="true" />
                        检查启用条件
                      </button>
                    )}
                    {card.installed.settings?.downloads_disabled && (
                      <GlassBadge tone="neutral">{card.enabled ? "下载已暂停" : "启用后暂停下载"}</GlassBadge>
                    )}
                  </div>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-3">
                <GlassSwitch
                  checked={card.enabled}
                  disabled={busy || loading}
                  onChange={() => setConfirm({ card, uninstall: false })}
                  label="启用"
                  ariaLabel={"启用" + card.name}
                />
                <GlassButton
                  variant="glass"
                  size="sm"
                  disabled={busy || loading}
                  onClick={() => {
                    setGuideFirst(false);
                    setDetailCard(card);
                  }}
                >
                  配置与详情
                </GlassButton>
              </div>
            </GlassCard>
          ))
        )}
      </div>

      {/* Plugin Detail Modal */}
      <GlassModal
        open={!!detailCard && !detailCard.installed}
        onClose={() => !busy && setDetailCard(null)}
        title={detailCard?.name ?? ""}
        subtitle={
          detailCard?.id === "avatar-search" ? "Audnext 内置插件 · 仅管理员可用" : "Audnext 内置兼容层"
        }
      >
        {detailCard &&
          !detailCard.installed &&
          (detailCard.id === "avatar-search" ? (
            <AvatarSearchDetails />
          ) : (
            <div className="space-y-4 text-sm text-[var(--ink-secondary)]">
              <p>{detailCard.enabled ? "在听书 App 中添加 Audiobookshelf 服务器，粘贴下方完整地址。" : "启用后，读者即可在听书 App 里添加本站。"}</p>
              <div className="space-y-1.5">
                <p className="text-xs font-semibold text-[var(--ink-primary)]">
                  第三方客户端填写的服务器地址
                </p>
                <div className="flex items-center justify-between gap-2 rounded-2xl glass-surface-subtle px-3.5 py-2.5">
                  <code className="text-xs font-mono text-[var(--accent)] break-all">{absUrl}</code>
                  <CopyButton
                    variant="subtle"
                    size="sm"
                    value={absUrl}
                    aria-label="复制服务器地址"
                    confirmation="已复制服务器地址"
                    fallback="请手动选择并复制服务器地址"
                  />
                </div>
              </div>
              {detailCard.enabled && (
                <a className="text-link" href={absUrl} target="_blank" rel="noopener noreferrer">
                  打开连接说明
                </a>
              )}
              <InfoCallout title="读者如何登录">
                使用本站普通读者账号和密码。管理员账号无法登录第三方 App。书库权限、设备数和同时播放数量仍按本站设置执行。
              </InfoCallout>
              <p className="text-xs">停用后，已连接的 App 将退出登录。再次启用时需重新登录。</p>
            </div>
          ))}
      </GlassModal>
      {detailCard?.installed && (
        <PluginPanel close={() => setDetailCard(null)}>
          <PluginDetails
            plugin={detailCard.installed}
            listener={listener}
            guideFirst={guideFirst}
            close={() => setDetailCard(null)}
            onSaved={(saved) => {
              setDetailCard({ ...saved, installed: saved });
              installedRow(saved);
            }}
            onUpdate={() => {
              setSource({ mode: "link", expectedId: detailCard.id });
              setDetailCard(null);
            }}
            onCheck={() => setConfirm({ card: detailCard, uninstall: false })}
            onUninstall={() => setConfirm({ card: detailCard, uninstall: true })}
          />
        </PluginPanel>
      )}

      {source && (
        <PluginPanel close={() => setSource(undefined)}>
          <PluginInstaller
            source={source}
            listener={listener}
            close={() => setSource(undefined)}
            onInstalled={(row) => {
              setQuery("");
              setFilter("all");
              installedRow(row);
            }}
            onOpen={(row, guide) => {
              setSource(undefined);
              setGuideFirst(guide);
              setDetailCard({ ...row, installed: row });
            }}
          />
        </PluginPanel>
      )}
      {toEnable && (
        <PluginPanel close={() => setConfirm(undefined)}>
          <EnableCheck
            plugin={toEnable}
            close={() => setConfirm(undefined)}
            onRefresh={() => {
              setConfirm(undefined);
              setDetailCard(null);
              void loadPlugins();
            }}
            onEnabled={() => {
              setConfirm(undefined);
              setDetailCard(null);
              void loadPlugins();
            }}
          />
        </PluginPanel>
      )}
      <GlassModal
        open={!!confirm && !toEnable}
        onClose={() => !busy && setConfirm(undefined)}
        title={confirm?.uninstall ? "卸载插件" : confirm?.card.enabled ? "停用插件" : "启用插件"}
        size="sm"
        footer={
          confirm && (
            <>
              <GlassButton onClick={() => setConfirm(undefined)} disabled={busy}>
                取消
              </GlassButton>
              <GlassButton
                variant={confirm.uninstall || confirm.card.enabled ? "danger" : "tinted"}
                loading={busy}
                onClick={() =>
                  confirm.uninstall ? uninstallPlugin(confirm.card) : togglePlugin(confirm.card)
                }
              >
                {confirm.uninstall ? "确认卸载" : confirm.card.enabled ? "确认停用" : "确认启用"}
              </GlassButton>
            </>
          )
        }
      >
        {confirm && (
          <div className="space-y-3 text-sm leading-7">
            <strong>{confirm.card.name}</strong>
            <p>
              {confirm.card.installed?.media
                ? confirm.uninstall
                  ? "删除此插件及本站填写的提示和链接，书库权限将保留。"
                  : confirm.card.enabled
                    ? "停用后将立即恢复原有的播放和下载规则。拥有书库权限的用户可能重新获得网页访问权限。"
                    : "确认后将立即应用到所有账号，包括管理员。"
                : confirm.uninstall
                  ? "移除已安装的插件并关闭它的扩展接口。"
                  : confirm.card.installed
                    ? confirm.card.enabled
                      ? "该插件提供的扩展接口将停止服务。"
                      : "启用后可以通过扩展接口读取调用者获准访问的书目。"
                    : confirm.card.id === "avatar-search"
                      ? confirm.card.enabled
                        ? "停用后将关闭联网搜索。已保存的头像、上传图片和图片直链都不受影响。"
                        : "仅管理员可以使用。点击搜索时会向所选来源查询姓名或主页 ID，并加载候选图片。不会自动扫描书库。"
                      : confirm.card.enabled
                        ? "已签发的 Audiobookshelf 凭据会立即失效。客户端需要在服务重新启用后再次登录。"
                        : "允许普通读者使用 Audiobookshelf 客户端收听和同步书签、书单，无需安装设备证书。音轨下载受书库下载权限和站点媒体策略限制。"}
            </p>
          </div>
        )}
      </GlassModal>
    </div>
  );
}
