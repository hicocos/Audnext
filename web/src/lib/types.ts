export interface Page<T> {
  items: T[];
  next_cursor: string | null;
  total_pages?: number;
  current_page?: number;
}

export interface Identity {
  user_id: string;
  device: { device_id: string };
}

export interface SiteInfo {
  setup_required?: boolean;
  telegram_bot?: string;
  telegram_registration?: boolean;
  geetest?: import("./geetest").PublicCaptcha;
  registration_email_required: boolean;
  version: number;
  name: string;
  announcement: string;
  help: string;
  contact: string;
  registration: "open" | "invite" | "closed";
  maintenance: boolean;
  web_playback: boolean;
  track_favorites?: boolean;
  collection_tracks?: boolean;
  web_download?: boolean;
  media_notice?: MediaNotice;
}

export type RegistrationMode = SiteInfo["registration"] | "maintenance" | "unavailable";

export interface Preferences {
  theme: "system" | "light" | "dark";
  font_size: number;
}

export interface Profile {
  limits: UsageLimits;
  avatar_id: string | null;
  username: string;
  administrator: boolean;
  can_scan: boolean;
  can_operate: boolean;
  preferences: Preferences;
  closure_requested_at: string | null;
  closure_decided_at: string | null;
}

export interface Library {
  library_id: string;
  name: string;
  availability: "online" | "degraded" | "offline" | "unknown";
}

export interface Device {
  created_at: string;
  device_id: string;
  name: string;
  revoked_at: string | null;
}

export interface Position {
  media_version_id: string;
  track_id: string;
  track_ms: number;
  book_ms: number;
}

export interface Track {
  track_id: string;
  ordinal: number;
  offset_ms: number;
  duration_ms: number;
  label: string | null;
}

export interface Chapter {
  chapter_id: string;
  title: string;
  start_ms: number;
  end_ms: number;
}

export interface Timeline {
  media_version_id: string;
  duration_ms: number;
  tracks: Track[];
  chapters: Chapter[];
}

export interface BookCardInfo {
  authors: string[];
  narrators: string[];
  series_volume: number | null;
  has_audio: boolean;
  favorite: boolean;
  completed: boolean;
  completion_revision?: number;
  progress_ms: number | null;
}

export interface Book {
  card?: BookCardInfo;
  media_version_id?: string | null;
  revision?: number;
  item_id: string;
  library_id: string;
  title: string;
  duration_ms: number | null;
  cover: { url: string } | null;
  availability: "available" | "processing" | "unavailable";
}

export interface Entity {
  id: string;
  name: string;
  volume?: number | null;
  sequence?: string | null;
}

export interface BookDetail extends Book {
  bibliography?: { subtitle?: string };
  revision: number;
  work_id: string;
  description: string | null;
  media_version_id: string | null;
  timeline: Timeline | null;
  status_reason: string;
  favorite: boolean;
  permissions: { play: boolean; download: boolean; edit: boolean; publish: boolean };
  authors: Entity[];
  narrators: Entity[];
  series: Entity[];
  aliases: string[];
  tags: string[];
}

export interface RecentItem extends CollectionEntry {
  position: Position;
  revision: number;
}

export interface RecentlyAddedBook extends Book {
  authors: Entity[];
  first_media_version_at: string;
}

export interface ContinueSeriesBook extends Book {
  authors: Entity[];
  series_id: string;
  series_name: string;
  series_volume: number;
}

export interface LibraryHome {
  library_id: string | null;
  counts: { readable_items: number; in_progress_items: number; completed_items: number };
  recently_added: RecentlyAddedBook[];
  continue_series: ContinueSeriesBook[];
}

export interface EntityAvatar {
  avatar_id: string;
  url: string | null;
}

export interface EntityRow {
  entity_id: string;
  avatar?: EntityAvatar;
  name: string;
  item_count: number;
}

export interface CollectionEntry {
  source_track_id?: string;
  track?: Track;
  media_version_id?: string;
  track_current?: boolean;
  preview?: {
    cover_url: string | null;
    duration_ms: number | null;
    has_audio: boolean;
    playable: boolean;
    version_matches?: boolean;
  };
  item_id: string;
  title: string;
}

export interface Collection {
  collection_id: string;
  revision: number;
  name: string | null;
  items: CollectionEntry[];
  item_count?: number;
  track_count?: number;
  contains_item?: boolean;
}

export interface Completion {
  revision: number;
  completed: boolean;
}

export interface Bookmark {
  bookmark_id: string;
  revision: number;
  position: Position;
  note: string;
}

