import { randomUUID } from "@/lib/browser";
import { PendingScan, ScanAutomationButton } from "./ScanAutomation";
import { useEffect, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router";
import {
  CheckCircle2,
  ChevronRight,
  FolderOpen,
  FolderPlus,
  FolderSync,
  Link2Off,
  Settings2,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";
import type { Job, OpLibrary, ScanBindings, ScanRoot, ScanPolicy } from "@/lib/types";
import {
  CopyButton,
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassModal,
  GlassSelect,
  InfoCallout,
  RefreshButton,
} from "@/components/glass";
import { LoadError } from "@/components/ReaderState";
import { DirectoryPicker, type Binding } from "./DirectoryPicker";
import { ScanPolicyDialog } from "./ScanPolicyDialog";

function timeFor(root: ScanRoot, active: boolean) {
  if (root.reconciled_at) return "上次目录核对 " + formatShortDateTime(root.reconciled_at);
  return active || root.item_count > 0 ? "首次扫描尚未完成" : "尚未扫描";
}

function rootLabel(root: ScanRoot, roots: ScanRoot[]) {
  // Keep the identifying part visible even on narrow screens. The whole
  // absolute path is also displayed on the selected directory card.
  const parts = root.path.split("/").filter(Boolean);
  for (let n = 1; n < parts.length; n++) {
    const tail = parts.slice(-n).join("/");
    if (!roots.some((other) => other !== root && (other.path === tail || other.path.endsWith("/" + tail))))
      return tail;
  }
  return root.path;
}

function DirectoryPath({ path }: { path: string }) {
  const chars = Array.from(path);
  const full = (
    <p className="select-text break-all text-[.9rem] font-medium" dir="auto">
      {path}
    </p>
  );
  if (chars.length <= 36) return full;
  return (
    <details className="scan-path">
      <summary title={path}>
        <span dir="auto">
          {chars.slice(0, 10).join("")}…{chars.slice(-16).join("")}
        </span>
        <span>完整路径</span>
        <ChevronRight size={16} aria-hidden="true" />
      </summary>
      {full}
    </details>
  );
}

function DirectoryLoading() {
  return (
    <div className="bound-root scan-loading" role="status">
      读取目录…
    </div>
  );
}

export function ScanLoading() {
  const { profile } = useApp();
  return (
    <GlassCard className="scan-settings">
      <div className="space-y-4">
        <div className="scan-target">
          <div className="h-11 w-full animate-pulse rounded-xl bg-[var(--glass-bg-subtle)]" />
        </div>
        <DirectoryLoading />
      </div>
      <div className="scan-actions" aria-hidden="true">
        <div className="h-12 w-full animate-pulse rounded-xl bg-[var(--glass-bg-subtle)]" />
      </div>
      {profile?.administrator && <div className="create-library" aria-hidden="true" />}
    </GlassCard>
  );
}

export function ScanSettings({
  options,
  close,
  onSaved,
  onReload,
}: {
  options: OpLibrary[];
  close?: () => void;
  onSaved: (id: string, changes: ScanPolicy) => void;
  onReload: () => void;
}) {
  const { accountRequest, profile, activeLibrary } = useApp();
  const { notify } = useToast();
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const [selected, setSelected] = useState(
    params.get("library") || (params.has("unbound") ? "" : activeLibrary),
  );
  const library =
    options.find((l) => l.library_id === selected) ||
    (params.has("unbound") ? options.find((l) => l.root_count === 0) : undefined) ||
    options.find((l) => l.root_count && l.availability === "online") ||
    options.find((l) => l.root_count) ||
    options[0];
  const [rootId, setRootId] = useState("");
  const [mode, setMode] = useState("incremental");
  const [busy, setBusy] = useState("");
  const [picker, setPicker] = useState<"new" | "existing">();
  const [detach, setDetach] = useState<ScanRoot>();
  const [settings, setSettings] = useState(false);
  const [savedMessage, setSavedMessage] = useState("");
  const api = library ? "/operations/libraries/" + library.library_id : "";
  const roots = useAccountData<ScanBindings>(library ? api + "/roots" : null);
  const bound = roots.data?.items || [];
  const selectedRoot = rootId
    ? bound.find((r) => r.root_id === rootId)
    : bound.length === 1
      ? bound[0]
      : undefined;
  const missingRoot = rootId && !selectedRoot && !!roots.data;
  const issue = params.get("library") === library?.library_id ? params.get("issue") : null;
  const affected = (root: ScanRoot) =>
    (issue === "waiting" && !!root.pending) ||
    (issue === "offline" && root.availability === "offline") ||
    (issue === "interrupted" && root.coverage === "interrupted");
  // Surface the affected directories without silently narrowing the scan scope.
  const shown = selectedRoot
    ? [selectedRoot]
    : issue
      ? [...bound].sort((a, b) => Number(affected(b)) - Number(affected(a)))
      : bound;
  const details = params.get("job");
  const previousJob = useRef(details);
  useEffect(() => {
    if (previousJob.current && !details) roots.reload();
    previousJob.current = details;
  }, [details, roots.reload]);
  const job = roots.data?.active_job;
  useEffect(() => setSavedMessage(""), [library?.library_id, details, job]);
  const isAdmin = profile?.administrator;
  const canEdit = !!roots.data?.can_bind && !job;
  const selectLibrary = (value: string) => {
    setSelected(value);
    setRootId("");
    setMode("incremental");
  };
  const waiting = bound.some((root) => !!root.pending);
  useVisibleRefresh(!!bound.length && !busy && !picker && !details && !settings && !detach, () => {
    if (!roots.loading && !document.querySelector("dialog[open]")) roots.reload();
  }, waiting || job ? 4500 : 15000, { onFocus: true, minInterval: 3000 });
  function boundDirectory(binding: Binding) {
    setPicker(undefined);
    setSelected(binding.library_id);
    setRootId(binding.root_id);
    roots.reload();
    onReload();
  }
  async function unbind() {
    if (!detach || busy) return;
    setBusy("detach");
    try {
      await accountRequest(api + "/roots/" + detach.root_id, "DELETE");
      notify("已解除目录绑定，原文件会保留", "success");
      setDetach(undefined);
      setRootId("");
      onReload();
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy("");
      roots.reload();
    }
  }
  function showJob(id: string) {
    close?.();
    const next = new URLSearchParams(close ? undefined : params);
    next.delete("page");
    next.delete("unbound");
    next.set("job", id);
    next.set("library", library.library_id);
    navigate("/admin/jobs?" + next, { replace: !close });
  }
  async function scan() {
    if (busy || !bound.length || job || !library || missingRoot || roots.loading || roots.error) return;
    setBusy("scan");
    try {
      const job = await accountRequest<Job>(
        "/jobs",
        "POST",
        { type: "scan", library_id: library.library_id, mode, root_id: selectedRoot?.root_id },
        randomUUID(),
      );
      notify("已提交「" + library.name + "」的扫描任务", "success");
      roots.reload();
      showJob(job.job_id);
    } catch (e) {
      notify(describeError(e), "error");
      roots.reload();
    } finally {
      setBusy("");
    }
  }
  const mainAction = roots.loading && !roots.data ? (
    <span className="scan-placeholder" aria-hidden="true" />
  ) : job ? (
    <GlassButton variant="tinted" onClick={() => showJob(job)}>
      查看扫描进度
      <ChevronRight size={16} />
    </GlassButton>
  ) : !!bound.length ? (
    <GlassButton
      variant="tinted"
      onClick={scan}
      loading={busy === "scan"}
      disabled={!!busy || roots.loading || !!roots.error || !!missingRoot}
    >
      <FolderSync size={16} />
      {mode === "full" ? "全量扫描" : "开始扫描"}
    </GlassButton>
  ) : canEdit ? (
    <GlassButton variant="tinted" onClick={() => setPicker("existing")}>
      <FolderPlus size={16} />
      绑定目录
    </GlassButton>
  ) : !library && isAdmin ? (
    <GlassButton variant="tinted" onClick={() => setPicker("new")}>
      <FolderPlus size={16} />
      新建书库
    </GlassButton>
  ) : null;
  const footer = (
    <div className="scan-actions">
      {!!library && (
        <GlassButton
          variant="subtle"
          disabled={!!busy}
          onClick={() => {
            setSavedMessage("");
            setSettings(true);
          }}
        >
          <Settings2 size={16} />
          扫描设置
        </GlassButton>
      )}
      {mainAction}
    </div>
  );
  const body = (
    <div className="space-y-4">
      {library ? (
        <>
          <div className="scan-target">
            {options.length > 1 ? (
              <div className="scan-select">
                <GlassSelect
                  aria-label="目标书库"
                  title={library.name}
                  value={library.library_id}
                  disabled={!!busy}
                  onChange={(e) => selectLibrary(e.target.value)}
                >
                  {options.map((l) => (
                    <option key={l.library_id} value={l.library_id}>
                      {l.name}
                      {l.root_count === 0 ? " · 未绑定" : ""}
                    </option>
                  ))}
                </GlassSelect>
              </div>
            ) : (
              <h2 className="flex min-w-0 flex-1 items-center gap-2 font-semibold">
                <FolderOpen size={19} className="shrink-0 text-[var(--accent)]" />
                {library.name}
              </h2>
            )}
            {canEdit && !!bound.length && (
              <GlassButton
                size="sm"
                aria-label="绑定目录"
                title="绑定目录"
                onClick={() => setPicker("existing")}
              >
                <FolderPlus size={17} />
                <span>绑定目录</span>
              </GlassButton>
            )}
            <RefreshButton
              failed={!!roots.error}
              size="icon"
              aria-label="刷新目录"
              variant="ghost"
              loading={roots.loading}
              onClick={roots.reload}
            />
          </div>
          {savedMessage && (
            <p role="status" className="flex items-center gap-2 text-sm text-[var(--ink-secondary)]">
              <CheckCircle2 size={16} className="shrink-0 text-[var(--accent)]" aria-hidden="true" />
              {savedMessage}
            </p>
          )}
          {missingRoot && (
            <InfoCallout tone="warning">
              原目录已不在这座书库中。
              <button type="button" className="underline" onClick={() => setRootId("")}>
                重新选择范围
              </button>
            </InfoCallout>
          )}
          {roots.error && <LoadError message={roots.error} retry={roots.reload} />}
          {roots.loading && !roots.data && <DirectoryLoading />}
          {roots.data && !bound.length && (
            <div className="scan-empty">
              <FolderPlus size={27} strokeWidth={1.6} className="text-[var(--accent)]" />
              <div>
                <h3 className="font-semibold">还没有绑定目录</h3>
                <p>
                  {canEdit
                    ? "先把音频放到服务器的媒体目录，再选择要入库的文件夹。"
                    : isAdmin
                      ? "请先配置可读取的服务器媒体根目录 AB_SCAN_BASE_DIR。"
                      : "请联系站点管理员为这座书库绑定目录。"}
                </p>
              </div>
            </div>
          )}
          {!!bound.length && (
            <div className="scan-locations">
              {bound.length > 1 && (
                <GlassSelect
                  label="扫描范围"
                  value={rootId}
                  disabled={!!busy}
                  onChange={(event) => setRootId(event.target.value)}
                >
                  <option value="">全部 {bound.length} 个绑定目录</option>
                  {bound.map((root) => (
                    <option key={root.root_id} value={root.root_id}>
                      {rootLabel(root, bound)}
                    </option>
                  ))}
                </GlassSelect>
              )}
              {shown.map((root) => (
                <section
                  className="bound-root"
                  key={root.root_id}
                  data-selected={!rootId || root.root_id === rootId || undefined}
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <FolderOpen size={16} className="text-[var(--accent)]" />
                    <span className="root-label text-sm font-semibold">入库目录</span>
                    {root.availability === "offline" ? (
                      <GlassBadge tone="danger">离线</GlassBadge>
                    ) : root.coverage === "interrupted" ? (
                      <GlassBadge tone="warning">上次扫描中断</GlassBadge>
                    ) : (
                      <GlassBadge tone="success">
                        <CheckCircle2 size={13} />
                        {root.availability === "online" ? "在线" : "已绑定"}
                      </GlassBadge>
                    )}
                    <div className="ml-auto flex items-center gap-1">
                      {isAdmin && (
                        <CopyButton
                          size="icon"
                          variant="ghost"
                          title="复制路径"
                          aria-label={"复制目录路径 " + root.path}
                          value={root.path}
                          confirmation="已复制目录路径"
                          fallback="无法自动复制，请长按路径手动选择"
                        />
                      )}
                      {canEdit && root.item_count === 0 && (
                        <GlassButton
                          size="icon"
                          variant="ghost"
                          title="解除绑定"
                          aria-label={"解除目录绑定 " + root.path}
                          onClick={() => setDetach(root)}
                        >
                          <Link2Off size={16} />
                        </GlassButton>
                      )}
                    </div>
                  </div>
                  <DirectoryPath path={root.path} />
                  <PendingScan root={root} automatic={roots.data?.automatic} />
                  <p className="mt-1 text-[.78rem] leading-relaxed text-[var(--ink-muted)]">
                    {timeFor(root, !!job && bound.length === 1)} ·{" "}
                    <span className="inline-block">{root.item_count.toLocaleString("zh-CN")} 条入库记录</span>
                  </p>
                </section>
              ))}
            </div>
          )}
        </>
      ) : (
        <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
          {isAdmin ? "新建书库并绑定服务器目录后，即可扫描入库。" : "当前账号没有管理书库目录的权限。"}
        </p>
      )}
      {isAdmin && !close && <ScanAutomationButton active={roots.data?.automatic} onSaved={roots.reload} />}
      {picker && (
        <DirectoryPicker
          library={picker === "existing" ? library : undefined}
          close={() => setPicker(undefined)}
          complete={boundDirectory}
        />
      )}
      {detach && (
        <GlassModal
          open
          title="解除目录绑定"
          onClose={() => !busy && setDetach(undefined)}
          size="sm"
          footer={
            <>
              <GlassButton disabled={!!busy} onClick={() => setDetach(undefined)}>
                取消
              </GlassButton>
              <GlassButton variant="danger" loading={busy === "detach"} onClick={unbind}>
                确认解绑
              </GlassButton>
            </>
          }
        >
          <p className="text-sm leading-relaxed">
            「{library.name}」将不再扫描 {detach.path}。此操作不会删除服务器上的原文件。
          </p>
        </GlassModal>
      )}
      {settings && library && (
        <ScanPolicyDialog
          key={library.library_id}
          library={library}
          mode={mode}
          close={() => setSettings(false)}
          onSaved={(nextMode, recognitionChanged, policy) => {
            if (policy) onSaved(library.library_id, policy);
            setSavedMessage(recognitionChanged ? "识别规则已保存，下次扫描时生效" : "扫描设置已保存");
            setMode(nextMode);
            setSettings(false);
          }}
        />
      )}
    </div>
  );
  return close ? (
    <GlassModal open onClose={() => !busy && close()} title="扫描入库" footer={footer}>
      {body}
    </GlassModal>
  ) : (
    <GlassCard className="scan-settings">
      {body}
      {footer}
      {isAdmin && library && (
        <button className="create-library" type="button" onClick={() => setPicker("new")}>
          <FolderPlus size={15} />
          新建书库并绑定目录
        </button>
      )}
    </GlassCard>
  );
}
