// SPDX-License-Identifier: AGPL-3.0-or-later

//! Data-driven capability registry for KaiPai material packages.
//!
//! The registry deliberately contains only package identifiers and the
//! translation contract that Concat can safely provide.  It never evaluates a
//! KaiPai script, shader or binary effect.  Unknown identifiers are retained in
//! the audit trail and resolve to an explicit unsupported result instead of
//! silently borrowing a different effect.

#[cfg(test)]
use serde_json::{Value, json};

/// Evidence available for a capability mapping.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Evidence {
    /// The package was measured from a local draft or material package.
    Measured,
    /// The mapping is present in an installed material package.
    Package,
    /// The mapping was inferred from the package identifier or its use site.
    Inferred,
    /// There is no trustworthy source for this identifier yet.
    Unknown,
}

impl Evidence {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Measured => "measured",
            Self::Package => "package",
            Self::Inferred => "inferred",
            Self::Unknown => "unknown",
        }
    }
}

/// Fidelity that a Concat translation can promise for a capability.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Fidelity {
    /// A native Concat effect that preserves the intent, with known visual
    /// differences from the original package.
    NativeApprox,
    /// A deterministic still/frame fallback that remains editable.
    StaticFallback,
    /// The package is intentionally left out of the generated timeline.
    Unsupported,
}

impl Fidelity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NativeApprox => "native-approx",
            Self::StaticFallback => "static-fallback",
            Self::Unsupported => "unsupported",
        }
    }
}

/// Action taken when the registered implementation is unavailable.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Fallback {
    /// Keep the interval but render no effect.
    NoEffect,
    /// Replace a transition with an ordinary cut.
    HardCut,
    /// Use local frames or a still image from the package.
    LocalFrames,
    /// Leave the package in the audit report and do not render it.
    SkipWithWarning,
}

impl Fallback {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoEffect => "no-effect",
            Self::HardCut => "hard-cut",
            Self::LocalFrames => "local-frames",
            Self::SkipWithWarning => "skip-with-warning",
        }
    }
}

/// Broad KaiPai package family.  The family is useful even when an individual
/// package has not been observed yet, so callers can report an actionable
/// unknown audit entry.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum EffectKind {
    Transition,
    Scene,
    Sticker,
    Motion,
    Text,
    Canvas,
    Audio,
    Unknown,
}

impl EffectKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transition => "transition",
            Self::Scene => "scene",
            Self::Sticker => "sticker",
            Self::Motion => "motion",
            Self::Text => "text",
            Self::Canvas => "canvas",
            Self::Audio => "audio",
            Self::Unknown => "unknown",
        }
    }
}

/// A known package mapping.  This is deliberately plain data so it can be
/// extended by adding an entry without changing the importer control flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capability {
    pub package_id: u64,
    pub kind: EffectKind,
    pub evidence: Evidence,
    pub fidelity: Fidelity,
    pub fallback: Fallback,
    /// Stable name of the Concat handler.  The handler itself lives in the
    /// importer and is never loaded or executed from a KaiPai package.
    pub handler: &'static str,
    pub note: &'static str,
}

/// Result of resolving a package identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Resolution {
    pub package_id: u64,
    pub kind: EffectKind,
    pub evidence: Evidence,
    pub fidelity: Fidelity,
    pub fallback: Fallback,
    pub handler: Option<&'static str>,
    pub known: bool,
}

impl Resolution {
    fn unknown(package_id: u64) -> Self {
        Self {
            package_id,
            kind: EffectKind::Unknown,
            evidence: Evidence::Unknown,
            fidelity: Fidelity::Unsupported,
            fallback: Fallback::SkipWithWarning,
            handler: None,
            known: false,
        }
    }
}

#[cfg(test)]
/// A single source occurrence to be included in the audit report.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectObservation {
    pub package_id: u64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub layer: i32,
    pub source: &'static str,
}

#[cfg(test)]
impl EffectObservation {
    pub const fn new(
        package_id: u64,
        start_ms: i64,
        end_ms: i64,
        layer: i32,
        source: &'static str,
    ) -> Self {
        Self {
            package_id,
            start_ms,
            end_ms,
            layer,
            source,
        }
    }

    pub const fn is_valid_interval(&self) -> bool {
        self.start_ms >= 0 && self.end_ms > self.start_ms
    }
}

