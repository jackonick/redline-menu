# REDLINE Menu

A vehicle mod menu for GTA VI (Xbox Series build 1.0.2.1), built into
[larp](README-larp.md), a fork of [VIctory](https://github.com/Marvisak/VIctory).
Press **F11** in game.

**No game files are included.** You need your own copy of the game.

## Features

**Garage**
- Spawn any of 541 vehicles, sorted by make, including the game's named factory presets.
- Spawn options: sit inside, invincible, bulletproof tyres, no tracker.
- Teleport to the map waypoint and land on the ground (also on **F6**).
- Repair & wash, flip upright, and auto flip.
- Take off the hood, trunk or any door.

**Performance**
- Engine power in horsepower: "412 > 600 HP", up to 3000.
- Top speed, added in mph.

**Handling** (experimental, per car)
- Tyre grip, steering lock, brake force, brake bias, handbrake force.
- Power split: RWD, AWD front/rear share, or FWD.
- Suspension damping, anti-roll bars, downforce.

**Stance**
- Front and rear camber, front and rear track width, tyre width.
- The game's own stance parts: camber, wheel spacing, rim offset, wheel width.

**Sound**
- Car volume: +0 to +12 dB.
- Engine sound swap: give your car any of 207 cars' engine sounds. It keeps your car's own engine, exhaust and turbo upgrade levels.
- Cam: a chugging idle with Mild, Street, Race, Slow chug and Heavy chug presets. Only the sound changes; the revs are left alone.

**Effects**
- Burnout smoke: the game's own tyre smoke, denser and a little bigger.

**Saved tunes**
- Save a tune per car model.
- Optional auto-load when you get in, and auto-save of every change.

**Also included**
- [Manual 6](https://github.com/jackonick/Manual-6): manual gearbox with a clutch, on a controller. B and X together switch manual on and off; B shifts up, X shifts down, and LB is the clutch.
- A driving gauge: rev counter, gear, and speed in mph or km/h.

Menu keys:
- Up/Down (or the d-pad) to move.
- Left/Right to change a value or page through a list.
- Enter (or A) to select.
- Esc or Backspace (or B) to go back.
- F11 to hide.

## Install (Windows)

1. Download the release zip from [Releases](../../releases) and unpack it into a folder of its own.
2. Run
   ```
   larp.exe run "<game folder>\game_scarlett_master.exe" --execute
   ```
3. The first start translates the game's shaders. This takes a while, once.

On Linux, larp runs under Proton: see [README-LINUX.md](README-LINUX.md).

## Settings (environment variables)

| Variable | Effect |
|---|---|
| `LARP_VEH_MENU=0` | Turns the F11 menu off. |
| `LARP_GAUGE=0` | Turns the gauge off. |
| `LARP_GAUGE_UNITS=kmh` | Gauge in km/h. |
| `LARP_GAUGE_SCALE` | Gauge size, 0.5 to 2. |
| `VICTORY_MANUAL=1` | Start in manual. |
| `VICTORY_MANUAL=0` | Leave the gearbox mod out. |
| `LARP_TURN_LIMIT=1` | Keep the game's camera turn limit. By default it is removed, so motion vectors stay right in fast turns: less ghosting with upscalers and frame generation. |

Saved tunes are kept in `<data folder>\redline\tunes.txt`.

## Building

See [README-larp.md](README-larp.md).

The menu itself is in:
- `crates/larp-hle/src/vehmenu.rs`, `redline_tune.rs`, `fstyle.rs`
- `crates/larp-gpu/src/fui.rs`
- `crates/larp-loader/src/bench_route/`: `handling.rs`, `wheels.rs`, `stance.rs`, `carvol.rs`, `enginesnd.rs`, `smoke.rs`

## Credits

- **larp** and **VIctory** by Marvisak and contributors: the base. GPL-3.0-or-later.
- **Menyoo for GTA VI** (joeplenty, MIT): reference for some vehicle functions and offsets of this build.
- **ViceHook** (MIT): the approach for calling the game's natives.
- **SAS CNF LARP LAUNCHER** (SASKOMANDO, GPL-3.0): the fast-turn motion vector fix.
- **OpenVI**, **SixNG** and **SparkIV**: game data research.
- **Fira Sans Condensed** (SIL Open Font License 1.1): the menu's font, rendered into its atlas.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
