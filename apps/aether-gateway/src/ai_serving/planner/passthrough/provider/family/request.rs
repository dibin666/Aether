use base64::Engine as _;
use std::collections::BTreeMap;
use std::sync::Arc;

use aether_contracts::ResolvedTransportProfile;
use serde_json::Value;

use crate::ai_serving::planner::common::{
    enforce_provider_body_stream_policy, request_requires_body_stream_field,
};
use crate::ai_serving::planner::redaction::{
    request_identity_response_encoding_when_redacted, resolve_provider_chat_pii_redaction,
};
use crate::ai_serving::transport::antigravity::{
    build_antigravity_safe_v1internal_request, build_antigravity_static_identity_headers,
    classify_local_antigravity_request_support, AntigravityEnvelopeRequestType,
    AntigravityRequestAuthUnsupportedReason, AntigravityRequestEnvelopeSupport,
    AntigravityRequestSideSupport, AntigravityRequestSideUnsupportedReason,
};
use crate::ai_serving::transport::{
    body_rules_apply_to_non_json_upload, body_rules_have_enabled_rules,
    build_gemini_cli_v1internal_request, build_grok_browser_headers, build_grok_upstream_url,
    build_same_format_provider_headers, resolve_local_gemini_cli_request_auth,
    GeminiCliRequestAuth, GeminiCliRequestAuthSupport, GeminiCliRequestEnvelopeSupport,
    GrokHeaderInput, SameFormatProviderCompatibilityEdit,
    SameFormatProviderCompatibilityEditAction, SameFormatProviderHeadersInput, GROK_CHAT_PATH,
};
use crate::ai_serving::{
    CandidateFailureDiagnostic, GatewayProviderTransportSnapshot, CODEX_RESPONSES_LITE_HEADER,
};
use crate::{AppState, GatewayError};

mod decisions;
mod policy;
mod prepare;

use self::prepare::{
    prepare_local_same_format_provider_candidate, PreparedSameFormatProviderCandidate,
};
use super::payload::{
    mark_skipped_local_same_format_provider_candidate,
    mark_skipped_local_same_format_provider_candidate_with_extra_data,
    mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic,
};
use super::{
    LocalSameFormatProviderCandidateAttempt, LocalSameFormatProviderDecisionInput,
    LocalSameFormatProviderSpec,
};
use crate::ai_serving::planner::standard::{
    codex_model_capabilities_for_transport, openai_provider_request_contract_failure_extra_data,
    openai_responses_reasoning_replay_policy, same_format_provider_request_body_failure_extra_data,
};

pub(crate) fn resolve_same_format_provider_transport_unsupported_reason_for_trace(
    transport: &GatewayProviderTransportSnapshot,
    provider_api_format: &str,
) -> Option<&'static str> {
    let provider_api_format =
        match crate::ai_serving::normalize_api_format_alias(provider_api_format).as_str() {
            "openai:chat" => "openai:chat",
            "openai:responses" => "openai:responses",
            "openai:responses:compact" => "openai:responses:compact",
            "openai:search" => "openai:search",
            "openai:transcription" => "openai:transcription",

            "openai:embedding" => "openai:embedding",
            "openai:rerank" => "openai:rerank",
            "claude:messages" => "claude:messages",
            "gemini:generate_content" => "gemini:generate_content",
            "gemini:embedding" => "gemini:embedding",
            "jina:embedding" => "jina:embedding",
            "jina:rerank" => "jina:rerank",
            "doubao:embedding" => "doubao:embedding",
            "aliyun:multimodal_embedding" => "aliyun:multimodal_embedding",
            _ => return Some("transport_api_format_unsupported"),
        };
    let behavior = policy::classify_same_format_provider_request_behavior(
        transport,
        provider_api_format,
        crate::ai_serving::planner::spec_metadata::LocalExecutionSurfaceSpecMetadata {
            api_format: provider_api_format,
            require_streaming: false,
            requested_model_family: None,
            decision_kind: "trace_candidate_metadata",
            report_kind: Some("trace_candidate_metadata"),
        },
        None,
    );
    if !behavior.is_antigravity
        && !behavior.is_claude_code_transport
        && !behavior.is_gemini_cli
        && !behavior.is_vertex
        && !behavior.is_kiro
    {
        return None;
    }

    let family = if provider_api_format.starts_with("gemini:") {
        crate::ai_serving::LocalSameFormatProviderFamily::Gemini
    } else {
        crate::ai_serving::LocalSameFormatProviderFamily::Standard
    };
    policy::same_format_provider_transport_unsupported_reason(
        &behavior,
        transport,
        family,
        provider_api_format,
    )
}

pub(crate) struct LocalSameFormatProviderCandidatePayloadParts {
    pub(super) transport: Arc<GatewayProviderTransportSnapshot>,
    pub(super) is_antigravity: bool,
    pub(super) is_gemini_cli: bool,
    pub(super) is_kiro: bool,
    pub(super) auth_header: Option<String>,
    pub(super) auth_value: Option<String>,
    pub(super) provider_api_format: String,
    pub(super) mapped_model: String,
    pub(super) report_kind: &'static str,
    pub(super) upstream_is_stream: bool,
    pub(super) upstream_url: String,
    pub(super) provider_request_headers: BTreeMap<String, String>,
    pub(super) provider_request_body: Option<Value>,
    pub(super) provider_request_body_base64: Option<String>,
    pub(super) transport_profile: Option<ResolvedTransportProfile>,

