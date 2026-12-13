import type { ReactNode } from "react";
import { Library, CircleAlert, Inbox, RefreshCw } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { GlassButton } from "./glass";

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
  const { libraryError, librariesLoaded, refreshLibraries } = useApp();
  if (!librariesLoaded)
    return (
      <p role="status" className="text-sm text-[var(--ink-muted)]">
        正在读取书库…
      </p>
    );
  if (libraryError) return <LoadError message="暂时无法读取书库权限" retry={refreshLibraries} />;
  return (
    <EmptyState title="暂无可访问的书库" icon={<Library size={22} />}>
      <p>请联系管理员分配书库权限。</p>
      <GlassButton onClick={refreshLibraries} size="sm">
        重新检查权限
      </GlassButton>
    </EmptyState>
  );
}
