//! Antigravity 的直连投影：供应商行 → `~/.gemini/config/config.json` 的关键字段和独有字段。
//!
//! 移植自上游 cc-switch（`live/project/agy.rs`），只保留直连部分；本地路由、推理强度变体
//! 与模型聚合不在 CLI 范围内。
//!
//! 第三方卡投影成 Enterprise Gateway：`gateway` 写地址、Key、协议和请求头，`models` 写这张卡
//! 限定的模型（没填就不写，agy 会向网关的 `/v1beta/models` 或 `/v1/models` 自己取列表）。
//! 官方登录卡什么都不投影：网关和 Google 登录互斥，清掉网关块，agy 就回到自己的登录。
//!
//! 行的形状与上游一致（`env.GEMINI_API_KEY`、`env.GOOGLE_GEMINI_BASE_URL`），桌面版同步过来
//! 的行可以直接使用；网关独有的选项放在行的 `gateway` 对象里：
//!
//! ```json
//! { "env": { "GEMINI_API_KEY": "…", "GOOGLE_GEMINI_BASE_URL": "https://relay.example" },
//!   "gateway": { "wireProtocol": "genai", "models": ["gemini-3.8-flash"],
//!                "defaultModel": "gemini-3.8-flash",
//!                "modelOptions": { "gemini-3.8-flash": { "displayName": "Flash",
//!                    "maxTokens": 1048576, "maxOutputTokens": 65536,
//!                    "supportsThinking": true } },
//!                "customHeaders": {}, "caCertPath": "" } }
//! ```

use serde_json::{json, Map, Value};

use crate::live::floor;
use crate::live::patch::json::{ClearScope, JsonPatch};
use crate::live::patch::KeyPath;

/// 没填地址的 Key 卡走 Google 自己的 Gemini API。
pub const GOOGLE_GEMINI_API_URL: &str = "https://generativelanguage.googleapis.com";

/// 网关协议：`genai`（Gemini 原生，agy 的默认）或 `openai`（Chat Completions）。
pub const WIRE_GENAI: &str = "genai";
pub const WIRE_OPENAI: &str = "openai";

/// agy 在网关模式下一律发 `Authorization: Bearer`；只认 `x-goog-api-key` 的 Gemini 中转
/// （包括 Google 自己的 API）靠这个头兜底。
pub const GOOG_API_KEY_HEADER: &str = "x-goog-api-key";

/// 一个供应商在 `config.json` 里拥有的键。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgyProjection {
    /// 顶层关键字段（`gateway`、`models`）。官方登录卡为空。
    pub top: Map<String, Value>,
    /// 顶层独有字段（`caCertPath`）。
    pub exclusive: Map<String, Value>,
}

impl AgyProjection {
    /// 从供应商行取出网关设置。`official` 为真（官方登录卡）或者没有 Key 时投影为空。
    pub fn of(settings: &Value, official: bool) -> Self {
        let env = settings.get("env");
        let Some(key) = env_text(env, "GEMINI_API_KEY").filter(|_| !official) else {
            return Self::default();
        };
        let options = settings.get("gateway").and_then(Value::as_object);
        let protocol = wire_protocol(options);
        let url = gateway_url(
            env_text(env, "GOOGLE_GEMINI_BASE_URL")
                .as_deref()
                .unwrap_or(GOOGLE_GEMINI_API_URL),
        );

        let mut gateway = Map::new();
        gateway.insert("enabled".into(), json!(true));
        gateway.insert("url".into(), json!(url));
        gateway.insert("apiKey".into(), json!(key));
        gateway.insert("wireProtocol".into(), json!(protocol));
        let headers = custom_headers(options, protocol, &key);
        if !headers.is_empty() {
            gateway.insert("customHeaders".into(), Value::Object(headers));
        }

        let mut top = Map::new();
        top.insert("gateway".into(), Value::Object(gateway));
        if let Some(models) = models_block(options) {
            top.insert("models".into(), models);
        }

        let mut exclusive = Map::new();
        if let Some(path) = option_text(options, "caCertPath") {
            exclusive.insert("caCertPath".into(), json!(path));
        }
        Self { top, exclusive }
    }

    /// 官方登录：不写网关。
    pub fn is_login(&self) -> bool {
        self.top.is_empty()
    }

    fn set_entries(&self) -> Vec<(KeyPath, Value)> {
        self.top
            .iter()
            .chain(&self.exclusive)
            .map(|(key, value)| (KeyPath::new(&[key]), value.clone()))
            .collect()
    }
}

/// 直连切换的补丁：清掉 live 里的关键字段、写目标的，再删掉 `prev`（live 现在对应的那家）
/// 带进来、值没被改过的独有字段。
pub fn direct_patch(prev: Option<&AgyProjection>, target: &AgyProjection) -> JsonPatch {
    let outgoing = prev
        .into_iter()
        .flat_map(|prev| &prev.exclusive)
        .filter(|(key, _)| floor::AGY_EXCLUSIVE_TOP.contains(&key.as_str()))
        .map(|(key, value)| (KeyPath::new(&[key]), vec![value.clone()]));
    JsonPatch {
        clear: vec![ClearScope {
            parent: KeyPath::root(),
            is_floor: floor::agy_floor_top,
        }],
        set: target.set_entries(),
        remove_if: outgoing.collect(),
        ..JsonPatch::default()
    }
}

