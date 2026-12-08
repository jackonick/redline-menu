//! REDLINE's tune for the car the player sits in, and the tunes saved per car model.
//!
//! The tune: engine power as a horsepower target (applied as the game's power multiplier, target over the
//! car's stock horsepower; when the stock is not known yet, a plain multiplier), and top speed added. Each
//! new car starts stock, or with its saved tune when auto-load is on; with auto-save on, every change is
//! kept for that car's model. Saved in `<LARP_DATA_DIR>/redline/tunes.txt` (one line a model).

use std::collections::BTreeMap;
use std::sync::Mutex;

use larp_loader::bench_route as spawner;
use larp_loader::bench_route::handling::{self, Handling};

/// Horsepower: a step, the least as a share of stock, the most.
pub const HP_STEP: f32 = 25.0;
pub const HP_LEAST_SHARE: f32 = 0.5;
pub const HP_MOST: f32 = 3000.0;
/// Without a stock reading: multiplier steps.
pub const MULT_STEP: f32 = 0.25;
pub const MULT_MOST: f32 = 20.0;
/// Top speed added, mph: a step and the most.
pub const TOP_STEP: u32 = 10;
pub const TOP_MOST: u32 = 300;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setup {
    /// Engine power asked, hp (None: stock).
    pub hp: Option<f32>,
    /// The multiplier used when the stock horsepower is not known.
    pub mult: f32,
    pub top_add: u32,
    /// Handling (experimental): multipliers of the car's own and set values.
    pub h: Handling,
    /// Stance: the game's part picked per kind (`stance::KINDS`), none stock.
    pub stance: [Option<u32>; 7],
    /// Free stance (camber, track, tyre width and size).
    pub wheels: Wheels,
    /// dB added to the car's sounds.
    pub volume: f32,
    /// Another car's engine sound (its object hash), none: the car's own.
    pub engine: Option<u32>,
    /// A cammed idle: 0 off, 1 mild, 2 street, 3 race, 4 slow chug, 5 fast lope.
    pub cam: u32,
}

pub use larp_loader::bench_route::wheels::Stance as Wheels;

pub const STOCK: Setup = Setup { hp: None, mult: 1.0, top_add: 0, h: handling::STOCK, stance: [None; 7], wheels: larp_loader::bench_route::wheels::STOCK, volume: 0.0, engine: None, cam: 0 };

impl Setup {
    pub fn is_stock(&self) -> bool {
        self.hp.is_none() && (self.mult - 1.0).abs() < 1e-3 && self.top_add == 0 && self.h == handling::STOCK && self.stance == [None; 7] && self.wheels == larp_loader::bench_route::wheels::STOCK && self.volume == 0.0 && self.engine.is_none() && self.cam == 0
    }
}

