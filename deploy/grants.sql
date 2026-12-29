-- Run as the migration owner after applying the embedded migrations.
-- psql -v ON_ERROR_STOP=1 -v api_role=ab_api -v worker_role=ab_worker -f deploy/grants.sql
BEGIN;
-- Imports made with pg_restore --no-privileges must also preserve the
-- owner-only boundary on this invoker helper (schema 31 and newer).
SELECT to_regprocedure('public.erase_reader_account(uuid)') IS NOT NULL AS have_erase_reader \gset
\if :have_erase_reader
REVOKE ALL ON FUNCTION public.erase_reader_account(uuid) FROM PUBLIC, :"api_role", :"worker_role";
\endif
GRANT USAGE ON SCHEMA public TO :"api_role", :"worker_role";
GRANT SELECT ON _sqlx_migrations TO :"api_role", :"worker_role";
GRANT SELECT ON users, libraries, library_grants TO :"api_role";
GRANT SELECT, INSERT, UPDATE (revoked_at) ON devices, credential_families TO :"api_role";
GRANT SELECT, INSERT, UPDATE (consumed_at) ON credentials TO :"api_role";
GRANT USAGE ON TYPE credential_transport TO :"api_role";
GRANT SELECT ON library_roots TO :"api_role";
GRANT SELECT ON scan_locations TO :"api_role";
GRANT SELECT ON media_versions TO :"api_role";
GRANT SELECT ON media_tracks TO :"api_role";
SELECT to_regclass('public.media_source_versions') IS NOT NULL AS source_audio \gset
\if :source_audio
GRANT SELECT ON media_track_access,media_source_versions,media_source_tracks TO :"api_role", :"worker_role";
GRANT UPDATE (unavailable) ON media_source_versions TO :"api_role";
GRANT INSERT, UPDATE, DELETE ON media_source_versions,media_source_tracks TO :"worker_role";
\endif
GRANT SELECT ON media_chapters TO :"api_role";
GRANT SELECT ON media_covers TO :"api_role";
GRANT SELECT ON scan_workers TO :"api_role";
GRANT SELECT, UPDATE (title,title_key,search_fields,overrides,revision) ON catalog_items TO :"api_role";
GRANT SELECT, INSERT, UPDATE (name) ON named_entities TO :"api_role";
GRANT SELECT, INSERT, DELETE ON item_entities TO :"api_role";
SELECT to_regclass('public.entity_avatars') IS NOT NULL AS have_entity_avatars \gset
\if :have_entity_avatars
GRANT SELECT, INSERT (entity_id,jpeg,image_url), UPDATE (avatar_id,jpeg,image_url), DELETE
    ON entity_avatars TO :"api_role";
\endif
GRANT SELECT, INSERT, UPDATE (state,ended_at) ON scan_jobs TO :"api_role";
GRANT SELECT, INSERT ON catalog_receipts TO :"api_role";
GRANT SELECT, INSERT, UPDATE (added_at), DELETE ON user_shelf TO :"api_role";
SELECT to_regclass('public.user_track_favorites') IS NOT NULL AS have_track_favorites \gset
\if :have_track_favorites
GRANT SELECT, INSERT, DELETE ON user_track_favorites TO :"api_role";
\endif
GRANT SELECT, UPDATE (availability) ON libraries TO :"worker_role";
GRANT SELECT, UPDATE (generation,availability,reconciled_at) ON library_roots TO :"worker_role";
GRANT SELECT, INSERT, UPDATE (title,title_key,search_fields,metadata,version_id,cover_id,availability,revision) ON catalog_items TO :"worker_role";
GRANT SELECT, INSERT, UPDATE (name) ON named_entities TO :"worker_role";
GRANT SELECT, INSERT, DELETE ON item_entities TO :"worker_role";
GRANT SELECT, INSERT ON media_versions TO :"worker_role";
GRANT SELECT, INSERT ON media_contents TO :"worker_role";
GRANT SELECT, INSERT ON media_tracks TO :"worker_role";
GRANT SELECT, INSERT ON media_chapters TO :"worker_role";
GRANT SELECT, INSERT ON media_covers TO :"worker_role";
GRANT SELECT, INSERT, UPDATE ON scan_locations TO :"worker_role";
GRANT INSERT ON scan_location_history TO :"worker_role";
GRANT SELECT, INSERT ON scan_file_cache TO :"worker_role";
GRANT SELECT, INSERT, UPDATE (state,started_at,ended_at,generation,processed,total,error_code,enumerated,cache_hits,probe_calls,catalog_writes,coverage) ON scan_jobs TO :"worker_role";
GRANT SELECT, INSERT, UPDATE (state) ON scan_runs TO :"worker_role";
SELECT EXISTS (
    SELECT 1 FROM pg_attribute
    WHERE attrelid = 'public.scan_runs'::regclass
      AND attname = 'file_diagnostics' AND NOT attisdropped
) AS scan_file_diagnostics \gset
\if :scan_file_diagnostics
GRANT UPDATE (file_diagnostics) ON scan_runs TO :"worker_role";
\endif
GRANT SELECT, INSERT, UPDATE (claiming_until), DELETE ON scan_workers TO :"worker_role";
GRANT SELECT ON media_formats TO :"api_role", :"worker_role";
GRANT INSERT, UPDATE(content_type) ON media_formats TO :"worker_role";
GRANT SELECT, INSERT ON playback_sessions, user_progress, user_completion, user_bookmarks,
    playback_batches, playback_events, playback_conflicts TO :"api_role";
