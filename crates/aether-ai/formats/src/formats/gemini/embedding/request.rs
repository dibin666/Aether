use serde_json::{json, Map, Value};

use crate::formats::context::FormatContext;
use crate::formats::openai::embedding::request::{mapped_embedding_model, namespace_extensions};
use crate::protocol::canonical::{
    namespace_extension_object, CanonicalEmbeddingContent, CanonicalEmbeddingInput,
    CanonicalEmbeddingRequest, CanonicalRequest,
};

pub fn from(body: &Value, _ctx: &FormatContext) -> Option<CanonicalRequest> {
    from_raw(body)
}

pub fn from_raw(body_json: &Value) -> Option<CanonicalRequest> {
    let request = body_json.as_object()?;
    if let Some(requests) = request.get("requests").and_then(Value::as_array) {
        return from_batch_requests(request, requests);
    }

    let item = parse_gemini_embedding_request_object(request)?;
    let input = match item.text_only() {
        Some(text) => CanonicalEmbeddingInput::String(text),
        None => CanonicalEmbeddingInput::Multimodal(vec![item.content]),
    };
    Some(CanonicalRequest {
        model: item.model,
        embedding: Some(CanonicalEmbeddingRequest {
            input,
            encoding_format: None,
            dimensions: item.dimensions,
            task: item.task,
            user: None,
            parameters: None,
            extensions: namespace_extensions(
                "gemini",
                request,
                &[
                    "model",
                    "content",
                    "outputDimensionality",
                    "output_dimensionality",
                    "taskType",
                    "task_type",
                ],
            ),
        }),
        ..CanonicalRequest::default()
    })
}

