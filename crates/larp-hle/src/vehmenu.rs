//! The vehicle menu over the game, on F11: spawning only. A list of makes (alphabetical), then a make's
//! models and its named factory presets; four switches applied to every vehicle spawned: put the player in
//! the driver's seat, invincible, bulletproof tyres, and no tracker (owned by the player, not stolen).
//! Also: teleport to the map's waypoint, held over it until its ground loads and set down a foot above it;
//! repair and wash the current car; set it upright, by hand or by itself (auto flip, upside down 1.5 s).
//! Driven like the settings menu (F10): arrows or the d-pad / left stick, Enter or A, Escape or B; while
//! it is open the title gets no pad or keyboard input. The spawn itself runs in the game's script tick
//! through the game's own natives (`larp_loader::bench_route::spawn_vehicle`). `LARP_VEH_MENU=0`: off.

use std::time::{Duration, Instant};

use larp_loader::bench_route::{self as spawner, VehicleAsk};

use crate::settings::{BACK, CONFIRM, DOWN, LEFT, RIGHT, UP};
use crate::vehmenu_list::VEHICLES;

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(70);
/// Rows of the list shown at once; it scrolls past them.
const VISIBLE: usize = 12;

/// The switches, in the order shown (after the teleport row).
const SWITCHES: [&str; 5] = ["Spawn inside", "Invincible", "Bulletproof tyres", "No tracker", "Auto flip"];
/// The action rows at the top: (label, what it says beside it).
const ACTIONS: [(&str, &str); 3] =
    [("Teleport to waypoint", "lands on the ground"), ("Repair & wash", "your current car"), ("Flip upright", "your current car")];
/// The parts Remove takes off: (label, the game's door index; -1 all).
const PARTS: [(&str, i32); 7] =
    [("Hood", 4), ("Trunk", 5), ("Driver door", 0), ("Passenger door", 1), ("Rear left door", 2), ("Rear right door", 3), ("All doors", -1)];

/// A row of the top list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Action(usize),
    Power,
    Top,
    Part,
    Handling(crate::redline_tune::HRow),
    Stance(usize),
    Wheels(crate::redline_tune::WRow),
    Volume,
    EngineSound,
    Cam,
    Smoke,
    Save,
    Load,
    Reset,
    Delete,
    AutoLoad,
    AutoSave,
    Switch(usize),
    Make(usize),
}

/// The top list's rows, with the sections they start.
fn rows() -> &'static [(Row, Option<&'static str>)] {
    static ROWS: std::sync::OnceLock<Vec<(Row, Option<&'static str>)>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| {
        let mut r = Vec::new();
        for i in 0..ACTIONS.len() {
            r.push((Row::Action(i), (i == 0).then_some("QUICK ACTIONS")));
        }
        r.push((Row::Power, Some("PERFORMANCE")));
        r.push((Row::Top, None));
        r.push((Row::Part, None));
        r.push((Row::Volume, Some("SOUND")));
        r.push((Row::EngineSound, None));
        r.push((Row::Cam, None));
        r.push((Row::Smoke, Some("EFFECTS")));
        for (k, h) in crate::redline_tune::HROWS.iter().enumerate() {
            r.push((Row::Handling(*h), (k == 0).then_some("HANDLING  (EXPERIMENTAL)")));
        }
        for (k, w) in crate::redline_tune::WROWS.iter().enumerate() {
            r.push((Row::Wheels(*w), (k == 0).then_some("STANCE")));
        }
        // The game's suspension parts (the last kind) are left out with ride height: unproven in game.
        for k in 0..larp_loader::bench_route::stance::KINDS.len() - 1 {
            r.push((Row::Stance(k), (k == 0).then_some("STANCE PARTS  (THE GAME'S)")));
        }
        r.push((Row::Save, Some("SAVED TUNES")));
        r.push((Row::Load, None));
        r.push((Row::Reset, None));
        r.push((Row::Delete, None));
        r.push((Row::AutoLoad, None));
        r.push((Row::AutoSave, None));
        for k in 0..SWITCHES.len() {
            r.push((Row::Switch(k), (k == 0).then_some("SPAWN OPTIONS")));
        }
        for k in 0..makes().len() {
            r.push((Row::Make(k), (k == 0).then_some("MANUFACTURERS")));
        }
        r
    })
}