    pub(super) compatibility_edits: Vec<SameFormatProviderCompatibilityEdit>,
    pub(super) request_redacted: bool,
}

pub(crate) async fn resolve_local_same_format_provider_candidate_payload_parts(
    state: &AppState,
    parts: &http::request::Parts,
    trace_id: &str,
    body_json: &serde_json::Value,
    body_base64: Option<&str>,
    input: &LocalSameFormatProviderDecisionInput,
    attempt: &LocalSameFormatProviderCandidateAttempt,
    spec: LocalSameFormatProviderSpec,
) -> Result<Option<LocalSameFormatProviderCandidatePayloadParts>, GatewayError> {
    if crate::ai_serving::is_decisions_api_format(spec.api_format)
        && !crate::ai_serving::api_format_alias_matches(
            spec.api_format,
            &attempt.eligible.provider_api_format,
        )
    {
        return decisions::resolve_decisions_conversion_candidate(
            state,
            parts,
            trace_id,
            body_json,
            body_base64,
            input,
            attempt,
            spec,
        )
        .await;
    }
    resolve_native_provider_candidate_payload_parts(
        state,
        parts,
        trace_id,
        body_json,
        body_base64,
        input,
        attempt,
        spec,
    )
    .await
}

async fn resolve_native_provider_candidate_payload_parts(
    state: &AppState,
    parts: &http::request::Parts,
    trace_id: &str,
    body_json: &serde_json::Value,
    body_base64: Option<&str>,
    input: &LocalSameFormatProviderDecisionInput,
    attempt: &LocalSameFormatProviderCandidateAttempt,
    spec: LocalSameFormatProviderSpec,
) -> Result<Option<LocalSameFormatProviderCandidatePayloadParts>, GatewayError> {
    let candidate = &attempt.eligible.candidate;
    if let Some(skip_reason) = same_format_provider_operation_skip_reason(
        &attempt.eligible.transport,
        attempt.eligible.provider_api_format.as_str(),
        spec.operation,
    ) {
        mark_skipped_local_same_format_provider_candidate(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            skip_reason,
        )
        .await;
        return Ok(None);
    }
    let Some(prepared) = prepare_local_same_format_provider_candidate(
        state,
        trace_id,
        input,
        &attempt.eligible,
        attempt.candidate_index,
        &attempt.candidate_id,
        spec,
    )
    .await
    else {
        return Ok(None);
    };
    if spec.api_format == "openai:transcription"
        && !spec
            .operation
            .is_some_and(crate::ai_serving::ApiOperation::is_resource_passthrough)
    {
        return resolve_local_openai_transcription_candidate_payload_parts(
            state,
            parts,
            trace_id,
            body_json,
            body_base64,
            input,
            attempt,
            prepared,
            spec,
        )
        .await;
    }
    if spec
        .operation
        .is_some_and(crate::ai_serving::ApiOperation::is_resource_passthrough)
    {
        return resolve_local_resource_passthrough_candidate_payload_parts(
            state,
            parts,
            trace_id,
            body_json,
            body_base64,
            input,
            attempt,
            prepared,
            spec,
        )
        .await;
    }
    let model_directive_resolution = input
        .model_directive_policy
        .resolve_reasoning(spec.api_format, Some(&input.requested_model));
    let model_directive_mapping =
        match model_directive_resolution.mapping_patch_for_mapped_model(&prepared.mapped_model) {
            Ok(mapping) => mapping,
            Err(skip_reason) => {
                mark_skipped_local_same_format_provider_candidate(
                    state,
                    input,
                    trace_id,
                    candidate,
                    attempt.candidate_index,
                    &attempt.candidate_id,
                    skip_reason,
                )
                .await;
                return Ok(None);
            }
        };
    let effective_headers = input.effective_headers(&parts.headers);
    let reasoning_replay_policy = openai_responses_reasoning_replay_policy(
        prepared.transport.provider.provider_type.as_str(),
        prepared.transport.endpoint.base_url.as_str(),
        prepared.mapped_model.as_str(),
    );
    let redaction = resolve_provider_chat_pii_redaction(
        state,
        parts,
        body_json,
        &input.auth_context,
        spec.api_format,
        reasoning_replay_policy,
        &attempt.candidate_id,
    )
    .await?;
    let body_json = redaction.body_json.as_ref();
    let mut transport = Arc::clone(&prepared.transport);

    let Some(base_provider_request) =
        super::super::request::build_same_format_provider_request_body_with_compatibility_report(
            body_json,
            prepared.provider_api_format.as_str(),
            &prepared.mapped_model,
            spec,
            prepared.transport.endpoint.body_rules.as_ref(),
            Some(effective_headers),
            prepared.upstream_is_stream,
            prepared.force_body_stream_field,
            prepared.kiro_auth.as_ref(),
            prepared.is_claude_code,
            prepared.is_vertex,
            false,
            reasoning_replay_policy,
        )
    else {
        mark_skipped_local_same_format_provider_candidate_with_extra_data(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "provider_request_body_missing",
            same_format_provider_request_body_failure_extra_data(
                body_json,
                attempt.eligible.provider_api_format.as_str(),
                prepared.transport.endpoint.body_rules.as_ref(),
                if prepared.kiro_auth.is_some() {
                    "kiro_envelope"
                } else {
                    "same_format"
                },
            ),
        )
        .await;
        return Ok(None);
    };
    let mut base_provider_request_body = base_provider_request.body;
    let mut compatibility_edits = base_provider_request.compatibility_edits;
    if let Some(mapping) = model_directive_mapping.as_ref() {
        let before_mapping = base_provider_request_body.clone();
        crate::ai_serving::apply_model_directive_mapping_patch(
            &mut base_provider_request_body,
            mapping,
        );
        if before_mapping != base_provider_request_body {
            compatibility_edits.push(SameFormatProviderCompatibilityEdit {
                field: "model_directive_mapping".to_string(),
                action: SameFormatProviderCompatibilityEditAction::RuntimeRewrite,
                detail: "applied configured model directive mapping patch".to_string(),
            });
        }
        // Directive mapping is a deep-merge patch and may overwrite/add `stream`;
        // re-enforce stream-field policy afterward.
        // Kiro behavior classification already hard-requires upstream streaming,
        // and the Kiro envelope does not use a top-level body stream field.
        if prepared.kiro_auth.is_none()
            && spec.operation != Some(crate::ai_serving::ApiOperation::OpenAiMemoriesSummarize)
        {
            enforce_provider_body_stream_policy(
                &mut base_provider_request_body,
                prepared.provider_api_format.as_str(),
                prepared.upstream_is_stream,
                request_requires_body_stream_field(body_json, prepared.force_body_stream_field),
            );
        }
    }

    let source_model = body_json
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(input.requested_model.as_str());
    let codex_model_capabilities = codex_model_capabilities_for_transport(
        &transport,
        prepared.provider_api_format.as_str(),
        prepared.mapped_model.as_str(),
        source_model,
    );
    if spec.operation != Some(crate::ai_serving::ApiOperation::OpenAiMemoriesSummarize) {
        if let Err(violation) =
        crate::ai_serving::finalize_openai_provider_request_with_codex_model_capabilities_and_reasoning_replay_policy_with_search_passthrough(
            &mut base_provider_request_body,
            crate::ai_serving::OpenAiProviderRequestFinalization {
                source_api_format: spec.api_format,
                provider_api_format: prepared.provider_api_format.as_str(),
                provider_type: transport.provider.provider_type.as_str(),
                provider_model: prepared.mapped_model.as_str(),
                source_model,
                body_rules: transport.endpoint.body_rules.as_ref(),
                upstream_is_stream: prepared.upstream_is_stream,
                require_body_stream_field: request_requires_body_stream_field(
                    body_json,
                    prepared.force_body_stream_field,
                ),
            },
            codex_model_capabilities.as_ref(),
            reasoning_replay_policy,
            crate::ai_serving::planner::common::endpoint_config_allows_openai_search_passthrough(
                transport.endpoint.config.as_ref(),
            ),
        )
    {
        mark_skipped_local_same_format_provider_candidate_with_extra_data(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "provider_request_body_build_failed",
            Some(openai_provider_request_contract_failure_extra_data(
                &violation,
                spec.api_format,
                prepared.provider_api_format.as_str(),
                "same_format_provider_request_finalization",
            )),
        )
        .await;
        return Ok(None);
    }
    }

    // Same-format requests skip `apply_transport_request_body_semantics`, so the opt-in
    // Claude Code body mimicry has to be applied here as well.
    if crate::ai_serving::transport::claude_code::apply_claude_code_body_mimicry_for_transport(
        &mut base_provider_request_body,
        &transport,
        prepared.provider_api_format.as_str(),
    ) {
        compatibility_edits.push(SameFormatProviderCompatibilityEdit {
            field: "body".to_string(),
            action: SameFormatProviderCompatibilityEditAction::ProviderCompatibilityRewrite,
            detail: "applied Claude Code body mimicry for provider compatibility".to_string(),
        });
    }

    let antigravity_auth = if prepared.is_antigravity {
        let mut antigravity_support = classify_local_antigravity_request_support(
            &transport,
            &base_provider_request_body,
            AntigravityEnvelopeRequestType::Agent,
        );
        if matches!(
            antigravity_support,
            AntigravityRequestSideSupport::Unsupported(
                AntigravityRequestSideUnsupportedReason::UnsupportedAuth(
                    AntigravityRequestAuthUnsupportedReason::MissingProjectId
                )
            )
        ) {
            if let Some(hydrated) = state
                .hydrate_antigravity_project_metadata_for_transport(&transport)
                .await
            {
                transport = Arc::new(hydrated);
                antigravity_support = classify_local_antigravity_request_support(
                    &transport,
                    &base_provider_request_body,
                    AntigravityEnvelopeRequestType::Agent,
                );
            }
        }
        match antigravity_support {
            AntigravityRequestSideSupport::Supported(spec) => Some(spec.auth),
            AntigravityRequestSideSupport::Unsupported(_) => {
                mark_skipped_local_same_format_provider_candidate(
                    state,
                    input,
                    trace_id,
                    candidate,
                    attempt.candidate_index,
                    &attempt.candidate_id,
                    "transport_unsupported",
                )
                .await;
                return Ok(None);
            }
        }
    } else {
        None
    };
    let gemini_cli_auth = if prepared.behavior.is_gemini_cli {
        let mut auth = match resolve_local_gemini_cli_request_auth(&transport) {
            GeminiCliRequestAuthSupport::Supported(auth) => auth,
            GeminiCliRequestAuthSupport::Unsupported(_) => {
                mark_skipped_local_same_format_provider_candidate(
                    state,
                    input,
                    trace_id,
                    candidate,
                    attempt.candidate_index,
                    &attempt.candidate_id,
                    "transport_auth_unavailable",
                )
                .await;
                return Ok(None);
            }
        };
        if auth.project_id.is_none() {
            auth = match state
                .hydrate_gemini_cli_project_metadata_for_transport(&transport)
                .await
            {
                Some(hydrated) => {
                    transport = Arc::new(hydrated);
                    match resolve_local_gemini_cli_request_auth(&transport) {
                        GeminiCliRequestAuthSupport::Supported(auth) => auth,
                        GeminiCliRequestAuthSupport::Unsupported(_) => {
                            GeminiCliRequestAuth::default()
                        }
                    }
                }
                None => GeminiCliRequestAuth::default(),
            };
        }
        Some(auth)
    } else {
        None
    };
    let mut provider_request_body = if let Some(antigravity_auth) = antigravity_auth.as_ref() {
        match build_antigravity_safe_v1internal_request(
            antigravity_auth,
            trace_id,
            &prepared.mapped_model,
            &base_provider_request_body,
            AntigravityEnvelopeRequestType::Agent,
        ) {
            AntigravityRequestEnvelopeSupport::Supported(envelope) => envelope,
            AntigravityRequestEnvelopeSupport::Unsupported(_) => {
                mark_skipped_local_same_format_provider_candidate_with_extra_data(
                    state,
                    input,
                    trace_id,
                    candidate,
                    attempt.candidate_index,
                    &attempt.candidate_id,
                    "provider_request_body_missing",
                    same_format_provider_request_body_failure_extra_data(
                        body_json,
                        attempt.eligible.provider_api_format.as_str(),
                        prepared.transport.endpoint.body_rules.as_ref(),
                        "antigravity_envelope",
                    ),
                )
                .await;
                return Ok(None);
            }
        }
    } else if let Some(gemini_cli_auth) = gemini_cli_auth.as_ref() {
        match build_gemini_cli_v1internal_request(
            gemini_cli_auth,
            trace_id,
            &prepared.mapped_model,
            &base_provider_request_body,
        ) {
            GeminiCliRequestEnvelopeSupport::Supported(envelope) => envelope,
            GeminiCliRequestEnvelopeSupport::Unsupported(_) => {
                mark_skipped_local_same_format_provider_candidate_with_extra_data(
                    state,
                    input,
                    trace_id,
                    candidate,
                    attempt.candidate_index,
                    &attempt.candidate_id,
                    "provider_request_body_missing",
                    same_format_provider_request_body_failure_extra_data(
                        body_json,
                        attempt.eligible.provider_api_format.as_str(),
                        prepared.transport.endpoint.body_rules.as_ref(),
                        "gemini_cli_v1internal_envelope",
                    ),
                )
                .await;
                return Ok(None);
            }
        }
    } else {
        base_provider_request_body
    };
    if crate::ai_serving::transport::enforce_same_format_provider_api_operation_body_policy(
        &mut provider_request_body,
        spec.operation,
    ) {
        compatibility_edits.push(SameFormatProviderCompatibilityEdit {
            field: "stream".to_string(),
            action: SameFormatProviderCompatibilityEditAction::RuntimeRewrite,
            detail: "removed stream field for non-streaming API operation".to_string(),
        });
    }

    let is_grok = prepared
        .transport
        .provider
        .provider_type
        .trim()
        .eq_ignore_ascii_case("grok");
    let transport_profile = crate::ai_serving::transport::resolve_transport_profile(&transport);
    let upstream_url = if is_grok {
        Some(build_grok_upstream_url(&transport, GROK_CHAT_PATH))
    } else {
        super::super::request::build_same_format_upstream_url(
            parts,
            &transport,
            &prepared.mapped_model,
            prepared.provider_api_format.as_str(),
            spec,
            prepared.upstream_is_stream,
            prepared.kiro_auth.as_ref(),
            Some(&provider_request_body),
        )
    };
    let Some(upstream_url) = upstream_url else {
        mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "upstream_url_missing",
            CandidateFailureDiagnostic::upstream_url_missing(
                attempt.eligible.provider_api_format.as_str(),
                attempt.eligible.provider_api_format.as_str(),
                "same_format_provider_url",
            ),
        )
        .await;
        return Ok(None);
    };

    let mut extra_headers = antigravity_auth
        .as_ref()
        .map(build_antigravity_static_identity_headers)
        .unwrap_or_default();
    if prepared.behavior.is_gemini_cli {
        extra_headers.insert(
            "user-agent".to_string(),
            crate::ai_serving::transport::gemini_cli::gemini_cli_client_user_agent(),
        );
    }
    let Some(mut provider_request_headers) = (if is_grok {
        build_grok_browser_headers(GrokHeaderInput {
            transport: &transport,
            transport_profile: transport_profile.as_ref(),
            request_headers: Some(effective_headers),
            content_type: "application/json",
            accept: "text/event-stream",
            header_rules: transport.endpoint.header_rules.as_ref(),
            provider_request_body: &provider_request_body,
            original_request_body: body_json,
        })
    } else {
        build_same_format_provider_headers(SameFormatProviderHeadersInput {
            headers: effective_headers,
            provider_request_body: &provider_request_body,
            original_request_body: body_json,
            content_type: Some("application/json"),
            header_rules: transport.endpoint.header_rules.as_ref(),
            behavior: prepared.behavior,
            api_operation: spec.operation,
            auth_header: prepared.auth_header.as_deref(),
            auth_value: prepared.auth_value.as_deref(),
            extra_headers: &extra_headers,
            kiro_auth_config: prepared.kiro_auth.as_ref().map(|auth| &auth.auth_config),
            kiro_machine_id: prepared
                .kiro_auth
                .as_ref()
                .map(|auth| auth.machine_id.as_str()),
        })
    }) else {
        mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "transport_header_rules_apply_failed",
            CandidateFailureDiagnostic::header_rules_apply_failed(
                attempt.eligible.provider_api_format.as_str(),
                attempt.eligible.provider_api_format.as_str(),
                "same_format_provider_headers",
            ),
        )
        .await;
        return Ok(None);
    };
    crate::ai_serving::apply_codex_openai_special_headers(
        &mut provider_request_headers,
        &provider_request_body,
        effective_headers,
        transport.provider.provider_type.as_str(),
        prepared.provider_api_format.as_str(),
        Some(trace_id),
        transport.key.decrypted_auth_config.as_deref(),
    );
    let provider_model = provider_request_body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(prepared.mapped_model.as_str());
    crate::ai_serving::apply_codex_openai_responses_lite_header_for_request_body_with_capabilities(
        &mut provider_request_headers,
        Some(&provider_request_body),
        transport.provider.provider_type.as_str(),
        prepared.provider_api_format.as_str(),
        provider_model,
        source_model,
        codex_model_capabilities.as_ref(),
    );
    if spec.operation == Some(crate::ai_serving::ApiOperation::OpenAiMemoriesSummarize) {
        provider_request_headers
            .retain(|name, _| !name.eq_ignore_ascii_case(CODEX_RESPONSES_LITE_HEADER));
        provider_request_headers.insert("accept".to_string(), "application/json".to_string());
    }
    crate::ai_serving::transport::xai::insert_cli_identity_headers_if_needed(
        transport.as_ref(),
        prepared.provider_api_format.as_str(),
        &mut provider_request_headers,
    );
    if crate::ai_serving::api_format_alias_matches(
        prepared.provider_api_format.as_str(),
        "claude:messages",
    ) {
        crate::ai_serving::transport::auth::sanitize_claude_request_body_for_anthropic_version(
            &mut provider_request_body,
            &provider_request_headers,
        );
    }
    request_identity_response_encoding_when_redacted(
        &mut provider_request_headers,
        redaction.redacted,
    );

    Ok(Some(LocalSameFormatProviderCandidatePayloadParts {
        transport,
        is_antigravity: prepared.is_antigravity,
        is_gemini_cli: prepared.behavior.is_gemini_cli,
        is_kiro: prepared.is_kiro,
        auth_header: prepared.auth_header,
        auth_value: prepared.auth_value,
        provider_api_format: prepared.provider_api_format,
        mapped_model: prepared.mapped_model,
        report_kind: prepared.report_kind,
        upstream_is_stream: prepared.upstream_is_stream,
        upstream_url,
        provider_request_headers,
        provider_request_body: Some(provider_request_body),
        provider_request_body_base64: None,
        transport_profile,
        compatibility_edits,
        request_redacted: redaction.redacted,
    }))
}

