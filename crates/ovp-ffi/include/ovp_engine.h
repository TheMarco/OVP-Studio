#ifndef OVP_ENGINE_H
#define OVP_ENGINE_H

#include <stdint.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct OvpEngine OvpEngine;

// Lifecycle & memory management
OvpEngine *ovp_engine_create(void);
void ovp_engine_destroy(OvpEngine *eng);
void ovp_string_free(char *s);

// Local help, independent of the editor session. Run install and ask off the
// main thread. The returned JSON envelope is freed with ovp_string_free.
char *ovp_help_request_json(const char *body);

// All JSON-returning calls return a newly allocated UTF-8 JSON envelope:
//   {"ok": true, "data": ...}   or   {"ok": false, "error": {"code": "...", "message": "..."}}
// Caller must free returned char* with ovp_string_free().

char *ovp_inspector_registry_json(void);

// Workspace lifecycle
char *ovp_save_project_json(OvpEngine *eng);
char *ovp_clip_source_time_json(OvpEngine *eng, const char *branch, const char *clip, int64_t revision, int64_t local_frame);
char *ovp_collect_project_json(OvpEngine *eng, const char *out, bool history);
char *ovp_import_history_json(const char *dir);
char *ovp_has_history_json(const char *dir);
char *ovp_open_demo_json(OvpEngine *eng, bool reset);
char *ovp_migrate_v3_json(const char *dir);
char *ovp_open_project_json(OvpEngine *eng, const char *dir);
char *ovp_create_project_json(OvpEngine *eng, const char *dir, const char *name, int64_t fps_num, int64_t fps_den, int64_t width, int64_t height);

// Project queries & history
bool ovp_agent_original_access(OvpEngine *eng, bool enabled);
bool ovp_agent_watch_draft(OvpEngine *eng, const char *branch);
char *ovp_snapshot_json(OvpEngine *eng, const char *branch);
// Returns null data if a complete main-sequence clip patch is unavailable.
char *ovp_clip_updates_json(OvpEngine *eng, const char *branch, int64_t previous_revision, int64_t revision);
char *ovp_inspect_json(OvpEngine *eng, const char *branch);
char *ovp_history_list_json(OvpEngine *eng, const char *branch, int32_t limit);
char *ovp_waveform_tiles_json(OvpEngine *eng, const char *asset_id, const char *stream_id, int32_t bins);
char *ovp_waveform_tiles_on_branch_json(OvpEngine *eng, const char *branch, const char *asset_id, const char *stream_id, int32_t bins);
char *ovp_studio_request_json(OvpEngine *eng, const char *body, const char *branch);
/* The callback and context are borrowed only for the duration of this synchronous call. */
char *ovp_audio_summary_controlled_json(OvpEngine *eng, const char *seq_id, int64_t start_frame, int64_t end_frame, const char *branch, bool (*keep_running)(void *), void *context);
char *ovp_font_fingerprint(const char *family);
char *ovp_audio_summary_json(OvpEngine *eng, const char *seq_id, int64_t start_frame, int64_t end_frame, const char *branch);

// Transactions, intents, undo/restore, branches
char *ovp_commit_tx_json(OvpEngine *eng, const char *tx_json);
char *ovp_compile_edit_json(OvpEngine *eng, const char *branch, int64_t base_rev, const char *tx_id, const char *intent_json);
char *ovp_append_asset_json(OvpEngine *eng, const char *branch, int64_t revision, const char *asset_id);
// Read-only template. Use clip.insert in Place mode after choosing a free lane and time.
char *ovp_prepare_asset_placement_json(OvpEngine *eng, const char *branch, int64_t revision, const char *asset_id);
char *ovp_history_step_on_branch_json(OvpEngine *eng, const char *branch, bool redo, int64_t expected_rev);
char *ovp_history_step_json(OvpEngine *eng, bool redo, int64_t expected_rev);
char *ovp_restore_revision_json(OvpEngine *eng, int64_t target_rev, int64_t expected_rev);
char *ovp_restore_revision_on_branch_json(OvpEngine *eng, const char *branch, int64_t target_rev, int64_t expected_rev);
char *ovp_portrait_alternate_json(OvpEngine *eng, const char *branch, int64_t revision, bool follow);
char *ovp_branch_create_json(OvpEngine *eng, const char *branch_id, const char *from_branch);
char *ovp_branch_compare_json(OvpEngine *eng, const char *branch_id, const char *target_branch);