/// Read-only registry used by adapters and audit tooling.
#[derive(Clone, Copy, Debug)]
pub struct CapabilityRegistry {
    entries: &'static [Capability],
}

impl CapabilityRegistry {
    pub const fn new(entries: &'static [Capability]) -> Self {
        Self { entries }
    }

    pub const fn builtins() -> Self {
        Self::new(BUILTIN_CAPABILITIES)
    }

    #[cfg(test)]
    pub fn entries(self) -> &'static [Capability] {
        self.entries
    }

    pub fn lookup(self, package_id: u64) -> Option<&'static Capability> {
        self.entries.iter().find(|c| c.package_id == package_id)
    }

    /// Resolve a package while preserving unknown packages as unsupported.
    pub fn resolve(self, package_id: u64) -> Resolution {
        self.lookup(package_id)
            .map(|cap| Resolution {
                package_id,
                kind: cap.kind,
                evidence: cap.evidence,
                fidelity: cap.fidelity,
                fallback: cap.fallback,
                handler: Some(cap.handler),
                known: true,
            })
            .unwrap_or_else(|| Resolution::unknown(package_id))
    }

    /// Infer only the broad family from the documented three-digit prefix.
    /// This does not make an individual package supported.  Callers must still
    /// use [`Self::resolve`] and keep unknown IDs in the audit report.
    pub fn classify_prefix(package_id: u64) -> EffectKind {
        let prefix = package_id.to_string();
        match prefix.get(..3) {
            Some("603") => EffectKind::Transition,
            Some("604") => EffectKind::Scene,
            Some("605") => EffectKind::Text,
            Some("606") => EffectKind::Sticker,
            Some("610") => EffectKind::Motion,
            Some("613") => EffectKind::Canvas,
            // 608 is used by audio packages in the local material inventory.
            Some("608") => EffectKind::Audio,
            _ => EffectKind::Unknown,
        }
    }

    #[cfg(test)]
    /// Build a stable, machine-readable audit entry for one package occurrence.
    /// Unknown packages are explicitly marked unsupported and are never mapped
    /// to a visually unrelated template.
    pub fn audit(self, observation: &EffectObservation) -> Value {
        let resolution = self.resolve(observation.package_id);
        let mut warnings = Vec::new();
        if !resolution.known {
            warnings.push("unknown package identifier; no effect was substituted");
        }
        if !observation.is_valid_interval() {
            warnings.push("invalid effect interval");
        }
        if matches!(
            resolution.fidelity,
            Fidelity::NativeApprox | Fidelity::StaticFallback
        ) {
            warnings.push("rendered output is an approximation of the source package");
        }
        json!({
            "kind": resolution.kind.as_str(),
            "material": observation.package_id.to_string(),
            "source": observation.source,
            "startMs": observation.start_ms,
            "endMs": observation.end_ms,
            "layer": observation.layer,
            "status": if resolution.known { "mapped" } else { "unsupported" },
            "known": resolution.known,
            "evidence": resolution.evidence.as_str(),
            "fidelity": resolution.fidelity.as_str(),
            "fallback": resolution.fallback.as_str(),
            "handler": resolution.handler,
            "warnings": warnings,
        })
    }

    #[cfg(test)]
    /// Convenience audit record for a package that could not be resolved.
    pub fn audit_unknown(self, package_id: u64, start_ms: i64, end_ms: i64, layer: i32) -> Value {
        self.audit(&EffectObservation::new(
            package_id, start_ms, end_ms, layer, "unknown",
        ))
    }
}

impl Default for CapabilityRegistry {
    fn default() -> Self {
        Self::builtins()
    }
}

macro_rules! motion_capability {
    ($id:literal, $handler:literal, $note:literal) => {
        Capability {
            package_id: $id,
            kind: EffectKind::Motion,
            evidence: Evidence::Measured,
            fidelity: Fidelity::NativeApprox,
            fallback: Fallback::NoEffect,
            handler: $handler,
            note: $note,
        }
    };
}

macro_rules! text_capability {
    ($id:literal) => {
        Capability {
            package_id: $id,
            kind: EffectKind::Text,
            evidence: Evidence::Measured,
            fidelity: Fidelity::NativeApprox,
            fallback: Fallback::NoEffect,
            handler: "concat.text.package",
            note: "Editable text with package-specific typography or position.",
        }
    };
}

