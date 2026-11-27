use serde_json::{json, Map, Value};

use crate::{
    formats::{
        context::FormatContext,
        openai::shared::{
            map_openai_reasoning_effort_to_claude_output,
            map_openai_reasoning_effort_to_thinking_budget,
        },
        shared::model_directives::claude_model_uses_adaptive_effort,
    },
    protocol::canonical::{
        canonical_extension_object_mut, canonical_instructions_to_claude_system,
        canonical_messages_to_claude, canonical_openai_reasoning_effort,
        canonical_tool_choice_to_claude, canonical_tools_to_claude, claude_extensions,
        claude_generation_config, claude_messages_to_canonical, claude_parallel_tool_calls,
        claude_system_to_canonical_instructions, claude_thinking_to_canonical,
        claude_tool_choice_to_canonical, claude_tools_to_canonical,
        compact_canonical_claude_messages, insert_f64, mark_claude_messages_request_source,
        namespace_extension_object, CanonicalRequest, CanonicalResponseFormat,
    },
};

pub fn from(body: &Value, _ctx: &FormatContext) -> Option<CanonicalRequest> {
    from_raw(body)
}

pub fn to(request: &CanonicalRequest, ctx: &FormatContext) -> Option<Value> {
    to_raw(
        request,
        ctx.mapped_model_or(request.model.as_str()),
        ctx.upstream_is_stream,
    )
}

pub fn from_raw(body_json: &Value) -> Option<CanonicalRequest> {
    let request = body_json.as_object()?;
    let mut canonical = CanonicalRequest {
        model: request
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        ..CanonicalRequest::default()
    };

    canonical.instructions = claude_system_to_canonical_instructions(request.get("system"))?;
    let system_text = canonical
        .instructions
        .iter()
        .map(|instruction| instruction.text.as_str())
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if !system_text.is_empty() {
        canonical.system = Some(system_text);
    }
    canonical.messages = claude_messages_to_canonical(request.get("messages"))?;
    canonical.generation = claude_generation_config(request);
    let (tools, builtin_tools, web_search_options) =
        claude_tools_to_canonical(request.get("tools"))?;
    canonical.tools = tools;
    canonical.tool_choice = claude_tool_choice_to_canonical(request.get("tool_choice"));
    canonical.parallel_tool_calls = claude_parallel_tool_calls(request.get("tool_choice"));
    canonical.metadata = request.get("metadata").cloned();
    canonical.thinking = claude_thinking_to_canonical(request);
    canonical.response_format = claude_output_config_format_to_canonical(
        request
            .get("output_config")
            .and_then(Value::as_object)
            .and_then(|config| config.get("format"))
            .or_else(|| request.get("output_format")),
    );

    canonical.extensions = claude_extensions(
        request,
        &[
            "model",
            "system",
            "messages",
            "max_tokens",
            "temperature",
            "top_p",
            "top_k",
            "stop",
            "stop_sequences",
            "stream",
            "tools",
            "tool_choice",
            "metadata",
            "thinking",
            "output_config",
            "output_format",
        ],
    );
    mark_claude_messages_request_source(&mut canonical.extensions);
    if !builtin_tools.is_empty() {
        canonical_extension_object_mut(&mut canonical.extensions, "claude")
            .insert("builtin_tools".to_string(), Value::Array(builtin_tools));
    }
    if let Some(web_search_options) = web_search_options {
        canonical_extension_object_mut(&mut canonical.extensions, "openai")
            .insert("web_search_options".to_string(), web_search_options);
    }
    if let Some(output_config) = request.get("output_config").cloned() {
        canonical_extension_object_mut(&mut canonical.extensions, "claude")
            .insert("output_config".to_string(), output_config);
    }
    Some(canonical)
}

fn claude_output_config_format_to_canonical(
    value: Option<&Value>,
) -> Option<CanonicalResponseFormat> {
    let format_obj = value?.as_object()?;
    let format_type = format_obj
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let mut extensions = std::collections::BTreeMap::new();
    extensions.insert(
        "claude".to_string(),
        json!({ "raw_format": Value::Object(format_obj.clone()) }),
    );
    if format_type == "json_schema" {
        let schema = format_obj.get("schema").cloned();
        let json_schema = schema.map(|schema| {
            json!({
                "name": "response",
                "schema": schema,
                "strict": true,
            })
        });
        return Some(CanonicalResponseFormat {
            format_type: "json_schema".to_string(),
            json_schema,
            extensions,
        });
    }
    Some(CanonicalResponseFormat {
        format_type: format_type.to_string(),
        json_schema: format_obj.get("schema").cloned(),
        extensions,
    })
}