fn env_text(env: Option<&Value>, key: &str) -> Option<String> {
    trimmed(env?.get(key)?)
}

fn option_text(options: Option<&Map<String, Value>>, key: &str) -> Option<String> {
    trimmed(options?.get(key)?)
}

fn trimmed(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn wire_protocol(options: Option<&Map<String, Value>>) -> &'static str {
    match option_text(options, "wireProtocol").as_deref() {
        Some(WIRE_OPENAI) => WIRE_OPENAI,
        _ => WIRE_GENAI,
    }
}

/// 行里配的网关协议（没配是 genai）。
pub fn row_wire_protocol(settings: &Value) -> &'static str {
    wire_protocol(settings.get("gateway").and_then(Value::as_object))
}

/// agy 自己在地址后面拼 `/v1/chat/completions` 或 `/v1beta/models/...`：用户照中转文档
/// 填了带版本的地址时去掉版本段，否则会拼成 `/v1/v1/...`。
pub fn gateway_url(raw: &str) -> String {
    let mut url = raw.trim().trim_end_matches('/').to_string();
    for suffix in ["/v1beta", "/v1"] {
        if let Some(stripped) = url.strip_suffix(suffix) {
            url = stripped.trim_end_matches('/').to_string();
            break;
        }
    }
    url
}

fn custom_headers(
    options: Option<&Map<String, Value>>,
    protocol: &str,
    key: &str,
) -> Map<String, Value> {
    let mut headers: Map<String, Value> = user_headers(options)
        .into_iter()
        .map(|(name, value)| (name, json!(value)))
        .collect();
    let has_goog_key = headers
        .keys()
        .any(|name| name.eq_ignore_ascii_case(GOOG_API_KEY_HEADER));
    if protocol == WIRE_GENAI && !has_goog_key {
        headers.insert(GOOG_API_KEY_HEADER.into(), json!(key));
    }
    headers
}

