// SPDX-License-Identifier: AGPL-3.0-or-later

//! Versioned, data-only description of a KaiPai template.
//!
//! This module deliberately does not know how to render a template.  It is a
//! boundary between the evidence collected from a KaiPai draft/package and a
//! later adapter which turns that evidence into native Concat items.  Keeping
//! the boundary small makes manifests forward-compatible and avoids making a
//! template package executable code.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// The only manifest schema currently accepted by the adapter.
pub const SCHEMA: &str = "kaipai-manifest-v1";

/// Evidence provenance for a manifest field or effect.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EvidenceLevel {
    /// Read directly from the source project.
    Exact,
    /// Measured from rendered output.
    Measured,
    /// Declared by the asset package.
    Package,
    /// Estimated from related observations.
    Inferred,
    /// No usable evidence was found.
    #[default]
    Unknown,
}

/// How closely an effect can be reproduced by Concat.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Fidelity {
    /// Reproduces the source effect.
    #[serde(rename = "exact")]
    Exact,
    /// Uses an editable native approximation.
    #[serde(rename = "native-approx")]
    NativeApprox,
    /// Uses a still image in place of motion.
    #[serde(rename = "static-fallback")]
    StaticFallback,
    /// No compatible renderer is available.
    #[serde(rename = "unsupported")]
    #[default]
    Unsupported,
}

fn default_canvas_coordinate_space() -> String {
    "top-left-normalized-center".into()
}

/// A complete, JSON-compatible KaiPai manifest.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Format identifier, validated against [`SCHEMA`].
    pub schema: String,
    /// Stable identity fields are written beside generated sequences so a
    /// second A→B→A switch can reuse the existing result safely.
    #[serde(default, rename = "sourceSequence")]
    pub source_sequence: String,
    /// Fingerprint of the source edit before packaging.
    #[serde(rename = "sourceSignature")]
    pub source_signature: String,
    /// Fingerprint of the manifest data.
    #[serde(rename = "manifestHash")]
    pub manifest_hash: String,
    /// Fingerprint of the selected recipe.
    #[serde(rename = "recipeHash")]
    pub recipe_hash: String,
    /// Adapter revision used to build the sequence.
    #[serde(rename = "adapterVersion")]
    pub adapter_version: String,
    /// Identity of the selected template.
    pub template: TemplateIdentity,
    /// Basis for the recipe as a whole.
    pub evidence: Evidence,
    /// Reference dimensions for placement.
    pub canvas: Canvas,
    /// Layout and timing rules by caption role.
    #[serde(rename = "captionRoles")]
    pub caption_roles: Vec<CaptionRole>,
    /// Motion applied to individual elements.
    pub animations: Vec<EffectSpec>,
    /// Scene and camera effects.
    pub scenes: ObservedEffects,
    /// Effects between adjacent shots.
    pub transitions: ObservedEffects,
    /// Overlays observed in the source.
    pub stickers: ObservedEffects,
    /// Timed sound cues.
    pub audio: Vec<AudioSpec>,
    /// Declared support and known gaps.
    pub capabilities: Capabilities,
    /// Permitted substitutions.
    pub fallback: FallbackPolicy,
}

impl Manifest {
    /// An external declaration can narrow, never grant, permission to copy.
    pub(crate) fn can_copy(&self) -> bool {
        self.evidence.level == EvidenceLevel::Exact
            && self.capabilities.unsupported.is_empty()
            && self
                .animations
                .iter()
                .chain(&self.scenes.items)
                .chain(&self.stickers.items)
                .chain(&self.transitions.items)
                .all(|e| e.fidelity == Fidelity::Exact)
            && self.audio.iter().all(|e| e.fidelity == Fidelity::Exact)
    }

    pub(crate) fn can_adapt(&self) -> bool {
        self.fallback.unknown_policy != "reject"
            && self.evidence.level != EvidenceLevel::Unknown
            && self
                .animations
                .iter()
                .chain(&self.scenes.items)
                .chain(&self.stickers.items)
                .chain(&self.transitions.items)
                .all(|e| {
                    (e.fidelity != Fidelity::StaticFallback
                        && e.fallback
                            .as_ref()
                            .is_none_or(|f| f.mode != Fidelity::StaticFallback))
                        || self.fallback.allow_static
                })
    }