fn from_batch_requests(
    request: &Map<String, Value>,
    requests: &[Value],
) -> Option<CanonicalRequest> {
    if requests.is_empty() {
        return None;
    }
    let items = requests
        .iter()
        .map(|request| parse_gemini_embedding_request_object(request.as_object()?))
        .collect::<Option<Vec<_>>>()?;
    let first = items.first()?;
    if items.iter().any(|item| {
        item.model != first.model || item.dimensions != first.dimensions || item.task != first.task
    }) {
        return None;
    }
    let model = first.model.clone();
    let dimensions = first.dimensions;
    let task = first.task.clone();
    let all_text_only = items.iter().all(|item| item.text_only().is_some());
    let titles: Vec<Option<String>> = items.iter().map(|item| item.title.clone()).collect();
    let has_any_title = titles.iter().any(Option::is_some);
    let mut extensions = namespace_extensions("gemini", request, &["requests"]);
    if has_any_title {
        let gemini_ext = extensions
            .entry("gemini".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(obj) = gemini_ext.as_object_mut() {
            obj.insert(
                "titles".to_string(),
                Value::Array(
                    titles
                        .into_iter()
                        .map(|t| t.map(Value::String).unwrap_or(Value::Null))
                        .collect(),
                ),
            );
        }
    }
    let input = if all_text_only {
        CanonicalEmbeddingInput::StringArray(
            items
                .into_iter()
                .filter_map(|item| item.text_only())
                .collect(),
        )
    } else {
        CanonicalEmbeddingInput::Multimodal(items.into_iter().map(|item| item.content).collect())
    };
    Some(CanonicalRequest {
        model,
        embedding: Some(CanonicalEmbeddingRequest {
            input,
            encoding_format: None,
            dimensions,
            task,
            user: None,
            parameters: None,
            extensions,
        }),
        ..CanonicalRequest::default()
    })
}

struct ParsedGeminiEmbeddingRequest {
    model: String,
    content: CanonicalEmbeddingContent,
    title: Option<String>,
    dimensions: Option<u64>,
    task: Option<String>,
}

impl ParsedGeminiEmbeddingRequest {
    fn text_only(&self) -> Option<String> {
        if self.content.image.is_some()
            || self.content.video.is_some()
            || self.content.audio.is_some()
            || self.content.pdf.is_some()
            || self.content.multi_images.is_some()
        {
            return None;
        }
        self.content
            .text
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    }
}

fn push_gemini_modality(content: &mut CanonicalEmbeddingContent, mime_type: &str, value: String) {
    let mime = mime_type.trim().to_ascii_lowercase();
    if mime.starts_with("image/") {
        if let Some(existing) = content.image.take() {
            let mut list = content.multi_images.take().unwrap_or_default();
            if list.is_empty() {
                list.push(existing);
            }
            list.push(value);
            content.multi_images = Some(list);
        } else if let Some(list) = content.multi_images.as_mut() {
            list.push(value);
        } else {
            content.image = Some(value);
        }
    } else if mime.starts_with("video/") {
        content.video = Some(value);
    } else if mime.starts_with("audio/") {
        content.audio = Some(value);
    } else if mime == "application/pdf" || mime.ends_with("/pdf") {
        content.pdf = Some(value);
    }
}

fn parse_gemini_embedding_request_object(
    request: &Map<String, Value>,
) -> Option<ParsedGeminiEmbeddingRequest> {
    let model = request
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    let parts = request
        .get("content")
        .and_then(Value::as_object)
        .and_then(|content| content.get("parts"))
        .and_then(Value::as_array)?;
    let mut text_parts = Vec::new();
    let mut content = CanonicalEmbeddingContent::default();
    for part in parts {
        let part_obj = part.as_object()?;
        if let Some(text) = part_obj
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            text_parts.push(text.to_string());
        } else if let Some(inline_data) = part_obj
            .get("inlineData")
            .or_else(|| part_obj.get("inline_data"))
            .and_then(Value::as_object)
        {
            let mime = inline_data
                .get("mimeType")
                .or_else(|| inline_data.get("mime_type"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())?;
            let data = inline_data
                .get("data")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())?;
            let data_url = format!("data:{mime};base64,{data}");
            push_gemini_modality(&mut content, mime, data_url);
        } else if let Some(file_data) = part_obj
            .get("fileData")
            .or_else(|| part_obj.get("file_data"))
            .and_then(Value::as_object)
        {
            let mime = file_data
                .get("mimeType")
                .or_else(|| file_data.get("mime_type"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())?;
            let file_uri = file_data
                .get("fileUri")
                .or_else(|| file_data.get("file_uri"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())?;
            push_gemini_modality(&mut content, mime, file_uri.to_string());
        } else {
            return None;
        }
    }
    if !text_parts.is_empty() {
        content.text = Some(text_parts.join("\n"));
    }
    if content.is_empty() {
        return None;
    }
    let title = request
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    Some(ParsedGeminiEmbeddingRequest {
        model,
        content,
        title,
        dimensions: request
            .get("outputDimensionality")
            .or_else(|| request.get("output_dimensionality"))
            .and_then(Value::as_u64),
        task: request
            .get("taskType")
            .or_else(|| request.get("task_type"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned),
    })
}

pub fn to(request: &CanonicalRequest, ctx: &FormatContext) -> Option<Value> {
    let embedding = request.embedding.as_ref()?;
    let model = mapped_embedding_model(request, ctx.mapped_model_or(request.model.as_str()));
    let gemini_ext = embedding
        .extensions
        .get("gemini")
        .and_then(Value::as_object);
    let titles = gemini_ext
        .and_then(|ext| ext.get("titles"))
        .and_then(Value::as_array);
    let contents: Vec<CanonicalEmbeddingContent> = match &embedding.input {
        CanonicalEmbeddingInput::String(text) => {
            if text.trim().is_empty() {
                return None;
            }
            vec![CanonicalEmbeddingContent {
                text: Some(text.clone()),
                ..Default::default()
            }]
        }
        CanonicalEmbeddingInput::StringArray(items) => {
            if items.is_empty() || items.iter().any(|value| value.trim().is_empty()) {
                return None;
            }
            items
                .iter()
                .map(|text| CanonicalEmbeddingContent {
                    text: Some(text.clone()),
                    ..Default::default()
                })
                .collect()
        }
        CanonicalEmbeddingInput::Multimodal(items) => {
            if items.is_empty() || items.iter().any(CanonicalEmbeddingContent::is_empty) {
                return None;
            }
            items.clone()
        }
        CanonicalEmbeddingInput::TokenArray(_) | CanonicalEmbeddingInput::TokenArrayArray(_) => {
            return None;
        }
    };

    if contents.len() == 1 {
        let item_title = titles
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let mut obj = gemini_embedding_request_object(&model, &contents[0], embedding, item_title)?;
        for (key, value) in namespace_extension_object(&embedding.extensions, "gemini", &obj) {
            if key != "titles" {
                obj.insert(key, value);
            }
        }
        return Some(Value::Object(obj));
    }
    let model_resource = gemini_embedding_model_resource_name(&model);
    let requests = contents
        .iter()
        .enumerate()
        .map(|(index, content)| {
            let item_title = titles
                .and_then(|arr| arr.get(index))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let mut obj =
                gemini_embedding_request_object(&model_resource, content, embedding, item_title)?;
            for (key, value) in namespace_extension_object(&embedding.extensions, "gemini", &obj) {
                if key != "titles" {
                    obj.insert(key, value);
                }
            }
            Some(Value::Object(obj))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(json!({ "requests": requests }))
}

fn gemini_media_part(value: &str, default_mime: &str) -> Value {
    let trimmed = value.trim();
    if let Some(rest) = trimmed.strip_prefix("data:") {
        if let Some((meta, data)) = rest.split_once(',') {
            let mime = meta
                .split(';')
                .next()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or(default_mime);
            return json!({
                "inlineData": {
                    "mimeType": mime,
                    "data": data.trim()
                }
            });
        }
    }
    json!({
        "fileData": {
            "mimeType": infer_mime_type_from_uri(trimmed, default_mime),
            "fileUri": trimmed
        }
    })
}

fn infer_mime_type_from_uri<'a>(uri: &str, default_mime: &'a str) -> &'a str {
    let lower = uri.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".mp4") {
        "video/mp4"
    } else if lower.ends_with(".mov") {
        "video/quicktime"
    } else if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else if lower.ends_with(".wav") {
        "audio/wav"
    } else if lower.ends_with(".pdf") {
        "application/pdf"
    } else {
        default_mime
    }
}

fn gemini_embedding_request_object(
    model: &str,
    content: &CanonicalEmbeddingContent,
    embedding: &CanonicalEmbeddingRequest,
    item_title: Option<&str>,
) -> Option<Map<String, Value>> {
    let mut parts = Vec::new();
    if let Some(text) = content
        .text
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(json!({ "text": text }));
    }
    if let Some(image) = content
        .image
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(gemini_media_part(image, "image/png"));
    }
    if let Some(multi_images) = content.multi_images.as_ref() {
        for image in multi_images {
            if !image.trim().is_empty() {
                parts.push(gemini_media_part(image, "image/png"));
            }
        }
    }
    if let Some(video) = content
        .video
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(gemini_media_part(video, "video/mp4"));
    }
    if let Some(audio) = content
        .audio
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(gemini_media_part(audio, "audio/mpeg"));
    }
    if let Some(pdf) = content
        .pdf
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(gemini_media_part(pdf, "application/pdf"));
    }
    if parts.is_empty() {
        return None;
    }

    let mut object = Map::new();
    object.insert("model".to_string(), Value::String(model.to_string()));
    object.insert("content".to_string(), json!({ "parts": parts }));
    if let Some(title) = item_title {
        object.insert("title".to_string(), Value::String(title.to_string()));
    }
    insert_gemini_embedding_options(&mut object, embedding);
    Some(object)
}

