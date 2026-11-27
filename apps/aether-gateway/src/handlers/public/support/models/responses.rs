use aether_data_contracts::repository::candidate_selection::StoredMinimalCandidateSelectionRow;
use axum::{
    body::Body,
    http,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

const PUBLIC_MODELS_OWNER: &str = "aether";

pub(crate) fn build_models_auth_error_response(api_format: &str) -> Response<Body> {
    match api_format {
        "claude:messages" => (
            http::StatusCode::UNAUTHORIZED,
            Json(json!({
                "type": "error",
                "error": {
                    "type": "authentication_error",
                    "message": "Invalid API key provided",
                },
            })),
        )
            .into_response(),
        "gemini:generate_content" => (
            http::StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": {
                    "code": 401,
                    "message": "API key not valid. Please pass a valid API key.",
                    "status": "UNAUTHENTICATED",
                }
            })),
        )
            .into_response(),
        _ => (
            http::StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": {
                    "message": "Incorrect API key provided. You can find your API key at https://platform.openai.com/account/api-keys.",
                    "type": "invalid_request_error",
                    "param": null,
                    "code": "invalid_api_key",
                }
            })),
        )
            .into_response(),
    }
}

pub(super) fn build_models_not_found_response(model_id: &str, api_format: &str) -> Response<Body> {
    match api_format {
        "claude:messages" => (
            http::StatusCode::NOT_FOUND,
            Json(json!({
                "type": "error",
                "error": {
                    "type": "not_found_error",
                    "message": format!("Model '{model_id}' not found"),
                },
            })),
        )
            .into_response(),
        "gemini:generate_content" => (
            http::StatusCode::NOT_FOUND,
            Json(json!({
                "error": {
                    "code": 404,
                    "message": format!("models/{model_id} is not found"),
                    "status": "NOT_FOUND",
                }
            })),
        )
            .into_response(),
        _ => (
            http::StatusCode::NOT_FOUND,
            Json(json!({
                "error": {
                    "message": format!("The model '{model_id}' does not exist"),
                    "type": "invalid_request_error",
                    "param": "model",
                    "code": "model_not_found",
                }
            })),
        )
            .into_response(),
    }
}

pub(super) fn build_empty_models_list_response(api_format: &str) -> Response<Body> {
    match api_format {
        "openai:responses" => Json(json!({ "models": [] })).into_response(),
        "claude:messages" => Json(json!({
            "data": [],
            "has_more": false,
            "first_id": serde_json::Value::Null,
            "last_id": serde_json::Value::Null,
        }))
        .into_response(),
        "gemini:generate_content" => Json(json!({ "models": [] })).into_response(),
        _ => Json(json!({ "object": "list", "data": [] })).into_response(),
    }
}

pub(super) fn build_codex_models_list_response(
    models: Vec<serde_json::Value>,
    etag: Option<&str>,
) -> Response<Body> {
    let mut response = Json(json!({ "models": models })).into_response();
    if let Some(etag) = etag.and_then(|value| http::HeaderValue::from_str(value).ok()) {
        response.headers_mut().insert(http::header::ETAG, etag);
    }
    response
}

pub(super) fn build_openai_models_list_response(
    rows: &[StoredMinimalCandidateSelectionRow],
) -> Response<Body> {
    Json(json!({
        "object": "list",
        "data": rows.iter().map(|row| {
            json!({
                "id": row.global_model_name,
                "object": "model",
                "created": 0,
                "owned_by": PUBLIC_MODELS_OWNER,
            })
        }).collect::<Vec<_>>(),
    }))
    .into_response()
}

pub(super) fn build_openai_model_detail_response(
    row: &StoredMinimalCandidateSelectionRow,
) -> Response<Body> {
    Json(json!({
        "id": row.global_model_name,
        "object": "model",
        "created": 0,
        "owned_by": PUBLIC_MODELS_OWNER,
    }))
    .into_response()
}

fn infer_claude_model_created_at(model_id: &str) -> String {
    // Parse trailing YYYYMMDD release suffix (e.g. claude-sonnet-4-20250514) into RFC 3339.
    if let Some(tail) = model_id.rsplit('-').next() {
        let bytes = tail.as_bytes();
        if bytes.len() == 8 && bytes.iter().all(u8::is_ascii_digit) {
            let year = &tail[0..4];
            let month = &tail[4..6];
            let day = &tail[6..8];
            if ("2020"..="2035").contains(&year)
                && ("01"..="12").contains(&month)
                && ("01"..="31").contains(&day)
            {
                return format!("{year}-{month}-{day}T00:00:00Z");
            }
        }
    }
    "2026-01-01T00:00:00Z".to_string()
}

fn build_claude_model_value(row: &StoredMinimalCandidateSelectionRow) -> serde_json::Value {
    let model_id = row.global_model_name.as_str();
    let lower = model_id.to_ascii_lowercase();
    let supports_adaptive_effort = aether_ai_formats::claude_model_uses_adaptive_effort(model_id);
    let max_input_tokens: u64 = if lower.contains("1m")
        || lower.contains("opus-5")
        || lower.contains("sonnet-5")
        || lower.contains("opus-4-7")
        || lower.contains("sonnet-4-6")
        || lower.contains("opus-4-6")
    {
        1_000_000
    } else {
        200_000
    };
    let max_tokens: u64 = if lower.contains("opus-5")
        || lower.contains("sonnet-5")
        || lower.contains("opus-4-7")
        || lower.contains("opus-4-6")
        || lower.contains("sonnet-4-6")
        || lower.contains("sonnet-4")
    {
        64_000
    } else if lower.contains("opus-4") {
        32_000
    } else {
        8_192
    };
    json!({
        "id": model_id,
        "type": "model",
        "display_name": model_id,
        "created_at": infer_claude_model_created_at(model_id),
        "max_input_tokens": max_input_tokens,
        "max_tokens": max_tokens,
        "capabilities": {
            "batch": { "supported": true },
            "citations": { "supported": true },
            "code_execution": { "supported": true },
            "context_management": { "supported": true },
            "effort": { "supported": supports_adaptive_effort },
            "image_input": { "supported": true },
            "pdf_input": { "supported": true },
            "structured_outputs": { "supported": true },
            "thinking": {
                "supported": true,
                "types": {
                    "adaptive": { "supported": supports_adaptive_effort },
                    "enabled": { "supported": true }
                }
            }
        }
    })
}

