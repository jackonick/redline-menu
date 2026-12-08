//! REDLINE handling (experimental): the player's car's handling values, edited in memory.
//!
//! A car's handling is a set of typed components (chassis, wheels, suspension, downforce, ...) laid out as in
//! the handling PSO. Stock cars point into the shared loaded data, so before an edit the component is cloned
//! (its vtable's Clone, as the game does for a car with upgrades) and the car's component table is pointed at
//! the copy: other cars of the model are left alone. See `~/modref/handling-re/REPORT.md` (2026-12-07).
//!
//! The path: the vehicle (from its script handle, as GET_ENTITY_MODEL's handler resolves it, under the
//! natives' lock), its entity id (+0x9c), the wheel component (`get_veh_wheel_comp`), the first wheel object
//! (+0x98, twice), its component table (+0x1168): pointer array +0x18, group count +0x20, groups +0x28 (0x90
//! bytes: 16 control bytes, then 16 slots {u32 key, u32 index}). Components are told apart by their vtables.
//!
//! The wheels cache pointers to the components they were set up from, so after an edit they are set up again
//! (the game's own wheel re-setup, `resetup`). The body's mass comes from the model's base record, not the
//! car's own: not edited here.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{BASE, Entity, guarded, readable};
use std::sync::atomic::Ordering;

/// Offsets from the image base (build 1.0.2.1).
const RESOLVE_ENTITY: usize = 0xc5_1680;
const NATIVE_LOCK: usize = 0xaad_44e0;
const LOCK_ENTER: usize = 0x4b40;
const LOCK_LEAVE: usize = 0x4d9_dab0;
const GET_WHEEL_COMP: usize = 0x515_d910;
/// The handling component container (entity id → object; +0x60: "wheels need setting up again").
const HANDLING_CONTAINER: usize = 0x4fe_37f0;
/// The game's wheel refresh (wheel component, full): with full set it clears the wheels' cached component
/// pointers and sets wheels and axles up again from the current components, then runs the steps the game
/// always runs after (axle rebuild, the render notify): calling the inner re-setup (0x1458e5350) alone moved
/// the tyres but not the body (2026-12-07, `~/modref/handling-re/height/HEIGHT.md`).
const WHEEL_RESETUP: usize = 0x58e_5200;
const VT_CHASSIS: usize = 0x655_9480;
const VT_DOWNFORCE: usize = 0x655_94a0;
const VT_WHEELS: usize = 0x655_94c0;
const VT_SUSPENSION: usize = 0x655_94e0;
const VT_DRIVETRAIN: usize = 0x655_9520;

/// The player's car's drivetrain component (what its gearbox points at, +0x08), 0 out of a car: the manual
/// gearbox's way to know the player's gearbox even at idle, when no throttle shows which it is.
static PLAYER_DRIVETRAIN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn player_drivetrain() -> u64 {
    PLAYER_DRIVETRAIN.load(Ordering::Relaxed)
}

/// Twice a second from the idle look: the player's car's drivetrain component (none: out of a car).
pub(super) fn track_drivetrain(v: Option<Entity>) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let found = v
        .and_then(vehicle_ptr)
        .map(|ptr| slots(ptr))
        .and_then(|slots| {
            slots.into_iter().map(|(_, c)| c).find(|&c| {
                rd::<u64>(c).and_then(|vt| vt.checked_sub(base())).is_some_and(|rva| rva as usize == VT_DRIVETRAIN)
            })
        })
        .unwrap_or(0);
    PLAYER_DRIVETRAIN.store(found, Ordering::Relaxed);
}

/// What the menu asks of the player's car: multipliers of the car's own (1: stock), and set values where
/// `Some`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Handling {
    pub grip: f32,
    pub steer: f32,
    pub brake: f32,
    pub handbrake: f32,
    pub damping: f32,
    pub antiroll: f32,
    pub mass: f32,
    pub downforce: f32,
    /// Ride height change, metres (positive: higher).
    pub height: f32,
    /// Share of braking at the front (0 to 1).
    pub brake_bias: Option<f32>,
    /// Share of drive at the front (0 RWD, 1 FWD).
    pub drive_bias: Option<f32>,
    /// Front/rear grip balance.
    pub grip_balance: Option<f32>,
}

pub const STOCK: Handling = Handling {
    grip: 1.0,
    steer: 1.0,
    brake: 1.0,
    handbrake: 1.0,
    damping: 1.0,
    antiroll: 1.0,
    mass: 1.0,
    downforce: 1.0,
    height: 0.0,
    brake_bias: None,
    drive_bias: None,
    grip_balance: None,
};

/// The car's own values, for the menu to show.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stock {
    pub steer_deg: f32,
    pub brake_bias: f32,
    pub drive_bias: f32,
    pub grip_balance: f32,
    pub mass_kg: f32,
}

