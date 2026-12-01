# Engine evidence behind `hf-customizable-explosions-radius`

All addresses are Steam 1.163 (`Highfleet.exe.unpacked.exe`, image base `0x140000000`), read in Ghidra on 2026-12-01.
Everything below is `[code]` unless marked otherwise.

## 1. Where the radius comes from

`Body_Explode` `0x140029b60`–`0x14002bb42`, in its first hundred bytes:

```text
140029bc5  MOVSS   XMM1, dword ptr [RCX + 0x2dc]     E = body->explosivePower
140029bcd  XORPS   XMM10, XMM10                      0.0
140029bd1  UCOMISS XMM1, XMM10                       \ E == 0 and
140029bd9  MOVSS   XMM0, dword ptr [RCX + 0x2e0]      > penetration == 0 and
140029be1  UCOMISS XMM0, XMM10                       /
140029be9  CMP     byte ptr [RCX + 0xec], 0x0        \ kind (a nuke sets 4 and
140029bf0  JNZ     0x140029bf9                       /
140029bf2  XOR     AL, AL                            -> return false: nothing to do
140029bf9  CMP     dword ptr [RCX + 0x2e4], 0x4      kind == 4  -> 0x14002bb50, the nuke path
140029c0c  ...                                       (leaves before the radius is computed)
140029c18  SQRTSS  XMM14, XMM1                       XMM14 = sqrt(E)
140029c2b  ADDSS   XMM14, XMM14                      XMM14 = 2*sqrt(E) = S
140029c30  MOVAPS  XMM13, XMM14
140029c34  MOVSS   XMM9, dword ptr [0x1403527a4]     0.5
140029c3d  MULSS   XMM13, XMM9                       XMM13 = S/2 = sqrt(E) = R   <-- patched
140029c42  MOVAPS  XMM1, XMM14
140029c46  DIVSS   XMM1, dword ptr [0x140352810]     5.0  -> [RBP+0xf0] = min(1, S/5)
                                        ...
140029c75  MOVAPS  XMM6, XMM12                       1.0
140029c79  CALL    0x140292a90                       Get_Profile_
140029c81  MOV     RDX, qword ptr [R14 + 0xb8]      the shooter creature
140029c88  CALL    0x140293920                       Profile_IsPlayerShip
140029cb1  MOVSS   XMM6, dword ptr [0x1403546f8]     0.66 when the shooter is not the player
140029cb9  MULSS   XMM14, XMM6                       S *= 0.66
140029cbe  MOVSS   dword ptr [RBP + 0xf8], XMM14     S is the blast's damage scale
```

The constants were read from the program:

| address | value |
|---|---|
| `0x1403527a4` | `0.5` |
| `0x1403546f8` | `0.66` |
| `0x140352810` | `5.0` |
| `0x1403524d8` | `1.0` |
| `0x1403524e0` | `100.0` |
| `0x14035282c` | `200.0` |

`XMM13` is the radius for the rest of the function, and nothing writes it again:

| use | address |
|---|---|
| gather radius, part 1 | `14002a060` `MOVAPS XMM6, XMM13` then `MAXSS XMM6, 200.0` (the AP floor) |
| gather radius, part 2 | `14002a075` – the same, for the frame-expanded branch |
| argument to the blast-centre helper `0x14002d0f0` | `14002a172` `MOVAPS XMM2, XMM13` |
| `Body_AreaDamageFromBlast` call 1 (direct hit) | `14002a509` `MOVAPS XMM3, XMM13` |
| call 2 (direct hit) | `14002a7e8` |
| call 3 (area candidate) | `14002a971` |
| call 4 (area candidate) | `14002aa52` |
| range test in the direct-hit branches | `14002a936`, `14002aa1c` `COMISS XMM13, [RDI-0x1c]` |
| camera shake | `14002abab` `MULSS XMM13, [0x1403527cc]` |

`XMM14` (the damage scale) is never derived from `XMM13`, so replacing `XMM13` changes reach without touching damage.
The four area calls pass `XMM2` separately: `XMM14` for the direct-hit call at `a7e8` and `XMM6` (visibility-scaled) for the area calls.

## 2. Where the fall-off comes from

`Body_AreaDamageFromBlast` `0x14002cdc0`–`0x14002d0ed`:

```text
14002cf3b  SUBSS   XMM1, XMM11                      XMM1 = d_edge - R
14002cf40  MOVAPS  XMM0, XMM8                       1.0
14002cf44  DIVSS   XMM0, XMM11                      1/R
14002cf49  MULSS   XMM1, XMM0                       XMM1 = u = (d_edge - R)/R
14002cf4d  MOVAPS  XMM6, XMM1                       \
14002cf50  MULSS   XMM6, XMM10                       \  XMM6 = S*u^2      <-- patched
14002cf55  MULSS   XMM6, XMM1                       /
14002cf59  MOVAPS  XMM0, XMM6
14002cf5c  MULSS   XMM0, XMM9                       5.0
14002cf61  CALL    0x1403365fa                      floorf
14002cf6c  CVTTSS2SI EDI, XMM0                      the damage integer
```

