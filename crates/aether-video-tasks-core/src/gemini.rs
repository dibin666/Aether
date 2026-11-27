use aether_contracts::{ExecutionPlan, RequestBody};
use aether_data_contracts::repository::video_tasks::{
    StoredVideoTask, UpsertVideoTask, VideoTaskStatus,
};
use serde_json::{json, Map, Value};

use crate::transport::gemini_video_metadata_from_provider_body;
use crate::types::sanitize_video_task_error_code;
use crate::{
    build_video_follow_up_report_context, current_unix_timestamp_secs, gemini_metadata_video_url,
    request_body_string, request_body_u32, resolve_follow_up_auth, GeminiVideoTaskSeed,
    LocalVideoTaskFollowUpPlan, LocalVideoTaskReadResponse, LocalVideoTaskStatus,
    VideoFollowUpReportContextInput, DEFAULT_VIDEO_TASK_MAX_POLL_COUNT,
    DEFAULT_VIDEO_TASK_POLL_INTERVAL_SECONDS,
};

pub fn map_gemini_stored_task_to_read_response(
    task: StoredVideoTask,
) -> LocalVideoTaskReadResponse {
    match task.status {
        VideoTaskStatus::Cancelled => LocalVideoTaskReadResponse {
            status_code: 404,
            body_json: json!({"detail": "Video task was cancelled"}),
        },
        VideoTaskStatus::Deleted => LocalVideoTaskReadResponse {
            status_code: 404,
            body_json: json!({"detail": "Video task not found"}),
        },
        VideoTaskStatus::Completed => LocalVideoTaskReadResponse {
            status_code: 200,
            body_json: build_gemini_completed_body(task),
        },
        VideoTaskStatus::Failed | VideoTaskStatus::Expired => LocalVideoTaskReadResponse {
            status_code: 200,
            body_json: build_gemini_failed_body(task),
        },
        _ => LocalVideoTaskReadResponse {
            status_code: 200,
            body_json: build_gemini_pending_body(task),
        },
    }
}

fn stored_task_gemini_metadata(task: &StoredVideoTask) -> Option<&Value> {
    task.request_metadata
        .as_ref()
        .and_then(|metadata| metadata.get("rust_local_snapshot"))
        .and_then(|snapshot| snapshot.get("Gemini"))
        .and_then(|gemini| gemini.get("metadata"))
}

fn build_gemini_client_completed_body(
    operation_name: &str,
    short_id: &str,
    metadata: Option<&Value>,
) -> Value {
    let stored_gvr = metadata
        .and_then(|value| value.get("response"))
        .and_then(|value| value.get("generateVideoResponse"));
    let sample_count = stored_gvr
        .and_then(|gvr| gvr.get("generatedSamples"))
        .and_then(Value::as_array)
        .map(|samples| samples.len())
        .unwrap_or(1)
        .max(1);
    let samples = (0..sample_count)
        .map(|idx| {
            let uri = if idx == 0 {
                format!("/v1beta/files/aev_{short_id}:download?alt=media")
            } else {
                format!("/v1beta/files/aev_{short_id}:download?alt=media&index={idx}")
            };
            let mime_type = stored_gvr
                .and_then(|gvr| gvr.get("generatedSamples"))
                .and_then(Value::as_array)
                .and_then(|arr| arr.get(idx))
                .and_then(|sample| sample.get("video"))
                .and_then(|video| video.get("mimeType"))
                .and_then(Value::as_str)
                .unwrap_or("video/mp4");
            json!({
                "video": {
                    "uri": uri,
                    "mimeType": mime_type
                }
            })
        })
        .collect::<Vec<_>>();
    let mut gvr = Map::from_iter([("generatedSamples".to_string(), Value::Array(samples))]);
    if let Some(count) = stored_gvr.and_then(|g| g.get("raiMediaFilteredCount")) {
        gvr.insert("raiMediaFilteredCount".to_string(), count.clone());
    }
    if let Some(reasons) = stored_gvr.and_then(|g| g.get("raiMediaFilteredReasons")) {
        gvr.insert("raiMediaFilteredReasons".to_string(), reasons.clone());
    }
    let mut body = json!({
        "name": operation_name,
        "done": true,
        "response": {
            "generateVideoResponse": Value::Object(gvr)
        }
    });
    if let Some(op_metadata) = metadata.and_then(|value| value.get("operationMetadata")) {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("metadata".to_string(), op_metadata.clone());
        }
    }
    body
}

