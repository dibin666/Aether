use serde_json::Map;
use serde_json::Value;

use crate::formats::context::FormatContext;
use crate::formats::openai::embedding::request::{mapped_embedding_model, namespace_extensions};
use crate::protocol::canonical::{
    namespace_extension_object, CanonicalEmbeddingContent, CanonicalEmbeddingInput,
    CanonicalEmbeddingRequest, CanonicalRequest,
};

pub fn from(body: &Value, _ctx: &FormatContext) -> Option<CanonicalRequest> {
    let request = body.as_object()?;
    if let Some(items) = request.get("input").and_then(Value::as_array) {
        if !items.is_empty() && items.iter().all(Value::is_object) {
            let model = request
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())?
                .to_string();
            let multimodal = items
                .iter()
                .map(parse_doubao_multimodal_item)
                .collect::<Option<Vec<_>>>()?;
            if multimodal.is_empty() || multimodal.iter().any(CanonicalEmbeddingContent::is_empty) {
                return None;
            }
            return Some(CanonicalRequest {
                model,
                embedding: Some(CanonicalEmbeddingRequest {
                    input: CanonicalEmbeddingInput::Multimodal(multimodal),
                    encoding_format: request
                        .get("encoding_format")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    dimensions: request.get("dimensions").and_then(Value::as_u64),
                    task: None,
                    user: None,
                    parameters: None,
                    extensions: namespace_extensions(
                        "doubao",
                        request,
                        &["model", "input", "encoding_format", "dimensions"],
                    ),
                }),
                ..CanonicalRequest::default()
            });
        }
    }
    crate::formats::openai::embedding::request::from_namespace(body, "doubao")
}

fn parse_doubao_multimodal_item(value: &Value) -> Option<CanonicalEmbeddingContent> {
    let obj = value.as_object()?;
    let item_type = obj.get("type").and_then(Value::as_str).map(str::trim);
    let content = match item_type {
        Some("text") => CanonicalEmbeddingContent {
            text: obj
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            ..Default::default()
        },
        Some("image_url") => CanonicalEmbeddingContent {
            image: obj
                .get("image_url")
                .and_then(|v| v.get("url").or(Some(v)))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            ..Default::default()
        },
        Some("video_url") => CanonicalEmbeddingContent {
            video: obj
                .get("video_url")
                .and_then(|v| v.get("url").or(Some(v)))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            ..Default::default()
        },
        _ => return None,
    };
    (!content.is_empty()).then_some(content)
}

pub fn to(request: &CanonicalRequest, ctx: &FormatContext) -> Option<Value> {
    let embedding = request.embedding.as_ref()?;
    let mut output = Map::new();
    output.insert(
        "model".to_string(),
        Value::String(mapped_embedding_model(
            request,
            ctx.mapped_model_or(request.model.as_str()),
        )),
    );
    match &embedding.input {
        CanonicalEmbeddingInput::Multimodal(items) => {
            if items.is_empty() || items.iter().any(CanonicalEmbeddingContent::is_empty) {
                return None;
            }
            let mut encoded = Vec::new();
            for item in items {
                if let Some(text) = item
                    .text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    encoded.push(serde_json::json!({ "type": "text", "text": text }));
                }
                if let Some(image) = item
                    .image
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    encoded.push(
                        serde_json::json!({ "type": "image_url", "image_url": { "url": image } }),
                    );
                }
                if let Some(multi_images) = item.multi_images.as_ref() {
                    for image in multi_images {
                        let image = image.trim();
                        if !image.is_empty() {
                            encoded.push(serde_json::json!({
                                "type": "image_url",
                                "image_url": { "url": image }
                            }));
                        }
                    }
                }
                if let Some(video) = item
                    .video
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    encoded.push(
                        serde_json::json!({ "type": "video_url", "video_url": { "url": video } }),
                    );
                }
            }
            if encoded.is_empty() {
                return None;
            }
            output.insert("input".to_string(), Value::Array(encoded));
        }
        _ => {
            let items = embedding.input.as_string_items()?;
            if items.is_empty() || items.iter().any(|value| value.trim().is_empty()) {
                return None;
            }
            output.insert(
                "input".to_string(),
                Value::Array(
                    items
                        .into_iter()
                        .map(|text| Value::String(text.to_string()))
                        .collect(),
                ),
            );
        }
    }
    if let Some(encoding_format) = &embedding.encoding_format {
        output.insert(
            "encoding_format".to_string(),
            Value::String(encoding_format.clone()),
        );
    }
    if let Some(dimensions) = embedding.dimensions {
        output.insert("dimensions".to_string(), Value::from(dimensions));
    }
    output.extend(namespace_extension_object(
        &embedding.extensions,
        "doubao",
        &output,
    ));
    Some(Value::Object(output))
}
