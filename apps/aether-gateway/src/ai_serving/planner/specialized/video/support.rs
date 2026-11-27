use aether_scheduler_core::SchedulerMinimalCandidateSelectionCandidate;
use tracing::warn;

use super::{LocalVideoCreateFamily, LocalVideoCreateSpec};
use crate::ai_serving::planner::candidate_materialization::{
    build_local_execution_candidate_attempt_source_with_serving,
    mark_skipped_local_execution_candidate,
    mark_skipped_local_execution_candidate_with_failure_diagnostic,
    materialize_local_execution_candidates_with_serving, LocalCandidateResolutionMode,
};
use crate::ai_serving::planner::candidate_metadata::{
    build_local_execution_candidate_metadata,
    build_local_execution_candidate_metadata_for_candidate, LocalExecutionCandidateMetadataParts,
};
use crate::ai_serving::planner::candidate_resolution::SkippedLocalExecutionCandidate;
use crate::ai_serving::planner::common::extract_requested_model_from_request;
use crate::ai_serving::planner::decision_input::{
    attach_routing_policy_to_local_requested_model_input,
    build_local_requested_model_decision_input, resolve_local_authenticated_decision_input,
};
use crate::ai_serving::planner::materialization_policy::{
    build_local_candidate_persistence_policy, LocalCandidatePersistencePolicyKind,
};
use crate::ai_serving::planner::spec_metadata::local_video_create_spec_metadata;
use crate::ai_serving::{
    extract_pool_sticky_session_token, resolve_local_decision_execution_runtime_auth_context,
    CandidateFailureDiagnostic, ExecutionRuntimeAuthContext, GatewayControlDecision,
    PlannerAppState,
};
use crate::client_session_affinity::client_session_affinity_from_parts;
use crate::clock::current_unix_secs;
use crate::{AppState, GatewayError};

pub(super) use crate::ai_serving::planner::candidate_materialization::LocalExecutionCandidateAttempt as LocalVideoCreateCandidateAttempt;
pub(super) use crate::ai_serving::planner::candidate_materialization::LocalExecutionCandidateAttemptSource as LocalVideoCreateCandidateAttemptSource;
pub(super) use crate::ai_serving::planner::decision_input::LocalRequestedModelDecisionInput as LocalVideoCreateDecisionInput;

pub(super) fn resolve_effective_video_request_body_json<'a>(
    parts: &http::request::Parts,
    body_json: &'a serde_json::Value,
    body_base64: Option<&str>,
) -> std::borrow::Cow<'a, serde_json::Value> {
    use base64::Engine as _;

    let content_type = parts
        .headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(content_type) =
        content_type.filter(|value| value.to_ascii_lowercase().contains("multipart/form-data"))
    else {
        return std::borrow::Cow::Borrowed(body_json);
    };
    let Some(raw_base64) = body_base64.map(str::trim).filter(|value| !value.is_empty()) else {
        return std::borrow::Cow::Borrowed(body_json);
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(raw_base64) else {
        return std::borrow::Cow::Borrowed(body_json);
    };
    let Ok(fields) = crate::ai_serving::parse_multipart_fields(content_type, &bytes) else {
        return std::borrow::Cow::Borrowed(body_json);
    };

    let mut merged = body_json.as_object().cloned().unwrap_or_default();
    for field in fields {
        if field.filename.is_none() {
            let Ok(text) = std::str::from_utf8(field.data) else {
                continue;
            };
            let trimmed = text.trim();
            if field.name == "input_reference" {
                if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(trimmed) {
                    merged.insert(field.name.to_string(), parsed);
                } else if !trimmed.is_empty() {
                    merged.insert(
                        field.name.to_string(),
                        serde_json::json!({ "image_url": trimmed }),
                    );
                }
            } else {
                merged.insert(
                    field.name.to_string(),
                    serde_json::Value::String(trimmed.to_string()),
                );
            }
        } else if field.name == "input_reference" && !field.data.is_empty() {
            let mime = detect_multipart_video_reference_mime(
                field.content_type,
                field.filename,
                field.data,
            );
            let encoded = base64::engine::general_purpose::STANDARD.encode(field.data);
            merged.insert(
                "input_reference".to_string(),
                serde_json::json!({
                    "image_url": format!("data:{mime};base64,{encoded}")
                }),
            );
        }
    }
    std::borrow::Cow::Owned(serde_json::Value::Object(merged))
}

