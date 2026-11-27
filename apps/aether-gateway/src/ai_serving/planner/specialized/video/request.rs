use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::ai_serving::planner::candidate_preparation::{
    prepare_header_authenticated_candidate, resolve_candidate_mapped_model, OauthPreparationContext,
};
use crate::ai_serving::planner::spec_metadata::local_video_create_spec_metadata;
use crate::ai_serving::transport::xai::video::{
    convert_openai_video_request, is_explicit_native_video_path, is_native_video_request,
};
use crate::ai_serving::transport::{
    build_video_create_headers, build_video_create_request_body, build_video_create_upstream_url,
    resolve_video_create_auth, video_create_transport_unsupported_reason,
    ProviderVideoCreateFamily, ProviderVideoCreateHeadersInput,
};
use crate::ai_serving::{
    apply_xai_upstream_payload_edits, CandidateFailureDiagnostic, GatewayProviderTransportSnapshot,
    PlannerAppState,
};
use crate::{AppState, GatewayError};

use super::support::{
    mark_skipped_local_video_candidate, mark_skipped_local_video_candidate_with_failure_diagnostic,
    LocalVideoCreateCandidateAttempt, LocalVideoCreateDecisionInput,
};
use super::{LocalVideoCreateFamily, LocalVideoCreateSpec};

pub(super) struct LocalVideoCreateCandidatePayloadParts {
    pub(super) transport: Arc<GatewayProviderTransportSnapshot>,
    pub(super) auth_header: String,
    pub(super) auth_value: String,
    pub(super) mapped_model: String,
    pub(super) provider_request_headers: BTreeMap<String, String>,
    pub(super) provider_request_body: Value,
    pub(super) provider_request_body_base64: Option<String>,
    pub(super) content_type: Option<String>,
    pub(super) upstream_url: String,
}

