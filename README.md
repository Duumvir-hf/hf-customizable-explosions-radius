# hf-customizable-explosions-radius

Per-ammo explosion radius and damage fall-off for HighFleet, Steam 1.163.

In vanilla an explosion's radius and its damage are the same number read through a square root.
A shell with `explosive_power = E` gets a damage scale of `2*sqrt(E)` (times `0.66` unless the shooter is the player ship) and a radius of exactly `sqrt(E)`.
Every part within that radius takes `floor(5 * scale * (1 - d/R)^2)`, where `d` is the distance from the explosion to the part's edge.
Raising `explosive_power` to widen a shell therefore also makes it hit harder, and there is no way to change one without the other.

This mod separates them.
It replaces the radius the game derives from `explosive_power`, and it makes the fall-off curve configurable in its own right.
Both are per-ammo, and both fall back to the vanilla formula when an ammo is not configured.

## Configuration

`Modloader/config/customizable_explosions_radius.json`:

```json
{
  "enabled": true,
  "verbose_logging": false,
  "radius": null,
  "falloff_exponent": null,
  "damage_scale": null,
  "visual_scale": null,
  "ammo": {
    "ITEM_AMMO_130MM": { "radius": 12.0, "falloff_exponent": 1.5 }
  }
}
```

| key | meaning |
|---|---|
| `enabled` | `false` installs no patch at all. |
| `verbose_logging` | One log line per explosion with the resolved numbers. |
| `radius` | Blast reach **in game units**, for every explosion no `ammo` entry matches. `null` keeps vanilla `sqrt(explosive_power)`. |
| `falloff_exponent` | Shape of the curve. `2.0` is vanilla, `1.0` is linear, `0.5` is wide and flat, `3.0` or more concentrates the damage near the centre. `null` keeps vanilla. |
| `damage_scale` | Multiplies the damage every part takes from the blast. `1.0` is vanilla. |
| `visual_scale` | Multiplies the visible explosion of **every** explosion. `1.0` is vanilla. |
| `ammo` | `item_name` (case-insensitive) → per-ammo overrides. An ammo entry overrides the top-level key of the same name, field by field. |

The explosion's look is sized from the same `explosive_power` the radius used to be tied to, so a wider blast kept a small picture.
This mod scales the picture by the same ratio as the radius, so the smoke and fire reach as far as the blast does.

`visual_scale` is deliberately top-level only: the picture is chosen once per explosion, after the game has dropped the reference to the shell, so a per-ammo value could not be resolved there.
The per-ammo visual follows the radius instead — see *The picture* below.

The shipped file configures nothing, so installing the mod changes no explosion until you edit it.
A file with an empty `ammo` table and three `null`s is detected as inert: no patch is installed, and nothing is called.

An unknown key, a name that differs only by case from another, or a value that is not a finite number rejects the whole file with a message naming the key.
`radius` must be positive: the game divides by it, and a zero radius reaches the per-part loop with a `0/0` that becomes a NaN damage value.
Nothing else is clamped — `damage_scale: 0.0` is allowed and means the blast deals no damage, and a negative `falloff_exponent` inverts the curve.

## Units and a reference point

`radius` is the number the game calls `R`, the same units as every other distance in the game.
A ship part's own radius (`Body + 0x20c`) is a few units, and two adjacent parts on a large hull are typically 8 to 10 units apart.

Vanilla radii, from the 1.163 ammo records (`sqrt(explosive_power)`):

| ammo | `explosive_power` | vanilla radius |
|---|---|---|
| `ITEM_AMMO_37MM` / `_INC` | 0.3 | 0.55 |
| `ITEM_AMMO_100MM` | 14 | 3.74 |
| `ITEM_AMMO_130MM` / `_INC` | 20 | 4.47 |

So the 130 mm high-explosive round has a real radius of about 4.5 units, which is why a shell usually damages the part it hit and very little else.
`radius: 12.0` on that round is a 2.7× wider blast; `radius: 40` would reach across a whole hull.

## What the exponent does

With the radius held fixed, the damage a part at distance `d` takes is

