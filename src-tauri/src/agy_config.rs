//! Antigravity CLI (`agy`) 的 live 配置路径与读回。
//!
//! 与上游 cc-switch 一致：供应商切换只写 `~/.gemini/config/config.json` 顶层的 Enterprise
//! Gateway（`gateway`、`models`、`caCertPath`），CLI 和桌面版都读它；投影在
//! `live/project/agy.rs`。`~/.gemini/antigravity-cli/settings.json` 由 agy 自己管，不写。
//!
//! 系统级 `/etc/antigravity/admin_settings.json`（管理员策略，部分中转教程让用户手写）需要
//! root 权限，CC Switch 不写它；它若开着网关，会压过用户级配置，只做检测与提示。
//!
//! 本模块从不启动 `agy` 进程。

use std::fs;
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::config::get_home_dir;
use crate::error::AppError;
use crate::live::project::agy::{GOOG_API_KEY_HEADER, WIRE_GENAI, WIRE_OPENAI};

/// `~/.gemini`
fn gemini_home() -> PathBuf {
    get_home_dir().join(".gemini")
}

/// `~/.gemini/antigravity-cli`：agy CLI 的数据目录。
pub fn agy_dir() -> PathBuf {
    gemini_home().join("antigravity-cli")
}

/// `~/.gemini/antigravity`：Antigravity 桌面应用的数据目录。
pub fn desktop_dir() -> PathBuf {
    gemini_home().join("antigravity")
}

/// `~/.gemini/config`：CLI、桌面版共用的配置目录。
pub fn customizations_dir() -> PathBuf {
    gemini_home().join("config")
}

/// `~/.gemini/config/config.json`：供应商切换写入的唯一文件。
pub fn gateway_config_path() -> PathBuf {
    customizations_dir().join("config.json")
}

/// 系统级管理员配置（只读检测）。
pub fn admin_settings_path() -> PathBuf {
    PathBuf::from("/etc/antigravity/admin_settings.json")
}

/// Antigravity 是否已在本机初始化（用过 CLI 或桌面版）。未初始化时不创建任何文件。
pub fn is_initialized() -> bool {
    agy_dir().is_dir() || desktop_dir().is_dir() || customizations_dir().is_dir()
}

/// 系统级管理员配置里开着网关：它会压过用户级 `config.json`，切换不会生效。
pub fn admin_gateway_override() -> Option<PathBuf> {
    let path = admin_settings_path();
    let raw = fs::read(&path).ok()?;
    let doc: Value = serde_json::from_slice(&raw).ok()?;
    (doc.pointer("/gateway/enabled").and_then(Value::as_bool) == Some(true)).then_some(path)
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// `config.json` 里开着的网关读回成供应商行；没有文件、没开网关或没有 Key 时为 `None`。
/// 投影时自动补的 `x-goog-api-key`（值就是 Key）不读回，下次投影会再补上。
pub fn read_live_settings() -> Result<Option<Value>, AppError> {
    let path = gateway_config_path();
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AppError::io(&path, error)),
    };
    let doc: Value = serde_json::from_slice(&raw).map_err(|e| AppError::json(&path, e))?;
    Ok(settings_from_gateway_doc(&doc))
}

