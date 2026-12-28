use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::{ModelPreset, compute_compaction_window};
use crate::config::CoreError;

pub const MAX_SANDBASE_MODEL_LEN: usize = 160;
/// Exact worst-case encoded slug length is `4 ("sb--") + 160 + 1 ("/" -> "~s") + 78 (max colons -> "~c") + 9 ("~eminimal") = 252 <= 256`.
pub const MAX_SANDBASE_SLUG_LEN: usize = 256;
pub const MAX_SANDBASE_ENABLED_MODELS: usize = 64;
pub const SANDBASE_PROXY_SLUG_PREFIX: &str = "sb--";
pub const SANDBASE_BACKEND_LABEL: &str = "SandBase";
pub const SANDBASE_DEEPSEEK_V4_1_FLASH_UPSTREAM_ID: &str = "deepseek/deepseek-v4.1-flash";
pub const FALLBACK_SANDBASE_CONTEXT_WINDOW: u64 = 128_000;
pub const FALLBACK_SANDBASE_MAX_OUTPUT_TOKENS: u64 = 16_384;
/// Cap for injected SandBase `maxOutputTokens` in CloudCode `FetchAvailableModelsResponse`
/// so models advertising ~944k output tokens do not collapse Antigravity's compaction window.
pub const MAX_INJECTED_SANDBASE_OUTPUT_TOKENS: u64 = 128_000;

/// Reasoning effort level supported by SandBase's unified `reasoning.effort` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandBaseReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
}

impl SandBaseReasoningEffort {
    pub const ALL: [Self; 5] = [
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
        }
    }
}