fn detect_multipart_video_reference_mime<'a>(
    part_content_type: Option<&'a str>,
    filename: Option<&str>,
    data: &[u8],
) -> &'a str {
    if let Some(ct) = part_content_type
        .map(str::trim)
        .filter(|ct| !ct.is_empty() && !ct.eq_ignore_ascii_case("application/octet-stream"))
    {
        return ct;
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if data.starts_with(&[0xff, 0xd8, 0xff]) {
        return "image/jpeg";
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return "image/webp";
    }
    if data.len() >= 8 && &data[4..8] == b"ftyp" {
        return "video/mp4";
    }
    if let Some(ext) = filename
        .and_then(|name| name.rsplit('.').next())
        .map(str::trim)
    {
        if ext.eq_ignore_ascii_case("png") {
            return "image/png";
        }
        if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
            return "image/jpeg";
        }
        if ext.eq_ignore_ascii_case("webp") {
            return "image/webp";
        }
        if ext.eq_ignore_ascii_case("mp4") {
            return "video/mp4";
        }
    }
    "application/octet-stream"
}

pub(super) async fn resolve_local_video_create_decision_input(
    state: &AppState,
    parts: &http::request::Parts,
    trace_id: &str,
    decision: &GatewayControlDecision,
    body_json: &serde_json::Value,
    spec: LocalVideoCreateSpec,
) -> Result<Option<LocalVideoCreateDecisionInput>, GatewayError> {
    let spec_metadata = local_video_create_spec_metadata(spec);
    let Some(auth_context) = resolve_local_video_create_auth_context(decision, spec.family) else {
        return Ok(None);
    };

    let Some(requested_model) = extract_requested_model_from_request(
        parts,
        body_json,
        spec_metadata
            .requested_model_family
            .expect("video specs should declare requested-model family"),
    ) else {
        return Ok(None);
    };

    let resolved_input = match resolve_local_authenticated_decision_input(
        state,
        auth_context,
        Some(requested_model.as_str()),
        decision.auth_endpoint_signature.as_deref(),
        None,
        &decision.model_directive_policy,
    )
    .await
    {
        Ok(Some(resolved_input)) => resolved_input,
        Ok(None) => return Ok(None),
        Err(err) => {
            warn!(
                trace_id = %trace_id,
                decision_kind = spec_metadata.decision_kind,
                error = ?err,
                "gateway local video decision auth snapshot read failed"
            );
            return Err(err);
        }
    };

    let mut input = build_local_requested_model_decision_input(resolved_input, requested_model);
    input.request_auth_channel = decision.request_auth_channel.clone();
    input.client_session_affinity = client_session_affinity_from_parts(parts, Some(body_json));
    if let Err(err) = attach_routing_policy_to_local_requested_model_input(
        state,
        parts,
        &mut input,
        body_json,
        spec_metadata.api_format,
    )
    .await
    {
        warn!(
            trace_id = %trace_id,
            decision_kind = spec_metadata.decision_kind,
            error = ?err,
            "gateway local video decision routing profile resolution failed"
        );
        return Err(err);
    }
    Ok(Some(input))
}

fn resolve_local_video_create_auth_context(
    decision: &GatewayControlDecision,
    family: LocalVideoCreateFamily,
) -> Option<ExecutionRuntimeAuthContext> {
    let auth_context = resolve_local_decision_execution_runtime_auth_context(decision)?;
    match family {
        LocalVideoCreateFamily::OpenAi | LocalVideoCreateFamily::Gemini => Some(auth_context),
    }
}