    pub(crate) fn camera_peaks(&self) -> Vec<f64> {
        self.scenes
            .items
            .iter()
            .filter(|e| {
                e.kind == "camera"
                    && matches!(e.fidelity, Fidelity::Exact | Fidelity::NativeApprox)
                    && e.params["enabled"] != false
                    && e.params["clipEnabled"] != false
                    && e.params.get("target").is_none_or(|target| target == "main")
            })
            .map(|e| {
                if e.params["direction"] == "out" {
                    0.85
                } else {
                    1.09
                }
            })
            .collect()
    }

    /// Parse and validate a manifest in one operation.
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        let manifest: Self = serde_json::from_slice(bytes)
            .map_err(|error| ManifestError::Parse(error.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parse a UTF-8 JSON manifest and run the same validation as [`Self::parse`].
    pub fn parse_str(input: &str) -> Result<Self, ManifestError> {
        Self::parse(input.as_bytes())
    }

    /// Validate structural invariants before an adapter consumes the data.
    pub fn validate(&self) -> Result<(), ManifestError> {
        let mut errors = Vec::new();
        if self.schema != SCHEMA {
            errors.push(format!("schema must be {SCHEMA}"));
        }
        for (name, value) in [
            ("sourceSignature", &self.source_signature),
            ("manifestHash", &self.manifest_hash),
            ("recipeHash", &self.recipe_hash),
            ("adapterVersion", &self.adapter_version),
        ] {
            if value.trim().is_empty() {
                errors.push(format!("{name} must not be empty"));
            }
        }
        if !valid_template_code(&self.template.code) {
            errors.push(format!("invalid template code {:?}", self.template.code));
        }
        if self.template.name.trim().is_empty() {
            errors.push("template.name must not be empty".into());
        }
        if !(0.0..=1.0).contains(&self.evidence.confidence) || !self.evidence.confidence.is_finite()
        {
            errors.push("evidence.confidence must be finite and within [0,1]".into());
        }
        if self.canvas.width == 0 || self.canvas.height == 0 {
            errors.push("canvas width and height must be positive".into());
        }
        if self.canvas.width > 16_384 || self.canvas.height > 16_384 {
            errors.push("canvas dimensions exceed the 16384px limit".into());
        }
        if self.canvas.coordinate_space != "top-left-normalized-center" {
            errors.push("canvas.coordinateSpace must be top-left-normalized-center".into());
        }
        if let Some(safe) = self.canvas.safe_area.as_ref() {
            for (name, value) in [
                ("left", safe.left),
                ("top", safe.top),
                ("right", safe.right),
                ("bottom", safe.bottom),
            ] {
                if !(0.0..=0.5).contains(&value) || !value.is_finite() {
                    errors.push(format!("canvas.safeArea.{name} must be within [0,0.5]"));
                }
            }
            if safe.left + safe.right >= 1.0 || safe.top + safe.bottom >= 1.0 {
                errors.push("canvas.safeArea leaves no drawable area".into());
            }
        }

        let mut role_ids = BTreeSet::new();
        for role in &self.caption_roles {
            if role.id.trim().is_empty() {
                errors.push("caption role id must not be empty".into());
            } else if !role_ids.insert(role.id.clone()) {
                errors.push(format!("duplicate caption role {:?}", role.id));
            }
            validate_anchor(&role.id, &role.anchor, &mut errors);
            validate_positive(
                &format!("caption role {} scale", role.id),
                role.scale,
                &mut errors,
            );
            if role.max_lines == 0 {
                errors.push(format!(
                    "caption role {} maxLines must be positive",
                    role.id
                ));
            }
            if !(0.0..=1.0).contains(&role.max_width) || !role.max_width.is_finite() {
                errors.push(format!(
                    "caption role {} maxWidth must be within [0,1]",
                    role.id
                ));
            }
        }
        validate_effects("animations", &self.animations, &mut errors);
        validate_observed("scenes", &self.scenes, &mut errors);
        validate_observed("transitions", &self.transitions, &mut errors);
        validate_observed("stickers", &self.stickers, &mut errors);
        for (index, effect) in self.audio.iter().enumerate() {
            validate_interval(
                &format!("audio[{index}]"),
                effect.start_ms,
                effect.end_ms,
                &mut errors,
            );
            if let Some(asset) = &effect.source_asset {
                validate_asset(&format!("audio[{index}].sourceAsset"), asset, &mut errors);
            }
            if effect.kind.trim().is_empty() {
                errors.push(format!("audio[{index}].kind must not be empty"));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ManifestError::Invalid(errors))
        }
    }
}

/// A template's stable identity. `code` is the KaiPai SEC identifier.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateIdentity {
    /// Stable catalog identifier.
    pub code: String,
    /// Display label.
    #[serde(default)]
    pub name: String,
    /// Catalog revision when available.
    #[serde(default)]
    pub version: String,
}

/// Origin and reliability of the recorded values.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// Strongest evidence supporting the entry.
    #[serde(default)]
    pub level: EvidenceLevel,
    /// Source of the observation.
    #[serde(default)]
    pub source: String,
    /// Estimated confidence from zero to one.
    #[serde(default)]
    pub confidence: f64,
    /// Qualifications about the observation.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Reference frame for normalized positions.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    /// Frame width in pixels.
    #[serde(default = "default_canvas_width")]
    pub width: u32,
    /// Frame height in pixels.
    #[serde(default = "default_canvas_height")]
    pub height: u32,
    #[serde(
        default = "default_canvas_coordinate_space",
        rename = "coordinateSpace"
    )]
    /// Convention used to locate element centers.
    pub coordinate_space: String,
    /// Insets reserved around the frame.
    #[serde(default, rename = "safeArea")]
    pub safe_area: Option<SafeArea>,
}