struct State {
    setup: Setup,
    /// The car (model key) the setup is for.
    car: Option<u64>,
    saved: BTreeMap<u64, Setup>,
    autoload: bool,
    autosave: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn path() -> Option<std::path::PathBuf> {
    Some(std::path::Path::new(&std::env::var_os("LARP_DATA_DIR")?).join("redline").join("tunes.txt"))
}

fn load() -> State {
    let mut st = State { setup: STOCK, car: None, saved: BTreeMap::new(), autoload: true, autosave: false };
    let Some(text) = path().and_then(|p| std::fs::read_to_string(p).ok()) else { return st };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(v) = line.strip_prefix("autoload=") {
            st.autoload = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("autosave=") {
            st.autosave = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("smoke=") {
            larp_loader::bench_route::smoke::set_level(v.trim().parse().unwrap_or(0));
        } else if let Some(rest) = line.strip_prefix("car ") {
            let mut parts = rest.split_whitespace();
            let Some(model) = parts.next().and_then(|m| u64::from_str_radix(m.trim_start_matches("0x"), 16).ok()) else { continue };
            let mut setup = STOCK;
            for kv in parts {
                match kv.split_once('=') {
                    Some(("hp", v)) => setup.hp = v.parse().ok().filter(|h: &f32| *h > 0.0),
                    Some(("mult", v)) => setup.mult = v.parse().unwrap_or(1.0),
                    Some(("top", v)) => setup.top_add = v.parse().unwrap_or(0),
                    Some((k, v)) => {
                        let opt = |v: &str| v.parse::<f32>().ok().filter(|x| x.is_finite());
                        let h = &mut setup.h;
                        match k {
                            "grip" => h.grip = opt(v).unwrap_or(1.0),
                            "steer" => h.steer = opt(v).unwrap_or(1.0),
                            "brake" => h.brake = opt(v).unwrap_or(1.0),
                            "handbrake" => h.handbrake = opt(v).unwrap_or(1.0),
                            "damping" => h.damping = opt(v).unwrap_or(1.0),
                            "antiroll" => h.antiroll = opt(v).unwrap_or(1.0),
                            "mass" => h.mass = opt(v).unwrap_or(1.0),
                            "downforce" => h.downforce = opt(v).unwrap_or(1.0),
                            "height" => h.height = opt(v).unwrap_or(0.0),
                            "brakebias" => h.brake_bias = opt(v),
                            "drivebias" => h.drive_bias = opt(v),
                            "camf" => setup.wheels.camber_front = opt(v).unwrap_or(0.0),
                            "camr" => setup.wheels.camber_rear = opt(v).unwrap_or(0.0),
                            "trkf" => setup.wheels.track_front = opt(v).unwrap_or(0.0),
                            "trkr" => setup.wheels.track_rear = opt(v).unwrap_or(0.0),
                            "tyw" => setup.wheels.width = opt(v).unwrap_or(1.0),
                            "tys" => setup.wheels.tyre = opt(v).unwrap_or(1.0),
                            "vol" => setup.volume = opt(v).unwrap_or(0.0),
                            "cam" => setup.cam = v.parse().unwrap_or(0).min(5),
                            "engine" => setup.engine = u32::from_str_radix(v.trim_start_matches("0x"), 16).ok(),
                            _ if k.starts_with("stance") => {
                                if let (Ok(i), Ok(item)) =
                                    (k[6..].parse::<usize>(), u32::from_str_radix(v.trim_start_matches("0x"), 16))
                                    && i < 7
                                {
                                    setup.stance[i] = Some(item);
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            st.saved.insert(model, setup);
        }
    }
    tracing::info!(cars = st.saved.len(), autoload = st.autoload, autosave = st.autosave, "redline: saved tunes read");
    st
}

fn write(st: &State) {
    let Some(path) = path() else { return };
    let mut out = String::from("# REDLINE saved tunes: one car model a line (hp: engine power asked; top: mph added)\n");
    out += &format!(
        "autoload={}\nautosave={}\nsmoke={}\n",
        u8::from(st.autoload),
        u8::from(st.autosave),
        larp_loader::bench_route::smoke::level()
    );
    for (model, s) in &st.saved {
        let hp = s.hp.map_or("-".to_owned(), |h| format!("{h:.0}"));
        let h = &s.h;
        let mut extra = format!(
            " grip={:.2} steer={:.2} brake={:.2} handbrake={:.2} damping={:.2} antiroll={:.2} mass={:.2} downforce={:.2} height={:.3}",
            h.grip, h.steer, h.brake, h.handbrake, h.damping, h.antiroll, h.mass, h.downforce, h.height
        );
        if let Some(b) = h.brake_bias {
            extra += &format!(" brakebias={b:.2}");
        }
        if let Some(b) = h.drive_bias {
            extra += &format!(" drivebias={b:.2}");
        }
        let wh = &s.wheels;
        extra += &format!(
            " camf={:.1} camr={:.1} trkf={:.3} trkr={:.3} tyw={:.2} tys={:.2} vol={:.0}",
            wh.camber_front, wh.camber_rear, wh.track_front, wh.track_rear, wh.width, wh.tyre, s.volume
        );
        if s.cam > 0 {
            extra += &format!(" cam={}", s.cam);
        }
        if let Some(e) = s.engine {
            extra += &format!(" engine={e:#010x}");
        }
        for (i, item) in s.stance.iter().enumerate() {
            if let Some(item) = item {
                extra += &format!(" stance{i}={item:#010x}");
            }
        }
        out += &format!("car {model:#018x} hp={hp} mult={:.2} top={}{extra} # {}\n", s.mult, s.top_add, car_name(*model));
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, out) {
        tracing::warn!(error = %e, "redline: saved tunes not written");
    }
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(load))
}

/// The car's name from the menu's list, else its model key.
pub fn car_name(model: u64) -> String {
    crate::vehmenu_list::VEHICLES
        .iter()
        .find(|v| v.2 == model)
        .map_or_else(|| format!("Car {:08x}", model >> 32), |v| format!("{} {}", v.0, v.1))
}

/// The car's stock horsepower, once read.
///
/// Read from the gearbox, which can for a moment be a nearby car's (2026-12-07: the multiplier swung between
/// x0.49 and x1.0): a reading counts once it has held for ten looks in a row, and is then kept for this car.
pub fn stock_hp() -> Option<f32> {
    #[cfg(windows)]
    {
        struct Seen {
            car: Option<u64>,
            kept: Option<f32>,
            last: f32,
            same: u32,
        }
        static SEEN: Mutex<Seen> = Mutex::new(Seen { car: None, kept: None, last: 0.0, same: 0 });
        let car = spawner::vehicle_model();
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if car.is_some() && car != seen.car {
            *seen = Seen { car, kept: None, last: 0.0, same: 0 };
        }
        if seen.kept.is_none()
            && let Some(r) = crate::manual_gearbox::power().map(|p| p.0).filter(|h| h.is_finite() && *h > 1.0)
        {
            if (r - seen.last).abs() < 0.5 {
                seen.same += 1;
                if seen.same >= 10 {
                    seen.kept = Some(r);
                    tracing::info!(hp = r, "redline: stock horsepower kept for this car");
                }
            } else {
                seen.last = r;
                seen.same = 0;
            }
        }
        seen.kept
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The multiplier a setup asks of the game.
fn multiplier(s: &Setup) -> f32 {
    match (s.hp, stock_hp()) {
        (Some(hp), Some(stock)) => (hp / stock).clamp(0.1, 100.0),
        _ => s.mult,
    }
}

fn push(st: &State) {
    spawner::set_tune(spawner::Tune { power: multiplier(&st.setup), top_speed_add: st.setup.top_add as f32 * 0.447_04 });
    // Ride height and wheel size are not offered (they did not work); a saved tune that has them gets neither.
    handling::set(Handling { height: 0.0, ..st.setup.h });
    let mut parts = st.setup.stance;
    parts[6] = None;
    larp_loader::bench_route::stance::set_all(parts);
    larp_loader::bench_route::wheels::set(larp_loader::bench_route::wheels::Stance { tyre: 1.0, ..st.setup.wheels });
    larp_loader::bench_route::carvol::set(st.setup.volume);
    larp_loader::bench_route::enginesnd::set(st.setup.engine);
    larp_loader::bench_route::carvol::set_cam(st.setup.cam);
}

/// One look, each input poll: a new car starts stock, or with its saved tune (auto-load).
pub fn tick() {
    // The stock reading settles over the first looks in a car.
    let _ = stock_hp();
    let car = spawner::vehicle_model();
    with(|st| {
        if car.is_none() || car == st.car {
            // The stock reading may come after the car did: the multiplier follows it.
            if car.is_some() && st.setup.hp.is_some() {
                push(st);
            }
            return;
        }
        st.car = car;
        let model = car.unwrap_or_default();
        st.setup = match st.saved.get(&model) {
            Some(s) if st.autoload => {
                tracing::info!(car = %car_name(model), ?s, "redline: saved tune loaded");
                *s
            }
            _ => STOCK,
        };
        push(st);
    });
}

pub fn setup() -> Setup {
    with(|st| st.setup)
}

pub fn car() -> Option<u64> {
    with(|st| st.car)
}

pub fn saved() -> Option<Setup> {
    with(|st| st.car.and_then(|c| st.saved.get(&c).copied()))
}

pub fn autoload() -> bool {
    with(|st| st.autoload)
}

pub fn autosave() -> bool {
    with(|st| st.autosave)
}

/// Changes the tune; auto-saved for this car when auto-save is on.
pub fn change(f: impl FnOnce(&mut Setup)) {
    with(|st| {
        f(&mut st.setup);
        push(st);
        if st.autosave
            && let Some(c) = st.car
        {
            st.saved.insert(c, st.setup);
            write(st);
        }
    });
}

/// Engine power one step up or down (hp from the stock reading, or a multiplier without one).
pub fn step_power(up: bool) {
    let stock = stock_hp();
    change(|s| match stock {
        Some(stock) => {
            let now = s.hp.unwrap_or(stock);
            // Steps on round numbers: 412 goes to 425, then 450...
            let next = if up {
                ((now / HP_STEP).floor() + 1.0) * HP_STEP
            } else {
                ((now / HP_STEP).ceil() - 1.0) * HP_STEP
            };
            let next = next.clamp(stock * HP_LEAST_SHARE, HP_MOST);
            // Back across stock: stock itself.
            s.hp = if (now - stock) * (next - stock) < 0.0 || (next - stock).abs() < 1.0 { None } else { Some(next) };
            s.mult = 1.0;
        }
        None => {
            s.mult = (s.mult + if up { MULT_STEP } else { -MULT_STEP }).clamp(0.25, MULT_MOST);
        }
    });
}

pub fn step_top(up: bool) {
    change(|s| s.top_add = if up { (s.top_add + TOP_STEP).min(TOP_MOST) } else { s.top_add.saturating_sub(TOP_STEP) });
}

/// Saves the tune for this car; false out of a car.
pub fn save() -> bool {
    with(|st| {
        let Some(c) = st.car else { return false };
        st.saved.insert(c, st.setup);
        write(st);
        true
    })
}

/// Loads this car's saved tune; false if none.
pub fn load_saved() -> bool {
    with(|st| {
        let Some(s) = st.car.and_then(|c| st.saved.get(&c).copied()) else { return false };
        st.setup = s;
        push(st);
        true
    })
}

pub fn reset() {
    with(|st| {
        st.setup = STOCK;
        push(st);
    });
}

/// Forgets this car's saved tune; false if none.
pub fn delete() -> bool {
    with(|st| {
        let removed = st.car.is_some_and(|c| st.saved.remove(&c).is_some());
        if removed {
            write(st);
        }
        removed
    })
}

pub fn set_autoload(on: bool) {
    with(|st| {
        st.autoload = on;
        write(st);
    });
}

pub fn set_autosave(on: bool) {
    with(|st| {
        st.autosave = on;
        if on && let Some(c) = st.car {
            st.saved.insert(c, st.setup);
        }
        write(st);
    });
}

/// The engine power row's text: "STOCK 412 > 600 HP" and the like.
pub fn power_text(s: &Setup) -> String {
    match (stock_hp(), s.hp) {
        (Some(stock), Some(hp)) => format!("{stock:.0}  >  {hp:.0} HP"),
        (Some(stock), None) => format!("{stock:.0} HP"),
        (None, Some(hp)) => format!("{hp:.0} HP"),
        (None, None) if (s.mult - 1.0).abs() > 1e-3 => format!("x{:.2}", s.mult),
        (None, None) => "STOCK".to_owned(),
    }
}

/// The engine power row's bar: how far toward the most.
pub fn power_share(s: &Setup) -> f32 {
    match (s.hp, stock_hp()) {
        (Some(hp), _) => hp / HP_MOST,
        (None, Some(stock)) => stock / HP_MOST,
        _ => (s.mult - 0.25) / (MULT_MOST - 0.25),
    }
}

/// A short line for a saved tune.
pub fn describe(s: &Setup) -> String {
    let mut parts = Vec::new();
    match s.hp {
        Some(hp) => parts.push(format!("{hp:.0} HP")),
        None if (s.mult - 1.0).abs() > 1e-3 => parts.push(format!("x{:.2}", s.mult)),
        None => {}
    }
    if s.top_add > 0 {
        parts.push(format!("+{} MPH", s.top_add));
    }
    if s.h != handling::STOCK {
        parts.push("HANDLING".to_owned());
    }
    if s.stance != [None; 7] || s.wheels != larp_loader::bench_route::wheels::STOCK {
        parts.push("STANCE".to_owned());
    }
    if parts.is_empty() { "STOCK".to_owned() } else { parts.join("  ") }
}

/// A handling row (experimental).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HRow {
    Grip,
    Steer,
    Brake,
    BrakeBias,
    Handbrake,
    DriveBias,
    Height,
    Damping,
    AntiRoll,
    Mass,
    Downforce,
}

/// (Weight is left out: the body's mass comes from the model's base record, not the car's own.)
pub const HROWS: [HRow; 9] = [
    HRow::Grip,
    HRow::Steer,
    HRow::Brake,
    HRow::BrakeBias,
    HRow::Handbrake,
    HRow::DriveBias,
    HRow::Damping,
    HRow::AntiRoll,
    HRow::Downforce,
];

impl HRow {
    pub fn label(self) -> &'static str {
        match self {
            HRow::Grip => "Tyre grip",
            HRow::Steer => "Steering lock",
            HRow::Brake => "Brake force",
            HRow::BrakeBias => "Brake bias",
            HRow::Handbrake => "Handbrake force",
            HRow::DriveBias => "Power split",
            HRow::Height => "Ride height",
            HRow::Damping => "Suspension damping",
            HRow::AntiRoll => "Anti-roll bars",
            HRow::Mass => "Weight",
            HRow::Downforce => "Downforce",
        }
    }
}

fn step_mult(v: &mut f32, up: bool, step: f32, lo: f32, hi: f32) {
    *v = ((*v + if up { step } else { -step }) / step).round() * step;
    *v = v.clamp(lo, hi);
}

fn step_opt(v: &mut Option<f32>, own: f32, up: bool, step: f32) {
    let now = v.unwrap_or(own);
    let next = (((now + if up { step } else { -step }) / step).round() * step).clamp(0.0, 1.0);
    *v = if (next - own).abs() < step / 2.0 { None } else { Some(next) };
}

/// One step of a handling row.
pub fn step_handling(row: HRow, up: bool) {
    let own = handling::stock().unwrap_or_default();
    change(|s| {
        let h = &mut s.h;
        match row {
            HRow::Grip => step_mult(&mut h.grip, up, 0.05, 0.3, 3.0),
            HRow::Steer => step_mult(&mut h.steer, up, 0.05, 0.5, 2.0),
            HRow::Brake => step_mult(&mut h.brake, up, 0.1, 0.2, 5.0),
            HRow::BrakeBias => step_opt(&mut h.brake_bias, own.brake_bias, up, 0.05),
            HRow::Handbrake => step_mult(&mut h.handbrake, up, 0.1, 0.2, 5.0),
            HRow::DriveBias => step_opt(&mut h.drive_bias, own.drive_bias.max(0.0), up, 0.05),
            HRow::Height => {
                h.height = (((h.height + if up { 0.01 } else { -0.01 }) * 100.0).round() / 100.0).clamp(-0.15, 0.15);
            }
            HRow::Damping => step_mult(&mut h.damping, up, 0.1, 0.3, 3.0),
            HRow::AntiRoll => step_mult(&mut h.antiroll, up, 0.1, 0.0, 4.0),
            HRow::Mass => step_mult(&mut h.mass, up, 0.05, 0.5, 2.0),
            HRow::Downforce => step_mult(&mut h.downforce, up, 0.25, 0.0, 5.0),
        }
    });
}

fn split(front: f32) -> String {
    let f = (front * 100.0).round() as u32;
    match f {
        0 => "RWD".to_owned(),
        100 => "FWD".to_owned(),
        _ => format!("AWD {f}/{}", 100 - f),
    }
}

/// A handling row's text, whether it differs from stock, and its bar (0 to 1; below 0 none).
pub fn handling_text(row: HRow, s: &Setup) -> (String, bool, f32) {
    let own = handling::stock();
    let h = &s.h;
    let mult = |v: f32, hi: f32| (format!("x{v:.2}"), (v - 1.0).abs() > 1e-3, v / hi);
    match row {
        HRow::Grip => mult(h.grip, 3.0),
        HRow::Steer => match own {
            Some(o) if o.steer_deg > 0.0 => (
                if (h.steer - 1.0).abs() > 1e-3 {
                    format!("{:.0}  >  {:.0} DEG", o.steer_deg, o.steer_deg * h.steer)
                } else {
                    format!("{:.0} DEG", o.steer_deg)
                },
                (h.steer - 1.0).abs() > 1e-3,
                h.steer / 2.0,
            ),
            _ => mult(h.steer, 2.0),
        },
        HRow::Brake => mult(h.brake, 5.0),
        HRow::Handbrake => mult(h.handbrake, 5.0),
        HRow::BrakeBias => {
            let v = h.brake_bias.or(own.map(|o| o.brake_bias)).unwrap_or(0.5);
            (format!("FRONT {:.0}%", v * 100.0), h.brake_bias.is_some(), v)
        }
        HRow::DriveBias => {
            let v = h.drive_bias.or(own.map(|o| o.drive_bias.max(0.0))).unwrap_or(0.0);
            (split(v), h.drive_bias.is_some(), v)
        }
        HRow::Height => {
            let cm = (h.height * 100.0).round() as i32;
            (if cm == 0 { "STOCK".to_owned() } else { format!("{cm:+} CM") }, cm != 0, (h.height + 0.15) / 0.3)
        }
        HRow::Damping => mult(h.damping, 3.0),
        HRow::AntiRoll => mult(h.antiroll, 4.0),
        HRow::Mass => match own {
            Some(o) if o.mass_kg > 0.0 => (
                if (h.mass - 1.0).abs() > 1e-3 {
                    format!("{:.0}  >  {:.0} KG", o.mass_kg, o.mass_kg * h.mass)
                } else {
                    format!("{:.0} KG", o.mass_kg)
                },
                (h.mass - 1.0).abs() > 1e-3,
                h.mass / 2.0,
            ),
            _ => mult(h.mass, 2.0),
        },
        HRow::Downforce => mult(h.downforce, 5.0),
    }
}

/// One step of a stance kind through the car's parts: stock, then each part, then stock again.
pub fn step_stance(kind: usize, up: bool) {
    let items = larp_loader::bench_route::stance::offer().items[kind].clone();
    if items.is_empty() {
        return;
    }
    change(|s| {
        let at = s.stance[kind].and_then(|i| items.iter().position(|&x| x == i));
        let n = items.len() as isize;
        // -1 is stock.
        let now = at.map_or(-1, |a| a as isize);
        let next = if up { now + 1 } else { now - 1 };
        let next = if next >= n { -1 } else if next < -1 { n - 1 } else { next };
        s.stance[kind] = (next >= 0).then(|| items[next as usize]);
    });
}

/// A stance row's text and bar.
pub fn stance_text(kind: usize, s: &Setup) -> (String, bool, f32) {
    let items = &larp_loader::bench_route::stance::offer().items[kind];
    if items.is_empty() {
        return ("NOT ON THIS CAR".to_owned(), false, -1.0);
    }
    match s.stance[kind].and_then(|i| items.iter().position(|&x| x == i)) {
        Some(a) => (format!("PART {} / {}", a + 1, items.len()), true, (a + 1) as f32 / items.len() as f32),
        None => ("STOCK".to_owned(), false, 0.0),
    }
}

/// A free stance row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WRow {
    CamberFront,
    CamberRear,
    TrackFront,
    TrackRear,
    Width,
    Tyre,
}

/// (Ride height and wheel size are left out: in game they moved the tyres, not the body, 2026-12-07.)
pub const WROWS: [WRow; 5] = [WRow::CamberFront, WRow::CamberRear, WRow::TrackFront, WRow::TrackRear, WRow::Width];

impl WRow {
    pub fn label(self) -> &'static str {
        match self {
            WRow::CamberFront => "Front camber",
            WRow::CamberRear => "Rear camber",
            WRow::TrackFront => "Front track width",
            WRow::TrackRear => "Rear track width",
            WRow::Width => "Tyre width",
            WRow::Tyre => "Wheel size",
        }
    }
}

fn step_to(v: &mut f32, up: bool, step: f32, lo: f32, hi: f32) {
    *v = (((*v + if up { step } else { -step }) / step).round() * step).clamp(lo, hi);
}

pub fn step_wheels(row: WRow, up: bool) {
    change(|s| {
        let w = &mut s.wheels;
        match row {
            WRow::CamberFront => step_to(&mut w.camber_front, up, 0.5, -15.0, 15.0),
            WRow::CamberRear => step_to(&mut w.camber_rear, up, 0.5, -15.0, 15.0),
            WRow::TrackFront => step_to(&mut w.track_front, up, 0.005, -0.10, 0.25),
            WRow::TrackRear => step_to(&mut w.track_rear, up, 0.005, -0.10, 0.25),
            WRow::Width => step_to(&mut w.width, up, 0.05, 0.5, 2.5),
            WRow::Tyre => step_to(&mut w.tyre, up, 0.02, 0.7, 1.5),
        }
    });
}

pub fn wheels_text(row: WRow, s: &Setup) -> (String, bool, f32) {
    let w = &s.wheels;
    let deg = |v: f32| (if v.abs() < 1e-3 { "STOCK".to_owned() } else { format!("{v:+.1} DEG") }, v.abs() >= 1e-3, (v + 15.0) / 30.0);
    let cm = |v: f32| {
        let c = v * 100.0;
        (if c.abs() < 0.05 { "STOCK".to_owned() } else { format!("{c:+.1} CM") }, c.abs() >= 0.05, (v + 0.10) / 0.35)
    };
    let x = |v: f32, lo: f32, hi: f32| (if (v - 1.0).abs() < 1e-3 { "STOCK".to_owned() } else { format!("x{v:.2}") }, (v - 1.0).abs() >= 1e-3, (v - lo) / (hi - lo));
    match row {
        WRow::CamberFront => deg(w.camber_front),
        WRow::CamberRear => deg(w.camber_rear),
        WRow::TrackFront => cm(w.track_front),
        WRow::TrackRear => cm(w.track_rear),
        WRow::Width => x(w.width, 0.5, 2.5),
        WRow::Tyre => x(w.tyre, 0.7, 1.5),
    }
}

pub fn step_volume(up: bool) {
    change(|s| s.volume = (s.volume + if up { 1.0 } else { -1.0 }).clamp(0.0, 12.0));
}

pub fn volume_text(s: &Setup) -> (String, bool, f32) {
    if s.volume <= 0.0 { ("STOCK".to_owned(), false, 0.0) } else { (format!("+{:.0} DB", s.volume), true, s.volume / 12.0) }
}

/// Burnout smoke for every car: off, more, thick, huge (kept with the saved tunes' settings).
pub fn step_smoke(up: bool) {
    let now = larp_loader::bench_route::smoke::level();
    let next = if up { (now + 1).min(3) } else { now.saturating_sub(1) };
    larp_loader::bench_route::smoke::set_level(next);
    with(|st| write(st));
}

pub fn smoke_text() -> (String, bool, f32) {
    let l = larp_loader::bench_route::smoke::level();
    (["OFF", "MORE", "THICK", "HUGE"][l as usize].to_owned(), l > 0, l as f32 / 3.0)
}

pub fn set_engine_sound(engine: Option<u32>) {
    change(|s| s.engine = engine);
}

pub fn step_cam(up: bool) {
    change(|s| s.cam = if up { (s.cam + 1).min(5) } else { s.cam.saturating_sub(1) });
}

pub fn cam_text(s: &Setup) -> (String, bool, f32) {
    (["STOCK", "MILD", "STREET", "RACE", "SLOW CHUG", "HEAVY CHUG"][s.cam.min(5) as usize].to_owned(), s.cam > 0, s.cam as f32 / 5.0)
}