// Only mappings observed in the current local draft/package evidence belong in
// this table.  Prefix classification above is intentionally broader than this
// exact list and must not be treated as support for an unobserved package.
pub static BUILTIN_CAPABILITIES: &[Capability] = &[
    text_capability!(605126314),
    text_capability!(605149480),
    text_capability!(605176156),
    text_capability!(605000997),
    text_capability!(605000998),
    text_capability!(605095077),
    text_capability!(605033451),
    text_capability!(605103380),
    text_capability!(605098554),
    text_capability!(605188926),
    text_capability!(605064237),
    text_capability!(605092472),
    motion_capability!(
        610059016,
        "concat.text.motion.particle",
        "Spoken words or whole-title fade without alignment."
    ),
    Capability {
        package_id: 603000001,
        kind: EffectKind::Transition,
        evidence: Evidence::Inferred,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::HardCut,
        handler: "concat.transition.push",
        note: "Native push on adjacent shots with a positive duration.",
    },
    Capability {
        package_id: 603000300,
        kind: EffectKind::Transition,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::HardCut,
        handler: "concat.transition.hard-cut",
        note: "KaiPai FilterMix transition is preserved as an editable hard cut because native push changes the reference motion.",
    },
    Capability {
        package_id: 603093539,
        kind: EffectKind::Transition,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::HardCut,
        handler: "concat.transition.blur-shake",
        note: "Blur/shake transition represented by a deterministic native approximation.",
    },
    Capability {
        package_id: 604049527,
        kind: EffectKind::Scene,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.scene.bottom-shade",
        note: "Bottom shade scene with slider-derived opacity and aperture.",
    },
    Capability {
        package_id: 604000528,
        kind: EffectKind::Scene,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.scene.soft-focus",
        note: "Soft focus uses a local representative matte when available.",
    },
    Capability {
        package_id: 604000627,
        kind: EffectKind::Scene,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.scene.focus-aperture",
        note: "Focus aperture is generated from normalized scene sliders.",
    },
    Capability {
        package_id: 604000562,
        kind: EffectKind::Scene,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.scene.zoom",
        note: "Scene zoom is converted to native picture scale keys.",
    },
    Capability {
        package_id: 604000600,
        kind: EffectKind::Scene,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.scene.scale-down",
        note: "Scale the main picture down. Canvas textures require a separate canvas item.",
    },
    Capability {
        package_id: 604083079,
        kind: EffectKind::Scene,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.scene.zoom-small",
        note: "Small zoom scene variant with source-aspect-safe scaling.",
    },
    Capability {
        package_id: 606010088160,
        kind: EffectKind::Sticker,
        evidence: Evidence::Package,
        fidelity: Fidelity::StaticFallback,
        fallback: Fallback::LocalFrames,
        handler: "concat.sticker.rays",
        note: "Animated ray sticker sampled from local package frames.",
    },
    Capability {
        package_id: 610000001,
        kind: EffectKind::Motion,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.text.motion.scale",
        note: "Known subtitle opening motion; timing remains editable.",
    },
    Capability {
        package_id: 610000003,
        kind: EffectKind::Motion,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.text.motion.fade",
        note: "Known subtitle fade-in and fade-out motion.",
    },
    Capability {
        package_id: 610000004,
        kind: EffectKind::Motion,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.text.motion.scale",
        note: "Known subtitle scale motion.",
    },
    Capability {
        package_id: 610000010,
        kind: EffectKind::Motion,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.text.motion.spoken-words",
        note: "Known spoken-word reveal motion.",
    },
    Capability {
        package_id: 610000016,
        kind: EffectKind::Motion,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.text.motion.rise",
        note: "Known subtitle rise motion.",
    },
    Capability {
        package_id: 610000017,
        kind: EffectKind::Motion,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.text.motion.shake",
        note: "Known subtitle shake motion.",
    },
    Capability {
        package_id: 610000022,
        kind: EffectKind::Motion,
        evidence: Evidence::Measured,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.text.motion.spoken-words",
        note: "Known subtitle opening motion.",
    },
    motion_capability!(
        610000024,
        "concat.text.motion.fade",
        "Known subtitle fade motion."
    ),
    motion_capability!(
        610006519,
        "concat.text.motion.rise",
        "Known subtitle rise motion."
    ),
    motion_capability!(
        610016503,
        "concat.text.motion.rise",
        "Known subtitle rise motion."
    ),
    motion_capability!(
        610017353,
        "concat.text.motion.spoken-words",
        "Known spoken-word pop motion."
    ),
    motion_capability!(
        610041387,
        "concat.text.motion.spoken-words",
        "Known spoken-word reveal motion."
    ),
    motion_capability!(
        610043523,
        "concat.text.motion.spoken-words",
        "Known spoken-word reveal motion."
    ),
    motion_capability!(
        610045832,
        "concat.text.motion.rise-scale",
        "Known rise and scale motion."
    ),
    motion_capability!(
        610053550,
        "concat.text.motion.fold",
        "Known fold motion approximation."
    ),
    motion_capability!(
        610056465,
        "concat.text.motion.shake",
        "Known subtitle shake motion."
    ),
    motion_capability!(
        610064519,
        "concat.text.motion.pop",
        "Known subtitle pop motion."
    ),
    motion_capability!(
        610065522,
        "concat.text.motion.shake",
        "Known subtitle shake motion."
    ),
    motion_capability!(
        610076118,
        "concat.text.motion.slide-left",
        "Known subtitle slide-left motion."
    ),
    motion_capability!(
        610090873,
        "concat.text.motion.scale",
        "Known subtitle scale motion."
    ),
    motion_capability!(
        610112496,
        "concat.text.motion.fade",
        "Known subtitle ending fade motion."
    ),
    Capability {
        package_id: 613046731,
        kind: EffectKind::Canvas,
        evidence: Evidence::Package,
        fidelity: Fidelity::NativeApprox,
        fallback: Fallback::NoEffect,
        handler: "concat.canvas.background",
        note: "Canvas background is fitted by source and target aspect ratio.",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_data_driven_and_resolvable() {
        let registry = CapabilityRegistry::default();
        assert!(registry.entries().len() >= 10);
        for capability in registry.entries() {
            let result = registry.resolve(capability.package_id);
            assert!(result.known);
            assert_eq!(result.handler, Some(capability.handler));
            assert_ne!(result.fidelity, Fidelity::Unsupported);
        }
    }

    #[test]
    fn family_classification_does_not_claim_support() {
        assert_eq!(
            CapabilityRegistry::classify_prefix(603999999),
            EffectKind::Transition
        );
        assert_eq!(
            CapabilityRegistry::classify_prefix(604999999),
            EffectKind::Scene
        );
        assert_eq!(
            CapabilityRegistry::classify_prefix(606999999),
            EffectKind::Sticker
        );
        assert_eq!(
            CapabilityRegistry::classify_prefix(610999999),
            EffectKind::Motion
        );
        assert_eq!(
            CapabilityRegistry::classify_prefix(613999999),
            EffectKind::Canvas
        );
        let unknown = CapabilityRegistry::default().resolve(603999999);
        assert!(!unknown.known);
        assert_eq!(unknown.fidelity, Fidelity::Unsupported);
        assert_eq!(unknown.kind, EffectKind::Unknown);
    }

    #[test]
    fn unknown_audit_is_explicit_and_does_not_substitute_effects() {
        let value = CapabilityRegistry::default().audit_unknown(613123456, 50, 10, 2);
        assert_eq!(value["status"], "unsupported");
        assert_eq!(value["fidelity"], "unsupported");
        assert_eq!(value["fallback"], "skip-with-warning");
        assert_eq!(value["known"], false);
        assert_eq!(value["kind"], "unknown");
        assert!(value["warnings"].as_array().unwrap().len() >= 2);
        assert!(
            value["warnings"][0]
                .as_str()
                .unwrap()
                .contains("unknown package")
        );
    }

    #[test]
    fn known_audit_preserves_interval_and_handler() {
        let observation = EffectObservation::new(603000300, 100, 350, 4, "transition");
        let value = CapabilityRegistry::default().audit(&observation);
        assert_eq!(value["status"], "mapped");
        assert_eq!(value["material"], "603000300");
        assert_eq!(value["startMs"], 100);
        assert_eq!(value["endMs"], 350);
        assert_eq!(value["handler"], "concat.transition.hard-cut");
        assert_eq!(value["fidelity"], "native-approx");
        assert_eq!(value["evidence"], "measured");
    }
}