pub(super) async fn list_local_video_create_candidate_attempts(
    state: &AppState,
    trace_id: &str,
    input: &LocalVideoCreateDecisionInput,
    body_json: &serde_json::Value,
    api_format: &str,
    decision_kind: &str,
) -> Option<Vec<LocalVideoCreateCandidateAttempt>> {
    let planner_state = PlannerAppState::new(state);
    let (candidates, preselection_skipped) = match planner_state
        .list_selectable_candidates_with_skip_reasons(
            api_format,
            &input.requested_model,
            false,
            input.required_capabilities.as_ref(),
            Some(&input.auth_snapshot),
            input.client_session_affinity.as_ref(),
            current_unix_secs(),
            false,
            crate::ai_serving::planner::candidate_ranking::scheduler_ordering_config_for_routing_policy(
                input.routing_policy.as_ref(),
            ),
        )
        .await
    {
        Ok(candidates) => candidates,
        Err(err) => {
            warn!(
                trace_id = %trace_id,
                decision_kind = decision_kind,
                error = ?err,
                "gateway local video decision scheduler selection failed"
            );
            return None;
        }
    };

    Some(
        materialize_local_video_create_candidate_attempts(
            planner_state,
            trace_id,
            input,
            body_json,
            candidates,
            preselection_skipped
                .into_iter()
                .map(|item| SkippedLocalExecutionCandidate {
                    candidate: item.candidate,
                    skip_reason: item.skip_reason,
                    transport: None,
                    ranking: None,
                    extra_data: None,
                })
                .collect(),
            api_format,
        )
        .await,
    )
}

pub(super) async fn build_local_video_create_candidate_attempt_source<'a>(
    state: &'a AppState,
    trace_id: &str,
    input: &LocalVideoCreateDecisionInput,
    body_json: &serde_json::Value,
    api_format: &str,
    decision_kind: &str,
) -> Result<Option<(LocalVideoCreateCandidateAttemptSource<'a>, usize)>, GatewayError> {
    let planner_state = PlannerAppState::new(state);
    let (candidates, preselection_skipped) = match planner_state
        .list_selectable_candidates_with_skip_reasons(
            api_format,
            &input.requested_model,
            false,
            input.required_capabilities.as_ref(),
            Some(&input.auth_snapshot),
            input.client_session_affinity.as_ref(),
            current_unix_secs(),
            false,
            crate::ai_serving::planner::candidate_ranking::scheduler_ordering_config_for_routing_policy(
                input.routing_policy.as_ref(),
            ),
        )
        .await
    {
        Ok(candidates) => candidates,
        Err(err) => {
            warn!(
                trace_id = %trace_id,
                decision_kind = decision_kind,
                error = ?err,
                "gateway local video decision scheduler selection failed"
            );
            return Ok(None);
        }
    };

    let sticky_session_token = extract_pool_sticky_session_token(body_json);
    let persistence_policy = build_local_candidate_persistence_policy(
        &input.auth_context,
        input.required_capabilities.as_ref(),
        LocalCandidatePersistencePolicyKind::VideoDecision,
    );

    let (source, candidate_count) = build_local_execution_candidate_attempt_source_with_serving(
        planner_state,
        trace_id,
        api_format,
        Some(&input.requested_model),
        Some(&input.auth_snapshot),
        input.client_session_affinity.as_ref(),
        input.required_capabilities.as_ref(),
        input.routing_policy.as_ref(),
        sticky_session_token.as_deref(),
        input.request_auth_channel.as_deref(),
        persistence_policy,
        candidates,
        preselection_skipped
            .into_iter()
            .map(|item| SkippedLocalExecutionCandidate {
                candidate: item.candidate,
                skip_reason: item.skip_reason,
                transport: None,
                ranking: None,
                extra_data: None,
            })
            .collect(),
        LocalCandidateResolutionMode::Standard,
        |eligible| {
            Some(build_local_execution_candidate_metadata(
                LocalExecutionCandidateMetadataParts {
                    eligible,
                    provider_api_format: api_format,
                    client_api_format: api_format,
                    extra_fields: serde_json::Map::new(),
                },
            ))
        },
        |mut skipped_candidate| {
            skipped_candidate.extra_data =
                Some(build_local_execution_candidate_metadata_for_candidate(
                    &skipped_candidate.candidate,
                    skipped_candidate.transport_ref(),
                    api_format,
                    api_format,
                    serde_json::Map::new(),
                ));
            skipped_candidate
        },
    )
    .await;

    Ok(Some((source, candidate_count)))
}

