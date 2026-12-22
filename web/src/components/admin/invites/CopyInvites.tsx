import { useEffect, useRef, useState } from "react";
import { Copy, Download, Link2 } from "lucide-react";
import { GlassButton, GlassModal } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { kindLabels, receiveCodes, inviteLink, type Selection } from "@/lib/invitations";

type Output = "code" | "link" | "file";
export function CopyCodes({
  selection,
  compact = false,
  exportable = false,
  disabled = false,
}: {
  selection: Selection;
  compact?: boolean;
  exportable?: boolean;
  disabled?: boolean;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [working, setWorking] = useState<Output>();
  const [manual, show] = useState("");
  const task = useRef<AbortController | null>(null);
  useEffect(() => () => task.current?.abort(), []);
  const name = kindLabels[selection.kind];
  const prefix = selection.batch_id ? "整批" : (selection.ids?.length ?? 0) > 1 ? "选中" : "";
  async function copy(type: Output) {
    if (task.current) return;
    const controller = new AbortController();
    task.current = controller;
    setWorking(type);
    const retrieval = receiveCodes(accountRequest, selection, controller.signal).then((codes) => ({
      count: codes.length,
      text: codes.map(({ code }) => (type === "link" ? inviteLink(code, location.origin) : code)).join("\n"),
    }));
    try {
      // Start the Clipboard API from the user gesture even for multi-page batches.
      const asyncCopy =
        type !== "file" &&
        typeof navigator.clipboard?.write === "function" &&
        typeof ClipboardItem !== "undefined";
      const writing = asyncCopy
        ? navigator.clipboard
            .write([
              new ClipboardItem({
                "text/plain": retrieval.then(({ text }) => new Blob([text], { type: "text/plain" })),
              }),
            ])
            .catch(() => false)
        : null;
      const { text, count } = await retrieval;
      controller.signal.throwIfAborted();
      if (type === "file") {
        const link = document.createElement("a");
        const url = URL.createObjectURL(new Blob([text + "\n"], { type: "text/plain;charset=utf-8" }));
        link.href = url;
        link.download = name + "-" + (selection.batch_id?.slice(0, 8) ?? Date.now()) + ".txt";
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      } else {
        try {
          if (writing) {
            if ((await writing) === false) {
              show(text);
              return;
            }
          } else await navigator.clipboard.writeText(text);
        } catch {
          show(text);
          return;
        }
      }
      if (!controller.signal.aborted)
        notify(
          (type === "file" ? "已导出 " : "已复制 ") +
            count +
            (type === "link" ? " 条邀请链接" : " 个" + name),
          "success",
        );
    } catch (err) {
      if (!controller.signal.aborted) notify(describeError(err), "error");
    } finally {
      task.current = null;
      if (!controller.signal.aborted) setWorking(undefined);
    }
  }
  return (
    <>
      {(["code", "link", "file"] as const).map((type) => {
        if ((type === "link" && selection.kind !== "invite") || (type === "file" && !exportable)) return null;
        const Icon = type === "code" ? Copy : type === "link" ? Link2 : Download;
        const label = (type === "file" ? "导出" : "复制") + prefix + (type === "link" ? "邀请链接" : name);
        return (
          <GlassButton
            key={type}
            aria-label={label}
            title={label}
            size={compact ? "icon" : "sm"}
            variant={compact ? "ghost" : "subtle"}
            disabled={disabled || !!working}
            loading={working === type}
            onClick={() => copy(type)}
          >
            <Icon size={16} aria-hidden />
            {!compact && (type === "file" ? "导出 TXT" : type === "code" ? "复制" + name : "复制链接")}
          </GlassButton>
        );
      })}
      <GlassModal open={!!manual} onClose={() => show("")} title="手动复制" size="sm">
        <p className="mb-3 text-sm">浏览器无法访问剪贴板，请选中下方内容复制。</p>
        <textarea
          className="code-copy-area"
          aria-label="待复制内容"
          readOnly
          value={manual}
          onClick={(event) => event.currentTarget.select()}
          onFocus={(event) => event.currentTarget.select()}
        />
      </GlassModal>
    </>
  );
}