pub(super) fn build_claude_models_list_response(
    rows: &[StoredMinimalCandidateSelectionRow],
    before_id: Option<&str>,
    after_id: Option<&str>,
    limit: usize,
) -> Response<Body> {
    let model_data = rows
        .iter()
        .map(build_claude_model_value)
        .collect::<Vec<_>>();

    let mut start_idx = 0usize;
    if let Some(after_id) = after_id {
        if let Some(index) = model_data.iter().position(|item| item["id"] == after_id) {
            start_idx = index.saturating_add(1);
        }
    }
    let mut end_idx = model_data.len();
    if let Some(before_id) = before_id {
        if let Some(index) = model_data.iter().position(|item| item["id"] == before_id) {
            end_idx = index;
        }
    }
    let window = &model_data[start_idx.min(end_idx)..end_idx];
    let paginated = window.iter().take(limit).cloned().collect::<Vec<_>>();
    let first_id = paginated
        .first()
        .and_then(|item| item.get("id"))
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let last_id = paginated
        .last()
        .and_then(|item| item.get("id"))
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    Json(json!({
        "data": paginated,
        "has_more": window.len() > limit,
        "first_id": first_id,
        "last_id": last_id,
    }))
    .into_response()
}

pub(super) fn build_claude_model_detail_response(
    row: &StoredMinimalCandidateSelectionRow,
) -> Response<Body> {
    Json(build_claude_model_value(row)).into_response()
}

fn infer_gemini_model_limits(model_id: &str) -> (u64, u64) {
    let lower = model_id.trim().to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(lower.as_str());
    if name.contains("embedding") {
        if name.contains("embedding-2") {
            return (8_192, 3_072);
        }
        return (2_048, 768);
    }
    if name.starts_with("gemini-4")
        || name.starts_with("gemini-3")
        || name.starts_with("gemini-2.5")
        || name.starts_with("gemini-2-5")
    {
        let input = if name.contains("pro") || name.contains("hydrogen") || name.contains("neon") {
            2_097_152
        } else {
            1_048_576
        };
        return (input, 65_536);
    }
    if name.starts_with("gemini-2.0") || name.starts_with("gemini-2-0") {
        return (1_048_576, 8_192);
    }
    if name.starts_with("gemini-1.5") || name.starts_with("gemini-1-5") {
        let input = if name.contains("pro") {
            2_097_152
        } else {
            1_048_576
        };
        return (input, 8_192);
    }
    (1_048_576, 65_536)
}

fn infer_gemini_supported_generation_methods(model_id: &str) -> Vec<&'static str> {
    let lower = model_id.trim().to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(lower.as_str());
    if name.contains("embedding") {
        return vec![
            "embedContent",
            "batchEmbedContents",
            "asyncBatchEmbedContent",
        ];
    }
    if name.starts_with("veo-") {
        return vec!["predictLongRunning"];
    }
    if name.starts_with("imagen-") {
        return vec!["predict"];
    }
    let mut methods = vec![
        "generateContent",
        "streamGenerateContent",
        "countTokens",
        "batchGenerateContent",
        "createCachedContent",
    ];
    if name.starts_with("gemini-2") || name.starts_with("gemini-3") || name.starts_with("gemini-4")
    {
        methods.push("bidiGenerateContent");
    }
    methods
}

fn build_gemini_model_value(row: &StoredMinimalCandidateSelectionRow) -> serde_json::Value {
    let (input_token_limit, output_token_limit) = infer_gemini_model_limits(&row.global_model_name);
    let supported_methods = infer_gemini_supported_generation_methods(&row.global_model_name);
    json!({
        "name": format!("models/{}", row.global_model_name),
        "baseModelId": row.global_model_name,
        "version": "001",
        "displayName": row.global_model_name,
        "description": format!("Model {}", row.global_model_name),
        "inputTokenLimit": input_token_limit,
        "outputTokenLimit": output_token_limit,
        "supportedGenerationMethods": supported_methods,
        "temperature": 1.0,
        "maxTemperature": 2.0,
        "topP": 0.95,
        "topK": 64,
    })
}

pub(super) fn build_gemini_models_list_response(
    rows: &[StoredMinimalCandidateSelectionRow],
    page_size: usize,
    page_token: Option<&str>,
) -> Response<Body> {
    let start_idx = page_token
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let end_idx = start_idx.saturating_add(page_size);
    let window = rows
        .iter()
        .skip(start_idx)
        .take(page_size)
        .map(build_gemini_model_value)
        .collect::<Vec<_>>();
    let mut payload = json!({ "models": window });
    if end_idx < rows.len() {
        payload["nextPageToken"] = serde_json::Value::String(end_idx.to_string());
    }
    Json(payload).into_response()
}

pub(super) fn build_gemini_model_detail_response(
    row: &StoredMinimalCandidateSelectionRow,
) -> Response<Body> {
    Json(build_gemini_model_value(row)).into_response()
}
