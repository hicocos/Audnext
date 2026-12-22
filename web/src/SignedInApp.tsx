import { takeTelegramLink, telegramBindingPath } from "@/lib/telegram";
import { lazy, Suspense, useEffect, useLayoutEffect, useRef } from "react";
import {
  HashRouter,
  Navigate,
  Route,
  Routes,
  useLocation,
  useNavigate,
  useNavigationType,
} from "react-router";
import { useApp } from "@/contexts/AppContext";
import { useResponsiveFocus } from "@/hooks/useResponsiveFocus";
import { PlayerProvider } from "@/contexts/PlayerContext";
import { UUID_RE, takeCapturedInviteLink } from "@/lib/format";
import { useToast } from "@/contexts/ToastContext";
import { PlayerDock } from "@/components/player/PlayerDock";
import { FeedbackModal } from "@/components/FeedbackModal";
import { TelegramBindingReminder } from "@/components/TelegramBindingReminder";
import { AppShell } from "@/components/layout/AppShell";
import { PageBoundary, PageLoading } from "@/components/layout/PageOutlet";
import { HomePage } from "@/pages/HomePage";
import { adminModules, loadAdminShell, readerPages } from "./pageModules";

const CatalogPage = lazy(readerPages.catalog);
const SearchPage = lazy(readerPages.search);
const EntitiesPage = lazy(readerPages.entities);
const BookDetailPage = lazy(readerPages.book);
const CollectionsPage = lazy(readerPages.collections);
const DownloadsPage = lazy(readerPages.downloads);
const PersonalPage = lazy(readerPages.personal);
const TelegramBindingPage = lazy(readerPages.telegram);
const AdminShell = lazy(loadAdminShell);
const adminRoutes = adminModules.map((route) => ({ ...route, Page: lazy(route.load) }));

/**
 * Redirect legacy `?view=...&item=...` URLs into the new dual-mode React Router routes.
 */
function LegacyQueryRedirect() {
  const navigate = useNavigate();
  const { setActiveLibrary, libraries, librariesLoaded } = useApp();

  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    if (!params.size || !librariesLoaded) return;
    const view = params.get("view");
    const item = params.get("item");
    const lib = params.get("library");
    if (lib && (lib === "all" || libraries.some((l) => l.library_id === lib))) {
      setActiveLibrary(lib);
    }

    let target: string | null = null;
    if (item && UUID_RE.test(item)) {
      target = `/reader/book/${item}`;
    } else if (view === "catalog" || view === "search") {
      const q = new URLSearchParams();
      for (const k of [
        "q",
        "author_id",
        "narrator_id",
        "series_id",
        "availability",
        "listening",
        "has_audio",
        "sort",
        "page",
      ]) {
        const v = params.get(k);
        if (v) q.set(k, v);
      }
      target = `/reader/${view}${q.size ? `?${q}` : ""}`;
    } else if (view === "series" || view === "authors" || view === "narrators") {
      target = `/reader/entities/${view}`;
    } else if (view === "collection") {
      target = "/reader/collections";
    } else if (view === "downloads") {
      target = "/reader/downloads";
    } else if (view === "operations") {
      target = "/admin/overview";
    } else if (view === "plugins") {
      target = "/admin/plugins";
    } else if (view === "personal") {
      target = "/reader/personal";
    }

    if (target) {
      window.history.replaceState(window.history.state, "", window.location.pathname + window.location.hash);
      navigate(target, { replace: true });
    }
  }, [navigate, setActiveLibrary, libraries, librariesLoaded]);

  return null;
}

function RoleLandingRedirect() {
  const { profile } = useApp();
  return <Navigate to={profile?.administrator ? "/admin/overview" : "/reader"} replace />;
}

function AdminOnlyGuard({ children }: { children: React.ReactNode }) {
  const { profile } = useApp();
  return profile?.administrator ? (
    children
  ) : (
    <Navigate to={profile?.can_operate ? "/admin/catalog" : "/reader"} replace />
  );
}

function AdminIndexRedirect() {
  const { profile } = useApp();
  return <Navigate to={profile?.administrator ? "/admin/overview" : "/admin/catalog"} replace />;
}

function AdminEntry() {
  const { profile } = useApp();
  const { pathname } = useLocation();
  useEffect(() => {
    if (!profile?.administrator && !profile?.can_operate) return;
    // The requested page can download while the admin sidebar is loading.
    const section = pathname.split("/")[2] || (profile.administrator ? "overview" : "catalog");
    const route = adminRoutes.find((r) => r.path === section);
    if (route && (!route.administratorOnly || profile.administrator))
      void route.load().catch(() => undefined);
  }, [pathname, profile]);
  if (!profile?.administrator && !profile?.can_operate) return <Navigate to="/reader" replace />;
  return (
    <PageBoundary>
      <Suspense fallback={<PageLoading />}>
        <AdminShell />
      </Suspense>
    </PageBoundary>
  );
}