fn canonical_response_format_to_claude_output_format(
    response_format: &CanonicalResponseFormat,
) -> Option<Value> {
    if let Some(raw_format) = response_format
        .extensions
        .get("claude")
        .and_then(Value::as_object)
        .and_then(|ext| ext.get("raw_format"))
        .filter(|value| value.is_object())
    {
        return Some(raw_format.clone());
    }
    match response_format
        .format_type
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "json_schema" => {
            let schema = response_format
                .json_schema
                .as_ref()
                .and_then(|value| {
                    value
                        .as_object()
                        .and_then(|obj| obj.get("schema"))
                        .cloned()
                        .or_else(|| Some(value.clone()))
                })
                .unwrap_or_else(|| json!({ "type": "object" }));
            Some(json!({
                "type": "json_schema",
                "schema": schema,
            }))
        }
        "json_object" => Some(json!({
            "type": "json_schema",
            "schema": { "type": "object" },
        })),
        _ => None,
    }
}

pub fn to_raw(
    canonical: &CanonicalRequest,
    mapped_model: &str,
    upstream_is_stream: bool,
) -> Option<Value> {
    let mut output = Map::new();
    output.insert("model".to_string(), Value::String(mapped_model.to_string()));
    output.insert(
        "messages".to_string(),
        Value::Array(compact_canonical_claude_messages(
            canonical_messages_to_claude(canonical)?,
        )),
    );
    output.insert(
        "max_tokens".to_string(),
        Value::from(canonical.generation.max_tokens.unwrap_or(8192)),
    );
    if let Some(system) = canonical_instructions_to_claude_system(&canonical.instructions) {
        output.insert("system".to_string(), system);
    } else if let Some(system) = canonical
        .system
        .as_ref()
        .filter(|value| !value.trim().is_empty())
    {
        output.insert("system".to_string(), Value::String(system.clone()));
    }
    if upstream_is_stream {
        output.insert("stream".to_string(), Value::Bool(true));
    }
    insert_f64(&mut output, "temperature", canonical.generation.temperature);
    insert_f64(&mut output, "top_p", canonical.generation.top_p);
    if let Some(top_k) = canonical.generation.top_k {
        output.insert("top_k".to_string(), Value::from(top_k));
    }
    if let Some(stop_sequences) = &canonical.generation.stop_sequences {
        output.insert(
            "stop_sequences".to_string(),
            Value::Array(stop_sequences.iter().cloned().map(Value::String).collect()),
        );
    }
    let tools = canonical_tools_to_claude(canonical);
    if !tools.is_empty() {
        output.insert("tools".to_string(), Value::Array(tools));
    }
    if let Some(tool_choice) = canonical_tool_choice_to_claude(
        canonical.tool_choice.as_ref(),
        canonical.parallel_tool_calls,
    ) {
        output.insert("tool_choice".to_string(), tool_choice);
    }
    if let Some(metadata) = canonical.metadata.clone() {
        output.insert("metadata".to_string(), metadata);
    }
    let mut output_config_map = canonical
        .extensions
        .get("claude")
        .and_then(Value::as_object)
        .and_then(|ext| ext.get("output_config"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    if let Some(thinking) = canonical.thinking.as_ref() {
        let claude_thinking_ext = thinking.extensions.get("claude").and_then(Value::as_object);
        let explicit_thinking_type = claude_thinking_ext
            .and_then(|ext| ext.get("type"))
            .and_then(Value::as_str);
        let thinking_display = claude_thinking_ext
            .and_then(|ext| ext.get("display"))
            .and_then(Value::as_str);
        let openai_effort = canonical_openai_reasoning_effort(thinking);
        let budget_tokens = thinking
            .budget_tokens
            .or_else(|| openai_effort.and_then(map_openai_reasoning_effort_to_thinking_budget));
        let uses_adaptive = explicit_thinking_type == Some("adaptive")
            || claude_model_uses_adaptive_effort(mapped_model)
            || claude_model_uses_adaptive_effort(canonical.model.as_str());
        if explicit_thinking_type == Some("disabled") {
            output.insert("thinking".to_string(), json!({ "type": "disabled" }));
        } else if thinking.enabled || budget_tokens.is_some() {
            let mut thinking_obj = Map::new();
            if uses_adaptive {
                thinking_obj.insert("type".to_string(), Value::String("adaptive".to_string()));
            } else {
                thinking_obj.insert("type".to_string(), Value::String("enabled".to_string()));
                thinking_obj.insert(
                    "budget_tokens".to_string(),
                    Value::from(budget_tokens.unwrap_or(1024)),
                );
            }
            if let Some(display) = thinking_display.filter(|value| !value.trim().is_empty()) {
                thinking_obj.insert("display".to_string(), Value::String(display.to_string()));
            }
            output.insert("thinking".to_string(), Value::Object(thinking_obj));
        }
        if let Some(output_effort) =
            openai_effort.and_then(map_openai_reasoning_effort_to_claude_output)
        {
            output_config_map.insert(
                "effort".to_string(),
                Value::String(output_effort.to_string()),
            );
        }
    }
    if let Some(response_format) = canonical.response_format.as_ref() {
        if let Some(format_value) =
            canonical_response_format_to_claude_output_format(response_format)
        {
            output_config_map.insert("format".to_string(), format_value);
        }
    }
    if !output_config_map.is_empty() {
        output.insert(
            "output_config".to_string(),
            Value::Object(output_config_map),
        );
    }
    output.extend(namespace_extension_object(
        &canonical.extensions,
        "claude",
        &output,
    ));
    Some(Value::Object(output))
}