GRANT UPDATE ON playback_sessions, user_progress, user_completion, user_bookmarks TO :"api_role";
SELECT to_regclass('archived_playback_receipts') IS NOT NULL AS have_archived_playback_receipts \gset
\if :have_archived_playback_receipts
GRANT SELECT ON archived_playback_receipts TO :"api_role";
\endif
SELECT to_regclass('public.user_skip_settings') IS NOT NULL AS have_skip_settings \gset
\if :have_skip_settings
GRANT SELECT, INSERT, UPDATE (revision, intro_seconds, outro_seconds) ON user_skip_settings TO :"api_role";
\endif
GRANT DELETE ON user_bookmarks TO :"api_role";
-- These grants also work when provisioning a historical schema.
SELECT to_regclass('public.playback_branch_progress') IS NOT NULL AS playback_branch_progress \gset
\if :playback_branch_progress
GRANT SELECT, INSERT, UPDATE (next_sequence,last_position,base_revision,conflict_id) ON playback_branch_progress TO :"api_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='playback_branch_progress' AND column_name='branch_mode') AS offline_sync \gset
\if :offline_sync
GRANT UPDATE (branch_mode) ON playback_branch_progress TO :"api_role";
GRANT UPDATE (candidate) ON playback_conflicts TO :"api_role";
\endif
SELECT to_regclass('public.scan_attempts') IS NOT NULL AS scan_execution \gset
\if :scan_execution
GRANT SELECT ON scan_attempts TO :"api_role";
GRANT SELECT, INSERT, UPDATE (heartbeat_at,lease_until,ended_at,outcome,error_code,recovery_reason,reaped_at,reap_evidence,counts)
    ON scan_attempts TO :"worker_role";
GRANT SELECT, UPDATE (storage_id) ON scan_limits TO :"worker_role";
GRANT UPDATE (available_at,worker_id,slot,lease_until,heartbeat_at,result) ON scan_jobs TO :"worker_role";
\endif
SELECT to_regclass('public.scan_object_claims') IS NOT NULL AS scan_object_claims \gset
\if :scan_object_claims
GRANT SELECT, INSERT, DELETE ON scan_object_claims TO :"worker_role";
\endif
SELECT to_regclass('public.derived_outputs') IS NOT NULL AS derived_cache \gset
\if :derived_cache
GRANT SELECT, INSERT, UPDATE (used_at,detached) ON derived_outputs TO :"api_role";
GRANT SELECT ON derived_files TO :"api_role";
GRANT SELECT, UPDATE (snapshot_id,coverage_ms,retired_at) ON derived_outputs TO :"worker_role";
GRANT SELECT, INSERT, DELETE, UPDATE (superseded_at) ON derived_files TO :"worker_role";
GRANT SELECT, INSERT, DELETE ON derived_staging TO :"worker_role";
GRANT SELECT, UPDATE (published_bytes,published_files,staged_bytes,staged_files)
    ON derived_usage TO :"worker_role";