The arguments, from the prototype at `0x14002cdc0`:

| register / slot | meaning |
|---|---|
| `RCX` | the victim part |
| `RDX` (`RBP` after `14002cde4 MOV RBP,RDX`) | the exploder (shell); may be null |
| `XMM2` (`XMM10` after `14002ce09`) | the damage scale |
| `XMM3` (`XMM11`) | the radius `R` |
| `[RSP+0x28]` | the blast centre |
| `[RSP+0x30]` | the output fraction |

`u` is strictly inside `(-1, 0)`: `R <= d_edge` returns at `14002cf11` before this block, and `d_edge` is clamped at zero at `14002a274`.
So `|u|^exponent` never evaluates at an endpoint, and `powf` cannot see `0^negative`.

The same function is called from `b2CListener_PreSolve` at `0x140284960` (the decoy/truss proximity blast), which computes its own radius — that is why the exponent reaches that blast but the radius override does not.

## 3. How an explosion is tied back to an ammo

`Body_InitializeCannonShell` `0x140052a80`–`0x140053080` saves the ammo pointer in `RDI` at `0x140052a9a` and copies exactly four fields:

```text
140052b49  MOV EAX, dword ptr [RDI + 0x160]   explosive_power
140052b4f  MOV dword ptr [RBX + 0x2dc], EAX   -> body + 0x2dc
140052b55  MOV EAX, dword ptr [RDI + 0x164]   penetrative_power
140052b5b  MOV dword ptr [RBX + 0x2e0], EAX   -> body + 0x2e0
140052b61  MOV EAX, dword ptr [RDI + 0x168]   incendiary_power
140052b67  MOV dword ptr [RBX + 0x2e8], EAX   -> body + 0x2e8
140052b6d  MOV EAX, dword ptr [RDI + 0x150]   logic id
140052b73  MOV dword ptr [RBX + 0x3c4], EAX   -> body + 0x3c4
140052b79  TEST EAX, EAX
140052b7d  MOV byte ptr [RBX + 0x3c8], 0x1    logic != 0 sets the "has logic" byte
```

It also stores `meta = 0xd` at `body + 0x1c0` (`140052b38 MOV qword ptr [RBX + 0x1c0], 0xd`) and the layer `0xf` at `+0x1f0`.
`& 0xd == 0xd` is the game's own projectile test; missiles carry `0x15`/`0x25` and ship parts carry their class instead.
No field holds the ammo pointer, so the four copied values are the identity.

The table itself is `AmmoDefList` at `0x143a13be0` (begin) / `0x143a13be8` (end), stride `0x188`, built by `DefineAmmos` `0x140256f10`.
`item_name` is an `EscadraString` at `+0x08`. `ammo-extended` replaces the table's storage but keeps the record layout (`Ammo` is `0x188` with the same offsets), which is why the read happens at the first explosion rather than in `init`.

## 4. The patches

| site | bytes | replaced by |
|---|---|---|
| `0x140029c3d` | `f3 45 0f 59 e9` (`MULSS XMM13, XMM9`) | jump to a trampoline that calls the hook and does `MOVAPS XMM13, XMM0` |
| `0x14002cf4d` | `0f 28 f1` `f3 41 0f 59 f2` `f3 0f 59 f1` (12 bytes) | jump to a trampoline that calls the hook and does `MOVAPS XMM6, XMM0` |
| `0x14002ac89` | `f3 0f 11 40 10` (`MOVSS [RAX+0x10], XMM0`) | jump to a trampoline that calls the hook, replays the store and continues |

## 4a. The visible explosion

The picture is **not** spawned by `Body_Explode`. The blast routine queues a 0x24-byte record per
detonation and returns; a later pass builds the effect. Traced with a probe on
`FX_CreateRegisteredWithFrameSets` `0x140122200` during ground impacts:

```text
Body_Explode 14002ac39  New(0x24) -> the record; RAX kept in [RBP+0xe8]
             14002ac6c  record+0x00 = centre.x
             14002ac73  record+0x04 = centre.y
             14002ac78  record+0x08 = XMM14 (the dither value)
             14002ac7e  record+0x0c = body+0x2e4 (kind)
             14002ac81  MOVSS XMM0,[RBP+0xf8]        S = the damage scale
             14002ac89  record+0x10 = XMM0                                   <-- patched
             14002ac8e  record+0x14 = body+0x2e8 (incendiary)
World_ThermalPass 0x140128aee  drains the queue, RCX = record:
             XMM1 = [RCX+0x14], XMM3 = [RCX+0x10], R8D = [RCX+0x0c], ... -> call
FX_SpawnExplosionDebris 0x1401c7270
             1401c72ed  MOVAPS XMM7, XMM3            XMM7 = S
             1401c73a2  MULSS XMM7, 1.5
             1401c73ad  XMM10 = 50.0 ; MINSS XMM10, XMM7     clamp
             1401c7384  XMM10 = 2.0 when the record flag is set (the floor)
             1401c8391  sizeStart = (float)((double)XMM10 * 0.023)   ([0x140372248])
             1401c839d  sizeEnd   = sizeStart * 4.0                  ([0x1403547d0])
             1401c8395  FX+0x1c4 = sizeStart ; FX+0x1c8 = sizeEnd
             1401c83ad  FX+0x190 = 20.0 ; FX+0x194 = 40.0   particle life
```

