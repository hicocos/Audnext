export const libraryViews = ["home", "catalog", "search", "series", "authors", "narrators"] as const;
export const accountViews = ["collection", "downloads", "operations", "plugins", "personal"] as const;
export const entityFilters = ["author_id", "narrator_id", "series_id"] as const;
export type LibraryView = typeof libraryViews[number];
export type AccountView = typeof accountViews[number];
export type EntityFilter = typeof entityFilters[number];
export type View = LibraryView | AccountView;

export interface LibraryRoute {
  view: View;
  library: string;
  item?: string;
  cursor?: string;
  filters: URLSearchParams;
}

const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;
const views: readonly string[] = [...libraryViews, ...accountViews];
const sorts = ["title", "relevance", "volume", "approximate"];
const states = ["available", "processing", "unavailable"];

export function readRoute(query: string): LibraryRoute {
  const params = new URLSearchParams(query);
  const active = params.get("view") ?? "";
  const library = params.get("library") || "";
  const item = params.get("item")?.toLowerCase();
  const cursor = params.get("page") || "";
  const view = views.includes(active) ? active as View : item ? "catalog" : "home";
  const filters = new URLSearchParams();
  const availability = params.get("availability") ?? "";
  if (states.includes(availability)) filters.set("availability", availability);
  if (view === "catalog" || view === "search") {
    const q = params.get("q")?.trim();
    if (q) filters.set("q", [...q].slice(0, 128).join(""));
    for (const field of entityFilters) {
      const id = params.get(field)?.toLowerCase();
      if (id && uuid.test(id)) filters.set(field, id);
    }
    const sort = params.get("sort") ?? "";
    if (sorts.includes(sort) && sort !== "title") filters.set("sort", sort);
  }
  return {
    view, library: !library || library === "all" ? library : uuid.test(library) ? library.toLowerCase() : "unavailable",
    item: item && uuid.test(item) ? item : undefined,
    cursor: cursor && [...cursor].length <= 1024 ? cursor : undefined,
    filters,
  };
}

export function routeHref(pathname: string, route: LibraryRoute): string {
  const params = new URLSearchParams();
  if (route.view !== "home") params.set("view", route.view);
  if (route.library) params.set("library", route.library);
  route.filters.forEach((value, key) => params.set(key, value));
  if (route.cursor) params.set("page", route.cursor);
  if (route.item) params.set("item", route.item);
  return params.size ? `${pathname}?${params}` : pathname;
}

export function itemQuery(library: string, filters: URLSearchParams, cursor?: string): URLSearchParams {
  const args = new URLSearchParams(filters);
  if (library !== "all") args.set("library_id", library);
  if (!args.has("sort")) args.set("sort", "title");
  if (cursor) args.set("cursor", cursor);
  return args;
}