GRANT SELECT (session_id,user_id,device_id,item_id,target_job_id,active_until,sync_deadline_at,closed)
    ON playback_sessions TO :"worker_role";
GRANT SELECT (user_id,library_id,can_read) ON library_grants TO :"worker_role";
GRANT SELECT (device_id,revoked_at) ON devices TO :"worker_role";
GRANT UPDATE (result_artifact_ids) ON scan_jobs TO :"worker_role";
\endif
-- Account operations are present from migration 15.
SELECT to_regclass('public.site_rules') IS NOT NULL AS account_operations \gset
\if :account_operations
GRANT INSERT (username,password_hash), UPDATE (password_hash,disabled_at,preferences,closure_requested_at,closure_decided_at) ON users TO :"api_role";
GRANT INSERT, UPDATE ON library_grants TO :"api_role";
GRANT UPDATE (hidden) ON catalog_items TO :"api_role";
GRANT SELECT, UPDATE (version,name,announcement,help,contact,registration,maintenance)
    ON site_rules TO :"api_role";
SELECT EXISTS (SELECT FROM pg_attribute WHERE attrelid='public.site_rules'::regclass
    AND attname='default_group_id' AND NOT attisdropped) AS have_default_group \gset
\if :have_default_group
GRANT UPDATE (default_group_id) ON site_rules TO :"api_role";
\else
GRANT UPDATE (default_library,default_download) ON site_rules TO :"api_role";
\endif
SELECT to_regclass('public.access_group_limits') IS NOT NULL AS have_group_limits \gset
\if :have_group_limits
GRANT SELECT, UPDATE (revision,device_limit,playback_limit,download_limit,download_seconds,
    scan_queue,transcode_queue,sync_batch,admin_batch) ON access_group_limits TO :"api_role";
REVOKE ALL ON FUNCTION account_limits(uuid) FROM PUBLIC, :"worker_role";
GRANT EXECUTE ON FUNCTION account_limits(uuid) TO :"api_role";
GRANT SELECT ON automatic_scan_limits TO :"worker_role";
\else
GRANT UPDATE (device_limit,playback_limit,download_limit,download_seconds,scan_queue,transcode_queue,
    sync_batch,admin_batch) ON site_rules TO :"api_role";
\endif
SELECT to_regclass('public.site_messages') IS NOT NULL AS have_site_messages \gset
\if :have_site_messages
REVOKE ALL ON FUNCTION forget_site_messages() FROM PUBLIC, :"api_role", :"worker_role";
GRANT SELECT, INSERT, UPDATE (recalled_at, recalled_by) ON site_messages TO :"api_role";
GRANT SELECT, INSERT, UPDATE (read_at, dismissed) ON site_message_recipients TO :"api_role";
GRANT SELECT ON account_inbox TO :"api_role";
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='site_messages' AND column_name='include_future_users') AS have_future_users \gset
\if :have_future_users
REVOKE ALL ON FUNCTION deliver_site_messages_on_signup() FROM PUBLIC, :"api_role", :"worker_role";
GRANT UPDATE (include_future_users, future_users_revision) ON site_messages TO :"api_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='site_messages' AND column_name='removed_at') AS have_message_removal \gset
\if :have_message_removal
REVOKE ALL ON FUNCTION clear_removed_site_message() FROM PUBLIC, :"api_role", :"worker_role";
GRANT UPDATE (removed_at) ON site_messages TO :"api_role";
\endif
\endif
GRANT SELECT, INSERT ON account_events, feedback TO :"api_role";
GRANT SELECT, INSERT, UPDATE (uses,revoked_at) ON invitations TO :"api_role";
SELECT to_regclass('public.abs_local_sessions') IS NOT NULL AS have_abs_listening \gset
\if :have_abs_listening
GRANT SELECT, INSERT, DELETE ON abs_hidden_series TO :"api_role";
GRANT SELECT, INSERT, UPDATE (book_ms,listened_ms,updated_at) ON abs_local_sessions TO :"api_role";
\endif
GRANT SELECT, INSERT, DELETE ON account_tokens, download_leases TO :"api_role";
GRANT UPDATE (expires_at) ON download_leases TO :"api_role";
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='download_leases' AND column_name='media_channel') AS have_download_channel \gset
\if :have_download_channel
GRANT UPDATE (media_channel) ON download_leases TO :"api_role";
\endif
GRANT SELECT ON metrics_credentials TO :"api_role";
GRANT SELECT, INSERT, UPDATE (window_start,attempts) ON auth_budgets TO :"api_role";
GRANT SELECT, INSERT, DELETE ON account_exports TO :"api_role";
GRANT SELECT ON account_export_chunks TO :"api_role";
GRANT EXECUTE ON FUNCTION decide_account_closure(uuid,boolean) TO :"api_role";
GRANT EXECUTE ON FUNCTION run_account_export(),expire_account_resources() TO :"worker_role";
\endif
SELECT to_regclass('public.library_downloaders') IS NOT NULL AS download_groups \gset
\if :download_groups
GRANT SELECT, INSERT, DELETE ON library_downloaders TO :"api_role";
\endif
SELECT to_regclass('public.membership_point_events') IS NOT NULL AS membership_expiry \gset
\if :membership_expiry
GRANT INSERT (membership_expires_at), UPDATE (membership_expires_at,points_balance) ON users TO :"api_role";
GRANT UPDATE (points_enabled,points_per_day) ON site_rules TO :"api_role";
GRANT SELECT, INSERT ON membership_point_events TO :"api_role";
GRANT EXECUTE ON FUNCTION expire_membership_account() TO :"worker_role";
\endif
SELECT to_regclass('public.smtp_settings') IS NOT NULL AS smtp_settings \gset
\if :smtp_settings
GRANT SELECT, UPDATE (enabled,from_address,host,port,security,auth,username,password_ciphertext,test_after)
    ON smtp_settings TO :"api_role";
