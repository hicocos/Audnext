import { RemoveRecords } from "@/components/RemoveRecords";
import { DownloadButton } from "@/components/book/DownloadButton";
import { ReaderAppLinks } from "@/components/book/ReaderAppLinks";
import { useEffect, useState } from "react";
import { Link } from "react-router";
import { ArrowRight, Download, FileJson } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { exportDrafts, legacyProgress } from "@/lib/legacy";
import {
  downloadRecords,
  forgetDownload,
  rememberDownload,
  type DownloadRecord,
} from "@/lib/downloadRecords";
import { attachments } from "@/lib/downloads";
import { describeError } from "@/lib/api";
import { formatFullDateTime } from "@/lib/format";
import { GlassButton, GlassCard, GlassModal } from "@/components/glass";
import { EmptyState } from "@/components/ReaderState";

export function DownloadsPage() {
  const { identity, profile, accountRequest, site } = useApp();
  const { notify } = useToast();
  const [items, setItems] = useState(() => (identity ? downloadRecords(identity) : []));
  const [downloading, setDownloading] = useState<DownloadRecord>();
  const [confirm, setConfirm] = useState(false);
  const [releasing, setReleasing] = useState<DownloadRecord>();
  const [pending, setPending] = useState(false);
  const [released, setReleased] = useState<string[]>([]);
  useEffect(() => {
    // Removing the download action aborts its request before its completion callback.
    if (site?.web_download === false) setDownloading(undefined);
  }, [site?.web_download]);
  const release = async () => {
    if (!releasing || pending || downloading) return;
    setPending(true);
    try {
      await accountRequest("/me/downloads/" + releasing.version, "DELETE");
      setReleased((prev) => [...prev, releasing.version]);
      setReleasing(undefined);
      notify("本设备的下载名额已释放", "success");
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setPending(false);
    }
  };
  const drafts = identity ? legacyProgress(identity) : [];
  return (
    <div className="mx-auto max-w-3xl space-y-6">
      <div>
        <div className="flex items-center justify-between gap-2">
          <h1 className="page-heading">下载记录</h1>
          {!!items.length && (
            <GlassButton size="sm" variant="ghost" disabled={!!downloading} onClick={() => setConfirm(true)}>
              清空记录
            </GlassButton>
          )}
        </div>
        <p className="mt-2 text-sm leading-relaxed text-[var(--ink-muted)]">
          {site?.web_download === false
            ? "本站未开放网页音频下载。"
            : profile?.limits && <>同时可下载 {profile.limits.download_limit} 项。</>}
          此标签页保留最近 30 条记录，已保存的文件请在浏览器下载列表中查看。
        </p>
        {site?.web_download === false && !site.maintenance && site.media_notice && (
          <div className="mt-3 flex items-center gap-2 flex-wrap">
            <ReaderAppLinks notice={site.media_notice} />
          </div>
        )}
      </div>
      {!items.length ? (
        <EmptyState title="暂无下载记录" icon={<Download size={22} />}>
          {site?.web_download !== false && <p>有下载权限的书目可在详情页选择音轨下载。</p>}
          <Link to="/reader/catalog" className="glass-button button-subtle button-md">
            浏览书架
            <ArrowRight size={15} />
          </Link>
        </EmptyState>
      ) : (
        <GlassCard>
          <ul className="divide-y divide-[var(--glass-border-subtle)]">
            {items.map((row, index) => (
              <li
                key={row.version + row.index}
                className="flex flex-wrap items-center justify-between gap-3 py-4 first:pt-0 last:pb-0"
              >
                <Link
                  to={"/reader/book/" + row.item_id}
                  className="min-w-40 flex-1 hover:text-[var(--accent)]"
                >
                  <h2 className="line-clamp-2 font-semibold">{row.title}</h2>
                  <p className="mt-1 text-[.8125rem] text-[var(--ink-muted)]">
                    第 {row.index + 1} 轨 · {formatFullDateTime(new Date(row.time).toISOString())}
                  </p>
                </Link>
                <div className="flex flex-wrap items-center gap-2">
                  {index === items.findIndex((item) => item.version === row.version) &&
                    !released.includes(row.version) && (
                      <GlassButton
                        variant="ghost"
                        size="sm"
                        disabled={!!downloading}
                        onClick={() => setReleasing(row)}
                      >
                        释放下载名额
                      </GlassButton>
                    )}
                  {site?.web_download !== false && (
                    <DownloadButton
                      entry={row}
                      again
                      disabled={!site || site.maintenance || !!downloading}
                      source={async (signal) => {
                        const manifest = await accountRequest<unknown>(
                          "/items/" + row.item_id + "/media-versions/" + row.version + "/download",
                          "GET",
                          undefined,
                          undefined,
                          signal,
                        );
                        const file = attachments(manifest, row.item_id, row.version)[row.index];
                        if (!file) throw new Error("该音轨已更新，请打开书目重新选择");
                        return file;
                      }}
                      onBusy={(active) => setDownloading(active ? row : undefined)}
                      onDone={() => {
                        setReleased((prev) => prev.filter((version) => version !== row.version));
                        if (identity) setItems(downloadRecords(identity));
                      }}
                    />
                  )}
                  {identity && (
                    <RemoveRecords
                      title="删除下载记录"
                      label={"删除下载记录 《" + row.title + "》第 " + (row.index + 1) + " 轨"}
                      disabled={!!downloading || pending}
                      remove={() => {
                        setItems(forgetDownload(identity, row));
                      }}
                    >
                      从当前标签页删除《{row.title}》第 {row.index + 1} 轨的请求记录？
                      文件仍保存在设备上，已占用的下载名额会按原计划释放。
                    </RemoveRecords>
                  )}
                </div>
              </li>
            ))}
          </ul>
        </GlassCard>
      )}
      {drafts.length > 0 && (
        <GlassCard material="subtle" className="flex flex-wrap items-center justify-between gap-4">
          <div className="min-w-40 flex-1">
            <h2 className="font-semibold">本设备的进度草稿</h2>
            <p className="mt-1 text-sm text-[var(--ink-secondary)]">
              有 {drafts.length} 条本地记录，可导出为 JSON 存档。
            </p>
          </div>
          <GlassButton
            onClick={() => {
              if (identity) exportDrafts(legacyProgress(identity));
            }}
          >
            <FileJson size={16} />
            导出草稿
          </GlassButton>
        </GlassCard>
      )}
      <GlassModal
        open={!!releasing}
        onClose={() => !pending && setReleasing(undefined)}
        title="释放下载名额"
        size="sm"
        footer={
          <>
            <GlassButton disabled={pending} onClick={() => setReleasing(undefined)}>
              取消
            </GlassButton>
            <GlassButton variant="tinted" loading={pending} onClick={release}>
              确认释放
            </GlassButton>
          </>
        }
      >
        <p className="text-sm leading-relaxed">
          请确认本设备上《{releasing?.title}
          》此版本的所有音轨都已下载完毕。释放名额会保留已下载的文件，之后重新下载时会再次申请名额。
        </p>
      </GlassModal>
      <GlassModal
        open={confirm}
        onClose={() => setConfirm(false)}
        title="清空下载记录"
        size="sm"
        footer={
          <>
            <GlassButton onClick={() => setConfirm(false)}>取消</GlassButton>
            <GlassButton
              variant="danger"
              onClick={() => {
                if (identity) rememberDownload(identity);
                setItems([]);
                setConfirm(false);
              }}
            >
              清空
            </GlassButton>
          </>
        }
      >
        <p>这只会移除当前标签页里的请求记录，已下载的文件会保留。</p>
      </GlassModal>
    </div>
  );
}
