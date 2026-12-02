// ABOUTME: Captures immutable native presentation using the existing typed observations.
// ABOUTME: Preserves exact request bytes, review facts, unknown values, and receipt outcomes.
use super::{NativeError, NativeState};
use crate::{DeliveryFailure, Presentation, Reply};
use earph_core::control::LocalSeekPosition;
use earph_core::profile_control::ProfileCatalogReference;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

impl NativeState {
    pub(super) fn render(&mut self) -> Result<String, NativeError> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| NativeError::Internal {
                detail: "Native render generation exhausted".into(),
            })?;
        let basis_token = self.capture(self.controller.state_basis(), false);
        let queue_basis_token = self.capture(self.controller.queue_state_basis(), true);
        let controller = &self.controller;
        let profiles = &controller.profiles;
        let review = &controller.package_review;
        let correction_reviewed = controller.profile_record().is_some_and(|record| {
            controller.correction_reviewed(&ProfileCatalogReference {
                id: record.profile.id.clone(),
                revision: record.profile.revision,
                profile_sha256: record.profile_sha256,
            })
        });
        let profile_review_available = controller.profile_record().is_some_and(|record| {
            controller.profile_review_available(&ProfileCatalogReference {
                id: record.profile.id.clone(),
                revision: record.profile.revision,
                profile_sha256: record.profile_sha256,
            })
        });
        let correction_preview = controller.correction_preview().map(|preview| {
            let mut value = serde_json::to_value(preview).expect("typed correction serialization");
            value["input"] = serde_json::to_value(preview.input())
                .expect("typed correction input serialization");
            value["source_sha256"] = json!(preview.source_sha256());
            value
        });
        let displayed = review.displayed.as_ref().map(|object|json!({
            "object": object.object, "path": object.path, "wav": object.wav,
            "text": if object.wav.is_none() { std::str::from_utf8(&object.bytes).ok() } else { None }
        }));
        let seek_bounds = controller
            .state()
            .and_then(|state| controller.local_seek_bounds(state))
            .map(|(entry_id, limit)| match limit {
                LocalSeekPosition::PcmFrames(total) => {
                    json!({"entry_id":entry_id,"total_frames":total})
                }
                LocalSeekPosition::DsdBits(total) => {
                    json!({"entry_id":entry_id,"total_source_bits":total})
                }
            });
        let mut local_draft = self.graph.native_snapshot();
        local_draft
            .as_object_mut()
            .expect("graph snapshot object")
            .extend(
                self.profile
                    .native_snapshot()
                    .as_object()
                    .expect("profile snapshot object")
                    .clone(),
            );
        local_draft["correction_request"] = json!(self.correction_request);
        let receipts: Vec<Value> = controller.receipts().map(|receipt| {
            let command = serde_json::to_value(&receipt.request.envelope().payload).expect("typed command serialization");
            let (reply_json, outcome, failure) = match receipt.outcome {
                Some(Ok(reply)) => (
                    std::str::from_utf8(reply.bytes()).ok(),
                    Some(match reply {Reply::Receipt(value)=>json!(value),Reply::OwnerError(value)=>json!({"error":value.error})}),
                    None
                ),
                Some(Err(DeliveryFailure::Local {code,detail})) => (None,None,Some(json!({"kind":"local","code":code,"detail":detail}))),
                Some(Err(DeliveryFailure::Protocol(error))) => (None,None,Some(json!({"kind":"protocol","detail":error.detail,
                    "reply_hex":error.bytes.iter().map(|byte|format!("{byte:02x}")).collect::<String>()}))),
                None => (None,None,None),
            };
            json!({
                "request_id":receipt.request.envelope().request_id,
                "method":command["method"],"command":command,
                "presentation":presentation(receipt.presentation),
                "in_flight":receipt.in_flight,"owner_changed":receipt.owner_changed,
                "request_json":std::str::from_utf8(receipt.request.bytes()).expect("typed request JSON"),
                "reply_json":reply_json,"outcome":outcome,"failure":failure
            })
        }).collect();
        let queue_status_labels = controller.queue().map(|queue| {
            queue
                .entries
                .iter()
                .map(|entry| {
                    (
                        entry.id.as_str(),
                        super::super::queue::track_status(entry.status),
                    )
                })
                .collect::<BTreeMap<_, _>>()
        });
        let catalog = controller.paired_catalog();
        let paired_setup = json!({
            "servers":controller.paired_servers(),"read_id":controller.paired_read_id(),
            "read_status":catalog.read_status(),
            "owned_target":controller.owned_paired_target().map(|(key, server)| json!({"server_key":key, "server":server})),
            "read_error":catalog.read_error().map(|e| &e.message),
            "can_authorize":catalog.read_error().is_some_and(|e| e.can_authorize),
            "configured":controller.paired_setup_configured(),"reading":controller.reading_paired_servers(),
            "can_restart":controller.state().is_some_and(|s| controller.can_restart_paired(s)),
            "can_stop":controller.state().is_some_and(|s| controller.can_stop_for_setup(s)),
        });
        let mut view = json!({
            "version":1,"generation":self.generation,
            "tick_interval_ms":controller.tick_interval().as_millis(),
            "basis_token":basis_token,"queue_basis_token":queue_basis_token,
            "paired_setup":paired_setup,
            "host":controller.host_status(),"runtime":controller.runtime(),
            "flags":{
                "connected":controller.connected(),"attached":controller.attached(),"busy":controller.busy(),
                "join_sendspin_available":controller.join_sendspin_available(),
                "play_local_available":controller.play_local_available(),"play_local_pending":controller.play_local_pending(),
                "volume_edit_available":controller.volume_edit_available(),
                "ready_to_close":controller.ready_to_close(),"queue_stale":controller.queue_stale(),
                "queue_edit_pending":controller.queue_edit_pending(),"queue_edit_available":controller.queue_edit_available(),
                "control_edit_available":controller.control_edit_available(),"diagnostic_read_available":controller.diagnostic_read_available(),
                "prepared_action_available":controller.prepared_action_available(),"package_files_pending":controller.package_files_pending(),
                "package_export_available":controller.package_export_available(),"package_import_available":controller.package_import_available(&self.package_directory),
                "association_available":controller.association_available(),"correction_preview_current":controller.correction_preview_current(),
                "local_correction_pending":controller.local_correction_pending(),"fir_asset_reviewed":controller.fir_asset_reviewed(),
                "diagnostic_preview_reviewed":controller.diagnostic_preview_reviewed(),"seek_bounds":seek_bounds
                ,"graph_source_available":controller.state().is_some_and(crate::StateView::graph_source_available),
                "profile_review_available":profile_review_available
                ,"graph_review_available":self.graph_review_available()
            },
            "error":controller.error(),"action_error":controller.action_error(),
            "observation_error":controller.observation_error(),"playback_action_status":controller.playback_action_status(),
            "output_recovery":super::super::status::output_recovery(controller),
            "observed_age_ms":controller.observed_at().map(|at|u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX)),
            "state":controller.state(),"capabilities":controller.capabilities(),"queue":controller.queue(),
            "queue_status_labels":queue_status_labels,"queue_track_labels":controller.current_queue_display().map(|read| &read.labels),
            "discovery":controller.discovery(),"inspection":controller.inspection(),
            "profiles":{
                "catalog":controller.profile_catalog(),"record":controller.profile_record(),"resolution":controller.profile_resolution(),
                "graph_inspection":controller.graph_inspection(),"graph_preview":profiles.preview.as_ref().map(|view|&view.value),
                "graph_diagnostic":profiles.diagnostic.as_ref().map(|(request_id,diagnostic)|json!({"request_id":request_id,"diagnostic":diagnostic})),
                "prepared_graph":controller.prepared_graph(),"candidate":controller.package_candidate(),
                "package_issue":profiles.package_issue.as_ref().map(|(request_id,issue)|json!({"request_id":request_id,"issue":issue})),"bound":profiles.bound.as_ref().map(|view|&view.value)
            },
            "diagnostics":{
                "fixed_arming":controller.state().and_then(|state| controller.diagnostics.arming(state)),
                "signal_path":controller.diagnostic_signal_path(),"metrics":controller.diagnostic_metrics(),
                "events":controller.diagnostic_events(),"preview":controller.diagnostic_preview(),
                "include_playback_test":controller.diagnostics.include_playback_test,"selection_revision":controller.diagnostics.selection_revision,
                "playback_test":controller.diagnostics.playback_test,"preview_available":controller.diagnostic_preview_available(),
                "directory":controller.diagnostics.directory,"reviewed":controller.diagnostic_preview_reviewed()
            },
            "local_review":{
                "correction_preview":correction_preview,"local_correction_status":controller.local_correction_status(),
                "fir_asset":controller.fir_asset(),"correction_reviewed":correction_reviewed,
                "package_directory":self.package_directory,"package_destination":review.destination,
                "package_exact":review.exact,"package_private":review.private,"package_measurements":review.measurements,
                "package_objects_read":review.read,"package_displayed_object":displayed,
                "unresolved_package_write":controller.unresolved_package_write().map(|(request_id,directory,issue)|json!({"request_id":request_id,"directory":directory,"issue":issue}))
            },
            "receipts":receipts,"local_draft":local_draft
        });
        let local = controller.queue_cover();
        let server = controller.sendspin_cover();
        let active = local.map(|cover| &cover.image).or(server);
        self.detail = active
            .filter(|image| image.detail_png.is_some())
            .map(|image| {
                let weak = Arc::downgrade(image);
                let id = self
                    .detail
                    .as_ref()
                    .filter(|(_, previous)| previous.ptr_eq(&weak))
                    .map_or(self.generation, |(id, _)| *id);
                (id, weak)
            });
        let detail_id = self.detail.as_ref().map(|(id, _)| *id);
        let thumbnail = |image: &earph_core::queue::TrackCover| {
            json!({
                "width": image.width,
                "height": image.height,
                "rgba": image.rgba,
                "detail_id": detail_id
            })
        };
        view["queue_cover"] = local.map_or(Value::Null, |cover| {
            let mut value = thumbnail(&cover.image);
            value["entry_id"] = json!(cover.entry_id);
            value
        });
        view["sendspin_cover"] = server.map_or(Value::Null, |cover| thumbnail(cover));
        serde_json::to_string(&view).map_err(|error| NativeError::Internal {
            detail: error.to_string(),
        })
    }
}
fn presentation(value: Presentation) -> &'static str {
    match value {
        Presentation::Queued => "queued",
        Presentation::Accepted => "accepted",
        Presentation::Applied => "applied",
        Presentation::Rejected => "rejected",
        Presentation::Cancelled => "cancelled",
        Presentation::Failed => "failed",
        Presentation::OwnerError => "owner_error",
        Presentation::Uncertain => "uncertain",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::NativeController;
    use earph_core::{EngineError, ErrorCode, graph_control::GraphDiagnostic, ids::RequestId};
    use std::sync::Arc;

    #[test]
    fn cached_core_graph_diagnostic_remains_visible_without_a_retained_receipt() {
        let controller = NativeController::new();
        let diagnostic = GraphDiagnostic::from(EngineError::new(
            ErrorCode::GraphInvalid,
            "controlled diagnostic",
        ));
        let view = serde_json::from_value(serde_json::to_value(diagnostic).unwrap()).unwrap();
        controller.lock().unwrap().controller.profiles.diagnostic =
            Some((RequestId::new("native-diagnostic").unwrap(), Arc::new(view)));
        let snapshot: Value = serde_json::from_str(&controller.snapshot().unwrap()).unwrap();
        assert!(snapshot["receipts"].as_array().unwrap().is_empty());
        assert_eq!(
            snapshot["profiles"]["graph_diagnostic"]["request_id"],
            "native-diagnostic"
        );
        assert_eq!(
            snapshot["profiles"]["graph_diagnostic"]["diagnostic"]["code"],
            "GRAPH_INVALID"
        );
        assert!(snapshot["profiles"]["graph_diagnostic"]["diagnostic"]["node"].is_null());
    }
}