fn build_gemini_client_pending_body(operation_name: &str, metadata: Option<&Value>) -> Value {
    json!({
        "name": operation_name,
        "done": false,
        "metadata": metadata
            .and_then(|value| value.get("operationMetadata"))
            .cloned()
            .unwrap_or_else(|| json!({})),
    })
}

pub fn build_gemini_operation_payload_from_stored_task(task: &StoredVideoTask) -> Value {
    let operation_name = stored_task_operation_name(task);
    let metadata = stored_task_gemini_metadata(task);
    match task.status {
        VideoTaskStatus::Completed => build_gemini_client_completed_body(
            &operation_name,
            task.short_id.as_deref().unwrap_or_default(),
            metadata,
        ),
        VideoTaskStatus::Failed | VideoTaskStatus::Expired => json!({
            "name": operation_name,
            "done": true,
            "error": {
                "code": sanitize_video_task_error_code(task.error_code.clone())
                    .unwrap_or_else(|| "unknown".to_string()),
                "message": "Video generation failed",
            }
        }),
        _ => build_gemini_client_pending_body(&operation_name, metadata),
    }
}

fn build_gemini_completed_body(task: StoredVideoTask) -> Value {
    let operation_name = stored_task_operation_name(&task);
    let short_id = task.short_id.as_deref().unwrap_or_default();
    let metadata = stored_task_gemini_metadata(&task);
    build_gemini_client_completed_body(&operation_name, short_id, metadata)
}

fn build_gemini_failed_body(task: StoredVideoTask) -> Value {
    json!({
        "name": stored_task_operation_name(&task),
        "done": true,
        "error": {
            "code": sanitize_video_task_error_code(task.error_code)
                .unwrap_or_else(|| "unknown".to_string()),
            "message": "Video generation failed",
        }
    })
}

fn build_gemini_pending_body(task: StoredVideoTask) -> Value {
    let operation_name = stored_task_operation_name(&task);
    let metadata = stored_task_gemini_metadata(&task);
    build_gemini_client_pending_body(&operation_name, metadata)
}

fn stored_task_operation_name(task: &StoredVideoTask) -> String {
    let model = task.model.clone().unwrap_or_else(|| "unknown".to_string());
    let short_id = task.short_id.clone().unwrap_or_else(|| task.id.clone());
    format!("models/{model}/operations/{short_id}")
}

impl GeminiVideoTaskSeed {
    pub fn apply_provider_body(&mut self, provider_body: &Map<String, Value>) {
        let done = provider_body
            .get("done")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if done {
            let error = provider_body.get("error").and_then(Value::as_object);
            if let Some(error) = error {
                self.status = LocalVideoTaskStatus::Failed;
                self.progress_percent = 100;
                self.error_code = sanitize_video_task_error_code(
                    error
                        .get("code")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                );
                self.error_message = None;
            } else {
                self.status = LocalVideoTaskStatus::Completed;
                self.progress_percent = 100;
                self.error_code = None;
                self.error_message = None;
            }
            self.metadata = if error.is_none() {
                gemini_video_metadata_from_provider_body(provider_body)
            } else {
                json!({})
            };
            return;
        }

        self.status = LocalVideoTaskStatus::Processing;
        self.progress_percent = 50;
        self.error_code = None;
        self.error_message = None;
        let partial = gemini_video_metadata_from_provider_body(provider_body);
        self.metadata = partial
            .get("operationMetadata")
            .cloned()
            .map(|operation_metadata| json!({ "operationMetadata": operation_metadata }))
            .unwrap_or_else(|| json!({}));
    }

