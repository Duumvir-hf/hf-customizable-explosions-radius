//! The ammo table, and how an exploding body is matched back to an ammo.
//!
//! `Body_InitializeCannonShell` (`0x140052a80`) copies exactly four things out of the ammo record
//! into the shell body and keeps **no pointer** to the record:
//!
//! | body | from `Ammo` | field |
//! |---|---|---|
//! | `+0x2dc` | `+0x160` | `explosive_power` |
//! | `+0x2e0` | `+0x164` | `penetrative_power` |
//! | `+0x2e8` | `+0x168` | `incendiary_power` |
//! | `+0x3c4` | `+0x150` | projectile logic id |
//!
//! So there is nothing to hook at launch time: an explosion is identified by that quadruple, which
//! is what [`Fingerprint`] compares. It is resolved **lazily on the first explosion**, not in
//! `init`, because `ammo-extended` replaces the table and the game rebuilds it during startup.
//!
//! `+0x1c0` is the flag word; `& 0xd == 0xd` is the game's own "this is a projectile" test
//! (cannon shells are created with `0xd`). Requiring it keeps a ship part whose `m_explosive`
//! happens to equal an ammo's power from ever matching.

use std::sync::{Mutex, PoisonError};

use std::mem::size_of;

use crate::{
    config::{Blast, Snapshot},
    mem::{i32_at, string_at, u32_at, usize_at},
    read, readable,
};

/// `*mut *mut Ammo`: word 0 = begin, word 1 = end of the live table.
pub(crate) const TABLE: usize = 0x1_43a1_3be0;
const _: () = assert!(TABLE == 0x143a13be0);
pub(crate) const STRIDE: usize = 0x188;
const _: () = assert!(STRIDE == 0x188);
pub(crate) const ITEM_NAME: usize = 0x08;
pub(crate) const LOGIC: usize = 0x150;
pub(crate) const EXPLOSIVE: usize = 0x160;
pub(crate) const PENETRATIVE: usize = 0x164;
pub(crate) const INCENDIARY: usize = 0x168;

pub(crate) const BODY_META: usize = 0x1c0;
pub(crate) const BODY_EXPLOSIVE: usize = 0x2dc;
pub(crate) const BODY_PENETRATIVE: usize = 0x2e0;
pub(crate) const BODY_INCENDIARY: usize = 0x2e8;
pub(crate) const BODY_LOGIC: usize = 0x3c4;
/// A `Body` is `0xa40` bytes; every field above is inside this much of it.
const BODY_EXTENT: usize = 0x3c8;

/// The four values that tie an exploding body to the ammo row it was launched from.
///
/// Compared as bits: `17.0 == 17.0` is fine, but `-0.0` and `0.0` are different rows and should be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Fingerprint {
    pub(crate) explosive: u32,
    pub(crate) penetrative: u32,
    pub(crate) incendiary: u32,
    pub(crate) logic: i32,
}

impl Fingerprint {
    fn of(explosive: u32, penetrative: u32, incendiary: u32, logic: i32) -> Self {
        Self {
            explosive,
            penetrative,
            incendiary,
            logic,
        }
    }

    /// A projectile body's fingerprint, or `None` for anything that is not a projectile (ship
    /// parts, frames, terrain, effects).
    pub(crate) fn of_body(body: usize) -> Option<Self> {
        if body < 0x1_0000 || !readable(body, BODY_EXTENT) {
            return None;
        }
        // SAFETY: `BODY_EXTENT` bytes from `body` were just proved readable.
        let meta = unsafe { read::<u32>(body + BODY_META) };
        if meta & 0xd != 0xd {
            return None;
        }
        Some(Self::of(
            unsafe { read::<u32>(body + BODY_EXPLOSIVE) },
            unsafe { read::<u32>(body + BODY_PENETRATIVE) },
            unsafe { read::<u32>(body + BODY_INCENDIARY) },
            unsafe { read::<i32>(body + BODY_LOGIC) },
        ))
    }

    fn of_record(record: usize) -> Option<Self> {
        Some(Self::of(
            u32_at(record + EXPLOSIVE)?,
            u32_at(record + PENETRATIVE)?,
            u32_at(record + INCENDIARY)?,
            i32_at(record + LOGIC)?,
        ))
    }