GRANT SELECT (singleton,enabled,from_address,host,port,security,auth,username,password_ciphertext)
    ON smtp_settings TO :"worker_role";
\endif
SELECT to_regclass('public.download_transfers') IS NOT NULL AS transfer_lifecycle \gset
\if :transfer_lifecycle
GRANT SELECT, INSERT, DELETE ON download_transfers TO :"api_role";
GRANT SELECT ON active_account_downloads TO :"api_role";
\endif
SELECT to_regclass('public.reader_email_outbox') IS NOT NULL AS reader_email \gset
\if :reader_email
GRANT SELECT, INSERT, UPDATE ON reader_email TO :"api_role";
GRANT SELECT, INSERT, DELETE ON reader_email_outbox TO :"api_role";
GRANT SELECT ON reader_email_sendable,reader_email_outbox TO :"worker_role";
GRANT UPDATE (lease_id,attempts,due_at,finished_at,code) ON reader_email_outbox TO :"worker_role";
GRANT EXECUTE ON FUNCTION maintain_reader_email_outbox() TO :"worker_role";
\endif
SELECT to_regclass('public.user_collections') IS NOT NULL AS listening_catalog \gset
\if :listening_catalog
GRANT SELECT, INSERT, DELETE, UPDATE (name,item_ids,revision) ON user_collections TO :"api_role";
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='user_collections' AND column_name='description') AS have_playlist_description \gset
\if :have_playlist_description
GRANT UPDATE (description) ON user_collections TO :"api_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='user_collections' AND column_name='track_ids') AS have_collection_tracks \gset
\if :have_collection_tracks
GRANT UPDATE (track_ids) ON user_collections TO :"api_role";
\endif
GRANT UPDATE (work_id) ON catalog_items TO :"api_role";
GRANT UPDATE (volume) ON item_entities TO :"api_role";
\endif
SELECT to_regclass('public.operations_queue') IS NOT NULL AS operations_v2 \gset
\if :operations_v2
GRANT SELECT ON scan_runs TO :"api_role";
GRANT SELECT, INSERT, UPDATE (seen_at) ON user_presence TO :"api_role";
GRANT EXECUTE ON FUNCTION expire_user_presence() TO :"worker_role";
GRANT SELECT, INSERT, UPDATE (job_id) ON catalog_batch_previews TO :"api_role";
GRANT SELECT ON catalog_batch_results TO :"api_role";
GRANT SELECT, INSERT ON catalog_batch_results TO :"worker_role";
GRANT INSERT ON account_events TO :"worker_role";
GRANT UPDATE (overrides) ON catalog_items TO :"worker_role";
GRANT EXECUTE ON FUNCTION lock_catalog_batch_actor(uuid,uuid),expire_catalog_batch_previews() TO :"worker_role";
GRANT UPDATE (review_new_items) ON libraries TO :"api_role";
GRANT UPDATE (publication) ON catalog_items TO :"api_role";
GRANT SELECT, UPDATE (paused) ON operations_queue TO :"api_role";
GRANT SELECT ON operations_queue, site_rules TO :"worker_role";
GRANT UPDATE (status,revision,reply,updated_at,job_id) ON feedback TO :"api_role";
GRANT SELECT, INSERT, UPDATE (read_at) ON feedback_notifications TO :"api_role";
GRANT SELECT, INSERT, UPDATE (state,attempts,due_at,error_code) ON notification_deliveries TO :"api_role";
GRANT SELECT ON notification_attempts TO :"api_role";
GRANT SELECT ON feedback_notifications TO :"worker_role";
GRANT SELECT, UPDATE ON notification_deliveries TO :"worker_role";
GRANT SELECT, INSERT, UPDATE (ended_at,result) ON notification_attempts TO :"worker_role";
GRANT EXECUTE ON FUNCTION expire_operations_resources() TO :"worker_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='scan_runs' AND column_name='walked_entries') AS scan_checkpoints \gset
\if :scan_checkpoints
GRANT UPDATE (walked_entries,inventory_slices) ON scan_runs TO :"worker_role";
\endif
SELECT to_regclass('public.scan_inventory_work') IS NOT NULL AS durable_scan_inventory \gset
\if :durable_scan_inventory
GRANT SELECT, INSERT, UPDATE, DELETE ON scan_inventory_work,scan_inventory_dirs,
    scan_inventory_tracks,scan_inventory_groups TO :"worker_role";
