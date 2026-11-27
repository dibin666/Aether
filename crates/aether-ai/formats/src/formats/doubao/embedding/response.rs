use serde_json::Value;

use crate::formats::openai::embedding::request::namespace_extensions;
use crate::formats::openai::embedding::response::{parse_embedding_vector_value, to_openai_like};
use crate::protocol::canonical::{
    namespace_extension_object, openai_usage_to_canonical, CanonicalEmbedding,
    CanonicalEmbeddingResponse,
};

pub fn from(body_json: &Value) -> Option<CanonicalEmbeddingResponse> {
    let body = body_json.as_object()?;
    if body.contains_key("error") {
        return None;
    }
    if let Some(single_data) = body.get("data").and_then(Value::as_object) {
        let raw_value = single_data.get("embedding")?;
        let (embedding, raw_embedding) = parse_embedding_vector_value(raw_value)?;
        return Some(CanonicalEmbeddingResponse {
            id: body
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("embd-doubao-unknown")
                .to_string(),
            model: body
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
            embeddings: vec![CanonicalEmbedding {
                index: single_data
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok())
                    .unwrap_or(0),
                embedding,
                raw_embedding,
                extensions: namespace_extensions(
                    "doubao",
                    single_data,
                    &["object", "index", "embedding"],
                ),
            }],
            usage: openai_usage_to_canonical(body.get("usage")),
            extensions: namespace_extensions(
                "doubao",
                body,
                &["id", "object", "model", "data", "usage", "created"],
            ),
        });
    }
    crate::formats::openai::embedding::response::from_namespace(body_json, "doubao")
}

pub fn to(response: &CanonicalEmbeddingResponse) -> Option<Value> {
    if response.embeddings.is_empty() {
        return None;
    }
    let mut output = to_openai_like(response, "doubao");
    if let Some(obj) = output.as_object_mut() {
        if !response.id.trim().is_empty() && response.id != "embd-unknown" {
            obj.insert("id".to_string(), Value::String(response.id.clone()));
        }
        obj.extend(namespace_extension_object(
            &response.extensions,
            "doubao",
            obj,
        ));
    }
    Some(output)
}
