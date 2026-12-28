use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use companion_core::{
    MAX_MODEL_DISPLAY_NAME_LEN, SandBaseModelPriceRecord, validate_sandbase_model_id,
};
use http::header::{self, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::classify::{CodingFilterReason, classify_coding_fitness};
use super::key_info::DEFAULT_SANDBASE_METADATA_TIMEOUT;
use super::provider::SandBaseAuthSource;
use crate::ProviderError;
use crate::chat_completions::{read_bounded_body_strict, sanitize_chat_reqwest_error};
use crate::http_client::{
    PRECOMMIT_CONNECT_RETRY_DELAY, RotatingHttpClient, current_epoch_ms, send_with_connect_retry,
};

/// Default TTL for the in-memory SandBase `/api/v1/models` catalog cache (15 minutes).
pub const DEFAULT_SANDBASE_CATALOG_TTL: Duration = Duration::from_secs(15 * 60);
/// Maximum streaming response body accepted from `GET <base_url>/models` (16 MiB).
pub const MAX_SANDBASE_MODELS_BODY_BYTES: usize = 16 * 1024 * 1024;

const MAX_REASONABLE_TOKEN_LIMIT: u64 = 100_000_000;

/// Per-token / per-request USD pricing parsed from SandBase `/api/v1/models`.
///
/// Dynamic or unknown rates (including SandBase's `"-1"` sentinel on `sandbase/auto`) are
/// stored as `None` (never `0.0`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SandBaseModelPricing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cache_read: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cache_write: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<f64>,
}

fn default_true() -> bool {
    true
}

/// Sanitized model metadata returned by SandBase `GET /api/v1/models`, enriched with
/// deterministic Policy 3 coding-fitness tags and active `/api/v1/endpoints/zdr` availability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SandBaseModelInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    pub pricing: SandBaseModelPricing,
    pub supports_reasoning: bool,
    pub supports_vision: bool,
    pub supports_tools: bool,
    pub supports_structured_outputs: bool,
    #[serde(default = "default_true")]
    pub coding_ready: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coding_filter_reasons: Vec<CodingFilterReason>,
    #[serde(default)]
    pub zdr_supported: bool,
    #[serde(default)]
    pub zdr_strict: bool,
}

/// Snapshot returned by [`SandBaseCatalogCache`] carrying all valid-ID models together with
/// `/endpoints/zdr` fetch provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct SandBaseCatalogSnapshot {
    pub models: Vec<SandBaseModelInfo>,
    pub zdr_fetched: bool,
    pub zdr_error: Option<String>,
}

impl SandBaseModelInfo {
    /// Converts this live catalog entry into the pure SQLite-free record persisted in
    /// `sandbase-quota.db`.
    pub fn to_price_record(&self, updated_at_ms: u64) -> SandBaseModelPriceRecord {
        SandBaseModelPriceRecord {
            model_id: self.id.clone(),
            display_name: self.name.clone(),
            context_length: self.context_length,
            max_output_tokens: self.max_output_tokens,
            prompt_usd_per_token: self.pricing.prompt,
            completion_usd_per_token: self.pricing.completion,
            cache_read_usd_per_token: self.pricing.input_cache_read,
            cache_write_usd_per_token: self.pricing.input_cache_write,
            request_usd: self.pricing.request,
            image_usd: self.pricing.image,
            supports_reasoning: self.supports_reasoning,
            supports_vision: self.supports_vision,
            supports_tools: self.supports_tools,
            updated_at_ms,
        }
    }
}

/// Pure non-SQLite callback invoked after a successful `/api/v1/models` catalog refresh.
pub trait SandBaseCatalogPriceObserver: Send + Sync {
    fn on_catalog_prices(&self, prices: Vec<SandBaseModelPriceRecord>);
}

/// Parses an SandBase USD rate from a JSON string (e.g. `"0.000003"`) or number.
///
/// Rejects `NaN`, infinite values, and negative values (`< 0.0`, such as SandBase's `"-1"`
/// dynamic/auto-router pricing sentinel) by returning `None` rather than `0.0`.
pub fn parse_non_negative_usd_rate(val: Option<&Value>) -> Option<f64> {
    let raw = match val? {
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    if raw.is_finite() && raw >= 0.0 {
        Some(raw)
    } else {
        None
    }
}

fn sanitize_model_name(raw: Option<&str>, fallback_id: &str) -> String {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback_id.to_string();
    };
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_MODEL_DISPLAY_NAME_LEN)
        .collect();
    if cleaned.trim().is_empty() {
        fallback_id.to_string()
    } else {
        cleaned
    }
}

