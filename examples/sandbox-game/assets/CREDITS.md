# Where the textures and sounds come from

Everything here is under Creative Commons Zero (CC0 1.0,
http://creativecommons.org/publicdomain/zero/1.0/): free to use, change and
share; credit is welcome and not required.

## Textures: Voxel Pack, by Kenney (www.kenney.nl)

From https://opengameart.org/content/voxel-pack, `PNG/Tiles/`, at their own
128×128, without the alpha channel.

| File | From | Changed |
|---|---|---|
| `stone` | `stone` | |
| `dirt` | `dirt` | |
| `brick` | `brick_red` | |
| `grass_top` | `grass_top` | |
| `grass_side` | `dirt_grass` | |
| `sand` | `sand` | |
| `snow` | `snow` | |
| `sandstone` | `greystone` | recolored to tan |
| `scorched` | `gravel_dirt` | recolored to a dark ashen brown |
| `frost_top` | `snow` | darker and bluer, to tell it from snow |
| `frost_side` | `dirt_snow` | its snow as `frost_top` |
| `wood_side` | `trunk_side` | |
| `wood_top` | `trunk_top` | |
| `leaves` | `leaves` | |
| `needles` | `leaves` | darker and bluer: red at 55 %, green at 62 %, blue at 95 % |
| `cactus_side` | `cactus_side` | |
| `cactus_top` | `cactus_top` | |
| `cactus_bottom` | `cactus_inside` | |
| `water` | `water` | |

## Sounds

From these pages of https://opengameart.org/content/:

- **75**: `75-cc0-breaking-falling-hit-sfx`, by rubberduck
- **Various**: `various-sound-effects-0`, by Spring Spring
- **Fantozzi**: `fantozzis-footsteps-grasssand-stone`, by Fantozzi, submitted by
  qubodup
- **Snow**: `42-snow-and-gravel-footsteps`, by Corsica_S, submitted by qubodup;
  its files `Corsica_S-Walking_on_snow_covered_gravel_*`
- **Rock**: `breaking-rock`, by themightyglider
- **Leaves**: `20-rustles-dry-leaves`, by qubodup

Each was turned into a mono WAV of 16 bits, cut to fit 64 KB (ADR 0017) with a
fade, brought to one loudness for the steps, one for the breaks and one for the
blast, and its peaks softly limited. All are at 44.1 kHz but the blast, at
22.05 kHz: it is low, and so it lasts twice as long in the same bytes. A sound
of several files has them one over another, the later ones quieter and starting
a little after the first.

| File | From |
|---|---|
| `stone_step1`, `stone_step2` | Fantozzi `StoneL1`, `StoneR1` |
| `stone_break` | Various `break_stone`, 75 `rock_falling_01` |
| `dirt_step1`, `dirt_step2` | Snow `10`, `12` |
| `dirt_break` | Snow `10`, Rock `rock_break` |
| `brick_step1`, `brick_step2` | Fantozzi `StoneL2`, `StoneR2` |
| `brick_break` | 75 `rock_breaking_03`, `rock_falling_09` |
| `grass_step1`, `grass_step2` | Fantozzi `SandL1`, `SandR1` |
| `grass_break` | Fantozzi `SandL2`, Leaves `rustle09` |
| `blast` | Various `dull_explosion`, 75 `rock_falling_03`, `rock_falling_01` |
