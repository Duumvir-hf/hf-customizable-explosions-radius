//! The three patch sites, their trampolines and the hooks behind them.
//!
//! # Site 1 — the blast radius (`Body_Explode` `0x140029b60`)
//!
//! Vanilla derives both numbers from `E = body + 0x2dc` in one block:
//!
//! ```text
//! 140029c18  SQRTSS XMM14, XMM1          XMM14 = sqrt(E)
//! 140029c2b  ADDSS  XMM14, XMM14         XMM14 = 2*sqrt(E)  = the damage scale S
//! 140029c30  MOVAPS XMM13, XMM14
//! 140029c3d  MULSS  XMM13, XMM9          XMM13 = 0.5*S = sqrt(E) = the radius R   <-- patched
//! 140029cb9  MULSS  XMM14, XMM6          S *= 0.66 unless the shooter is the player ship
//! ```
//!
//! From `c3d` on, `R` lives in `XMM13` **only**, and `S` in `XMM14`/stack `[RBP+0xf8]`. Every
//! consumer takes `XMM13` as the radius: the candidate gather (`14002a060`, `14002a075`, where the
//! AP path raises it to at least 200), the blast-centre helper (`14002a172`), all four
//! `Body_AreaDamageFromBlast` calls (`14002a509`, `a7e8`, `a971`, `aa52`) and the camera shake
//! (`14002abab`). So replacing `XMM13` changes reach and leaves the damage scale untouched — that
//! is the whole decoupling.
//!
//! # Site 2 — the fall-off (`Body_AreaDamageFromBlast` `0x14002cdc0`)
//!
//! ```text
//! 14002cf3b  SUBSS XMM1, XMM11           XMM1 = d_edge - R
//! 14002cf44  DIVSS XMM0, XMM11           XMM0 = 1/R
//! 14002cf49  MULSS XMM1, XMM0            XMM1 = u = (d_edge - R)/R
//! 14002cf4d  MOVAPS XMM6, XMM1           \
//! 14002cf50  MULSS  XMM6, XMM10           > XMM6 = S*u^2                        <-- patched
//! 14002cf55  MULSS  XMM6, XMM1           /
//! 14002cf59  MOVAPS XMM0, XMM6           then floor(5*XMM6) is the damage
//! ```
//!
//! The patched block is replaced by a call that returns `S*u^exponent*damage_scale`, so the shape
//! and the magnitude are configurable independently. `exponent 2.0, damage_scale 1.0` replays the
//! three vanilla instructions, bit for bit.
//!
//! # Site 3 — the visible explosion (`Body_Explode` `0x14002ac89`)
//!
//! The picture on screen is **not** scaled by the radius in vanilla. `Body_Explode` queues a
//! 0x24-byte record per detonation holding the position, the kind, `S` and the incendiary power;
//! `World_ThermalPass` drains that queue and calls `FX_SpawnExplosionDebris`, which derives the
//! particle size from `S` alone (`0x1401c72ed MOVAPS XMM7, XMM3`, then
//! `sizeStart = clamp(2, 1.5*S, 50) * 0.023`). That is why a bigger `radius` never changed the
//! picture until this site was patched: `S` is `explosive_power`, which site 1 deliberately
//! leaves alone.
//!
//! The record is visual-only, so scaling its `S` cannot touch damage:
//!
//! ```text
//! 14002ac81  MOVSS XMM0, dword ptr [RBP + 0xf8]     S
//! 14002ac89  MOVSS dword ptr [RAX + 0x10], XMM0     queued power                   <-- patched
//! ```
//!
//! # ABI
//!
//! All three sites are **mid-function**: `Body_Explode` holds `RSP` at 0 mod 16 (8 pushes +
//! `SUB RSP,0x198`, entry at 8 mod 16), and `Body_AreaDamageFromBlast` too (`PUSH R14` +
//! `SUB RSP,0xa0`). A function-*entry* hook would need `SUB RSP,8`; adding it here would call the
//! hook 8 bytes off alignment and crash.
//!
//! `patchy`'s preserved call saves `RAX` and every volatile integer register plus `XMM0..XMM5`;
//! `XMM6..XMM15` are non-volatile under the Windows x64 ABI, so the Rust hooks preserve them. All
//! three hooks return through `XMM0` and the trampoline moves that into the register the game reads.

