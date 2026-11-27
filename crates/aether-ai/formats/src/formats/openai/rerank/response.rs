use serde_json::{json, Map, Value};

use crate::formats::openai::embedding::request::namespace_extensions;
use crate::protocol::canonical::{
    namespace_extension_object, CanonicalRerankResponse, CanonicalRerankResult, CanonicalUsage,
};

pub fn from(body: &Value) -> Option<CanonicalRerankResponse> {
    from_namespace(body, "openai")
}

pub fn to(response: &CanonicalRerankResponse) -> Option<Value> {
    Some(to_openai_like(response, "openai"))
}

pub(crate) fn from_namespace(
    body_json: &Value,
    namespace: &str,
) -> Option<CanonicalRerankResponse> {
    let body = body_json.as_object()?;
    if body.contains_key("error") {
        return None;
    }
    let raw_results = body.get("results")?.as_array()?;
    let mut results = Vec::with_capacity(raw_results.len());
    for item in raw_results {
        let item_obj = item.as_object()?;
        let index = item_obj
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())?;
        let relevance_score = item_obj.get("relevance_score").and_then(Value::as_f64)?;
        let document = item_obj.get("document").cloned();
        results.push(CanonicalRerankResult {
            index,
            relevance_score,
            document,
            extensions: namespace_extensions(
                namespace,
                item_obj,
                &["index", "relevance_score", "document"],
            ),
        });
    }
    let usage = body.get("usage").and_then(|value| {
        let usage = value.as_object()?;
        let input_tokens = usage
            .get("prompt_tokens")
            .or_else(|| usage.get("total_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let total_tokens = usage
            .get("total_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(input_tokens);
        Some(CanonicalUsage {
            input_tokens,
            total_tokens,
            ..CanonicalUsage::default()
        })
    });
    Some(CanonicalRerankResponse {
        id: body
            .get("id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        model: body
            .get("model")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        results,
        usage,
        extensions: namespace_extensions(namespace, body, &["id", "model", "results", "usage"]),
    })
}

pub(crate) fn to_openai_like(canonical: &CanonicalRerankResponse, namespace: &str) -> Value {
    let mut response = Map::new();
    if let Some(id) = &canonical.id {
        response.insert("id".to_string(), Value::String(id.clone()));
    }
    if let Some(model) = &canonical.model {
        response.insert("model".to_string(), Value::String(model.clone()));
    }
    let results = canonical
        .results
        .iter()
        .map(|entry| {
            let mut obj = Map::new();
            obj.insert("index".to_string(), Value::from(entry.index as u64));
            obj.insert("relevance_score".to_string(), json!(entry.relevance_score));
            if let Some(doc) = &entry.document {
                obj.insert("document".to_string(), doc.clone());
            }
            obj.extend(namespace_extension_object(
                &entry.extensions,
                namespace,
                &obj,
            ));
            Value::Object(obj)
        })
        .collect::<Vec<_>>();
    response.insert("results".to_string(), Value::Array(results));
    if let Some(usage) = &canonical.usage {
        response.insert(
            "usage".to_string(),
            json!({ "total_tokens": usage.total_tokens.max(usage.input_tokens) }),
        );
    }
    response.extend(namespace_extension_object(
        &canonical.extensions,
        namespace,
        &response,
    ));
    Value::Object(response)
}