/// The auto flip switch's index.
const AUTO_FLIP: usize = 4;

struct Menu {
    open: bool,
    /// The make whose vehicles are listed; none: the makes.
    make: Option<usize>,
    /// The cursor and the first row shown, on the makes list and on a make's list.
    cursor: [usize; 2],
    top: [usize; 2],
    switches: [bool; 5],
    /// The part Remove takes off.
    part: usize,
    held: u32,
    repeat: Option<(u32, Instant)>,
    /// Closed, and the title gets nothing until all is let go.
    swallow: bool,
    /// The engine sound list is open (its rows: stock, then `ENGINE_SOUNDS`).
    sounds: bool,
    note: Option<String>,
    /// A spawn was asked and its result not yet seen.
    waiting: bool,
}

static MENU: std::sync::Mutex<Menu> = std::sync::Mutex::new(Menu {
    open: false,
    make: None,
    cursor: [0; 2],
    top: [0; 2],
    switches: [true; 5],
    part: 0,
    held: 0,
    repeat: None,
    swallow: false,
    sounds: false,
    note: None,
    waiting: false,
});

/// The makes, in the list's order (it is sorted by make).
fn makes() -> &'static [&'static str] {
    static MAKES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    MAKES.get_or_init(|| {
        let mut out: Vec<&'static str> = Vec::new();
        for &(make, ..) in VEHICLES {
            if out.last() != Some(&make) {
                out.push(make);
            }
        }
        out
    })
}

/// A make's vehicles, as indices into [`VEHICLES`].
fn of_make(make: &str) -> Vec<usize> {
    (0..VEHICLES.len()).filter(|&i| VEHICLES[i].0 == make).collect()
}

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_VEH_MENU").map_or(true, |v| v.trim() != "0"))
}

pub fn is_open() -> bool {
    MENU.lock().map(|m| m.open).unwrap_or(false)
}

/// A poll's input: `held` the menu actions held (`crate::settings`' bits), `f11` the F11 key held,
/// `anything` any key or button held. True while the menu takes the input (the title then gets none).
pub fn input(held: u32, f11: bool, anything: bool) -> bool {
    if !enabled() {
        return false;
    }
    let mut m = MENU.lock().unwrap_or_else(|e| e.into_inner());
    const F11: u32 = 1 << 31;
    let held = held | if f11 { F11 } else { 0 };
    let pressed = held & !m.held;
    m.held = held;
    if pressed & F11 != 0 {
        if m.open {
            close(&mut m);
        } else {
            m.open = true;
            m.swallow = false;
            m.note = if spawner::vehicles_ready() {
                None
            } else {
                Some("Spawning is off: the game build or its natives are not the known ones.".into())
            };
            show(&m);
        }
        return true;
    }
    if !m.open {
        if m.swallow && anything {
            return true;
        }
        m.swallow = false;
        return false;
    }
    // A spawn's word: shown; a spawn done closes the menu.
    if let Some(note) = spawner::vehicle_note() {
        let done = note.starts_with("Spawned") || note.starts_with("Teleported");
        // Repair and flip: said in the menu, which stays open.
        m.note = Some(note);
        if done && m.waiting {
            m.waiting = false;
            close(&mut m);
            return true;
        }
        if note_ends_wait(m.note.as_deref()) {
            m.waiting = false;
        }
        show(&m);
    }
    let now = Instant::now();
    let mut act = pressed;
    match m.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            m.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => m.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            m.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        act_on(&mut m, act);
        if m.open {
            show(&m);
        }
    }
    true
}

/// F6 held (without Shift): on its press, the teleport to the waypoint (as the menu's first row), with the
/// menu shut or open.
pub fn f6(held: bool) {
    static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if HELD.swap(held, std::sync::atomic::Ordering::Relaxed) || !held || !enabled() {
        return;
    }
    let ok = spawner::teleport_to_waypoint();
    tracing::info!(started = ok, "vehicle menu: F6 teleport to the waypoint");
}

