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
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EvidenceLevel {
    Exact,
    Measured,
    Package,
    Inferred,
    Unknown,
}

impl Default for EvidenceLevel {
    fn default() -> Self {
        Self::Unknown
    }
}

/// How closely an effect can be reproduced by Concat.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Fidelity {
    #[serde(rename = "exact")]
    Exact,
    #[serde(rename = "native-approx")]
    NativeApprox,
    #[serde(rename = "static-fallback")]
    StaticFallback,
    #[serde(rename = "unsupported")]
    Unsupported,
}

impl Default for Fidelity {
    fn default() -> Self {
        Self::Unsupported
    }
}

fn default_evidence() -> EvidenceLevel {
    EvidenceLevel::Unknown
}

fn default_fidelity() -> Fidelity {
    Fidelity::Unsupported
}

fn default_canvas_coordinate_space() -> String {
    "top-left-normalized-center".into()
}

/// A complete, JSON-compatible KaiPai manifest.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: String,
    /// Stable identity fields are written beside generated sequences so a
    /// second A→B→A switch can reuse the existing result safely.
    #[serde(default, rename = "sourceSequence")]
    pub source_sequence: String,
    #[serde(rename = "sourceSignature")]
    pub source_signature: String,
    #[serde(rename = "manifestHash")]
    pub manifest_hash: String,
    #[serde(rename = "recipeHash")]
    pub recipe_hash: String,
    #[serde(rename = "adapterVersion")]
    pub adapter_version: String,
    pub template: TemplateIdentity,
    pub evidence: Evidence,
    pub canvas: Canvas,
    #[serde(rename = "captionRoles")]
    pub caption_roles: Vec<CaptionRole>,
    pub animations: Vec<EffectSpec>,
    pub scenes: ObservedEffects,
    pub transitions: ObservedEffects,
    pub stickers: ObservedEffects,
    pub audio: Vec<AudioSpec>,
    pub capabilities: Capabilities,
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

    /// Parse a UTF-8 JSON manifest and run the same validation as [`parse`].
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
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    #[serde(default = "default_evidence")]
    pub level: EvidenceLevel,
    #[serde(default)]
    pub source: String,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub notes: Vec<String>,
}

fn default_confidence() -> f64 {
    0.0
}

impl Default for Evidence {
    fn default() -> Self {
        Self {
            level: EvidenceLevel::Unknown,
            source: String::new(),
            confidence: 0.0,
            notes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    #[serde(default = "default_canvas_width")]
    pub width: u32,
    #[serde(default = "default_canvas_height")]
    pub height: u32,
    #[serde(
        default = "default_canvas_coordinate_space",
        rename = "coordinateSpace"
    )]
    pub coordinate_space: String,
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

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SafeArea {
    #[serde(default)]
    pub left: f64,
    #[serde(default)]
    pub top: f64,
    #[serde(default)]
    pub right: f64,
    #[serde(default)]
    pub bottom: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionRole {
    pub id: String,
    #[serde(default, rename = "slotFamily")]
    pub slot_family: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub anchor: Anchor,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default, rename = "fixedEdges")]
    pub fixed_edges: Vec<String>,
    #[serde(default)]
    pub alignment: String,
    #[serde(default = "default_max_lines", rename = "maxLines")]
    pub max_lines: u32,
    #[serde(default, rename = "lineSpacing")]
    pub line_spacing: f64,
    #[serde(default = "default_max_width", rename = "maxWidth")]
    pub max_width: f64,
    #[serde(default, rename = "segmentationStrategy")]
    pub segmentation_strategy: String,
    #[serde(default, rename = "wordTimingStrategy")]
    pub word_timing_strategy: String,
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

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Highlight {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, rename = "keywordColor")]
    pub keyword_color: String,
    #[serde(default, rename = "wordMode")]
    pub word_mode: String,
}

/// A timed visual effect. Unknown parameter objects are retained verbatim for
/// audit and a future handler, but are never executed by this module.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EffectSpec {
    #[serde(default, rename = "packageId")]
    pub package_id: String,
    pub kind: String,
    #[serde(rename = "startMs")]
    pub start_ms: i64,
    #[serde(rename = "endMs")]
    pub end_ms: i64,
    #[serde(default)]
    pub layer: i32,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub keyframes: Vec<Keyframe>,
    #[serde(default, rename = "sourceAsset")]
    pub source_asset: Option<AssetRef>,
    #[serde(default)]
    pub fallback: Option<FallbackSpec>,
    #[serde(default = "default_evidence")]
    pub evidence: EvidenceLevel,
    #[serde(default = "default_fidelity")]
    pub fidelity: Fidelity,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    #[serde(rename = "timeMs")]
    pub time_ms: i64,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub easing: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AssetRef {
    pub id: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSpec {
    pub mode: Fidelity,
    #[serde(default)]
    pub reason: String,
    #[serde(default, rename = "sourceAsset")]
    pub source_asset: Option<AssetRef>,
}

/// The observation state prevents an empty scene list from being mistaken for
/// a scene list that was never inspected.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservationState {
    Observed,
    Empty,
    Unobserved,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedEffects {
    pub state: ObservationState,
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

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSpec {
    #[serde(default, rename = "packageId")]
    pub package_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, rename = "startMs")]
    pub start_ms: i64,
    #[serde(default, rename = "endMs")]
    pub end_ms: i64,
    #[serde(default, rename = "sourceAsset")]
    pub source_asset: Option<AssetRef>,
    #[serde(default)]
    pub gain: f64,
    #[serde(default)]
    pub pan: f64,
    #[serde(default = "default_evidence")]
    pub evidence: EvidenceLevel,
    #[serde(default = "default_fidelity")]
    pub fidelity: Fidelity,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    #[serde(default)]
    pub effects: Vec<String>,
    #[serde(default)]
    pub subtitles: Vec<String>,
    #[serde(default)]
    pub unsupported: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackPolicy {
    #[serde(default, rename = "allowStatic")]
    pub allow_static: bool,
    #[serde(default, rename = "unknownPolicy")]
    pub unknown_policy: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManifestError {
    Parse(String),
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