impl fmt::Display for SandBaseReasoningEffort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SandBaseReasoningEffort {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "minimal" => Ok(Self::Minimal),
            "low" => Ok(Self::Low),
            "medium" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            "xhigh" => Ok(Self::XHigh),
            _ => Err(CoreError::InvalidModel {
                reason: "invalid SandBase reasoning effort (expected minimal, low, medium, high, or xhigh)"
                    .to_string(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CuratedSandBaseModel {
    pub id: &'static str,
    pub upstream_id: Option<&'static str>,
    pub display_name: &'static str,
    pub short_label: &'static str,
    pub family_hint: &'static str,
    pub context_window: u64,
    pub max_output_tokens: u64,
    pub compaction_window: u64,
    pub supports_vision: bool,
    pub default_reasoning: bool,
    pub effort_variants: &'static [SandBaseReasoningEffort],
    pub default_effort: Option<SandBaseReasoningEffort>,
    pub default_enabled: bool,
}

impl CuratedSandBaseModel {
    pub const fn effective_upstream_id(&self) -> &'static str {
        match self.upstream_id {
            Some(id) => id,
            None => self.id,
        }
    }
}

const EFFORT_LOW_MED_HIGH_XHIGH: &[SandBaseReasoningEffort] = &[
    SandBaseReasoningEffort::Low,
    SandBaseReasoningEffort::Medium,
    SandBaseReasoningEffort::High,
    SandBaseReasoningEffort::XHigh,
];
const EFFORT_LOW_MED_HIGH: &[SandBaseReasoningEffort] = &[
    SandBaseReasoningEffort::Low,
    SandBaseReasoningEffort::Medium,
    SandBaseReasoningEffort::High,
];
const EFFORT_MED_HIGH: &[SandBaseReasoningEffort] = &[
    SandBaseReasoningEffort::Medium,
    SandBaseReasoningEffort::High,
];

/// Capability-ordered curated starter catalog for SandBase.
pub const CURATED_SANDBASE_MODELS: &[CuratedSandBaseModel] = &[
    CuratedSandBaseModel {
        id: "anthropic/claude-opus-5.5",
        upstream_id: None,
        display_name: "Claude Opus 5.5 (SandBase)",
        short_label: "Claude Opus 5.5",
        family_hint: "claude",
        context_window: 1_000_000,
        max_output_tokens: 128_000,
        compaction_window: compute_compaction_window(1_000_000, 128_000),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_LOW_MED_HIGH_XHIGH,
        default_effort: Some(SandBaseReasoningEffort::High),
        default_enabled: true,
    },
    CuratedSandBaseModel {
        id: "anthropic/claude-sonnet-5.5",
        upstream_id: None,
        display_name: "Claude Sonnet 5.5 (SandBase)",
        short_label: "Claude Sonnet 5.5",
        family_hint: "claude",
        context_window: 1_000_000,
        max_output_tokens: 128_000,
        compaction_window: compute_compaction_window(1_000_000, 128_000),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_LOW_MED_HIGH,
        default_effort: Some(SandBaseReasoningEffort::Medium),
        default_enabled: true,
    },
    CuratedSandBaseModel {
        id: "openai/gpt-6.3-astra",
        upstream_id: None,
        display_name: "GPT-6.3 Astra (SandBase)",
        short_label: "GPT-6.3 Astra",
        family_hint: "openai",
        context_window: 1_050_000,
        max_output_tokens: 128_000,
        compaction_window: compute_compaction_window(1_050_000, 128_000),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_LOW_MED_HIGH_XHIGH,
        default_effort: Some(SandBaseReasoningEffort::High),
        default_enabled: true,
    },
    CuratedSandBaseModel {
        id: "google/gemini-4-neon",
        upstream_id: None,
        display_name: "Gemini 4 Neon (SandBase)",
        short_label: "Gemini 4 Neon",
        family_hint: "gemini",
        context_window: 1_048_576,
        max_output_tokens: 65_536,
        compaction_window: compute_compaction_window(1_048_576, 65_536),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_LOW_MED_HIGH,
        default_effort: Some(SandBaseReasoningEffort::High),
        default_enabled: true,
    },
    CuratedSandBaseModel {
        id: "moonshotai/kimi-k3.1-pro",
        upstream_id: None,
        display_name: "Kimi K3.1 Pro (SandBase)",
        short_label: "Kimi K3.1 Pro",
        family_hint: "kimi",
        context_window: 1_048_576,
        max_output_tokens: 65_536,
        compaction_window: compute_compaction_window(1_048_576, 65_536),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_MED_HIGH,
        default_effort: Some(SandBaseReasoningEffort::High),
        default_enabled: true,
    },
    CuratedSandBaseModel {
        id: super::DEEPSEEK_V4_1_FLASH_CANONICAL_ID,
        upstream_id: Some(SANDBASE_DEEPSEEK_V4_1_FLASH_UPSTREAM_ID),
        display_name: "DeepSeek V4.1 Flash (SandBase)",
        short_label: "DeepSeek V4.1 Flash",
        family_hint: "deepseek",
        context_window: 1_048_576,
        max_output_tokens: 65_536,
        compaction_window: compute_compaction_window(1_048_576, 65_536),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_MED_HIGH,
        default_effort: Some(SandBaseReasoningEffort::High),
        default_enabled: true,
    },
    CuratedSandBaseModel {
        id: "z-ai/glm-5.4",
        upstream_id: None,
        display_name: "GLM-5.4 (SandBase)",
        short_label: "GLM-5.4",
        family_hint: "zai",
        context_window: 1_048_576,
        max_output_tokens: 65_536,
        compaction_window: compute_compaction_window(1_048_576, 65_536),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_MED_HIGH,
        default_effort: Some(SandBaseReasoningEffort::High),
        default_enabled: false,
    },
    CuratedSandBaseModel {
        id: "qwen/qwen4-max",
        upstream_id: None,
        display_name: "Qwen4 Max (SandBase)",
        short_label: "Qwen4 Max",
        family_hint: "qwen",
        context_window: 1_000_000,
        max_output_tokens: 128_000,
        compaction_window: compute_compaction_window(1_000_000, 128_000),
        supports_vision: true,
        default_reasoning: true,
        effort_variants: EFFORT_MED_HIGH,
        default_effort: Some(SandBaseReasoningEffort::High),
        default_enabled: false,
    },
];

pub fn default_enabled_sandbase_models() -> Vec<String> {
    CURATED_SANDBASE_MODELS
        .iter()
        .filter(|m| m.default_enabled)
        .map(|m| m.id.to_string())
        .collect()
}

pub fn find_curated_sandbase_model(id: &str) -> Option<&'static CuratedSandBaseModel> {
    if id != id.trim() {
        return None;
    }
    let lookup = normalize_sandbase_config_model_id(id);
    CURATED_SANDBASE_MODELS
        .iter()
        .find(|m| m.id == lookup.as_ref() || m.upstream_id == Some(lookup.as_ref()))
}

/// Normalizes legacy/concrete SandBase DeepSeek V4.1 Flash snapshot IDs to the canonical
/// rolling alias `"deepseek-v4.1-flash"`, leaving custom modifier variants (`:tee`, `:free`) and
/// all other IDs trimmed as-is.
pub fn normalize_sandbase_config_model_id(id: &str) -> Cow<'_, str> {
    let trimmed = id.trim();
    match trimmed {
        super::DEEPSEEK_V4_1_FLASH_CANONICAL_ID
        | "deepseek/deepseek-v4.1-flash"
        | "deepseek/deepseek-v4.1-flash-1017"
        | "deepseek/deepseek-v4.1-flash-1214" => {
            Cow::Borrowed(super::DEEPSEEK_V4_1_FLASH_CANONICAL_ID)
        }
        _ => Cow::Borrowed(trimmed),
    }
}

/// Resolves canonical or retired SandBase DeepSeek V4.1 Flash IDs to the latest concrete
/// SandBase upstream model ID (`"deepseek/deepseek-v4.1-flash-1214"`) at request time, while
/// leaving custom modifier variants (`:tee`, `:free`) and all other slugs untouched.
pub fn resolve_sandbase_upstream_model(id: &str) -> Cow<'_, str> {
    let normalized = normalize_sandbase_config_model_id(id);
    if normalized == super::DEEPSEEK_V4_1_FLASH_CANONICAL_ID {
        Cow::Borrowed(SANDBASE_DEEPSEEK_V4_1_FLASH_UPSTREAM_ID)
    } else {
        normalized
    }
}