    pub(crate) fn explosive_power(self) -> f32 {
        f32::from_bits(self.explosive)
    }
}

/// One configured ammo, resolved against the live table.
#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    pub(crate) fingerprint: Fingerprint,
    pub(crate) blast: Blast,
    pub(crate) item: String,
}

/// What one explosion resolved to. `item` is `None` when no configured ammo matched.
pub(crate) struct Matched {
    pub(crate) item: Option<String>,
    pub(crate) fingerprint: Option<Fingerprint>,
    pub(crate) blast: Blast,
}

static RESOLVED: Mutex<Option<Vec<Resolved>>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<Vec<Resolved>>> {
    RESOLVED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The blast knobs for `body`, remembered for the next call with the same body.
///
/// `Body_AreaDamageFromBlast` runs once per victim of one blast, always with the same shell
/// pointer, and each lookup costs a `VirtualQuery`. One entry is enough: a different body always
/// misses, and the cache is overwritten on every miss.
pub(crate) fn blast_for_body(snapshot: &Snapshot, body: usize) -> Blast {
    static LAST: Mutex<Option<(usize, Blast)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((cached, blast)) = *last {
        if cached == body {
            return blast;
        }
    }
    let blast = lookup(snapshot, body).blast;
    *last = Some((body, blast));
    blast
}

/// The live table's `[begin, end)` words, already sanity-checked.
fn table_range() -> Option<(usize, usize)> {
    let begin = usize_at(TABLE)?;
    let end = usize_at(TABLE + size_of::<usize>())?;
    if begin == 0 || end <= begin || !readable(begin, STRIDE) {
        return None;
    }
    Some((begin, end))
}

/// The first record whose `item_name` matches `name` (case-insensitive), else `None`.
fn record_for(name: &str) -> Option<usize> {
    let (begin, end) = table_range()?;
    let mut record = begin;
    // A rebuilt table is small (`ammo-extended` ships ~60 rows); the cap only bounds a bad end word.
    for _ in 0..4096 {
        if record + STRIDE > end || !readable(record, STRIDE) {
            break;
        }
        if let Some(item) = string_at(record + ITEM_NAME) {
            if item.trim().eq_ignore_ascii_case(name) {
                return Some(record);
            }
        }
        record += STRIDE;
    }
    None
}

/// Resolve every configured ammo name once, logging what each one turned into.
fn compute(snapshot: &Snapshot) -> Vec<Resolved> {
    let mut entries: Vec<Resolved> = Vec::new();
    for (name, blast) in &snapshot.ammo {
        let Some(record) = record_for(name) else {
            log::warn!(
                "hf_customizable_explosions_radius: ammo {name:?} is not in the game's ammo table; its explosions stay vanilla"
            );
            continue;
        };
        let Some(fingerprint) = Fingerprint::of_record(record) else {
            log::warn!(
                "hf_customizable_explosions_radius: ammo {name:?} has an unreadable record; its explosions stay vanilla"
            );
            continue;
        };
        if let Some(previous) = entries
            .iter()
            .find(|other| other.fingerprint == fingerprint)
        {
            log::warn!(
                "hf_customizable_explosions_radius: ammo {name:?} has the same explosion fingerprint as {:?} \
                 (explosive {}, penetrative {}, incendiary {}, logic {}); both will use the \
                 radius, fall-off and damage of whichever entry is listed first",
                previous.item,
                fingerprint.explosive_power(),
                f32::from_bits(fingerprint.penetrative),
                f32::from_bits(fingerprint.incendiary),
                fingerprint.logic
            );
            continue;
        }
        log::info!(
            "hf_customizable_explosions_radius: ammo {name:?}: explosive {}, penetrative {}, incendiary {}, logic {} \
             -> radius {}, fall-off {}, damage x{}",
            fingerprint.explosive_power(),
            f32::from_bits(fingerprint.penetrative),
            f32::from_bits(fingerprint.incendiary),
            fingerprint.logic,
            blast
                .radius
                .map_or_else(|| "vanilla".to_owned(), |value| value.to_string()),
            blast
                .falloff_exponent
                .map_or_else(|| "vanilla".to_owned(), |value| value.to_string()),
            blast
                .damage_scale
                .map_or_else(|| "1".to_owned(), |value| value.to_string()),
        );
        entries.push(Resolved {
            fingerprint,
            blast: *blast,
            item: name.clone(),
        });
    }
    entries
}

/// The knobs one explosion uses.
pub(crate) fn lookup(snapshot: &Snapshot, body: usize) -> Matched {
    let fingerprint = Fingerprint::of_body(body);
    let hit = fingerprint.and_then(|fingerprint| {
        let mut guard = lock();
        let entries = guard.get_or_insert_with(|| compute(snapshot));
        entries
            .iter()
            .find(|entry| entry.fingerprint == fingerprint)
            .map(|entry| (entry.item.clone(), entry.blast))
    });
    let (item, over) = match hit {
        Some((item, blast)) => (Some(item), Some(blast)),
        None => (None, None),
    };
    Matched {
        blast: snapshot.for_ammo(over.as_ref()),
        item,
        fingerprint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_addresses_are_the_ones_measured_in_ghidra() {
        assert_eq!(TABLE, 0x143a13be0);
        assert_eq!(STRIDE, 0x188);
        assert_eq!(EXPLOSIVE, 0x160);
        assert_eq!(PENETRATIVE, 0x164);
        assert_eq!(INCENDIARY, 0x168);
        assert_eq!(LOGIC, 0x150);
        assert_eq!(BODY_EXPLOSIVE, 0x2dc);
        assert_eq!(BODY_PENETRATIVE, 0x2e0);
        assert_eq!(BODY_INCENDIARY, 0x2e8);
        assert_eq!(BODY_LOGIC, 0x3c4);
        assert!(
            BODY_META + 8 <= BODY_EXTENT,
            "the flag word is inside the extent"
        );
    }

    #[test]
    fn a_body_read_out_of_thin_air_is_refused_not_followed() {
        assert!(Fingerprint::of_body(0).is_none());
        assert!(Fingerprint::of_body(0x10).is_none());
    }

    #[test]
    fn a_non_projectile_never_matches() {
        // A real allocation, so the readability guard passes and the flag word decides.
        let mut body = vec![0u8; BODY_EXTENT];
        let base = body.as_ptr() as usize;
        assert!(
            Fingerprint::of_body(base).is_none(),
            "flags 0 are not a projectile"
        );

        body[BODY_META..BODY_META + 4].copy_from_slice(&0x25u32.to_le_bytes());
        assert!(
            Fingerprint::of_body(base).is_none(),
            "a missile is not a cannon shell"
        );

        body[BODY_META..BODY_META + 4].copy_from_slice(&0xdu32.to_le_bytes());
        assert!(Fingerprint::of_body(base).is_some());
    }

    #[test]
    fn the_fingerprint_reads_the_body_copies() {
        let mut body = vec![0u8; BODY_EXTENT];
        let base = body.as_ptr() as usize;
        body[BODY_META..BODY_META + 4].copy_from_slice(&0xdu32.to_le_bytes());
        body[BODY_EXPLOSIVE..BODY_EXPLOSIVE + 4].copy_from_slice(&17.0f32.to_bits().to_le_bytes());
        body[BODY_PENETRATIVE..BODY_PENETRATIVE + 4]
            .copy_from_slice(&0.0f32.to_bits().to_le_bytes());
        body[BODY_INCENDIARY..BODY_INCENDIARY + 4]
            .copy_from_slice(&100.0f32.to_bits().to_le_bytes());
        body[BODY_LOGIC..BODY_LOGIC + 4].copy_from_slice(&100i32.to_le_bytes());

        let fingerprint = Fingerprint::of_body(base).expect("a projectile body");
        assert_eq!(fingerprint.explosive_power(), 17.0);
        assert_eq!(fingerprint.logic, 100);
        assert_eq!(
            fingerprint,
            Fingerprint::of(17.0f32.to_bits(), 0, 100.0f32.to_bits(), 100)
        );
        // 0.0 and -0.0 are different rows.
        assert_ne!(
            fingerprint,
            Fingerprint::of(17.0f32.to_bits(), 0, 100.0f32.to_bits(), 101)
        );
    }
}
