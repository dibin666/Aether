use serde_json::{Map, Value};

use crate::formats::context::FormatContext;
use crate::formats::openai::embedding::request::{mapped_embedding_model, namespace_extensions};
use crate::protocol::canonical::{
    namespace_extension_object, CanonicalEmbeddingContent, CanonicalEmbeddingInput,
    CanonicalEmbeddingRequest, CanonicalRequest,
};

pub fn from(body: &Value, _ctx: &FormatContext) -> Option<CanonicalRequest> {
    let request = body.as_object()?;
    if let Some(items) = request.get("input").and_then(Value::as_array) {
        if !items.is_empty() && items.iter().any(Value::is_object) {
            let model = request
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())?
                .to_string();
            let multimodal = items
                .iter()
                .map(parse_jina_embedding_item)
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
                        .or_else(|| request.get("embedding_type"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    dimensions: request.get("dimensions").and_then(Value::as_u64),
                    task: request
                        .get("task")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    user: request
                        .get("user")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    parameters: request
                        .get("parameters")
                        .and_then(Value::as_object)
                        .cloned(),
                    extensions: namespace_extensions(
                        "jina",
                        request,
                        &[
                            "model",
                            "input",
                            "encoding_format",
                            "dimensions",
                            "task",
                            "user",
                            "parameters",
                        ],
                    ),
                }),
                ..CanonicalRequest::default()
            });
        }
    }
    let mut canonical = crate::formats::openai::embedding::request::from_namespace(body, "jina")?;
    if let Some(embedding) = canonical.embedding.as_mut() {
        if embedding.encoding_format.is_none() {
            if let Some(emb_type) = request.get("embedding_type").and_then(Value::as_str) {
                embedding.encoding_format = Some(emb_type.to_string());
            }
        }
    }
    Some(canonical)
}

fn parse_jina_embedding_item(value: &Value) -> Option<CanonicalEmbeddingContent> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| CanonicalEmbeddingContent {
                text: Some(trimmed.to_string()),
                ..Default::default()
            })
        }
        Value::Object(obj) => {
            let content = CanonicalEmbeddingContent {
                text: obj
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                image: obj
                    .get("image")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                pdf: obj
                    .get("pdf")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                ..Default::default()
            };
            (!content.is_empty()).then_some(content)
        }
        _ => None,
    }
}

pub fn to(request: &CanonicalRequest, ctx: &FormatContext) -> Option<Value> {
    let embedding = request.embedding.as_ref()?;
    let mapped = mapped_embedding_model(request, ctx.mapped_model_or(request.model.as_str()));
    if let CanonicalEmbeddingInput::Multimodal(items) = &embedding.input {
        if items.is_empty() || items.iter().any(CanonicalEmbeddingContent::is_empty) {
            return None;
        }
        let encoded = items
            .iter()
            .map(|item| {
                let mut obj = Map::new();
                if let Some(text) = item
                    .text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    obj.insert("text".to_string(), Value::String(text.to_string()));
                }
                if let Some(image) = item
                    .image
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    obj.insert("image".to_string(), Value::String(image.to_string()));
                }
                if let Some(pdf) = item.pdf.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    obj.insert("pdf".to_string(), Value::String(pdf.to_string()));
                }
                (!obj.is_empty()).then_some(Value::Object(obj))
            })
            .collect::<Option<Vec<_>>>()?;
        let mut output = Map::new();
        output.insert("model".to_string(), Value::String(mapped));
        output.insert("input".to_string(), Value::Array(encoded));
        if let Some(dimensions) = embedding.dimensions {
            output.insert("dimensions".to_string(), Value::from(dimensions));
        }
        if let Some(encoding_format) = &embedding.encoding_format {
            output.insert(
                "embedding_type".to_string(),
                Value::String(encoding_format.clone()),
            );
        }
        if let Some(task) = embedding
            .task
            .as_ref()
            .filter(|value| !value.trim().is_empty())
        {
            output.insert("task".to_string(), Value::String(task.clone()));
        } else {
            output.insert(
                "task".to_string(),
                Value::String("text-matching".to_string()),
            );
        }
        output.extend(namespace_extension_object(
            &embedding.extensions,
            "jina",
            &output,
        ));
        return Some(Value::Object(output));
    }

    let mut value = crate::formats::openai::embedding::request::to_openai_like(
        request,
        ctx.mapped_model_or(request.model.as_str()),
        "jina",
        true,
    )?;
    if let Some(obj) = value.as_object_mut() {
        if !obj.contains_key("embedding_type") {
            if let Some(encoding_format) = obj.get("encoding_format").cloned() {
                obj.insert("embedding_type".to_string(), encoding_format);
            }
        }
    }
    Some(value)
}