use std::{
    mem::size_of,
    panic::{catch_unwind, AssertUnwindSafe},
};

use patchy::{ReturnType, Trampoline};

use crate::{ammo, config::Snapshot, read, readable};

/// `MULSS XMM13, XMM9` — `XMM13 = 0.5 * 2*sqrt(E)`.
pub(crate) const RADIUS_SITE: usize = 0x1_4002_9c3d;
pub(crate) const RADIUS_STOLEN: [u8; 5] = [0xf3, 0x45, 0x0f, 0x59, 0xe9];
pub(crate) const RADIUS_CONTINUATION: usize = 0x1_4002_9c42;
const _: () = assert!(RADIUS_CONTINUATION == RADIUS_SITE + 5);

/// `MOVAPS XMM6,XMM1` / `MULSS XMM6,XMM10` / `MULSS XMM6,XMM1` — `XMM6 = S*u^2`.
pub(crate) const FALLOFF_SITE: usize = 0x1_4002_cf4d;
pub(crate) const FALLOFF_STOLEN: [u8; 12] = [
    0x0f, 0x28, 0xf1, // MOVAPS XMM6, XMM1
    0xf3, 0x41, 0x0f, 0x59, 0xf2, // MULSS XMM6, XMM10
    0xf3, 0x0f, 0x59, 0xf1, // MULSS XMM6, XMM1
];
pub(crate) const FALLOFF_CONTINUATION: usize = 0x1_4002_cf59;
const _: () = assert!(FALLOFF_CONTINUATION == FALLOFF_SITE + 12);

/// `MOVSS [RAX+0x10], XMM0` — the blast record's power field, i.e. the size of the visible blast.
pub(crate) const RECORD_SITE: usize = 0x1_4002_ac89;
pub(crate) const RECORD_STOLEN: [u8; 5] = [0xf3, 0x0f, 0x11, 0x40, 0x10];
pub(crate) const RECORD_CONTINUATION: usize = 0x1_4002_ac8e;
const _: () = assert!(RECORD_CONTINUATION == RECORD_SITE + 5);

const BODY_EXPLOSIVE: usize = 0x2dc;

/// `XMM13 = XMM0`. `REX.R` selects `XMM13` (`0x44`), which is the same encoding the game itself
/// uses at `0x140029c30` (`45 0f 28 ee` = `MOVAPS XMM13, XMM14`).
const MOVAPS_XMM13_XMM0: [u8; 4] = [0x44, 0x0f, 0x28, 0xe8];
/// `XMM6 = XMM0` (`0f 28 /r`, neither register needs a REX prefix; the game uses the same form at
/// `0x140005bba`).
const MOVAPS_XMM6_XMM0: [u8; 3] = [0x0f, 0x28, 0xf0];

/// The trampoline at [`RADIUS_SITE`]: ask the hook for the radius and put it in `XMM13`.
pub(crate) fn radius_trampoline() -> Trampoline {
    let mut trampoline = Trampoline::new();
    trampoline.preserved_call(
        radius_hook as *const (),
        &[
            0x48, 0x89, 0xe1, // MOV RCX, RSP   (patchy's saved-register frame)
            0x4c, 0x89, 0xf2, // MOV RDX, R14   (the exploding body)
        ],
        &MOVAPS_XMM13_XMM0,
        ReturnType::Xmm0,
    );
    trampoline.relative_jump(RADIUS_CONTINUATION);
    trampoline
}

