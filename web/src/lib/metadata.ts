export const descriptionHint = "支持纯文本和 HTML，可使用段落、小标题、加粗、列表和引用。";

/** PATCH /items/{id}/metadata uses names for entity edits and the original
 * field identifiers for clearing overrides. The two sets are not interchangeable. */
const writeKeys: Record<string, string> = {
  authors: "author_names",
  narrators: "narrator_names",
  series: "series_names",
};
export function metadataWriteKey(key: string) {
  return writeKeys[key] ?? key;
}

export function parseValues(value: string, separators: RegExp = /\r?\n/) {
  return [
    ...new Set(
      value
        .split(separators)
        .map((v) => v.trim())
        .filter(Boolean),
    ),
  ];
}

export function validateMetadata(fields: Record<string, unknown>) {
  for (const [field, value] of Object.entries(fields)) {
    if (typeof value === "string" && field === "title" && (!value.trim() || Array.from(value).length > 512)) {
      return "书名应为 1 至 512 个字符";
    }
    if (Array.isArray(value)) {
      const limit = field === "tags" ? 128 : 256;
      if (value.length > 64) return "每个字段最多可填写 64 项";
      if (value.some((v) => Array.from(v).length > limit))
        return (field === "tags" ? "每个标签" : "每项内容") + "最多 " + limit + " 个字符";
    }
  }
  return "";
}

export interface FieldDraft {
  action: "keep" | "lock" | "clear";
  value: string;
}

export function buildOverrides(drafts: Record<string, FieldDraft>) {
  const fields: Record<string, string | string[] | null> = {};
  const clear_overrides: string[] = [];
  for (const [key, draft] of Object.entries(drafts)) {
    if (draft.action === "clear") clear_overrides.push(key);
    if (draft.action === "lock") {
      const input = draft.value.trim();
      fields[metadataWriteKey(key)] =
        key === "title" ? input : key === "description" ? input || null : parseValues(input);
    }
  }
  return { fields, clear_overrides };
}
