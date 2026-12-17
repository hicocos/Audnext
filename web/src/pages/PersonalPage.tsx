import { SelectionLens } from "@/components/glass/SelectionLens";
import { useCallback, useEffect, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { ArrowUpRight, RefreshCcw, Download, MessageSquare, Shield, UserCircle } from "lucide-react";
import { AvatarEditor } from "@/components/personal/AvatarEditor";
import { useApp } from "@/contexts/AppContext";
import { formatPoints, formatShortDateTime } from "@/lib/format";
import { guardedAction, type Proof } from "@/lib/geetest";
import { receiptLabels } from "@/lib/membership";
import type { MembershipInfo, PointsReceipt } from "@/lib/types";
import { GlassCard } from "@/components/glass";
import { ListeningCard } from "@/components/personal/ListeningCard";
import { ReaderEmailCard } from "@/components/personal/ReaderEmailCard";
import { MembershipRenewalCard } from "@/components/MembershipRenewalCard";
import { AdminRewardPreview, PointsRules } from "@/components/personal/PointsRules";
import { SecurityPanel } from "@/components/personal/SecurityPanel";
import { MessagesPanel } from "@/components/personal/MessagesPanel";
import { AccountData } from "@/components/personal/AccountData";
import "@/styles/personal.css";

const categories = [
  { id: "overview", label: "账户概览", short: "账户", Icon: UserCircle, Panel: null },
  { id: "security", label: "设备安全", short: "设备安全", Icon: Shield, Panel: SecurityPanel },
  { id: "feedback", label: "消息与反馈", short: "消息", Icon: MessageSquare, Panel: MessagesPanel },
  { id: "data", label: "同步与记录", short: "同步", Icon: RefreshCcw, Panel: AccountData },
];

export function PersonalPage() {
  const { profile } = useApp();
  const [params] = useSearchParams();
  const service = useMembership();
  const { id: active, Panel } = categories.find((c) => c.id === params.get("tab")) || categories[0];
  return (
    <div className="personal">
      <aside>
        <div className="personal-title">
          <AvatarEditor />
          <div className="min-w-0 flex-1">
            <h1 className="page-heading truncate" title={profile?.username}>
              <span className="sr-only">账户与设备 · </span>
              {profile?.username}
            </h1>
            <p className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[.8125rem] text-[var(--ink-muted)]">
              <span>{profile?.administrator ? "管理员" : profile?.can_operate ? "书库运营员" : "读者"}</span>
              {service.membership?.membership_status === "permanent" && <span>· 长期有效</span>}
            </p>
          </div>
          <Link className="profile-download" to="/reader/downloads" aria-label="下载记录">
            <Download size={17} />
            <span>下载</span>
          </Link>
        </div>
        <nav className="personal-nav" aria-label="账户设置">
          <SelectionLens variant="account" value={active} />
          {categories.map(({ id, label, short, Icon }) => (
            <Link
              key={id}
              aria-label={label}
              to={"?tab=" + id}
              aria-current={active === id ? "page" : undefined}
            >
              <Icon size={17} />
              <span className="hidden sm:inline">{label}</span>
              <span className="sm:hidden">
                {id === "security" ? (
                  <>
                    <span className="devices-label">设备</span>安全
                  </>
                ) : (
                  short
                )}
              </span>
            </Link>
          ))}
          <Link to="/reader/downloads">
            <Download size={17} />
            下载记录
            <ArrowUpRight size={14} className="ml-auto" />
          </Link>
        </nav>
      </aside>
      <div className="min-w-0 space-y-5">{Panel ? <Panel /> : <Overview service={service} />}</div>
    </div>
  );
}

function useMembership() {
  const { accountRequest } = useApp();
  const [membership, setMembership] = useState<MembershipInfo | null>(null);
  const [loading, setLoading] = useState(true);
  const load = useCallback(async () => {
    setLoading(true);
    try {
      const info = await accountRequest<MembershipInfo>("/me/membership-points");
      setMembership(info);
      return info;
    } catch {
      setMembership(null);
      return null;
    } finally {
      setLoading(false);
    }
  }, [accountRequest]);
  useEffect(() => {
    void load();
  }, [load]);
  return { membership, loading, load, setMembership };
}

function Overview({ service }: { service: ReturnType<typeof useMembership> }) {
  const { accountRequest, profile, site } = useApp();
  const { membership, loading, load, setMembership } = service;
  return (
    <>
      <ListeningCard />
      <GlassCard className="space-y-4">
        <div className="points-heading">
          <h2>{membership?.enabled || membership?.balance ? "积分与会员" : "服务期限"}</h2>
          {membership?.enabled && <PointsRules policy={membership} />}
        </div>
        {profile?.administrator && membership?.enabled ? (
          <AdminRewardPreview policy={membership} loading={loading} reload={load} />
        ) : (
          <MembershipRenewalCard
            syncWithBot={!!site?.telegram_bot}
            membership={membership}
            loading={loading}
            onReload={load}
            onRenew={(quote, _, key) =>
              accountRequest<PointsReceipt>("/me/renew-membership", "POST", quote, key)
            }
            onClaim={(task, day) => {
              const claim = (geetest?: Proof) =>
                accountRequest<MembershipInfo>("/me/membership-points/claim", "POST", { task, day, geetest });
              return task === "checkin" ? guardedAction(site, task, claim) : claim();
            }}
            onUpdate={setMembership}
          />
        )}
        {!!membership?.items.length && (
          <details className="text-sm">
            <summary className="cursor-pointer font-medium text-[var(--accent)]">积分明细</summary>
            <ul className="mt-3 divide-y divide-[var(--glass-border-subtle)]">
              {membership.items.map((row) => (
                <li
                  key={row.kind + row.idempotency_key}
                  className="flex flex-wrap items-center justify-between gap-2 py-3"
                >
                  <div className="min-w-0">
                    <p>
                      {receiptLabels[row.kind]}
                      {row.days ? " · " + row.days + " 天" : ""}
                    </p>
                    <p className="mt-1 text-xs text-[var(--ink-muted)]">
                      {formatShortDateTime(row.created_at)} · 余额 {formatPoints(row.balance_after)} 分
                      {row.reason && " · " + row.reason}
                    </p>
                  </div>
                  <span className="font-semibold tabular-nums">
                    {row.delta > 0 && "+"}
                    {formatPoints(row.delta)} 分
                  </span>
                </li>
              ))}
            </ul>
          </details>
        )}
      </GlassCard>
      {profile && !profile.administrator && <ReaderEmailCard />}
    </>
  );
}