/// The trampoline at [`FALLOFF_SITE`]: ask the hook for `S*u^p*damage_scale` and put it in `XMM6`.
pub(crate) fn falloff_trampoline() -> Trampoline {
    let mut trampoline = Trampoline::new();
    trampoline.preserved_call(
        falloff_hook as *const (),
        &[
            0x48, 0x89, 0xe1, // MOV RCX, RSP   (frame)
            0x48, 0x89, 0xea, // MOV RDX, RBP   (the exploding shell)
            0x0f, 0x28, 0xd1, // MOVAPS XMM2, XMM1    (u)
            0x41, 0x0f, 0x28, 0xda, // MOVAPS XMM3, XMM10   (scale)
        ],
        &MOVAPS_XMM6_XMM0,
        ReturnType::Xmm0,
    );
    trampoline.relative_jump(FALLOFF_CONTINUATION);
    trampoline
}

/// The trampoline at [`RECORD_SITE`]: `XMM0` already holds the record's power, so the hook only has
/// to return it scaled, and the stolen store itself is replayed afterwards.
pub(crate) fn record_trampoline() -> Trampoline {
    let mut trampoline = Trampoline::new();
    trampoline.preserved_call(record_hook as *const (), &[], &[], ReturnType::Xmm0);
    trampoline.bytes(&RECORD_STOLEN);
    trampoline.relative_jump(RECORD_CONTINUATION);
    trampoline
}

/// `(u * scale) * u` — the vanilla `S*u^2`, in the vanilla order.
pub(crate) fn vanilla_falloff(u: f32, scale: f32) -> f32 {
    (u * scale) * u
}

/// `S * |u|^exponent * damage_scale`, with the vanilla path kept bit-identical.
pub(crate) fn falloff_value(u: f32, scale: f32, exponent: f32, damage_scale: f32) -> f32 {
    let base = if exponent == 2.0 {
        vanilla_falloff(u, scale)
    } else {
        scale * u.abs().powf(exponent)
    };
    base * damage_scale
}

fn explosive_power(body: usize) -> f32 {
    if !readable(body + BODY_EXPLOSIVE, size_of::<f32>()) {
        return 0.0;
    }
    // SAFETY: just proved readable for a `f32`.
    unsafe { read::<f32>(body + BODY_EXPLOSIVE) }
}

/// The ratio between the configured radius and the vanilla one, for the blast being built.
///
/// Set by the radius hook and read once, when `Body_Explode` writes the visual record. It is a
/// register-free hand-off because the record is built after the damage loop, where the body is no
/// longer reachable; a nested explosion inside that loop can therefore overwrite it, which costs a
/// wrong picture for the outer blast and nothing else.
static VISUAL_RATIO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

