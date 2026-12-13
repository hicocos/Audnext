import { Link } from "react-router";
import { ChevronRight, Download, History } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";
import { GlassCard, GlassSlideToConfirm } from "@/components/glass";
import { PendingProgress } from "./PendingProgress";

export function AccountData() {
  const { profile, accountRequest, refreshProfile } = useApp();
  const { notify } = useToast();
  const pending = profile?.closure_requested_at && !profile?.closure_decided_at;
  const closure = async () => {
    try {
      await accountRequest("/me/closure", "POST");
      await refreshProfile();
      notify("已申请注销，等待管理员审核", "info");
    } catch (e) {
      notify(describeError(e), "error");
    }
  };
  return (
    <>
      <PendingProgress />
      <GlassCard padding="none" className="divide-y divide-[var(--glass-border-subtle)]">
        <Link className="flex items-center gap-3 p-4 text-sm font-medium" to="/reader/collections?tab=recent">
          <History className="text-[var(--accent)]" size={18} />
          收听历史
          <ChevronRight size={16} className="ml-auto" />
        </Link>
        <Link className="flex items-center gap-3 p-4 text-sm font-medium" to="/reader/downloads">
          <Download className="text-[var(--accent)]" size={18} />
          本机下载记录
          <ChevronRight size={16} className="ml-auto" />
        </Link>
      </GlassCard>
      {profile && !profile.administrator && (
        <GlassCard className="space-y-4">
          <h2>注销账户</h2>
          {pending ? (
            <p className="text-sm text-[var(--ink-secondary)]">
              已于 {formatShortDateTime(profile.closure_requested_at)} 提交注销申请，等待审核。
            </p>
          ) : (
            <>
              <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
                申请由管理员审核。审核通过后，账户将无法恢复，收藏和收听进度也会被清除。
              </p>
              <GlassSlideToConfirm label="向右滑动申请注销" onConfirm={closure} />
            </>
          )}
        </GlassCard>
      )}
    </>
  );
}