pub(crate) fn settings_from_gateway_doc(doc: &Value) -> Option<Value> {
    let gateway = doc.get("gateway").and_then(Value::as_object)?;
    let key = text(gateway.get("apiKey"))?;
    if gateway.get("enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let mut env = Map::new();
    env.insert("GEMINI_API_KEY".into(), json!(key));
    if let Some(url) = text(gateway.get("url")) {
        env.insert("GOOGLE_GEMINI_BASE_URL".into(), json!(url));
    }
    let mut options = Map::new();
    let protocol = text(gateway.get("wireProtocol"));
    let auto_goog_header = protocol
        .as_deref()
        .is_none_or(|protocol| protocol == WIRE_GENAI);
    if let Some(protocol) = protocol {
        options.insert("wireProtocol".into(), json!(protocol));
    }
    let headers: Map<String, Value> = gateway
        .get("customHeaders")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(name, value)| {
            !(auto_goog_header
                && name.eq_ignore_ascii_case(GOOG_API_KEY_HEADER)
                && value.as_str() == Some(&key))
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    if !headers.is_empty() {
        options.insert("customHeaders".into(), Value::Object(headers));
    }
    let entries: Vec<&Value> = doc
        .pointer("/models/list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let mut ids = Vec::new();
    let mut model_options = Map::new();
    for entry in entries {
        let Some(id) = text(entry.get("modelId")) else {
            continue;
        };
        let mut own = Map::new();
        if let Some(name) = text(entry.get("displayName")) {
            own.insert("displayName".into(), json!(name));
        }
        for key in ["maxTokens", "maxOutputTokens"] {
            if let Some(value) = entry.get(key).and_then(Value::as_u64).filter(|v| *v > 0) {
                own.insert(key.into(), json!(value));
            }
        }
        for key in ["supportsThinking", "supportsImages"] {
            if entry.get(key).and_then(Value::as_bool) == Some(true) {
                own.insert(key.into(), json!(true));
            }
        }
        if !own.is_empty() {
            model_options.insert(id.clone(), Value::Object(own));
        }
        ids.push(Value::String(id));
    }
    if !ids.is_empty() {
        options.insert("models".into(), Value::Array(ids));
        if !model_options.is_empty() {
            options.insert("modelOptions".into(), Value::Object(model_options));
        }
        if let Some(default) = text(doc.pointer("/models/defaultModelId")) {
            options.insert("defaultModel".into(), json!(default));
        }
    }
    if let Some(ca) = text(doc.get("caCertPath")) {
        options.insert("caCertPath".into(), json!(ca));
    }
    let mut settings = json!({ "env": env, "config": {} });
    if !options.is_empty() {
        settings["gateway"] = Value::Object(options);
    }
    Some(settings)
}

fn invalid(zh: String, en: String) -> AppError {
    AppError::localized("provider.agy.invalid", zh, en)
}

/// 校验供应商行：必须是对象；`env` 里的 Key / 地址是单行字符串；有地址必须有 Key；
/// 网关选项类型正确。官方登录卡（`official`）只要求是对象。
pub fn validate_settings(settings: &Value, official: bool) -> Result<(), AppError> {
    let Some(obj) = settings.as_object() else {
        return Err(invalid(
            "Antigravity 配置必须是 JSON 对象".into(),
            "Antigravity configuration must be a JSON object".into(),
        ));
    };
    if official {
        return Ok(());
    }
    let env = obj.get("env");
    if env.is_some_and(|env| !env.is_object()) {
        return Err(invalid(
            "Antigravity 配置的 env 必须是对象".into(),
            "Antigravity `env` must be an object".into(),
        ));
    }
    for name in ["GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"] {
        if let Some(value) = env.and_then(|env| env.get(name)) {
            let Some(text) = value.as_str() else {
                return Err(invalid(
                    format!("{name} 必须是字符串"),
                    format!("{name} must be a string"),
                ));
            };
            if text.contains(['\n', '\r']) {
                return Err(invalid(
                    format!("{name} 不能包含换行"),
                    format!("{name} must be a single line"),
                ));
            }
        }
    }
    let key = text(env.and_then(|env| env.get("GEMINI_API_KEY")));
    let url = text(env.and_then(|env| env.get("GOOGLE_GEMINI_BASE_URL")));
    if key.is_none() {
        if url.is_none() {
            // 没有 Key 也没有地址：Google 登录卡。
            return Ok(());
        }
        return Err(invalid(
            "填写了网关地址的 Antigravity 供应商需要 API Key（GEMINI_API_KEY）".into(),
            "An Antigravity provider with a gateway URL needs an API key (GEMINI_API_KEY)".into(),
        ));
    }
    if let Some(url) = url {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(invalid(
                format!("网关地址必须以 http:// 或 https:// 开头: {url}"),
                format!("Gateway URL must start with http:// or https://: {url}"),
            ));
        }
    }
    let Some(gateway) = obj.get("gateway") else {
        return Ok(());
    };
    let Some(gateway) = gateway.as_object() else {
        return Err(invalid(
            "Antigravity 配置的 gateway 必须是对象".into(),
            "Antigravity `gateway` must be an object".into(),
        ));
    };
    if let Some(protocol) = gateway.get("wireProtocol") {
        match protocol.as_str().map(str::trim) {
            Some(WIRE_GENAI | WIRE_OPENAI) | Some("") => {}
            _ => {
                return Err(invalid(
                    "gateway.wireProtocol 只能是 genai 或 openai".into(),
                    "gateway.wireProtocol must be `genai` or `openai`".into(),
                ))
            }
        }
    }
    if let Some(models) = gateway.get("models") {
        let ok = models
            .as_array()
            .is_some_and(|list| list.iter().all(Value::is_string));
        if !ok {
            return Err(invalid(
                "gateway.models 必须是字符串数组".into(),
                "gateway.models must be an array of strings".into(),
            ));
        }
    }
    for name in ["defaultModel", "caCertPath"] {
        if gateway.get(name).is_some_and(|v| !v.is_string()) {
            return Err(invalid(
                format!("gateway.{name} 必须是字符串"),
                format!("gateway.{name} must be a string"),
            ));
        }
    }
    for name in ["customHeaders", "modelOptions"] {
        if gateway.get(name).is_some_and(|v| !v.is_object()) {
            return Err(invalid(
                format!("gateway.{name} 必须是对象"),
                format!("gateway.{name} must be an object"),
            ));
        }
    }
    if let Some(headers) = gateway.get("customHeaders").and_then(Value::as_object) {
        for (name, value) in headers {
            let ok = value.as_str().is_some_and(|v| !v.contains(['\n', '\r']))
                && !name.contains(['\n', '\r', ':']);
            if !ok {
                return Err(invalid(
                    format!("请求头 {name} 必须是单行字符串"),
                    format!("Header {name} must be a single-line string"),
                ));
            }
        }
    }
    Ok(())
}

/// 用 CLI 字段构建（或更新）一张第三方网关卡；`current` 里其余网关选项（请求头、模型选项、
/// CA 证书）保留。`models` 为空时保留原有模型清单。
pub fn build_gateway_settings(
    current: Option<&Value>,
    api_key: &str,
    base_url: Option<&str>,
    models: &[String],
    wire_protocol: Option<&str>,
) -> Value {
    let mut settings = current
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let obj = settings.as_object_mut().expect("object");
    let mut env = obj
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    env.insert("GEMINI_API_KEY".into(), json!(api_key.trim()));
    match base_url.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => {
            env.insert("GOOGLE_GEMINI_BASE_URL".into(), json!(url));
        }
        None => {
            env.shift_remove("GOOGLE_GEMINI_BASE_URL");
        }
    }
    obj.insert("env".into(), Value::Object(env));
    obj.entry("config").or_insert_with(|| json!({}));
    let mut gateway = obj
        .get("gateway")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(protocol) = wire_protocol.map(str::trim).filter(|p| !p.is_empty()) {
        gateway.insert("wireProtocol".into(), json!(protocol));
    }
    let models: Vec<String> = models
        .iter()
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .collect();
    if let Some(first) = models.first() {
        // Keep a previously chosen default while it is still offered.
        let default = gateway
            .get("defaultModel")
            .and_then(Value::as_str)
            .filter(|current| models.iter().any(|model| model == current))
            .unwrap_or(first)
            .to_string();
        gateway.insert("defaultModel".into(), json!(default));
        gateway.insert("models".into(), json!(models));
    }
    if gateway.is_empty() {
        obj.shift_remove("gateway");
    } else {
        obj.insert("gateway".into(), Value::Object(gateway));
    }
    settings
}

/// A card that now carries a key is a gateway card: drop an inherited `official`
/// category so it is not projected as a Google login (same rule as the TUI form).
pub fn reconcile_category(settings: &Value, category: Option<String>) -> Option<String> {
    let has_key = settings
        .pointer("/env/GEMINI_API_KEY")
        .and_then(Value::as_str)
        .is_some_and(|key| !key.trim().is_empty());
    if has_key && category.as_deref() == Some("official") {
        None
    } else {
        category
    }
}

/// Google 登录卡：清掉 Key、地址和网关选项，保留其余字段。
pub fn build_login_settings(current: Option<&Value>) -> Value {
    let mut settings = current
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let obj = settings.as_object_mut().expect("object");
    let mut env = obj
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    env.shift_remove("GEMINI_API_KEY");
    env.shift_remove("GOOGLE_GEMINI_BASE_URL");
    obj.insert("env".into(), Value::Object(env));
    obj.entry("config").or_insert_with(|| json!({}));
    obj.shift_remove("gateway");
    settings
}

/// 把 `a,b , c` 拆成模型 ID 列表。
pub fn split_model_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::project::agy::AgyProjection;

    #[test]
    fn rebuilding_models_keeps_a_default_still_offered() {
        let current = json!({"env": {}, "gateway": {"defaultModel": "b", "models": ["a", "b"]}});
        let models = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let kept = build_gateway_settings(Some(&current), "k", None, &models, None);
        assert_eq!(kept["gateway"]["defaultModel"], "b");
        let models = vec!["c".to_string(), "a".to_string()];
        let reset = build_gateway_settings(Some(&current), "k", None, &models, None);
        assert_eq!(reset["gateway"]["defaultModel"], "c");
    }

    #[test]
    fn keyed_card_drops_inherited_official_category() {
        let keyed = json!({"env": {"GEMINI_API_KEY": "k"}});
        let login = json!({"env": {}});
        let official = Some("official".to_string());
        assert_eq!(reconcile_category(&keyed, official.clone()), None);
        assert_eq!(reconcile_category(&login, official.clone()), official);
        assert_eq!(
            reconcile_category(&keyed, Some("custom".to_string())).as_deref(),
            Some("custom")
        );
    }

    #[test]
    fn gateway_doc_round_trips_through_projection() {
        let row = json!({
            "env": {"GEMINI_API_KEY": "sk-x", "GOOGLE_GEMINI_BASE_URL": "https://relay.test"},
            "config": {},
            "gateway": {
                "wireProtocol": "genai",
                "customHeaders": {"X-Org": "o"},
                "models": ["a", "b"],
                "modelOptions": {"b": {"displayName": "B", "supportsThinking": true}},
                "defaultModel": "b",
                "caCertPath": "/ca.pem"
            }
        });
        let projection = AgyProjection::of(&row, false);
        let mut doc = Value::Object(projection.top.clone());
        for (k, v) in &projection.exclusive {
            doc[k] = v.clone();
        }
        assert_eq!(settings_from_gateway_doc(&doc), Some(row));
    }

    #[test]
    fn builders_keep_unrelated_options() {
        let current = json!({
            "env": {"GEMINI_API_KEY": "old", "GOOGLE_GEMINI_BASE_URL": "https://old", "X": "1"},
            "config": {},
            "gateway": {"customHeaders": {"A": "b"}, "models": ["old"], "defaultModel": "old"}
        });
        let built = build_gateway_settings(
            Some(&current),
            " new ",
            Some("https://new/v1"),
            &split_model_list("m1, m2,,"),
            Some("openai"),
        );
        assert_eq!(built["env"]["GEMINI_API_KEY"], "new");
        assert_eq!(built["env"]["X"], "1");
        assert_eq!(built["gateway"]["customHeaders"]["A"], "b");
        assert_eq!(built["gateway"]["models"], json!(["m1", "m2"]));
        assert_eq!(built["gateway"]["defaultModel"], "m1");
        assert_eq!(built["gateway"]["wireProtocol"], "openai");
        assert!(validate_settings(&built, false).is_ok());

        let kept = build_gateway_settings(Some(&current), "k", None, &[], None);
        assert_eq!(kept["gateway"]["models"], json!(["old"]));
        assert!(kept["env"].get("GOOGLE_GEMINI_BASE_URL").is_none());

        let login = build_login_settings(Some(&current));
        assert!(login.get("gateway").is_none());
        assert_eq!(login["env"], json!({"X": "1"}));
        assert!(AgyProjection::of(&login, false).is_login());
    }

    #[test]
    fn disabled_or_keyless_gateway_reads_as_none() {
        assert!(settings_from_gateway_doc(&json!({})).is_none());
        assert!(settings_from_gateway_doc(
            &json!({"gateway": {"enabled": false, "apiKey": "k", "url": "https://x"}})
        )
        .is_none());
        assert!(
            settings_from_gateway_doc(&json!({"gateway": {"enabled": true, "apiKey": ""}}))
                .is_none()
        );
    }

    #[test]
    fn validate_rejects_bad_rows() {
        assert!(validate_settings(&json!([]), true).is_err());
        assert!(validate_settings(&json!({}), true).is_ok());
        assert!(validate_settings(&json!({"env": {}}), false).is_ok());
        assert!(validate_settings(
            &json!({"env": {"GOOGLE_GEMINI_BASE_URL": "https://x"}}),
            false
        )
        .is_err());
        assert!(validate_settings(&json!({"env": {"GEMINI_API_KEY": "a\nb"}}), false).is_err());
        assert!(validate_settings(
            &json!({"env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "ftp://x"}}),
            false
        )
        .is_err());
        assert!(validate_settings(
            &json!({"env": {"GEMINI_API_KEY": "k"}, "gateway": {"wireProtocol": "grpc"}}),
            false
        )
        .is_err());
        assert!(validate_settings(
            &json!({"env": {"GEMINI_API_KEY": "k"}, "gateway": {"models": [1]}}),
            false
        )
        .is_err());
        assert!(validate_settings(
            &json!({"env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://x"},
                    "gateway": {"wireProtocol": "openai", "models": ["m"], "customHeaders": {"A": "b"}}}),
            false
        )
        .is_ok());
    }
}
