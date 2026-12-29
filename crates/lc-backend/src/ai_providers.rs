//! AI provider list in `settings.ai.providers` (Electron format): list, add/edit,
//! delete and switch the active provider. API keys are sealed like `save_ai_profile`.
use crate::{AiProviderProfile, GpuiBackend};
use lc_ai::AiProtocol;
use lc_protocol::{LcError, LcResult};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiProviderConfig {
    pub id: String,
    pub name: String,
    pub protocol: AiProtocol,
    pub base_url: String,
    /// Plain-text key (decrypted on load, sealed on save).
    pub api_key: String,
    /// Model ids; the first one is the provider's default model.
    pub models: Vec<String>,
}

pub fn protocol_key(p: AiProtocol) -> &'static str {
    match p {
        AiProtocol::OpenAiChat => "openai",
        AiProtocol::OpenAiResponses => "openai-responses",
        AiProtocol::Anthropic => "anthropic",
    }
}

pub fn parse_protocol(s: Option<&str>) -> AiProtocol {
    match s {
        Some("openai-responses") => AiProtocol::OpenAiResponses,
        Some("anthropic") => AiProtocol::Anthropic,
        _ => AiProtocol::OpenAiChat,
    }
}

pub fn default_base_url(p: AiProtocol) -> &'static str {
    match p {
        AiProtocol::Anthropic => "https://api.anthropic.com",
        AiProtocol::OpenAiChat | AiProtocol::OpenAiResponses => "https://api.openai.com/v1",
    }
}