async fn materialize_local_video_create_candidate_attempts(
    state: PlannerAppState<'_>,
    trace_id: &str,
    input: &LocalVideoCreateDecisionInput,
    body_json: &serde_json::Value,
    candidates: Vec<SchedulerMinimalCandidateSelectionCandidate>,
    preselection_skipped: Vec<SkippedLocalExecutionCandidate>,
    api_format: &str,
) -> Vec<LocalVideoCreateCandidateAttempt> {
    let sticky_session_token = extract_pool_sticky_session_token(body_json);
    let persistence_policy = build_local_candidate_persistence_policy(
        &input.auth_context,
        input.required_capabilities.as_ref(),
        LocalCandidatePersistencePolicyKind::VideoDecision,
    );
    let outcome = materialize_local_execution_candidates_with_serving(
        state,
        trace_id,
        api_format,
        Some(&input.requested_model),
        Some(&input.auth_snapshot),
        input.client_session_affinity.as_ref(),
        input.required_capabilities.as_ref(),
        input.routing_policy.as_ref(),
        sticky_session_token.as_deref(),
        input.request_auth_channel.as_deref(),
        persistence_policy,
        candidates,
        preselection_skipped,
        LocalCandidateResolutionMode::Standard,
        |eligible| {
            Some(build_local_execution_candidate_metadata(
                LocalExecutionCandidateMetadataParts {
                    eligible,
                    provider_api_format: api_format,
                    client_api_format: api_format,
                    extra_fields: serde_json::Map::new(),
                },
            ))
        },
        |mut skipped_candidate| {
            skipped_candidate.extra_data =
                Some(build_local_execution_candidate_metadata_for_candidate(
                    &skipped_candidate.candidate,
                    skipped_candidate.transport_ref(),
                    api_format,
                    api_format,
                    serde_json::Map::new(),
                ));
            skipped_candidate
        },
    )
    .await;

    outcome.attempts
}

pub(super) async fn mark_skipped_local_video_candidate(
    state: &AppState,
    input: &LocalVideoCreateDecisionInput,
    trace_id: &str,
    candidate: &SchedulerMinimalCandidateSelectionCandidate,
    candidate_index: u32,
    candidate_id: &str,
    skip_reason: &'static str,
) {
    let persistence_policy = build_local_candidate_persistence_policy(
        &input.auth_context,
        input.required_capabilities.as_ref(),
        LocalCandidatePersistencePolicyKind::VideoDecision,
    );
    mark_skipped_local_execution_candidate(
        state,
        trace_id,
        persistence_policy.skipped,
        candidate,
        candidate_index,
        candidate_id,
        skip_reason,
    )
    .await;
}

pub(super) async fn mark_skipped_local_video_candidate_with_failure_diagnostic(
    state: &AppState,
    input: &LocalVideoCreateDecisionInput,
    trace_id: &str,
    candidate: &SchedulerMinimalCandidateSelectionCandidate,
    candidate_index: u32,
    candidate_id: &str,
    skip_reason: &'static str,
    diagnostic: CandidateFailureDiagnostic,
) {
    let persistence_policy = build_local_candidate_persistence_policy(
        &input.auth_context,
        input.required_capabilities.as_ref(),
        LocalCandidatePersistencePolicyKind::VideoDecision,
    );
    mark_skipped_local_execution_candidate_with_failure_diagnostic(
        state,
        trace_id,
        persistence_policy.skipped,
        candidate,
        candidate_index,
        candidate_id,
        skip_reason,
        diagnostic,
    )
    .await;
}
