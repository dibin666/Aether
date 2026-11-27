use std::collections::BTreeMap;

use serde_json::Value;
use url::form_urlencoded;

use super::super::url::{build_passthrough_path_url, encode_url_path_segment};
use super::auth::VertexServiceAccountAuthConfig;
use super::context::is_valid_vertex_region;

pub const VERTEX_API_KEY_BASE_URL: &str = "https://aiplatform.googleapis.com";
pub const DEFAULT_VERTEX_API_VERSION: &str = "v1";

pub fn resolve_vertex_api_version(
    endpoint_config: Option<&Value>,
    base_url: &str,
    request_query: Option<&str>,
) -> &'static str {
    let config_version = endpoint_config
        .and_then(Value::as_object)
        .and_then(|config| {
            config
                .get("vertex_api_version")
                .or_else(|| config.get("api_version"))
        })
        .and_then(Value::as_str)
        .map(str::trim);
    if config_version.is_some_and(|version| version.eq_ignore_ascii_case("v1beta1")) {
        return "v1beta1";
    }
    if base_url.trim().trim_end_matches('/').ends_with("/v1beta1") {
        return "v1beta1";
    }
    if let Some(query) = request_query {
        for (key, value) in form_urlencoded::parse(query.as_bytes()) {
            if (key.eq_ignore_ascii_case("api_version")
                && value.trim().eq_ignore_ascii_case("v1beta1"))
                || (key.eq_ignore_ascii_case("beta")
                    && (value.trim().eq_ignore_ascii_case("v1beta1")
                        || value.trim().eq_ignore_ascii_case("true")))
            {
                return "v1beta1";
            }
        }
    }
    DEFAULT_VERTEX_API_VERSION
}

pub fn build_vertex_api_key_gemini_content_url(
    model: &str,
    stream: bool,
    api_key: &str,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_api_key_gemini_content_url_with_version(
        model,
        stream,
        api_key,
        DEFAULT_VERTEX_API_VERSION,
        request_query,
    )
}

pub fn build_vertex_api_key_gemini_content_url_with_version(
    model: &str,
    stream: bool,
    api_key: &str,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let action = if stream {
        "streamGenerateContent"
    } else {
        "generateContent"
    };
    build_vertex_api_key_google_model_url_with_version(
        model,
        action,
        stream,
        api_key,
        api_version,
        request_query,
    )
}

pub fn build_vertex_api_key_imagen_content_url(
    model: &str,
    stream: bool,
    api_key: &str,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_api_key_gemini_content_url(model, stream, api_key, request_query)
}

pub fn build_vertex_api_key_gemini_embedding_url(
    model: &str,
    api_key: &str,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_api_key_google_model_url_with_version(
        model,
        "predict",
        false,
        api_key,
        DEFAULT_VERTEX_API_VERSION,
        request_query,
    )
}

pub fn build_vertex_api_key_anthropic_url(
    model: &str,
    stream: bool,
    api_key: &str,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let action = if stream {
        "streamRawPredict"
    } else {
        "rawPredict"
    };
    build_vertex_api_key_publisher_model_url(
        "anthropic",
        model,
        action,
        false,
        api_key,
        api_version,
        request_query,
    )
}

pub fn build_vertex_api_key_gemini_interactions_url(
    api_key: &str,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let trimmed_api_key = api_key.trim();
    if trimmed_api_key.is_empty() {
        return None;
    }
    let version = if api_version.eq_ignore_ascii_case("v1") {
        "v1beta1"
    } else {
        api_version
    };
    let path = format!("/{version}/interactions");
    let merged_query = build_vertex_api_key_query(trimmed_api_key, request_query, false);
    build_passthrough_path_url(VERTEX_API_KEY_BASE_URL, &path, merged_query.as_deref(), &[])
}

pub fn build_vertex_api_key_fetch_predict_operation_url(
    model: &str,
    api_key: &str,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_api_key_google_model_url_with_version(
        model,
        "fetchPredictOperation",
        false,
        api_key,
        api_version,
        request_query,
    )
}

