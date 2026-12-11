import { describeError } from "./account.js";

export type OperationRequest = <T>(path: string, method?: string, data?: object, key?: string) => Promise<T>;

export const categories: Record<string, string> = {
  playback: "播放问题", metadata: "章节或元数据错误", dispute: "内容争议", general: "一般反馈",
};
export const feedbackStates: Record<string, string> = { open: "待处理", working: "处理中", resolved: "已处理" };

export interface FeedbackRecord {
  feedback_id: string;
  item_id: string | null;
  message: string;
  source: string;
  category: string;
  status: string;
  revision: number;
  reply: string | null;
  related_request_id: string | null;
  error_code: string | null;
  media_version_id: string | null;
  created_at: string;
  updated_at: string;
}

interface Notification {
  notification_id: string;
  feedback_id: string;
  status: string;
  read_at: string | null;
}

type Context = {
  source: "detail" | "player";
  item_id: string;
  media_version_id?: string;
  error_code?: string;
  related_request_id?: string;
};

function byId<T extends HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

function feedbackText(record: FeedbackRecord): string {
  return `${record.feedback_id} · ${categories[record.category]} · ${feedbackStates[record.status]} · ${record.message}`
    + (record.reply ? ` · 处理结果：${record.reply}` : "");
}

export class FeedbackView {
  private epoch = 0;
  private context?: Context;
  private dialog = byId<HTMLDialogElement>("feedback-dialog");
  private dialogForm = byId<HTMLFormElement>("context-feedback-form");
  private feedback = byId("feedback-list");
  private notifications = byId("notification-list");
  private feedbackMore = byId<HTMLButtonElement>("more-feedback");
  private notificationMore = byId<HTMLButtonElement>("more-notifications");
  private feedbackAfter?: string;
  private noticeAfter?: string;

  constructor(private readonly request: OperationRequest) {
    byId("close-feedback-dialog").onclick = () => this.dialog.close();
    this.dialogForm.onsubmit = event => {
      event.preventDefault();
      void this.submit(this.dialogForm, byId("context-feedback-status"), this.context);
    };
    const personal = byId<HTMLFormElement>("feedback-form");
    personal.onsubmit = event => {
      event.preventDefault();
      void this.submit(personal, byId("status"));
    };
    byId("load-feedback").onclick = () => void this.loadFeedback(false);
    this.feedbackMore.onclick = () => void this.loadFeedback(true);
    byId("load-notifications").onclick = () => void this.loadNotifications(false);
    this.notificationMore.onclick = () => void this.loadNotifications(true);
  }

  clear(): void {
    this.epoch++;
    this.context = undefined;
    this.dialog.close();
    this.dialogForm.reset();
    this.feedback.replaceChildren();
    this.notifications.replaceChildren();
    this.feedbackAfter = this.noticeAfter = undefined;
    this.feedbackMore.hidden = this.notificationMore.hidden = true;
  }

  open(context: Context, title: string): void {
    this.context = context;
    this.dialogForm.reset();
    byId("feedback-context").textContent = title;
    byId("context-feedback-status").textContent = "";
    this.dialogForm.querySelector<HTMLSelectElement>("select")!.value = "metadata";
    this.dialog.showModal();
  }

  private async submit(form: HTMLFormElement, status: HTMLElement, context?: Context): Promise<void> {
    const control = form.querySelector<HTMLButtonElement>("button")!;
    if (control.disabled) return;
    control.disabled = true;
    const epoch = this.epoch;
    const data = new FormData(form);
    status.textContent = "正在提交反馈…";
    try {
      const row = await this.request<FeedbackRecord>("/me/feedback", "POST", {
        source: "personal", ...context, category: data.get("category"), message: data.get("message"),
      });
      if (epoch !== this.epoch) return;
      status.textContent = `反馈已记录，编号 ${row.feedback_id}`;
      form.reset();
    } catch (error) {
      if (epoch === this.epoch) status.textContent = describeError(error);
    } finally { control.disabled = false; }
  }

  private async loadFeedback(append: boolean): Promise<void> {
    const epoch = this.epoch;
    if (!append) this.feedback.textContent = "正在读取反馈…";
    try {
      const rows = await this.request<FeedbackRecord[]>(`/me/feedback${append && this.feedbackAfter ? "?after=" + this.feedbackAfter : ""}`);
      if (epoch !== this.epoch) return;
      if (!append) this.feedback.textContent = rows.length ? "" : "暂无反馈";
      for (const row of rows) {
        const node = document.createElement("li");
        node.textContent = feedbackText(row);
        this.feedback.append(node);
      }
      this.feedbackAfter = rows.at(-1)?.feedback_id;
      this.feedbackMore.hidden = rows.length < 50;
    } catch (error) { if (epoch === this.epoch) this.feedback.textContent = describeError(error); }
  }

  private async loadNotifications(append: boolean): Promise<void> {
    const epoch = this.epoch;
    if (!append) this.notifications.textContent = "正在读取通知…";
    try {
      const rows = await this.request<Notification[]>(`/me/notifications${append && this.noticeAfter ? "?after=" + this.noticeAfter : ""}`);
      if (epoch !== this.epoch) return;
      if (!append) this.notifications.textContent = rows.length ? "" : "暂无通知";
      for (const notice of rows) {
        const node = document.createElement("li");
        const link = document.createElement("button");
        const detail = document.createElement("p");
        link.type = "button";
        link.textContent = `${notice.read_at ? "已读" : "未读"} · 反馈 ${notice.feedback_id} · ${feedbackStates[notice.status]}`;
        link.onclick = async () => {
          if (link.disabled) return;
          link.disabled = true;
          detail.textContent = "正在读取处理结果…";
          try {
            const row = await this.request<FeedbackRecord>(`/me/feedback/${notice.feedback_id}`);
            await this.request(`/me/notifications/${notice.notification_id}/read`, "PUT");
            detail.textContent = feedbackText(row);
            link.textContent = link.textContent!.replace(/^未读/, "已读");
          } catch (error) { detail.textContent = describeError(error); }
          finally { link.disabled = false; }
        };
        node.append(link, detail);
        this.notifications.append(node);
      }
      this.noticeAfter = rows.at(-1)?.notification_id;
      this.notificationMore.hidden = rows.length < 50;
    } catch (error) { if (epoch === this.epoch) this.notifications.textContent = describeError(error); }
  }
}
