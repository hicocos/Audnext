import { SelectionLens } from "@/components/glass/SelectionLens";
import { NotificationBell } from "./NotificationBell";
import { SkipNav } from "./SkipNav";
import { Menu } from "@base-ui/react/menu";
import { useEffect } from "react";
import { Link, useLocation, useNavigate } from "react-router";
import { PageOutlet } from "./PageOutlet";
import {
  Check,
  ChevronDown,
  Heart,
  House,
  Library,
  LibraryBig,
  Search,
  ShieldCheck,
  UserRound,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { AVAILABILITY_LABELS } from "@/lib/format";
import { LiquidDock } from "@/components/glass";
import { BrandMark, Wordmark, siteTitle } from "@/components/Brand";
import { MaintenanceNotice, SiteLinks } from "@/components/SiteInfo";
import { AccountMenu, ThemeToggle, MenuPanel } from "./AccountMenu";
import "@/styles/shell.css";

const primary = [
  { id: "home", label: "首页", to: "/reader", Icon: House },
  { id: "catalog", label: "书架", to: "/reader/catalog", Icon: LibraryBig },
  { id: "search", label: "搜索", to: "/reader/search", Icon: Search },
  { id: "collections", label: "收藏", to: "/reader/collections", Icon: Heart },
  { id: "personal", label: "我的", to: "/reader/personal", Icon: UserRound },
];

function LibrarySwitcher() {
  const { libraries, librariesLoaded, libraryError, activeLibrary, setActiveLibrary, refreshLibraries } =
    useApp();
  const { pathname, search } = useLocation();
  const navigate = useNavigate();
  if (!librariesLoaded || !libraries.length || libraryError) {
    return libraryError ? (
      <button
        type="button"
        onClick={() => void refreshLibraries()}
        className="truncate text-sm text-[var(--accent)]"
      >
        重试加载书库
      </button>
    ) : null;
  }
  const current =
    libraries.find((l) => l.library_id === activeLibrary) || (libraries.length === 1 ? libraries[0] : null);
  const scopeName = current?.name || "全部书库";
  const caption = (
    <>
      <Library size={16} aria-hidden="true" />
      <span className="truncate">{scopeName}</span>
    </>
  );
  if (libraries.length === 1) {
    return (
      <div
        className="library-switcher single-library"
        title={scopeName}
        data-availability={current?.availability}
      >
        <span className="library-caption">{caption}</span>
        {current && current.availability !== "online" && (
          <span className="shrink-0 text-xs text-[var(--warning)]">
            {AVAILABILITY_LABELS[current.availability]}
          </span>
        )}
      </div>
    );
  }
  const choose = (value: string) => {
    if (value === activeLibrary) return;
    setActiveLibrary(value);
    const params = new URLSearchParams(search);
    for (const key of [
      "page",
      "author_id",
      "series_id",
      "narrator_id",
      "author_name",
      "narrator_name",
      "series_name",
    ])
      params.delete(key);
    if (params.get("sort") === "volume") params.delete("sort");
    navigate({ pathname, search: params.toString() }, { replace: true });
  };
  return (
    <Menu.Root modal={false}>
      <Menu.Trigger
        id="header-library-select"
        aria-label={`当前书库范围，${scopeName}`}
        className="library-switcher"
      >
        {caption}
        <ChevronDown size={15} aria-hidden="true" />
      </Menu.Trigger>
      <MenuPanel className="library-menu" label="切换书库">
        <Menu.RadioGroup aria-label="书库范围" value={activeLibrary} onValueChange={choose}>
          <Menu.RadioItem closeOnClick value="all">
            <LibraryBig size={17} />
            全部书库
            <Menu.RadioItemIndicator className="ml-auto">
              <Check size={16} />
            </Menu.RadioItemIndicator>
          </Menu.RadioItem>
          {libraries.map((lib) => (
            <Menu.RadioItem closeOnClick key={lib.library_id} value={lib.library_id}>
              <Library size={17} />
              <span className="min-w-0 flex-1">
                <span className="line-clamp-2" title={lib.name}>
                  {lib.name}
                </span>
                {lib.availability !== "online" && (
                  <span className="text-xs text-[var(--warning)]">
                    {AVAILABILITY_LABELS[lib.availability] || "暂不可用"}
                  </span>
                )}
              </span>
              <Menu.RadioItemIndicator>
                <Check size={16} />
              </Menu.RadioItemIndicator>
            </Menu.RadioItem>
          ))}
        </Menu.RadioGroup>
      </MenuPanel>
    </Menu.Root>
  );
}

export function AppShell() {
  const { site, profile, libraries } = useApp();
  const { pathname } = useLocation();
  const navigate = useNavigate();
  const active = pathname.split("/")[2] || "home";
  const scoped = ["home", "catalog", "entities", "search"].includes(active);
  const canOperate = Boolean(profile?.can_operate || profile?.administrator);
  const adminLabel = profile?.administrator ? "管理后台" : "书库管理";
  const items = primary.map(({ id, label, Icon, to }) => ({
    id,
    label,
    icon: <Icon />,
    to,
    active:
      active === id ||
      (id === "personal" && active === "downloads") ||
      (id === "catalog" && (active === "entities" || active === "book")),
  }));
  const dock = items
    .filter(({ id }) => id !== "search")
    .map((item) => (active === "search" && item.id === "catalog" ? { ...item, active: true } : item));

  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.altKey ||
        document.querySelector("dialog[open]")
      )
        return;
      if ((event.target as Element)?.closest?.('input,textarea,select,[contenteditable="true"]')) return;
      if (
        (event.key === "/" && !event.ctrlKey && !event.metaKey) ||
        ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k")
      ) {
        event.preventDefault();
        const field = document.querySelector<HTMLInputElement>("[data-library-search]");
        if (field?.getClientRects().length) {
          field.focus();
          field.select();
        } else navigate("/reader/search");
      }
    };
    document.addEventListener("keydown", shortcut);
    return () => document.removeEventListener("keydown", shortcut);
  }, [navigate]);

  return (
    <div className="site-shell reader-shell" data-page={active}>
      <SkipNav />
      <header className="site-bar">
        <div className="reader-wrap bar-inner">
          <div className="bar-identity">
            <Link
              to="/reader"
              aria-label={siteTitle(site?.name) + "首页"}
              className="reader-brand flex min-w-0 items-center rounded-lg"
            >
              {site?.name?.trim() && site.name.trim() !== "有声书库" ? (
                <Wordmark name={site.name} />
              ) : (
                <BrandMark className="w-9 text-[var(--accent)]" />
              )}
            </Link>
            {scoped && <LibrarySwitcher />}
          </div>
          <nav aria-label="读者导航" className="desktop-nav hidden lg:flex">
            <div className="nav-track">
              <SelectionLens variant="nav" value={active} />
              {items.map(({ id, to, label, active, icon }) => (
                <Link
                  key={id}
                  to={to}
                  aria-current={active ? "page" : undefined}
                  aria-label={id === "collections" ? "收藏与书单" : label}
                >
                  {icon}
                  {label}
                </Link>
              ))}
            </div>
          </nav>
          <div className="bar-tools">
            {active === "home" && libraries.length > 0 && (
              <Link to="/reader/search" className="bar-link quick-search" aria-label="搜索书目">
                <Search size={20} />
              </Link>
            )}
            {canOperate && (
              <Link
                to={profile?.administrator ? "/admin/overview" : "/admin/catalog"}
                className="bar-link"
                aria-label={adminLabel}
                title={adminLabel}
              >
                <ShieldCheck size={18} />
                <span className="hidden xl:inline">{adminLabel}</span>
              </Link>
            )}
            <NotificationBell />
            <ThemeToggle />
            <AccountMenu />
          </div>
        </div>
      </header>
      <main tabIndex={-1} className="reader-wrap reader-stage">
        <MaintenanceNotice />
        <PageOutlet />
      </main>
      {(site?.help || site?.contact) && (
        <footer className="reader-wrap pb-6">
          <SiteLinks />
        </footer>
      )}
      <LiquidDock items={dock} />
    </div>
  );
}
