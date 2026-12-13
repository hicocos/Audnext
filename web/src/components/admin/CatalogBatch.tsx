import { useState } from "react";
import { useNavigate } from "react-router";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { parseValues, validateMetadata } from "@/lib/metadata";
import { formatFullDateTime } from "@/lib/format";
import type { Job, OpItem } from "@/lib/types";
import { GlassButton, GlassModal, GlassTextarea, InfoCallout } from "@/components/glass";

interface Preview {
  preview_id: string;
  expires_at: string;
  count: number;
  snapshot: {
    targets: { title: string; item_id: string; revision: number }[];
    tags: string[];
  };
}

export function CatalogBatch({
  items,
  library,
  filter,
  close,
}: {
  items: OpItem[];
  library: string;
  filter: string;
  close: () => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const navigate = useNavigate();
  const [input, setInput] = useState("");
  const [preview, setPreview] = useState<Preview>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  async function prepare(event: React.FormEvent) {
    event.preventDefault();
    if (loading) return;
    const tags = parseValues(input, /[、,，\r\n]/);
    const invalid = validateMetadata({ tags });
    if (invalid) {
      setError(invalid);
      return;
    }
    setLoading(true);
    setError("");
    try {
      const result = await accountRequest<Preview>("/operations/batches", "POST", {
        library_id: library,
        filter,
        tags,
        selected: items.map(({ item_id, revision }) => ({ item_id, revision })),
      });
      setPreview(result);
    } catch (e) {
      setError(
        e instanceof ApiError && e.reason === "admin_batch" && e.limit
          ? "你的账号每批最多可处理 " + e.limit + " 本，请减少选择。"
          : describeError(e),
      );
    } finally {
      setLoading(false);
    }
  }
  async function confirm() {
    if (!preview || loading) return;
    if (Date.parse(preview.expires_at) < Date.now()) {
      setPreview(undefined);
      setError("预览已到期，请重新生成。");
      return;
    }
    setLoading(true);
    setError("");
    try {
      const job = await accountRequest<Job>("/operations/batches/" + preview.preview_id + "/submit", "POST");
      notify("标签任务已提交", "success");
      navigate("/admin/jobs?job=" + job.job_id);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setLoading(false);
    }
  }

  return (
    <GlassModal
      open
      onClose={() => !loading && close()}
      title={"批量替换标签 · " + items.length + " 本"}
      footer={
        preview ? (
          <>
            <GlassButton
              disabled={loading}
              onClick={() => {
                setPreview(undefined);
                setError("");
              }}
            >
              返回修改
            </GlassButton>
            <GlassButton
              variant={preview.snapshot.tags.length ? "tinted" : "danger"}
              loading={loading}
              onClick={confirm}
            >
              {preview.snapshot.tags.length ? "确认替换标签" : "确认清空标签"}
            </GlassButton>
          </>
        ) : undefined
      }
    >
      <div className="space-y-4">
        {!preview ? (
          <form onSubmit={prepare} className="space-y-4">
            <GlassTextarea
              label="新标签"
              placeholder="用顿号、逗号或换行分隔"
              hint="新标签将替换所选书目的原有标签。留空会清空所有标签。"
              value={input}
              disabled={loading}
              onChange={(event) => setInput(event.target.value)}
            />
            <GlassButton type="submit" variant="tinted" loading={loading}>
              预览变更
            </GlassButton>
          </form>
        ) : (
          <>
            <InfoCallout
              tone={preview.snapshot.tags.length ? "info" : "warning"}
              title={preview.snapshot.tags.length ? "将替换为以下标签" : "将清空以下书目的全部标签"}
            >
              {preview.snapshot.tags.join("、")}
            </InfoCallout>
            <p className="text-sm">
              共 {preview.count} 本，预览将于 {formatFullDateTime(preview.expires_at)} 到期。
            </p>
            <ul className="divide-y divide-[var(--glass-border-subtle)] text-sm">
              {preview.snapshot.targets.map((t) => (
                <li key={t.item_id} className="flex items-center justify-between gap-3 py-2">
                  {t.title}
                  <span className="shrink-0 text-xs text-[var(--ink-muted)]">版本 {t.revision}</span>
                </li>
              ))}
            </ul>
          </>
        )}
        {error && <InfoCallout tone="warning">{error}</InfoCallout>}
      </div>
    </GlassModal>
  );
}