pub fn build_vertex_service_account_gemini_content_url(
    model: &str,
    stream: bool,
    auth_config: &VertexServiceAccountAuthConfig,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_service_account_gemini_content_url_with_version(
        model,
        stream,
        auth_config,
        DEFAULT_VERTEX_API_VERSION,
        request_query,
    )
}

pub fn build_vertex_service_account_gemini_content_url_with_version(
    model: &str,
    stream: bool,
    auth_config: &VertexServiceAccountAuthConfig,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let action = if stream {
        "streamGenerateContent"
    } else {
        "generateContent"
    };
    build_vertex_service_account_google_model_url_with_version(
        model,
        action,
        stream,
        auth_config,
        api_version,
        request_query,
    )
}

pub fn build_vertex_service_account_gemini_embedding_url(
    model: &str,
    auth_config: &VertexServiceAccountAuthConfig,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_service_account_google_model_url_with_version(
        model,
        "predict",
        false,
        auth_config,
        DEFAULT_VERTEX_API_VERSION,
        request_query,
    )
}

pub fn build_vertex_service_account_anthropic_url(
    model: &str,
    stream: bool,
    auth_config: &VertexServiceAccountAuthConfig,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let action = if stream {
        "streamRawPredict"
    } else {
        "rawPredict"
    };
    build_vertex_service_account_publisher_model_url(
        "anthropic",
        model,
        action,
        false,
        auth_config,
        api_version,
        request_query,
    )
}

pub fn build_vertex_service_account_openai_compat_url(
    base_url: &str,
    path_suffix: &str,
    auth_config: &VertexServiceAccountAuthConfig,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let normalized_suffix = if path_suffix.starts_with('/') {
        path_suffix.to_string()
    } else {
        format!("/{path_suffix}")
    };
    let trimmed_base = base_url.trim().trim_end_matches('/');
    if trimmed_base.ends_with("/endpoints/openapi") {
        let merged_query = build_vertex_service_account_query(request_query, false);
        return build_passthrough_path_url(
            trimmed_base,
            &normalized_suffix,
            merged_query.as_deref(),
            &[],
        );
    }
    let project_id = auth_config.project_id.trim();
    if project_id.is_empty() || matches!(project_id, "." | "..") {
        return None;
    }
    let region = auth_config
        .region
        .as_deref()
        .map(str::trim)
        .filter(|value| is_valid_vertex_region(value))
        .unwrap_or("global");
    let host_base = if region == "global" {
        VERTEX_API_KEY_BASE_URL.to_string()
    } else {
        format!("https://{region}-aiplatform.googleapis.com")
    };
    let version = if api_version.eq_ignore_ascii_case("v1") {
        "v1beta1"
    } else {
        api_version
    };
    let encoded_project_id = encode_url_path_segment(project_id);
    let path = format!(
        "/{version}/projects/{encoded_project_id}/locations/{region}/endpoints/openapi{normalized_suffix}"
    );
    let merged_query = build_vertex_service_account_query(request_query, false);
    build_passthrough_path_url(&host_base, &path, merged_query.as_deref(), &[])
}

pub fn build_vertex_service_account_gemini_interactions_url(
    auth_config: &VertexServiceAccountAuthConfig,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let project_id = auth_config.project_id.trim();
    if project_id.is_empty() || matches!(project_id, "." | "..") {
        return None;
    }
    let region = auth_config
        .region
        .as_deref()
        .map(str::trim)
        .filter(|value| is_valid_vertex_region(value))
        .unwrap_or("global");
    let host_base = if region == "global" {
        VERTEX_API_KEY_BASE_URL.to_string()
    } else {
        format!("https://{region}-aiplatform.googleapis.com")
    };
    let version = if api_version.eq_ignore_ascii_case("v1") {
        "v1beta1"
    } else {
        api_version
    };
    let encoded_project_id = encode_url_path_segment(project_id);
    let path = format!("/{version}/projects/{encoded_project_id}/locations/{region}/interactions");
    let merged_query = build_vertex_service_account_query(request_query, false);
    build_passthrough_path_url(&host_base, &path, merged_query.as_deref(), &[])
}

