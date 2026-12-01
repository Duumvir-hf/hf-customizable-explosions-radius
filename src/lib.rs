//! HighFleet Steam 1.163 — **per-ammo explosion radius and damage fall-off**.
//!
//! In vanilla the blast radius and the blast damage are the same number read through a square root:
//! `E = body+0x2dc`, `S = 2*sqrt(E)` (the damage scale, `x0.66` unless the shooter is the player
//! ship) and `R = sqrt(E)` (the radius), then every victim takes
//! `floor(5 * S * (1 - d_edge/R)^2)`. Raising `explosive_power` to widen a shell therefore also
//! makes it hit harder, which is what this mod separates.
//!
//! Two mid-function patches, no hooks at launch time:
//!
//! | where | what it replaces |
//! |---|---|
//! | `Body_Explode` `0x140029c3d` | `R = 0.5*S` → the configured radius (vanilla `sqrt(E)` when unset) |
//! | `Body_AreaDamageFromBlast` `0x14002cf4d` | `S*u^2` → `S*\|u\|^exponent*damage_scale` |
//!
//! `u` is `(d_edge - R)/R`, so `u = -1` at the blast centre and `u → 0` at the rim; the exponent
//! reshapes the curve without moving its endpoints, and `2.0` (the default) replays the vanilla
//! instructions bit for bit.
//!
//! Which ammo an explosion belongs to is decided by the four values
//! `Body_InitializeCannonShell` copied out of the ammo record (`explosive`, `penetrative`,
//! `incendiary`, logic id) — see [`ammo`]. Nothing is written into the game's objects: the mod
//! only reads the body and returns a number.
//!
//! Config: `Modloader/config/customizable_explosions_radius.json`. Every key defaults to vanilla, so an untouched file
//! installs nothing at all.

highfleet_mod_api::export_logger!();

mod ammo;
mod config;
mod mem;
mod patches;

use std::{
    ffi::{c_char, CStr},
    mem::{size_of, MaybeUninit},
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

use patchy::PatchSession;
use windows_sys::Win32::System::{
    LibraryLoader::GetModuleHandleA,
    Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_GUARD, PAGE_NOACCESS},
};

const IMAGE_BASE: usize = 0x1_4000_0000;
const _: () = assert!(IMAGE_BASE == 0x140000000);

/// The validated config, leaked once so the hooks can reach it without a lock.
static SNAPSHOT: OnceLock<&'static config::Snapshot> = OnceLock::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn snapshot() -> Option<&'static config::Snapshot> {
    SNAPSHOT.get().copied()
}

fn publish(config: config::Snapshot) {
    let leaked = Box::leak(Box::new(config));
    let _ = SNAPSHOT.set(leaked);
}

/// Reads `T` from `address`. Every caller proves the range readable first.
pub(crate) unsafe fn read<T: Copy>(address: usize) -> T {
    // SAFETY: every caller checks `readable` for the range first.
    unsafe { (address as *const T).read_unaligned() }
}

