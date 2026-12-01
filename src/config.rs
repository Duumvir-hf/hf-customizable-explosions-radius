//! `Modloader/config/customizable_explosions_radius.json` — the whole configuration of `hf-customizable-explosions-radius`.
//!
//! One table of knobs, optionally overridden per ammo `item_name`:
//!
//! ```json
//! {
//!   "enabled": true,
//!   "verbose_logging": false,
//!   "radius": null,              // game units; null = vanilla sqrt(explosive_power)
//!   "falloff_exponent": null,    // 2.0 = vanilla (1 - d/R)^2
//!   "damage_scale": null,        // 1.0 = vanilla
//!   "ammo": {
//!     "ITEM_AMMO_130MM_INC": { "radius": 12.0, "falloff_exponent": 1.5 }
//!   }
//! }
//! ```
//!
//! Rules:
//! * **Unknown keys are a load error** (every struct sets `deny_unknown_fields`), so a typo cannot
//!   silently do nothing.
//! * **No clamps.** A finite value is taken as written, however extreme. The one rejection is
//!   `radius <= 0`: the game divides by the radius, and a zero radius reaches the per-part loop with
//!   a `0/0` that turns into a NaN damage value.
//! * Every rejection is collected, not just the first.
//! * The file is read **once**, in `init`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Where the modloader keeps this mod's settings (relative to the game folder).
pub(crate) const PATH: &str = "Modloader/config/customizable_explosions_radius.json";

/// The build's own copy of the config, used when the game folder has none.
pub(crate) const SHIPPED: &str =
    include_str!("../release/Modloader/config/customizable_explosions_radius.json");

/// The three knobs. Absent (`null`) means "leave this one vanilla".
///
/// The same shape is used for the top level and for one ammo's override, so a merge is a
/// field-by-field `Option` chain.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Blast {
    /// Blast reach in game units. Vanilla is `sqrt(explosive_power)`.
    pub(crate) radius: Option<f32>,
    /// Shape of the damage fall-off: `damage = scale * (1 - d/R)^exponent`. `2.0` is vanilla.
    pub(crate) falloff_exponent: Option<f32>,
    /// Multiplies the damage every part takes from the blast. `1.0` is vanilla.
    pub(crate) damage_scale: Option<f32>,
}

impl Blast {
    /// `self` fills in every knob `over` leaves unset.
    pub(crate) fn with(&self, over: &Blast) -> Blast {
        Blast {
            radius: over.radius.or(self.radius),
            falloff_exponent: over.falloff_exponent.or(self.falloff_exponent),
            damage_scale: over.damage_scale.or(self.damage_scale),
        }
    }

    /// Rejects values that are not usable numbers; `path` names the key for the message.
    fn validate(&self, path: &str, errors: &mut Vec<String>) {
        for (name, value) in [
            ("radius", self.radius),
            ("falloff_exponent", self.falloff_exponent),
            ("damage_scale", self.damage_scale),
        ] {
            let Some(value) = value else { continue };
            if !value.is_finite() {
                errors.push(format!("{path}.{name}: {value} is not a finite number"));
            }
        }
        if let Some(radius) = self.radius {
            if radius.is_finite() && radius <= 0.0 {
                errors.push(format!(
                    "{path}.radius: {radius} cannot be used — the game divides by the blast radius. \
                     Use a positive number, or null for the vanilla sqrt(explosive_power)"
                ));
            }
        }
    }
}

/// The raw file.
///
/// The three default knobs are spelled out at the top level rather than flattened from a nested
/// [`Blast`]: `deny_unknown_fields` and `flatten` do not compose in `serde`, and rejecting a typo
/// matters more than the duplication.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    /// Master switch. `false` installs no patch at all.
    pub(crate) enabled: bool,
    /// One log line per explosion with the resolved numbers.
    pub(crate) verbose_logging: bool,
    /// Defaults for every explosion that no `ammo` entry matches.
    pub(crate) radius: Option<f32>,
    pub(crate) falloff_exponent: Option<f32>,
    pub(crate) damage_scale: Option<f32>,
    /// Multiplies the visible explosion (its smoke and fire) of **every** explosion. `1.0` is
    /// vanilla.
    ///
    /// Top-level only: the game sizes the picture from a record built before the shell is dropped
    /// and the ammo is no longer identifiable there, so a per-ammo value could not be resolved.
    pub(crate) visual_scale: Option<f32>,
    /// Ammo `item_name` (case-insensitive) → per-ammo overrides.
    pub(crate) ammo: BTreeMap<String, Blast>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            verbose_logging: false,
            radius: None,
            falloff_exponent: None,
            damage_scale: None,
            visual_scale: None,
            ammo: BTreeMap::new(),
        }
    }
}