fn note_ends_wait(note: Option<&str>) -> bool {
    note.is_some_and(|n| n.contains("failed") || n.starts_with("Still") || n.starts_with("Busy"))
}

fn close(m: &mut Menu) {
    m.open = false;
    m.repeat = None;
    m.swallow = true;
    larp_gpu::fui::hide(larp_gpu::fui::Slot::Menu);
}

const SOUNDS: &[(&str, u32)] = larp_loader::bench_route::enginesnd::ENGINE_SOUNDS;

/// Rows of the list on the current level: the makes list has the switches first.
fn len(m: &Menu) -> usize {
    if m.sounds {
        return SOUNDS.len() + 1;
    }
    match m.make {
        None => rows().len(),
        Some(k) => of_make(makes()[k]).len(),
    }
}

fn act_on(m: &mut Menu, act: u32) {
    let level = usize::from(m.make.is_some() || m.sounds);
    let n = len(m);
    if n == 0 {
        return;
    }
    let at = m.cursor[level].min(n - 1);
    let row = (m.make.is_none() && !m.sounds).then(|| rows()[at].0);
    // Left / Right on a tune row change it.
    if let Some(Row::Handling(h)) = row
        && act & (LEFT | RIGHT) != 0
    {
        crate::redline_tune::step_handling(h, act & RIGHT != 0);
        return;
    }
    if row == Some(Row::Cam) && act & (LEFT | RIGHT) != 0 {
        crate::redline_tune::step_cam(act & RIGHT != 0);
        return;
    }
    if row == Some(Row::Smoke) && act & (LEFT | RIGHT) != 0 {
        crate::redline_tune::step_smoke(act & RIGHT != 0);
        return;
    }
    if row == Some(Row::Volume) && act & (LEFT | RIGHT) != 0 {
        crate::redline_tune::step_volume(act & RIGHT != 0);
        return;
    }
    if let Some(Row::Wheels(w)) = row
        && act & (LEFT | RIGHT) != 0
    {
        crate::redline_tune::step_wheels(w, act & RIGHT != 0);
        return;
    }
    if let Some(Row::Stance(k)) = row
        && act & (LEFT | RIGHT) != 0
    {
        crate::redline_tune::step_stance(k, act & RIGHT != 0);
        return;
    }
    if matches!(row, Some(Row::Power | Row::Top | Row::Part)) && act & (LEFT | RIGHT) != 0 {
        let up = act & RIGHT != 0;
        match row {
            Some(Row::Part) => {
                m.part = if up { (m.part + 1) % PARTS.len() } else { (m.part + PARTS.len() - 1) % PARTS.len() };
            }
            Some(Row::Power) => crate::redline_tune::step_power(up),
            _ => crate::redline_tune::step_top(up),
        }
        return;
    }
    let page = VISIBLE - 1;
    let to = if act & UP != 0 {
        if at == 0 { n - 1 } else { at - 1 }
    } else if act & DOWN != 0 {
        if at + 1 >= n { 0 } else { at + 1 }
    } else if act & LEFT != 0 {
        at.saturating_sub(page)
    } else if act & RIGHT != 0 {
        (at + page).min(n - 1)
    } else {
        at
    };
    m.cursor[level] = to;
    if to < m.top[level] {
        m.top[level] = to;
    } else if to >= m.top[level] + VISIBLE {
        m.top[level] = to + 1 - VISIBLE;
    }
    if act & BACK != 0 {
        if m.sounds {
            m.sounds = false;
        } else if m.make.is_some() {
            m.make = None;
        } else {
            close(m);
        }
        return;
    }
    if act & CONFIRM == 0 {
        return;
    }
    use crate::redline_tune as tune;
    if m.sounds {
        let pick = at.checked_sub(1).map(|i| SOUNDS[i]);
        tune::set_engine_sound(pick.map(|p| p.1));
        m.note = Some(match pick {
            Some((name, _)) => format!("Engine sound: {name} (at your car's own upgrade levels)."),
            None => "Engine sound: your car's own.".to_owned(),
        });
        return;
    }
    let car = || tune::car().map_or_else(|| "this car".to_owned(), tune::car_name);
    match (m.make, row) {
        (None, Some(Row::Action(0))) => {
            if spawner::teleport_to_waypoint() {
                m.waiting = true;
                m.note = Some("Teleporting to the waypoint...".into());
            } else {
                m.note = Some("Teleport is off: the game build or its natives are not the known ones.".into());
            }
        }
        (None, Some(Row::Action(a))) => {
            let flip = a == 2;
            m.note = Some(if !spawner::vehicle_action(flip) {
                "Off: the game build or its natives are not the known ones.".into()
            } else if flip {
                "Flipping...".into()
            } else {
                "Repairing...".into()
            });
        }
        (None, Some(Row::Part)) => {
            let (label, door) = PARTS[m.part];
            m.note = Some(if spawner::remove_part(door) {
                format!("Taking off: {label}...")
            } else {
                "Off: the game build or its natives are not the known ones.".into()
            });
        }
        (None, Some(Row::Save)) => {
            m.note = Some(if tune::save() { format!("Tune saved for the {}.", car()) } else { "Get in a car to save its tune.".into() });
        }
        (None, Some(Row::Load)) => {
            m.note = Some(if tune::load_saved() { format!("Saved tune loaded for the {}.", car()) } else { format!("No saved tune for the {}.", car()) });
        }
        (None, Some(Row::Reset)) => {
            tune::reset();
            m.note = Some(format!("The {} is back to stock.", car()));
        }
        (None, Some(Row::Delete)) => {
            m.note = Some(if tune::delete() { format!("Saved tune deleted for the {}.", car()) } else { format!("No saved tune for the {}.", car()) });
        }
        (None, Some(Row::EngineSound)) => {
            m.sounds = true;
            let now = tune::setup().engine;
            let at = now.and_then(|e| SOUNDS.iter().position(|s| s.1 == e)).map_or(0, |i| i + 1);
            m.cursor[1] = at;
            m.top[1] = at.saturating_sub(VISIBLE / 2);
        }
        (None, Some(Row::AutoLoad)) => tune::set_autoload(!tune::autoload()),
        (None, Some(Row::AutoSave)) => tune::set_autosave(!tune::autosave()),
        (None, Some(Row::Switch(k))) => {
            m.switches[k] = !m.switches[k];
            if k == AUTO_FLIP {
                spawner::set_auto_flip(m.switches[k]);
            }
        }
        (None, Some(Row::Make(k))) => {
            m.make = Some(k);
            m.cursor[1] = 0;
            m.top[1] = 0;
        }
        (None, _) => {}
        (Some(k), _) => {
            let list = of_make(makes()[k]);
            let Some(&i) = list.get(at) else { return };
            let (make, name, model, preset) = VEHICLES[i];
            let ask = VehicleAsk {
                model,
                preset,
                name: format!("{make} {name}"),
                inside: m.switches[0],
                invincible: m.switches[1],
                bulletproof_tyres: m.switches[2],
                no_tracker: m.switches[3],
            };
            if spawner::spawn_vehicle(ask) {
                m.waiting = true;
                m.note = Some(format!("Spawning {make} {name}..."));
            } else {
                m.note = Some("Spawning is off: the game build or its natives are not the known ones.".into());
            }
        }
    }
}

