import { useState, type ReactNode } from "react";
import { Link } from "react-router";
import { ArrowRight, Library, CircleAlert, Inbox, RefreshCw } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useAccountData } from "@/hooks/useAccountData";
import type { Library as LibraryInfo, Page } from "@/lib/types";
import { GlassButton, RefreshButton } from "./glass";

export function LoadError({ message, retry }: { message: string; retry?: () => void }) {
  return (
    <div
      role="alert"
      className="flex flex-wrap items-center gap-2 rounded-xl border border-[var(--glass-border-subtle)] bg-[var(--paper)] px-4 py-3 text-sm text-[var(--danger)]"
    >
      <CircleAlert size={16} aria-hidden="true" />
      <p className="min-w-32 flex-1">{message}</p>
      {retry && (
        <GlassButton size="sm" onClick={retry}>
          <RefreshCw size={14} />
          重试
        </GlassButton>
      )}
    </div>
  );
}

export function EmptyState({
  title,
  icon,
  children,
}: {
  title: string;
  icon?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="reader-empty">
      <div className="reader-empty-symbol" aria-hidden="true">
        {icon || <Inbox size={22} strokeWidth={1.6} />}
      </div>
      <p className="text-base font-semibold text-[var(--ink-primary)]">{title}</p>
      {children}
    </div>
  );
}

export function LibraryState() {
  const { profile, libraryError, librariesLoaded, refreshLibraries } = useApp();
  const [checking, setChecking] = useState(false);
  // The reader list is grant-filtered even for administrators. Only they
  // can check whether the site has any libraries at all.
  const site = useAccountData<Page<LibraryInfo>>(
    profile?.administrator && librariesLoaded && !libraryError ? "/admin/libraries?limit=1" : null,
  );

  async function recheck() {
    setChecking(true);
    if (profile?.administrator) site.reload();
    try {
      await refreshLibraries();
    } finally {
      setChecking(false);
    }
  }

  if (!librariesLoaded || (site.loading && !site.data) || (libraryError && checking))
    return (
      <p role="status" className="text-sm text-[var(--ink-muted)]">
        正在读取书库…
      </p>
    );
  if (libraryError || site.error) return <LoadError message="暂时无法读取书库" retry={recheck} />;
  const noLibraries = site.data?.items.length === 0;
  return (
    <EmptyState title={noLibraries ? "目前暂无书库" : "暂无可访问的书库"} icon={<Library size={22} />}>
      {profile?.administrator ? (
        <>
          <p>{noLibraries ? "新建书库并绑定音频目录后，即可扫描入库。" : "当前账号还没有书库浏览权限。"}</p>
          <Link className="text-link" to={noLibraries ? "/admin/jobs" : "/admin/users"}>
            {noLibraries ? "前往新建书库" : "前往账号与权限"}
            <ArrowRight size={15} aria-hidden="true" />
          </Link>
        </>
      ) : (
        <p>如果书库已创建，请联系管理员开通访问权限。</p>
      )}
      <RefreshButton
        onClick={recheck}
        size="sm"
        loading={checking || site.loading}
        failed={false}
        pendingLabel="检查中"
        successLabel={noLibraries ? "仍未创建书库" : "仍无可访问的书库"}
      >
        {noLibraries ? "重新检查书库" : "重新检查权限"}
      </RefreshButton>
    </EmptyState>
  );
}