GRANT UPDATE (scan_coverage) ON library_roots TO :"worker_role";
GRANT UPDATE (reused_entries,enumeration_buffer_peak) ON scan_runs TO :"worker_role";
GRANT SELECT, INSERT, UPDATE ON scan_run_files TO :"worker_role";
GRANT SELECT ON scan_run_files TO :"api_role";
\endif
SELECT to_regclass('public.version_snapshot_faults') IS NOT NULL AS version_snapshot_faults \gset
\if :version_snapshot_faults
GRANT SELECT, INSERT ON version_snapshot_faults TO :"api_role";
GRANT SELECT, DELETE ON version_snapshot_faults TO :"worker_role";
GRANT INSERT (version_id,sha256,size_bytes,error_code) ON version_snapshot_faults TO :"worker_role";
GRANT SELECT (location_id, generation, files, state) ON scan_location_history TO :"worker_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='media_contents' AND column_name='snapshot_cache_key') AS snapshot_cache_key \gset
\if :snapshot_cache_key
GRANT SELECT (sha256, size_bytes, snapshot_cache_key) ON media_contents TO :"api_role";
GRANT UPDATE (snapshot_cache_key) ON media_contents TO :"worker_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='media_contents' AND column_name='snapshot_installed') AS snapshot_installation \gset
\if :snapshot_installation
GRANT SELECT (snapshot_installed) ON media_contents TO :"api_role";
GRANT UPDATE (snapshot_installed) ON media_contents TO :"worker_role";
\endif
SELECT to_regclass('public.media_version_snapshot_states') IS NOT NULL AS snapshot_readiness \gset
\if :snapshot_readiness
GRANT SELECT ON media_version_snapshot_states TO :"api_role";
GRANT SELECT (snapshot_recheck_required), UPDATE (snapshot_recheck_required) ON media_contents TO :"api_role";
GRANT UPDATE (snapshot_recheck_required) ON media_contents TO :"worker_role";
\endif
SELECT to_regclass('public.media_snapshot_access') IS NOT NULL AS verified_snapshot_access \gset
\if :verified_snapshot_access
GRANT SELECT ON media_snapshot_access TO :"api_role", :"worker_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='version_snapshot_faults' AND column_name='evidence') AS snapshot_fault_evidence \gset
\if :snapshot_fault_evidence
GRANT INSERT (evidence) ON version_snapshot_faults TO :"worker_role";
\endif
SELECT to_regclass('public.abs_import_pending_tracks') IS NOT NULL AS abs_import_gc \gset
\if :abs_import_gc
GRANT SELECT, DELETE ON abs_import_pending_tracks TO :"worker_role";
\endif
SELECT to_regclass('public.mail_templates') IS NOT NULL AS have_mail_templates \gset
\if :have_mail_templates
GRANT SELECT, INSERT, UPDATE (subject,body), DELETE ON mail_templates TO :"api_role";
GRANT SELECT ON mail_templates TO :"worker_role";
\endif
SELECT to_regclass('public.builtin_plugins') IS NOT NULL AS have_builtin_plugins \gset
\if :have_builtin_plugins
GRANT SELECT, UPDATE (enabled) ON builtin_plugins TO :"api_role";
\endif
SELECT to_regclass('public.telegram_settings') IS NOT NULL AS have_telegram_settings \gset
\if :have_telegram_settings
SELECT to_regclass('public.telegram_registrations') IS NOT NULL AS have_tg_signup \gset
\if :have_tg_signup
REVOKE ALL ON FUNCTION telegram_access_allowed(uuid) FROM PUBLIC, :"worker_role";
REVOKE ALL ON FUNCTION erase_telegram_registration() FROM PUBLIC, :"api_role", :"worker_role";
GRANT EXECUTE ON FUNCTION telegram_access_allowed(uuid) TO :"api_role";
GRANT SELECT, UPDATE (enabled,revision,owner_id,chat_id,bot_id,username,token_ciphertext,
    enabled_at,test_after,poller,lease_until,next_update,last_poll_at,last_update_at,last_command_at,
    last_sent_at,last_failure_at,last_error,retry_at,commands,sent) ON telegram_settings TO :"api_role";
