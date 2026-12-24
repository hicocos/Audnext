import { loadModuleOnce } from "./lib/assets";

// Shared by the router and the initial navigation. These functions only load
// immutable static files. Account data is always requested by the mounted page.
export const readerPages = {
  search: () => import("@/pages/SearchPage").then((m) => ({ default: m.SearchPage })),
  catalog: () => import("@/pages/CatalogPage").then((m) => ({ default: m.CatalogPage })),
  entities: () => import("@/pages/EntitiesPage").then((m) => ({ default: m.EntitiesPage })),
  book: () => import("@/pages/BookDetailPage").then((m) => ({ default: m.BookDetailPage })),
  collections: () => import("@/pages/CollectionsPage").then((m) => ({ default: m.CollectionsPage })),
  downloads: () => import("@/pages/DownloadsPage").then((m) => ({ default: m.DownloadsPage })),
  personal: () => import("@/pages/PersonalPage").then((m) => ({ default: m.PersonalPage })),
  telegram: () => import("@/pages/TelegramBindingPage").then((m) => ({ default: m.TelegramBindingPage })),
};

export const loadAdminShell = () =>
  import("@/components/layout/AdminShell").then((m) => ({ default: m.AdminShell }));

const operatorPages = new Set(["jobs", "catalog"]);
const adminPages = {
  overview: () => import("@/pages/admin/AdminOverviewPage").then((m) => ({ default: m.AdminOverviewPage })),
  jobs: () => import("@/pages/admin/AdminJobsPage").then((m) => ({ default: m.AdminJobsPage })),
  audit: () => import("@/pages/admin/AdminAuditPage").then((m) => ({ default: m.AdminAuditPage })),
  catalog: () => import("@/pages/admin/AdminCatalogPage").then((m) => ({ default: m.AdminCatalogPage })),
  users: () => import("@/pages/admin/AdminUsersPage").then((m) => ({ default: m.AdminUsersPage })),
  groups: () => import("@/pages/admin/AdminGroupsPage").then((m) => ({ default: m.AdminGroupsPage })),
  invites: () => import("@/pages/admin/AdminInvitesPage").then((m) => ({ default: m.AdminInvitesPage })),
  messages: () => import("@/pages/admin/AdminMessagesPage").then((m) => ({ default: m.AdminMessagesPage })),
  feedback: () => import("@/pages/admin/AdminFeedbackPage").then((m) => ({ default: m.AdminFeedbackPage })),
  settings: () => import("@/pages/admin/AdminSettingsPage").then((m) => ({ default: m.AdminSettingsPage })),
  points: () => import("@/pages/admin/AdminPointsPage").then((m) => ({ default: m.AdminPointsPage })),
  telegram: () => import("@/pages/admin/AdminTelegramPage").then((m) => ({ default: m.AdminTelegramPage })),
  geetest: () => import("@/pages/admin/AdminGeetestPage").then((m) => ({ default: m.AdminGeetestPage })),
  mail: () => import("@/pages/admin/AdminMailPage").then((m) => ({ default: m.AdminMailPage })),
  plugins: () => import("@/pages/admin/AdminPluginsPage").then((m) => ({ default: m.AdminPluginsPage })),
};

export const adminModules = Object.entries(adminPages).map(([path, load]) => ({
  path,
  load: loadModuleOnce(load),
  administratorOnly: !operatorPages.has(path),
}));