async fn resolve_local_resource_passthrough_candidate_payload_parts(
    state: &AppState,
    parts: &http::request::Parts,
    trace_id: &str,
    body_json: &Value,
    body_base64: Option<&str>,
    input: &LocalSameFormatProviderDecisionInput,
    attempt: &LocalSameFormatProviderCandidateAttempt,
    prepared: PreparedSameFormatProviderCandidate,
    spec: LocalSameFormatProviderSpec,
) -> Result<Option<LocalSameFormatProviderCandidatePayloadParts>, GatewayError> {
    let candidate = &attempt.eligible.candidate;
    let transport = Arc::clone(&prepared.transport);
    let effective_headers = input.effective_headers(&parts.headers);
    let Some(upstream_url) = super::super::request::build_same_format_resource_upstream_url(
        parts,
        &transport,
        &prepared.mapped_model,
        prepared.provider_api_format.as_str(),
        spec,
        prepared.upstream_is_stream,
        prepared.kiro_auth.as_ref(),
    ) else {
        mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "upstream_url_missing",
            CandidateFailureDiagnostic::upstream_url_missing(
                spec.api_format,
                prepared.provider_api_format.as_str(),
                "resource_passthrough_url",
            ),
        )
        .await;
        return Ok(None);
    };

    let has_binary_body = body_base64
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let is_empty_bodyless = !has_binary_body
        && matches!(
            parts.method,
            http::Method::GET | http::Method::DELETE | http::Method::HEAD
        )
        && body_json.as_object().is_none_or(|object| object.is_empty());

    let mut compatibility_edits = Vec::new();
    let mut provider_request_body = None;
    let mut provider_request_body_base64 = None;
    let content_type_owned: Option<String>;
    let mut redaction_active = false;

    if has_binary_body {
        let upload_content_type = effective_headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok());
        if body_rules_apply_to_non_json_upload(
            transport.endpoint.body_rules.as_ref(),
            Some(effective_headers),
            upload_content_type,
            body_base64,
        ) {
            mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
                state,
                input,
                trace_id,
                candidate,
                attempt.candidate_index,
                &attempt.candidate_id,
                "transport_body_rules_unsupported_for_binary_upload",
                CandidateFailureDiagnostic::body_rules_unsupported_for_binary_upload(
                    spec.api_format,
                    prepared.provider_api_format.as_str(),
                    "resource_passthrough_binary_upload",
                ),
            )
            .await;
            return Ok(None);
        }
        provider_request_body_base64 = body_base64.map(|v| v.trim().to_string());
        content_type_owned = effective_headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
    } else if is_empty_bodyless {
        content_type_owned = Some(String::new());
    } else {
        let reasoning_replay_policy = openai_responses_reasoning_replay_policy(
            transport.provider.provider_type.as_str(),
            transport.endpoint.base_url.as_str(),
            prepared.mapped_model.as_str(),
        );
        let redaction = resolve_provider_chat_pii_redaction(
            state,
            parts,
            body_json,
            &input.auth_context,
            spec.api_format,
            reasoning_replay_policy,
            &attempt.candidate_id,
        )
        .await?;
        redaction_active = redaction.redacted;
        let mut next_body = redaction.body_json.into_owned();
        if let Some(obj) = next_body.as_object_mut() {
            if obj
                .get("model")
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
                && !input.requested_model.is_empty()
                && !prepared.mapped_model.is_empty()
            {
                let previous = obj
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if previous != prepared.mapped_model {
                    obj.insert(
                        "model".to_string(),
                        Value::String(prepared.mapped_model.clone()),
                    );
                    compatibility_edits.push(SameFormatProviderCompatibilityEdit {
                        field: "model".to_string(),
                        action: SameFormatProviderCompatibilityEditAction::RuntimeRewrite,
                        detail: "rewrote resource request model to mapped upstream model"
                            .to_string(),
                    });
                }
            }
        }
        if !crate::ai_serving::transport::apply_local_body_rules_with_request_headers(
            &mut next_body,
            transport.endpoint.body_rules.as_ref(),
            Some(body_json),
            Some(effective_headers),
        ) {
            mark_skipped_local_same_format_provider_candidate_with_extra_data(
                state,
                input,
                trace_id,
                candidate,
                attempt.candidate_index,
                &attempt.candidate_id,
                "provider_request_body_missing",
                same_format_provider_request_body_failure_extra_data(
                    body_json,
                    attempt.eligible.provider_api_format.as_str(),
                    transport.endpoint.body_rules.as_ref(),
                    "resource_passthrough_body_rules",
                ),
            )
            .await;
            return Ok(None);
        }
        if prepared.is_claude_code {
            let before = next_body.clone();
            crate::ai_serving::transport::claude_code::sanitize_claude_code_request_body(
                &mut next_body,
            );
            if before != next_body {
                compatibility_edits.push(SameFormatProviderCompatibilityEdit {
                    field: "body".to_string(),
                    action: SameFormatProviderCompatibilityEditAction::ProviderCompatibilityRewrite,
                    detail: "sanitized Claude Code resource body".to_string(),
                });
            }
        }
        provider_request_body = Some(next_body);
        content_type_owned = Some("application/json".to_string());
    }

    let body_for_headers = provider_request_body.as_ref().unwrap_or(body_json);
    let extra_headers = BTreeMap::new();
    let Some(mut provider_request_headers) =
        build_same_format_provider_headers(SameFormatProviderHeadersInput {
            headers: effective_headers,
            provider_request_body: body_for_headers,
            original_request_body: body_json,
            content_type: content_type_owned.as_deref(),
            header_rules: transport.endpoint.header_rules.as_ref(),
            behavior: prepared.behavior,
            api_operation: spec.operation,
            auth_header: prepared.auth_header.as_deref(),
            auth_value: prepared.auth_value.as_deref(),
            extra_headers: &extra_headers,
            kiro_auth_config: None,
            kiro_machine_id: None,
        })
    else {
        mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "transport_header_rules_apply_failed",
            CandidateFailureDiagnostic::header_rules_apply_failed(
                attempt.eligible.provider_api_format.as_str(),
                attempt.eligible.provider_api_format.as_str(),
                "resource_passthrough_headers",
            ),
        )
        .await;
        return Ok(None);
    };

    if crate::ai_serving::api_format_alias_matches(
        prepared.provider_api_format.as_str(),
        "claude:messages",
    ) {
        if let Some(body) = provider_request_body.as_mut() {
            if crate::ai_serving::transport::auth::sanitize_claude_request_body_for_anthropic_version(
                body,
                &provider_request_headers,
            ) {
                compatibility_edits.push(SameFormatProviderCompatibilityEdit {
                    field: "body".to_string(),
                    action:
                        SameFormatProviderCompatibilityEditAction::ProviderCompatibilityRewrite,
                    detail: "sanitized Claude resource body for anthropic-version compatibility"
                        .to_string(),
                });
            }
        }
    }
    request_identity_response_encoding_when_redacted(
        &mut provider_request_headers,
        redaction_active,
    );
    let transport_profile = crate::ai_serving::transport::resolve_transport_profile(&transport);
    Ok(Some(LocalSameFormatProviderCandidatePayloadParts {
        transport,
        is_antigravity: prepared.is_antigravity,
        is_gemini_cli: prepared.behavior.is_gemini_cli,
        is_kiro: prepared.is_kiro,
        auth_header: prepared.auth_header,
        auth_value: prepared.auth_value,
        provider_api_format: prepared.provider_api_format,
        mapped_model: prepared.mapped_model,
        report_kind: prepared.report_kind,
        upstream_is_stream: prepared.upstream_is_stream,
        upstream_url,
        provider_request_headers,
        provider_request_body,
        provider_request_body_base64,
        transport_profile,
        compatibility_edits,
        request_redacted: redaction_active,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn resolve_local_openai_transcription_candidate_payload_parts(
    state: &AppState,
    parts: &http::request::Parts,
    trace_id: &str,
    body_json: &Value,
    body_base64: Option<&str>,
    input: &LocalSameFormatProviderDecisionInput,
    attempt: &LocalSameFormatProviderCandidateAttempt,
    prepared: PreparedSameFormatProviderCandidate,
    spec: LocalSameFormatProviderSpec,
) -> Result<Option<LocalSameFormatProviderCandidatePayloadParts>, GatewayError> {
    let candidate = &attempt.eligible.candidate;
    if body_rules_apply_to_non_json_upload(
        prepared.transport.endpoint.body_rules.as_ref(),
        Some(input.effective_headers(&parts.headers)),
        parts
            .headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        body_base64,
    ) {
        mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "transport_body_rules_unsupported_for_binary_upload",
            CandidateFailureDiagnostic::body_rules_unsupported_for_binary_upload(
                spec.api_format,
                prepared.provider_api_format.as_str(),
                "openai_transcription_binary_upload",
            ),
        )
        .await;
        return Ok(None);
    }

    let encoded = body_base64
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| GatewayError::Client {
            status: http::StatusCode::BAD_REQUEST,
            message: crate::ai_serving::OpenAiTranscriptionRequestError::InvalidMultipart
                .detail()
                .to_string(),
        })?;
    let body = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| GatewayError::Client {
            status: http::StatusCode::BAD_REQUEST,
            message: crate::ai_serving::OpenAiTranscriptionRequestError::InvalidMultipart
                .detail()
                .to_string(),
        })?;
    let content_type = parts
        .headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| GatewayError::Client {
            status: http::StatusCode::BAD_REQUEST,
            message: crate::ai_serving::OpenAiTranscriptionRequestError::ContentType
                .detail()
                .to_string(),
        })?;
    let rewritten = crate::ai_serving::rewrite_openai_transcription_model(
        content_type,
        &body,
        &prepared.mapped_model,
    )
    .map_err(|error| GatewayError::Client {
        status: http::StatusCode::BAD_REQUEST,
        message: error.detail().to_string(),
    })?;

    let Some(upstream_url) = super::super::request::build_same_format_upstream_url(
        parts,
        &prepared.transport,
        &prepared.mapped_model,
        prepared.provider_api_format.as_str(),
        spec,
        prepared.upstream_is_stream,
        prepared.kiro_auth.as_ref(),
        None,
    ) else {
        mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "upstream_url_missing",
            CandidateFailureDiagnostic::upstream_url_missing(
                spec.api_format,
                prepared.provider_api_format.as_str(),
                "openai_transcription_url",
            ),
        )
        .await;
        return Ok(None);
    };

    let effective_headers = input.effective_headers(&parts.headers);
    let extra_headers = BTreeMap::new();
    let Some(provider_request_headers) =
        build_same_format_provider_headers(SameFormatProviderHeadersInput {
            headers: effective_headers,
            provider_request_body: body_json,
            original_request_body: body_json,
            content_type: Some(content_type),
            header_rules: prepared.transport.endpoint.header_rules.as_ref(),
            behavior: prepared.behavior,
            api_operation: spec.operation,
            auth_header: prepared.auth_header.as_deref(),
            auth_value: prepared.auth_value.as_deref(),
            extra_headers: &extra_headers,
            kiro_auth_config: prepared.kiro_auth.as_ref().map(|auth| &auth.auth_config),
            kiro_machine_id: prepared
                .kiro_auth
                .as_ref()
                .map(|auth| auth.machine_id.as_str()),
        })
    else {
        mark_skipped_local_same_format_provider_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "transport_header_rules_apply_failed",
            CandidateFailureDiagnostic::header_rules_apply_failed(
                spec.api_format,
                prepared.provider_api_format.as_str(),
                "openai_transcription_headers",
            ),
        )
        .await;
        return Ok(None);
    };
    let transport_profile =
        crate::ai_serving::transport::resolve_transport_profile(&prepared.transport);

    Ok(Some(LocalSameFormatProviderCandidatePayloadParts {
        transport: prepared.transport,
        is_antigravity: prepared.is_antigravity,
        is_gemini_cli: prepared.is_gemini_cli,
        is_kiro: prepared.is_kiro,
        auth_header: prepared.auth_header,
        auth_value: prepared.auth_value,
        provider_api_format: prepared.provider_api_format,
        mapped_model: prepared.mapped_model,
        report_kind: prepared.report_kind,
        upstream_is_stream: prepared.upstream_is_stream,
        upstream_url,
        provider_request_headers,
        provider_request_body: None,
        provider_request_body_base64: Some(
            base64::engine::general_purpose::STANDARD.encode(rewritten),
        ),
        transport_profile,
        compatibility_edits: Vec::new(),
        request_redacted: false,
    }))
}
fn same_format_provider_operation_skip_reason(
    transport: &GatewayProviderTransportSnapshot,
    provider_api_format: &str,
    operation: Option<crate::ai_serving::ApiOperation>,
) -> Option<&'static str> {
    (!crate::ai_serving::transport::transport_supports_api_operation(
        transport,
        provider_api_format,
        operation,
    ))
    .then_some("transport_operation_unsupported")
}