export type ProgressChoice = { choice: "current" | "branch" } | { choice: "position"; position: Position };

export interface SyncConflict {
  conflict_id: string;
  item_id: string;
  state: "pending" | "resolved";
  reasons: string[];
  branch_position: Position;
  current: { revision: number; position: Position | null };
  current_media_version_id: string | null;
}

export interface HistoryEntry {
  event_id: string;
  interval_start: Position;
  position: Position;
  listened_ms: number;
  client_at: string | null;
  committed_at: string;
}

export type MembershipStatus = "permanent" | "active" | "grace" | "expired";

export interface MembershipTerm {
  membership_status: MembershipStatus;
  membership_expires_at: string | null;
  grace_ends_at: string | null;
}

export interface RewardRules {
  checkin_points: number;
  streak_bonus: number;
  listen_minutes: number;
  listen_points: number;
  weekly_bonus: number;
  week_discount: number;
  month_discount: number;
  year_discount: number;
}

export interface RewardProgress {
  day: string;
  checked_in: boolean;
  streak: number;
  listened_ms: number;
  week: number[];
  listening_claimed: boolean;
  listening_days: number;
}

export interface PointsPolicy {
  enabled: boolean;
  points_per_day: number;
  rewards?: RewardRules;
}

export interface PointsReceipt {
  idempotency_key: string;
  kind: "adjust" | "renew" | "extend" | "checkin" | "listening";
  delta: number;
  balance_after: number;
  days: number | null;
  reason: string | null;
  membership_expires_at: string | null;
  grace_ends_at: string | null;
  created_at: string;
}

export interface MembershipInfo extends PointsPolicy, MembershipTerm {
  progress?: RewardProgress;
  balance: number;
  items: PointsReceipt[];
}

export interface ReaderEmail {
  email: string | null;
  pending_email: string | null;
  enabled: boolean;
  delivery_available: boolean;
}

export interface EmailFilter {
  enabled: boolean;
  mode: "allowlist" | "blocklist";
  keywords: string;
}

export interface SmtpSettings {
  registration_email_required: boolean;
  email_filter: EmailFilter;
  enabled: boolean;
  from_address: string;
  host: string;
  port: number;
  security: "tls" | "starttls";
  auth: boolean;
  username: string;
  password_set: boolean;
}

export interface MailTemplate {
  kind: string;
  label: string;
  subject: string;
  body: string;
  default_subject: string;
  default_body: string;
  customized: boolean;
  variables: string[];
  samples: Record<string, string>;
}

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

export interface NotificationDelivery {
  notification_id: string;
  feedback_revision?: number;
  created_at?: string;
  state: string;
  attempts: number;
  error_code: string | null;
  due_at: string | null;
}

export interface AdminFeedback extends FeedbackRecord {
  title: string | null;
  library_id: string | null;
  job_id: string | null;
  delivery?: NotificationDelivery | null;
}

export interface AdminRules {
  version: number;
  name: string;
  announcement: string;
  help: string;
  contact: string;
  registration: "closed" | "invite" | "open";
  maintenance: boolean;
  default_group_id: string;
  scanner_parse_subtitle: boolean;
}

export interface UsageLimits {
  device_limit: number;
  playback_limit: number;
  download_limit: number;
  download_seconds: number;
  scan_queue: number;
  transcode_queue: number;
  sync_batch: number;
  admin_batch: number;
}

export interface InAppNotification {
  created_at: string;
  notification_id: string;
  feedback_id: string;
  status: string;
  read_at: string | null;
}

export interface Grant {
  library_id: string;
  can_read: boolean;
  can_play: boolean | null;
  can_download: boolean;
  download_group_member: boolean;
  can_edit: boolean | null;
  can_manage: boolean;
  can_publish: boolean | null;
}

export interface Member extends Partial<MembershipTerm> {
  telegram_binding?: string | null;
  telegram_frozen?: boolean;
  telegram_frozen_at?: string;
  telegram_missing?: number;
  telegram_delete_at?: string | null;
  telegram_check_failed?: boolean;
  user_id: string;
  username: string;
  administrator: boolean;
  disabled_at: string | null;
  closure_requested_at: string | null;
  closure_decided_at: string | null;
  devices: number;
  active_playback: number;
  active_downloads: number;
  grants: Grant[];
  individual_grants?: Grant[];
  groups?: { group_id: string; name: string }[];
}

export interface GroupGrant {
  library_id: string;
  library_name?: string;
  read: boolean;
  play: boolean;
  download: boolean;
  edit: boolean;
  manage: boolean;
  publish: boolean;
}