fn default_canvas_width() -> u32 {
    1080
}

fn default_canvas_height() -> u32 {
    1920
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            width: default_canvas_width(),
            height: default_canvas_height(),
            coordinate_space: default_canvas_coordinate_space(),
            safe_area: None,
        }
    }
}

/// Insets as fractions of the corresponding frame dimension.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SafeArea {
    /// Inset from the left edge.
    #[serde(default)]
    pub left: f64,
    /// Inset from the top edge.
    #[serde(default)]
    pub top: f64,
    /// Inset from the right edge.
    #[serde(default)]
    pub right: f64,
    /// Inset from the bottom edge.
    #[serde(default)]
    pub bottom: f64,
}

/// Layout, segmentation and emphasis for one caption slot.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionRole {
    /// Unique role name within this manifest.
    pub id: String,
    /// Group of related template slots.
    #[serde(default, rename = "slotFamily")]
    pub slot_family: String,
    /// Slot within that group.
    #[serde(default)]
    pub slot: String,
    /// Center in the reference frame.
    #[serde(default)]
    pub anchor: Anchor,
    /// Positive size multiplier.
    #[serde(default = "default_scale")]
    pub scale: f64,
    /// Edges to preserve on a change of aspect ratio.
    #[serde(default, rename = "fixedEdges")]
    pub fixed_edges: Vec<String>,
    /// Text alignment within the slot.
    #[serde(default)]
    pub alignment: String,
    /// Maximum lines per cue.
    #[serde(default = "default_max_lines", rename = "maxLines")]
    pub max_lines: u32,
    /// Line spacing specified by the template.
    #[serde(default, rename = "lineSpacing")]
    pub line_spacing: f64,
    /// Maximum fraction of frame width.
    #[serde(default = "default_max_width", rename = "maxWidth")]
    pub max_width: f64,
    /// Rule for grouping words into cues.
    #[serde(default, rename = "segmentationStrategy")]
    pub segmentation_strategy: String,
    /// Source of per-word timing.
    #[serde(default, rename = "wordTimingStrategy")]
    pub word_timing_strategy: String,
    /// Keyword and playback emphasis.
    #[serde(default)]
    pub highlight: Highlight,
}

fn default_scale() -> f64 {
    1.0
}

fn default_max_lines() -> u32 {
    2
}

fn default_max_width() -> f64 {
    0.9
}

/// Center measured from the top left of the canvas.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    /// Horizontal fraction of canvas width.
    pub x: f64,
    /// Vertical fraction of canvas height.
    pub y: f64,
}

/// Emphasis applied within a caption.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Highlight {
    /// Whether emphasis is requested.
    #[serde(default)]
    pub enabled: bool,
    /// Color assigned to keywords.
    #[serde(default, rename = "keywordColor")]
    pub keyword_color: String,
    /// How emphasis follows the spoken words.
    #[serde(default, rename = "wordMode")]
    pub word_mode: String,
}

