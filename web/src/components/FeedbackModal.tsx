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
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [category, setCategory] = useState(
    !context ? "general" : context.source === "player" ? "playback" : "metadata",
  );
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
        {Object.entries(FEEDBACK_CATEGORIES).map(([value, label]) => (
          <option key={value} value={value}>
            {label}
          </option>
        ))}
      </GlassSelect>
      <GlassTextarea
        label="详细说明"
        required
        readOnly={busy}
        maxLength={2000}
        placeholder="请描述遇到的问题或建议…"
        value={message}
        onChange={(e) => setMessage(e.target.value)}
      />
      {error && (
        <p role="alert" className="text-sm text-[var(--danger)]">
          {error}
        </p>
      )}
      <div className="flex items-center justify-end gap-2">
        <span className="mr-auto text-xs tabular-nums text-[var(--ink-muted)]">{message.length} / 2000</span>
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
          disabled={!message.trim()}
        >
          提交反馈
        </GlassButton>
      </div>
    </form>
  );
}
