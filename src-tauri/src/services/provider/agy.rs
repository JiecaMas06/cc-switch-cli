//! Antigravity（`agy`）供应商：切换式写入 `~/.gemini/config/config.json` 的网关块。
//!
//! 从不启动 `agy` 进程，只读写配置文件。
use super::*;
use crate::live::project::agy::{direct_patch, AgyProjection};

impl ProviderService {
    /// 官方登录卡：分类为 official，或者行里没有 Key（网关和 Google 登录互斥）。
    pub(crate) fn is_official_agy(provider: &Provider) -> bool {
        provider.category.as_deref() == Some("official")
            || AgyProjection::of(&provider.settings_config, false).is_login()
    }

    pub(super) fn validate_agy_provider(provider: &Provider) -> Result<(), AppError> {
        let official = provider.category.as_deref() == Some("official");
        crate::agy_config::validate_settings(&provider.settings_config, official)
    }

    pub(super) fn prepare_switch_agy(
        config: &mut MultiAppConfig,
        provider_id: &str,
    ) -> Result<Provider, AppError> {
        let provider = config
            .get_manager(&AppType::Agy)
            .ok_or_else(|| Self::app_not_found(&AppType::Agy))?
            .providers
            .get(provider_id)
            .cloned()
            .ok_or_else(|| {
                AppError::localized(
                    "provider.not_found",
                    format!("供应商不存在: {provider_id}"),
                    format!("Provider not found: {provider_id}"),
                )
            })?;
        Self::validate_agy_provider(&provider)?;

        if let Some(manager) = config.get_manager_mut(&AppType::Agy) {
            manager.current = provider_id.to_string();
        }
        Ok(provider)
    }

    pub(super) fn prepare_agy_live_write(
        provider: &Provider,
        previous_provider: Option<&Provider>,
        force_sync: bool,
    ) -> Result<PreparedLiveWrite, AppError> {
        if !force_sync && !crate::sync_policy::should_sync_live(&AppType::Agy) {
            return Ok(PreparedLiveWrite::Noop);
        }
        Self::validate_agy_provider(provider)?;
        let target = AgyProjection::of(&provider.settings_config, Self::is_official_agy(provider));
        let previous = previous_provider.map(|previous| {
            AgyProjection::of(&previous.settings_config, Self::is_official_agy(previous))
        });
        Ok(PreparedLiveWrite::Agy {
            patch: direct_patch(previous.as_ref(), &target),
        })
    }

    /// 首次接管时把 live 读成一张供应商卡：开着网关是第三方卡，否则是官方登录卡。
    /// Antigravity 没在本机初始化过时报错（不建卡、不写文件）。
    pub(super) fn read_agy_import_settings() -> Result<(Value, &'static str), AppError> {
        if !crate::agy_config::is_initialized() {
            return Err(Self::agy_missing_error());
        }
        Ok(match crate::agy_config::read_live_settings()? {
            Some(settings) => (settings, "custom"),
            None => (json!({ "env": {}, "config": {} }), "official"),
        })
    }

    pub(super) fn read_agy_live_settings() -> Result<Value, AppError> {
        if !crate::agy_config::is_initialized() {
            return Err(Self::agy_missing_error());
        }
        Ok(crate::agy_config::read_live_settings()?
            .unwrap_or_else(|| json!({ "env": {}, "config": {} })))
    }

    fn agy_missing_error() -> AppError {
        AppError::localized(
            "agy.config.missing",
            "Antigravity 配置目录不存在（~/.gemini/antigravity-cli 或 ~/.gemini/config）",
            "Antigravity configuration directory is missing (~/.gemini/antigravity-cli or ~/.gemini/config)",
        )
    }
}