/// A timed visual effect. Unknown parameter objects are retained verbatim for
/// audit and a future handler, but are never executed by this module.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EffectSpec {
    /// Identifier of the source package, if known.
    #[serde(default, rename = "packageId")]
    pub package_id: String,
    /// Effect category used for dispatch.
    pub kind: String,
    /// Start on the source timeline, in milliseconds.
    #[serde(rename = "startMs")]
    pub start_ms: i64,
    /// End on the source timeline, in milliseconds.
    #[serde(rename = "endMs")]
    pub end_ms: i64,
    /// Compositing order.
    #[serde(default)]
    pub layer: i32,
    /// Data interpreted by the effect handler.
    #[serde(default)]
    pub params: Value,
    /// Changes to the effect over time.
    #[serde(default)]
    pub keyframes: Vec<Keyframe>,
    /// Asset used by the effect.
    #[serde(default, rename = "sourceAsset")]
    pub source_asset: Option<AssetRef>,
    /// Alternative when the requested effect is unavailable.
    #[serde(default)]
    pub fallback: Option<FallbackSpec>,
    /// Origin of the effect description.
    #[serde(default)]
    pub evidence: EvidenceLevel,
    /// Expected reproduction quality.
    #[serde(default)]
    pub fidelity: Fidelity,
    /// Limitations recorded during extraction.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// One change in an animated parameter.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    /// Key time in milliseconds.
    #[serde(rename = "timeMs")]
    pub time_ms: i64,
    /// Parameter data at the key.
    #[serde(default)]
    pub value: Value,
    /// Interpolation specified for the key.
    #[serde(default)]
    pub easing: String,
}

/// A referenced resource, without its binary content.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AssetRef {
    /// Material identifier.
    pub id: String,
    /// Path recorded for the asset.
    #[serde(default)]
    pub path: String,
    /// Expected SHA-256 digest, when supplied.
    #[serde(default)]
    pub sha256: String,
    /// Media or resource category.
    #[serde(default)]
    pub kind: String,
}

/// Substitute for an unavailable effect.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSpec {
    /// Reproduction quality of the substitute.
    pub mode: Fidelity,
    /// Why substitution is necessary.
    #[serde(default)]
    pub reason: String,
    /// Resource used by the substitute.
    #[serde(default, rename = "sourceAsset")]
    pub source_asset: Option<AssetRef>,
}

/// The observation state prevents an empty scene list from being mistaken for
/// a scene list that was never inspected.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservationState {
    /// At least one effect was recorded.
    Observed,
    /// Inspection confirmed no effects.
    Empty,
    /// The track was not inspected.
    Unobserved,
}

/// Effects and the extent of observation of their track.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedEffects {
    /// Whether the list is known to be complete or empty.
    pub state: ObservationState,
    /// Recorded effects on this track.
    pub items: Vec<EffectSpec>,
}

impl Default for ObservedEffects {
    fn default() -> Self {
        Self {
            state: ObservationState::Unobserved,
            items: Vec::new(),
        }
    }
}

/// A timed sound in the template.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSpec {
    /// Originating sound package.
    #[serde(default, rename = "packageId")]
    pub package_id: String,
    /// Role of the sound in the mix.
    #[serde(default)]
    pub kind: String,
    /// Start in milliseconds.
    #[serde(default, rename = "startMs")]
    pub start_ms: i64,
    /// End in milliseconds.
    #[serde(default, rename = "endMs")]
    pub end_ms: i64,
    /// Audio resource, if identified.
    #[serde(default, rename = "sourceAsset")]
    pub source_asset: Option<AssetRef>,
    /// Volume multiplier.
    #[serde(default)]
    pub gain: f64,
    /// Stereo balance.
    #[serde(default)]
    pub pan: f64,
    /// Origin of the audio description.
    #[serde(default)]
    pub evidence: EvidenceLevel,
    /// Expected reproduction quality.
    #[serde(default)]
    pub fidelity: Fidelity,
}

/// Features described by the manifest.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Supported effect categories.
    #[serde(default)]
    pub effects: Vec<String>,
    /// Supported caption features.
    #[serde(default)]
    pub subtitles: Vec<String>,
    /// Features that prevent exact copying.
    #[serde(default)]
    pub unsupported: Vec<String>,
}

/// Rules for adapting incomplete recipes.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackPolicy {
    /// Whether a static substitute is acceptable.
    #[serde(default, rename = "allowStatic")]
    pub allow_static: bool,
    /// Handling of unknown features. A value of `reject` prevents adaptation.
    #[serde(default, rename = "unknownPolicy")]
    pub unknown_policy: String,
}

