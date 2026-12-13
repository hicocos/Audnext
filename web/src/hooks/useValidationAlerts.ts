import { useEffect } from "react";

type Field = HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;
function describe(field: Field) {
  const title = field.labels?.[0]?.textContent?.trim() || field.getAttribute("aria-label") || "";
  const label = title.length > 0 && title.length <= 20 ? title : "此项";
  const issue = field.validity;
  if (issue.badInput) return "请为「" + label + "」输入有效的数字";
  if (issue.valueMissing) {
    if (field instanceof HTMLSelectElement) return "请选择" + label;
    if (field.type === "checkbox" || field.type === "radio") return "请先勾选" + label;
    return "请填写" + label;
  }
  if (field instanceof HTMLInputElement) {
    if (issue.typeMismatch && field.type === "email") return "请输入完整的邮箱地址";
    if (issue.typeMismatch && field.type === "url") return "请输入完整的网址";
    if (issue.rangeOverflow || issue.rangeUnderflow) {
      if (field.min && field.max) return label + "应在 " + field.min + " 至 " + field.max + " 之间";
      return issue.rangeOverflow ? label + "不能大于 " + field.max : label + "不能小于 " + field.min;
    }
    if (issue.stepMismatch && field.type === "number") return "请为「" + label + "」输入符合间隔要求的数字";
  }
  if (!(field instanceof HTMLSelectElement)) {
    if (issue.tooShort) return label + "至少需要 " + field.minLength + " 个字符";
    if (issue.tooLong) return label + "不能超过 " + field.maxLength + " 个字符";
  }
  return "请检查「" + label + "」的格式";
}

// Native constraint validation still stops submission. Replace the browser's
// locale-dependent bubble and focus the first bad field after disclosures open.
export function useValidationAlerts(notify: (message: string, tone: "error") => void) {
  useEffect(() => {
    let frame = 0;
    function invalid(event: Event) {
      const field = event.target;
      if (
        !(
          field instanceof HTMLInputElement ||
          field instanceof HTMLSelectElement ||
          field instanceof HTMLTextAreaElement
        ) ||
        event.defaultPrevented
      )
        return;
      event.preventDefault();
      if (frame) return;
      const message = describe(field);
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (!field.isConnected || field.validity.valid) return;
        field.focus();
        field.scrollIntoView({ block: "nearest", inline: "nearest" });
        notify(message, "error");
      });
    }
    document.addEventListener("invalid", invalid, true);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("invalid", invalid, true);
    };
  }, [notify]);
}