/// What a row shows on its right.
enum Right {
    None,
    /// A value, dim unless selected.
    Value(String),
    /// A value changed with Left / Right: its text, whether it differs from the car's own, how far along
    /// its range (0 to 1).
    Tune(String, bool, f32),
    Switch(bool),
    /// A make's count of vehicles.
    Count(usize),
    Preset,
}

fn row_of(m: &Menu, list: Option<&[usize]>, i: usize) -> (String, Right) {
    use crate::redline_tune as tune;
    if m.sounds {
        let now = tune::setup().engine;
        return match i.checked_sub(1) {
            None => ("Stock (your car's own)".into(), Right::Switch(now.is_none())),
            Some(k) => (SOUNDS[k].0.into(), if now == Some(SOUNDS[k].1) { Right::Switch(true) } else { Right::None }),
        };
    }
    if let Some(list) = list {
        let (_, name, _, preset) = VEHICLES[list[i]];
        return (name.into(), if preset.is_some() { Right::Preset } else { Right::None });
    }
    let setup = tune::setup();
    match rows()[i].0 {
        Row::Action(a) => (ACTIONS[a].0.into(), Right::Value(ACTIONS[a].1.into())),
        Row::Power => ("Engine power".into(), Right::Tune(tune::power_text(&setup), setup.hp.is_some() || (setup.mult - 1.0).abs() > 1e-3, tune::power_share(&setup))),
        Row::Top => {
            let text = match spawner::vehicle_top_speed().map(|v| v * 2.236_936) {
                Some(b) if setup.top_add > 0 => format!("{:.0}  >  {:.0} MPH", b, b + setup.top_add as f32),
                Some(b) => format!("{b:.0} MPH"),
                None if setup.top_add > 0 => format!("+{} MPH", setup.top_add),
                None => "STOCK".to_owned(),
            };
            ("Top speed".into(), Right::Tune(text, setup.top_add > 0, setup.top_add as f32 / tune::TOP_MOST as f32))
        }
        Row::Part => ("Remove part".into(), Right::Tune(PARTS[m.part].0.to_uppercase(), false, -1.0)),
        Row::Smoke => {
            let (text, changed, share) = tune::smoke_text();
            ("Burnout smoke".into(), Right::Tune(text, changed, share))
        }
        Row::Cam => {
            let (text, changed, share) = tune::cam_text(&setup);
            ("Cam (idle lope)".into(), Right::Tune(text, changed, share))
        }
        Row::EngineSound => {
            let name = setup.engine.and_then(|e| SOUNDS.iter().find(|s| s.1 == e)).map_or("STOCK", |s| s.0);
            ("Engine sound".into(), Right::Value(name.to_uppercase()))
        }
        Row::Volume => {
            let (text, changed, share) = tune::volume_text(&setup);
            ("Car volume".into(), Right::Tune(text, changed, share))
        }
        Row::Wheels(w) => {
            let (text, changed, share) = tune::wheels_text(w, &setup);
            (w.label().into(), Right::Tune(text, changed, share))
        }
        Row::Stance(k) => {
            let (text, changed, share) = tune::stance_text(k, &setup);
            (larp_loader::bench_route::stance::KINDS[k].0.into(), Right::Tune(text, changed, share))
        }
        Row::Handling(h) => {
            let (text, changed, share) = tune::handling_text(h, &setup);
            (h.label().into(), Right::Tune(text, changed, share))
        }
        Row::Save => {
            let car = tune::car().map_or_else(|| "get in a car".to_owned(), tune::car_name);
            ("Save tune for this car".into(), Right::Value(car))
        }
        Row::Load => ("Load saved tune".into(), Right::Value(tune::saved().map_or_else(|| "none saved".to_owned(), |s| tune::describe(&s)))),
        Row::Reset => ("Reset to stock".into(), Right::Value(tune::describe(&setup))),
        Row::Delete => ("Delete saved tune".into(), Right::None),
        Row::AutoLoad => ("Auto-load when I get in".into(), Right::Switch(tune::autoload())),
        Row::AutoSave => ("Auto-save my changes".into(), Right::Switch(tune::autosave())),
        Row::Switch(k) => (SWITCHES[k].into(), Right::Switch(m.switches[k])),
        Row::Make(k) => {
            let make = makes()[k];
            (make.into(), Right::Count(of_make(make).len()))
        }
    }
}