pub fn curated_sandbase_model_presets() -> Vec<ModelPreset> {
    CURATED_SANDBASE_MODELS
        .iter()
        .map(|m| ModelPreset {
            id: m.id.to_string(),
            display_name: m.display_name.to_string(),
            short_label: m.short_label.to_string(),
        })
        .collect()
}

/// Returns the human-readable picker display name for a canonical SandBase model ID.
pub fn sandbase_display_name(canonical_id: &str) -> String {
    if let Some(curated) = find_curated_sandbase_model(canonical_id) {
        curated.display_name.to_string()
    } else {
        format!("{canonical_id} ({SANDBASE_BACKEND_LABEL})")
    }
}

/// Maps a canonical SandBase model ID (`<provider>/<model>`) to a family icon hint.
pub fn sandbase_family_hint(canonical_id: &str) -> &'static str {
    if let Some(curated) = find_curated_sandbase_model(canonical_id) {
        return curated.family_hint;
    }
    let (provider, model) = canonical_id.split_once('/').unwrap_or((canonical_id, ""));
    if provider.eq_ignore_ascii_case("anthropic") {
        "claude"
    } else if provider.eq_ignore_ascii_case("openai") {
        "openai"
    } else if provider.eq_ignore_ascii_case("google") {
        if model
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("gemma"))
        {
            "gemma"
        } else {
            "gemini"
        }
    } else if provider.eq_ignore_ascii_case("deepseek") {
        "deepseek"
    } else if provider.eq_ignore_ascii_case("qwen") {
        "qwen"
    } else if provider.eq_ignore_ascii_case("meta-llama") || provider.eq_ignore_ascii_case("meta") {
        "meta"
    } else if provider.eq_ignore_ascii_case("mistralai") {
        "mistral"
    } else if provider.eq_ignore_ascii_case("nvidia") {
        "nvidia"
    } else if provider.eq_ignore_ascii_case("z-ai") {
        "zai"
    } else if provider.eq_ignore_ascii_case("minimax") {
        "minimax"
    } else if provider.eq_ignore_ascii_case("moonshotai") {
        "kimi"
    } else if provider.eq_ignore_ascii_case("tencent") {
        "hunyuan"
    } else if provider.eq_ignore_ascii_case("xiaomi") {
        "xiaomi"
    } else if provider.eq_ignore_ascii_case("x-ai") {
        "xai"
    } else if provider.eq_ignore_ascii_case("stepfun") {
        "stepfun"
    } else if provider.eq_ignore_ascii_case("reflection") {
        "reflection"
    } else if provider.eq_ignore_ascii_case("meituan") {
        "longcat"
    } else {
        "sandbase"
    }
}

