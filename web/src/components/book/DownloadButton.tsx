import { useEffect, useRef, useState } from "react";
import { ArrowUpRight, Check, CircleAlert, Download, LoaderCircle, X } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useActionResult } from "@/hooks/useActionResult";
import { ApiError, describeError } from "@/lib/api";
import { rememberDownload, type DownloadRecord } from "@/lib/downloadRecords";
import { downloadAttachment, trackName, type DownloadProgress, type Attachment } from "@/lib/downloads";
import { GlassButton } from "@/components/glass";
import "@/styles/download.css";

interface Props {
  entry: Omit<DownloadRecord, "time">;
  source: Attachment | ((signal: AbortSignal) => Promise<Attachment>);
  disabled: boolean;
  onBusy: (busy: boolean) => void;
  onDone: () => void;
  again?: boolean;
}

export function DownloadButton({ entry, source, disabled, onBusy, onDone, again = false }: Props) {
  const { identity, refreshSite } = useApp();
  const { notify } = useToast();
  const [progress, show] = useState<DownloadProgress>();
  const [result, report] = useActionResult();
  const [verified, setVerified] = useState(false);
  const current = useRef<AbortController | null>(null);
  useEffect(
    () => () => {
      current.current?.abort();
      current.current = null;
    },
    [],
  );

  const run = async () => {
    if (!identity || disabled || current.current) return;
    const controller = new AbortController();
    const { signal } = controller;
    current.current = controller;
    onBusy(true);
    report();
    show({ phase: "request" });
    let requestingAttachment = false;
    try {
      const file = typeof source === "function" ? await source(signal) : source;
      const name = trackName(entry.title, entry.index, file.type);
      requestingAttachment = true;
      const status = await downloadAttachment(identity, file, name, signal, (state) => {
        if (signal.aborted) return;
        show((prev) =>
          prev?.phase === "transfer" && state.phase === "transfer" && prev.percent === state.percent
            ? prev
            : state,
        );
      });
      if (signal.aborted) return;
      rememberDownload(identity, { ...entry, time: Date.now() });
      setVerified(status === "verified");
      report("success");
      onDone();
      notify(
        status === "verified" ? "音轨已校验，请在浏览器中确认保存" : "下载已发起，请在浏览器中查看进度",
        "success",
      );
    } catch (reason) {
      if (signal.aborted) {
        if (current.current) notify("已取消下载", "info");
      } else {
        report("error");
        if (reason instanceof ApiError && reason.code === "MEDIA_CHANNEL_RESTRICTED") {
          // Attachment requests run outside the JSON account request helper.
          if (requestingAttachment) void refreshSite();
          notify("本站已关闭网页音频下载", "info");
        } else notify(describeError(reason), "error");
      }
    } finally {
      if (current.current === controller) {
        current.current = null;
        show(undefined);
        onBusy(false);
      }
    }
  };

  const complete = result === "success";
  const label = again ? "重新下载" : "下载";
  const percent =
    progress?.phase === "transfer"
      ? progress.percent
      : progress?.phase === "verify" || (complete && verified)
        ? 100
        : 0;
  const text =
    progress?.phase === "request"
      ? "准备中"
      : progress?.phase === "transfer"
        ? percent + "%"
        : progress?.phase === "verify"
          ? "校验中"
          : complete
            ? verified
              ? "已校验"
              : "已发起"
            : result === "error"
              ? "重试"
              : label;
  const track = "第 " + (entry.index + 1) + " 轨";
  return (
    <div className="track-actions">
      <GlassButton
        size="sm"
        className="download-action"
        data-phase={progress?.phase ?? result ?? "idle"}
        data-verified={(complete && verified) || undefined}
        aria-label={progress ? track + " " + text : text}
        aria-busy={!!progress}
        disabled={disabled || !!progress}
        onClick={run}
      >
        <span
          aria-hidden="true"
          className="download-fill"
          style={{ transform: `scaleX(${percent / 100})` }}
        />
        <span className="download-icon" aria-hidden="true">
          {progress ? (
            <LoaderCircle className="animate-spin" size={16} />
          ) : complete ? (
            verified ? (
              <Check size={17} />
            ) : (
              <ArrowUpRight size={17} />
            )
          ) : result === "error" ? (
            <CircleAlert size={16} />
          ) : (
            <Download size={16} />
          )}
        </span>
        <span className="download-text tabular-nums" key={progress?.phase ?? result ?? "idle"}>
          {text}
        </span>
      </GlassButton>
      {progress && (
        <>
          <span
            className="sr-only"
            role="progressbar"
            aria-label={track + "下载进度"}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={progress.phase === "request" ? undefined : percent}
            aria-valuetext={text}
          />
          <GlassButton
            variant="ghost"
            size="icon"
            title="取消下载"
            aria-label={"取消" + track + "下载"}
            onClick={() => current.current?.abort()}
          >
            <X size={16} />
          </GlassButton>
        </>
      )}
    </div>
  );
}