/// True when `size` bytes at `address` sit in a committed, readable, guard-free page.
pub(crate) fn readable(address: usize, size: usize) -> bool {
    if address < 0x1_0000 {
        return false;
    }
    let mut information = MaybeUninit::<MEMORY_BASIC_INFORMATION>::uninit();
    // SAFETY: VirtualQuery only inspects an address; the buffer is sized and aligned for the struct.
    let queried = unsafe {
        VirtualQuery(
            address as *const _,
            information.as_mut_ptr(),
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if queried != size_of::<MEMORY_BASIC_INFORMATION>() {
        return false;
    }
    // SAFETY: VirtualQuery returned a complete structure.
    let information = unsafe { information.assume_init() };
    if information.State != MEM_COMMIT
        || information.Protect == PAGE_NOACCESS
        || information.Protect & PAGE_GUARD != 0
    {
        return false;
    }
    let region_offset = address.saturating_sub(information.BaseAddress as usize);
    size <= information.RegionSize.saturating_sub(region_offset)
}

/// Waits for `bytes` to appear at `address` (the Steam build decrypts itself during loader start).
fn wait_for(address: usize, bytes: &[u8]) -> Result<(), String> {
    let mut problem = String::from("not readable");
    for attempt in 0..=20 {
        if readable(address, bytes.len()) {
            // SAFETY: just proved readable for exactly this length.
            let current = unsafe { std::slice::from_raw_parts(address as *const u8, bytes.len()) };
            if current == bytes {
                if attempt > 0 {
                    log::info!("hf_customizable_explosions_radius: {address:#x} matched after {attempt} retr(ies)");
                }
                return Ok(());
            }
            problem = format!("bytes {current:02x?} differ from the Steam 1.163 build");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(format!("{address:#x}: {problem}; not patched"))
}

/// Installs the three patches as one batch. Each site is byte-verified first; a site that does not
/// match is reported and skipped, and the rest still go in.
unsafe fn install() -> Result<usize, String> {
    let radius_ready = wait_for(patches::RADIUS_SITE, &patches::RADIUS_STOLEN);
    let falloff_ready = wait_for(patches::FALLOFF_SITE, &patches::FALLOFF_STOLEN);
    let record_ready = wait_for(patches::RECORD_SITE, &patches::RECORD_STOLEN);
    if let Err(error) = &radius_ready {
        log::error!(
            "hf_customizable_explosions_radius: the radius site {:#x} is not the 1.163 build: {error} (the radius stays \
             vanilla; the fall-off can still install)",
            patches::RADIUS_SITE
        );
    }
    if let Err(error) = &falloff_ready {
        log::error!(
            "hf_customizable_explosions_radius: the fall-off site {:#x} is not the 1.163 build: {error} (the fall-off stays \
             vanilla; the radius can still install)",
            patches::FALLOFF_SITE
        );
    }
    if let Err(error) = &record_ready {
        log::error!(
            "hf_customizable_explosions_radius: the visual site {:#x} is not the 1.163 build: {error} (the explosion \
             picture stays vanilla; the radius and fall-off can still install)",
            patches::RECORD_SITE
        );
    }

    let mut session = PatchSession::new();
    let mut patched = 0usize;

    if radius_ready.is_ok() {
        // SAFETY: the five bytes at the site were just verified.
        match unsafe {
            session.detour_trampoline(
                patches::RADIUS_SITE,
                patches::RADIUS_STOLEN.len(),
                patches::radius_trampoline(),
            )
        } {
            Ok(_) => {
                patched += 1;
                log::info!(
                    "hf_customizable_explosions_radius: radius override at {:#x} (Body_Explode)",
                    patches::RADIUS_SITE
                );
            }
            Err(error) => log::error!(
                "hf_customizable_explosions_radius: the radius trampoline could not be prepared: {error} (radius stays vanilla)"
            ),
        }
    }

    // SAFETY: the twelve bytes at the site were verified above.
    if falloff_ready.is_ok() {
        match unsafe {
            session.detour_trampoline(
                patches::FALLOFF_SITE,
                patches::FALLOFF_STOLEN.len(),
                patches::falloff_trampoline(),
            )
        } {
            Ok(_) => {
                patched += 1;
                log::info!(
                    "hf_customizable_explosions_radius: fall-off override at {:#x} (Body_AreaDamageFromBlast)",
                    patches::FALLOFF_SITE
                );
            }
            Err(error) => log::error!(
                "hf_customizable_explosions_radius: the fall-off trampoline could not be prepared: {error} (fall-off stays \
                 vanilla)"
            ),
        }
    }

    // SAFETY: the five bytes at the site were verified above.
    if record_ready.is_ok() {
        match unsafe {
            session.detour_trampoline(
                patches::RECORD_SITE,
                patches::RECORD_STOLEN.len(),
                patches::record_trampoline(),
            )
        } {
            Ok(_) => {
                patched += 1;
                log::info!(
                    "hf_customizable_explosions_radius: visual power at {:#x} (Body_Explode record)",
                    patches::RECORD_SITE
                );
            }
            Err(error) => log::error!(
                "hf_customizable_explosions_radius: the visual-record trampoline could not be prepared: {error} (the \
                 explosion picture stays vanilla)"
            ),
        }
    }

    if patched == 0 {
        return Err("no patch could be prepared".to_owned());
    }

    // SAFETY: every site was verified above; the session installs as one batch.
    match unsafe { session.install_permanently() } {
        Ok(()) => Ok(patched),
        Err(error) => Err(format!("not installed: {error}")),
    }
}

#[no_mangle]
unsafe extern "C" fn version(version: *const c_char) -> bool {
    let reported = if version.is_null() {
        "unknown".to_owned()
    } else {
        // SAFETY: the loader passes a live NUL-terminated version string.
        unsafe { CStr::from_ptr(version) }
            .to_string_lossy()
            .into_owned()
    };
    log::info!(
        "hf_customizable_explosions_radius: the modloader reports version {reported:?}; the per-site byte checks decide \
         whether this build is patched"
    );
    true
}

#[no_mangle]
unsafe extern "C" fn init() -> bool {
    // SAFETY: a null module name asks for the main module.
    let image_base = unsafe { GetModuleHandleA(std::ptr::null()) } as usize;
    log::info!(
        "hf_customizable_explosions_radius v{}: image base {image_base:#x}",
        env!("CARGO_PKG_VERSION")
    );
    if image_base != IMAGE_BASE {
        log::error!(
            "hf_customizable_explosions_radius: unexpected image base {image_base:#x} (want {IMAGE_BASE:#x}); not started"
        );
        return false;
    }

    let config = match config::load() {
        Ok(config) => config,
        Err(errors) => {
            for error in &errors {
                log::error!("hf_customizable_explosions_radius: config rejected: {error}");
            }
            log::error!(
                "hf_customizable_explosions_radius: {} problem(s) in {}; nothing is patched, every explosion stays vanilla",
                errors.len(),
                config::PATH
            );
            return true;
        }
    };
    if !config.enabled {
        log::info!(
            "hf_customizable_explosions_radius: disabled in {}",
            config::PATH
        );
        return true;
    }
    if config.is_vanilla() {
        log::info!(
            "hf_customizable_explosions_radius: {} configures nothing (radius, fall-off and damage are all null and `ammo` \
             is empty); no patch installed",
            config::PATH
        );
        return true;
    }
    if INSTALLED.load(Ordering::Relaxed) {
        return true;
    }
    publish(config);

    log::info!(
        "hf_customizable_explosions_radius: {} ammo override(s), verbose_logging={}",
        snapshot().map_or(0, |snapshot| snapshot.ammo.len()),
        snapshot().is_some_and(|snapshot| snapshot.verbose_logging)
    );

    match unsafe { install() } {
        Ok(count) => {
            INSTALLED.store(true, Ordering::Relaxed);
            log::info!("hf_customizable_explosions_radius: {count} patch(es) installed");
            true
        }
        Err(error) => {
            log::error!("hf_customizable_explosions_radius: not installed: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patches::{FALLOFF_CONTINUATION, FALLOFF_SITE, RADIUS_CONTINUATION, RADIUS_SITE};

    #[test]
    fn the_patch_sites_are_inside_the_1163_functions_they_replace() {
        // `Body_Explode` 0x140029b60-0x14002bb42, `Body_AreaDamageFromBlast` 0x14002cdc0-0x14002d0ed.
        assert!((0x140029b60..0x14002bb42).contains(&RADIUS_SITE));
        assert!((0x140029b60..0x14002bb42).contains(&RADIUS_CONTINUATION));
        assert!((0x14002cdc0..0x14002d0ed).contains(&FALLOFF_SITE));
        assert!((0x14002cdc0..0x14002d0ed).contains(&FALLOFF_CONTINUATION));
    }

    #[test]
    fn the_two_patches_do_not_overlap() {
        let radius = RADIUS_SITE..RADIUS_SITE + patches::RADIUS_STOLEN.len();
        let falloff = FALLOFF_SITE..FALLOFF_SITE + patches::FALLOFF_STOLEN.len();
        assert!(radius.end <= falloff.start || falloff.end <= radius.start);
    }
}
