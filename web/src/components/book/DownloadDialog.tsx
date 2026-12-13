import { useState } from "react";
import { Link } from "react-router";
import { ArrowRight } from "lucide-react";
import { DownloadButton } from "./DownloadButton";
import { useAccountData } from "@/hooks/useAccountData";
import { formatBytes } from "@/lib/format";
import { attachments, type Attachment } from "@/lib/downloads";
import { describeError } from "@/lib/api";
import { GlassModal } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

export function DownloadDialog({
  itemId,
  version,
  title,
  onClose,
}: {
  itemId: string;
  version: string;
  title: string;
  onClose: () => void;
}) {
  const result = useAccountData<unknown>("/items/" + itemId + "/media-versions/" + version + "/download");
  const [busy, setBusy] = useState<number>();
  const [requested, setRequested] = useState(new Set<number>());
  let error = result.error;
  let files: Attachment[] = [];
  if (result.data !== undefined) {
    try {
      files = attachments(result.data, itemId, version);
    } catch (e) {
      error = describeError(e);
    }
  }
  return (
    <GlassModal
      open
      onClose={onClose}
      title="下载音轨"
      subtitle={title}
      footer={
        busy !== undefined ? (
          <span className="inline-flex h-11 items-center text-sm text-[var(--ink-muted)]">
            关闭窗口将取消当前下载
          </span>
        ) : (
          <Link to="/reader/downloads" className="text-link h-11">
            下载记录
            <ArrowRight size={16} />
          </Link>
        )
      }
    >
      {result.loading ? (
        <p role="status">正在核验下载权限…</p>
      ) : error ? (
        <LoadError message={error} retry={result.reload} />
      ) : files.length === 0 ? (
        <p>暂无可下载文件。</p>
      ) : (
        <ol className="divide-y divide-[var(--glass-border-subtle)]">
          {files.map((file, i) => (
            <li key={file.url} className="flex flex-wrap items-center justify-between gap-2 py-2.5 text-sm">
              <span>
                第 {i + 1} 轨
                {!!file.bytes && (
                  <span className="block text-xs tabular-nums text-[var(--ink-muted)]">
                    {formatBytes(file.bytes)}
                  </span>
                )}
              </span>
              <DownloadButton
                source={file}
                entry={{ item_id: itemId, version, title, index: i }}
                disabled={busy !== undefined}
                onBusy={(active) => setBusy(active ? i : undefined)}
                onDone={() => setRequested((prev) => new Set(prev).add(i))}
                again={requested.has(i)}
              />
            </li>
          ))}
        </ol>
      )}
    </GlassModal>
  );
}