fn bounded_token_limit(val: Option<&Value>) -> Option<u64> {
    val.and_then(Value::as_u64)
        .filter(|&n| n > 0 && n <= MAX_REASONABLE_TOKEN_LIMIT)
}

/// Defensively parses SandBase `GET /api/v1/models` JSON (`{ "data": [...] }`), skipping
/// malformed entries instead of failing the entire catalog.
pub fn parse_sandbase_models_response(
    body: &[u8],
) -> Result<Vec<SandBaseModelInfo>, ProviderError> {
    let parsed: Value = serde_json::from_slice(body).map_err(|_| {
        ProviderError::Upstream("SandBase /models response contained invalid JSON".to_string())
    })?;
    let items = parsed
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ProviderError::Upstream("SandBase /models response missing 'data' array".to_string())
        })?;

    let mut seen = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());

    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if validate_sandbase_model_id(id).is_err() || !seen.insert(id.to_string()) {
            continue;
        }

        let name = sanitize_model_name(obj.get("name").and_then(Value::as_str), id);
        let context_length = bounded_token_limit(obj.get("context_length"));
        let max_output_tokens = bounded_token_limit(
            obj.get("top_provider")
                .and_then(|tp| tp.get("max_completion_tokens")),
        );

        let pricing_obj = obj.get("pricing").and_then(Value::as_object);
        let pricing = SandBaseModelPricing {
            prompt: parse_non_negative_usd_rate(pricing_obj.and_then(|p| p.get("prompt"))),
            completion: parse_non_negative_usd_rate(pricing_obj.and_then(|p| p.get("completion"))),
            input_cache_read: parse_non_negative_usd_rate(
                pricing_obj.and_then(|p| p.get("input_cache_read")),
            ),
            input_cache_write: parse_non_negative_usd_rate(
                pricing_obj.and_then(|p| p.get("input_cache_write")),
            ),
            request: parse_non_negative_usd_rate(pricing_obj.and_then(|p| p.get("request"))),
            image: parse_non_negative_usd_rate(pricing_obj.and_then(|p| p.get("image"))),
        };

        let params = obj.get("supported_parameters").and_then(Value::as_array);
        let has_param = |needle: &str| {
            params.is_some_and(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .any(|p| p.eq_ignore_ascii_case(needle))
            })
        };
        let supports_reasoning = has_param("reasoning") || has_param("include_reasoning");
        let supports_tools = has_param("tools");
        let supports_structured_outputs =
            has_param("structured_outputs") || has_param("response_format");

        let arch = obj.get("architecture");
        let input_modalities: Option<Vec<&str>> = arch
            .and_then(|a| a.get("input_modalities"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect());
        let output_modalities: Option<Vec<&str>> = arch
            .and_then(|a| a.get("output_modalities"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect());

        let supports_vision = input_modalities
            .as_deref()
            .is_some_and(|arr| arr.iter().any(|m| m.eq_ignore_ascii_case("image")));

        let coding_filter_reasons = classify_coding_fitness(
            id,
            input_modalities.as_deref(),
            output_modalities.as_deref(),
            supports_tools,
            context_length,
            max_output_tokens,
            &pricing,
        );
        let coding_ready = coding_filter_reasons.is_empty();

        out.push(SandBaseModelInfo {
            id: id.to_string(),
            name,
            context_length,
            max_output_tokens,
            pricing,
            supports_reasoning,
            supports_vision,
            supports_tools,
            supports_structured_outputs,
            coding_ready,
            coding_filter_reasons,
            zdr_supported: false,
            zdr_strict: false,
        });
    }

    Ok(out)
}

#[derive(Debug, Clone)]
struct CachedCatalog {
    models: Vec<SandBaseModelInfo>,
    zdr_fetched: bool,
    zdr_error: Option<String>,
    fetched_at_ms: u64,
}

fn is_epoch_fresh(fetched_at_ms: u64, now_ms: u64, ttl: Duration) -> bool {
    let ttl_ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
    now_ms >= fetched_at_ms && (now_ms - fetched_at_ms) < ttl_ms
}

impl CachedCatalog {
    fn to_snapshot(&self) -> SandBaseCatalogSnapshot {
        SandBaseCatalogSnapshot {
            models: self.models.clone(),
            zdr_fetched: self.zdr_fetched,
            zdr_error: self.zdr_error.clone(),
        }
    }
}

