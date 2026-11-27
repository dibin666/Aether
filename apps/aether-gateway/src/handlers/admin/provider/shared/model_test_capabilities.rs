use crate::image_capabilities::{
    openai_image_normalize_options_for_provider,
    openai_image_provider_max_generation_count_for_model,
};
use serde_json::{json, Value};

const GROK_IMAGE_MODEL_IDS: &[&str] = &[
    "grok-imagine-image-lite",
    "grok-imagine-image",
    "grok-imagine-image-pro",
    "grok-imagine-image-edit",
];
const GROK_IMAGE_EDIT_MODEL_ID: &str = "grok-imagine-image-edit";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdminProviderOpenAiImageTestCapability {
    pub(crate) max_generation_count: u64,
}

impl AdminProviderOpenAiImageTestCapability {
    pub(crate) fn supports_generation_count(self, count: u64) -> bool {
        count >= 1 && count <= self.max_generation_count
    }
}

pub(crate) fn admin_provider_openai_image_test_capability(
    provider_type: &str,
    provider_model: Option<&str>,
) -> AdminProviderOpenAiImageTestCapability {
    AdminProviderOpenAiImageTestCapability {
        max_generation_count: openai_image_provider_max_generation_count_for_model(
            provider_type,
            provider_model,
        ),
    }
}

pub(crate) fn admin_provider_openai_image_normalize_options(
    provider_type: &str,
    provider_model: Option<&str>,
) -> crate::ai_serving::OpenAiImageNormalizeOptions {
    openai_image_normalize_options_for_provider(provider_type, provider_model)
}

pub(crate) fn admin_provider_model_test_capabilities_payload(
    provider_type: &str,
    model_id: &str,
    supports_image_generation: bool,
) -> Value {
    let provider_type = provider_type.trim();
    let model_id = model_id.trim();
    let is_grok = provider_type.eq_ignore_ascii_case("grok");
    let is_grok_image_edit = is_grok && model_id == GROK_IMAGE_EDIT_MODEL_ID;
    let supports_generation = if is_grok { !is_grok_image_edit } else { true };
    let supports_edit = if is_grok {
        is_grok_image_edit
    } else {
        // OpenAI / compatible image endpoints support /v1/images/edits across gpt-image-*,
        // chatgpt-image-*, and dall-e-2, while dall-e-3 only supports /v1/images/generations.
        !model_id.eq_ignore_ascii_case("dall-e-3")
    };
    let openai_image = if supports_image_generation {
        Some(json!({
            "max_generation_count": admin_provider_openai_image_test_capability(provider_type, Some(model_id)).max_generation_count,
            "supports_generation": supports_generation,
            "supports_edit": supports_edit,
        }))
    } else {
        None
    };

    json!({
        "openai:image": openai_image,
    })
}

pub(crate) fn admin_provider_model_supports_image_generation(
    provider_type: &str,
    model_id: &str,
    fallback_supports_image_generation: bool,
) -> bool {
    if provider_type.trim().eq_ignore_ascii_case("grok") {
        let model_id = model_id.trim();
        return GROK_IMAGE_MODEL_IDS
            .iter()
            .any(|candidate| model_id.eq_ignore_ascii_case(candidate));
    }
    fallback_supports_image_generation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grok_image_generation_models_expose_multi_image_capability() {
        let payload =
            admin_provider_model_test_capabilities_payload("grok", "grok-imagine-image", true);

        assert_eq!(payload["openai:image"]["max_generation_count"], 4);
        assert_eq!(payload["openai:image"]["supports_generation"], true);
        assert_eq!(payload["openai:image"]["supports_edit"], false);
    }

    #[test]
    fn grok_image_edit_model_is_edit_only_for_generation_tests() {
        let payload =
            admin_provider_model_test_capabilities_payload("grok", "grok-imagine-image-edit", true);

        assert_eq!(payload["openai:image"]["max_generation_count"], 4);
        assert_eq!(payload["openai:image"]["supports_generation"], false);
        assert_eq!(payload["openai:image"]["supports_edit"], true);
    }

    #[test]
    fn non_image_models_report_null_image_test_capability() {
        let payload = admin_provider_model_test_capabilities_payload("openai", "gpt-5.5", false);

        assert!(payload["openai:image"].is_null());
    }

    #[test]
    fn dall_e_3_reports_its_model_specific_generation_limit() {
        let payload = admin_provider_model_test_capabilities_payload("openai", "dall-e-3", true);

        assert_eq!(payload["openai:image"]["max_generation_count"], 1);
        assert_eq!(payload["openai:image"]["supports_generation"], true);
        assert_eq!(payload["openai:image"]["supports_edit"], false);
    }

    #[test]
    fn gpt_image_models_expose_both_generation_and_edit_capabilities() {
        for model in [
            "gpt-image-1.5",
            "gpt-image-2",
            "chatgpt-image-latest",
            "dall-e-2",
        ] {
            let payload = admin_provider_model_test_capabilities_payload("openai", model, true);

            assert_eq!(
                payload["openai:image"]["supports_generation"], true,
                "{model}"
            );
            assert_eq!(payload["openai:image"]["supports_edit"], true, "{model}");
        }
    }

    #[test]
    fn grok_image_support_uses_catalog_model_ids_not_global_fallback() {
        assert!(admin_provider_model_supports_image_generation(
            "grok",
            "grok-imagine-image-pro",
            false,
        ));
        assert!(!admin_provider_model_supports_image_generation(
            "grok",
            "grok-4.20-fast",
            true,
        ));
    }
}
