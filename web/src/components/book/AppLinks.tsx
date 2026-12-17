import { lazy, Suspense, useLayoutEffect, useRef, useState } from "react";
import { ArrowUpRight, Download, Maximize2, QrCode, Smartphone, X } from "lucide-react";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { CopyButton, Dialog, GlassButton, GlassModal, GlassTabs } from "@/components/glass";
import { guideLinks, preferredLink, type GuideLink, type LinkKey } from "@/lib/mediaNotice";
import type { MediaNotice } from "@/lib/types";
import "@/styles/app-links.css";

const QRCodeSVG = lazy(() => import("qrcode.react").then((m) => ({ default: m.QRCodeSVG })));

interface Props {
  notice: MediaNotice;
  itemId?: string;
  // In the editor these buttons show the proposed destination without leaving the page.
  preview?: boolean;
  primaryOnly?: boolean;
}

export function AppLinks({ notice, itemId, preview = false, primaryOnly = false }: Props) {
  const [choice, setChoice] = useState<LinkKey>();
  const { open, downloads, choices, qr } = guideLinks(notice, itemId);
  const selected = choices.find((item) => item.key === choice);
  const openText = notice.open_label || "打开 App";
  const downloadText = notice.download_label || "下载 App";
  const direct = !qr && downloads.length === 1 ? downloads[0] : undefined;
  const bookFirst = choices[0]?.key === "open_url";
  const title = bookFirst ? (downloads.length ? "扫码收听与下载" : "扫码收听") : downloadText;
  const action = notice.download_label || (bookFirst ? "扫码收听" : "下载 App");
  const launch = (target: GuideLink, label: string, primary: boolean) => {
    const inner = (
      <>
        {target.key === "open_url" ? (
          <Smartphone size={18} aria-hidden="true" />
        ) : (
          <Download size={17} aria-hidden="true" />
        )}
        <span>{label}</span>
      </>
    );
    const style =
      "app-link glass-button button-md " +
      (primary ? "button-tinted detail-play" : "button-glass") +
      ([...label].length > 7 ? " app-link-wide" : "");
    return preview ? (
      <button type="button" className={style} onClick={() => setChoice(target.key)}>
        {inner}
      </button>
    ) : (
      <a
        className={style}
        href={target.url}
        target={target.key === "open_url" ? undefined : "_blank"}
        rel="noreferrer noopener"
        referrerPolicy="no-referrer"
      >
        {inner}
      </a>
    );
  };
  const current = selected ?? (choice === "open_url" && preview ? open : undefined);
  const isBook = current?.key === "open_url";
  const showChoices = choices.length > 1 && !!selected;
  return (
    <>
      {open && launch(open, openText, true)}
      {primaryOnly && open
        ? null
        : direct
          ? launch(direct, downloadText, !open)
          : !!choices.length && (
              <GlassButton
                variant={open ? "glass" : "tinted"}
                aria-haspopup="dialog"
                className={[...action].length > 7 ? "app-link app-link-wide" : "app-link"}
                aria-label={action}
                title={title}
                type="button"
                onClick={() => setChoice(preferredLink(choices, navigator.userAgent)?.key)}
              >
                {qr ? <QrCode size={19} aria-hidden="true" /> : <Download size={17} aria-hidden="true" />}
                <span>{action}</span>
              </GlassButton>
            )}
      {current && (
        <GlassModal
          open
          onClose={() => setChoice(undefined)}
          size="sm"
          title={(preview ? "预览 · " : "") + (isBook && !showChoices ? openText : title)}
        >
          <div className="flex flex-col items-center text-center gap-4 min-w-0">
            {showChoices && (
              <GlassTabs
                value={current.key}
                onChange={setChoice}
                size="sm"
                ariaLabel="选择打开方式"
                className="w-full app-link-choices"
                items={choices.map(({ key, name }) => ({ value: key, label: name }))}
              />
            )}
            {qr && selected && (
              <AppQr url={current.url} label={isBook ? "打开本书二维码" : "App 下载二维码"} />
            )}
            <div className="max-w-full space-y-1 text-sm [overflow-wrap:anywhere]" aria-live="polite">
              <p className="font-semibold">
                {isBook
                  ? "在手机打开本书"
                  : current.key === "download_url"
                    ? downloadText
                    : current.name + " 下载"}
              </p>
              <p className="text-[var(--ink-secondary)]">
                {qr && selected && "目标地址 · "}
                <bdi>{current.host}</bdi>
              </p>
            </div>
            {preview ? (
              <div className="max-w-full space-y-1.5 rounded-xl glass-surface-subtle p-3 text-xs [overflow-wrap:anywhere]">
                <p>预览不会自动打开链接。书目编号为示例值。</p>
                <code className="select-text">
                  <bdi>{current.url}</bdi>
                </code>
              </div>
            ) : (
              <div className="flex items-center justify-center gap-2 flex-wrap">
                <a
                  className="glass-button button-tinted button-md"
                  href={current.url}
                  target={isBook ? undefined : "_blank"}
                  rel="noreferrer noopener"
                  referrerPolicy="no-referrer"
                >
                  {isBook ? openText : "前往下载页"} <ArrowUpRight size={17} aria-hidden="true" />
                </a>
                <CopyButton value={current.url} kind="link" variant="subtle">
                  复制链接
                </CopyButton>
              </div>
            )}
          </div>
        </GlassModal>
      )}
    </>
  );
}

interface QrProps {
  url: string;
  label: string;
}

function QrViewer({ url, label }: QrProps) {
  const anchor = useRef<HTMLDivElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [size, setSize] = useState(244);
  useLayoutEffect(() => {
    // The admin trial also has a footer. Measure the space left by both
    // headers and controls instead of assuming a particular phone height.
    const panel = anchor.current?.closest(".glass-scroll");
    if (!panel) return;
    const fit = () => setSize(Math.max(0, Math.min(244, panel.clientHeight - 18)));
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(panel);
    return () => observer.disconnect();
  }, []);
  const compact = size < 144;
  const code = (side: number) => (
    <QRCodeSVG
      value={url}
      size={side}
      level="M"
      marginSize={4}
      role="img"
      aria-label={label}
      className="block max-w-full h-auto rounded-xl"
    />
  );
  return (
    <div className="app-qr-preview" ref={anchor}>
      {!compact && <div className="rounded-2xl bg-white p-1 shadow-sm">{code(size)}</div>}
      <button className="text-link" type="button" aria-haspopup="dialog" onClick={() => setExpanded(true)}>
        <Maximize2 size={15} aria-hidden="true" />
        {compact ? "全屏查看二维码" : "放大二维码"}
      </button>
      {expanded && (
        <Dialog open onClose={() => setExpanded(false)} title="查看二维码" className="app-qr-viewer">
          <div className="app-qr-stage">{code(640)}</div>
          <div className="app-qr-caption">
            <bdi>{new URL(url).host}</bdi>
            <GlassButton variant="glass" onClick={() => setExpanded(false)}>
              <X size={18} aria-hidden="true" />
              关闭大图
            </GlassButton>
          </div>
        </Dialog>
      )}
    </div>
  );
}

export function AppQr({ url, label }: QrProps) {
  return (
    <ErrorBoundary
      key={url}
      fallback={
        <p role="status" className="text-sm text-[var(--ink-secondary)]">
          二维码暂不可用，请使用下方链接。
        </p>
      }
    >
      <Suspense
        fallback={
          <div role="status" className="app-qr-pending">
            正在生成二维码…
          </div>
        }
      >
        <QrViewer url={url} label={label} />
      </Suspense>
    </ErrorBoundary>
  );
}
