import { NotificationBell } from "./NotificationBell";
import { SkipNav } from "./SkipNav";
import { useEffect, useRef, useState, type MouseEvent } from "react";
import { Drawer } from "@base-ui/react/drawer";
import { useMediaQuery } from "@/hooks/useMediaQuery";
import { Link, NavLink, useLocation } from "react-router";
import {
  Activity,
  Coins,
  FolderSync,
  Headphones,
  LayoutGrid,
  ListChecks,
  Mail,
  MailPlus,
  Menu,
  MessageSquare,
  PanelLeftClose,
  PanelLeftOpen,
  Puzzle,
  ScrollText,
  Send,
  Settings,
  ShieldCheck,
  Ticket,
  Users,
  UsersRound,
  X,
  type LucideIcon,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { AdminVersionContext, useAdminVersion } from "@/hooks/useAdminVersion";
import { BrandMark, Wordmark } from "@/components/Brand";
import { GlassButton, LiquidDock, type DockItem } from "@/components/glass";
import { MaintenanceNotice } from "@/components/SiteInfo";
import { AccountMenu, ThemeToggle } from "./AccountMenu";
import { PageOutlet } from "./PageOutlet";
import "@/styles/admin.css";

interface Entry {
  key: string;
  label: string;
  Icon: LucideIcon;
  operator?: boolean;
}
const sections: { title: string; links: Entry[] }[] = [
  {
    title: "书库管理",
    links: [
      { key: "overview", label: "站点总览", Icon: Activity },
      { key: "catalog", label: "书目与内容", Icon: FolderSync, operator: true },
      { key: "jobs", label: "扫描入库", Icon: ListChecks, operator: true },
    ],
  },
  {
    title: "成员管理",
    links: [
      { key: "users", label: "账号与权限", Icon: Users },
      { key: "groups", label: "角色组", Icon: UsersRound },
      { key: "invites", label: "邀请码与续期码", Icon: Ticket },
      { key: "points", label: "积分与会员", Icon: Coins },
      { key: "messages", label: "站内消息", Icon: MailPlus },
      { key: "feedback", label: "读者反馈", Icon: MessageSquare },
    ],
  },
  {
    title: "站点管理",
    links: [
      { key: "settings", label: "站点规则与配额", Icon: Settings },
      { key: "telegram", label: "Telegram 机器人", Icon: Send },
      { key: "geetest", label: "人机验证", Icon: ShieldCheck },
      { key: "mail", label: "邮件与模板", Icon: Mail },
      { key: "plugins", label: "插件中心", Icon: Puzzle },
      { key: "audit", label: "审计日志", Icon: ScrollText },
    ],
  },
];

// Opening on a page near the end should reveal that entry without scrolling
// the underlying page. Only run when the drawer mounts.
function revealCurrentEntry(nav: HTMLElement | null) {
  const active = nav?.querySelector<HTMLElement>('[aria-current="page"]');
  if (nav && active && active.offsetTop + active.offsetHeight > nav.clientHeight) {
    nav.scrollTop = active.offsetTop - (nav.clientHeight - active.offsetHeight) / 2;
  }
}

function UpdateIcon({ size = 18 }: { size?: number }) {
  return (
    <i className="admin-update-icon">
      <Activity size={size} aria-hidden="true" />
      <span className="sr-only">发现新版本</span>
    </i>
  );
}

function AdminNavigation({ update, onSelect }: { update: boolean; onSelect?: () => void }) {
  const { profile } = useApp();
  return (
    <nav
      ref={onSelect ? revealCurrentEntry : undefined}
      className="admin-nav glass-scroll"
      aria-label="管理后台导航"
    >
      {sections.map(({ title, links }) => {
        const entries = links.filter(({ operator }) => profile?.administrator || operator);
        return (
          entries.length > 0 && (
            <section key={title}>
              <h2>{title}</h2>
              {entries.map(({ key, label, Icon }) => {
                const badge = key === "overview" && update;
                return (
                  <NavLink key={key} to={`/admin/${key}`} aria-label={badge ? label + "，发现新版本" : label} onClick={onSelect}>
                    {badge ? <UpdateIcon /> : <Icon size={18} aria-hidden="true" />}
                    <span>{label}</span>
                  </NavLink>
                );
              })}
            </section>
          )
        );
      })}
    </nav>
  );
}

const drawerTitle = "管理导航";
const railPreference = "audnext:pin-admin-navigation";
function readRailPreference() {
  try {
    const preference = localStorage.getItem(railPreference);
    return preference === null ? null : preference === "true";
  } catch {
    return null;
  }
}

export function AdminShell() {
  const { profile, site } = useApp();
  const { pathname, key } = useLocation();
  const desktop = useMediaQuery("(min-width: 64rem)");
  const [menuOpen, setMenuOpen] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const openMenu = (event: MouseEvent<HTMLButtonElement>) => {
    opener.current = event.currentTarget;
    setMenuOpen(true);
  };
  useEffect(() => setMenuOpen(false), [key, desktop]);
  const wide = useMediaQuery("(min-width: 80rem)");
  const [preference, setPinned] = useState(readRailPreference);
  const pinned = preference ?? wide;
  const [fold, setFold] = useState(false);
  const pinLabel = pinned ? "收起侧边栏" : "固定展开侧边栏";

  const togglePin = () => {
    setFold(pinned);
    setPinned(!pinned);
    try {
      localStorage.setItem(railPreference, String(!pinned));
    } catch {
      // The preference still applies for this visit.
    }
  };
  const admin = Boolean(profile?.administrator);
  const version = useAdminVersion(admin);
  const update = version.data?.status === "update_available";
  const label = admin ? "管理后台" : "书库管理";
  const quick = admin ? ["overview", "jobs", "users", "invites"] : ["catalog", "jobs"];
  const links = sections.flatMap((s) => s.links).filter(({ key }) => quick.includes(key));
  const dock: DockItem[] = links.map(({ key, Icon, label }) => ({
    id: key,
    label: key === "jobs" ? "入库" : label.split("与")[0].replace("站点", "").replace("邀请码", "卡密"),
    icon: key === "overview" && update ? <UpdateIcon size={20} /> : <Icon />,
    active: !menuOpen && (pathname === `/admin/${key}` || (key === "users" && pathname === "/admin/groups")),
    to: `/admin/${key}`,
  }));
  dock.push({
    id: "more",
    label: "全部",
    icon: <LayoutGrid />,
    active: menuOpen || !dock.some((i) => i.active),
    onClick: openMenu,
    expanded: menuOpen,
  });

  return (
    <div className="site-shell admin-shell">
      <SkipNav />
      <header className="site-bar">
        <div className="admin-wrap bar-inner">
          <div className="admin-brand flex min-w-0 items-center gap-2 sm:gap-4">
            <GlassButton
              variant="ghost"
              size="icon"
              className="-ml-2 lg:hidden"
              onClick={openMenu}
              aria-haspopup="dialog"
              aria-expanded={menuOpen}
              aria-label="打开管理导航"
            >
              <Menu size={20} />
            </GlassButton>
            <Link
              to={admin ? "/admin/overview" : "/admin/catalog"}
              className="flex shrink-0 items-center gap-4"
            >
              <span className="hidden sm:flex">
                <Wordmark name={site?.name} />
              </span>
              <span className="font-semibold sm:border-l sm:border-[var(--glass-border-subtle)] sm:pl-4">
                {label}
              </span>
            </Link>
          </div>
          <div className="bar-tools">
            <Link to="/reader" className="bar-link" aria-label="返回书库首页">
              <Headphones size={17} />
              <span className="hidden sm:inline">返回书库</span>
            </Link>
            <NotificationBell />
            <ThemeToggle />
            <AccountMenu />
          </div>
        </div>
      </header>
      <div className="admin-wrap admin-stage" data-pinned={pinned || undefined}>
        <aside
          className="hidden lg:block"
          aria-label="管理侧边栏"
          onPointerLeave={() => setFold(false)}
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget)) setFold(false);
          }}
          onKeyDown={(event) => {
            if (event.key === "Escape" && !pinned) setFold(true);
            if (event.key === "Tab") setFold(false);
          }}
        >
          <div className="admin-rail" data-fold={fold || undefined}>
            <AdminNavigation update={update} />
            <button
              type="button"
              className="rail-pin"
              onClick={togglePin}
              aria-label={pinLabel}
              title={pinLabel}
              aria-pressed={pinned}
            >
              {pinned ? <PanelLeftClose size={18} /> : <PanelLeftOpen size={18} />}
              <span>{pinLabel}</span>
            </button>
          </div>
        </aside>
        <main tabIndex={-1} className="min-w-0">
          <MaintenanceNotice />
          <AdminVersionContext value={version}>
            <PageOutlet />
          </AdminVersionContext>
        </main>
      </div>
      <Drawer.Root open={menuOpen} onOpenChange={setMenuOpen} swipeDirection="left">
        <Drawer.Portal>
          <Drawer.Backdrop className="admin-drawer-shade" />
          <Drawer.Viewport
            className="admin-drawer-viewport"
            onClick={(event) => {
              if (event.currentTarget === event.target) setMenuOpen(false);
            }}
          >
            <Drawer.Popup className="admin-drawer" aria-label={drawerTitle} finalFocus={opener}>
              <header>
                <BrandMark className="admin-drawer-logo" />
                <h2>{drawerTitle}</h2>
                <Drawer.Close aria-label="关闭管理导航" data-base-ui-swipe-ignore="">
                  <X size={19} aria-hidden="true" />
                </Drawer.Close>
              </header>
              <AdminNavigation update={update} onSelect={() => setMenuOpen(false)} />
            </Drawer.Popup>
          </Drawer.Viewport>
        </Drawer.Portal>
      </Drawer.Root>
      <LiquidDock items={dock} ariaLabel="管理快捷导航" />
    </div>
  );
}