/// Failure while reading or validating a manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManifestError {
    /// JSON or field decoding failed.
    Parse(String),
    /// Violations found after decoding the manifest.
    Invalid(Vec<String>),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(message) => write!(formatter, "manifest JSON parse error: {message}"),
            Self::Invalid(messages) => {
                write!(formatter, "invalid manifest: {}", messages.join("; "))
            }
        }
    }
}

impl std::error::Error for ManifestError {}

/// Inventory and manifest identifiers are opaque, including any leading zeros.
pub fn valid_template_code(code: &str) -> bool {
    code.len() > 3
        && code.starts_with("SEC")
        && code.as_bytes()[3..]
            .iter()
            .all(|byte| byte.is_ascii_digit())
}

fn validate_anchor(name: &str, anchor: &Anchor, errors: &mut Vec<String>) {
    for (axis, value) in [("x", anchor.x), ("y", anchor.y)] {
        if !(0.0..=1.0).contains(&value) || !value.is_finite() {
            errors.push(format!("{name}.anchor.{axis} must be within [0,1]"));
        }
    }
}

fn validate_positive(name: &str, value: f64, errors: &mut Vec<String>) {
    if value <= 0.0 || !value.is_finite() {
        errors.push(format!("{name} must be positive and finite"));
    }
}

fn validate_interval(name: &str, start: i64, end: i64, errors: &mut Vec<String>) {
    if start < 0 || end <= start {
        errors.push(format!("{name} interval [{start},{end}) is invalid"));
    }
}

fn validate_effects(name: &str, effects: &[EffectSpec], errors: &mut Vec<String>) {
    for (index, effect) in effects.iter().enumerate() {
        let label = format!("{name}[{index}]");
        validate_effect(&label, effect, errors);
    }
}

fn validate_effect(name: &str, effect: &EffectSpec, errors: &mut Vec<String>) {
    validate_interval(name, effect.start_ms, effect.end_ms, errors);
    if effect.kind.trim().is_empty() {
        errors.push(format!("{name}.kind must not be empty"));
    }
    for (index, keyframe) in effect.keyframes.iter().enumerate() {
        if keyframe.time_ms < effect.start_ms || keyframe.time_ms > effect.end_ms {
            errors.push(format!("{name}.keyframes[{index}] is outside its interval"));
        }
    }
    if let Some(asset) = effect.source_asset.as_ref() {
        validate_asset(&format!("{name}.sourceAsset"), asset, errors);
    }
    if let Some(fallback) = effect.fallback.as_ref()
        && let Some(asset) = fallback.source_asset.as_ref()
    {
        validate_asset(&format!("{name}.fallback.sourceAsset"), asset, errors);
    }
}

fn validate_observed(name: &str, effects: &ObservedEffects, errors: &mut Vec<String>) {
    if effects.state == ObservationState::Observed && effects.items.is_empty() {
        errors.push(format!("{name} marked observed but contains no items"));
    }
    if effects.state == ObservationState::Empty && !effects.items.is_empty() {
        errors.push(format!("{name} marked empty but contains items"));
    }
    if effects.state == ObservationState::Unobserved && !effects.items.is_empty() {
        errors.push(format!("{name} marked unobserved but contains items"));
    }
    validate_effects(name, &effects.items, errors);
}