GRANT SELECT,INSERT,DELETE,UPDATE (flow_id,stage,invite_hash,username,ticket_hash,code_hash,
    expires_at,user_id,registered_at,created_here,notify_after,notify_attempts) ON telegram_registrations TO :"api_role";
SELECT to_regclass('public.telegram_renewals') IS NOT NULL AS have_tg_menu \gset
\if :have_tg_menu
GRANT UPDATE (menu) ON telegram_settings TO :"api_role";
GRANT UPDATE (expiry_opt_in,reminded_for) ON telegram_registrations TO :"api_role";
GRANT SELECT,INSERT,DELETE ON telegram_renewals,telegram_quizzes TO :"api_role";
SELECT to_regclass('public.telegram_inputs') IS NOT NULL AS have_telegram_portal \gset
\if :have_telegram_portal
GRANT UPDATE (running,new_users_only) ON telegram_settings TO :"api_role";
GRANT UPDATE (community_grace_until) ON telegram_registrations TO :"api_role";
GRANT SELECT,INSERT,DELETE ON telegram_required_users TO :"api_role";
REVOKE ALL ON FUNCTION telegram_binding_required(uuid) FROM PUBLIC, :"worker_role";
GRANT EXECUTE ON FUNCTION telegram_binding_required(uuid) TO :"api_role";
GRANT UPDATE (leaderboard,announcements,auto_renew_limit,auto_renew_after,expiry_series) ON telegram_registrations TO :"api_role";
GRANT SELECT,INSERT,DELETE ON telegram_inputs,telegram_pair_codes,telegram_operators TO :"api_role";
GRANT SELECT,INSERT ON telegram_referrals TO :"api_role";
SELECT to_regclass('public.renewal_codes') IS NOT NULL AS have_membership_codes \gset
\if :have_membership_codes
GRANT UPDATE (disabled_at,removed_at,revision) ON invitations TO :"api_role";
GRANT SELECT,INSERT,UPDATE (uses,redeemed_at,revoked_at,disabled_at,removed_at,revision) ON renewal_codes TO :"api_role";
GRANT SELECT,INSERT ON renewal_redemptions TO :"api_role";
GRANT SELECT,INSERT,DELETE ON renewal_previews TO :"api_role";
GRANT SELECT ON membership_codes TO :"api_role";
\else
GRANT SELECT,INSERT,UPDATE (redeemed_at,revoked_at) ON telegram_vouchers TO :"api_role";
\endif
GRANT SELECT,INSERT,DELETE,UPDATE (confirmed_at) ON telegram_broadcasts TO :"api_role";
GRANT SELECT,INSERT,DELETE,UPDATE (attempts,due_at,state,error_code) ON telegram_outbox TO :"api_role";
REVOKE ALL ON FUNCTION revoke_telegram_credentials() FROM PUBLIC, :"api_role", :"worker_role";
SELECT to_regclass('public.telegram_notification_opt_outs') IS NOT NULL AS have_tg_opt_outs \gset
\if :have_tg_opt_outs
REVOKE ALL ON telegram_notification_opt_outs FROM PUBLIC, :"api_role", :"worker_role";
REVOKE ALL ON FUNCTION telegram_notification_defaults() FROM PUBLIC, :"api_role", :"worker_role";
\endif
\endif
SELECT to_regprocedure('public.erase_departed_telegram_reader(uuid,bigint,timestamptz)') IS NOT NULL AS have_community \gset
\if :have_community
GRANT UPDATE (community) ON telegram_settings TO :"api_role";
GRANT UPDATE (community_verified_at,community_checked_at,community_next_at,community_failed_at,
    community_missing,community_frozen_at,community_delete_at) ON telegram_registrations TO :"api_role";
