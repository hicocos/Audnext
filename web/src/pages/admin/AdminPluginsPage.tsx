import catalogExample from "../../../../docs/plugins/catalog-export.abplugin.json?url";
import { useCallback, useEffect, useState } from "react";
import { Download, Puzzle, Search, Trash2, Upload } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError } from "@/lib/api";
import type { InstalledPlugin, PluginInspection } from "@/lib/types";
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

interface PluginCardModel {
  id: string;
  name: string;
  description: string;
  author: string;
  enabled: boolean;
  installed?: InstalledPlugin;
}

const PACKAGES_PATH = "/admin/plugin-packages";

export function AdminPluginsPage() {
  const { accountRequest } = useApp();
  const { notify } = useToast();

  const [cards, setCards] = useState<PluginCardModel[]>([]);
  const [filter, setFilter] = useState<"all" | "enabled" | "disabled">("all");
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);

  const [confirm, setConfirm] = useState<{ card: PluginCardModel; uninstall: boolean }>();
  const [checking, setChecking] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [detailCard, setDetailCard] = useState<PluginCardModel | null>(null);
  const [uploadOpen, setUploadOpen] = useState(false);
  const [uploadExpectedId, setUploadExpectedId] = useState<string | undefined>(undefined);
  const [inspection, setInspection] = useState<{ raw: string; data: PluginInspection } | null>(null);
  const [uploadMsg, setUploadMsg] = useState("");

  const loadPlugins = useCallback(async () => {
    setLoading(true);
    setLoadError("");
    try {
      const [builtins, thirdParty] = await Promise.all([
        accountRequest<{ items: { id: string; enabled: boolean }[] }>("/admin/plugins"),
        accountRequest<{ items: InstalledPlugin[] }>(PACKAGES_PATH),
      ]);
      setCards([
        ...builtins.items
          .filter((item) => item.id === "audiobookshelf")
          .map((item) => ({
            ...item,
            name: "Audiobookshelf 协议兼容层",
            author: "Audnext 内置",
            description:
              "允许支持 Audiobookshelf API 的第三方 App 连接本站书库，浏览获准书目并同步收听进度。",
          })),
        ...thirdParty.items.map((installed) => ({ ...installed, installed })),
      ]);
    } catch (error) {
      setLoadError(error instanceof ApiError ? error.message : "无法读取插件列表");
    } finally {
      setLoading(false);
    }
  }, [accountRequest, notify]);

  useEffect(() => {
    void loadPlugins();
  }, [loadPlugins]);

  const togglePlugin = async (card: PluginCardModel) => {
    if (busy) return;
    setBusy(true);
    try {
      if (card.installed) {
        await accountRequest(`${PACKAGES_PATH}/${card.id}`, "PUT", {
          enabled: !card.enabled,
          expected_revision: card.installed.revision,
        });
      } else {
        await accountRequest("/admin/plugins/audiobookshelf", "PUT", { enabled: !card.enabled });
      }
      notify(`${card.name}已${card.enabled ? "停用" : "启用"}`, "success");
      await loadPlugins();
    } catch (error) {
      notify(error instanceof ApiError ? error.message : "状态切换失败", "error");
    } finally {
      setConfirm(undefined);
      setBusy(false);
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
      notify(error instanceof ApiError ? error.message : "卸载失败", "error");
    } finally {
      setConfirm(undefined);
      setBusy(false);
    }
  };

  const openUploadModal = (expectedId?: string) => {
    setDetailCard(null);
    setUploadExpectedId(expectedId);
    setInspection(null);
    setUploadMsg("");
    setUploadOpen(true);
  };

  const handleFileChange = async (event: React.ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file || checking) return;
    if (file.size > 16384) {
      setUploadMsg("插件包超过 16 KiB 上限，请重新选择。");
      return;
    }
    setChecking(true);
    setUploadMsg("正在校验插件包结构与摘要…");
    try {
      const raw = await file.text();
      const result = await accountRequest<PluginInspection>(`${PACKAGES_PATH}/inspect`, "POST", {
        package: raw,
      });
      if (uploadExpectedId && uploadExpectedId !== result.package.id) {
        setUploadMsg("请选择与当前插件 ID 一致的新版本包。");
        return;
      }
      setInspection({ raw, data: result });
      setUploadMsg("");
    } catch (error) {
      setUploadMsg(error instanceof ApiError ? error.message : "插件包校验失败");
    } finally {
      setChecking(false);
    }
  };

  const confirmInstall = async () => {
    if (!inspection || busy) return;
    setBusy(true);
    try {
      await accountRequest(PACKAGES_PATH, "POST", {
        package: inspection.raw,
        digest: inspection.data.package.digest,
        expected_revision: inspection.data.installed?.revision ?? null,
      });
      notify(
        `${inspection.data.package.name}${inspection.data.action === "update" ? "已更新（更新后默认停用，请确认后启用）" : "已安装"}`,
        "success",
      );
      setUploadOpen(false);
      await loadPlugins();
    } catch (error) {
      setUploadMsg(error instanceof ApiError ? error.message : "安装失败");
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
        description="管理 Audiobookshelf 客户端接入和只读书目扩展。"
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
              onClick={() => openUploadModal()}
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
            <GlassCard key={card.id} material="frosted" className="plugin-row">
              <div className="flex h-14 w-14 shrink-0 items-center justify-center rounded-2xl bg-[var(--accent-soft)] border border-[var(--accent-border)] text-lg font-bold text-[var(--accent)]">
                {card.installed ? Array.from(card.name.trim())[0] : "ABS"}
              </div>
              <div className="min-w-0 flex-1 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <h2 className="text-base font-bold text-[var(--ink-primary)]">{card.name}</h2>
                  <GlassBadge tone={card.installed ? "neutral" : "accent"}>
                    {card.installed ? `第三方 · ${card.author} · v${card.installed.version}` : "内置协议"}
                  </GlassBadge>
                  <GlassBadge tone={card.enabled ? "success" : "neutral"}>
                    {card.enabled ? "运行中" : "已停用"}
                  </GlassBadge>
                </div>
                <p className="text-xs sm:text-sm text-[var(--ink-secondary)]">{card.description}</p>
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
                  onClick={() => setDetailCard(card)}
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
        open={Boolean(detailCard)}
        onClose={() => setDetailCard(null)}
        title={detailCard?.name ?? ""}
        subtitle={
          detailCard?.installed
            ? `${detailCard.author} · v${detailCard.installed.version}`
            : "Audnext 内置兼容层"
        }
      >
        {detailCard &&
          (!detailCard.installed ? (
            <div className="space-y-4 text-sm text-[var(--ink-secondary)]">
              <p>{detailCard.description}</p>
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
                    fallback="请手动选择并复制服务器地址"
                  />
                </div>
              </div>
              <InfoCallout tone="warning" title="连接与播放条件">
                客户端可浏览获准书目并同步进度。播放音频还需要支持客户端证书的 App 入口。停用后，已签发的
                Audiobookshelf 凭据将失效。
              </InfoCallout>
            </div>
          ) : (
            <div className="space-y-4 text-sm">
              <p className="text-[var(--ink-secondary)]">{detailCard.description}</p>
              <div>
                <p className="text-xs font-semibold text-[var(--ink-primary)] mb-1">权限边界</p>
                <p className="text-xs text-[var(--ink-muted)]">
                  只读扩展仅可查询调用者有权限访问的已发布书目。调用接口时需要 Audnext 原生 Bearer
                  访问令牌，网页登录状态和 Audiobookshelf 凭据均不适用。
                </p>
              </div>
              <div>
                <p className="text-xs font-semibold text-[var(--ink-primary)] mb-2">已注册扩展端点</p>
                <ul className="space-y-2">
                  {detailCard.installed.endpoints.map((ep) => (
                    <li key={ep.name} className="rounded-xl glass-surface-subtle p-3 text-xs space-y-0.5">
                      <code className="font-mono text-[var(--accent)]">
                        /extensions/{detailCard.installed!.id}/{ep.name}
                      </code>
                      <p className="text-[var(--ink-muted)]">
                        单次上限 {ep.limit} 条 · 返回字段：{ep.fields.map((f) => f.name).join("、")}
                      </p>
                    </li>
                  ))}
                </ul>
              </div>
              <div className="flex flex-wrap gap-2 pt-2 border-t border-[var(--glass-border-subtle)]">
                <GlassButton
                  variant="glass"
                  size="sm"
                  onClick={() => openUploadModal(detailCard.installed!.id)}
                >
                  <Upload className="h-3.5 w-3.5" />
                  上传新版本
                </GlassButton>
                <GlassButton
                  variant="danger"
                  size="sm"
                  loading={busy}
                  onClick={() => setConfirm({ card: detailCard, uninstall: true })}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  卸载插件
                </GlassButton>
              </div>
            </div>
          ))}
      </GlassModal>

      {/* Upload & Inspect Modal */}
      <GlassModal
        open={uploadOpen}
        onClose={() => !checking && !busy && setUploadOpen(false)}
        title={uploadExpectedId ? "上传插件新版本" : "上传插件包"}
        subtitle="支持 .abplugin.json 声明式插件（最大 16 KiB）"
      >
        <div className="space-y-4">
          {!inspection ? (
            <>
              <label className="flex flex-col items-center justify-center gap-2 rounded-2xl focus-within:ring-2 focus-within:ring-[var(--accent)] border-2 border-dashed border-[var(--input-border)] glass-surface-subtle p-5 cursor-pointer hover:border-[var(--accent)] transition-colors">
                <Puzzle className="h-8 w-8 text-[var(--accent)]" />
                <span className="text-sm font-medium text-[var(--ink-primary)]">
                  点击选择 .abplugin.json 文件
                </span>
                <span className="text-xs text-[var(--ink-muted)]">单文件大小上限 16 KiB</span>
                <input
                  type="file"
                  disabled={checking || busy}
                  accept=".json,application/json"
                  onChange={(e) => void handleFileChange(e)}
                  className="sr-only"
                />
              </label>
              <div className="flex flex-wrap gap-2 items-center justify-between rounded-2xl glass-surface-subtle px-4 py-3 text-xs">
                <span className="text-[var(--ink-muted)]">需要参考标准声明格式？</span>
                <a
                  href={catalogExample}
                  download="catalog-export.abplugin.json"
                  className="inline-flex items-center gap-1 font-medium text-[var(--accent)] hover:underline"
                >
                  <Download className="h-3.5 w-3.5" />
                  下载示例插件包
                </a>
              </div>
            </>
          ) : (
            <div className="space-y-4 text-sm">
              <div>
                <h3 className="text-base font-bold text-[var(--ink-primary)]">
                  {inspection.data.package.name}
                </h3>
                <p className="text-xs text-[var(--ink-muted)]">
                  {inspection.data.package.author} · v{inspection.data.package.version} · ID{" "}
                  <code className="font-mono">{inspection.data.package.id}</code>
                </p>
              </div>
              <p className="text-[var(--ink-secondary)]">{inspection.data.package.description}</p>
              <InfoCallout title="只读权限">
                {inspection.data.package.permissions.join("、")}。安装或更新后需手动启用。
              </InfoCallout>
              <p className="select-text break-all text-xs text-[var(--ink-muted)]">
                摘要 · {inspection.data.package.digest}
              </p>
              <ul className="space-y-1.5">
                {inspection.data.package.endpoints.map((ep) => (
                  <li key={ep.name} className="rounded-xl glass-surface-subtle p-2.5 text-xs">
                    <code className="font-mono text-[var(--accent)]">
                      /extensions/{inspection.data.package.id}/{ep.name}
                    </code>
                    <p className="mt-1 leading-relaxed">
                      每次最多 {ep.limit} 条 · {ep.fields.map((field) => field.name).join("、")}
                    </p>
                  </li>
                ))}
              </ul>
              <div className="flex flex-wrap items-center justify-end gap-2">
                <GlassButton
                  variant="subtle"
                  disabled={busy}
                  onClick={() => {
                    setInspection(null);
                    setUploadMsg("");
                  }}
                >
                  重新选择
                </GlassButton>
                {(inspection.data.action === "install" || inspection.data.action === "update") && (
                  <GlassButton variant="tinted" loading={busy} onClick={() => void confirmInstall()}>
                    {inspection.data.action === "update" ? "确认更新" : "确认安装"}
                  </GlassButton>
                )}
              </div>
              {inspection.data.action === "unchanged" && (
                <p className="text-xs text-[var(--ink-muted)]">
                  此插件包与当前已安装版本完全相同，无需重复安装。
                </p>
              )}
              {inspection.data.action === "version_conflict" && (
                <p className="text-xs text-[var(--danger)]">更新包版本号必须严格高于当前已安装版本。</p>
              )}
            </div>
          )}
          {uploadMsg && <p className="text-xs text-[var(--ink-secondary)]">{uploadMsg}</p>}
        </div>
      </GlassModal>
      <GlassModal
        open={!!confirm}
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
              {confirm.uninstall
                ? "移除已安装的插件并关闭它的扩展接口。"
                : confirm.card.installed
                  ? confirm.card.enabled
                    ? "该插件提供的扩展接口将停止服务。"
                    : "启用后可以通过扩展接口读取调用者获准访问的书目。"
                  : confirm.card.enabled
                    ? "已签发的 Audiobookshelf 凭据会立即失效。客户端需要在服务重新启用后再次登录。"
                    : "允许读者通过兼容 Audiobookshelf 的客户端登录本站并访问获准的书库。"}
            </p>
          </div>
        )}
      </GlassModal>
    </div>
  );
}