fn validate_asset(name: &str, asset: &AssetRef, errors: &mut Vec<String>) {
    if asset.id.trim().is_empty() {
        errors.push(format!("{name}.id must not be empty"));
    }
    // Apply the same portable spelling on every host, including Windows drives and ADS.
    if !asset.path.is_empty()
        && (asset.path.contains([':', '\0'])
            || asset
                .path
                .split(['/', '\\'])
                .any(|c| matches!(c, "" | "." | "..")))
    {
        errors.push(format!("{name}.path must be a relative local path"));
    }
    if !asset.sha256.is_empty()
        && (asset.sha256.len() != 64 || !asset.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        errors.push(format!("{name}.sha256 must be a 64-character hex digest"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        include_str!("full.json").into()
    }

    #[test]
    fn manifest_fixtures_roundtrip_and_reject_missing_identity_or_legacy_shapes() {
        for json in [include_str!("minimal.json"), include_str!("full.json")] {
            let m = Manifest::parse_str(json).unwrap();
            let saved = serde_json::to_vec(&m).unwrap();
            let reopened = Manifest::parse(&saved).unwrap();
            assert_eq!(saved, serde_json::to_vec(&reopened).unwrap());
            let v: Value = serde_json::from_str(json).unwrap();
            for key in [
                "adapterVersion",
                "sourceSignature",
                "manifestHash",
                "recipeHash",
            ] {
                let mut bad = v.clone();
                bad.as_object_mut().unwrap().remove(key);
                assert!(Manifest::parse_str(&bad.to_string()).is_err());
                bad[key] = Value::from(" ");
                assert!(Manifest::parse_str(&bad.to_string()).is_err());
            }
            for key in ["scenes", "transitions", "stickers"] {
                for value in [
                    serde_json::json!([]),
                    serde_json::json!({}),
                    serde_json::json!({"state":"observed","items":[]}),
                ] {
                    let mut bad = v.clone();
                    bad[key] = value;
                    assert!(Manifest::parse_str(&bad.to_string()).is_err());
                }
            }
        }
    }

    #[test]
    fn parses_and_validates_manifest_v1() {
        let manifest = Manifest::parse_str(&sample()).expect("sample manifest should validate");
        assert_eq!(manifest.template.code, "SEC0078");
        assert_eq!(manifest.transitions.state, ObservationState::Observed);
        assert_eq!(manifest.scenes.state, ObservationState::Empty);
    }

    #[test]
    fn all_assets_use_portable_local_paths_and_valid_id_and_digest() {
        let doc: Value = serde_json::from_str(include_str!("full.json")).unwrap();
        for pointer in [
            "/audio/0/sourceAsset",
            "/transitions/items/0/sourceAsset",
            "/animations/0/fallback/sourceAsset",
        ] {
            let mut candidate = doc.clone();
            let parent = pointer.strip_suffix("/sourceAsset").unwrap();
            candidate.pointer_mut(parent).unwrap()["sourceAsset"] =
                serde_json::json!({"id":"ok", "path":"sub/file.wav", "sha256":"a".repeat(64)});
            assert!(Manifest::parse_str(&candidate.to_string()).is_ok());
            for (key, value) in [
                ("id", ""),
                ("sha256", "xyz"),
                ("path", "/abs"),
                ("path", "C:/fx"),
                ("path", r"C:fx"),
                ("path", r"foo\..\clip"),
                ("path", "../file"),
                ("path", r"\\server\file"),
                ("path", "fx:stream"),
            ] {
                let mut invalid = candidate.clone();
                invalid.pointer_mut(pointer).unwrap()[key] = Value::String(value.into());
                assert!(
                    Manifest::parse_str(&invalid.to_string()).is_err(),
                    "{pointer} {value}"
                );
            }
        }
    }

    #[test]
    fn rejects_wrong_schema_and_bad_code() {
        let mut value: Value = serde_json::from_str(&sample()).unwrap();
        value["schema"] = Value::String("kaipai-manifest-v2".into());
        value["template"]["code"] = Value::String("SEC7X".into());
        let error = Manifest::parse(value.to_string().as_bytes()).unwrap_err();
        let ManifestError::Invalid(messages) = error else {
            panic!("expected structural validation errors")
        };
        assert!(messages.iter().any(|message| message.contains("schema")));
        assert!(
            messages
                .iter()
                .any(|message| message.contains("template code"))
        );
    }

    #[test]
    fn distinguishes_unobserved_from_empty() {
        let manifest = Manifest::parse_str(&sample()).unwrap();
        assert_eq!(manifest.scenes.state, ObservationState::Empty);
        assert_eq!(manifest.stickers.state, ObservationState::Unobserved);
    }

    #[test]
    fn rejects_absolute_asset_paths_and_out_of_range_captions() {
        let mut value: Value = serde_json::from_str(&sample()).unwrap();
        value["captionRoles"][0]["anchor"]["x"] = Value::from(1.5);
        value["transitions"]["items"][0]["sourceAsset"] = serde_json::json!({
            "id":"asset", "path":"https://example.invalid/effect.png"
        });
        let error = Manifest::parse(value.to_string().as_bytes()).unwrap_err();
        let ManifestError::Invalid(messages) = error else {
            panic!("expected structural validation errors")
        };
        assert!(messages.iter().any(|message| message.contains("anchor.x")));
        assert!(
            messages
                .iter()
                .any(|message| message.contains("relative local path"))
        );
    }
}