REVOKE ALL ON FUNCTION erase_departed_telegram_reader(uuid,bigint,timestamptz) FROM PUBLIC, :"worker_role";
GRANT EXECUTE ON FUNCTION erase_departed_telegram_reader(uuid,bigint,timestamptz) TO :"api_role";
\endif
\endif
\else
GRANT SELECT, UPDATE (revision,owner_id,chat_id,bot_id,username,token_ciphertext,allow_writes,
    time_zone,digest_minute,notify_new,notify_updates,notify_failures,enabled_at,digest_after,notice_since,test_after,
    poller,lease_until,next_update,last_poll_at,last_update_at,last_command_at,last_sent_at,
    last_failure_at,last_error,retry_at,commands,sent,quiz_round,quiz_played,quiz_won,quiz_streak)
    ON telegram_settings TO :"api_role";
\endif
\endif
SELECT to_regclass('public.plugin_packages') IS NOT NULL AS have_plugin_packages \gset
\if :have_plugin_packages
GRANT SELECT, INSERT (id,manifest,digest,revision),
    UPDATE (manifest,digest,revision,enabled,updated_at), DELETE ON plugin_packages TO :"api_role";
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='plugin_packages' AND column_name='settings') AS have_package_settings \gset
\if :have_package_settings
GRANT UPDATE (settings) ON plugin_packages TO :"api_role";
\endif
\endif
SELECT to_regclass('public.access_groups') IS NOT NULL AS library_administration \gset
\if :library_administration
GRANT SELECT, INSERT, UPDATE (name,description,revision,updated_at,retired_at) ON access_groups TO :"api_role";
GRANT SELECT, INSERT, DELETE ON access_group_members, access_group_rights TO :"api_role";
GRANT SELECT, UPDATE (assigned,can_read,can_play,can_download,can_edit,can_manage,can_publish) ON individual_grants TO :"api_role";
GRANT EXECUTE ON FUNCTION apply_access_groups(uuid[]) TO :"api_role";
GRANT UPDATE (removed_at,name) ON devices TO :"api_role";
GRANT UPDATE (hidden_from_subject,hidden_from_audit) ON account_events TO :"api_role";
GRANT SELECT, UPDATE (routine_days,revision) ON audit_policy TO :"api_role";
GRANT UPDATE (quiet) ON scan_jobs TO :"worker_role";
GRANT EXECUTE ON FUNCTION routine_account_event(text) TO :"api_role";
GRANT EXECUTE ON FUNCTION expire_routine_events() TO :"worker_role";
GRANT EXECUTE ON FUNCTION bind_scan_directory(uuid,uuid,text,text,text,text,uuid,text),
    detach_scan_directory(uuid,uuid,uuid) TO :"api_role";