export interface AccessGroup {
  is_default: boolean;
  registration_default: boolean;
  limits: UsageLimits & { revision: number };
  group_id: string;
  name: string;
  description: string;
  revision: number;
  member_count: number;
  pending_invites: number;
  updated_at: string;
  grants: GroupGrant[];
}

export interface InviteProgress {
  batch_id: string;
  quantity: number;
  generated: number;
}

export interface InviteBatch extends InviteProgress {
  active: number;
  used: number;
  revoked: number;
  joined: number;
  pending: boolean;
  mine: boolean;
  note: string;
  membership_days: number | null;
  created_at: string;
  library_id: string | null;
  library_name: string | null;
  group_id: string | null;
  group_name: string | null;
}

export type InviteStatus = "active" | "used" | "revoked";

export interface Invite {
  invite_id: string;
  position: number;
  status: InviteStatus;
  code: string | null;
  uses: number;
  max_uses: number;
  username: string | null;
  redeemed_at: string | null;
}

export interface InviteRedemption {
  user_id: string;
  username: string | null;
  redeemed_at: string;
}

export interface AuditEvent {
  actor_name?: string | null;
  subject_name?: string | null;
  routine?: boolean;
  event_id: number;
  action: string;
  occurred_at: string;
  subject: string | null;
  actor: string | null;
  details: Record<string, unknown>;
}

export interface ScanAutomation {
  revision: number;
  enabled: boolean;
  debounce_seconds: number;
  reconcile_seconds: number | null;
  worker_interval_seconds: number | null;
  local_scans: boolean;
  paused: boolean;
  cleanup: { pending_runs: number; pending_entries: number; oldest_ended_at: string | null };
}

export interface ScanRoot {
  pending?: {
    pending_paths: number;
    last_change_at: string;
    pending_since: string;
    next_check_at: string;
    deferrals: number;
  } | null;
  root_id: string;
  path: string;
  availability: string;
  coverage: string;
  configured_at: string;
  reconciled_at: string | null;
  item_count: number;
}

export interface ScanBindings {
  automatic?: boolean;
  library_id: string;
  items: ScanRoot[];
  active_job: string | null;
  can_bind: boolean;
}

export interface ScanDirectory {
  base: string;
  path: string;
  absolute_path: string;
  pin: string;
  overlap: string | null;
  items: { name: string; overlap: string | null }[];
  audio_files: number;
  truncated: boolean;
  total_pages?: number;
  next_cursor?: string | null;
}

export type MetadataSource =
  "folderStructure" | "audioMetatags" | "nfoFile" | "txtFiles" | "opfFile" | "absMetadata";

export interface ScanPolicy {
  review_new_items: boolean;
  metadata_precedence: MetadataSource[];
}

export interface OpLibrary extends ScanPolicy {
  item_count?: number;
  root_count?: number;
  library_id: string;
  name: string;
  availability: string;
  manage: boolean;
  edit: boolean;
  publish: boolean;
}

export interface OpItem {
  cover_url?: string | null;
  item_id: string;
  library_id: string;
  title: string;
  revision: number;
  status: string;
  health: string;
  publication: string;
  can_edit: boolean;
  can_publish: boolean;
  can_manage: boolean;
  fields: Record<string, string | string[] | null>;
  base_fields: Record<string, string | string[] | null>;
  base_sources: Record<string, string>;
  overrides: Record<string, string | string[] | null>;
  missing_fields: string[];
  duplicate_candidate: boolean;
  scan_state: string | null;
  error_code: string | null;
  source_reachability: string;
  scan_coverage: string;
  media_verified: boolean;
  has_audio?: boolean;
  media_version_id: string | null;
  playback_fault: { error_code: string; request_id: string | null; observed_at: string } | null;
}

export interface Job {
  automatic?: boolean;
  unchanged?: boolean;
  local_count?: number;
  reconciled_by?: string;
  root_id?: string;
  target_id?: string | null;
  job_id: string;
  library_id: string | null;
  submitted_at: string;
  attempt_count: number;
  max_attempts: number;
  retry_of_job_id: string | null;
  retry?: { job_id: string; state: string };
  type: string;
  state: string;
  newest_error_code: string | null;
  generation: number;
  progress: { processed: number; total: number | null; unit: string };
  started_at: string | null;
  ended_at: string | null;
  scan_counts: {
    enumerated: number;
    probe_calls: number;
    cache_hits: number;
    catalog_writes: number;
    walked_entries?: number;
    books?: { available: number; pending: number; invalid: number };
  };
}