/// The menu's look: a racing game's garage list (`larp_gpu::fui`, `crate::fstyle`).
fn show(m: &Menu) {
    use crate::fstyle::*;
    use larp_gpu::fui::{Align, Face, Layer, Slot};
    let level = usize::from(m.make.is_some() || m.sounds);
    let n = len(m);
    let at = m.cursor[level].min(n.saturating_sub(1));
    let top = m.top[level];
    let list = m.make.map(|k| of_make(makes()[k]));
    let (x0, w) = (110.0f32, 640.0f32);
    let mut out = Vec::new();
    // A dark wash behind it, its right edge slanted.
    out.push(shaded(0.0, 0.0, x0 + w + 110.0, 1080.0, -160.0, [0.0, 0.0, 0.02, 0.55], [0.0, 0.0, 0.02, 0.40]));
    // The heading: where, the title with its pink mark, the count.
    let crumb = match m.make {
        None if m.sounds => "REDLINE  /  SOUND".to_owned(),
        None => "REDLINE  /  GARAGE".to_owned(),
        Some(k) => format!("REDLINE  /  {}", makes()[k].to_uppercase()),
    };
    out.push(text(x0 + 2.0, 104.0, 21.0, Face::Title, Align::Left, PINK, crumb));
    out.push(solid(x0, 118.0, 12.0, 58.0, 10.0, PINK));
    let title = match m.make {
        None if m.sounds => "ENGINE SOUND".to_owned(),
        None => "VEHICLES".to_owned(),
        Some(k) => makes()[k].to_uppercase(),
    };
    shadowed(&mut out, x0 + 30.0, 170.0, 68.0, Face::Title, Align::Left, WHITE, &title);
    out.push(text(x0 + w, 170.0, 28.0, Face::Title, Align::Right, DIM, format!("{} / {}", at + 1, n)));
    // The rows, with the makes list's sections.
    let (row_h, gap, label_h) = (46.0f32, 5.0f32, 34.0f32);
    let list_top = 196.0f32;
    let mut y = list_top;
    for i in top..(top + VISIBLE).min(n) {
        if list.is_none() && !m.sounds {
            if let Some(name) = rows()[i].1 {
                out.push(text(x0 + 2.0, y + 24.0, 19.0, Face::Title, Align::Left, with_alpha(WHITE, 0.62), name));
                let lw = larp_gpu::fui::measure(Face::Title, 19.0, name);
                out.push(solid(x0 + lw + 16.0, y + 17.0, w - lw - 16.0, 1.5, 0.0, with_alpha(WHITE, 0.18)));
                y += label_h;
            }
        }
        let selected = i == at;
        let (label, right) = row_of(m, list.as_deref(), i);
        if selected {
            out.push(shaded(x0 - 8.0, y - 2.0, w + 16.0, row_h + 4.0, 10.0, PINK, PINK_DEEP));
            out.push(solid(x0 - 8.0, y - 2.0, 5.0, row_h + 4.0, 10.0, WHITE));
        } else {
            out.push(panel(x0, y, w, row_h, 0.0));
        }
        let ink = if selected { WHITE } else { SOFT };
        out.push(text(x0 + 24.0, y + 31.0, 26.0, Face::Text, Align::Left, ink, label));
        let rx = x0 + w - 22.0;
        match right {
            Right::None => {}
            Right::Value(v) => out.push(text(rx, y + 30.0, 21.0, Face::Text, Align::Right, if selected { SOFT } else { DIM }, v)),
            Right::Count(c) => {
                out.push(text(rx, y + 31.0, 24.0, Face::Title, Align::Right, if selected { WHITE } else { DIM }, ">"));
                out.push(text(rx - 26.0, y + 30.0, 22.0, Face::Text, Align::Right, if selected { SOFT } else { DIM }, c.to_string()));
            }
            Right::Preset => {
                out.push(solid(rx - 84.0, y + 11.0, 84.0, 25.0, 6.0, if selected { WHITE } else { with_alpha(YELLOW, 0.9) }));
                out.push(text(rx - 42.0, y + 30.0, 17.0, Face::Title, Align::Centre, INK, "PRESET"));
            }
            Right::Switch(on) => {
                let (bx, bw) = (rx - 70.0, 70.0);
                let fill = match (on, selected) {
                    (true, false) => PINK,
                    (true, true) => WHITE,
                    (false, _) => with_alpha(WHITE, 0.14),
                };
                out.push(solid(bx, y + 10.0, bw, 27.0, 7.0, fill));
                let ink = match (on, selected) {
                    (true, false) => WHITE,
                    (true, true) => PINK_DEEP,
                    (false, _) => DIM,
                };
                out.push(text(bx + bw / 2.0, y + 30.0, 19.0, Face::Title, Align::Centre, ink, if on { "ON" } else { "OFF" }));
            }
            Right::Tune(v, changed, share) => {
                let colour = match (changed, selected) {
                    (_, true) => WHITE,
                    (true, false) => PINK,
                    (false, false) => SOFT,
                };
                let vx = rx - 26.0;
                out.push(text(vx, y + 31.0, 24.0, Face::Title, Align::Right, colour, v.clone()));
                if selected {
                    let vw = larp_gpu::fui::measure(Face::Title, 24.0, &v);
                    out.push(text(rx, y + 31.0, 24.0, Face::Title, Align::Right, WHITE, ">"));
                    out.push(text(vx - vw - 14.0, y + 31.0, 24.0, Face::Title, Align::Right, WHITE, "<"));
                }
                if share >= 0.0 {
                    meter(&mut out, x0 + 24.0, y + row_h - 7.0, w - 48.0, 3.0, share, if selected { WHITE } else { PINK });
                }
            }
        }
        y += row_h + gap;
    }
    // The scroll bar, when the list is longer than shown.
    if n > VISIBLE {
        let (sx, sh) = (x0 + w + 18.0, y - gap - list_top);
        out.push(solid(sx, list_top, 4.0, sh, 0.0, TRACK));
        let th = (sh * VISIBLE as f32 / n as f32).max(24.0);
        let ty = list_top + (sh - th) * top as f32 / (n - VISIBLE) as f32;
        out.push(solid(sx, ty, 4.0, th, 0.0, PINK));
    }
    y += 10.0;
    // What the last action said.
    if let Some(note) = m.note.as_deref().filter(|n| !n.is_empty()) {
        let bad = note.contains("failed") || note.contains(" off") || note.starts_with("Off");
        out.push(panel(x0, y, w, 42.0, 0.0));
        out.push(solid(x0, y, 6.0, 42.0, 0.0, if bad { RED } else { GREEN }));
        out.push(text(x0 + 22.0, y + 28.0, 21.0, Face::Text, Align::Left, SOFT, note.to_owned()));
        y += 52.0;
    }
    // The keys.
    let mut kx = x0;
    let ky = y + 6.0;
    kx = chip(&mut out, kx, ky, "UP / DOWN", "Move");
    let row = (m.make.is_none() && !m.sounds).then(|| rows()[at].0);
    let on_tune = matches!(row, Some(Row::Power | Row::Top | Row::Part | Row::Handling(_) | Row::Stance(_) | Row::Wheels(_) | Row::Volume | Row::Smoke | Row::Cam));
    kx = chip(&mut out, kx, ky, "< >", if on_tune { "Adjust" } else { "Page" });
    let enter = match (m.make, row) {
        _ if m.sounds => "Pick",
        (Some(_), _) => "Spawn",
        (None, Some(Row::Make(_) | Row::EngineSound)) => "Open",
        (None, Some(Row::Switch(_) | Row::AutoLoad | Row::AutoSave)) => "Toggle",
        (None, Some(Row::Power | Row::Top | Row::Handling(_) | Row::Stance(_) | Row::Wheels(_) | Row::Volume | Row::Smoke | Row::Cam)) => "",
        _ => "Select",
    };
    if !enter.is_empty() {
        kx = chip(&mut out, kx, ky, "ENTER", enter);
    }
    kx = chip(&mut out, kx, ky, "ESC / BKSP", "Back");
    chip(&mut out, kx, ky, "F11", "Hide");
    larp_gpu::fui::show(Slot::Menu, Layer { anchor: [0.0, 0.0], scale: 1.0, items: out });
}
