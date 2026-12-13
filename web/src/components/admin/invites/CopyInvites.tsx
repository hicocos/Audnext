import { useEffect, useRef, useState } from "react";
import { Copy, Link2 } from "lucide-react";
import { GlassButton, GlassModal } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { copyableInvites, inviteLink } from "@/lib/invitations";

const all = new Set<number>();

export function CopyInvites({
  batch,
  multiple,
  selected = all,
  compact = false,
  onChange,
}: {
  batch: string;
  multiple: boolean;
  selected?: ReadonlySet<number>;
  compact?: boolean;
  onChange?: () => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [copying, setCopying] = useState<"codes" | "links">();
  const [manual, setManual] = useState("");
  const task = useRef<AbortController | null>(null);
  useEffect(() => () => task.current?.abort(), []);
  const prefix = "复制" + (selected.size ? "选中" : multiple ? "全部" : "");

  async function copy(type: "codes" | "links") {
    if (task.current) return;
    const controller = new AbortController();
    task.current = controller;
    setCopying(type);
    const links = type === "links";
    const retrieval = copyableInvites(accountRequest, batch, selected, controller.signal).then((codes) => {
      controller.signal.throwIfAborted();
      return {
        count: codes.length,
        text: links
          ? codes.map((code) => inviteLink(code, window.location.origin)).join("\n")
          : codes.join("\n"),
      };
    });
    try {
      // Safari requires clipboard access to begin in the original click.
      // Promise-backed items keep it a single tap even for a multi-page batch.
      let automatic = true;
      if (navigator.clipboard?.write && typeof ClipboardItem !== "undefined") {
        const content = retrieval.then(({ text }) => new Blob([text], { type: "text/plain" }));
        // A permission denial can occur before the browser reads the item.
        void content.catch(() => undefined);
        try {
          await navigator.clipboard.write([new ClipboardItem({ "text/plain": content })]);
        } catch {
          automatic = false;
        }
      } else {
        automatic = false;
      }
      const { count, text } = await retrieval;
      if (!automatic) {
        try {
          await navigator.clipboard.writeText(text);
        } catch {
          setManual(text);
          return;
        }
      }
      if (!controller.signal.aborted) {
        notify("已复制 " + count + (links ? " 条邀请链接" : " 个邀请码"), "success");
        if (selected.size && count !== selected.size) onChange?.();
      }
    } catch (reason) {
      if (!controller.signal.aborted) {
        notify(describeError(reason), "error");
        onChange?.();
      }
    } finally {
      task.current = null;
      if (!controller.signal.aborted) setCopying(undefined);
    }
  }

  return (
    <>
      {(["codes", "links"] as const).map((type) => {
        const Icon = type === "codes" ? Copy : Link2;
        const label = prefix + (type === "codes" ? "邀请码" : "链接");
        return (
          <GlassButton
            key={type}
            variant={compact ? "ghost" : type === "codes" ? "tinted" : "subtle"}
            size={compact ? "icon" : "md"}
            aria-label={label}
            title={label}
            loading={copying === type}
            pendingLabel="复制中"
            disabled={Boolean(copying)}
            onClick={() => copy(type)}
          >
            <Icon size={17} aria-hidden="true" />
            {!compact && label}
          </GlassButton>
        );
      })}
      <ManualCopy manual={manual} onClose={() => setManual("")} />
    </>
  );
}

export function ManualCopy({ manual, onClose }: { manual: string; onClose: () => void }) {
  return (
    <GlassModal open={!!manual} onClose={onClose} title="手动复制" size="sm">
      <p className="mb-3 text-sm text-[var(--ink-secondary)]">浏览器无法复制，请选中下方内容后复制。</p>
      <textarea
        className="invite-manual"
        aria-label="待复制内容"
        readOnly
        value={manual}
        onFocus={(event) => event.currentTarget.select()}
        onClick={(event) => event.currentTarget.select()}
      />
    </GlassModal>
  );
}
