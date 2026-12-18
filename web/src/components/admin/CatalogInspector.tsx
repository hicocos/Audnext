import { randomUUID } from "@/lib/browser";
import { Diagnostic } from "@/components/admin/Diagnostic";
import { useId, useState } from "react";
import {
  AudioLines,
  BookOpen,
  ChevronDown,
  Info,
  Eye,
  EyeOff,
  FolderSync,
  Lock,
  RotateCcw,
  Save,
  Trash2,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { formatFullDateTime } from "@/lib/format";
import { buildOverrides, descriptionHint, validateMetadata, type FieldDraft } from "@/lib/metadata";
import { fieldLabels, fieldText, itemHealth, statusLabels } from "@/lib/op-items";
import type { Job, OpItem } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassInput,
  GlassModal,
  GlassSelect,
  GlassTextarea,
  InfoCallout,
  StatusDot,
} from "@/components/glass";

const sources: Record<string, string> = {
  directory: "目录结构",
  filename: "音频文件名",
  audio_tag: "音频标签",
  nfo: "NFO 文件",
  opf: "OPF 文件",
  reader_txt: "reader.txt",
  desc_txt: "desc.txt",
  abs_metadata: "metadata.json",
  "abs-2.38.0": "Audiobookshelf 导入",
  sidecar: "book.json",
  provider: "外部来源",
  manual: "人工编辑",
};
type Action = "publish" | "hide" | "remove" | "restore";