/// In-memory TTL cache for SandBase `GET <base_url>/models?type=llm` with stale-while-error
/// fallback, `16 MiB` streaming body caps, and optional [`SandBaseCatalogPriceObserver`] callback.
#[derive(Clone)]
pub struct SandBaseCatalogCache {
    client: RotatingHttpClient,
    models_url: Url,
    auth: SandBaseAuthSource,
    ttl: Duration,
    timeout: Duration,
    price_observer: Option<Arc<dyn SandBaseCatalogPriceObserver>>,
    cache: Arc<RwLock<Option<CachedCatalog>>>,
    #[cfg(test)]
    connect_retry_delay: Duration,
}

impl SandBaseCatalogCache {
    pub(crate) fn new(
        client: RotatingHttpClient,
        models_url: Url,
        auth: SandBaseAuthSource,
        timeout: Duration,
        price_observer: Option<Arc<dyn SandBaseCatalogPriceObserver>>,
    ) -> Self {
        Self {
            client,
            models_url,
            auth,
            ttl: DEFAULT_SANDBASE_CATALOG_TTL,
            timeout: timeout.min(DEFAULT_SANDBASE_METADATA_TIMEOUT),
            price_observer,
            cache: Arc::new(RwLock::new(None)),
            #[cfg(test)]
            connect_retry_delay: PRECOMMIT_CONNECT_RETRY_DELAY,
        }
    }

    pub(crate) fn set_auth(&mut self, auth: SandBaseAuthSource) {
        self.auth = auth;
    }

    /// Overrides the catalog cache TTL (defaults to 15 minutes).
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// Attaches a pure SQLite-free price observer invoked after successful refreshes.
    pub fn with_price_observer(
        mut self,
        observer: Arc<dyn SandBaseCatalogPriceObserver>,
    ) -> Self {
        self.price_observer = Some(observer);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_connect_retry_delay(mut self, delay: Duration) -> Self {
        self.connect_retry_delay = delay;
        self
    }

    fn connect_retry_delay(&self) -> Duration {
        #[cfg(test)]
        {
            self.connect_retry_delay
        }
        #[cfg(not(test))]
        {
            PRECOMMIT_CONNECT_RETRY_DELAY
        }
    }

    /// Returns the cached catalog snapshot without triggering a network request.
    pub fn cached_snapshot(&self) -> Option<SandBaseCatalogSnapshot> {
        let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(CachedCatalog::to_snapshot)
    }

    /// Returns cached catalog models without triggering a network request.
    pub fn cached_models(&self) -> Option<Vec<SandBaseModelInfo>> {
        self.cached_snapshot().map(|snap| snap.models)
    }

    /// Returns the Unix epoch timestamp in seconds of the cached catalog snapshot, if any.
    pub fn cached_observed_at_utc(&self) -> Option<u64> {
        let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|entry| entry.fetched_at_ms / 1_000)
    }