    pub fn build_get_follow_up_plan(&self, trace_id: &str) -> Option<ExecutionPlan> {
        if !matches!(
            self.status,
            LocalVideoTaskStatus::Submitted
                | LocalVideoTaskStatus::Queued
                | LocalVideoTaskStatus::Processing
        ) {
            return None;
        }

        let operation_path = self.resolve_operation_path()?;
        let mut headers = self.transport.headers.clone();
        headers.remove("content-type");
        headers.remove("content-length");

        Some(ExecutionPlan {
            request_id: trace_id.to_string(),
            candidate_id: None,
            provider_name: self.transport.provider_name.clone(),
            provider_id: self.transport.provider_id.clone(),
            endpoint_id: self.transport.endpoint_id.clone(),
            key_id: self.transport.key_id.clone(),
            method: "GET".to_string(),
            url: format!(
                "{}/v1beta/{}",
                self.transport.upstream_base_url.trim_end_matches('/'),
                operation_path
            ),
            headers,
            content_type: None,
            content_encoding: None,
            body: RequestBody {
                json_body: None,
                body_bytes_b64: None,
                body_ref: None,
            },
            stream: false,
            client_api_format: "gemini:video".to_string(),
            provider_api_format: "gemini:video".to_string(),
            model_name: Some(self.model.clone()),
            proxy: self.transport.proxy.clone(),
            transport_profile: self.transport.transport_profile.clone(),
            timeouts: self.transport.timeouts.clone(),
        })
    }

    pub fn build_cancel_follow_up_plan(
        &self,
        fallback_user_id: Option<&str>,
        fallback_api_key_id: Option<&str>,
        trace_id: &str,
    ) -> Option<LocalVideoTaskFollowUpPlan> {
        if !matches!(
            self.status,
            LocalVideoTaskStatus::Submitted
                | LocalVideoTaskStatus::Queued
                | LocalVideoTaskStatus::Processing
        ) {
            return None;
        }
        let (user_id, api_key_id) = resolve_follow_up_auth(
            self.user_id.as_deref(),
            self.api_key_id.as_deref(),
            fallback_user_id,
            fallback_api_key_id,
        )?;

        let operation_path = self.resolve_operation_path()?;
        let mut headers = self.transport.headers.clone();
        let content_type = self
            .transport
            .content_type
            .clone()
            .unwrap_or_else(|| "application/json".to_string());
        headers
            .entry("content-type".to_string())
            .or_insert_with(|| content_type.clone());

        Some(LocalVideoTaskFollowUpPlan {
            plan: ExecutionPlan {
                request_id: trace_id.to_string(),
                candidate_id: None,
                provider_name: self.transport.provider_name.clone(),
                provider_id: self.transport.provider_id.clone(),
                endpoint_id: self.transport.endpoint_id.clone(),
                key_id: self.transport.key_id.clone(),
                method: "POST".to_string(),
                url: format!(
                    "{}/v1beta/{}:cancel",
                    self.transport.upstream_base_url.trim_end_matches('/'),
                    operation_path
                ),
                headers,
                content_type: Some(content_type),
                content_encoding: None,
                body: RequestBody::from_json(json!({})),
                stream: false,
                client_api_format: "gemini:video".to_string(),
                provider_api_format: "gemini:video".to_string(),
                model_name: Some(self.model.clone()),
                proxy: self.transport.proxy.clone(),
                transport_profile: self.transport.transport_profile.clone(),
                timeouts: self.transport.timeouts.clone(),
            },
            report_kind: Some("gemini_video_cancel_sync_finalize".to_string()),
            report_context: Some(build_video_follow_up_report_context(
                VideoFollowUpReportContextInput {
                    request_id: &self.persistence.request_id,
                    user_id: &user_id,
                    api_key_id: &api_key_id,
                    task_id: &self.local_short_id,
                    provider_id: &self.transport.provider_id,
                    endpoint_id: &self.transport.endpoint_id,
                    key_id: &self.transport.key_id,
                    provider_name: self.transport.provider_name.as_deref(),
                    model_name: Some(self.model.as_str()),
                    client_api_format: "gemini:video",
                    provider_api_format: "gemini:video",
                },
            )),
        })
    }

