# Changelog

Every build in this file is the exact binary that was installed in the game and tested in play.

## 1.0.0 — 2026-12-01

First release.
Verified in play: an explosion's damage reach, its damage fall-off and its size all follow the configured radius, and the impact sound follows the size.

Three patch sites, all mid-function, all byte-verified before writing:

| site | function | what it replaces |
|---|---|---|
| `0x140029c3d` | `Body_Explode` | the blast radius, `R = 0.5*S` |
| `0x14002cf4d` | `Body_AreaDamageFromBlast` | the fall-off, `S*u^2` |
| `0x14002ac89` | `Body_Explode` | the visual record's power, which sizes the explosion on screen |

* `radius` per ammo, in game units, with the vanilla `sqrt(explosive_power)` when unset.
* `falloff_exponent` per ammo, `2.0` reproducing vanilla bit for bit.
* `damage_scale` per ammo, `1.0` by default.
* `visual_scale`, top level only, multiplies every explosion's size.
* Unknown config keys, non-finite numbers and non-positive radii reject the whole file with the key named.

Build: `hf-customizable-explosions-radius` 1.0.0, 24 unit tests.
DLL `hf_customizable_explosions_radius.dll` sha256 `2FE1826DD0E8809D0012CD91C3DAF9C01DD509E84902967FEF294DE8714D2F2B` (342528 B).
Config `customizable_explosions_radius.json` sha256 `33380BA12AD5E1DE846E43388F14F5D01749AC6EA1A9E7CC248878B48834ACE6`.