// Agent Review, Rebase, Selective Revert, Pairing
char *ovp_proposal_stage_json(OvpEngine *eng, const char *actor, const char *proposal_id, const char *run_id, const char *tx_json);
char *ovp_proposal_list_json(OvpEngine *eng, const char *branch);
char *ovp_proposal_tx_json(OvpEngine *eng, const char *proposal_id, const char *branch);
char *ovp_proposal_review_json(OvpEngine *eng, const char *proposal_id);
char *ovp_proposal_preview_cut_json(OvpEngine *eng, const char *proposal_id, int64_t expected_rev, const char *review_digest);
char *ovp_proposal_decide_json(OvpEngine *eng, const char *proposal_id, int64_t expected_rev, const char *review_digest, const char *decision, const char *reason);
char *ovp_run_revert_json(OvpEngine *eng, const char *run_id, int64_t expected_rev, bool apply);
char *ovp_run_revert_on_branch_json(OvpEngine *eng, const char *branch, const char *run_id, int64_t expected_rev, bool apply);
char *ovp_pairing_list_json(OvpEngine *eng);
#ifdef __APPLE__
// Register only the native editor SDK, never the separate stdio relay.
void ovp_mcp_install_hub(char *(*call)(const char *), void (*release)(char *), bool (*intake)(const char *, const char *));

char *ovp_mcp_start_json(OvpEngine *eng);
// Move the app listener to the foreground tab. A blank engine represents Home.
char *ovp_mcp_focus_json(OvpEngine *eng, OvpEngine *previous);
char *ovp_mcp_requests_json(OvpEngine *eng);
char *ovp_mcp_inbox_json(OvpEngine *eng);
char *ovp_mcp_decide_json(OvpEngine *eng, const char *request_id, bool allow, int64_t minutes);
char *ovp_mcp_allow_json(OvpEngine *eng, const char *request_id, int64_t minutes, const char *mode, const char *media_folder);
char *ovp_mcp_configure_json(const char *client, bool install);
#endif
char *ovp_pairing_create_json(OvpEngine *eng, const char *actor, int64_t ttl_minutes);
char *ovp_pairing_revoke_json(OvpEngine *eng, const char *token);

// Media ingest & checked master export
char *ovp_relink_clip_json(OvpEngine *eng, const char *branch, const char *seq, const char *clip, const char *file, int64_t revision);
char *ovp_media_import_json(OvpEngine *eng, const char *media_path, const char *asset_id, bool copy_into_project);
char *ovp_media_import_on_branch_json(OvpEngine *eng, const char *branch, const char *media_path, const char *asset_id, bool copy_into_project);
char *ovp_export_preflight_json(OvpEngine *eng, const char *seq_id, const char *branch);
int32_t ovp_import_progress(OvpEngine *eng);
char *ovp_history_storage_json(OvpEngine *eng, bool archive);
char *ovp_recover_folder_json(OvpEngine *eng, const char *branch, const char *folder, int64_t revision);
int32_t ovp_export_progress(OvpEngine *eng, bool cancel);
char *ovp_render_range_json(OvpEngine *eng, const char *seq_id, const char *preset, const char *out_path, const char *branch, int64_t revision, int64_t start, int64_t end);
char *ovp_render_export_json(OvpEngine *eng, const char *seq_id, const char *preset, const char *out_path, const char *branch);

// Zero-copy live Metal presentation directly onto a native CAMetalLayer*
// If compare_proposal_id is non-null & non-empty, renders a Before/After split wipe at wipe_fraction [0..1].
// If live_override_json is non-null & non-empty, overlays ephemeral drag-preview params without writing SQLite!
char *ovp_present_metal_frame_json(
    OvpEngine *eng,
    const char *seq_id,
    int64_t frame,
    const char *branch,
    const char *compare_proposal_id,
    float wipe_fraction,
    void *ca_metal_layer
);

char *ovp_present_metal_frame_preview_json(
    OvpEngine *eng,
    const char *seq_id,
    int64_t frame,
    const char *branch,
    const char *compare_proposal_id,
    float wipe_fraction,
    const char *live_override_json,
    void *ca_metal_layer
);

// Only active playback may use reduced-size frames from the temporary preview cache.
char *ovp_present_metal_viewer_json(
    OvpEngine *eng,
    const char *seq_id,
    int64_t frame,
    const char *branch,
    const char *compare_proposal_id,
    float wipe_fraction,
    const char *live_override_json,
    bool playing,
    void *ca_metal_layer
);

