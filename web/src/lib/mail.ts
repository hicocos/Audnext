import type { EmailFilter } from "./types";

export function emailFilterProblem({ enabled, keywords }: EmailFilter): string {
  if (Array.from(keywords).length > 4000) return "限制关键词合计不能超过 4,000 个字符。";
  const words = keywords.split(/[,，\r\n]/).map((word) => word.trim()).filter(Boolean);
  if (enabled && !words.length) return "请至少填写一个限制关键词。";
  const encoder = new TextEncoder();
  if (words.some((word) => /[\s\p{Cc}]/u.test(word) || encoder.encode(word).length > 254))
    return "每个关键词不能超过 254 字节，且不能包含空白或控制字符。";
  return "";
}

/** Mirrors the server's one-pass template expansion. Substituted values
 * are never interpreted as additional template variables. */
export function templateProblem(kind: string, variables: string[], subject: string, body: string) {
  if (!subject.trim() || Array.from(subject).length > 160) return "标题应为 1 至 160 个字符。";
  if (!body.trim() || Array.from(body).length > 4000) return "正文应为 1 至 4,000 个字符。";
  if (/\p{Cc}/u.test(subject) || /\p{Cc}/u.test(body.replace(/[\n\t]/g, "")))
    return "标题或正文中包含无法发送的特殊字符。";
  if (kind === "verify" && !body.includes("{{code}}")) return "请在验证邮件正文中保留 {{code}} 变量。";
  for (const value of [subject, body]) {
    let text = value;
    while (text.includes("{{")) {
      const start = text.indexOf("{{");
      const end = text.indexOf("}}");
      if (end < start) return "请检查变量两侧的双花括号是否成对。";
      const field = text.slice(start + 2, end);
      if (!variables.includes(field)) return "不支持变量 {{" + field + "}}。请选择下方提供的变量。";
      text = text.slice(end + 2);
    }
    if (text.includes("}}")) return "请检查变量两侧的双花括号是否成对。";
  }
  return "";
}

export function previewMail(text: string, values: Record<string, string>) {
  return text.replace(/\{\{(\w+)\}\}/g, (token, key: string) =>
    Object.hasOwn(values, key) ? values[key] : token,
  );
}