export interface JobAttempt {
  generation: number;
  started_at: string;
  ended_at: string | null;
  outcome: string | null;
  error_code: string | null;
  processes_reaped: boolean;
}

export interface ScanDiagnostics {
  root_id: string;
  generation: number;
  coverage: string;
  walked_entries: number;
  inventory_slices: number;
  reused_entries: number;
  enumeration_buffer_peak: number;
  files: { path: string; code: string | null; state: string }[];
  next_file_after: number | null;
  file_pages?: number;
  root_pages?: number;
  more_roots: boolean;
}

export interface ListeningTotals {
  listeners: number;
  books: number;
  listened_ms: number;
}

export interface ListeningReport {
  as_of: string;
  days: 1 | 7 | 30;
  time_zone: string;
  start_date?: string;
  previous_as_of?: string;
  previous?: ListeningTotals;
  previous_series?: (ListeningTotals & { label: string })[];
  totals: ListeningTotals;
  series: (ListeningTotals & { label: string })[];
  top: {
    item_id: string;
    library_id: string;
    title: string;
    listeners: number;
    listened_ms: number;
  }[];
}

export interface AdminOverview {
  as_of: string;
  content: {
    total: number;
    playable: number;
    hidden: number;
    without_audio: number;
    ready: number;
    verified_versions: number;
    playback_unavailable: number;
    missing: number;
    invalid: number;
  };
  accounts: Record<string, number>;
  feedback_pending: number;
  scan_automation?: ScanAutomation;
  scan_roots: { waiting?: number; offline: number; interrupted: number; total?: number; unbound?: number };
  paused: boolean;
  worker_claiming: boolean;
  schema: number;
  release: string | null;
  activity: {
    window_seconds: number;
    online_window_seconds: number;
    online: number;
    active_users: number;
    active_playback_leases: number;
    listened_ms: number;
  };
  running: {
    job_id: string;
    kind: string;
    library: string | null;
    state: string;
    progress: Job["progress"];
  }[];
  queues: { kind: string; state: string; count: number; oldest_wait_seconds: number | null }[];
  space: Record<string, { state: string; available_bytes?: number; total_bytes?: number }>;
  backup: {
    state: string;
    recoverable_at?: string;
    checked_at?: string;
    last_success_at?: string;
    last_restore_verified_at?: string;
    last_run_id?: string;
    backup_outcome?: string;
    restore_outcome?: string;
  };
  requests: {
    routes: Record<string, { success: number; client_error: number; rejected: number; error: number }>;
  };
}

export type MediaChannel = "web" | "public_api" | "app" | "bound_app" | "audiobookshelf";

export interface MediaNotice {
  message: string;
  open_url: string;
  download_url: string;
  description?: string;
  open_label?: string;
  download_label?: string;
  android_url?: string;
  ios_url?: string;
  qr_mode?: "download" | "book" | "none";
  home_action?: "details" | "app";
}

export interface PluginReadiness {
  revision: string;
  app_listener: boolean;
  web_playback: boolean;
  web_download: boolean;
  recent_playback: boolean;
  sessions_to_close: number;
  leases_to_release: number;
  active_transfers: number;
  needs_confirmation: boolean;
  conflict: string | null;
}

export interface PluginMedia {
  playback: MediaChannel[];
  download: MediaChannel[];
  active_session: boolean;
  message: string;
}

export interface PluginPackage {
  media?: PluginMedia;
  id: string;
  name: string;
  description: string;
  author: string;
  version: string;
  digest: string;
  permissions: string[];
  endpoints: { name: string; limit: number; fields: { name: string; source: string }[] }[];
}

export interface InstalledPlugin extends PluginPackage {
  settings?: MediaNotice & { downloads_disabled?: boolean };
  revision: string;
  enabled: boolean;
  installed_at?: string;
  updated_at?: string;
}

export interface PluginInspection {
  package: PluginPackage;
  installed: InstalledPlugin | null;
  action: "install" | "update" | "unchanged" | "version_conflict" | "permission_conflict";
  needs_confirmation?: boolean;
  expansion?: { playback: MediaChannel[]; download: MediaChannel[]; removes_session_check: boolean };
  file_digest?: string;
  verified_digest?: boolean;
  file_bytes?: number;
  manifest_path?: string;
}

export interface FeedbackContextPayload {
  source: "detail" | "player";
  item_id: string;
  media_version_id?: string;
  error_code?: string;
  related_request_id?: string;
  title: string;
}

export type AccountRequestFn = <T>(
  path: string,
  method?: string,
  data?: object,
  key?: string,
  signal?: AbortSignal,
  ifMatch?: string,
) => Promise<T>;