fn user_headers(options: Option<&Map<String, Value>>) -> Vec<(String, String)> {
    options
        .and_then(|options| options.get("customHeaders"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| {
            let name = name.trim();
            let value = trimmed(value)?;
            (!name.is_empty()).then(|| (name.to_string(), value))
        })
        .collect()
}

/// 行里限定的模型 ID（去重、去空白，保持顺序）。
pub fn row_models(settings: &Value) -> Vec<String> {
    model_ids(settings.get("gateway").and_then(Value::as_object))
}

fn model_ids(options: Option<&Map<String, Value>>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in options
        .and_then(|options| options.get("models"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(trimmed)
    {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn models_block(options: Option<&Map<String, Value>>) -> Option<Value> {
    let ids = model_ids(options);
    let first = ids.first()?.clone();
    let default = option_text(options, "defaultModel")
        .filter(|id| ids.contains(id))
        .unwrap_or(first);
    let per_model = options.and_then(|options| options.get("modelOptions"));
    let openai = wire_protocol(options) == WIRE_OPENAI;
    let list: Vec<Value> = ids
        .iter()
        .map(|id| model_entry(id, per_model.and_then(|all| all.get(id)), !openai))
        .collect();
    Some(json!({ "defaultModelId": default, "list": list }))
}

/// 一个 `models.list[]` 条目。字段名照抄 agy：
/// - `displayName`：选择器里显示的名字。
/// - `maxTokens` / `maxOutputTokens`：上下文总长和输出上限；只写输出上限 agy 会报错，
///   所以没有上下文时不写输出上限。
/// - `supportsThinking`：给自定义模型开放思考强度。
/// - `supportsImages`：只有 genai 协议真把图片发给上游，openai 协议下不写。
fn model_entry(id: &str, options: Option<&Value>, images: bool) -> Value {
    let mut entry = Map::new();
    entry.insert("modelId".into(), json!(id));
    let options = options.and_then(Value::as_object);
    if let Some(name) = option_text(options, "displayName") {
        entry.insert("displayName".into(), json!(name));
    }
    let positive = |key: &str| {
        options
            .and_then(|options| options.get(key))
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
    };
    if let Some(context) = positive("maxTokens") {
        entry.insert("maxTokens".into(), json!(context));
        if let Some(output) = positive("maxOutputTokens") {
            entry.insert("maxOutputTokens".into(), json!(output));
        }
    }
    let flag = |key: &str| {
        options
            .and_then(|options| options.get(key))
            .and_then(Value::as_bool)
            == Some(true)
    };
    if flag("supportsThinking") {
        entry.insert("supportsThinking".into(), json!(true));
    }
    if images && flag("supportsImages") {
        entry.insert("supportsImages".into(), json!(true));
    }
    Value::Object(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn apply(patch: &JsonPatch, doc: Value) -> Value {
        let mut doc = doc;
        patch.apply_to(Path::new("config.json"), &mut doc).unwrap();
        doc
    }

    fn relay(gateway: Value) -> Value {
        json!({
            "env": {"GEMINI_API_KEY": "sk-test", "GOOGLE_GEMINI_BASE_URL": "https://relay.test/v1beta/"},
            "config": {},
            "gateway": gateway,
        })
    }

    #[test]
    fn relay_projects_genai_gateway_with_goog_key_header_and_strips_version() {
        let projection = AgyProjection::of(&relay(json!({})), false);
        assert_eq!(
            projection.top["gateway"],
            json!({
                "enabled": true,
                "url": "https://relay.test",
                "apiKey": "sk-test",
                "wireProtocol": "genai",
                "customHeaders": {"x-goog-api-key": "sk-test"},
            })
        );
        assert!(!projection.top.contains_key("models"));
        assert!(projection.exclusive.is_empty());
    }

    #[test]
    fn openai_protocol_skips_goog_header_and_images_flag() {
        let projection = AgyProjection::of(
            &relay(json!({
                "wireProtocol": "openai",
                "models": ["m1", " m1 ", "m2"],
                "defaultModel": "m2",
                "modelOptions": {"m1": {"supportsImages": true, "maxOutputTokens": 10}},
            })),
            false,
        );
        let gateway = &projection.top["gateway"];
        assert_eq!(gateway["wireProtocol"], "openai");
        assert!(gateway.get("customHeaders").is_none());
        assert_eq!(
            projection.top["models"],
            json!({"defaultModelId": "m2", "list": [{"modelId": "m1"}, {"modelId": "m2"}]})
        );
    }

    #[test]
    fn models_block_matches_admin_settings_shape() {
        let projection = AgyProjection::of(
            &relay(json!({
                "models": ["gemini-4-neon-low", "gemini-4-neon-high"],
                "defaultModel": "missing",
                "modelOptions": {"gemini-4-neon-high": {
                    "displayName": "Neon High", "maxTokens": 1000, "maxOutputTokens": 100,
                    "supportsThinking": true, "supportsImages": true
                }},
            })),
            false,
        );
        assert_eq!(
            projection.top["models"],
            json!({
                "defaultModelId": "gemini-4-neon-low",
                "list": [
                    {"modelId": "gemini-4-neon-low"},
                    {"modelId": "gemini-4-neon-high", "displayName": "Neon High",
                     "maxTokens": 1000, "maxOutputTokens": 100,
                     "supportsThinking": true, "supportsImages": true}
                ]
            })
        );
    }

    #[test]
    fn official_or_keyless_rows_project_nothing() {
        assert!(AgyProjection::of(&relay(json!({})), true).is_login());
        assert!(AgyProjection::of(&json!({"env": {}}), false).is_login());
        assert!(AgyProjection::of(&json!({"env": {"GEMINI_API_KEY": "  "}}), false).is_login());
    }

    #[test]
    fn keyed_row_without_url_uses_google_api() {
        let projection = AgyProjection::of(&json!({"env": {"GEMINI_API_KEY": "k"}}), false);
        assert_eq!(projection.top["gateway"]["url"], GOOGLE_GEMINI_API_URL);
    }

    #[test]
    fn direct_patch_preserves_user_keys_and_clears_floor() {
        let live = json!({
            "plugins": {"swarm": {"enabled": true}},
            "gateway": {"enabled": true, "url": "https://old", "apiKey": "old"},
            "models": {"defaultModelId": "old", "list": [{"modelId": "old"}]},
            "userSettings": {"themeMode": "dark"},
        });
        let target = AgyProjection::of(&relay(json!({})), false);
        let out = apply(&direct_patch(None, &target), live.clone());
        assert_eq!(out["plugins"], live["plugins"]);
        assert_eq!(out["userSettings"], live["userSettings"]);
        assert_eq!(out["gateway"]["apiKey"], "sk-test");
        assert!(out.get("models").is_none());

        let login = apply(&direct_patch(Some(&target), &AgyProjection::default()), out);
        assert!(login.get("gateway").is_none());
        assert_eq!(login["plugins"], live["plugins"]);
    }

    #[test]
    fn exclusive_ca_cert_is_removed_only_when_unchanged() {
        let prev = AgyProjection::of(&relay(json!({"caCertPath": "/ca.pem"})), false);
        let out = apply(
            &direct_patch(Some(&prev), &AgyProjection::default()),
            json!({"caCertPath": "/ca.pem"}),
        );
        assert!(out.get("caCertPath").is_none());
        let kept = apply(
            &direct_patch(Some(&prev), &AgyProjection::default()),
            json!({"caCertPath": "/user.pem"}),
        );
        assert_eq!(kept["caCertPath"], "/user.pem");
    }
}