pub(super) async fn resolve_local_video_create_candidate_payload_parts(
    state: &AppState,
    parts: &http::request::Parts,
    body_json: &serde_json::Value,
    body_base64: Option<&str>,
    trace_id: &str,
    input: &LocalVideoCreateDecisionInput,
    attempt: &LocalVideoCreateCandidateAttempt,
    spec: LocalVideoCreateSpec,
) -> Result<Option<LocalVideoCreateCandidatePayloadParts>, GatewayError> {
    let spec_metadata = local_video_create_spec_metadata(spec);
    let candidate = &attempt.eligible.candidate;
    let transport = &attempt.eligible.transport;
    let effective_headers = input.effective_headers(&parts.headers);
    if is_explicit_native_video_path(parts.uri.path())
        && !transport.provider.provider_type.eq_ignore_ascii_case("xai")
    {
        return Ok(None);
    }

    let provider_family = provider_video_create_family(spec.family);
    let transport_unsupported_reason = video_create_transport_unsupported_reason(
        transport,
        provider_family,
        spec_metadata.api_format,
    );
    if let Some(skip_reason) = transport_unsupported_reason {
        mark_skipped_local_video_candidate(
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

    let prepared_candidate = match prepare_header_authenticated_candidate(
        PlannerAppState::new(state),
        transport,
        candidate,
        resolve_video_create_auth(transport, provider_family),
        OauthPreparationContext {
            trace_id,
            api_format: spec_metadata.api_format,
            operation: "video_create_candidate_request",
        },
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(skip_reason) => {
            mark_skipped_local_video_candidate(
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
    let auth_header = prepared_candidate.auth_header;
    let auth_value = prepared_candidate.auth_value;

    let mapped_model = match resolve_candidate_mapped_model(candidate) {
        Ok(mapped_model) => mapped_model,
        Err(skip_reason) => {
            mark_skipped_local_video_candidate(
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

    let Some(upstream_url) = build_video_create_upstream_url(
        transport,
        parts.uri.path(),
        parts.uri.query(),
        &mapped_model,
        provider_family,
    ) else {
        mark_skipped_local_video_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "upstream_url_missing",
            CandidateFailureDiagnostic::upstream_url_missing(
                spec_metadata.api_format,
                spec_metadata.api_format,
                "video_upstream_url",
            ),
        )
        .await;
        return Ok(None);
    };

    let Some(mut provider_request_body) = build_video_create_request_body(
        body_json,
        provider_family,
        &mapped_model,
        transport.endpoint.body_rules.as_ref(),
        Some(effective_headers),
    ) else {
        mark_skipped_local_video_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "transport_body_rules_apply_failed",
            CandidateFailureDiagnostic::body_rules_apply_failed(
                spec_metadata.api_format,
                spec_metadata.api_format,
                "video_body_rules",
            ),
        )
        .await;
        return Ok(None);
    };
    let raw_content_type = effective_headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let is_multipart_upload = body_base64.is_some_and(|value| !value.trim().is_empty())
        && raw_content_type
            .is_some_and(|value| value.to_ascii_lowercase().contains("multipart/form-data"));
    let is_xai = transport.provider.provider_type.eq_ignore_ascii_case("xai");

    let (provider_request_body_base64, resolved_content_type) =
        if is_xai {
            if !is_native_video_request(&transport.provider.provider_type, parts.uri.path()) {
                provider_request_body = convert_openai_video_request(&provider_request_body)
                    .map_err(|message| GatewayError::Client {
                        status: http::StatusCode::BAD_REQUEST,
                        message: message.to_string(),
                    })?;
            } else if is_multipart_upload {
                if let Some(image_url) = provider_request_body
                    .get("input_reference")
                    .and_then(|value| value.get("image_url"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
                {
                    if let Some(object) = provider_request_body.as_object_mut() {
                        object.remove("input_reference");
                        object.insert("image".to_string(), serde_json::json!({ "url": image_url }));
                    }
                }
            }
            (
                None,
                if is_multipart_upload {
                    Some("application/json".to_string())
                } else {
                    raw_content_type.map(ToOwned::to_owned)
                },
            )
        } else if provider_family == ProviderVideoCreateFamily::OpenAi && is_multipart_upload {
            if crate::ai_serving::transport::body_rules_apply_to_non_json_upload(
                transport.endpoint.body_rules.as_ref(),
                Some(effective_headers),
                raw_content_type,
                body_base64,
            ) {
                mark_skipped_local_video_candidate_with_failure_diagnostic(
                    state,
                    input,
                    trace_id,
                    candidate,
                    attempt.candidate_index,
                    &attempt.candidate_id,
                    "transport_body_rules_unsupported_for_binary_upload",
                    CandidateFailureDiagnostic::body_rules_unsupported_for_binary_upload(
                        spec_metadata.api_format,
                        spec_metadata.api_format,
                        "video_create_multipart",
                    ),
                )
                .await;
                return Ok(None);
            }
            use base64::Engine as _;
            let upload_content_type = raw_content_type.unwrap_or("multipart/form-data");
            let raw_b64 = body_base64.unwrap_or_default().trim();
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(raw_b64)
                .map_err(|_| GatewayError::Client {
                    status: http::StatusCode::BAD_REQUEST,
                    message: "invalid multipart video request body".to_string(),
                })?;
            let rewritten = if mapped_model.trim().is_empty() {
                decoded
            } else {
                crate::ai_serving::replace_multipart_text_field(
                    upload_content_type,
                    &decoded,
                    "model",
                    mapped_model.as_str(),
                )
                .unwrap_or(decoded)
            };
            (
                Some(base64::engine::general_purpose::STANDARD.encode(rewritten)),
                Some(upload_content_type.to_string()),
            )
        } else {
            (None, raw_content_type.map(ToOwned::to_owned))
        };
    apply_xai_upstream_payload_edits(
        &mut provider_request_body,
        transport.provider.provider_type.as_str(),
        spec_metadata.api_format,
    );

    let Some(mut provider_request_headers) =
        build_video_create_headers(ProviderVideoCreateHeadersInput {
            transport,
            headers: effective_headers,
            auth_header: &auth_header,
            auth_value: &auth_value,
            header_rules: transport.endpoint.header_rules.as_ref(),
            provider_request_body: &provider_request_body,
            original_request_body: body_json,
        })
    else {
        mark_skipped_local_video_candidate_with_failure_diagnostic(
            state,
            input,
            trace_id,
            candidate,
            attempt.candidate_index,
            &attempt.candidate_id,
            "transport_header_rules_apply_failed",
            CandidateFailureDiagnostic::header_rules_apply_failed(
                spec_metadata.api_format,
                spec_metadata.api_format,
                "video_header_rules",
            ),
        )
        .await;
        return Ok(None);
    };
    if is_xai && is_multipart_upload {
        provider_request_headers.insert("content-type".to_string(), "application/json".to_string());
    }

    Ok(Some(LocalVideoCreateCandidatePayloadParts {
        transport: Arc::clone(transport),
        auth_header,
        auth_value,
        mapped_model,
        provider_request_headers,
        provider_request_body,
        provider_request_body_base64,
        content_type: resolved_content_type,
        upstream_url,
    }))
}

fn provider_video_create_family(family: LocalVideoCreateFamily) -> ProviderVideoCreateFamily {
    match family {
        LocalVideoCreateFamily::OpenAi => ProviderVideoCreateFamily::OpenAi,
        LocalVideoCreateFamily::Gemini => ProviderVideoCreateFamily::Gemini,
    }
}