#[cfg(test)]
mod tests {
    use super::same_format_provider_operation_skip_reason;
    use crate::ai_serving::transport::snapshot::{
        GatewayProviderTransportEndpoint, GatewayProviderTransportKey,
        GatewayProviderTransportProvider,
    };
    use crate::ai_serving::{ApiOperation, GatewayProviderTransportSnapshot};

    fn private_adapter_transport(provider_type: &str) -> GatewayProviderTransportSnapshot {
        GatewayProviderTransportSnapshot {
            provider: GatewayProviderTransportProvider {
                id: "provider-1".to_string(),
                name: provider_type.to_string(),
                provider_type: provider_type.to_string(),
                website: None,
                is_active: true,
                keep_priority_on_conversion: false,
                enable_format_conversion: true,
                concurrent_limit: None,
                max_retries: None,
                proxy: None,
                request_timeout_secs: None,
                stream_first_byte_timeout_secs: None,
                config: None,
            },
            endpoint: GatewayProviderTransportEndpoint {
                id: "endpoint-1".to_string(),
                provider_id: "provider-1".to_string(),
                api_format: "claude:messages".to_string(),
                api_family: Some("claude".to_string()),
                endpoint_kind: Some("chat".to_string()),
                is_active: true,
                base_url: "https://private.example".to_string(),
                header_rules: None,
                body_rules: None,
                max_retries: None,
                custom_path: None,
                config: None,
                format_acceptance_config: None,
                proxy: None,
            },
            key: GatewayProviderTransportKey {
                id: "key-1".to_string(),
                provider_id: "provider-1".to_string(),
                name: "key".to_string(),
                auth_type: "oauth".to_string(),
                is_active: true,
                api_formats: None,
                auth_type_by_format: None,
                allow_auth_channel_mismatch_formats: None,
                allowed_models: None,
                capabilities: None,
                rate_multipliers: None,
                global_priority_by_format: None,
                expires_at_unix_secs: None,
                proxy: None,
                fingerprint: None,
                upstream_metadata: None,
                decrypted_api_key: String::new(),
                decrypted_auth_config: None,
            },
        }
    }

    #[test]
    fn private_adapter_count_tokens_is_rejected_by_pre_auth_operation_gate() {
        for provider_type in ["kiro", "grok"] {
            let transport = private_adapter_transport(provider_type);
            assert_eq!(
                same_format_provider_operation_skip_reason(
                    &transport,
                    "claude:messages",
                    Some(ApiOperation::ClaudeCountTokens),
                ),
                Some("transport_operation_unsupported"),
                "provider_type={provider_type}"
            );
        }
    }
}
