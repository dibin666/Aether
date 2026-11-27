use serde_json::{Map, Value};

use crate::formats::openai::embedding::request::namespace_extensions;
use crate::protocol::canonical::{
    gemini_usage_to_canonical, namespace_extension_object, CanonicalEmbedding,
    CanonicalEmbeddingResponse, CanonicalUsage,
};

pub fn from(body_json: &Value) -> Option<CanonicalEmbeddingResponse> {
    let body = body_json.as_object()?;
    if body.contains_key("error") {
        return None;
    }

    let embeddings = if let Some(raw_embeddings) = vertex_predict_embeddings(body) {
        raw_embeddings
    } else if let Some(values) = body
        .get("embedding")
        .and_then(Value::as_object)
        .and_then(|embedding| embedding.get("values"))
        .and_then(Value::as_array)
    {
        vec![CanonicalEmbedding {
            index: 0,
            embedding: embedding_values(values)?,
            raw_embedding: None,
            extensions: Default::default(),
        }]
    } else {
        let raw_embeddings = body.get("embeddings")?.as_array()?;
        raw_embeddings
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let item_object = item.as_object()?;
                let values = item_object.get("values")?.as_array()?;
                Some(CanonicalEmbedding {
                    index,
                    embedding: embedding_values(values)?,
                    raw_embedding: None,
                    extensions: namespace_extensions("gemini", item_object, &["values"]),
                })
            })
            .collect::<Option<Vec<_>>>()?
    };
    if embeddings.is_empty() || embeddings.iter().any(CanonicalEmbedding::is_empty) {
        return None;
    }

    let usage =
        gemini_usage_to_canonical(body.get("usageMetadata")).or_else(|| vertex_predict_usage(body));

    Some(CanonicalEmbeddingResponse {
        id: body
            .get("id")
            .or_else(|| body.get("responseId"))
            .and_then(Value::as_str)
            .unwrap_or("embd-gemini-unknown")
            .to_string(),
        model: body
            .get("model")
            .or_else(|| body.get("modelVersion"))
            .or_else(|| body.get("deployedModelId"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        embeddings,
        usage,
        extensions: namespace_extensions(
            "gemini",
            body,
            &[
                "id",
                "responseId",
                "model",
                "modelVersion",
                "deployedModelId",
                "embedding",
                "embeddings",
                "predictions",
                "usageMetadata",
            ],
        ),
    })
}

pub fn to(canonical: &CanonicalEmbeddingResponse) -> Option<Value> {
    if canonical.embeddings.is_empty() {
        return None;
    }
    let mut response = Map::new();
    if canonical.embeddings.len() == 1 {
        let first = &canonical.embeddings[0];
        if first.embedding.is_empty() {
            return None;
        }
        let mut emb = Map::new();
        emb.insert("values".to_string(), serde_json::json!(first.embedding));
        emb.extend(namespace_extension_object(
            &first.extensions,
            "gemini",
            &emb,
        ));
        response.insert("embedding".to_string(), Value::Object(emb));
    } else {
        let mut items = Vec::with_capacity(canonical.embeddings.len());
        for entry in &canonical.embeddings {
            if entry.embedding.is_empty() {
                return None;
            }
            let mut emb = Map::new();
            emb.insert("values".to_string(), serde_json::json!(entry.embedding));
            emb.extend(namespace_extension_object(
                &entry.extensions,
                "gemini",
                &emb,
            ));
            items.push(Value::Object(emb));
        }
        response.insert("embeddings".to_string(), Value::Array(items));
    }
    if let Some(usage) = &canonical.usage {
        response.insert(
            "usageMetadata".to_string(),
            serde_json::json!({
                "promptTokenCount": usage.input_tokens,
                "totalTokenCount": usage.total_tokens.max(usage.input_tokens),
            }),
        );
    }
    if !canonical.model.trim().is_empty() && canonical.model != "unknown" {
        response.insert(
            "modelVersion".to_string(),
            Value::String(canonical.model.clone()),
        );
    }
    response.extend(namespace_extension_object(
        &canonical.extensions,
        "gemini",
        &response,
    ));
    Some(Value::Object(response))
}

fn vertex_predict_usage(body: &Map<String, Value>) -> Option<CanonicalUsage> {
    let predictions = body.get("predictions")?.as_array()?;
    let mut token_count_sum: u64 = 0;
    let mut found = false;
    for prediction in predictions {
        if let Some(count) = prediction
            .get("embeddings")
            .and_then(|emb| emb.get("statistics"))
            .and_then(|stats| stats.get("token_count"))
            .and_then(Value::as_u64)
        {
            token_count_sum = token_count_sum.saturating_add(count);
            found = true;
        }
    }
    found.then(|| CanonicalUsage {
        input_tokens: token_count_sum,
        total_tokens: token_count_sum,
        ..CanonicalUsage::default()
    })
}

fn vertex_predict_embeddings(
    body: &serde_json::Map<String, Value>,
) -> Option<Vec<CanonicalEmbedding>> {
    let predictions = body.get("predictions")?.as_array()?;
    predictions
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let item_object = item.as_object()?;
            let embedding_object = item_object.get("embeddings")?.as_object()?;
            let values = embedding_object.get("values")?.as_array()?;
            Some(CanonicalEmbedding {
                index,
                embedding: embedding_values(values)?,
                raw_embedding: None,
                extensions: namespace_extensions("vertex", item_object, &["embeddings"]),
            })
        })
        .collect()
}

fn embedding_values(values: &[Value]) -> Option<Vec<f64>> {
    values.iter().map(Value::as_f64).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::from;

    #[test]
    fn parses_gemini_single_embedding_response() {
        let body = json!({
            "embedding": {"values": [0.1, 0.2, 0.3]},
            "usageMetadata": {
                "promptTokenCount": 4,
                "totalTokenCount": 4
            }
        });

        let parsed = from(&body).expect("response should parse");

        assert_eq!(parsed.model, "unknown");
        assert_eq!(parsed.embeddings[0].embedding, vec![0.1, 0.2, 0.3]);
        let usage = parsed.usage.expect("usage should parse");
        assert_eq!(usage.input_tokens, 4);
        assert_eq!(usage.total_tokens, 4);
    }

    #[test]
    fn parses_vertex_predict_embedding_response() {
        let body = json!({
            "predictions": [
                {
                    "embeddings": {
                        "values": [0.1, 0.2, 0.3]
                    }
                },
                {
                    "embeddings": {
                        "values": [0.4, 0.5, 0.6]
                    }
                }
            ],
            "deployedModelId": "gemini-embedding-2"
        });

        let parsed = from(&body).expect("response should parse");

        assert_eq!(parsed.model, "gemini-embedding-2");
        assert_eq!(parsed.embeddings[0].embedding, vec![0.1, 0.2, 0.3]);
        assert_eq!(parsed.embeddings[1].embedding, vec![0.4, 0.5, 0.6]);
    }
}
