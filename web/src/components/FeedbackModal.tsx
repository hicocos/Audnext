import { useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { FEEDBACK_CATEGORIES } from "@/lib/format";
import type { FeedbackContextPayload, FeedbackRecord } from "@/lib/types";
import { GlassButton, GlassModal, GlassSelect, GlassTextarea } from "@/components/glass";

export function FeedbackModal() {
  const { feedbackContext, closeFeedback } = useApp();
  if (!feedbackContext) return null;
  return (
    <GlassModal
      open
      onClose={closeFeedback}
      title={feedbackContext.source === "player" ? "播放反馈" : "书目反馈"}
      subtitle={feedbackContext.title}
      size="sm"
    >
      <FeedbackComposer
        key={feedbackContext.item_id + feedbackContext.source}
        context={feedbackContext}
        onClose={closeFeedback}
        onSent={closeFeedback}
      />
    </GlassModal>
  );
}

export function FeedbackComposer({
  context,
  onClose,
  onSent,
}: {
  context?: FeedbackContextPayload;
  onClose?: () => void;
  onSent: (row: FeedbackRecord) => void;
}) {
  const { accountRequest, site } = useApp();
  const { notify } = useToast();
  const [category, setCategory] = useState(
    !context ? "general" : context.source === "player" ? "playback" : "metadata",
  );
  const book = !context && category === "request";
  const limit = book ? 1200 : 2000;
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const submit = async () => {
    if (busy || !message.trim()) return;
    setBusy(true);
    setError("");
    try {
      const row = await accountRequest<FeedbackRecord>("/me/feedback", "POST", {
        source: context?.source ?? "personal",
        item_id: context?.item_id,
        media_version_id: context?.media_version_id,
        error_code: context?.error_code,
        related_request_id: context?.related_request_id,
        category,
        message: message.trim(),
      });
      notify("反馈已提交，可在消息与反馈中查看回复", "success");
      setMessage("");
      onSent(row);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
      className="space-y-4"
    >
      <GlassSelect
        label="反馈类型"
        value={category}
        disabled={busy}
        onChange={(e) => setCategory(e.target.value)}
      >
        {Object.entries(FEEDBACK_CATEGORIES)
          .filter(([value]) => value !== "request" || (!context && site?.book_requests))
          .map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
      </GlassSelect>
      <GlassTextarea
        label={book ? "作品信息" : "详细说明"}
        required
        readOnly={busy}
        maxLength={limit}
        placeholder={
          book ? "第一行填写书名，另起一行补充作者、演播者、版本或链接。" : "请描述遇到的问题或建议…"
        }
        value={message}
        onChange={(e) => setMessage(e.target.value)}
      />
      {book && (
        <p className="text-sm text-[var(--ink-secondary)]">
          可同时提交 3 张待处理工单。授权管理员可以在 Telegram 处理，请勿填写个人联系方式。
        </p>
      )}
      {error && (
        <p role="alert" className="text-sm text-[var(--danger)]">
          {error}
        </p>
      )}
      <div className="flex items-center justify-end gap-2">
        <span className="mr-auto text-xs tabular-nums text-[var(--ink-muted)]">
          {message.length} / {limit}
        </span>
        {onClose && (
          <GlassButton variant="ghost" onClick={onClose}>
            取消
          </GlassButton>
        )}
        <GlassButton
          type="submit"
          variant="tinted"
          loading={busy}
          pendingLabel="提交中"
          disabled={!message.trim() || message.length > limit}
        >
          {book ? "提交求书" : "提交反馈"}
        </GlassButton>
      </div>
    </form>
  );
}