// Render a single thumbnail/frame as PNG bytes (base64 JSON) for Media Pool cards
char *ovp_render_thumbnail_base64_json(OvpEngine *eng, const char *asset_id, const char *stream_id);
char *ovp_render_thumbnail_base64_on_branch_json(OvpEngine *eng, const char *branch, const char *asset_id, const char *stream_id);

// Render evenly spaced filmstrip thumbnails (96x54 PNG base64 array) for timeline video clips
char *ovp_render_filmstrip_json(OvpEngine *eng, const char *asset_id, const char *stream_id, int32_t count);
char *ovp_render_filmstrip_on_branch_json(OvpEngine *eng, const char *branch, const char *asset_id, const char *stream_id, int32_t count);

// CoreAudio 48 kHz live transport + real-time stereo dBFS meter readings
char *ovp_transport_set_json(OvpEngine *eng, bool playing, int64_t frame, const char *seq_id, const char *branch);
char *ovp_transport_poll_json(OvpEngine *eng, const char *seq_id, const char *branch);

// Live SQLite WAL external-change fingerprint (for instant MCP agent proposal discovery!)
char *ovp_resolve_external_json(OvpEngine *eng, const char *action, const char *digest, int64_t revision);
char *ovp_poll_external_changes_json(OvpEngine *eng, const char *branch);

// Bounce exact 48 kHz post-mix sequence audio to WAV for on-device speech recognition
char *ovp_print_output_json(OvpEngine *eng, const char *branch, int64_t revision, const char *output, const char *kind, const char *id, int64_t at);
char *ovp_bounce_audio_wav_json(OvpEngine *eng, const char *seq_id, int64_t start_frame, int64_t end_frame, const char *out_wav_path, const char *branch);

// Track #3: Real-time Metal GPU Video Scopes (Luma Waveform, RGB Parade, Vectorscope)
char *ovp_compute_scopes_json(
    OvpEngine *eng,
    const char *seq_id,
    int64_t frame,
    const char *branch,
    const char *live_override_json
);

// Track #3: VideoToolbox Apple ProRes 422 Proxy Engine
char *ovp_set_proxy_mode_json(OvpEngine *eng, bool enabled);
char *ovp_generate_proxy_json(OvpEngine *eng, const char *asset_id);
char *ovp_generate_proxy_on_branch_json(OvpEngine *eng, const char *branch, const char *asset_id);
char *ovp_proxy_status_json(OvpEngine *eng);
char *ovp_proxy_status_on_branch_json(OvpEngine *eng, const char *branch);

// P3 ASSIST-001: Multi-commit branch squash / cherry-pick merge proposal
char *ovp_branch_stage_merge_json(OvpEngine *eng, const char *branch_id, const char *target_branch, const char *proposal_id, const char *run_id);
char *ovp_branch_set_status_json(OvpEngine *eng, const char *branch_id, const char *status);

// P4 SUITE-001: Audacity Studio & NeuralChroma Handoff + Budgeted Jobs
char *ovp_handoff_export_audacity_json(OvpEngine *eng, const char *seq_id, const char *clip_id, const char *request_id, const char *branch);
char *ovp_handoff_export_neuralchroma_json(OvpEngine *eng, const char *seq_id, const char *clip_id, int64_t frame, const char *request_id, const char *branch);
char *ovp_handoff_import_return_json(OvpEngine *eng, const char *manifest_path, const char *returned_media_path, const char *proposal_id);
char *ovp_jobs_list_json(OvpEngine *eng);
char *ovp_jobs_set_policy_json(OvpEngine *eng, int64_t budget_cap_micros, bool allow_remote_egress);
char *ovp_jobs_submit_local_json(OvpEngine *eng, const char *provider_id, const char *action, int64_t max_cost_micros);
char *ovp_ocio_load_json(OvpEngine *eng, const char *ocio_path, const char *display, const char *view);
char *ovp_plugins_scan_json(OvpEngine *eng);

// P5 IO-001: Timeline Interchange (OTIO / FCPXML / CMX 3600 EDL / AAF) with Loss Reports
char *ovp_interchange_export_json(OvpEngine *eng, const char *seq_id, const char *format, const char *out_path, const char *branch);
char *ovp_interchange_import_json(OvpEngine *eng, const char *format, const char *in_path, const char *out_project_dir);

#ifdef __cplusplus
}
#endif

#endif // OVP_ENGINE_H