pub fn build_vertex_service_account_fetch_predict_operation_url(
    model: &str,
    auth_config: &VertexServiceAccountAuthConfig,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_service_account_google_model_url_with_version(
        model,
        "fetchPredictOperation",
        false,
        auth_config,
        api_version,
        request_query,
    )
}

pub fn build_vertex_api_key_google_model_url_with_version(
    model: &str,
    action: &str,
    stream: bool,
    api_key: &str,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_api_key_publisher_model_url(
        "google",
        model,
        action,
        stream,
        api_key,
        api_version,
        request_query,
    )
}

fn build_vertex_api_key_publisher_model_url(
    publisher: &str,
    model: &str,
    action: &str,
    stream: bool,
    api_key: &str,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let trimmed_model = model.trim();
    let trimmed_action = action.trim();
    let trimmed_api_key = api_key.trim();
    if trimmed_model.is_empty() || trimmed_action.is_empty() || trimmed_api_key.is_empty() {
        return None;
    }

    let version = if api_version.eq_ignore_ascii_case("v1beta1") {
        "v1beta1"
    } else {
        DEFAULT_VERTEX_API_VERSION
    };
    let encoded_model = encode_url_path_segment(trimmed_model);
    let path = format!("/{version}/publishers/{publisher}/models/{encoded_model}:{trimmed_action}");
    let merged_query = build_vertex_api_key_query(trimmed_api_key, request_query, stream);
    build_passthrough_path_url(VERTEX_API_KEY_BASE_URL, &path, merged_query.as_deref(), &[])
}

pub fn build_vertex_service_account_google_model_url_with_version(
    model: &str,
    action: &str,
    stream: bool,
    auth_config: &VertexServiceAccountAuthConfig,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    build_vertex_service_account_publisher_model_url(
        "google",
        model,
        action,
        stream,
        auth_config,
        api_version,
        request_query,
    )
}

fn build_vertex_service_account_publisher_model_url(
    publisher: &str,
    model: &str,
    action: &str,
    stream: bool,
    auth_config: &VertexServiceAccountAuthConfig,
    api_version: &str,
    request_query: Option<&str>,
) -> Option<String> {
    let trimmed_model = model.trim();
    let trimmed_action = action.trim();
    let project_id = auth_config.project_id.trim();
    if trimmed_model.is_empty() || trimmed_action.is_empty() || project_id.is_empty() {
        return None;
    }

    let region = resolve_vertex_service_account_region(trimmed_model, auth_config);
    let base_url = if region == "global" {
        VERTEX_API_KEY_BASE_URL.to_string()
    } else {
        format!("https://{region}-aiplatform.googleapis.com")
    };
    // URL parsers normalize dot-only segments even when the dots are percent-encoded.
    if matches!(project_id, "." | "..") {
        return None;
    }
    let version = if api_version.eq_ignore_ascii_case("v1beta1") {
        "v1beta1"
    } else {
        DEFAULT_VERTEX_API_VERSION
    };
    let encoded_project_id = encode_url_path_segment(project_id);
    let encoded_model = encode_url_path_segment(trimmed_model);
    let path = format!(
        "/{version}/projects/{encoded_project_id}/locations/{region}/publishers/{publisher}/models/{encoded_model}:{trimmed_action}"
    );
    let merged_query = build_vertex_service_account_query(request_query, stream);
    build_passthrough_path_url(&base_url, &path, merged_query.as_deref(), &[])
}

pub fn resolve_vertex_service_account_region(
    model: &str,
    auth_config: &VertexServiceAccountAuthConfig,
) -> String {
    let trimmed_model = model.trim();
    if let Some(region) = auth_config
        .model_regions
        .get(trimmed_model)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| is_valid_vertex_region(value))
    {
        return region.to_string();
    }
    if let Some(region) = default_vertex_model_region(trimmed_model) {
        return region.to_string();
    }
    if let Some(region) = auth_config
        .region
        .as_deref()
        .map(str::trim)
        .filter(|value| is_valid_vertex_region(value))
    {
        return region.to_string();
    }
    "global".to_string()
}