fn gemini_embedding_model_resource_name(model: &str) -> String {
    let trimmed = model.trim();
    if trimmed.starts_with("models/") {
        trimmed.to_string()
    } else {
        format!("models/{trimmed}")
    }
}

fn insert_gemini_embedding_options(
    object: &mut Map<String, Value>,
    embedding: &CanonicalEmbeddingRequest,
) {
    if let Some(dimensions) = embedding.dimensions {
        object.insert("outputDimensionality".to_string(), Value::from(dimensions));
    }
    if let Some(task_type) = embedding
        .task
        .as_deref()
        .and_then(normalize_gemini_embedding_task_type)
    {
        object.insert("taskType".to_string(), Value::String(task_type));
    }
}

fn normalize_gemini_embedding_task_type(value: &str) -> Option<String> {
    let normalized = value.trim();
    if normalized.is_empty() {
        return None;
    }
    let key = normalized.replace(['-', ' '], "_").to_ascii_uppercase();
    let task_type = match key.as_str() {
        "QUERY" | "RETRIEVAL_QUERY" => "RETRIEVAL_QUERY",
        "DOCUMENT" | "RETRIEVAL_DOCUMENT" => "RETRIEVAL_DOCUMENT",
        "TEXT_MATCHING" | "SEMANTIC_SIMILARITY" => "SEMANTIC_SIMILARITY",
        "CLASSIFICATION" => "CLASSIFICATION",
        "CLUSTERING" => "CLUSTERING",
        "QUESTION_ANSWERING" => "QUESTION_ANSWERING",
        "FACT_VERIFICATION" => "FACT_VERIFICATION",
        "CODE_RETRIEVAL_QUERY" => "CODE_RETRIEVAL_QUERY",
        _ => key.as_str(),
    };
    Some(task_type.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::to;
    use crate::formats::context::FormatContext;
    use crate::protocol::canonical::{
        CanonicalEmbeddingInput, CanonicalEmbeddingRequest, CanonicalRequest,
    };

    fn canonical_embedding(input: CanonicalEmbeddingInput) -> CanonicalRequest {
        CanonicalRequest {
            model: "text-embedding-3-small".to_string(),
            embedding: Some(CanonicalEmbeddingRequest {
                input,
                encoding_format: None,
                dimensions: None,
                task: None,
                user: None,
                parameters: None,
                extensions: BTreeMap::new(),
            }),
            ..CanonicalRequest::default()
        }
    }

    #[test]
    fn single_string_array_item_uses_single_embed_content_body() {
        let request = canonical_embedding(CanonicalEmbeddingInput::StringArray(vec![
            "hello".to_string()
        ]));
        let body = to(
            &request,
            &FormatContext::default().with_mapped_model("gemini-embedding-2-preview"),
        )
        .expect("gemini embedding request");

        assert_eq!(body["model"], "gemini-embedding-2-preview");
        assert_eq!(body["content"]["parts"][0]["text"], "hello");
        assert!(body.get("requests").is_none());
    }

    #[test]
    fn multiple_string_items_use_gemini_batch_request_body() {
        let request = canonical_embedding(CanonicalEmbeddingInput::StringArray(vec![
            "alpha".to_string(),
            "beta".to_string(),
        ]));
        let body = to(
            &request,
            &FormatContext::default().with_mapped_model("gemini-embedding-2-preview"),
        )
        .expect("gemini embedding request");

        assert!(body.get("model").is_none());
        assert_eq!(body["requests"].as_array().map(Vec::len), Some(2));
        assert_eq!(
            body["requests"][0]["model"],
            "models/gemini-embedding-2-preview"
        );
        assert_eq!(body["requests"][0]["content"]["parts"][0]["text"], "alpha");
        assert_eq!(
            body["requests"][1]["model"],
            "models/gemini-embedding-2-preview"
        );
        assert_eq!(body["requests"][1]["content"]["parts"][0]["text"], "beta");
    }

    #[test]
    fn explicit_embedding_options_are_preserved_without_defaults() {
        let mut request = canonical_embedding(CanonicalEmbeddingInput::String("query".to_string()));
        let embedding = request.embedding.as_mut().expect("embedding request");
        embedding.dimensions = Some(768);
        embedding.task = Some("retrieval_query".to_string());

        let body = to(
            &request,
            &FormatContext::default().with_mapped_model("gemini-embedding-2-preview"),
        )
        .expect("gemini embedding request");

        assert_eq!(body["outputDimensionality"], json!(768));
        assert_eq!(body["taskType"], "RETRIEVAL_QUERY");
    }
}