    pub fn client_body_json(&self) -> Value {
        let operation_name = format!("models/{}/operations/{}", self.model, self.local_short_id);
        match self.status {
            LocalVideoTaskStatus::Completed => build_gemini_client_completed_body(
                &operation_name,
                &self.local_short_id,
                Some(&self.metadata),
            ),
            LocalVideoTaskStatus::Failed | LocalVideoTaskStatus::Expired => json!({
                "name": operation_name,
                "done": true,
                "error": {
                    "code": sanitize_video_task_error_code(self.error_code.clone())
                        .unwrap_or_else(|| "unknown".to_string()),
                    "message": "Video generation failed",
                }
            }),
            _ => build_gemini_client_pending_body(&operation_name, Some(&self.metadata)),
        }
    }

    pub fn to_upsert_record(&self) -> UpsertVideoTask {
        let now_unix_secs = current_unix_timestamp_secs();
        let next_poll_at_unix_secs = match self.status {
            LocalVideoTaskStatus::Submitted
            | LocalVideoTaskStatus::Queued
            | LocalVideoTaskStatus::Processing => Some(
                now_unix_secs.saturating_add(u64::from(DEFAULT_VIDEO_TASK_POLL_INTERVAL_SECONDS)),
            ),
            _ => None,
        };
        let mut record = UpsertVideoTask {
            id: self.local_short_id.clone(),
            short_id: Some(self.local_short_id.clone()),
            request_id: self.persistence.request_id.clone(),
            user_id: self.user_id.clone(),
            api_key_id: self.api_key_id.clone(),
            username: self.persistence.username.clone(),
            api_key_name: self.persistence.api_key_name.clone(),
            external_task_id: Some(self.upstream_operation_name.clone()),
            provider_id: Some(self.transport.provider_id.clone()),
            endpoint_id: Some(self.transport.endpoint_id.clone()),
            key_id: Some(self.transport.key_id.clone()),
            client_api_format: Some(self.persistence.client_api_format.clone()),
            provider_api_format: Some(self.persistence.provider_api_format.clone()),
            format_converted: self.persistence.format_converted,
            model: Some(self.model.clone()),
            prompt: gemini_request_prompt(&self.persistence.original_request_body)
                .or_else(|| Some(String::new())),
            original_request_body: None,
            duration_seconds: gemini_request_duration_seconds(
                &self.persistence.original_request_body,
            ),
            resolution: gemini_request_param_string(
                &self.persistence.original_request_body,
                &["resolution"],
            ),
            aspect_ratio: gemini_request_param_string(
                &self.persistence.original_request_body,
                &["aspect_ratio", "aspectRatio"],
            ),
            size: request_body_string(&self.persistence.original_request_body, "size"),
            status: self.status.as_database_status(),
            progress_percent: self.progress_percent,
            progress_message: None,
            retry_count: 0,
            poll_interval_seconds: DEFAULT_VIDEO_TASK_POLL_INTERVAL_SECONDS,
            next_poll_at_unix_secs,
            poll_count: 0,
            max_poll_count: DEFAULT_VIDEO_TASK_MAX_POLL_COUNT,
            created_at_unix_ms: now_unix_secs,
            submitted_at_unix_secs: Some(now_unix_secs),
            completed_at_unix_secs: None,
            updated_at_unix_secs: now_unix_secs,
            error_code: self.error_code.clone(),
            error_message: None,
            video_url: gemini_metadata_video_url(&self.metadata),
            request_metadata: None,
        };
        record.sanitize_for_persistence();
        record
    }