struct Comps {
    chassis: Option<u64>,
    wheels: Option<u64>,
    suspension: Option<u64>,
    downforce: Option<u64>,
}

/// One car's stock values (read from its components before any edit).
#[derive(Clone, Default)]
struct Own {
    mass: f32,
    steer: f32,
    drive_bias: f32,
    brake: f32,
    brake_bias: f32,
    handbrake: f32,
    grip_balance: f32,
    /// Per tyre entry: (peak, sliding).
    tyres: Vec<(f32, f32)>,
    /// Per suspension axle: (comp damp, rebound damp, upper, lower, raise, anti-roll).
    axles: Vec<[f32; 6]>,
    downforce: f32,
}

struct Car {
    vehicle: Entity,
    ptr: u64,
    own: Own,
    /// Components already made the car's own (cloned).
    owned: Vec<u64>,
    applied: Option<Handling>,
}

static WANT: Mutex<(Handling, u64)> = Mutex::new((STOCK, 0));
static CAR: Mutex<Option<Car>> = Mutex::new(None);
static STOCK_SEEN: Mutex<Option<Stock>> = Mutex::new(None);
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// The handling asked for the player's car.
pub fn set(h: Handling) {
    let mut want = WANT.lock().unwrap_or_else(|e| e.into_inner());
    if want.0 != h {
        *want = (h, want.1 + 1);
    }
}