\endif
SELECT to_regclass('public.invite_batches') IS NOT NULL AS have_invite_batches \gset
\if :have_invite_batches
GRANT SELECT, INSERT, UPDATE (generated,cancelled_at) ON invite_batches TO :"api_role";
GRANT SELECT ON invite_state TO :"api_role";
GRANT SELECT, INSERT, UPDATE (avatar_id,jpeg), DELETE ON account_avatars TO :"api_role";
\endif
SELECT to_regclass('public.registration_codes') IS NOT NULL AS have_registration_codes \gset
\if :have_registration_codes
GRANT SELECT, INSERT, UPDATE, DELETE ON registration_codes TO :"api_role";
GRANT UPDATE (registration_email_required) ON smtp_settings TO :"api_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='smtp_settings' AND column_name='email_filter') AS have_email_filter \gset
\if :have_email_filter
GRANT UPDATE (email_filter) ON smtp_settings TO :"api_role";
GRANT SELECT (email_filter) ON smtp_settings TO :"worker_role";
\endif
SELECT to_regclass('public.hidden_job_records') IS NOT NULL AS have_record_cleanup \gset
\if :have_record_cleanup
REVOKE ALL ON FUNCTION public.remove_invitation_records(uuid,uuid[]), public.forget_job_records() FROM PUBLIC, :"worker_role";
GRANT EXECUTE ON FUNCTION public.remove_invitation_records(uuid,uuid[]) TO :"api_role";
GRANT SELECT, INSERT ON hidden_job_records TO :"api_role";
GRANT UPDATE (dismissed) ON feedback_notifications TO :"api_role";
GRANT UPDATE (reader_hidden_revision,admin_hidden_revision) ON feedback TO :"api_role";
GRANT UPDATE (hidden_from_history) ON playback_events TO :"api_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='libraries' AND column_name='metadata_precedence') AS audiobook_recognition \gset
\if :audiobook_recognition
GRANT UPDATE (metadata_precedence) ON libraries TO :"api_role";
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='site_rules' AND column_name='scanner_parse_subtitle') AS global_scanner_subtitle \gset
\if :global_scanner_subtitle
GRANT UPDATE (scanner_parse_subtitle) ON site_rules TO :"api_role";
REVOKE UPDATE (parse_subtitle) ON libraries FROM :"api_role";
\else
GRANT UPDATE (parse_subtitle) ON libraries TO :"api_role";
\endif
GRANT UPDATE (volume_manual) ON item_entities TO :"api_role";
GRANT UPDATE (volume) ON item_entities TO :"worker_role";
\endif
SELECT EXISTS (SELECT FROM information_schema.columns WHERE table_schema='public'
    AND table_name='site_rules' AND column_name='checkin_points') AS membership_rewards \gset
\if :membership_rewards
GRANT UPDATE (checkin_points,streak_bonus,listen_minutes,listen_points,weekly_bonus,
    week_discount,month_discount,year_discount) ON site_rules TO :"api_role";
\endif
SELECT to_regclass('public.geetest_settings') IS NOT NULL AS have_geetest \gset
\if :have_geetest
GRANT SELECT, UPDATE (revision,enabled,policy,profiles) ON geetest_settings TO :"api_role";
GRANT SELECT, INSERT (digest,upload_hash,upload_until), UPDATE (upload_hash), DELETE ON geetest_receipts TO :"api_role";
\endif
SELECT to_regclass('public.scan_automation') IS NOT NULL AS scan_automation \gset
\if :scan_automation
GRANT SELECT, UPDATE (revision,enabled,debounce_seconds,reconcile_seconds,local_scans)
    ON scan_automation TO :"api_role";
GRANT SELECT ON scan_change_status,scan_cleanup_status TO :"api_role";
GRANT SELECT ON scan_automation,scan_cleanup_status TO :"worker_role";
GRANT SELECT, INSERT, UPDATE, DELETE ON scan_changes TO :"worker_role";
GRANT UPDATE (reconciled_by) ON scan_jobs TO :"worker_role";
GRANT UPDATE (reconcile_seconds) ON scan_workers TO :"worker_role";
\endif
SELECT to_regclass('public.abs_playback_logins') IS NOT NULL AS abs_playback_logins \gset
\if :abs_playback_logins
GRANT SELECT, INSERT ON abs_playback_logins TO :"api_role";
\endif
SELECT to_regprocedure('public.initialize_administrator(text,text,text)') IS NOT NULL AS web_setup \gset
\if :web_setup
REVOKE ALL ON FUNCTION public.initialize_administrator(text,text,text) FROM PUBLIC, :"worker_role";
GRANT EXECUTE ON FUNCTION public.initialize_administrator(text,text,text) TO :"api_role";
GRANT SELECT ON administrator_initialization TO :"api_role";
\endif
COMMIT;