    fn resolve_operation_path(&self) -> Option<String> {
        if self.upstream_operation_name.starts_with("models/") {
            Some(self.upstream_operation_name.clone())
        } else if self.upstream_operation_name.starts_with("operations/") && !self.model.is_empty()
        {
            Some(format!(
                "models/{}/{}",
                self.model, self.upstream_operation_name
            ))
        } else {
            None
        }
    }
}

fn gemini_request_prompt(body: &Value) -> Option<String> {
    request_body_string(body, "prompt").or_else(|| {
        body.get("instances")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| request_body_string(item, "prompt"))
    })
}

fn gemini_request_duration_seconds(body: &Value) -> Option<u32> {
    request_body_u32(body, "seconds")
        .or_else(|| request_body_u32(body, "duration_seconds"))
        .or_else(|| request_body_u32(body, "durationSeconds"))
        .or_else(|| {
            body.get("parameters").and_then(|params| {
                request_body_u32(params, "durationSeconds")
                    .or_else(|| request_body_u32(params, "duration_seconds"))
                    .or_else(|| request_body_u32(params, "seconds"))
            })
        })
}

fn gemini_request_param_string(body: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = request_body_string(body, key) {
            return Some(value);
        }
    }
    let params = body.get("parameters")?;
    for key in keys {
        if let Some(value) = request_body_string(params, key) {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use aether_data_contracts::repository::video_tasks::{StoredVideoTask, VideoTaskStatus};
    use serde_json::json;

    use crate::{
        GeminiVideoTaskSeed, LocalVideoTaskPersistence, LocalVideoTaskSnapshot,
        LocalVideoTaskStatus, LocalVideoTaskTransport,
    };

    use super::map_gemini_stored_task_to_read_response;

    fn sample_stored_task(status: VideoTaskStatus) -> StoredVideoTask {
        StoredVideoTask {
            id: "task-gemini-123".to_string(),
            short_id: Some("localshort123".to_string()),
            request_id: "req-gemini-123".to_string(),
            user_id: None,
            api_key_id: None,
            username: None,
            api_key_name: None,
            external_task_id: Some("operations/ext-gemini-123".to_string()),
            provider_id: None,
            endpoint_id: None,
            key_id: None,
            client_api_format: Some("gemini:video".to_string()),
            provider_api_format: Some("gemini:video".to_string()),
            format_converted: false,
            model: Some("veo-3".to_string()),
            prompt: None,
            original_request_body: None,
            duration_seconds: None,
            resolution: None,
            aspect_ratio: None,
            size: None,
            status,
            progress_percent: 50,
            progress_message: None,
            retry_count: 0,
            poll_interval_seconds: 10,
            next_poll_at_unix_secs: None,
            poll_count: 0,
            max_poll_count: 360,
            created_at_unix_ms: 1712345678,
            submitted_at_unix_secs: Some(1712345678),
            completed_at_unix_secs: None,
            updated_at_unix_secs: 1712345679,
            error_code: Some("UNKNOWN".to_string()),
            error_message: Some("provider failed".to_string()),
            video_url: None,
            request_metadata: None,
        }
    }

    #[test]
    fn maps_cancelled_gemini_stored_task_into_not_found_response() {
        let response =
            map_gemini_stored_task_to_read_response(sample_stored_task(VideoTaskStatus::Cancelled));

        assert_eq!(response.status_code, 404);
        assert_eq!(response.body_json["detail"], "Video task was cancelled");
    }

    #[test]
    fn builds_minimal_gemini_persistence_record_and_strips_signed_url_query() {
        let seed = GeminiVideoTaskSeed {
            local_short_id: "gemini-sensitive".to_string(),
            upstream_operation_name: "operations/upstream-sensitive".to_string(),
            user_id: Some("user-1".to_string()),
            api_key_id: Some("api-key-1".to_string()),
            model: "veo-3".to_string(),
            status: LocalVideoTaskStatus::Completed,
            progress_percent: 100,
            error_code: Some("provider-secret-diagnostic".to_string()),
            error_message: Some("provider response contained secret".to_string()),
            metadata: json!({
                "response": {
                    "generateVideoResponse": {
                        "generatedSamples": [{
                            "video": {
                                "uri": "https://files.example/video.mp4?alt=media&token=sensitive#fragment"
                            }
                        }]
                    }
                }
            }),
            persistence: LocalVideoTaskPersistence {
                request_id: "request-gemini-sensitive".to_string(),
                username: Some("alice".to_string()),
                api_key_name: Some("primary".to_string()),
                client_api_format: "gemini:video".to_string(),
                provider_api_format: "gemini:video".to_string(),
                original_request_body: json!({
                    "prompt": "business prompt",
                    "provider_token": "sensitive"
                }),
                format_converted: false,
            },
            transport: LocalVideoTaskTransport {
                upstream_base_url: "https://generativelanguage.example".to_string(),
                provider_name: Some("gemini".to_string()),
                provider_id: "provider-1".to_string(),
                endpoint_id: "endpoint-1".to_string(),
                key_id: "provider-key-1".to_string(),
                headers: BTreeMap::from([(
                    "x-goog-api-key".to_string(),
                    "sensitive-api-key".to_string(),
                )]),
                content_type: Some("application/json".to_string()),
                model_name: Some("veo-3".to_string()),
                proxy: None,
                transport_profile: None,
                timeouts: None,
            },
        };

        let record = seed.to_upsert_record();

        assert_eq!(record.error_code.as_deref(), Some("provider_error"));
        assert!(record.original_request_body.is_none());
        assert!(record.progress_message.is_none());
        assert!(record.error_message.is_none());
        assert!(record.request_metadata.is_none());
        assert_eq!(
            record.video_url.as_deref(),
            Some("https://files.example/video.mp4?alt=media&token=sensitive")
        );
        assert_eq!(record.prompt.as_deref(), Some("business prompt"));

        let transport = seed.transport.clone();
        let mut snapshot = LocalVideoTaskSnapshot::Gemini(seed);
        snapshot.apply_provider_body(json!({
            "done": true,
            "debug": "private-provider-debug",
            "response": {
                "provider_token": "private-provider-token",
                "generateVideoResponse": {
                    "generatedSamples": [{
                        "video": {
                            "uri": "https://files.example/video.mp4?alt=media&token=signed%2Bvalue",
                            "debug": "private-video-debug"
                        }
                    }]
                }
            }
        }).as_object().expect("provider body"));
        assert!(!serde_json::to_string(&snapshot)
            .expect("serialize snapshot")
            .contains("private-"));
        snapshot.sanitize_persisted_diagnostics();
        let stored = snapshot.to_upsert_record().into_stored();
        assert_eq!(stored.status, VideoTaskStatus::Completed);
        assert_eq!(stored.prompt.as_deref(), Some("business prompt"));
        assert_eq!(
            stored.video_url.as_deref(),
            Some("https://files.example/video.mp4?alt=media&token=signed%2Bvalue")
        );
        assert!(stored.request_metadata.is_none());
        assert!(stored.original_request_body.is_none());

        let mut restored =
            LocalVideoTaskSnapshot::from_stored_task_with_transport(&stored, transport)
                .expect("stored Gemini task should reconstruct");
        restored.sanitize_persisted_diagnostics();
        let restored_record = restored.to_upsert_record();
        assert_eq!(restored_record.video_url, stored.video_url);
        assert_eq!(restored_record.prompt, stored.prompt);
        let response = restored.read_response();
        assert_eq!(response.body_json["done"], true);
        assert!(response
            .body_json
            .to_string()
            .contains("/v1beta/files/aev_"));
        assert!(!response.body_json.to_string().contains("signed%2Bvalue"));
    }
}
