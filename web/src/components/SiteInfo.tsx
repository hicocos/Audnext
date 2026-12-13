import { useState } from "react";
import { AlertTriangle, ExternalLink, Megaphone } from "lucide-react";
import { useApp } from "@/contexts/AppContext";

export function MaintenanceNotice() {
  const { site, identity, registrationMode, refreshSite, sitePending } = useApp();
  if (identity && !site && registrationMode === "unavailable" && !sitePending)
    return (
      <div role="status" className="flex flex-wrap items-center gap-3 text-sm text-[var(--warning)]">
        <AlertTriangle size={17} />
        站点设置暂时无法读取，播放与下载需要重新确认。
        <button type="button" className="font-semibold underline" onClick={() => void refreshSite()}>
          重试
        </button>
      </div>
    );
  if (!site?.maintenance) return null;
  return (
    <div
      role="status"
      className="flex items-start gap-2 rounded-xl border border-amber-500/25 bg-amber-500/10 px-4 py-3 text-sm text-[var(--warning)]"
    >
      <AlertTriangle size={17} className="mt-0.5" />
      <span>
        站点维护中，暂时无法注册、开始播放或下载。
        <button
          type="button"
          className="ml-1 font-semibold underline"
          disabled={sitePending}
          onClick={() => void refreshSite()}
        >
          {sitePending ? "正在检查…" : "检查状态"}
        </button>
      </span>
    </div>
  );
}

export function Announcement() {
  const { site } = useApp();
  const [expanded, setExpanded] = useState(false);
  if (!site?.announcement.trim()) return null;
  const long = site.announcement.length > 120 || site.announcement.split("\n").length > 3;
  return (
    <aside aria-label="书库公告" className="site-announcement">
      <Megaphone size={16} aria-hidden="true" />
      <div className="min-w-0">
        <p className={"whitespace-pre-line" + (long && !expanded ? " line-clamp-3" : "")}>
          {site.announcement}
        </p>
        {long && (
          <button
            type="button"
            className="mt-1 min-h-8 font-medium text-[var(--accent)] hover:underline"
            aria-expanded={expanded}
            onClick={() => setExpanded(!expanded)}
          >
            {expanded ? "收起公告" : "展开公告"}
          </button>
        )}
      </div>
    </aside>
  );
}

export function SiteLinks() {
  const { site } = useApp();
  if (!site?.help && !site?.contact) return null;
  return (
    <div className="flex min-w-0 flex-wrap justify-center gap-x-5 gap-y-1.5 text-center text-xs leading-relaxed text-[var(--ink-muted)]">
      {(
        [
          ["帮助文档", site.help],
          ["联系管理员", site.contact],
        ] as const
      ).map(([label, text]) => {
        if (!text?.trim()) return null;
        const href = /^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(text) ? "mailto:" + text : text;
        return /^(https:\/\/|mailto:)/i.test(href) ? (
          <a
            key={label}
            href={href}
            target="_blank"
            rel="noopener noreferrer"
            className="inline-flex items-center gap-1 hover:text-[var(--accent)] hover:underline"
          >
            {label}
            <ExternalLink size={12} />
          </a>
        ) : (
          <span key={label}>{text}</span>
        );
      })}
    </div>
  );
}