fn default_vertex_model_region(model: &str) -> Option<&'static str> {
    if model.starts_with("gemini-3.") || model == "gemini-3-pro-image-preview" {
        return Some("global");
    }
    if matches!(
        model,
        "gemini-2.0-flash"
            | "gemini-2.0-flash-exp"
            | "gemini-2.0-flash-001"
            | "gemini-2.0-pro-exp"
            | "gemini-2.0-flash-exp-image-generation"
            | "gemini-1.5-pro"
            | "gemini-1.5-pro-001"
            | "gemini-1.5-pro-002"
            | "gemini-1.5-flash"
            | "gemini-1.5-flash-001"
            | "gemini-1.5-flash-002"
            | "imagen-3.0-generate-001"
            | "imagen-3.0-fast-generate-001"
    ) {
        return Some("us-central1");
    }
    None
}

fn build_vertex_api_key_query(
    api_key: &str,
    request_query: Option<&str>,
    stream: bool,
) -> Option<String> {
    let mut merged = BTreeMap::new();
    merge_query_string(&mut merged, request_query);
    merged.remove("beta");
    merged.insert("key".to_string(), api_key.to_string());
    if stream {
        merged
            .entry("alt".to_string())
            .or_insert_with(|| "sse".to_string());
    }

    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (key, value) in merged {
        serializer.append_pair(&key, &value);
    }
    let query = serializer.finish();
    if query.is_empty() {
        None
    } else {
        Some(query)
    }
}

fn build_vertex_service_account_query(request_query: Option<&str>, stream: bool) -> Option<String> {
    let mut merged = BTreeMap::new();
    merge_query_string(&mut merged, request_query);
    merged.remove("beta");
    merged.remove("key");
    if stream {
        merged
            .entry("alt".to_string())
            .or_insert_with(|| "sse".to_string());
    }

    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (key, value) in merged {
        serializer.append_pair(&key, &value);
    }
    let query = serializer.finish();
    if query.is_empty() {
        None
    } else {
        Some(query)
    }
}