impl Config {
    fn top_level(&self) -> Blast {
        Blast {
            radius: self.radius,
            falloff_exponent: self.falloff_exponent,
            damage_scale: self.damage_scale,
        }
    }
}

/// The validated, immutable view installed in `init`.
#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub(crate) enabled: bool,
    pub(crate) verbose_logging: bool,
    pub(crate) default: Blast,
    /// Multiplier on the airblast particle size, `1.0` when unset.
    pub(crate) visual_scale: f32,
    /// Lower-cased ammo `item_name` → the knobs that ammo overrides.
    pub(crate) ammo: BTreeMap<String, Blast>,
}

impl Snapshot {
    /// The knobs one already-matched ammo contributes, on top of the top level.
    pub(crate) fn for_ammo(&self, over: Option<&Blast>) -> Blast {
        match over {
            Some(over) => self.default.with(over),
            None => self.default,
        }
    }

    pub(crate) fn is_vanilla(&self) -> bool {
        self.default == Blast::default() && self.ammo.is_empty() && self.visual_scale == 1.0
    }
}

/// Read and validate the config. `Err` carries one message per problem; the caller refuses to
/// install anything in that case.
pub(crate) fn load() -> Result<Snapshot, Vec<String>> {
    let text = match std::fs::read_to_string(PATH) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = std::path::Path::new(PATH).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(PATH, SHIPPED) {
                Ok(()) => log::info!(
                    "hf_customizable_explosions_radius: no {PATH}; wrote the shipped config"
                ),
                Err(error) => log::warn!(
                    "hf_customizable_explosions_radius: no {PATH} and cannot write it: {error}"
                ),
            }
            SHIPPED.to_owned()
        }
        Err(error) => return Err(vec![format!("{PATH}: cannot be read: {error}")]),
    };
    // A UTF-8 BOM would otherwise be a parse error and silently disable the mod.
    let text = text.trim_start_matches('\u{feff}');
    let config: Config = serde_json::from_str(text)
        .map_err(|error| vec![format!("{PATH}: cannot be parsed: {error}")])?;
    config.validate()
}