/// Validates a canonical SandBase model ID (`<provider>/<model>[:<tag>]`), preserving exact ASCII case:
/// - Length `3..=MAX_SANDBASE_MODEL_LEN` (`160`).
/// - Printable `[a-zA-Z0-9._:/-]`, free of `..` and whitespace.
/// - Exactly one `/` separating `<provider>` and `<model>`.
/// - `<provider>` starts and ends with `[a-zA-Z0-9]` with interior bytes in `[a-zA-Z0-9._-]`.
/// - `<model>` starts with `[a-zA-Z0-9]`, remaining bytes in `[a-zA-Z0-9._:-]`, no trailing `:` and no `::`.
pub fn validate_sandbase_model_id(id: &str) -> Result<(), CoreError> {
    if id.len() < 3 || id.len() > MAX_SANDBASE_MODEL_LEN {
        return Err(CoreError::InvalidModel {
            reason: format!(
                "sandbase model ID must be between 3 and {MAX_SANDBASE_MODEL_LEN} characters"
            ),
        });
    }
    if id.contains("..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
    {
        return Err(CoreError::InvalidModel {
            reason: "sandbase model ID must match [a-zA-Z0-9._:/-] without whitespace or '..'"
                .to_string(),
        });
    }
    let Some((provider, model)) = id.split_once('/') else {
        return Err(CoreError::InvalidModel {
            reason: "sandbase model ID must have '<provider>/<model>' format".to_string(),
        });
    };
    if model.contains('/') {
        return Err(CoreError::InvalidModel {
            reason: "sandbase model ID must contain exactly one '/'".to_string(),
        });
    }

    let p_bytes = provider.as_bytes();
    if p_bytes.is_empty()
        || !p_bytes[0].is_ascii_alphanumeric()
        || !p_bytes[p_bytes.len() - 1].is_ascii_alphanumeric()
        || !p_bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-'))
    {
        return Err(CoreError::InvalidModel {
            reason: "sandbase provider segment must start and end with ASCII alphanumeric characters and contain only [a-zA-Z0-9._-]"
                .to_string(),
        });
    }

    let m_bytes = model.as_bytes();
    if m_bytes.is_empty()
        || !m_bytes[0].is_ascii_alphanumeric()
        || model.ends_with(':')
        || model.contains("::")
    {
        return Err(CoreError::InvalidModel {
            reason: "sandbase model segment must start with an ASCII alphanumeric character without empty or trailing ':' tags"
                .to_string(),
        });
    }

    Ok(())
}

/// Validates an SandBase config/routing model ID, allowing the canonical DeepSeek V4.1 Flash
/// rolling alias (`"deepseek-v4.1-flash"`) in addition to strict `<provider>/<model>` slugs.
pub fn validate_sandbase_config_model_id(id: &str) -> Result<(), CoreError> {
    if id.trim() == super::DEEPSEEK_V4_1_FLASH_CANONICAL_ID {
        return Ok(());
    }
    validate_sandbase_model_id(id)
}

/// Normalizes, validates via [`validate_sandbase_config_model_id`], deduplicates preserving
/// first-seen order, and enforces the `MAX_SANDBASE_ENABLED_MODELS` (`64`) cap.
/// An empty list is valid (pause).
pub fn normalize_enabled_sandbase_models(models: Vec<String>) -> Result<Vec<String>, CoreError> {
    let mut seen = HashSet::with_capacity(models.len().min(MAX_SANDBASE_ENABLED_MODELS));
    let mut normalized = Vec::with_capacity(models.len().min(MAX_SANDBASE_ENABLED_MODELS));
    for model in models {
        let canonical = normalize_sandbase_config_model_id(&model);
        validate_sandbase_config_model_id(&canonical)?;
        if seen.insert(canonical.as_ref().to_string()) {
            if normalized.len() >= MAX_SANDBASE_ENABLED_MODELS {
                return Err(CoreError::InvalidModel {
                    reason: format!(
                        "sandbase enabled_models exceeds maximum of {MAX_SANDBASE_ENABLED_MODELS} models"
                    ),
                });
            }
            normalized.push(canonical.into_owned());
        }
    }
    Ok(normalized)
}

/// Encodes a canonical SandBase model ID and optional reasoning effort into a strictly bijective,
/// RFC 3986 `reg-name` / Go `url.Parse` safe proxy slug prefixed with `"sb--"`.
///
/// Escaping rules: `~` -> `~0`, `/` -> `~s`, `:` -> `~c`, optional effort -> `~e<effort>`.
pub fn sandbase_to_proxy_slug(
    canonical_id: &str,
    effort: Option<SandBaseReasoningEffort>,
) -> String {
    let target = super::routing::CanonicalModelRef {
        provider: super::routing::ProviderId::SandBase,
        upstream_model: canonical_id.to_string(),
    };
    super::routing::encode_routing_slug(&target, effort.map(Into::into))
}

/// Decodes a proxy slug (`sb--...`) back into `(canonical_sandbase_id, optional_effort)`.
///
/// Strictly bijective: rejects unknown `~X` escapes, trailing `~`, duplicate `~e`, raw `/` or `:`,
/// excessive lengths (`> MAX_SANDBASE_SLUG_LEN`), or decoded IDs failing
/// [`validate_sandbase_model_id`].
pub fn parse_sandbase_proxy_slug(
    slug: &str,
) -> Option<(String, Option<SandBaseReasoningEffort>)> {
    if !slug.starts_with(SANDBASE_PROXY_SLUG_PREFIX) {
        return None;
    }
    let routed = super::routing::parse_routing_slug(slug).ok()?;
    if routed.target.provider != super::routing::ProviderId::SandBase {
        return None;
    }
    let effort = match routed.effort {
        Some(eff) => Some(SandBaseReasoningEffort::try_from(eff).ok()?),
        None => None,
    };
    Some((routed.target.upstream_model, effort))
}

/// Returns `true` iff `s` is a valid SandBase proxy slug (`sb--...`).
pub fn is_sandbase_proxy_slug(s: &str) -> bool {
    parse_sandbase_proxy_slug(s).is_some()
}

/// Attempts to strip a `-<effort>` suffix from a `companion/or--<base>-<effort>` key when it
/// corresponds to an effort variant of a curated SandBase model.
pub(super) fn canonicalize_companion_sandbase_effort_slug(cleaned: &str) -> Option<String> {
    if cleaned.contains("~e") {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    let (suffix_len, effort) = if lower.ends_with("-minimal") {
        (8, SandBaseReasoningEffort::Minimal)
    } else if lower.ends_with("-medium") {
        (7, SandBaseReasoningEffort::Medium)
    } else if lower.ends_with("-xhigh") {
        (6, SandBaseReasoningEffort::XHigh)
    } else if lower.ends_with("-high") {
        (5, SandBaseReasoningEffort::High)
    } else if lower.ends_with("-low") {
        (4, SandBaseReasoningEffort::Low)
    } else {
        return None;
    };
    let base_slug = &cleaned[..cleaned.len() - suffix_len];
    let (canonical, None) = parse_sandbase_proxy_slug(base_slug)? else {
        return None;
    };
    let curated = find_curated_sandbase_model(&canonical)?;
    if curated.effort_variants.contains(&effort) {
        Some(canonical)
    } else {
        None
    }
}