fn merge_query_string(out: &mut BTreeMap<String, String>, query: Option<&str>) {
    let Some(query) = query.map(str::trim).filter(|value| !value.is_empty()) else {
        return;
    };

    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        out.insert(key.into_owned(), value.into_owned());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        build_vertex_api_key_gemini_content_url, build_vertex_api_key_imagen_content_url,
        build_vertex_service_account_gemini_content_url, resolve_vertex_service_account_region,
    };
    use crate::vertex::VertexServiceAccountAuthConfig;

    #[test]
    fn builds_vertex_gemini_api_key_stream_url() {
        assert_eq!(
            build_vertex_api_key_gemini_content_url(
                "gemini-2.5-pro",
                true,
                "vertex-secret",
                Some("foo=bar&beta=v1")
            )
            .as_deref(),
            Some(
                "https://aiplatform.googleapis.com/v1/publishers/google/models/gemini-2.5-pro:streamGenerateContent?alt=sse&foo=bar&key=vertex-secret"
            )
        );
    }

    #[test]
    fn builds_vertex_imagen_api_key_sync_url() {
        assert_eq!(
            build_vertex_api_key_imagen_content_url(
                "imagen-3.0-generate-001",
                false,
                "vertex-secret",
                Some("view=full")
            )
            .as_deref(),
            Some(
                "https://aiplatform.googleapis.com/v1/publishers/google/models/imagen-3.0-generate-001:generateContent?key=vertex-secret&view=full"
            )
        );
    }

    #[test]
    fn builds_vertex_service_account_gemini_sync_url() {
        let auth_config = VertexServiceAccountAuthConfig {
            client_email: "svc@example.iam.gserviceaccount.com".to_string(),
            private_key: "not-used".to_string(),
            project_id: "demo-project".to_string(),
            token_uri: "https://oauth2.googleapis.com/token".to_string(),
            region: None,
            model_regions: BTreeMap::new(),
        };

        assert_eq!(
            build_vertex_service_account_gemini_content_url(
                "gemini-3.1-pro-preview",
                false,
                &auth_config,
                Some("foo=bar&beta=1&key=client-key")
            )
            .as_deref(),
            Some(
                "https://aiplatform.googleapis.com/v1/projects/demo-project/locations/global/publishers/google/models/gemini-3.1-pro-preview:generateContent?foo=bar"
            )
        );
    }

    #[test]
    fn builds_vertex_service_account_gemini_stream_url_with_model_region_override() {
        let auth_config = VertexServiceAccountAuthConfig {
            client_email: "svc@example.iam.gserviceaccount.com".to_string(),
            private_key: "not-used".to_string(),
            project_id: "demo-project".to_string(),
            token_uri: "https://oauth2.googleapis.com/token".to_string(),
            region: Some("global".to_string()),
            model_regions: BTreeMap::from([(
                "gemini-2.0-flash".to_string(),
                "us-central1".to_string(),
            )]),
        };

        assert_eq!(
            build_vertex_service_account_gemini_content_url(
                "gemini-2.0-flash",
                true,
                &auth_config,
                Some("foo=bar")
            )
            .as_deref(),
            Some(
                "https://us-central1-aiplatform.googleapis.com/v1/projects/demo-project/locations/us-central1/publishers/google/models/gemini-2.0-flash:streamGenerateContent?alt=sse&foo=bar"
            )
        );
    }

    #[test]
    fn service_account_region_override_cannot_escape_vertex_origin() {
        let auth_config = VertexServiceAccountAuthConfig {
            client_email: "svc@example.iam.gserviceaccount.com".to_string(),
            private_key: "not-used".to_string(),
            project_id: "demo-project".to_string(),
            token_uri: "https://oauth2.googleapis.com/token".to_string(),
            region: Some("attacker.example/".to_string()),
            model_regions: BTreeMap::from([(
                "custom-model".to_string(),
                "attacker.example/".to_string(),
            )]),
        };

        assert_eq!(
            resolve_vertex_service_account_region("custom-model", &auth_config),
            "global"
        );
        let url = build_vertex_service_account_gemini_content_url(
            "custom-model",
            false,
            &auth_config,
            None,
        )
        .expect("service account URL should be built");
        assert!(url.starts_with("https://aiplatform.googleapis.com/"));
        assert!(!url.contains("attacker.example"));
    }

    #[test]
    fn vertex_resource_components_cannot_rewrite_the_request_path() {
        let auth_config = VertexServiceAccountAuthConfig {
            client_email: "svc@example.iam.gserviceaccount.com".to_string(),
            private_key: "not-used".to_string(),
            project_id: "project/../victim?key=attacker".to_string(),
            token_uri: "https://oauth2.googleapis.com/token".to_string(),
            region: None,
            model_regions: BTreeMap::new(),
        };

        assert_eq!(
            build_vertex_service_account_gemini_content_url(
                "model/../../admin#fragment",
                false,
                &auth_config,
                None,
            )
            .as_deref(),
            Some(
                "https://aiplatform.googleapis.com/v1/projects/project%2F..%2Fvictim%3Fkey=attacker/locations/global/publishers/google/models/model%2F..%2F..%2Fadmin%23fragment:generateContent"
            )
        );
    }

    #[test]
    fn vertex_rejects_dot_only_project_path_segments() {
        let auth_config = VertexServiceAccountAuthConfig {
            client_email: "svc@example.iam.gserviceaccount.com".to_string(),
            private_key: "not-used".to_string(),
            project_id: "..".to_string(),
            token_uri: "https://oauth2.googleapis.com/token".to_string(),
            region: None,
            model_regions: BTreeMap::new(),
        };

        assert_eq!(
            build_vertex_service_account_gemini_content_url(
                "gemini-2.5-pro",
                false,
                &auth_config,
                None,
            ),
            None
        );
    }
}