impl Config {
    /// Collect every rejection and otherwise build the [`Snapshot`].
    pub(crate) fn validate(&self) -> Result<Snapshot, Vec<String>> {
        let mut errors = Vec::new();
        let default = self.top_level();
        default.validate("(top level)", &mut errors);
        if let Some(value) = self.visual_scale {
            if !value.is_finite() {
                errors.push(format!("visual_scale: {value} is not a finite number"));
            }
        }

        let mut ammo: BTreeMap<String, Blast> = BTreeMap::new();
        let mut spelling: BTreeMap<String, String> = BTreeMap::new();
        for (name, blast) in &self.ammo {
            let key = name.trim().to_ascii_lowercase();
            if key.is_empty() {
                errors.push("ammo: an ammo name is empty".to_owned());
                continue;
            }
            if let Some(first) = spelling.get(&key) {
                errors.push(format!(
                    "ammo: {name:?} and {first:?} differ only by case; ammo names are \
                     case-insensitive"
                ));
                continue;
            }
            spelling.insert(key.clone(), name.clone());
            blast.validate(&format!("ammo.{name}"), &mut errors);
            ammo.insert(key, *blast);
        }

        if errors.is_empty() {
            Ok(Snapshot {
                enabled: self.enabled,
                verbose_logging: self.verbose_logging,
                default,
                visual_scale: self.visual_scale.unwrap_or(1.0),
                ammo,
            })
        } else {
            Err(errors)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_config_is_valid_and_changes_nothing() {
        let config: Config = serde_json::from_str(SHIPPED).expect("the shipped config parses");
        let snapshot = config.validate().expect("the shipped config validates");
        assert!(snapshot.enabled);
        assert!(
            snapshot.is_vanilla(),
            "the shipped config must leave every explosion alone"
        );
    }

    #[test]
    fn unknown_keys_are_rejected_rather_than_ignored() {
        let error = serde_json::from_str::<Config>(r#"{"radii": 5.0}"#).unwrap_err();
        assert!(error.to_string().contains("radii"), "{error}");

        let error =
            serde_json::from_str::<Config>(r#"{"ammo": {"ITEM_AMMO_130MM": {"radiu": 5.0}}}"#)
                .unwrap_err();
        assert!(error.to_string().contains("radiu"), "{error}");
    }

    #[test]
    fn a_zero_or_negative_radius_is_refused() {
        for radius in ["0.0", "-3.0"] {
            let config: Config =
                serde_json::from_str(&format!(r#"{{"radius": {radius}}}"#)).unwrap();
            let errors = config.validate().unwrap_err();
            assert!(
                errors.iter().any(|error| error.contains("radius")),
                "{errors:?}"
            );
        }
    }

    #[test]
    fn a_non_finite_value_is_refused_with_its_key_path() {
        // serde_json refuses `NaN` literals, so the check is exercised through the parsed struct.
        let config = Config {
            falloff_exponent: Some(f32::NAN),
            ..Config::default()
        };
        let errors = config.validate().unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.contains("falloff_exponent")),
            "{errors:?}"
        );
    }

    #[test]
    fn an_ammo_override_wins_field_by_field() {
        let config: Config = serde_json::from_str(
            r#"{
                "radius": 20.0,
                "damage_scale": 2.0,
                "ammo": { "ITEM_AMMO_130MM_INC": { "radius": 6.0, "falloff_exponent": 1.0 } }
            }"#,
        )
        .unwrap();
        let snapshot = config.validate().unwrap();
        let over = snapshot.ammo.get("item_ammo_130mm_inc").copied();
        let blast = snapshot.for_ammo(over.as_ref());
        assert_eq!(blast.radius, Some(6.0), "the ammo radius wins");
        assert_eq!(
            blast.falloff_exponent,
            Some(1.0),
            "the ammo exponent is used"
        );
        assert_eq!(
            blast.damage_scale,
            Some(2.0),
            "an unset ammo field falls back to the top level"
        );
    }

    #[test]
    fn ammo_names_are_case_insensitive_and_must_be_unique() {
        let config: Config = serde_json::from_str(
            r#"{"ammo": {"ITEM_X": {"radius": 1.0}, "item_x": {"radius": 2.0}}}"#,
        )
        .unwrap();
        let errors = config.validate().unwrap_err();
        assert!(
            errors.iter().any(|error| error.contains("case")),
            "{errors:?}"
        );
    }

    #[test]
    fn the_top_level_knobs_apply_when_nothing_matches() {
        let config: Config = serde_json::from_str(
            r#"{"radius": 9.0, "falloff_exponent": 0.5, "ammo": {"ITEM_X": {"radius": 2.0}}}"#,
        )
        .unwrap();
        let snapshot = config.validate().unwrap();

        // An explosion of an ammo that is in the table but not configured.
        let unmatched = snapshot.for_ammo(None);
        assert_eq!(unmatched.radius, Some(9.0));
        assert_eq!(unmatched.falloff_exponent, Some(0.5));
        assert_eq!(unmatched.damage_scale, None, "unset stays vanilla");

        // A configured ammo still overrides the top level.
        let over = snapshot.ammo.get("item_x").copied();
        let matched = snapshot.for_ammo(over.as_ref());
        assert_eq!(matched.radius, Some(2.0));
        assert_eq!(
            matched.falloff_exponent,
            Some(0.5),
            "the top level fills the rest"
        );
    }

    #[test]
    fn only_an_empty_top_level_counts_as_inert() {
        let empty = Config::default().validate().unwrap();
        assert!(empty.is_vanilla());

        let any_knob: Config = serde_json::from_str(r#"{"damage_scale": 1.0}"#).unwrap();
        assert!(!any_knob.validate().unwrap().is_vanilla());
    }

    #[test]
    fn an_empty_ammo_name_is_refused() {
        let config: Config = serde_json::from_str(r#"{"ammo": {" ": {"radius": 1.0}}}"#).unwrap();
        assert!(config.validate().is_err());
    }
}