    /// Returns the Unix epoch timestamp in milliseconds of the cached catalog snapshot, if any.
    pub fn cached_fetched_at_ms(&self) -> Option<u64> {
        let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|entry| entry.fetched_at_ms)
    }

    /// Returns `true` when a cached catalog snapshot exists and is fresh under `self.ttl`.
    pub fn is_fresh(&self) -> bool {
        self.is_fresh_at(current_epoch_ms())
    }

    pub(crate) fn is_fresh_at(&self, now_ms: u64) -> bool {
        let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .is_some_and(|entry| is_epoch_fresh(entry.fetched_at_ms, now_ms, self.ttl))
    }

    /// Returns a cached snapshot when fresh (`< ttl`), otherwise refreshes from
    /// `GET <base_url>/models` (plus parallel best-effort `GET <base_url>/endpoints/zdr`) with
    /// stale-while-error fallback if an older snapshot is already cached.
    pub async fn get_or_refresh_snapshot(
        &self,
    ) -> Result<SandBaseCatalogSnapshot, ProviderError> {
        let now_ms = current_epoch_ms();
        let stale_fallback = {
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(ref entry) = *guard {
                if is_epoch_fresh(entry.fetched_at_ms, now_ms, self.ttl) {
                    return Ok(entry.to_snapshot());
                }
                Some(entry.to_snapshot())
            } else {
                None
            }
        };

        match self.fetch_and_store().await {
            Ok(snapshot) => Ok(snapshot),
            Err(err) => {
                if let Some(stale) = stale_fallback {
                    tracing::warn!(
                        error = %err,
                        stale_count = stale.models.len(),
                        "SandBase /models refresh failed; serving stale cached catalog"
                    );
                    Ok(stale)
                } else {
                    Err(err)
                }
            }
        }
    }

    /// Returns cached models when fresh (`< ttl`), otherwise refreshes from `GET <base_url>/models`
    /// with stale-while-error fallback if an older snapshot is already cached.
    pub async fn get_or_refresh(&self) -> Result<Vec<SandBaseModelInfo>, ProviderError> {
        self.get_or_refresh_snapshot().await.map(|snap| snap.models)
    }

    /// Forces a live fetch from `GET <base_url>/models` (plus parallel best-effort
    /// `GET <base_url>/endpoints/zdr`), updating the cache and invoking any attached
    /// [`SandBaseCatalogPriceObserver`].
    pub async fn force_refresh_snapshot(&self) -> Result<SandBaseCatalogSnapshot, ProviderError> {
        self.fetch_and_store().await
    }

    /// Forces a live fetch from `GET <base_url>/models`, updating the cache and invoking any
    /// attached [`SandBaseCatalogPriceObserver`].
    pub async fn force_refresh(&self) -> Result<Vec<SandBaseModelInfo>, ProviderError> {
        self.force_refresh_snapshot().await.map(|snap| snap.models)
    }

    /// Returns cached/refreshed SandBase models filtered by an optional case-insensitive
    /// substring matching `id` or `name`.
    pub async fn list_models(
        &self,
        filter: Option<&str>,
    ) -> Result<Vec<SandBaseModelInfo>, ProviderError> {
        let models = self.get_or_refresh().await?;
        Ok(filter_sandbase_models(&models, filter))
    }

    async fn fetch_models_raw(
        &self,
        auth_header: Option<HeaderValue>,
        wake_epoch: u64,
    ) -> Result<Vec<SandBaseModelInfo>, ProviderError> {
        let response = send_with_connect_retry(
            || {
                let mut builder = self
                    .client
                    .client()
                    .get(self.models_url.clone())
                    .timeout(self.timeout)
                    .header(header::ACCEPT, "application/json");
                if let Some(ref auth) = auth_header {
                    builder = builder.header(header::AUTHORIZATION, auth.clone());
                }
                builder
            },
            "sandbase",
            "models-catalog",
            wake_epoch,
            self.connect_retry_delay(),
            self.timeout,
        )
        .await
        .map_err(|err| sanitize_chat_reqwest_error(err.error, "SandBase"))?;

        if !response.status().is_success() {
            let code = response.status().as_u16();
            return Err(ProviderError::Upstream(format!(
                "SandBase model discovery failed with HTTP {code}"
            )));
        }

        let body = read_bounded_body_strict(
            response,
            MAX_SANDBASE_MODELS_BODY_BYTES,
            "SandBase",
            "/models response",
        )
        .await?;

        parse_sandbase_models_response(&body)
    }

    async fn fetch_and_store(&self) -> Result<SandBaseCatalogSnapshot, ProviderError> {
        let auth_header: Option<HeaderValue> = match self.auth.resolve_bearer_secret() {
            Ok(secret) => {
                let mut hv = HeaderValue::from_str(&format!("Bearer {}", secret.expose()))
                    .map_err(|_| {
                        ProviderError::InvalidConfig(
                            "SandBase API key contains invalid header chars".to_string(),
                        )
                    })?;
                hv.set_sensitive(true);
                Some(hv)
            }
            Err(ProviderError::NotAuthenticated(_)) => None,
            Err(err) => return Err(err),
        };

        let wake_epoch = self.client.wake_detector().check_and_advance();
        let models = self.fetch_models_raw(auth_header, wake_epoch).await?;
        let now_ms = current_epoch_ms();

        let snapshot = {
            let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
            let entry = CachedCatalog {
                models,
                zdr_fetched: false,
                zdr_error: None,
                fetched_at_ms: now_ms,
            };
            let snap = entry.to_snapshot();
            *guard = Some(entry);
            snap
        };

        // Always publish ALL valid-ID models unconditionally (never filtered by coding_ready/ZDR).
        if let Some(ref observer) = self.price_observer {
            let records: Vec<SandBaseModelPriceRecord> = snapshot
                .models
                .iter()
                .map(|m| m.to_price_record(now_ms))
                .collect();
            observer.on_catalog_prices(records);
        }

        Ok(snapshot)
    }
}

/// Filters a slice of [`SandBaseModelInfo`] by an optional case-insensitive substring against
/// `id` or `name`.
pub fn filter_sandbase_models(
    models: &[SandBaseModelInfo],
    filter: Option<&str>,
) -> Vec<SandBaseModelInfo> {
    let Some(needle) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return models.to_vec();
    };
    let needle_lower = needle.to_ascii_lowercase();
    models
        .iter()
        .filter(|m| {
            m.id.to_ascii_lowercase().contains(&needle_lower)
                || m.name.to_ascii_lowercase().contains(&needle_lower)
        })
        .cloned()
        .collect()
}
