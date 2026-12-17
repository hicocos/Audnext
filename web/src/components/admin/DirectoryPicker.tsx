import { TrailPager } from "@/components/Pager";
import { useState } from "react";
import { ArrowUp, ChevronRight, Folder, FolderOpen, FolderPlus, HardDrive, Link2 } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import type { OpLibrary, ScanDirectory } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, GlassSwitch, InfoCallout } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

export interface Binding {
  library_id: string;
  root_id: string;
  path: string;
  created_library: boolean;
}

const childPath = (parent: string, child: string) => (parent ? parent + "/" + child : child);

export function DirectoryPicker({
  library,
  close,
  complete,
}: {
  library?: OpLibrary;
  close: () => void;
  complete: (binding: Binding) => void;
}) {
  const { accountRequest, refreshLibraries, refreshProfile } = useApp();
  const { notify } = useToast();
  const [share, setShare] = useState(true);
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const [manual, setManual] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState<ScanDirectory>();
  const [cursors, setCursors] = useState<string[]>([]);
  const cursor = cursors.at(-1);
  const query = new URLSearchParams({ path });
  if (cursor) query.set("cursor", cursor);
  const result = useAccountData<ScanDirectory>("/admin/scan-directories?" + query);
  const current = result.data;
  const target = library?.name || name.trim();
  function visit(value: string) {
    setError("");
    setManual(value);
    setCursors([]);
    if (value === path && !cursor) result.reload();
    else setPath(value);
  }
  async function bind() {
    if (!confirm || !target || busy) return;
    setBusy(true);
    setError("");
    try {
      const data = await accountRequest<Binding>("/admin/scan-roots", "POST", {
        ...(library ? { library_id: library.library_id } : { name: name.trim(), default_group_access: share }),
        path: confirm.path,
        pin: confirm.pin,
      });
      notify("目录已绑定到「" + target + "」", "success");
      if (data.created_library) {
        void refreshLibraries();
        void refreshProfile();
      }
      complete(data);
    } catch (e) {
      setError(describeError(e));
      setConfirm(undefined);
      result.reload();
    } finally {
      setBusy(false);
    }
  }
  return (
    <GlassModal
      open
      size="md"
      title={library ? "绑定目录" : "新建书库"}
      subtitle={library?.name}
      onClose={() => !busy && close()}
      footer={
        <>
          <GlassButton onClick={close} disabled={busy}>
            取消
          </GlassButton>
          <GlassButton
            variant="tinted"
            onClick={() => setConfirm(current)}
            disabled={busy || !target || !current || !!current.overlap || !!result.error || result.loading}
          >
            <Link2 size={16} />
            绑定当前目录
          </GlassButton>
        </>
      }
    >
      <div className="space-y-4">
        {!library && (
          <GlassInput
            label="书库名称"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="例如 历史与人文"
            maxLength={256}
            autoComplete="off"
          />
        )}
        {!library && (
          <GlassSwitch label="允许默认角色组浏览和收听" checked={share} onChange={setShare} disabled={busy} />
        )}
        <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
          请选择服务器上的音频目录。扫描会包含其下的子目录。
        </p>
        <div className="browser-path">
          <HardDrive size={19} className="shrink-0" />
          <div className="min-w-0 flex-1">
            <span className="block text-xs text-[var(--ink-muted)]">当前目录</span>
            <strong className="mt-1 block select-text break-all text-sm font-medium">
              {current?.absolute_path || path || "媒体根目录"}
            </strong>
          </div>
          {!!path && (
            <GlassButton
              size="icon"
              variant="ghost"
              title="上级目录"
              aria-label="上级目录"
              onClick={() => visit(path.split("/").slice(0, -1).join("/"))}
            >
              <ArrowUp size={18} />
            </GlassButton>
          )}
        </div>
        {error && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {error}
          </p>
        )}
        {result.loading && !current && (
          <p role="status" className="text-sm">
            正在读取目录…
          </p>
        )}
        {result.error && (
          <LoadError message={result.error} retry={() => visit(path)} />
        )}
        {current && (
          <>
            {current.overlap && (
              <p className="text-[.8125rem] leading-relaxed text-[var(--warning)]">
                与「{current.overlap}」的入库范围重叠。
                {current.truncated || cursor || current.items.some((child) => !child.overlap)
                  ? "请打开下方未绑定的子目录。"
                  : "请另选独立目录。"}
              </p>
            )}
            <div className="folder-browser glass-scroll" key={cursor ?? ""}>
              {current.items.map((item) => (
                <button type="button" key={item.name} onClick={() => visit(childPath(path, item.name))}>
                  <Folder size={20} className="shrink-0 text-[var(--accent)]" />
                  <span className="min-w-0 flex-1 break-all font-medium">{item.name}</span>
                  {item.overlap && <span className="shrink-0 text-xs text-[var(--ink-muted)]">范围重叠</span>}
                  <ChevronRight className="shrink-0 text-[var(--ink-muted)]" size={16} />
                </button>
              ))}
              {!current.items.length && (
                <div className="grid justify-items-center gap-2 p-4 text-sm text-[var(--ink-muted)]">
                  <FolderOpen size={24} />
                  {current.audio_files ? "没有更深的子目录" : "没有子目录或可识别的音频"}
                </div>
              )}
            </div>
            <p className="text-xs leading-relaxed text-[var(--ink-muted)]">
              {cursor || current.truncated ? "本页" : "本层"} {current.items.length} 个子目录 · 本层共{" "}
              {current.audio_files} 个音频文件
              {current.truncated && !current.next_cursor && " · 仅展示部分目录，可直接输入相对路径"}
            </p>
            <TrailPager
              label="目录分页"
              trail={cursors}
              setTrail={setCursors}
              busy={busy || result.loading}
              next={current.next_cursor}
              total={current.total_pages}
            />
          </>
        )}
        <details>
          <summary className="min-h-10 cursor-pointer py-2 text-sm font-medium text-[var(--accent)]">
            按相对路径定位
          </summary>
          <form
            className="mt-1 flex flex-wrap items-end gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              visit(manual.replace(/\/+$/, ""));
            }}
          >
            <div className="min-w-0 flex-[1_1_10rem]">
              <GlassInput
                placeholder="例如 人文/传记"
                aria-label="相对路径"
                autoCapitalize="none"
                spellCheck={false}
                value={manual}
                maxLength={2048}
                onChange={(e) => setManual(e.target.value)}
              />
            </div>
            <GlassButton type="submit">打开</GlassButton>
          </form>
        </details>
      </div>
      {confirm && (
        <GlassModal
          open
          title="确认目录范围"
          onClose={() => !busy && setConfirm(undefined)}
          size="sm"
          footer={
            <>
              <GlassButton onClick={() => setConfirm(undefined)} disabled={busy}>
                返回选择
              </GlassButton>
              <GlassButton variant="tinted" loading={busy} onClick={bind}>
                <FolderPlus size={16} />
                {library ? "确认绑定" : "创建并绑定"}
              </GlassButton>
            </>
          }
        >
          <div className="space-y-4 text-sm leading-relaxed">
            <p>
              {library ? "目标书库" : "新建书库"} · <strong>{target}</strong>
            </p>
            {!library && <p>{share ? "默认角色组可浏览和收听" : "仅创建者可访问"}</p>}
            <p className="select-text break-all rounded-xl bg-[var(--glass-bg-subtle)] p-3">
              {confirm.absolute_path}
            </p>
            <InfoCallout tone="warning">
              绑定后，后台会定期扫描此目录和子目录。
              {library?.review_new_items ? "新书需审核后发布。" : "新书默认自动发布。"}
              关联书目后不能直接解绑。
            </InfoCallout>
          </div>
        </GlassModal>
      )}
    </GlassModal>
  );
}
