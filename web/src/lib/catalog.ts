import { UUID_RE } from "./format.ts";

export const personTypes = [
  { kind: "authors", field: "author_id", name: "author_name", label: "作者" },
  { kind: "narrators", field: "narrator_id", name: "narrator_name", label: "演播者" },
] as const;
export type PersonType = (typeof personTypes)[number];

// Book details and saved links can still open a series ordered by volume.
export const entityTypes = [
  ...personTypes,
  { kind: "series", field: "series_id", name: "series_name", label: "系列" },
] as const;
export type EntityType = (typeof entityTypes)[number];
export type EntityKind = EntityType["kind"];

export const availability = {
  available: "可用",
  processing: "处理中",
  unavailable: "暂不可用",
} as const;
export const listening = {
  in_progress: "在听",
  completed: "已听完",
  not_started: "未听",
} as const;
export const recordings = { true: "有音频", false: "暂无音频" } as const;

export const sorts = { title: "书名", relevance: "相关度", volume: "卷序", approximate: "拼写容错" } as const;
export type Sort = keyof typeof sorts;

export function availableSorts(q: string, series: boolean): Sort[] {
  const values: Sort[] = q ? ["relevance", "title"] : ["title"];
  if (series) values.unshift("volume");
  if (/^[A-Za-z]{6,32}$/.test(q)) values.push("approximate");
  return values;
}

/** Only send the server's query fields. Names travel with links so filters
 * remain legible for entities beyond the first page of the index. */
export function catalogQuery(search: URLSearchParams, scope: URLSearchParams) {
  const params = new URLSearchParams(scope);
  const q = [...(search.get("q") || "").trim()].slice(0, 128).join("");
  if (q) params.set("q", q);
  const filters: { field: string; label: string }[] = [];
  for (const entity of entityTypes) {
    const id = search.get(entity.field);
    if (!id || !UUID_RE.test(id)) continue;
    params.set(entity.field, id);
    const name = search.get(entity.name)?.trim().slice(0, 160);
    filters.push({ field: entity.field, label: entity.label + " · " + (name || "已选") });
  }
  function choice(field: string, values: Record<string, string>) {
    const value = search.get(field);
    if (!value || !Object.hasOwn(values, value)) return;
    params.set(field, value);
    filters.push({ field, label: values[value] });
  }
  choice("availability", availability);
  choice("has_audio", recordings);
  choice("listening", listening);
  params.set("cards", "true");
  const options = availableSorts(q, params.has("series_id"));
  const sort = options.find((s) => s === search.get("sort")) || options[0];
  params.set("sort", sort);
  params.set("limit", "36");
  const cursor = search.get("page");
  if (cursor && cursor.length <= 1024) params.set("cursor", cursor);
  return { params, q, filters, options, sort };
}

export function linkToEntity(field: EntityType["field"], id: string, name: string) {
  const entity = entityTypes.find((e) => e.field === field)!;
  const params = new URLSearchParams({ [field]: id, [entity.name]: name });
  return "/reader/catalog?" + params;
}
