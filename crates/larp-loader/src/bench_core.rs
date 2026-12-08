//! Benchmark route definitions (ported from VIctory-xmem `victory_core::bench`, goldfishdev's
//! accepted revision 24abbb2 of jackonick/bench-routes): `LARP_BENCH_ROUTE=downtown|drive`.

/// Seconds at the start of a route left out of its figures: streaming and
/// first-use work, kept out of cross-machine comparisons.
pub const ROUTE_SKIPPED_SECONDS: f64 = 30.0;
/// A fixed route for benchmark runs (`LARP_BENCH_ROUTE`): the same
/// places, the same way, on every machine (game build 1.0.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `downtown`: a noclip flight around a 2400 m square over the city, at
    /// 30 m/s, 40 m above the ground, the camera sweeping side to side.
    Downtown,
    /// `drive`: experimental. The game's AI drives the player's car to a fixed
    /// road point and back, with traffic, but may choose different roads; its
    /// measured scenes and lap times are not comparable between runs.
    Drive,
}

impl Route {
    /// The route `LARP_BENCH_ROUTE` names (case ignored), if any.
    pub fn parse(name: &str) -> Option<Route> {
        match name.trim().to_ascii_lowercase().as_str() {
            "downtown" => Some(Route::Downtown),
            "drive" => Some(Route::Drive),
            _ => None,
        }
    }

    /// Its name, as `LARP_BENCH_ROUTE` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Route::Downtown => "downtown",
            Route::Drive => "drive",
        }
    }
}

/// The route asked for with `LARP_BENCH_ROUTE`, if a known one.
pub fn route() -> Option<Route> {
    static ROUTE: std::sync::OnceLock<Option<Route>> = std::sync::OnceLock::new();
    *ROUTE.get_or_init(|| {
        std::env::var("LARP_BENCH_ROUTE")
            .ok()
            .and_then(|v| Route::parse(&v))
    })
}

static ROUTE_STATE: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(RouteState::Pending as u8);

/// How the route asked for stands in a benchmark run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RouteState {
    /// Asked for, not started yet.
    Pending,
    /// Under way at the end of the run.
    Running,
    /// Could not start: another build, a handler mismatch, or a fault before
    /// the route began. A benchmark run then goes on as a normal one.
    Failed,
    /// Failed after setup had begun to change the world (time, weather,
    /// invincibility, player position). The run is not a normal free-roam
    /// benchmark and its figures are not comparable.
    FailedAfterSetup,
    /// Ran, then stopped early.
    Stopped,
}

/// Sets how the route stands.
pub fn set_route_state(state: RouteState) {
    ROUTE_STATE.store(state as u8, std::sync::atomic::Ordering::Relaxed);
}

/// How the route asked for stands.
pub fn route_state() -> RouteState {
    match ROUTE_STATE.load(std::sync::atomic::Ordering::Relaxed) {
        x if x == RouteState::Running as u8 => RouteState::Running,
        x if x == RouteState::Failed as u8 => RouteState::Failed,
        x if x == RouteState::FailedAfterSetup as u8 => RouteState::FailedAfterSetup,
        x if x == RouteState::Stopped as u8 => RouteState::Stopped,
        _ => RouteState::Pending,
    }
}

/// Starts the route only if it is still pending. A concurrent failure (for
/// example the benchmark's wait timeout) wins; the caller must stop.
pub fn try_start_route() -> bool {
    ROUTE_STATE
        .compare_exchange(
            RouteState::Pending as u8,
            RouteState::Running as u8,
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
        )
        .is_ok()
}

/// The `downtown` flight: the square's corner (x, y), the ground height the
/// flight is measured from where the ground has not streamed in yet, the
/// side in metres, the speed in m/s and the height above the ground.
pub const DOWNTOWN_CORNER: (f32, f32) = (-2600.0, -1000.0);
pub const DOWNTOWN_GROUND: f32 = 5.0;
pub const DOWNTOWN_SIDE: f32 = 2400.0;
pub const DOWNTOWN_SPEED: f32 = 30.0;
pub const DOWNTOWN_UP: f32 = 40.0;

/// The `drive` route's two points (absolute map x, y), driven in order and
/// around again; the car starts at the first, facing the second. The second
/// is a vehicle-node point, but the AI may take different roads to it; the
/// route is experimental and its scenes are not comparable between runs.
pub const DRIVE_WAYPOINTS: [(f32, f32); 2] = [(-2556.0, 6948.0), (-2405.0, 6862.5)];

/// The game's heading (degrees, 0 north, counter-clockwise) of travel from
/// `from` to `to`.
pub fn heading(from: (f32, f32), to: (f32, f32)) -> f32 {
    (-(to.0 - from.0)).atan2(to.1 - from.1).to_degrees()
}

/// Where the `downtown` flight is `seconds` after it started: (x, y), the
/// heading, and the laps completed. Corner, then +x, +y, back -x, -y.
pub fn downtown_at(seconds: f32) -> ((f32, f32), f32, u32) {
    let side = DOWNTOWN_SIDE;
    let corners = [
        (0.0, 0.0),
        (side, 0.0),
        (side, side),
        (0.0, side),
        (0.0, 0.0),
    ];
    let travelled = seconds.max(0.0) * DOWNTOWN_SPEED;
    let d = travelled % (4.0 * side);
    let leg = ((d / side) as usize).min(3);
    let f = (d - leg as f32 * side) / side;
    let (a, b) = (corners[leg], corners[leg + 1]);
    let (x0, y0) = DOWNTOWN_CORNER;
    let at = (x0 + a.0 + (b.0 - a.0) * f, y0 + a.1 + (b.1 - a.1) * f);
    (at, heading(a, b), (travelled / (4.0 * side)) as u32)
}

/// The camera's sweep (radians, relative to the heading) `seconds` into the
/// flight: +-60 degrees over a 6 s period.
pub fn downtown_sweep(seconds: f32) -> f32 {
    (seconds * std::f32::consts::TAU / 6.0).sin() * 60f32.to_radians()
}

/// The flight's height over smoothed ground `ground` (none yet: the
/// reference height).
pub fn downtown_height(ground: Option<f32>) -> f32 {
    let floor = DOWNTOWN_GROUND + DOWNTOWN_UP;
    ground.map_or(floor, |g| floor.max(g + DOWNTOWN_UP))
}