```text
damage = 5 * scale * (1 - d/R)^exponent * damage_scale
```

`d` is measured to the part's edge, so `d = 0` is a part the explosion is touching and `d = R` is the rim.
`exponent: 2.0` is vanilla: a part three quarters of the way out takes 6 % of the centre damage.
`exponent: 1.0` is linear: the same part takes 25 %.
`exponent: 0.5` makes even the rim take a substantial fraction, and `exponent: 0.0` is flat damage all the way out (a "damage everything in the circle" setting).

The exponent does not change the damage at the centre.
It moves how that damage is spread outwards, which is also true for `damage_scale`, the deliberate exception: it moves the whole curve.
`damage_scale` also scales the incendiary dose the blast leaves on the parts it damages, because the game reuses the same damage value for the fire term; a weaker blast therefore also heats less.

## The picture

The explosion on screen is not the effect `Body_Explode` spawns directly.
`Body_Explode` queues a small record per detonation — position, kind, damage scale `S = 2*sqrt(E)`, incendiary power — and a later pass drains that queue and builds `Media/Prt/airblast_01.psi` from it.
The particle size is derived from `S` alone:

```text
particle size = clamp(2, 1.5 * S, 50) * 0.023
```

so the smoke and fire were tied to `explosive_power` just like the radius was, which is why a wide blast used to keep a small picture.
This mod multiplies the queued `S` by `configured radius / vanilla radius`, so the picture grows with the reach, and by `visual_scale` on top.
With nothing configured the multiplier is exactly `1.0`, so vanilla is untouched.

Two consequences worth knowing:

* The game clamps the size factor at 50, which is the equivalent of a 33-unit blast, so very large radii all give the same maximum picture.
* The record is visual-only, so scaling it cannot change damage, and the sound follows along because the game picks the impact sound from the same record.

## How an explosion is matched to an ammo

The game copies four values out of the ammo record into the shell when it is fired — explosive power, penetrative power, incendiary power and the projectile logic id — and keeps no pointer back to the record.
An explosion is therefore matched by those four values, and only for bodies the game flags as projectiles.
The table is read at the first explosion, not at startup, so `ammo-extended` has already rebuilt it by then.

One consequence: two ammo rows with all four values identical cannot be told apart.
The mod detects that at the first explosion, logs a warning naming the pair, and uses the radius of whichever comes first in the config.

## Compatibility

* **`ammo-extended`** — works with it and needs nothing from it. The ammo table is only read, never written, so `explosive_power` stays `ammo-extended`'s business. Its per-ammo `explosive_power` still sets the vanilla radius and the damage scale; this mod only replaces the radius.
* **`hf_damage_1151`** — patches `0x14002cf2d` and `0x14002cfb8`, both outside this mod's twelve bytes at `0x14002cf4d`, so both can be installed.
* **`hf_damage_log`** — hooks the entries of the same two functions; this mod patches inside them, so they do not collide.
* **`hf_hitscan`** — its impact blast goes through the same `Body_Explode`, but it stamps its own explosive power on the body, which matches no configured ammo, so its blasts keep the vanilla radius.
* **`highfleet-qol`** — no shared bytes.

## What it does not reach

* **Nukes.** The nuclear branch of the blast routine leaves before the radius is computed, so a nuke keeps its own enormous radius.
* **Missiles whose warhead power is armed by their logic** (the delayed 300 mm warhead sets `explosive_power` at arm time, not from the ammo row), and cluster sub-projectiles or fragments spawned by `ammo-extended`, which carry their own values rather than the ammo's.
* **The decoy blast.** A shell that fuses on a decoy fires a blast with its own hard-coded radius, which this mod does not change; the fall-off exponent still applies to it, because that is the same damage function.
* **AI ships.** Vanilla's radius has no side test — only the damage scale is reduced for non-player shooters — so a per-ammo radius applies to enemy guns with the same ammo as well.

## Requirements

Steam 1.163 with logdot's Modloader.
The mod checks the bytes at all three patch sites before writing anything; if a site is not the 1.163 build it says so in the log and leaves that site alone.