fn set_visual_ratio(ratio: f32) {
    if ratio.is_finite() && ratio > 0.0 {
        VISUAL_RATIO.store(ratio.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
}

fn visual_ratio() -> f32 {
    f32::from_bits(VISUAL_RATIO.load(std::sync::atomic::Ordering::Relaxed))
}

/// The radius `Body_Explode` should use for this body.
fn radius_for(snapshot: &Snapshot, body: usize, vanilla: f32) -> f32 {
    let matched = ammo::lookup(snapshot, body);
    let radius = matched.blast.radius.unwrap_or(vanilla);
    // The visual record is built later in this same call and carries no body, so hand the ratio
    // over here: the queued explosion's size is `S * ratio`, which is vanilla when nothing is
    // configured (ratio 1.0) and follows the configured reach otherwise.
    set_visual_ratio(if vanilla > 0.0 { radius / vanilla } else { 1.0 });
    if snapshot.verbose_logging {
        let falloff = matched.blast.falloff_exponent.unwrap_or(2.0);
        let damage = matched.blast.damage_scale.unwrap_or(1.0);
        log::info!(
            "hf_customizable_explosions_radius: {}: radius {radius} (vanilla {vanilla}), fall-off {falloff}, damage x{damage}",
            match (&matched.item, matched.fingerprint) {
                (Some(item), _) => item.clone(),
                (None, Some(fingerprint)) => format!(
                    "ammo not configured (explosive {}, penetrative {}, incendiary {}, logic {})",
                    fingerprint.explosive_power(),
                    f32::from_bits(fingerprint.penetrative),
                    f32::from_bits(fingerprint.incendiary),
                    fingerprint.logic
                ),
                (None, None) => "not a projectile".to_owned(),
            }
        );
    }
    radius
}

fn falloff_for(snapshot: &Snapshot, shell: usize, u: f32, scale: f32) -> f32 {
    let blast = ammo::blast_for_body(snapshot, shell);
    let exponent = blast.falloff_exponent.unwrap_or(2.0);
    let damage_scale = blast.damage_scale.unwrap_or(1.0);
    falloff_value(u, scale, exponent, damage_scale)
}

/// The `Body_Explode` radius hook. `body` is `R14`.
unsafe extern "C" fn radius_hook(_frame: *const u8, body: *const u8) -> f32 {
    let body = body as usize;
    let vanilla = explosive_power(body).sqrt();
    let Some(snapshot) = crate::snapshot() else {
        return vanilla;
    };
    match catch_unwind(AssertUnwindSafe(|| radius_for(snapshot, body, vanilla))) {
        Ok(radius) => radius,
        Err(_) => vanilla,
    }
}

/// The `Body_AreaDamageFromBlast` hook. `shell` is `RBP`; it is null for some callers.
unsafe extern "C" fn falloff_hook(_frame: *const u8, shell: *const u8, u: f32, scale: f32) -> f32 {
    let Some(snapshot) = crate::snapshot() else {
        return vanilla_falloff(u, scale);
    };
    let shell = shell as usize;
    match catch_unwind(AssertUnwindSafe(|| falloff_for(snapshot, shell, u, scale))) {
        Ok(value) => value,
        Err(_) => vanilla_falloff(u, scale),
    }
}

/// `power * radius ratio * visual_scale`, so the queued explosion's size follows the configured
/// radius as well as the taste knob.
unsafe extern "C" fn record_hook(power: f32) -> f32 {
    let ratio = visual_ratio();
    let Some(snapshot) = crate::snapshot() else {
        return power;
    };
    let scale = snapshot.visual_scale;
    let scaled = catch_unwind(AssertUnwindSafe(|| power * ratio * scale)).unwrap_or(power);
    if snapshot.verbose_logging && scaled.to_bits() != power.to_bits() {
        log::info!(
            "hf_customizable_explosions_radius: visual power {scaled} (vanilla {power}, radius x{ratio}, \
             visual_scale {scale})"
        );
    }
    scaled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sites_and_their_bytes_are_the_1163_ones() {
        assert_eq!(RADIUS_SITE, 0x140029c3d);
        assert_eq!(RADIUS_STOLEN, [0xf3, 0x45, 0x0f, 0x59, 0xe9]);
        assert_eq!(RADIUS_CONTINUATION, 0x140029c42);

        assert_eq!(FALLOFF_SITE, 0x14002cf4d);
        assert_eq!(
            FALLOFF_STOLEN,
            [0x0f, 0x28, 0xf1, 0xf3, 0x41, 0x0f, 0x59, 0xf2, 0xf3, 0x0f, 0x59, 0xf1]
        );
        assert_eq!(FALLOFF_CONTINUATION, 0x14002cf59);

        assert_eq!(RECORD_SITE, 0x14002ac89);
        assert_eq!(RECORD_STOLEN, [0xf3, 0x0f, 0x11, 0x40, 0x10]);
        assert_eq!(RECORD_CONTINUATION, 0x14002ac8e);
    }

    /// `exponent 2.0` must reproduce the game's own arithmetic, not merely a similar number.
    #[test]
    fn the_vanilla_fall_off_is_bit_identical() {
        for u in [-1.0f32, -0.75, -0.5, -0.125, -0.0001] {
            for scale in [1.0f32, 3.3, 118.08, 0.66] {
                let vanilla = (u * scale) * u;
                assert_eq!(
                    falloff_value(u, scale, 2.0, 1.0).to_bits(),
                    vanilla.to_bits()
                );
            }
        }
    }

    #[test]
    fn the_exponent_changes_the_shape_and_keeps_the_centre() {
        let scale = 10.0f32;
        // At the blast centre (u = -1) every exponent gives the full damage.
        for exponent in [0.5f32, 1.0, 2.0, 4.0] {
            assert!((falloff_value(-1.0, scale, exponent, 1.0) - scale).abs() < 1e-6);
        }
        // Halfway out, a smaller exponent keeps more damage.
        let half = -0.5f32;
        let linear = falloff_value(half, scale, 1.0, 1.0);
        let quadratic = falloff_value(half, scale, 2.0, 1.0);
        let cubic = falloff_value(half, scale, 3.0, 1.0);
        assert!(
            linear > quadratic && quadratic > cubic,
            "{linear} {quadratic} {cubic}"
        );
        assert!((linear - 5.0).abs() < 1e-6);
        assert!((quadratic - 2.5).abs() < 1e-6);
        assert!((cubic - 1.25).abs() < 1e-6);
    }

    #[test]
    fn damage_scale_multiplies_the_whole_curve() {
        let base = falloff_value(-0.5, 10.0, 2.0, 1.0);
        let half = falloff_value(-0.5, 10.0, 2.0, 0.5);
        assert!((half - base * 0.5).abs() < 1e-6);
        assert_eq!(
            falloff_value(-0.5, 10.0, 2.0, 1.0).to_bits(),
            base.to_bits()
        );
    }

    #[test]
    fn the_trampolines_build_and_end_in_a_jump_back() {
        let radius = radius_trampoline()
            .build(0x1_8000_0000)
            .expect("radius builds");
        assert!(radius.windows(3).any(|bytes| bytes == [0x48, 0x89, 0xe1]));
        assert!(radius.windows(3).any(|bytes| bytes == [0x4c, 0x89, 0xf2]));
        assert!(radius.windows(4).any(|bytes| bytes == MOVAPS_XMM13_XMM0));
        assert_eq!(radius[radius.len() - 5], 0xe9, "ends in a relative jump");

        let falloff = falloff_trampoline()
            .build(0x1_8000_0000)
            .expect("falloff builds");
        assert!(falloff.windows(3).any(|bytes| bytes == [0x48, 0x89, 0xea]));
        assert!(falloff.windows(3).any(|bytes| bytes == [0x0f, 0x28, 0xd1]));
        assert!(falloff
            .windows(4)
            .any(|bytes| bytes == [0x41, 0x0f, 0x28, 0xda]));
        assert!(falloff.windows(3).any(|bytes| bytes == MOVAPS_XMM6_XMM0));
        assert_eq!(falloff[falloff.len() - 5], 0xe9, "ends in a relative jump");

        let record = record_trampoline()
            .build(0x1_8000_0000)
            .expect("record builds");
        assert!(
            record.windows(5).any(|bytes| bytes == RECORD_STOLEN),
            "the stolen store itself has to be replayed after the hook"
        );
        assert_eq!(record[record.len() - 5], 0xe9, "ends in a relative jump");
    }

    /// The hooks return through `XMM0`, so `patchy` must not put the saved `XMM0` back over the
    /// result. `ReturnType::Xmm0` is what guarantees that.
    #[test]
    fn the_trampolines_do_not_restore_xmm0_after_the_call() {
        for code in [
            radius_trampoline().build(0x1_8000_0000).expect("builds"),
            record_trampoline().build(0x1_8000_0000).expect("builds"),
        ] {
            assert!(
                !code
                    .windows(5)
                    .any(|bytes| bytes == [0xf3, 0x0f, 0x6f, 0x04, 0x24]),
                "XMM0 must be left holding the hook's return"
            );
        }
    }

    #[test]
    fn the_visual_ratio_is_one_until_a_blast_sets_it() {
        assert_eq!(visual_ratio(), 1.0);
        set_visual_ratio(5.0);
        assert_eq!(visual_ratio(), 5.0);
        set_visual_ratio(f32::NAN);
        assert_eq!(visual_ratio(), 5.0, "a non-finite ratio is ignored");
        set_visual_ratio(0.0);
        assert_eq!(visual_ratio(), 5.0, "a zero ratio is ignored");
        set_visual_ratio(1.0);
    }
}