fn model_id(m: &Value) -> Option<&str> {
    m.as_str()
        .or_else(|| m.get("id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Reads providers from a decrypted `settings.ai` object.
pub(crate) fn providers_from(ai: &Value) -> (Vec<AiProviderConfig>, Option<String>) {
    let active = ai
        .get("activeProviderId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let list = ai
        .get("providers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let id = p.get("id").and_then(Value::as_str)?.trim().to_owned();
                    if id.is_empty() {
                        return None;
                    }
                    let protocol = parse_protocol(p.get("protocol").and_then(Value::as_str));
                    let mut models: Vec<String> = Vec::new();
                    for m in p
                        .get("models")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(mid) = model_id(m)
                            && !models.iter().any(|x| x == mid)
                        {
                            models.push(mid.to_owned());
                        }
                    }
                    Some(AiProviderConfig {
                        name: p
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&id)
                            .to_owned(),
                        base_url: p
                            .get("baseUrl")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        api_key: p
                            .get("apiKey")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        id,
                        protocol,
                        models,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    (list, active)
}

/// Inserts or updates `cfg` in `ai.providers`. Existing model objects keep their extra
/// fields (display name, reasoning effort, limits). The first saved provider becomes active.
pub(crate) fn upsert_provider(
    ai: &mut Map<String, Value>,
    cfg: &AiProviderConfig,
    sealed_key: &str,
    key_encrypted: bool,
) {
    let providers = ai.entry("providers").or_insert_with(|| json!([]));
    if !providers.is_array() {
        *providers = json!([]);
    }
    let Some(arr) = providers.as_array_mut() else {
        return;
    };
    let pos = arr
        .iter()
        .position(|p| p.get("id").and_then(Value::as_str) == Some(cfg.id.as_str()));
    let previous = pos
        .and_then(|i| arr[i].as_object().cloned())
        .unwrap_or_default();
    let old_models: Vec<Value> = previous
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let models: Vec<Value> = cfg
        .models
        .iter()
        .map(|id| {
            old_models
                .iter()
                .find(|m| model_id(m) == Some(id.as_str()))
                .filter(|m| m.is_object())
                .cloned()
                .unwrap_or_else(|| json!({ "id": id }))
        })
        .collect();
    let mut obj = previous;
    obj.insert("id".to_owned(), json!(cfg.id));
    obj.insert("name".to_owned(), json!(cfg.name.trim()));
    obj.insert("protocol".to_owned(), json!(protocol_key(cfg.protocol)));
    obj.insert("baseUrl".to_owned(), json!(cfg.base_url.trim()));
    obj.insert("apiKey".to_owned(), json!(sealed_key));
    obj.insert("apiKeyEncrypted".to_owned(), json!(key_encrypted));
    obj.insert("models".to_owned(), Value::Array(models));
    match pos {
        Some(i) => arr[i] = Value::Object(obj),
        None => arr.push(Value::Object(obj)),
    }
    let has_active = ai
        .get("activeProviderId")
        .and_then(Value::as_str)
        .is_some_and(|a| !a.is_empty());
    if !has_active {
        set_active(ai, &cfg.id);
    } else if ai.get("activeProviderId").and_then(Value::as_str) == Some(cfg.id.as_str()) {
        // Keep the active model valid when it was removed from this provider.
        let current = ai.get("activeModel").and_then(Value::as_str).unwrap_or("");
        if !cfg.models.iter().any(|m| m == current) {
            let first = cfg.models.first().cloned().unwrap_or_default();
            ai.insert("activeModel".to_owned(), json!(first));
        }
    }
}

/// Removes a provider; if it was active, the first remaining provider becomes active.
pub(crate) fn remove_provider(ai: &mut Map<String, Value>, id: &str) {
    if let Some(arr) = ai.get_mut("providers").and_then(Value::as_array_mut) {
        arr.retain(|p| p.get("id").and_then(Value::as_str) != Some(id));
    }
    if ai.get("activeProviderId").and_then(Value::as_str) == Some(id) {
        let next = ai
            .get("providers")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|p| p.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(next) = next {
            set_active(ai, &next);
        } else {
            ai.insert("activeProviderId".to_owned(), json!(""));
            ai.insert("activeModel".to_owned(), json!(""));
        }
    }
}

/// Makes `id` the active provider and selects its default (first) model.
pub(crate) fn set_active(ai: &mut Map<String, Value>, id: &str) {
    let first_model = ai
        .get("providers")
        .and_then(Value::as_array)
        .and_then(|a| {
            a.iter()
                .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
        })
        .and_then(|p| p.get("models"))
        .and_then(Value::as_array)
        .and_then(|m| m.iter().find_map(model_id))
        .unwrap_or("")
        .to_owned();
    ai.insert("activeProviderId".to_owned(), json!(id));
    ai.insert("activeModel".to_owned(), json!(first_model));
}

impl GpuiBackend {
    /// Providers with decrypted keys, and the active provider id.
    pub fn load_ai_providers(&self) -> (Vec<AiProviderConfig>, Option<String>) {
        self.load_ai_settings_value()
            .map(|ai| providers_from(&ai))
            .unwrap_or_default()
    }

    pub fn save_ai_provider(&self, cfg: &AiProviderConfig) -> LcResult<AiProviderProfile> {
        if cfg.name.trim().is_empty() {
            return Err(LcError::InvalidInput("请填写供应商名称".to_owned()));
        }
        let sealed = lc_store::seal_secret(cfg.api_key.trim(), self.secrets.as_ref())?;
        self.update_ai_settings(|ai| upsert_provider(ai, cfg, &sealed.value, sealed.encrypted))?;
        Ok(self.load_ai_profile())
    }

    pub fn delete_ai_provider(&self, id: &str) -> LcResult<AiProviderProfile> {
        self.update_ai_settings(|ai| remove_provider(ai, id))?;
        Ok(self.load_ai_profile())
    }

    pub fn set_active_ai_provider(&self, id: &str) -> LcResult<AiProviderProfile> {
        self.update_ai_settings(|ai| set_active(ai, id))?;
        Ok(self.load_ai_profile())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn cfg(id: &str, models: &[&str]) -> AiProviderConfig {
        AiProviderConfig {
            id: id.into(),
            name: format!("P {id}"),
            protocol: AiProtocol::OpenAiChat,
            base_url: "https://x/v1".into(),
            api_key: "k".into(),
            models: models.iter().map(|m| (*m).to_owned()).collect(),
        }
    }

    #[test]
    fn first_provider_becomes_active_and_models_keep_extra_fields() {
        let mut ai = Map::new();
        upsert_provider(&mut ai, &cfg("a", &["m1", "m2"]), "sealed", true);
        assert_eq!(ai["activeProviderId"], "a");
        assert_eq!(ai["activeModel"], "m1");

        ai["providers"][0]["models"][1]["reasoningEffort"] = json!("high");
        upsert_provider(&mut ai, &cfg("a", &["m2", "m3"]), "sealed", true);
        let models = &ai["providers"][0]["models"];
        assert_eq!(models[0]["id"], "m2");
        assert_eq!(
            models[0]["reasoningEffort"], "high",
            "extra fields preserved"
        );
        assert_eq!(models[1]["id"], "m3");
        assert_eq!(
            ai["activeModel"], "m2",
            "removed active model replaced by default"
        );
        assert_eq!(ai["providers"][0]["apiKeyEncrypted"], true);
    }

    #[test]
    fn add_switch_and_delete_providers() {
        let mut ai = Map::new();
        upsert_provider(&mut ai, &cfg("a", &["m1"]), "", false);
        upsert_provider(&mut ai, &cfg("b", &["x1", "x2"]), "", false);
        assert_eq!(ai["activeProviderId"], "a", "adding does not switch");
        set_active(&mut ai, "b");
        assert_eq!(ai["activeModel"], "x1");
        remove_provider(&mut ai, "b");
        assert_eq!(ai["activeProviderId"], "a");
        assert_eq!(ai["activeModel"], "m1");
        remove_provider(&mut ai, "a");
        assert_eq!(ai["activeProviderId"], "");

        let (list, active) = providers_from(&Value::Object(ai));
        assert_eq!(list, Vec::new());
        assert_eq!(active.as_deref(), Some(""));
    }

    #[test]
    fn reads_electron_provider_objects() {
        let ai = json!({
            "activeProviderId": "p1",
            "providers": [{ "id": "p1", "name": "DeepSeek", "protocol": "openai", "baseUrl": "u", "apiKey": "k",
                            "models": [{ "id": "deepseek-chat", "displayName": "Chat" }, "deepseek-reasoner"] }]
        });
        let (list, active) = providers_from(&ai);
        assert_eq!(active.as_deref(), Some("p1"));
        assert_eq!(list[0].name, "DeepSeek");
        assert_eq!(list[0].models, vec!["deepseek-chat", "deepseek-reasoner"]);
    }
}
