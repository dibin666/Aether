use serde_json::{Map, Value};

use crate::formats::openai::embedding::request::namespace_extensions;
use crate::protocol::canonical::{
    canonical_usage_to_openai, namespace_extension_object, openai_usage_to_canonical,
    CanonicalEmbedding, CanonicalEmbeddingResponse,
};

pub fn from(body: &Value) -> Option<CanonicalEmbeddingResponse> {
    from_namespace(body, "openai")
}

pub fn to(response: &CanonicalEmbeddingResponse) -> Option<Value> {
    Some(to_openai_like(response, "openai"))
}

pub(crate) fn from_namespace(
    body_json: &Value,
    namespace: &str,
) -> Option<CanonicalEmbeddingResponse> {
    let body = body_json.as_object()?;
    if body.contains_key("error") {
        return None;
    }
    let data = body.get("data")?.as_array()?;
    let mut embeddings = Vec::new();
    for (fallback_index, item) in data.iter().enumerate() {
        let item_object = item.as_object()?;
        let raw_value = item_object.get("embedding")?;
        let (embedding, raw_embedding) = parse_embedding_vector_value(raw_value)?;
        embeddings.push(CanonicalEmbedding {
            index: item_object
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(fallback_index),
            embedding,
            raw_embedding,
            extensions: namespace_extensions(
                namespace,
                item_object,
                &["object", "index", "embedding"],
            ),
        });
    }
    Some(CanonicalEmbeddingResponse {
        id: body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("embd-unknown")
            .to_string(),
        model: body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        embeddings,
        usage: openai_usage_to_canonical(body.get("usage")),
        extensions: namespace_extensions(
            namespace,
            body,
            &["id", "object", "model", "data", "usage"],
        ),
    })
}

pub(crate) fn to_openai_like(canonical: &CanonicalEmbeddingResponse, namespace: &str) -> Value {
    let mut response = Map::new();
    response.insert("object".to_string(), Value::String("list".to_string()));
    if !canonical.model.trim().is_empty() && canonical.model != "unknown" {
        response.insert("model".to_string(), Value::String(canonical.model.clone()));
    }
    response.insert(
        "data".to_string(),
        Value::Array(
            canonical
                .embeddings
                .iter()
                .map(|embedding| {
                    let mut item = Map::new();
                    item.insert("object".to_string(), Value::String("embedding".to_string()));
                    item.insert("index".to_string(), Value::from(embedding.index as u64));
                    item.insert("embedding".to_string(), embedding.embedding_value());
                    item.extend(namespace_extension_object(
                        &embedding.extensions,
                        namespace,
                        &item,
                    ));
                    Value::Object(item)
                })
                .collect(),
        ),
    );
    if let Some(usage) = &canonical.usage {
        response.insert("usage".to_string(), canonical_usage_to_openai(usage));
    }
    response.extend(namespace_extension_object(
        &canonical.extensions,
        namespace,
        &response,
    ));
    Value::Object(response)
}

pub(crate) fn parse_embedding_vector_value(value: &Value) -> Option<(Vec<f64>, Option<Value>)> {
    match value {
        Value::String(encoded) => {
            if encoded.trim().is_empty() {
                None
            } else {
                Some((Vec::new(), Some(Value::String(encoded.clone()))))
            }
        }
        Value::Array(items) if !items.is_empty() => {
            if let Some(floats) = items.iter().map(Value::as_f64).collect::<Option<Vec<_>>>() {
                return Some((floats, None));
            }
            let is_non_float_supported = items.iter().all(|item| match item {
                Value::Number(num) => num.is_i64() || num.is_u64(),
                Value::Array(nested) => {
                    !nested.is_empty() && nested.iter().all(|v| v.as_f64().is_some())
                }
                _ => false,
            });
            is_non_float_supported.then(|| (Vec::new(), Some(Value::Array(items.clone()))))
        }
        _ => None,
    }
}
