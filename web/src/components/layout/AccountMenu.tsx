import { useEffect, useState, type ReactNode } from "react";
import { Menu } from "@base-ui/react/menu";
import { useMediaQuery } from "@/hooks/useMediaQuery";
import { useActionResult } from "@/hooks/useActionResult";
import { Link, useLocation } from "react-router";
import {
  Check,
  ChevronDown,
  Download,
  LogOut,
  MessageSquare,
  Moon,
  RefreshCw,
  ShieldCheck,
  Sun,
  UserRound,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { usePlayerControls } from "@/contexts/PlayerContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { GlassButton } from "@/components/glass";
import clsx from "clsx";

function accountInitial(name: string) {
  // A leading emoji sequence can span several boxes without a color font.
  const first = name.normalize().match(/[\p{L}\p{N}]\p{M}*/u)?.[0];
  return first?.toLocaleUpperCase() || "我";
}

export function AccountAvatar({ initialOnly = false }: { initialOnly?: boolean }) {
  const { profile } = useApp();
  const id = initialOnly ? null : profile?.avatar_id;
  return (
    <span className="user-initial" aria-hidden="true" data-initial={accountInitial(profile?.username || "")}>
      {id && (
        <img
          key={id}
          src={`/api/v1/me/avatar/${encodeURIComponent(id)}`}
          alt=""
          draggable={false}
          onError={(event) => { event.currentTarget.hidden = true; }}
        />
      )}
    </span>
  );
}

export function ThemeToggle() {
  const { resolvedTheme, toggleQuickTheme } = useApp();
  const text = resolvedTheme === "light" ? "切换深色模式" : "切换浅色模式";
  return (
    <GlassButton
      variant="ghost"
      size="icon"
      className="theme-toggle size-10"
      onClick={toggleQuickTheme}
      aria-label={text}
      title={text}
    >
      {resolvedTheme === "dark" ? <Sun size={19} /> : <Moon size={18} />}
    </GlassButton>
  );
}

function useLogout() {
  const { logout } = useApp();
  const { flushBeforeLogout } = usePlayerControls();
  const { notify } = useToast();
  const [leaving, setLeaving] = useState(false);
  async function leave() {
    if (leaving) return;
    setLeaving(true);
    try {
      await logout(flushBeforeLogout);
    } catch (reason) {
      notify(describeError(reason), "error");
    } finally {
      setLeaving(false);
    }
  }
  return { leaving, leave };
}

export function MenuPanel({
  children,
  label,
  className,
}: {
  children: ReactNode;
  label: string;
  className?: string;
}) {
  return (
    <Menu.Portal role="region" aria-label={label}>
      <Menu.Positioner
        positionMethod="fixed"
        className="liquid-positioner"
        sideOffset={7}
        align="end"
        collisionPadding={10}
      >
        <Menu.Popup aria-label={label} className={clsx("liquid-popup account-menu glass-scroll", className)}>
          {children}
        </Menu.Popup>
      </Menu.Positioner>
    </Menu.Portal>
  );
}

export function AccountMenu() {
  const { profile, refreshSession, toggleQuickTheme, resolvedTheme } = useApp();
  const { leaving, leave } = useLogout();
  const { notify } = useToast();
  const location = useLocation();
  const compact = useMediaQuery("(width < 40rem)");
  const [open, setOpen] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [result, report] = useActionResult();
  const name = profile?.username || "账户";
  const canOperate = profile?.administrator || profile?.can_operate;
  const dark = resolvedTheme === "dark";
  useEffect(() => setOpen(false), [location.key]);

  async function refresh() {
    if (refreshing) return;
    setRefreshing(true);
    report();
    try {
      await refreshSession();
      report("success");
    } catch (error) {
      report("error");
      notify(describeError(error), "error");
    } finally {
      setRefreshing(false);
    }
  }

  return (
    <Menu.Root modal={false} open={open} onOpenChange={setOpen}>
      <Menu.Trigger
        aria-label={`账户菜单，${name}`}
        className="account-trigger flex h-11 min-w-11 shrink-0 items-center justify-center gap-2 rounded-full p-1 text-sm font-medium hover:bg-[var(--glass-bg-subtle)]"
      >
        <AccountAvatar />
        <span className="hidden max-w-24 truncate xl:block">{name}</span>
        <ChevronDown className="hidden size-4 text-[var(--ink-muted)] md:block" />
      </Menu.Trigger>
      <MenuPanel label="账户菜单">
        <div className="menu-identity" role="presentation">
          <AccountAvatar />
          <div className="min-w-0">
            <p className="line-clamp-2 font-semibold" title={name}>
              {name}
            </p>
            <p className="mt-1 text-xs text-[var(--ink-muted)]">
              {profile?.administrator ? "站点管理员" : canOperate ? "书库运营员" : "读者"}
            </p>
          </div>
        </div>
        <Menu.Separator />
        <Menu.LinkItem closeOnClick render={<Link to="/reader/personal" />}>
          <UserRound size={17} />
          账户与设备
        </Menu.LinkItem>
        <Menu.LinkItem closeOnClick render={<Link to="/reader/personal?tab=feedback" />}>
          <MessageSquare size={17} />
          消息与反馈
        </Menu.LinkItem>
        <Menu.LinkItem closeOnClick render={<Link to="/reader/downloads" />}>
          <Download size={17} />
          下载中心
        </Menu.LinkItem>
        {canOperate && !location.pathname.startsWith("/admin") && (
          <Menu.LinkItem
            closeOnClick
            render={<Link to={profile?.administrator ? "/admin/overview" : "/admin/catalog"} />}
          >
            <ShieldCheck size={17} />
            {profile?.administrator ? "管理后台" : "书库管理"}
          </Menu.LinkItem>
        )}
        {compact && (
          <Menu.Item onClick={toggleQuickTheme} closeOnClick={false}>
            {dark ? <Sun size={17} /> : <Moon size={17} />}
            {dark ? "切换浅色模式" : "切换深色模式"}
          </Menu.Item>
        )}
        <Menu.Item disabled={refreshing} closeOnClick={false} onClick={refresh}>
          {result === "success" ? (
            <Check size={17} className="text-[var(--positive)]" />
          ) : (
            <RefreshCw size={17} className={refreshing ? "animate-spin" : ""} />
          )}
          <span aria-live="polite">
            {refreshing ? "正在刷新" : result === "success" ? "会话已刷新" : "刷新会话"}
          </span>
        </Menu.Item>
        <Menu.Separator />
        <Menu.Item onClick={leave} closeOnClick={false} disabled={leaving} className="menu-danger">
          <LogOut size={17} />
          {leaving ? "正在退出…" : "退出登录"}
        </Menu.Item>
      </MenuPanel>
    </Menu.Root>
  );
}
