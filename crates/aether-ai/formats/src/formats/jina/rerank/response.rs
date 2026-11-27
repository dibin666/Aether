use serde_json::Value;

use crate::protocol::canonical::CanonicalRerankResponse;

pub fn from(body: &Value) -> Option<CanonicalRerankResponse> {
    crate::formats::openai::rerank::response::from_namespace(body, "jina")
}

pub fn to(response: &CanonicalRerankResponse) -> Option<Value> {
    Some(crate::formats::openai::rerank::response::to_openai_like(
        response, "jina",
    ))
}