function NavigationEffects() {
  useResponsiveFocus();
  const { key, pathname, search } = useLocation();
  const { activeLibrary } = useApp();
  // Hash links opened directly can share the "default" history key.
  const entry = JSON.stringify([key, pathname, search, activeLibrary]);
  const offsets = useRef(new Map<string, number>());
  const type = useNavigationType();
  useLayoutEffect(() => {
    const previous = history.scrollRestoration;
    history.scrollRestoration = "manual";
    return () => {
      history.scrollRestoration = previous;
    };
  }, []);
  useLayoutEffect(() => {
    const positions = offsets.current;
    const target = type === "POP" ? (positions.get(entry) ?? 0) : 0;
    window.scrollTo(0, target);
    let cancel = () => {};
    // A paged shelf can take several requests to grow back to its old height.
    // Give each page time to arrive, but never override a new user scroll.
    if (target > window.scrollY + 1) {
      const inputs = new AbortController();
      const { signal } = inputs;
      let timeout: number;
      let height = 0;
      const resize = new ResizeObserver(() => {
        const available = document.documentElement.scrollHeight;
        if (available - window.innerHeight >= target - 1) {
          window.scrollTo(0, target);
          cancel();
        } else if (available > height) {
          height = available;
          window.clearTimeout(timeout);
          timeout = window.setTimeout(cancel, 8500);
        }
      });
      cancel = () => {
        window.clearTimeout(timeout);
        resize.disconnect();
        inputs.abort();
      };
      resize.observe(document.body);
      window.addEventListener("wheel", cancel, { passive: true, signal });
      window.addEventListener("pointerdown", cancel, { passive: true, signal });
      window.addEventListener("keydown", cancel, { signal });
    }
    return () => {
      cancel();
      positions.set(entry, window.scrollY);
      if (positions.size > 64) positions.delete(positions.keys().next().value!);
    };
  }, [entry, type]);
  return null;
}

function SignedInLinks() {
  const { notify } = useToast();
  const navigate = useNavigate();
  useEffect(() => {
    const consume = () => {
      const entry = takeTelegramLink();
      if (entry?.kind === "bind") {
        navigate(telegramBindingPath, { replace: true });
      } else if (entry) {
        const action = entry.kind === "register" ? "注册新账号" : "重设密码";
        notify("当前已登录。请在未登录的浏览器中打开链接" + action + "。", "info");
      }
      if (takeCapturedInviteLink() !== undefined)
        notify("当前已登录。请在未登录的浏览器中打开邀请链接注册新账号。", "info");
    };
    consume();
    window.addEventListener("audiobook-invite-link", consume);
    return () => window.removeEventListener("audiobook-invite-link", consume);
  }, [navigate, notify]);
  return null;
}

export default function SignedInApp() {
  return (
    <PlayerProvider>
      <HashRouter>
        <LegacyQueryRedirect />
        <NavigationEffects />
        <Routes>
          <Route path="/" element={<RoleLandingRedirect />} />

          {/* Admin Control Plane & Library Operations */}
          <Route path="/admin" element={<AdminEntry />}>
            <Route index element={<AdminIndexRedirect />} />
            {adminRoutes.map(({ path, Page, administratorOnly }) => (
              <Route
                key={path}
                path={path}
                element={
                  administratorOnly ? (
                    <AdminOnlyGuard>
                      <Page />
                    </AdminOnlyGuard>
                  ) : (
                    <Page />
                  )
                }
              />
            ))}
            <Route path="*" element={<AdminIndexRedirect />} />
          </Route>

          {/* Reader Frontstage */}
          <Route path="/reader" element={<AppShell />}>
            <Route index element={<HomePage />} />
            <Route path="catalog" element={<CatalogPage />} />
            <Route path="search" element={<SearchPage />} />
            <Route path="entities/:kind" element={<EntitiesPage />} />
            <Route path="book/:itemId" element={<BookDetailPage />} />
            <Route path="collections" element={<CollectionsPage />} />
            <Route path="downloads" element={<DownloadsPage />} />
            <Route path="personal" element={<PersonalPage />} />
            <Route path={telegramBindingPath} element={<TelegramBindingPage />} />
            <Route path="*" element={<Navigate to="/reader" replace />} />
          </Route>

          {/* Keep older shared links working. */}
          <Route path="/operations" element={<Navigate to="/admin/overview" replace />} />
          <Route path="/plugins" element={<Navigate to="/admin/plugins" replace />} />
          <Route path="/catalog" element={<Navigate to="/reader/catalog" replace />} />
          <Route path="/search" element={<Navigate to="/reader/search" replace />} />
          <Route path="/collections" element={<Navigate to="/reader/collections" replace />} />
          <Route path="/downloads" element={<Navigate to="/reader/downloads" replace />} />
          <Route path="/personal" element={<Navigate to="/reader/personal" replace />} />
          <Route path="/book/:itemId" element={<LegacyBookRedirect />} />
          <Route path="/entities/:kind" element={<LegacyEntityRedirect />} />
          <Route path="*" element={<RoleLandingRedirect />} />
        </Routes>
        <SignedInLinks />
        <TelegramBindingReminder />
        <PlayerDock />
        <FeedbackModal />
      </HashRouter>
    </PlayerProvider>
  );
}

function LegacyBookRedirect() {
  const hashPath = window.location.hash.replace(/^#/, "");
  const match = hashPath.match(/^\/book\/([^/?#]+)/);
  return <Navigate to={match ? `/reader/book/${match[1]}` : "/reader/catalog"} replace />;
}

function LegacyEntityRedirect() {
  const hashPath = window.location.hash.replace(/^#/, "");
  const match = hashPath.match(/^\/entities\/([^/?#]+)/);
  return <Navigate to={match ? `/reader/entities/${match[1]}` : "/reader/catalog"} replace />;
}
