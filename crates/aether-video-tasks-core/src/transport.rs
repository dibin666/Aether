use serde_json::{json, Map, Value};

use crate::LocalVideoTaskStatus;

pub fn parse_video_content_variant(query_string: Option<&str>) -> Option<&'static str> {
    let mut variant = "video";
    if let Some(query_string) = query_string {
        for (key, value) in url::form_urlencoded::parse(query_string.as_bytes()) {
            if key == "variant" {
                variant = match value.as_ref() {
                    "video" => "video",
                    "thumbnail" => "thumbnail",
                    "spritesheet" => "spritesheet",
                    _ => return None,
                };
            }
        }
    }
    Some(variant)
}

pub fn gemini_metadata_video_url(metadata: &Value) -> Option<String> {
    metadata.get("response").and_then(gemini_response_video_url)
}

pub(crate) fn gemini_response_video_url(response: &Value) -> Option<String> {
    response
        .get("generateVideoResponse")
        .and_then(|value| value.get("generatedSamples"))
        .and_then(Value::as_array)
        .and_then(|value| value.first())
        .and_then(|value| value.get("video"))
        .and_then(|value| value.get("uri"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub(crate) fn gemini_video_metadata(video_url: Option<&str>) -> Value {
    match video_url {
        Some(video_url) => json!({
            "response": {
                "generateVideoResponse": {
                    "generatedSamples": [{"video": {"uri": video_url}}]
                }
            }
        }),
        None => json!({}),
    }
}

pub(crate) fn gemini_video_metadata_from_provider_body(
    provider_body: &Map<String, Value>,
) -> Value {
    let mut result = Map::new();
    if let Some(generate_video_response) = provider_body
        .get("response")
        .and_then(|value| value.get("generateVideoResponse"))
        .and_then(Value::as_object)
    {
        let mut sanitized_gvr = Map::new();
        if let Some(samples) = generate_video_response
            .get("generatedSamples")
            .and_then(Value::as_array)
        {
            let sanitized_samples = samples
                .iter()
                .filter_map(|sample| {
                    let video = sample.get("video").and_then(Value::as_object)?;
                    let uri = video.get("uri").and_then(Value::as_str)?;
                    let mut out_video = Map::new();
                    out_video.insert("uri".to_string(), Value::String(uri.to_string()));
                    if let Some(mime) = video.get("mimeType").and_then(Value::as_str) {
                        out_video.insert("mimeType".to_string(), Value::String(mime.to_string()));
                    }
                    Some(json!({ "video": Value::Object(out_video) }))
                })
                .collect::<Vec<_>>();
            if !sanitized_samples.is_empty() {
                sanitized_gvr.insert(
                    "generatedSamples".to_string(),
                    Value::Array(sanitized_samples),
                );
            }
        }
        if let Some(count) = generate_video_response.get("raiMediaFilteredCount") {
            if count.is_u64() || count.is_i64() {
                sanitized_gvr.insert("raiMediaFilteredCount".to_string(), count.clone());
            }
        }
        if let Some(reasons) = generate_video_response
            .get("raiMediaFilteredReasons")
            .and_then(Value::as_array)
        {
            let safe_reasons = reasons
                .iter()
                .filter_map(Value::as_str)
                .map(|reason| Value::String(reason.to_string()))
                .collect::<Vec<_>>();
            if !safe_reasons.is_empty() {
                sanitized_gvr.insert(
                    "raiMediaFilteredReasons".to_string(),
                    Value::Array(safe_reasons),
                );
            }
        }
        if !sanitized_gvr.is_empty() {
            result.insert(
                "response".to_string(),
                json!({ "generateVideoResponse": Value::Object(sanitized_gvr) }),
            );
        }
    }
    if let Some(op_metadata) = provider_body.get("metadata").and_then(Value::as_object) {
        let mut safe_meta = Map::new();
        for key in [
            "progressPercent",
            "createTime",
            "endTime",
            "state",
            "requestedCancellation",
        ] {
            if let Some(value) = op_metadata.get(key) {
                if value.is_number() || value.is_boolean() || value.is_string() {
                    safe_meta.insert(key.to_string(), value.clone());
                }
            }
        }
        if !safe_meta.is_empty() {
            result.insert("operationMetadata".to_string(), Value::Object(safe_meta));
        }
    }
    Value::Object(result)
}

pub(crate) fn sanitize_gemini_video_metadata(metadata: &Value) -> Value {
    let mut result = Map::new();
    if let Some(response) = metadata.get("response").and_then(Value::as_object) {
        let fake_provider =
            Map::from_iter([("response".to_string(), Value::Object(response.clone()))]);
        let sanitized = gemini_video_metadata_from_provider_body(&fake_provider);
        if let Some(sanitized_response) = sanitized.get("response").cloned() {
            result.insert("response".to_string(), sanitized_response);
        }
    }
    if let Some(op_meta) = metadata.get("operationMetadata").and_then(Value::as_object) {
        let fake_provider =
            Map::from_iter([("metadata".to_string(), Value::Object(op_meta.clone()))]);
        let sanitized = gemini_video_metadata_from_provider_body(&fake_provider);
        if let Some(sanitized_op_meta) = sanitized.get("operationMetadata").cloned() {
            result.insert("operationMetadata".to_string(), sanitized_op_meta);
        }
    }
    Value::Object(result)
}

pub fn map_openai_task_status(status: LocalVideoTaskStatus) -> &'static str {
    match status {
        LocalVideoTaskStatus::Submitted | LocalVideoTaskStatus::Queued => "queued",
        LocalVideoTaskStatus::Processing => "processing",
        LocalVideoTaskStatus::Completed => "completed",
        LocalVideoTaskStatus::Failed
        | LocalVideoTaskStatus::Cancelled
        | LocalVideoTaskStatus::Expired => "failed",
        LocalVideoTaskStatus::Deleted => "deleted",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::LocalVideoTaskStatus;

    use super::{gemini_metadata_video_url, map_openai_task_status, parse_video_content_variant};

    #[test]
    fn parses_supported_video_content_variants() {
        assert_eq!(parse_video_content_variant(None), Some("video"));
        assert_eq!(
            parse_video_content_variant(Some("variant=thumbnail")),
            Some("thumbnail")
        );
        assert_eq!(
            parse_video_content_variant(Some("variant=spritesheet")),
            Some("spritesheet")
        );
        assert_eq!(parse_video_content_variant(Some("variant=invalid")), None);
    }

    #[test]
    fn extracts_gemini_metadata_video_url() {
        let metadata = json!({
            "response": {
                "generateVideoResponse": {
                    "generatedSamples": [
                        {
                            "video": {
                                "uri": "https://example.com/video.mp4"
                            }
                        }
                    ]
                }
            }
        });

        assert_eq!(
            gemini_metadata_video_url(&metadata).as_deref(),
            Some("https://example.com/video.mp4")
        );
    }

    #[test]
    fn maps_openai_task_status() {
        assert_eq!(
            map_openai_task_status(LocalVideoTaskStatus::Queued),
            "queued"
        );
        assert_eq!(
            map_openai_task_status(LocalVideoTaskStatus::Completed),
            "completed"
        );
        assert_eq!(
            map_openai_task_status(LocalVideoTaskStatus::Failed),
            "failed"
        );
    }
}