`FX_SetupParticleEmission` then turns `sizeStart`/`sizeEnd` into each particle's size and growth
rate, and `FX_RenderParticles` passes `halfWidth = particle_size * FX+0x244` to
`Gfx_QuadRenderEx(quad, x, y, rotation, halfWidth, halfHeight)`.

So the visible size is `clamp(2, 1.5*S, 50) * 0.023` — a function of `explosive_power`, not of the
radius. Scaling the record's `S` is the fix: the record is visual-only, and the impact sound is
chosen from the same record, so the sound follows too.

## 4b. The effect `Body_Explode` spawns itself (and why it does not matter)

`Body_Explode` also contains its own `Media/Prt/airblast_01.psi` spawn, once per damaged victim
(`0x14002b2c2` and `0x14002b422`, frame sets `airblast_01/02/03` + `airblast_fire_01/02/03`, all in
`Media\Tex\Midground4.res`), sized `0.025 * clamp(1.5*R, 3, 50)`.

It never ran in play: two battle logs with 2 385 logged detonations produced zero calls to that
block, because it is entered only after the damaged-victim vector at `0x1403ef050` is non-empty and
`Body_Explode` returns early when it is not. A patch there was written, verified and then removed —
the effect is not the picture the player sees.



Trampoline shape, from `patchy`'s preserved call:

```text
radius:   MOV RCX,RSP ; MOV RDX,R14    (the exploding body)
falloff:  MOV RCX,RSP ; MOV RDX,RBP    (the exploding shell)
          MOVAPS XMM2,XMM1 ; MOVAPS XMM3,XMM10
```

`ReturnType::Xmm0` is what leaves the hook's `f32` in `XMM0` for the four-byte move into the game's register; with `ReturnType::None` patchy would put the old `XMM0` back.

Every encoding used here was checked against the game's own instructions:

| bytes | instruction | evidence |
|---|---|---|
| `44 0f 28 e8` | `MOVAPS XMM13, XMM0` | exact bytes at `0x140008d19` |
| `0f 28 f0` | `MOVAPS XMM6, XMM0` | exact bytes at `0x140005bba` |
| `0f 28 d1` | `MOVAPS XMM2, XMM1` | `0f 28 d3`/`0f 28 d0` at `0x140007fe6`/`0x1400073bd` |
| `41 0f 28 da` | `MOVAPS XMM3, XMM10` | `41 0f 28 de` at `0x1400090b6` |
| `48 89 e1` | `MOV RCX, RSP` | shipped in `hf_damage_log` and `hf_wish_tilt` |
| `4c 89 f2` | `MOV RDX, R14` | `4c 89 74 24 58` = `MOV [RSP+0x58], R14` at `0x140004c7b` |
| `48 89 ea` | `MOV RDX, RBP` | `49 89 6b 10` = `MOV [R11+0x10], RBP` at `0x14002cdc7` |

## 5. Traps

* **All three sites are mid-function.** `Body_Explode` holds `RSP` at 0 mod 16 (8 pushes + `SUB RSP,0x198`, entry at 8 mod 16), and `Body_AreaDamageFromBlast` too (`PUSH R14` + `SUB RSP,0xa0`). A function-entry hook needs `SUB RSP,8`; adding it here would call the hook 8 bytes off alignment. Both functions spill `XMM6`–`XMM11` themselves with `MOVAPS`, so a misaligned call faults immediately.
* **`XMM6`–`XMM15` are non-volatile** under the Windows x64 ABI, so the Rust hooks preserve them without any extra work. `XMM0`–`XMM5` are saved and restored by `patchy`.
* **`R14` and `RBP` are non-volatile as well**, so they survive the hook call and the trampoline can still read them afterwards — but the argument setup runs before the call anyway.
* **`RCX` at the radius site is still `this`**: `140029bc2 MOV R14,RCX` proves it at entry and nothing writes `RCX` before `0x140029c3d`. `R14` is used instead because it is explicit.
* **`RBP` is null for some callers** of `Body_AreaDamageFromBlast` (`14002cf88 TEST RBP,RBP`), so the fall-off hook must accept a null shell and fall back to the top-level knobs.
* **Zero radius is not usable.** `u = (d_edge - 0)/0` is `NaN` for a part the blast is inside, and the result goes through `CVTTSS2SI` into a damage integer. The config rejects `radius <= 0` for that reason and for no other.