export function CatalogInspector({
  book,
  library,
  close,
  refresh,
  refreshing,
  onJob,
  refreshError,
  compact = false,
}: {
  book: OpItem;
  library: string;
  close: () => void;
  refresh: (publication?: string) => void;
  refreshing: boolean;
  onJob: (id: string) => void;
  refreshError?: string;
  compact?: boolean;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const fieldsId = useId();
  const [fieldsOpen, setFieldsOpen] = useState(!compact);
  const [profile, setProfile] = useState("");
  const [pending, setPending] = useState("");
  const [confirm, setConfirm] = useState<"remove" | "close" | null>(null);
  const [drafts, setDrafts] = useState<Record<string, FieldDraft>>({});
  const saving = !!pending || refreshing || !!refreshError;
  const dirty = Object.values(drafts).some((draft) => draft.action !== "keep");
  const canRestore = book.status === "removed" || book.status === "hidden";
  const requestClose = () => {
    if (pending) return;
    if (dirty) setConfirm("close");
    else close();
  };

  async function save(operation: string, handler: () => Promise<void>) {
    if (saving) return;
    setPending(operation);
    try {
      await handler();
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setPending("");
      setConfirm(null);
    }
  }
  function publication(action: Action) {
    return save(action, async () => {
      const updated = await accountRequest<{ publication: string }>(
        "/items/" + book.item_id + "/publication",
        "PUT",
        {
          action,
          revision: book.revision,
        },
      );
      notify(
        action === "restore" && book.status === "removed"
          ? "已恢复为草稿，审核发布后读者才可见"
          : "发布状态已更新",
        "success",
      );
      refresh(updated.publication);
    });
  }
  function retry() {
    return save("retry", async () => {
      const job = await accountRequest<Job>(
        "/operations/items/" + book.item_id + "/retry",
        "POST",
        undefined,
        randomUUID(),
      );
      notify("媒体复查任务已提交", "success");
      onJob(job.job_id);
    });
  }
  function prebuild() {
    return save("prebuild", async () => {
      const job = await accountRequest<Job>(
        "/jobs",
        "POST",
        { type: "prebuild", item_id: book.item_id, media_version_id: book.media_version_id, profile },
        randomUUID(),
      );
      notify("媒体预生成任务已提交", "success");
      setProfile("");
      onJob(job.job_id);
    });
  }
  function metadata(event: React.FormEvent) {
    event.preventDefault();
    if (!dirty) return;
    const patch = buildOverrides(drafts);
    const invalid = validateMetadata(patch.fields);
    if (invalid) {
      notify(invalid, "error");
      return;
    }
    return save("fields", async () => {
      await accountRequest(
        "/items/" + book.item_id + "/metadata",
        "PATCH",
        { expected_revision: book.revision, ...patch },
        randomUUID(),
      );
      notify("书目信息已更新", "success");
      setDrafts({});
      refresh();
    });
  }

  return (
    <GlassModal
      open
      onClose={requestClose}
      title={compact ? "管理此书目" : book.title}
      subtitle={compact ? book.title + " · " + library : library + " · 版本 " + book.revision}
      size={compact ? "md" : "lg"}
      footer={
        book.can_edit &&
        dirty && (
          <>
            <GlassButton disabled={!!pending} onClick={() => setDrafts({})}>
              撤销修改
            </GlassButton>
            <GlassButton
              type="submit"
              form={fieldsId}
              variant="tinted"
              disabled={saving}
              loading={pending === "fields"}
            >
              <Save size={16} />
              保存书目信息
            </GlassButton>
          </>
        )
      }
    >
      <div className="space-y-4">
        {refreshError && (
          <InfoCallout tone="warning">
            {refreshError}{" "}
            <button type="button" className="underline" onClick={() => refresh()}>
              重新加载
            </button>
          </InfoCallout>
        )}
        <dl className="grid grid-cols-2 gap-3 rounded-2xl bg-[var(--glass-bg-subtle)] px-4 py-3 text-sm">
          <div>
            <dt className="text-xs text-[var(--ink-muted)]">发布状态</dt>
            <dd className="mt-1 flex items-center gap-2 font-semibold">
              <StatusDot tone={book.status === "published" ? "success" : "neutral"} />
              {statusLabels[book.status] || book.status}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-[var(--ink-muted)]">媒体状态</dt>
            <dd className="mt-1 flex items-center gap-2 font-semibold">
              <AudioLines size={16} className="shrink-0 text-[var(--accent)]" />
              {itemHealth(book)}
            </dd>
          </div>
        </dl>
        {(book.playback_fault || book.error_code) && (
          <InfoCallout tone="warning" title="媒体诊断">
            <Diagnostic code={book.playback_fault?.error_code || book.error_code} />
            {book.playback_fault && (
              <p>
                {formatFullDateTime(book.playback_fault.observed_at)}{" "}
                {book.playback_fault.request_id && " · 请求 " + book.playback_fault.request_id}
              </p>
            )}
          </InfoCallout>
        )}
        {(book.can_publish || (book.can_manage && (book.scan_state || book.media_version_id))) && (
          <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,8.6rem),1fr))] gap-2">
            {book.can_publish && book.status === "ready" && (
              <GlassButton
                variant="tinted"
                loading={pending === "publish"}
                disabled={saving || dirty}
                onClick={() => publication("publish")}
              >
                <Eye size={16} />
                批准并发布
              </GlassButton>
            )}
            {book.can_publish && book.status === "published" && (
              <GlassButton
                loading={pending === "hide"}
                disabled={saving || dirty}
                onClick={() => publication("hide")}
              >
                <EyeOff size={16} />
                隐藏书目
              </GlassButton>
            )}
            {book.can_publish && canRestore && (
              <GlassButton
                variant="tinted"
                loading={pending === "restore"}
                disabled={saving || dirty}
                onClick={() => publication("restore")}
              >
                <RotateCcw size={16} />
                {book.status === "removed" ? "恢复为草稿" : "恢复发布"}
              </GlassButton>
            )}
            {book.can_manage &&
              book.media_version_id &&
              book.has_audio === true &&
              book.health === "available" && (
                <GlassButton disabled={saving || dirty} onClick={() => setProfile("aac-hls")}>
                  <AudioLines size={16} />
                  预生成音频
                </GlassButton>
              )}
            {book.can_manage && book.scan_state && (
              <GlassButton loading={pending === "retry"} disabled={saving || dirty} onClick={retry}>
                <FolderSync size={16} />
                重新核验媒体
              </GlassButton>
            )}
            {book.can_publish && book.status !== "removed" && (
              <GlassButton variant="danger" disabled={saving || dirty} onClick={() => setConfirm("remove")}>
                <Trash2 size={16} />
                移出书库
              </GlassButton>
            )}
            {dirty && (
              <p className="col-span-full text-xs text-[var(--ink-muted)]">
                请先保存修改，再调整发布状态或重新核验媒体。
              </p>
            )}
          </div>
        )}
        <div className="divide-y divide-[var(--glass-border-subtle)] border-t border-[var(--glass-border-subtle)]">
          <details className="group">
            <summary className="flex min-h-12 cursor-pointer list-none items-center gap-2.5 py-2 text-sm font-medium [&::-webkit-details-marker]:hidden">
              <Info size={17} className="shrink-0 text-[var(--accent)]" />
              来源与媒体信息
              <ChevronDown
                size={16}
                className="ml-auto shrink-0 text-[var(--ink-muted)] group-open:rotate-180"
              />
            </summary>
            <div className="select-text space-y-1.5 break-all pb-4 text-xs leading-relaxed text-[var(--ink-secondary)]">
              <p>来源 · {statusLabels[book.source_reachability] || book.source_reachability}</p>
              <p>扫描 · {statusLabels[book.scan_coverage] || book.scan_coverage}</p>
              <p>书目 ID · {book.item_id}</p>
              <p>书目版本 · {book.revision}</p>
              <p>媒体版本 · {book.media_version_id || "暂无"}</p>
              <p>
                {book.has_audio === false && book.media_verified
                  ? "当前版本仅含书目信息，尚无音轨。"
                  : book.media_verified
                    ? "媒体已核验"
                    : "暂无核验记录"}
              </p>
            </div>
          </details>
          <section>
            <h3>
              <button
                type="button"
                aria-expanded={fieldsOpen}
                aria-controls={fieldsId}
                onClick={() => setFieldsOpen(!fieldsOpen)}
                className="flex min-h-12 w-full items-center gap-2.5 py-2 text-sm font-medium"
              >
                <BookOpen size={17} className="shrink-0 text-[var(--accent)]" />
                书目信息
                {dirty && <GlassBadge tone="accent">未保存</GlassBadge>}
                <ChevronDown
                  size={16}
                  className={"ml-auto shrink-0 text-[var(--ink-muted)]" + (fieldsOpen ? " rotate-180" : "")}
                />
              </button>
            </h3>
            <form hidden={!fieldsOpen} id={fieldsId} onSubmit={metadata} className="space-y-4">
              {book.can_edit && (
                <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
                  编辑后将锁定该字段，扫描时保留人工修改。解锁可恢复来源值。多个作者、标签等请每行填写一项。
                </p>
              )}
              {Object.entries(fieldLabels).map(([key, label]) => {
                const locked = Object.hasOwn(book.overrides, key);
                const origin = fieldText(book.base_fields?.[key]) || "空";
                const source = sources[book.base_sources?.[key]] || "原始值";
                const active = fieldText(book.fields[key], "\n");
                const draft = drafts[key] || { value: active, action: "keep" };
                const setDraft = (value: string, action: FieldDraft["action"]) =>
                  setDrafts((current) => ({ ...current, [key]: { value, action } }));
                const field = {
                  "aria-label": label,
                  disabled: saving || draft.action === "clear",
                  value: draft.action === "clear" ? fieldText(book.base_fields?.[key], "\n") : draft.value,
                  onChange: (event: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) =>
                    setDraft(event.target.value, "lock"),
                };
                return (
                  <div key={key} className="space-y-2 border-t border-[var(--glass-border-subtle)] pt-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-sm font-semibold">{label}</span>
                        {locked && (
                          <GlassBadge tone="accent">
                            <Lock size={12} />
                            人工锁定
                          </GlassBadge>
                        )}
                      </div>
                      {book.can_edit && (
                        <GlassSelect
                          aria-label={label + " 操作"}
                          value={draft.action}
                          disabled={saving}
                          onChange={(event) => {
                            const action = event.target.value as FieldDraft["action"];
                            setDraft(action === "keep" ? active : draft.value, action);
                          }}
                        >
                          <option value="keep">保持原值</option>
                          <option value="lock">保存并锁定</option>
                          {locked && <option value="clear">解锁并恢复来源</option>}
                        </GlassSelect>
                      )}
                    </div>
                    {book.can_edit ? (
                      key === "title" ? (
                        <GlassInput {...field} maxLength={512} />
                      ) : (
                        <GlassTextarea
                          {...field}
                          hint={key === "description" ? descriptionHint : undefined}
                          rows={key === "description" ? 4 : 2}
                          maxLength={key === "description" ? 8192 : undefined}
                          className="min-h-16"
                        />
                      )
                    ) : (
                      <p className="whitespace-pre-line text-sm">{active || "暂无"}</p>
                    )}
                    {origin.length > 120 ? (
                      <details className="text-xs leading-relaxed text-[var(--ink-muted)]">
                        <summary className="cursor-pointer">查看{source}</summary>
                        <p className="mt-1 whitespace-pre-line">{origin}</p>
                      </details>
                    ) : (
                      <p className="text-xs leading-relaxed text-[var(--ink-muted)]">
                        {source} · {origin}
                      </p>
                    )}
                  </div>
                );
              })}
            </form>
          </section>
        </div>
      </div>
      <GlassModal
        open={!!profile}
        onClose={() => !saving && setProfile("")}
        size="sm"
        title="预生成音频"
        subtitle={book.title}
        footer={
          <GlassButton variant="tinted" onClick={prebuild} loading={pending === "prebuild"}>
            提交预生成任务
          </GlassButton>
        }
      >
        <div className="space-y-4">
          <GlassSelect
            label="转码格式"
            value={profile}
            onChange={(event) => setProfile(event.target.value)}
            disabled={saving}
          >
            <option value="aac-hls">AAC · HLS 起播分片</option>
            <option value="aac-mp4">AAC · MP4 音频</option>
          </GlassSelect>
          <p className="text-sm leading-6 text-[var(--ink-secondary)]">
            提前生成播放缓存可以减少首次播放的等待时间。任务会占用转码队列和磁盘空间，保留原始音频。
          </p>
        </div>
      </GlassModal>
      <GlassModal
        open={confirm !== null}
        onClose={() => !pending && setConfirm(null)}
        size="sm"
        title={confirm === "remove" ? "移出书库" : "放弃未保存的修改"}
        footer={
          <>
            <GlassButton onClick={() => setConfirm(null)} disabled={!!pending}>
              取消
            </GlassButton>
            <GlassButton
              variant="danger"
              loading={pending === "remove"}
              onClick={() => (confirm === "remove" ? publication("remove") : close())}
            >
              {confirm === "remove" ? "确认移出" : "放弃修改"}
            </GlassButton>
          </>
        }
      >
        <p className="text-sm leading-7">
          {confirm === "remove"
            ? "移出《" +
              book.title +
              "》后，读者将看不到这本书。原始音频与收听记录会保留。日后可以恢复为草稿。"
            : "关闭后将丢失本次尚未保存的内容。"}
        </p>
      </GlassModal>
    </GlassModal>
  );
}