/// The player's car's own values, once read.
pub fn stock() -> Option<Stock> {
    *STOCK_SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn base() -> u64 {
    BASE.load(Ordering::Relaxed) as u64
}

fn rd<T: Copy>(at: u64) -> Option<T> {
    // SAFETY: checked readable (committed, not guarded) for its size first.
    readable(at, std::mem::size_of::<T>()).then(|| unsafe { (at as *const T).read_unaligned() })
}

fn wr(at: u64, v: f32) -> bool {
    if !readable(at, 4) {
        return false;
    }
    // SAFETY: a mapped address of a component of the player's car (its own copy, made below).
    unsafe { (at as *mut f32).write_unaligned(v) };
    true
}

fn call1(rva: usize, a: u64) -> Option<u64> {
    // SAFETY: a function of this build taking one argument, under the route's exception guard.
    unsafe { guarded(base() as usize + rva, a as usize, 0) }.ok()
}

/// The vehicle's object from its script handle (as GET_ENTITY_MODEL's handler does, under its lock).
pub(super) fn vehicle_ptr(v: Entity) -> Option<u64> {
    let handle = Box::new(v.0);
    let lock = base() + NATIVE_LOCK as u64;
    call1(LOCK_ENTER, lock)?;
    let p = call1(RESOLVE_ENTITY, handle.as_ptr() as u64);
    let _ = call1(LOCK_LEAVE, lock);
    p.filter(|&p| p > 0x10000)
}

/// The car's component table: (pointer array, group count, groups).
fn table(veh: u64) -> Option<(u64, u32, u64)> {
    let id: u32 = rd(veh + 0x9c)?;
    let wc = call1(GET_WHEEL_COMP, u64::from(id)).filter(|&w| w > 0x10000)?;
    let w0: u64 = rd(rd::<u64>(wc + 0x98)?)?;
    let c: u64 = rd(w0 + 0x1168)?;
    let arr: u64 = rd(c + 0x18)?;
    let groups: u32 = rd(c + 0x20)?;
    let gp: u64 = rd(c + 0x28)?;
    (arr > 0x10000 && gp > 0x10000 && groups > 0 && groups <= 64).then_some((arr, groups, gp))
}

/// Every slot of the table: (the array slot's address, the component).
fn slots(veh: u64) -> Vec<(u64, u64)> {
    let Some((arr, groups, gp)) = table(veh) else { return Vec::new() };
    let mut out = Vec::new();
    for g in 0..u64::from(groups) {
        let group = gp + g * 0x90;
        for i in 0..16u64 {
            let Some(ctrl) = rd::<u8>(group + i) else { continue };
            if ctrl & 0x80 != 0 {
                continue;
            }
            let Some(index) = rd::<u32>(group + 16 + i * 8 + 4) else { continue };
            let at = arr + u64::from(index) * 8;
            if let Some(comp) = rd::<u64>(at).filter(|&c| c > 0x10000) {
                out.push((at, comp));
            }
        }
    }
    out
}

fn kind(comp: u64) -> Option<usize> {
    let vt: u64 = rd(comp)?;
    let rva = vt.checked_sub(base())? as usize;
    [VT_CHASSIS, VT_WHEELS, VT_SUSPENSION, VT_DOWNFORCE].iter().position(|&k| k == rva)
}

fn comps(veh: u64) -> (Comps, Vec<(u64, u64)>) {
    let slots = slots(veh);
    let mut c = Comps { chassis: None, wheels: None, suspension: None, downforce: None };
    for &(_, comp) in &slots {
        match kind(comp) {
            Some(0) => c.chassis = Some(comp),
            Some(1) => c.wheels = Some(comp),
            Some(2) => c.suspension = Some(comp),
            Some(3) => c.downforce = Some(comp),
            _ => {}
        }
    }
    (c, slots)
}

/// Whether a component is a heap copy (a car's own): the game's heap header before it holds the low half
/// of its own address.
fn is_own(comp: u64) -> bool {
    rd::<u32>(comp - 0x10).is_some_and(|h| h == (comp - 0x10) as u32)
}

/// Makes the component at array slot `at` the car's own (cloned, the slot pointed at the copy); its address.
fn make_own(at: u64, comp: u64, owned: &mut Vec<u64>) -> Option<u64> {
    if owned.contains(&comp) || is_own(comp) {
        return Some(comp);
    }
    let vt: u64 = rd(comp)?;
    let clone: u64 = rd(vt + 0x18)?;
    let rva = clone.checked_sub(base())? as usize;
    let copy = call1(rva, comp).filter(|&c| c > 0x10000 && kind(c) == kind(comp))?;
    // SAFETY: the car's component array slot (read above), pointed at the game-made copy.
    unsafe { (at as *mut u64).write_unaligned(copy) };
    owned.push(copy);
    tracing::info!(component = format!("{comp:#x}"), copy = format!("{copy:#x}"), "redline handling: component made the car's own");
    Some(copy)
}

fn read_own(c: &Comps) -> Option<Own> {
    let w = c.wheels?;
    let mut own = Own {
        mass: c.chassis.and_then(|ch| rd(ch + 0x08)).unwrap_or(0.0),
        steer: rd(w + 0x08)?,
        drive_bias: rd(w + 0x60)?,
        brake: rd(w + 0xb4)?,
        brake_bias: rd(w + 0xb8)?,
        handbrake: rd(w + 0xcc)?,
        grip_balance: rd(w + 0x100)?,
        downforce: c.downforce.and_then(|d| rd(d + 0x18)).unwrap_or(0.0),
        ..Own::default()
    };
    let tyres: u64 = rd(w + 0x1f8)?;
    let n: u16 = rd(w + 0x200)?;
    if tyres > 0x10000 && n <= 8 {
        for i in 0..u64::from(n) {
            let e = tyres + i * 0x34;
            own.tyres.push((rd(e + 0x24)?, rd(e + 0x28)?));
        }
    }
    if let Some(s) = c.suspension {
        let axles: u64 = rd(s + 0x08)?;
        let n: u16 = rd(s + 0x10)?;
        if axles > 0x10000 && n <= 8 {
            for i in 0..u64::from(n) {
                let a = axles + i * 0xf0;
                own.axles.push([rd(a + 0x08)?, rd(a + 0x0c)?, rd(a + 0x8c)?, rd(a + 0x90)?, rd(a + 0x9c)?, rd(a + 0xac)?]);
            }
        }
    }
    Some(own)
}

/// Writes `h` over the car's own values into its (own) components.
fn write(c: &Comps, own: &Own, h: &Handling) {
    if let Some(ch) = c.chassis
        && own.mass > 0.0
    {
        wr(ch + 0x08, own.mass * h.mass);
    }
    if let Some(w) = c.wheels {
        let lock = (own.steer * h.steer).clamp(0.1, 1.4);
        wr(w + 0x08, lock);
        wr(w + 0x0c, 1.0 / lock);
        if own.drive_bias >= 0.0 {
            // The bias, and the front / rear shares the game derives from it at load (0: RWD 0/1; up to
            // 0.99: 2b / 2-2b; else FWD 1/0).
            let b = h.drive_bias.unwrap_or(own.drive_bias).clamp(0.0, 1.0);
            let (front, rear) = if b < 0.01 { (0.0, 1.0) } else if b <= 0.99 { (2.0 * b, 2.0 - 2.0 * b) } else { (1.0, 0.0) };
            wr(w + 0x60, b);
            wr(w + 0x64, front);
            wr(w + 0x68, rear);
        }
        wr(w + 0xb4, own.brake * h.brake);
        wr(w + 0xb8, h.brake_bias.unwrap_or(own.brake_bias).clamp(0.0, 1.0));
        wr(w + 0xcc, own.handbrake * h.handbrake);
        wr(w + 0x100, h.grip_balance.unwrap_or(own.grip_balance));
        if let Some(tyres) = rd::<u64>(w + 0x1f8).filter(|&t| t > 0x10000) {
            for (i, (peak, sliding)) in own.tyres.iter().enumerate() {
                let e = tyres + i as u64 * 0x34;
                wr(e + 0x24, peak * h.grip);
                wr(e + 0x28, sliding * h.grip);
            }
        }
    }
    if let Some(s) = c.suspension
        && let Some(axles) = rd::<u64>(s + 0x08).filter(|&a| a > 0x10000)
    {
        for (i, a) in own.axles.iter().enumerate() {
            let at = axles + i as u64 * 0xf0;
            wr(at + 0x08, a[0] * h.damping);
            wr(at + 0x0c, a[1] * h.damping);
            // Ride height as the game's own mod does it: raise up, the lower limit down by as much.
            wr(at + 0x9c, a[4] + h.height);
            wr(at + 0x90, a[3] - h.height);
            wr(at + 0xac, a[5] * h.antiroll);
        }
    }
    if let Some(d) = c.downforce
        && own.downforce > 0.0
    {
        wr(d + 0x18, own.downforce * h.downforce);
    }
}

/// Sets the car's wheels up again from its (now own) components: the wheels and axles cache pointers to
/// the components they were set up from (wheel +0x1170 the wheels component, +0x1178 its tyre entry, axle
/// +0x08 its suspension entry), so a change only reaches them this way (`~/modref/handling-re/live/LIVE.md`).
fn resetup(veh: u64) {
    let Some(id) = rd::<u32>(veh + 0x9c) else { return };
    let Some(wc) = call1(GET_WHEEL_COMP, u64::from(id)).filter(|&w| w > 0x10000) else { return };
    // The container's flag first: a later rebuild by the game then sets the wheels up again too (without it
    // they would keep pointers to the freed copies).
    if let Some(hc) = call1(HANDLING_CONTAINER, u64::from(id)).filter(|&h| h > 0x10000)
        && readable(hc + 0x60, 1)
    {
        // SAFETY: the container's flag byte (readable above).
        unsafe { ((hc + 0x60) as *mut u8).write(1) };
    }
    let lock = base() + NATIVE_LOCK as u64;
    if call1(LOCK_ENTER, lock).is_none() {
        return;
    }
    // SAFETY: the game's refresh (wheel component, full = 1) under the guard.
    let done = unsafe { guarded(base() as usize + WHEEL_RESETUP, wc as usize, 1) }.is_ok();
    let _ = call1(LOCK_LEAVE, lock);
    tracing::info!(done, "redline handling: wheels set up again");
}

/// From the idle look, with the player in `v`: applies what is asked when it or the car changed (four
/// times a second at most).
pub(super) fn tick(v: Entity) {
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let (want, _) = *WANT.lock().unwrap_or_else(|e| e.into_inner());
    let mut car = CAR.lock().unwrap_or_else(|e| e.into_inner());
    if car.as_ref().is_none_or(|c| c.vehicle != v) {
        let Some(ptr) = vehicle_ptr(v) else { return };
        let (c, _) = comps(ptr);
        let Some(own) = read_own(&c) else {
            tracing::info!(vehicle = format!("{ptr:#x}"), chassis = c.chassis.is_some(), wheels = c.wheels.is_some(), suspension = c.suspension.is_some(), downforce = c.downforce.is_some(), "redline handling: components not all found; off for this car");
            *car = Some(Car { vehicle: v, ptr: 0, own: Own::default(), owned: Vec::new(), applied: Some(want) });
            *STOCK_SEEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return;
        };
        tracing::info!(vehicle = format!("{ptr:#x}"), mass = own.mass, steer = own.steer, drive_bias = own.drive_bias, brake = own.brake, brake_bias = own.brake_bias, tyres = own.tyres.len(), axles = own.axles.len(), "redline handling: the car's own values");
        *STOCK_SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Stock {
            steer_deg: own.steer.to_degrees(),
            brake_bias: own.brake_bias,
            drive_bias: own.drive_bias,
            grip_balance: own.grip_balance,
            mass_kg: own.mass,
        });
        *car = Some(Car { vehicle: v, ptr, own, owned: Vec::new(), applied: None });
    }
    let Some(car) = car.as_mut().filter(|c| c.ptr != 0) else { return };
    if car.applied == Some(want) {
        return;
    }
    // Stock asked of a car never edited: nothing to do.
    if car.applied.is_none() && want == STOCK {
        car.applied = Some(want);
        return;
    }
    let (_, slots) = comps(car.ptr);
    for (at, comp) in slots {
        if kind(comp).is_some() && make_own(at, comp, &mut car.owned).is_none() {
            tracing::warn!(component = format!("{comp:#x}"), "redline handling: could not make a component the car's own; not edited");
            car.applied = Some(want);
            return;
        }
    }
    let (c, _) = comps(car.ptr);
    write(&c, &car.own, &want);
    resetup(car.ptr);
    car.applied = Some(want);
    tracing::info!(?want, "redline handling: applied");
}
