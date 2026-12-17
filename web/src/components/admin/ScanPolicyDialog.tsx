import { useState } from "react";
import { Link } from "react-router";
import { ArrowDown, ArrowUp } from "lucide-react";
import { GlassButton, GlassModal, GlassSelect, GlassSwitch, GlassTabs } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import type { MetadataSource, OpLibrary, ScanPolicy } from "@/lib/types";

// ABS runs the last handler at the highest priority. Show the winner first.
const defaults: MetadataSource[] = [
  "absMetadata", "opfFile", "txtFiles", "nfoFile", "audioMetatags", "folderStructure",
];
const sourceLabels: Record<MetadataSource, string> = {
  absMetadata: "metadata.json",
  opfFile: "OPF 文件",
  txtFiles: "reader.txt 和 desc.txt",
  nfoFile: "NFO 文件",
  audioMetatags: "内嵌音频标签",
  folderStructure: "目录结构",
};

export function ScanPolicyDialog({
  library,
  mode,
  close,
  onSaved,
}: {
  library: OpLibrary;
  mode: string;
  close: () => void;
  onSaved: (mode: string, recognitionChanged: boolean, policy?: ScanPolicy) => void;
}) {
  const { accountRequest, profile } = useApp();
  const { notify } = useToast();
  const [tab, setTab] = useState<"scan" | "metadata">("scan");
  const [draftMode, setDraftMode] = useState(mode);
  const [review, setReview] = useState(library.review_new_items);
  const [priority, setPriority] = useState(() =>
    library.metadata_precedence ? [...library.metadata_precedence].reverse() : defaults,
  );
  const [announcement, announce] = useState("");
  const [busy, setBusy] = useState(false);

  function reorder(index: number, move: number) {
    const next = [...priority];
    const dest = index + move;
    [next[index], next[dest]] = [next[dest], next[index]];
    setPriority(next);
    announce(sourceLabels[next[dest]] + "已移至第 " + (dest + 1) + " 位");
  }

  async function save() {
    if (busy) return;
    setBusy(true);
    try {
      const order = [...priority].reverse();
      const changed = order.join() !== (library.metadata_precedence ?? [...defaults].reverse()).join();
      let saved: ScanPolicy | undefined;
      if (review !== library.review_new_items || changed) {
        saved = await accountRequest<ScanPolicy>("/operations/libraries/" + library.library_id + "/review", "PUT", {
          review_new_items: review,
          ...(changed && { metadata_precedence: order }),
        });
      }
      onSaved(draftMode, changed, saved);
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open
      size="sm"
      title="扫描设置"
      subtitle={library.name}
      onClose={() => !busy && close()}
      footer={
        <>
          <GlassButton onClick={close} disabled={busy}>取消</GlassButton>
          <GlassButton variant="tinted" onClick={save} loading={busy}>保存设置</GlassButton>
        </>
      }
    >
      <GlassTabs
        ariaLabel="扫描设置类别"
        className="w-full"
        items={[
          { value: "scan", label: "扫描与发布" },
          { value: "metadata", label: "有声书识别" },
        ]}
        value={tab}
        onChange={setTab}
      />
      {tab === "scan" ? (
        <div className="mt-5 space-y-5">
          <GlassSelect
            label="本次扫描模式"
            value={draftMode}
            disabled={busy}
            onChange={(e) => setDraftMode(e.target.value)}
            hint={draftMode === "full" ? "重新检查所有文件，耗时可能较长。" : "优先检查新增和发生变化的文件。"}
          >
            <option value="incremental">增量扫描</option>
            <option value="full">全量扫描</option>
          </GlassSelect>
          <GlassSwitch
            label="新书需要审核"
            description="对这座书库持续生效。开启后，管理员审核通过才会发布新书。"
            checked={review}
            disabled={busy}
            onChange={setReview}
          />
        </div>
      ) : (
        <section aria-labelledby="scan-priority-heading" className="mt-3 space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-1">
            <h3 className="text-sm font-semibold" id="scan-priority-heading">识别优先级</h3>
            <GlassButton
              variant="ghost"
              size="sm"
              disabled={busy || priority.join() === defaults.join()}
              onClick={() => {
                setPriority(defaults);
                announce("已恢复 ABS 默认顺序");
              }}
            >
              恢复 ABS 默认顺序
            </GlassButton>
          </div>
          <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">
            每个字段从上往下取值，人工编辑和 book.json 始终优先。目录已标明的作者和演播者不会被音频标签覆盖。下次扫描生效。
          </p>
          <ol className="divide-y divide-[var(--glass-border-subtle)]" aria-label="识别来源">
            {priority.map((source, i) => (
              <li key={source} className="flex items-center gap-2 py-0.5 text-sm">
                <span className="text-xs tabular-nums text-[var(--ink-muted)]" aria-hidden="true">{i + 1}</span>
                <span className="min-w-0 flex-1 break-words">{sourceLabels[source]}</span>
                {([-1, 1] as const).map((move) => {
                  const Icon = move < 0 ? ArrowUp : ArrowDown;
                  return (
                    <GlassButton
                      key={move}
                      variant="ghost"
                      size="icon"
                      className="size-9"
                      aria-label={(move < 0 ? "上移" : "下移") + sourceLabels[source]}
                      onClick={() => reorder(i, move)}
                      disabled={busy || i + move < 0 || i + move >= priority.length}
                    >
                      <Icon size={16} aria-hidden="true" />
                    </GlassButton>
                  );
                })}
              </li>
            ))}
          </ol>
          <span className="sr-only" role="status">{announcement}</span>
          {profile?.administrator && (
            <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">
              副标题拆分对所有书库生效，可在
              <Link className="underline" to="/admin/settings?tab=scan" target="_blank" rel="noopener">
                全站扫描设置
              </Link>
              中调整。
            </p>
          )}
          <details
            className="text-sm leading-relaxed"
            onToggle={({ currentTarget }) => {
              if (currentTarget.open) currentTarget.scrollIntoView({ block: "nearest" });
            }}
          >
            <summary className="w-fit cursor-pointer py-2 font-medium">书库目录示例</summary>
            <div className="space-y-2 break-words text-[var(--ink-secondary)]">
              <p>绑定「有声书」这一层。作者目录下每本书单独建目录，书名后的花括号里写演播者。</p>
              <div className="select-text break-all rounded-xl bg-[var(--accent-soft)] p-3 text-[var(--ink)]">
                有声书/
                <div className="ml-1 border-l border-[var(--accent-border)] pl-3">
                  刘慈欣/
                  <div className="ml-1 border-l border-[var(--accent-border)] pl-3">
                    <span className="font-medium">{"三体{张三}/"}</span>
                    <ul className="ml-1 border-l border-[var(--accent-border)] pl-3">
                      <li>0001 科学边界.mp3</li>
                      <li>0002 台球.mp3</li>
                      <li>cover.jpg</li>
                      <li>desc.txt</li>
                    </ul>
                  </div>
                </div>
              </div>
              <p>
                第一集的标题可填「科学边界」，专辑填「三体」。即使音频的艺术家填了「张三」，也会识别为刘慈欣著、张三演播。
              </p>
              <p>封面和简介与音频放在一起。直接放在书库根目录的音频各自成书。</p>
            </div>
          </details>
        </section>
      )}
    </GlassModal>
  );
}
