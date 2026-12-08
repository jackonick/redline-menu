//! The benchmark routes (`LARP_BENCH_ROUTE=downtown|drive`, see
//! [`crate::bench_core::Route`]): the player is taken along a fixed route
//! by the game's own script natives. Downtown aims to show every run the same
//! places; drive is experimental and its AI may choose different roads. Off,
//! and nothing hooked, without the variable.
//!
//! The game's scripts call natives through handlers `void(NativeContext*)`,
//! arguments and results in 8-byte cells (an entity or a vector takes two).
//! The handlers used here are found by their offsets in build 1.0.2.1, and
//! each is checked to be the native expected: a handler opens with
//! `cmp dword [rcx+10h], 0` (the argument count) and a `js` to a cold block
//! that writes the native's 64-bit id with `mov r64, imm64`, which must be
//! the id asked for. As in ViceHook (MIT), whose approach this follows; see
//! `THIRD-PARTY.md`.
//!
//! The route runs on the game's script update path: PLAYER_PED_ID's handler
//! is hooked, as nearly every game script calls it every frame. Once per
//! game frame (GET_FRAME_COUNT changes), and always in the same game script
//! thread (GET_ID_OF_THIS_THREAD; elected as the one that calls on the most
//! frames, as many entity flags belong to the script thread that set them),
//! the route takes one step. Every native call goes through a guard with an
//! exception handler of its own: a fault in the game's code stops the route
//! with a log line; the game may already be left in an inconsistent state.
//!
//! Vehicles are made with the game's asynchronous create native, as
//! ViceHook's `spawn.cpp` does: the calling script program's token for the
//! vehicle create task type, the task held strongly until it is done, the
//! vehicle then taken out of it.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::bench_core::{self as bench, Route, RouteState};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_RECORD, FlushInstructionCache, RtlUnwindEx,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD,
    PAGE_NOACCESS, VirtualAlloc, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub mod drift;
mod drift_routes;
pub mod handling;
mod ghost;
pub mod stance;
pub mod wheels;
pub mod carvol;
pub mod smoke;
pub mod enginesnd;
mod engine_sounds;

/// The PE timestamp of game build 1.0.2.1 (Xbox Series), the only one the
/// offsets below are for.
const BUILD: u32 = 1_794_606_036;

/// A native: its id and its handler's offset in 1.0.2.1.
#[derive(Clone, Copy)]
struct Native {
    name: &'static str,
    id: u64,
    rva: usize,
}

macro_rules! natives {
    ($($konst:ident = $name:literal, $id:literal, $rva:literal;)*) => {
        $(const $konst: Native = Native { name: $name, id: $id, rva: $rva };)*
        const ALL: &[Native] = &[$($konst),*];
    };
}

natives! {
    PLAYER_PED_ID = "PLAYER_PED_ID", 0x6471_F11F_F69D_8A77, 0x450_4480;
    GET_FRAME_COUNT = "GET_FRAME_COUNT", 0x030E_FF3E_8820_56A7, 0x3E8_5700;
    GET_ID_OF_THIS_THREAD = "GET_ID_OF_THIS_THREAD", 0x9410_969F_AAAD_A3CB, 0x446_8FF0;
    GET_ENTITY_COORDS = "GET_ENTITY_COORDS", 0x6C66_0BB2_5792_A0F9, 0x3C0_9D00;
    SET_ENTITY_COORDS_NO_OFFSET = "SET_ENTITY_COORDS_NO_OFFSET", 0x53E2_5C7A_DC65_CCAE, 0x3C1_36D0;
    SET_ENTITY_HEADING = "SET_ENTITY_HEADING", 0xBA3B_9AE4_30D4_63F9, 0x3C1_3B80;
    SET_ENTITY_INVINCIBLE = "SET_ENTITY_INVINCIBLE", 0x3BD9_0347_5A3C_78C9, 0x3C1_4370;
    SET_ENTITY_COLLISION = "SET_ENTITY_COLLISION", 0xF6BA_C473_0990_7DF6, 0x3C1_34D0;
    FREEZE_ENTITY_POSITION = "FREEZE_ENTITY_POSITION", 0x294E_68AB_8261_0485, 0x3C0_8A00;
    GET_ENTITY_MODEL = "GET_ENTITY_MODEL", 0x6DEF_2C9A_2589_560C, 0x3C0_A460;
    GET_ENTITY_SPEED = "GET_ENTITY_SPEED", 0x5ACC_207E_0494_5AEF, 0x3C0_A900;
    DOES_ENTITY_EXIST = "DOES_ENTITY_EXIST", 0xD1F0_E988_2BD4_2914, 0x3C0_7510;
    GET_GROUND_Z = "GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD", 0x9CE6_1954_D5D6_3565, 0x3E8_5910;
    SET_CAM_RELATIVE = "_0x19A22EB794602C16 (camera heading, pitch)", 0x19A2_2EB7_9460_2C16, 0x3CD_0020;
    SET_DRIVER_ABILITY = "SET_DRIVER_ABILITY", 0xFBD0_3A3C_4E6A_0057, 0x4BD_6770;
    GET_VEHICLE_PED_IS_USING = "GET_VEHICLE_PED_IS_USING", 0xE5D1_5782_9F6B_52FE, 0x4BF_5050;
    SET_PED_INTO_VEHICLE = "SET_PED_INTO_VEHICLE", 0x61E3_F9C2_08A4_F29D, 0x4BF_8EA0;
    TASK_VEHICLE_DRIVE_TO_COORD = "TASK_VEHICLE_DRIVE_TO_COORD", 0x9A62_8858_1D5D_55D0, 0x44C_9120;
    CREATE_VEHICLE = "VI_CREATE_VEHICLE_ASYNC", 0xE964_9529_58DE_F7B3, 0x4A8_0260;
    SET_CLOCK_TIME = "SET_CLOCK_TIME", 0x04D2_1127_C5AD_3A60, 0x3CD_69A0;
    PAUSE_CLOCK = "PAUSE_CLOCK", 0x6D40_C881_B2E5_A6F3, 0x3CD_53C0;
    SET_WEATHER_TYPE = "SET_WEATHER_TYPE", 0x01F6_A4A5_A6E8_B0E5, 0x3E9_20D0;
    REQUEST_COLLISION_AT_COORD = "REQUEST_COLLISION_AT_COORD", 0x9D5F_CC36_F5C8_DF0E, 0x446_9E80;
    SET_MAX_WANTED_LEVEL = "SET_MAX_WANTED_LEVEL", 0x11DC_91E6_D75B_42D3, 0x3E9_0B70;
    // The vehicle menu's (larp_hle::vehmenu): handler places checked against the ids in the image.
    GET_ENTITY_HEADING = "GET_ENTITY_HEADING", 0x91D0_AAF8_3DCF_226A, 0x3C0_9ED0;
    SET_VEHICLE_TYRES_CAN_BURST = "SET_VEHICLE_TYRES_CAN_BURST", 0xCAEF_901A_142F_5B16, 0x4A9_4D40;
    SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER = "SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER", 0x12C6_863A_44A5_C057, 0x4A9_35A0;
    SET_VEHICLE_DOORS_LOCKED = "SET_VEHICLE_DOORS_LOCKED", 0xF8A2_AA26_6908_7595, 0x4A9_2FE0;
    SET_VEHICLE_ENGINE_ON = "SET_VEHICLE_ENGINE_ON", 0x3465_D187_49B3_05EB, 0x4A9_3160;
    SET_VEHICLE_IS_STOLEN = "SET_VEHICLE_IS_STOLEN", 0x200D_A365_93CD_037E, 0x4A9_3AF0;
    SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED = "SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED", 0x17EE_ABE3_B407_ECE5, 0x4A9_2270;
    IS_WAYPOINT_ACTIVE = "IS_WAYPOINT_ACTIVE", 0x3954_A11B_DFD4_E440, 0x44C_0DE0;
    GET_WAYPOINT_COORDS = "_GET_WAYPOINT_COORDS", 0x3C08_78C4_D64C_F2F8, 0x44B_E440;
    SET_ENTITY_VELOCITY = "SET_ENTITY_VELOCITY", 0x9169_2E90_E366_4484, 0x3C1_4F10;
    SET_VEHICLE_FIXED = "SET_VEHICLE_FIXED", 0x562E_51A9_867E_ED7D, 0x4A9_3300;
    SET_VEHICLE_ENGINE_HEALTH = "SET_VEHICLE_ENGINE_HEALTH", 0x74B9_AB10_7423_A466, 0x4A9_3100;
    SET_VEHICLE_BODY_HEALTH = "SET_VEHICLE_BODY_HEALTH", 0x0D73_985F_AA33_551B, 0x4A9_1FD0;
    SET_VEHICLE_PETROL_TANK_HEALTH = "SET_VEHICLE_PETROL_TANK_HEALTH", 0x1C41_36B3_954D_6E71, 0x4A9_4170;
    SET_VEHICLE_DIRT_LEVEL = "SET_VEHICLE_DIRT_LEVEL", 0x116E_A2F5_8A73_CB9F, 0x4A9_2AA0;
    WASH_DECALS_FROM_VEHICLE = "WASH_DECALS_FROM_VEHICLE", 0x4DBA_312A_4981_EA48, 0x3C1_8590;
    IS_ENTITY_UPSIDEDOWN = "IS_ENTITY_UPSIDEDOWN", 0xBE55_26B5_EF62_1C25, 0x3C0_E6F0;
    SET_ENTITY_ROTATION = "SET_ENTITY_ROTATION", 0x0121_BBE1_6337_CEB2, 0x3C1_4D00;
    IS_PED_IN_ANY_VEHICLE = "IS_PED_IN_ANY_VEHICLE", 0xE2DA_35F4_6685_4298, 0x4BF_5E90;
    IS_PED_SITTING_IN_ANY_VEHICLE = "IS_PED_SITTING_IN_ANY_VEHICLE", 0x1246_0107_7D95_5A79, 0x4BF_6260;
    IS_PED_ON_FOOT = "IS_PED_ON_FOOT", 0x4C80_A64D_FE01_1982, 0x4BD_1280;
    GET_PED_IN_VEHICLE_SEAT = "GET_PED_IN_VEHICLE_SEAT", 0x8F49_AC99_44BF_22DD, 0x4A8_5110;
    SET_VEHICLE_CHEAT_POWER_INCREASE = "SET_VEHICLE_CHEAT_POWER_INCREASE", 0xAD41_E5E7_3182_066B, 0x4A9_2630;
    MODIFY_VEHICLE_TOP_SPEED = "MODIFY_VEHICLE_TOP_SPEED", 0x8B35_3295_CA52_6C73, 0x4A8_BE20;
    GET_VEHICLE_ESTIMATED_MAX_SPEED = "GET_VEHICLE_ESTIMATED_MAX_SPEED", 0x6EAD_60F4_01AD_0CBB, 0x4A8_66B0;
    SET_VEHICLE_DOOR_BROKEN = "SET_VEHICLE_DOOR_BROKEN", 0x5E39_287F_6999_30DF, 0x4A9_2BC0;
    // Drift missions (`drift`): checked with natscan against the image like the rest.
    GET_ENTITY_SPEED_VECTOR = "GET_ENTITY_SPEED_VECTOR", 0x95BE_623A_0D24_F67E, 0x3C0_A880;
    APPLY_VEHICLE_PRESET = "_APPLY_VEHICLE_PRESET_BY_HASH (0x6641A3E95C5A9BCF)", 0x6641_A3E9_5C5A_9BCF, 0x4A7_E950;
    SET_ENTITY_ALPHA = "SET_ENTITY_ALPHA", 0xE261_8458_F208_96D4, 0x3C1_2E30;
    RESET_ENTITY_ALPHA = "RESET_ENTITY_ALPHA", 0xB886_2654_8BB4_610B, 0x3C1_1D20;
    SET_ENTITY_NO_COLLISION_ENTITY = "SET_ENTITY_NO_COLLISION_ENTITY", 0x7DDC_3C72_1FC8_40F9, 0x3C1_4850;
    // Burnout smoke (`smoke`): ids checked against their handlers' cold blocks.
    REQUEST_NAMED_PTFX_ASSET = "REQUEST_NAMED_PTFX_ASSET", 0x43F2_B170_0D4D_CAC4, 0x446_9F80;
    HAS_NAMED_PTFX_ASSET_LOADED = "HAS_NAMED_PTFX_ASSET_LOADED", 0x6EC7_0A29_9A44_8D0D, 0x446_9640;
    USE_PARTICLE_FX_ASSET = "USE_PARTICLE_FX_ASSET", 0x3DCB_22ED_5EF2_4F80, 0x3C1_8490;
    START_PTFX_LOOPED_ON_BONE = "_0x4F8D9BFB6F7973B3 (start looped ptfx on entity bone)", 0x4F8D_9BFB_6F79_73B3, 0x3C1_6F00;
    START_PTFX_LOOPED_AT_COORD = "_0x98DF1D7AC33CD18C (start looped ptfx at coord)", 0x98DF_1D7A_C33C_D18C, 0x3C1_6E50;
    SET_PARTICLE_FX_LOOPED_EVOLUTION = "SET_PARTICLE_FX_LOOPED_EVOLUTION", 0x4F05_327F_C98B_0C76, 0x3C1_8130;
    SET_PARTICLE_FX_LOOPED_SCALE = "SET_PARTICLE_FX_LOOPED_SCALE", 0x672F_6C48_E561_E3F2, 0x3C1_82B0;
    STOP_PARTICLE_FX_LOOPED = "STOP_PARTICLE_FX_LOOPED", 0xF774_ECC4_DD68_F0C5, 0x3C1_7540;
    GET_ENTITY_BONE_INDEX_BY_NAME = "GET_ENTITY_BONE_INDEX_BY_NAME", 0x3893_EDB1_4535_7016, 0x3C0_9B00;
    GET_WORLD_POSITION_OF_ENTITY_BONE = "GET_WORLD_POSITION_OF_ENTITY_BONE", 0xCB97_E35A_7D30_5AF1, 0x3C0_CCF0;
    BLIP_ADD_FOR_COORDS = "BLIP_ADD_FOR_COORDS", 0x0969_2FFD_AAB2_62AC, 0x44B_BFE0;
    DOES_BLIP_EXIST = "DOES_BLIP_EXIST", 0xBF7F_4C4E_327D_05E8, 0x44B_DB20;
    SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME = "SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", 0x03D8_4ECC_9F9C_8B14, 0x4A9_2990;
    SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME = "SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", 0x6F1E_15F3_E06E_2BBB, 0x4A9_0FD0;
    SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME = "SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", 0xC729_E2B5_0120_5689, 0x4A9_08C0;
}

/// PLAYER_PED_ID's handler's first 14 bytes (`push rsi; push rdi; push rbx;
/// sub rsp, 30h; cmp dword [rcx+10h], 0; mov rsi, rcx`), position
/// independent, replaced by the jump to [`player_ped_id`].
const PLAYER_PED_ID_PROLOGUE: [u8; 14] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xce,
];

/// Spawning (1.0.2.1): the strong handle helpers `(holder, object)` and
/// `(holder)`, the vehicle create task type (its record hash), the model
/// key of the Dinka Blista, and how long a create may take.
const PIN: usize = 0x381_A110;
const UNPIN: usize = 0x205_D410;
const VEHICLE_TASK: u64 = 0xB160_382E_3F59_FF92;
const BLISTA: u64 = 0x2C2A_ED8C_DC20_8C27;
const SPAWN_WAIT: Duration = Duration::from_secs(30);

/// The script thread election (frames), as ViceHook's.
const ELECT_FRAMES: i64 = 60;
const LOST_FRAMES: i64 = 90;
/// How high the player is held over a route's start while its ground streams
/// in.
const HOLD_Z: f32 = 300.0;
/// The time constant of the flight's ground-follow smoothing, in seconds.
const GROUND_SMOOTH: f32 = 0.33;
/// From the player's first appearance to the route's start.
const SETTLE: Duration = Duration::from_secs(15);
/// The drive: a waypoint is reached within this many metres; a leg not
/// done in [`LEG_LIMIT`] stops the route, so its figures are not reported
/// as a completed route. The limit is well above the 31-155 s legs seen in
/// the experimental route, so normal traffic does not stop a run.
const REACHED_M: f32 = 40.0;
const LEG_LIMIT: Duration = Duration::from_secs(600);
/// The longest the drive's start waits for the ground to stream in.
const GROUND_WAIT: Duration = Duration::from_secs(60);

/// Whether a drive leg has run past its limit without reaching its goal.
fn leg_stalled(taken: Duration, dist: f32) -> bool {
    dist >= REACHED_M && taken > LEG_LIMIT
}

/// The player is in the world (the route's first phase is done): the benchmark's
/// start-screen presses (`larp_hle` gameinput, `LARP_BENCH_PRESS`) stop.
pub static IN_WORLD: AtomicBool = AtomicBool::new(false);
static BASE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static TICKING: AtomicBool = AtomicBool::new(false);
/// Setup has begun to change the world (time, weather, invincibility,
/// position); a failure from here on is not a clean free-roam run.
static SETUP_BEGAN: AtomicBool = AtomicBool::new(false);
/// The route ended (stopped after a fault): the hook only passes calls on.
static DONE: AtomicBool = AtomicBool::new(false);
/// A benchmark route was asked for and set up (the hook also serves the vehicle menu without one).
static ROUTE_ON: AtomicBool = AtomicBool::new(false);
static LAST_FRAME: AtomicI64 = AtomicI64::new(-1);
static STATE: Mutex<Option<Driver>> = Mutex::new(None);
/// Where the last fault caught by the guard was.
static FAULT_AT: AtomicUsize = AtomicUsize::new(0);

/// Clears [`TICKING`] on every exit, including a Rust unwind out of the hook.
struct Ticking;

impl Drop for Ticking {
    fn drop(&mut self) {
        TICKING.store(false, Ordering::Release);
    }
}

// The guard: `larp_route_guard(f, a, b, out)` calls `f(a, b)`, stores its
// rax in `*out` and returns 0; an exception in `f` that nothing below
// handles reaches `larp_route_except`, which unwinds to the landing with
// the exception code in eax (what `__try`/`__except` does in C).
std::arch::global_asm!(
    ".globl larp_route_guard",
    ".globl larp_route_landing",
    ".def larp_route_guard",
    ".scl 2",
    ".type 32",
    ".endef",
    ".seh_proc larp_route_guard",
    "larp_route_guard:",
    "push rbx",
    ".seh_pushreg rbx",
    "sub rsp, 32",
    ".seh_stackalloc 32",
    ".seh_endprologue",
    ".seh_handler larp_route_except, @except",
    "mov rbx, r9",
    "mov rax, rcx",
    "mov rcx, rdx",
    "mov rdx, r8",
    "call rax",
    "mov qword ptr [rbx], rax",
    "xor eax, eax",
    "larp_route_landing:",
    "add rsp, 32",
    "pop rbx",
    "ret",
    ".seh_endproc",
);

unsafe extern "system" {
    fn larp_route_guard(f: usize, a: usize, b: usize, out: *mut u64) -> u32;
    fn larp_route_landing();
}

/// The guard's exception handler (an x64 language handler).
#[unsafe(no_mangle)]
unsafe extern "system" fn larp_route_except(
    record: *mut EXCEPTION_RECORD,
    frame: *mut core::ffi::c_void,
    context: *mut CONTEXT,
    _dispatcher: *mut core::ffi::c_void,
) -> i32 {
    // EXCEPTION_UNWINDING | EXCEPTION_EXIT_UNWIND | EXCEPTION_TARGET_UNWIND
    // | EXCEPTION_COLLIDED_UNWIND: an unwind passing through, not ours to take.
    const UNWIND: u32 = 0x66;
    // SAFETY: the system passes the exception being dispatched.
    let (flags, code, at) = unsafe {
        (
            (*record).ExceptionFlags,
            (*record).ExceptionCode as u32,
            (*record).ExceptionAddress as usize,
        )
    };
    if flags & UNWIND != 0 {
        return 1; // ExceptionContinueSearch
    }
    FAULT_AT.store(at, Ordering::Relaxed);
    // SAFETY: unwinds to the guard's own frame (`frame` is its establisher
    // frame) and resumes at its landing with the code as its result, as
    // `__C_specific_handler` does for `__except`. Does not return.
    unsafe {
        RtlUnwindEx(
            frame,
            larp_route_landing as *const core::ffi::c_void,
            record,
            code as usize as *const core::ffi::c_void,
            context,
            std::ptr::null(),
        );
    }
    1
}

/// A fault in a guarded call: the exception code.
#[derive(Clone, Copy, Debug)]
struct Fault(u32);

/// Calls `f(a, b)` under the guard.
///
/// # Safety
/// `f` is a function taking two integer arguments, callable here.
unsafe fn guarded(f: usize, a: usize, b: usize) -> Result<u64, Fault> {
    let mut out = 0u64;
    // SAFETY: forwarded from the caller; `out` lives across the call.
    match unsafe { larp_route_guard(f, a, b, &mut out) } {
        0 => Ok(out),
        code => Err(Fault(code)),
    }
}

/// Calls `f(a, b, c)` under the guard (through a two-argument trampoline of ours).
///
/// # Safety
/// `f` is a function taking three integer arguments, callable here.
unsafe fn guarded3(f: usize, a: usize, b: usize, c: usize) -> Result<u64, Fault> {
    struct Args {
        f: usize,
        a: usize,
        b: usize,
        c: usize,
    }
    unsafe extern "system" fn trampoline(args: *const Args, _: usize) -> u64 {
        // SAFETY: the caller's promise, forwarded: `f` takes three integer arguments.
        unsafe {
            let a = &*args;
            std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize, usize) -> u64>(a.f)(a.a, a.b, a.c)
        }
    }
    let args = Args { f, a, b, c };
    // SAFETY: the trampoline takes two integer arguments; `args` lives across the call.
    unsafe { guarded(trampoline as *const () as usize, &args as *const Args as usize, 0) }
}

/// What a native handler is given.
#[repr(C)]
struct NativeContext {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    retc: i32,
}

/// The id the handler at `at` writes in its cold block, if it has the
/// usual shape.
///
/// # Safety
/// `at` and the 0x50 bytes after it are mapped code in the image of `size`
/// bytes at `base`; its cold block is checked separately before it is read.
unsafe fn handler_id(base: usize, size: usize, at: usize) -> Option<u64> {
    let image_end = base.checked_add(size)?;
    if at < base || at.checked_add(0x50)? > image_end {
        return None;
    }
    // SAFETY: as the caller promises, and checked above.
    let code = unsafe { std::slice::from_raw_parts(at as *const u8, 0x50) };
    let o = code
        .windows(4)
        .position(|w| w == [0x83, 0x79, 0x10, 0x00])?;
    let mut cold = None;
    for k in o + 4..(o + 16).min(code.len() - 6) {
        if code[k] == 0x78 {
            cold = Some(at as isize + k as isize + 2 + code[k + 1] as i8 as isize);
            break;
        }
        if code[k] == 0x0f && code[k + 1] == 0x88 {
            let rel = i32::from_le_bytes([code[k + 2], code[k + 3], code[k + 4], code[k + 5]]);
            cold = Some(at as isize + k as isize + 6 + rel as isize);
            break;
        }
    }
    let cold = cold? as usize;
    if cold < base || cold.checked_add(24)? > image_end {
        return None;
    }
    let mut block = [0u8; 24];
    if !read_bytes(cold as u64, &mut block) {
        return None;
    }
    (0..14)
        .find(|&k| matches!(block[k], 0x48 | 0x49) && (0xb8..=0xbf).contains(&block[k + 1]))
        .map(|k| {
            let mut id = [0u8; 8];
            id.copy_from_slice(&block[k + 2..k + 10]);
            u64::from_le_bytes(id)
        })
}

/// Calls a native: `args` its cells; the first result cells back.
fn call(n: Native, args: &[u64]) -> Result<[u64; 4], RouteError> {
    let base = BASE.load(Ordering::Relaxed);
    let handler = if n.id == PLAYER_PED_ID.id {
        TRAMPOLINE.load(Ordering::Relaxed)
    } else {
        base + n.rva
    };
    let mut cells = [0u64; 32];
    cells[..args.len()].copy_from_slice(args);
    let mut ret = [0u64; 16];
    let mut ctx = NativeContext {
        args: cells.as_mut_ptr(),
        ret: ret.as_mut_ptr(),
        argc: args.len() as i32,
        retc: 4,
    };
    // SAFETY: a handler checked at start to be this native's; the context
    // and its cells live across the call.
    unsafe { guarded(handler, &mut ctx as *mut NativeContext as usize, 0) }
        .map_err(|f| RouteError::Fault(n.name, f))?;
    Ok([ret[0], ret[1], ret[2], ret[3]])
}

/// Why a route stops.
#[derive(Debug)]
enum RouteError {
    Fault(&'static str, Fault),
    Failed(String),
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RouteError::Fault(name, Fault(code)) => write!(
                f,
                "{name} faulted (exception {code:#010x} at {:#x})",
                FAULT_AT.load(Ordering::Relaxed)
            ),
            RouteError::Failed(why) => f.write_str(why),
        }
    }
}

type Step<T> = Result<T, RouteError>;

/// A script entity reference (two cells); all zero is none.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Entity([u64; 2]);

impl Entity {
    fn valid(self) -> bool {
        self.0 != [0, 0]
    }
}

fn f(v: f32) -> u64 {
    u64::from(v.to_bits())
}

fn int(v: i32) -> u64 {
    u64::from(v as u32)
}

fn flag(v: bool) -> u64 {
    u64::from(v)
}

/// A vector: x and y in the first cell, z in the second.
fn vector(x: f32, y: f32, z: f32) -> [u64; 2] {
    [f(x) | f(y) << 32, f(z)]
}

fn cells_of(parts: &[&[u64]]) -> Vec<u64> {
    parts.concat()
}

/// The game's one-at-a-time hash of a lower-case name.
const fn joaat(name: &[u8]) -> u32 {
    let mut h = 0u32;
    let mut i = 0;
    while i < name.len() {
        h = h.wrapping_add(name[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

fn player() -> Step<Entity> {
    let r = call(PLAYER_PED_ID, &[])?;
    Ok(Entity([r[0], r[1]]))
}

fn coords(e: Entity) -> Step<(f32, f32, f32)> {
    let r = call(GET_ENTITY_COORDS, &[e.0[0], e.0[1], 0])?;
    Ok((
        f32::from_bits(r[0] as u32),
        f32::from_bits((r[0] >> 32) as u32),
        f32::from_bits(r[1] as u32),
    ))
}

/// The ground's height under (x, y), once it has streamed in.
fn ground_z(x: f32, y: f32) -> Step<Option<f32>> {
    let mut z = 0f32;
    let mut normal = [0f32; 4];
    let v = vector(x, y, 1000.0);
    // The native writes through plain pointers (float*, vector*).
    let r = call(
        GET_GROUND_Z,
        &[
            v[0],
            v[1],
            &mut z as *mut f32 as u64,
            normal.as_mut_ptr() as u64,
        ],
    )?;
    Ok((r[0] & 0xff != 0).then_some(z))
}

fn set_invincible(e: Entity) -> Step<()> {
    call(SET_ENTITY_INVINCIBLE, &[e.0[0], e.0[1], flag(true)]).map(drop)
}

fn freeze(e: Entity, on: bool) -> Step<()> {
    call(FREEZE_ENTITY_POSITION, &[e.0[0], e.0[1], flag(on)]).map(drop)
}

fn teleport(e: Entity, x: f32, y: f32, z: f32) -> Step<()> {
    let v = vector(x, y, z);
    // The no-offset form is the one the flight moves with; `SET_ENTITY_COORDS`
    // left the player at its spawn point in the drive's start.
    call(
        SET_ENTITY_COORDS_NO_OFFSET,
        &cells_of(&[&e.0, &v, &[0, 0, 0, f(0.0)]]),
    )
    .map(drop)
}

fn vehicle_of(ped: Entity) -> Step<Entity> {
    let r = call(GET_VEHICLE_PED_IS_USING, &[ped.0[0], ped.0[1], 0])?;
    Ok(Entity([r[0], r[1]]))
}

fn seat(ped: Entity, vehicle: Entity) -> Step<()> {
    call(
        SET_PED_INTO_VEHICLE,
        &[ped.0[0], ped.0[1], vehicle.0[0], vehicle.0[1], int(-1)],
    )
    .map(drop)
}

/// Noon, the clock stopped, and clear (`sunny`) weather held, for the
/// same light on every run. SET_CLOCK_TIME and SET_WEATHER_TYPE are
/// behaviour-checked in the NativeDB; PAUSE_CLOCK is corroborated.
fn fix_time_and_weather() -> Step<()> {
    // LARP_BENCH_HOUR (0..23, default 12): another hour, e.g. 23 for the night lighting.
    let hour = std::env::var("LARP_BENCH_HOUR").ok().and_then(|v| v.parse::<i32>().ok()).filter(|h| (0..24).contains(h)).unwrap_or(12);
    call(SET_CLOCK_TIME, &[int(hour), int(0), int(0), flag(false)])?;
    call(PAUSE_CLOCK, &[flag(true), flag(false)])?;
    // instant, and held until CLEAR_WEATHER_TYPE_PERSIST
    call(
        SET_WEATHER_TYPE,
        &[
            u64::from(joaat(b"sunny")),
            flag(true),
            flag(true),
            flag(false),
            f(0.0),
            flag(false),
            flag(false),
        ],
    )?;
    // No police: a chase (the flight and the spawned car can draw one) would
    // make every run different.
    call(SET_MAX_WANTED_LEVEL, &[int(0)])?;
    tracing::info!("bench route: time {hour}:00 (clock paused), weather sunny (held), no wanted level");
    Ok(())
}

// ---------------------------------------------------------------------------
// Spawning
// ---------------------------------------------------------------------------

/// Whether `len` bytes at `at` are committed, readable memory.
/// Whether `len` bytes at `at` are committed and writable (read-write, write-copy, or the execute forms).
fn writable(at: u64, len: usize) -> bool {
    if !readable(at, len) {
        return false;
    }
    let mut page = at & !0xfff;
    while page < at + len as u64 {
        // SAFETY: a plain struct, all zero is valid.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a query about an address; `info` is ours.
        let got = unsafe { VirtualQuery(page as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        // PAGE_READWRITE 0x04, PAGE_WRITECOPY 0x08, PAGE_EXECUTE_READWRITE 0x40, PAGE_EXECUTE_WRITECOPY 0x80.
        if got == 0 || info.Protect & 0xcc == 0 {
            return false;
        }
        page += 0x1000;
    }
    true
}

fn readable(at: u64, len: usize) -> bool {
    if at < 0x10000 || at.checked_add(len as u64).is_none() {
        return false;
    }
    let mut page = at & !0xfff;
    while page < at + len as u64 {
        // SAFETY: a plain struct, all zero is valid.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a query about an address; `info` is ours.
        let got = unsafe {
            VirtualQuery(
                page as *const _,
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if got == 0
            || info.State != MEM_COMMIT
            || info.Protect & (PAGE_GUARD | PAGE_NOACCESS) != 0
            || info.Protect & 0xee == 0
        {
            return false;
        }
        page += 0x1000;
    }
    true
}

/// A value of the game's memory, if readable.
fn read<T: Copy>(at: u64) -> Option<T> {
    // SAFETY: committed and readable (checked just before).
    readable(at, size_of::<T>()).then(|| unsafe { (at as *const T).read_unaligned() })
}

fn read_bytes(at: u64, out: &mut [u8]) -> bool {
    if !readable(at, out.len()) {
        return false;
    }
    // SAFETY: committed and readable (checked just before).
    unsafe { std::ptr::copy_nonoverlapping(at as *const u8, out.as_mut_ptr(), out.len()) };
    true
}

/// The game's TLS slot holding its per-thread block (found on a script
/// thread; -1 before).
static TLS_SLOT: AtomicI64 = AtomicI64::new(-1);

fn tls_array() -> u64 {
    let array: u64;
    // SAFETY: reads this thread's TLS array pointer from its TEB.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly)) };
    array
}

/// The game's TLS block of this thread: the slot whose block holds, at
/// +0x1478, a script context with its vtable in the game image (and one at
/// +0x1470), as ViceHook finds it.
fn game_block() -> Option<u64> {
    let array = tls_array();
    let slot = TLS_SLOT.load(Ordering::Relaxed);
    if slot >= 0 {
        return read::<u64>(array + slot as u64 * 8).filter(|b| *b != 0);
    }
    let base = BASE.load(Ordering::Relaxed) as u64;
    let size = image_size(base as usize)? as u64;
    for slot in 0..64u64 {
        let Some(block) = read::<u64>(array + slot * 8).filter(|b| *b != 0) else {
            continue;
        };
        let context = read::<u64>(block + 0x1478).filter(|c| *c != 0);
        let vtable = context.and_then(read::<u64>);
        let other = read::<u64>(block + 0x1470).filter(|c| *c != 0);
        if vtable.is_some_and(|v| v >= base && v < base + size) && other.is_some() {
            TLS_SLOT.store(slot as i64, Ordering::Relaxed);
            tracing::info!(slot, "bench route: the game's TLS block found");
            return Some(block);
        }
    }
    None
}

/// The calling script program: `[block + 0x1478]->vtbl[4]()`.
fn current_program() -> Step<u64> {
    let fail = || RouteError::Failed("no script program on this thread".into());
    let block = game_block().ok_or_else(fail)?;
    let context = read::<u64>(block + 0x1478)
        .filter(|c| *c != 0)
        .ok_or_else(fail)?;
    let get = read::<u64>(context)
        .and_then(|vt| read::<u64>(vt + 4 * 8))
        .ok_or_else(fail)?;
    // SAFETY: the context's own method, called with it, as the game's task
    // builder does.
    unsafe { guarded(get as usize, context as usize, 0) }
        .map_err(|f| RouteError::Fault("the script context", f))
}

/// The calling program's token for a task type: its type ranges are 24-byte
/// entries {module, ?, first token, end} at program +0x148 (count at
/// +0x144); a module's 136-byte type records are at [module + 0x30], the
/// type's hash at +0x10 of each.
fn token_for(type_hash: u64) -> Step<u32> {
    let program = current_program()?;
    let none = || RouteError::Failed("no vehicle task type in this script program".into());
    let table = read::<u64>(program + 0x148).ok_or_else(none)?;
    let count = read::<u32>(program + 0x144).ok_or_else(none)?;
    let mut records = vec![0u8; 136 * 4096];
    for i in 0..count.min(64) {
        let entry = table + u64::from(i) * 24;
        let (Some(module), Some(first), Some(end)) = (
            read::<u64>(entry),
            read::<u32>(entry + 16),
            read::<u32>(entry + 20),
        ) else {
            continue;
        };
        let Some(recs) = read::<u64>(module + 0x30) else {
            continue;
        };
        let mut at = first;
        while at < end {
            let n = (end - at).min(4096);
            let buf = &mut records[..n as usize * 136];
            if !read_bytes(recs + u64::from(at - first) * 136, buf) {
                break;
            }
            if let Some(k) = buf
                .chunks_exact(136)
                .position(|r| r[0x10..0x18] == type_hash.to_le_bytes())
            {
                return Ok(at + k as u32);
            }
            at += n;
        }
    }
    Err(none())
}

/// Where a strong handle points now (the GC moves objects): [block +
/// 0x1470] -> [+0x1610] + slot * [+0x161C], each slot `object | 1 << 56`.
fn resolve_strong(handle: u32) -> Option<u64> {
    let context = read::<u64>(game_block()? + 0x1470)?;
    let slots = read::<u64>(context + 0x1610)?;
    let stride = read::<u32>(context + 0x161c)?;
    let v = read::<u64>(slots + u64::from((handle >> 4) & 0xff_ffff) * u64::from(stride))?;
    Some(v & 0x00ff_ffff_ffff_ffff)
}

/// A vehicle being made: the create task, held strongly.
struct Spawning {
    /// The strong handle, if it is still ours to release.
    holder: Option<Box<[u64; 4]>>,
    since: Instant,
    /// The strong handle was released (or the task never got one).
    released: bool,
}

impl Drop for Spawning {
    fn drop(&mut self) {
        if !self.released {
            // A task still running stays held: releasing it corrupts the
            // heap, and the helper may still refer to the holder, so keep
            // both alive (a small leak) rather than free the box.
            if let Some(holder) = self.holder.take() {
                std::mem::forget(holder);
            }
        }
    }
}

/// Starts making a Blista at (x, y, z) facing `heading`.
fn spawn_blista(x: f32, y: f32, z: f32, heading: f32) -> Step<Spawning> {
    spawn_model(BLISTA, None, x, y, z, heading)
}

/// Starts making a vehicle of `model` (with the named factory preset `preset`, its setup, if any) at
/// (x, y, z) facing `heading`.
fn spawn_model(model: u64, preset: Option<u32>, x: f32, y: f32, z: f32, heading: f32) -> Step<Spawning> {
    let token = token_for(VEHICLE_TASK)?;
    // The 96-byte block as the game's own calls fill it: model at +0x00, the
    // setup (a named factory preset's hash; -1 none) at +0x1C, position at +0x20, heading at +0x30, flags
    // 0x10100 at +0x38, -1.0f at +0x54; then the cancel token (0) and the
    // type token.
    let p = vector(x, y, z);
    let mut cells = [0u64; 14];
    cells[0] = model;
    cells[3] = u64::from(preset.unwrap_or(0xffff_ffff)) << 32;
    cells[4] = p[0];
    cells[5] = p[1];
    cells[6] = f(heading);
    cells[7] = 0x10100;
    cells[10] = 0xbf80_0000_0000_0000;
    cells[13] = u64::from(token);
    let task = call(CREATE_VEHICLE, &cells)?[0];
    let mut holder = Box::new([0u64; 4]);
    let base = BASE.load(Ordering::Relaxed);
    if !readable(task, 0x40) {
        return Err(RouteError::Failed(
            "the vehicle create native gave no task".into(),
        ));
    }
    // SAFETY: the game's strong-handle helper, with a holder of ours and
    // the task the create native returned.
    if let Err(f) = unsafe { guarded(base + PIN, holder.as_mut_ptr() as usize, task as usize) } {
        // The helper may have written a handle before it faulted; keep the
        // holder alive rather than free memory the game might still mean.
        std::mem::forget(holder);
        return Err(RouteError::Fault("holding the create task", f));
    }
    if holder[0] as u32 == 0 {
        return Err(RouteError::Failed(
            "the vehicle create task could not be held".into(),
        ));
    }
    Ok(Spawning {
        holder: Some(holder),
        since: Instant::now(),
        released: false,
    })
}

impl Spawning {
    /// The vehicle, once made. Task layout: status byte +0x12 (5 done),
    /// +0x20 error (0 when none), +0x28 the entity reference.
    fn poll(&mut self) -> Step<Option<Entity>> {
        let mut q = [0u64; 8];
        let done = self
            .holder
            .as_ref()
            .and_then(|holder| resolve_strong(holder[0] as u32))
            .is_some_and(|at| {
                // SAFETY: plain bytes; the array is ours.
                let bytes =
                    unsafe { std::slice::from_raw_parts_mut(q.as_mut_ptr().cast::<u8>(), 64) };
                read_bytes(at, bytes) && (q[2] >> 16) & 0xff == 5
            });
        if !done {
            if self.since.elapsed() > SPAWN_WAIT {
                return Err(RouteError::Failed(format!(
                    "the vehicle was not made in {} s",
                    SPAWN_WAIT.as_secs()
                )));
            }
            return Ok(None);
        }
        let base = BASE.load(Ordering::Relaxed);
        let Some(holder) = self.holder.as_mut() else {
            return Err(RouteError::Failed(
                "the vehicle create task lost its holder".into(),
            ));
        };
        // SAFETY: the game's release helper, with our holder; only once the
        // task is done (an early release corrupted the heap).
        unsafe { guarded(base + UNPIN, holder.as_mut_ptr() as usize, 0) }
            .map_err(|f| RouteError::Fault("releasing the create task", f))?;
        self.released = true;
        if q[4] != 0 {
            return Err(RouteError::Failed("the game refused the vehicle".into()));
        }
        let vehicle = Entity([q[5], q[6]]);
        if !vehicle.valid() {
            return Err(RouteError::Failed("the vehicle create gave none".into()));
        }
        Ok(Some(vehicle))
    }
}

// ---------------------------------------------------------------------------
// The routes
// ---------------------------------------------------------------------------

enum Phase {
    /// Until the player is in the world.
    WaitPlayer,
    /// The settling time after it.
    Settle(Instant),
    /// The route's first steps.
    Setup,
    /// downtown: the player held at the corner until the ground loads.
    FlyGround(Instant),
    /// downtown: the Blista being made at the corner.
    FlySpawn(Spawning),
    Fly(Flight),
    /// drive: the player held high over the start until the ground loads.
    DriveGround(Instant),
    /// drive: the Blista being made at the start (at the ground height given).
    DriveSpawn(Spawning, f32),
    Drive(Drive),
    Stopped,
}

struct Flight {
    mover: Entity,
    start: Instant,
    /// The last frame's time, for time-based ground smoothing.
    last: Instant,
    /// The smoothed ground height (none until first found).
    ground: Option<f32>,
    laps: u32,
}

struct Drive {
    car: Entity,
    model: u32,
    /// The ground height at the start, for the waypoints' height.
    ground: f32,
    /// The waypoint driven to.
    goal: usize,
    legs: u32,
    tasked: bool,
    leg_start: Instant,
    logged: Instant,
    reseats: u32,
    last_reseat: Option<Instant>,
}

struct Driver {
    route: Route,
    phase: Phase,
    /// The elected game script thread, and the frame it was last seen.
    chosen: Option<(i64, i64)>,
    election: Option<(i64, Vec<(i64, i64, i64)>)>,
    /// The route has started (the vehicle is ready and the route clock is on).
    started: bool,
    /// The elected thread ended after the route started.
    thread_lost: bool,
}

impl Driver {
    fn new(route: Route) -> Driver {
        Driver {
            route,
            phase: Phase::WaitPlayer,
            chosen: None,
            election: None,
            started: false,
            thread_lost: false,
        }
    }

    /// Whether `thread` is the one to step in, at `frame` (ViceHook's
    /// election: the thread calling on the most of 60 frames).
    fn elected(&mut self, frame: i64, thread: i64) -> bool {
        if let Some((id, seen)) = self.chosen {
            if thread == id {
                self.chosen = Some((id, frame));
                return true;
            }
            if frame - seen < LOST_FRAMES {
                return false;
            }
            if self.started || SETUP_BEGAN.load(Ordering::Relaxed) {
                self.thread_lost = true;
                return false;
            }
            tracing::info!(
                thread = id,
                "bench route: the game script thread stopped; electing another"
            );
            self.chosen = None;
        }
        let (start, seen) = self.election.get_or_insert_with(|| (frame, Vec::new()));
        match seen.iter_mut().find(|s| s.0 == thread) {
            Some(s) if s.2 != frame => {
                s.1 += 1;
                s.2 = frame;
            }
            Some(_) => {}
            None => seen.push((thread, 1, frame)),
        }
        if frame - *start < ELECT_FRAMES {
            return false;
        }
        let best = seen
            .iter()
            .max_by(|x, y| x.1.cmp(&y.1).then(y.0.cmp(&x.0)))
            .map(|s| (s.0, s.1));
        let span = frame - *start;
        let threads = seen.len();
        self.election = None;
        let Some((id, frames)) = best else {
            return false;
        };
        self.chosen = Some((id, frame));
        tracing::info!(
            thread = id,
            frames,
            of = span,
            threads,
            "bench route: runs in this game script thread"
        );
        id == thread
    }

    fn step(&mut self) -> Step<()> {
        let phase = std::mem::replace(&mut self.phase, Phase::Stopped);
        self.phase = match phase {
            Phase::WaitPlayer => {
                if player()?.valid() {
                    IN_WORLD.store(true, Ordering::Relaxed);
                    tracing::info!(
                        route = self.route.name(),
                        "bench route: the player is in the world; setup starts in {} s",
                        SETTLE.as_secs()
                    );
                    Phase::Settle(Instant::now())
                } else {
                    Phase::WaitPlayer
                }
            }
            Phase::Settle(since) if since.elapsed() < SETTLE => Phase::Settle(since),
            Phase::Settle(_) => Phase::Setup,
            Phase::Setup => self.setup()?,
            Phase::FlyGround(since) => {
                let (x, y) = bench::DOWNTOWN_CORNER;
                let v = vector(x, y, HOLD_Z - 200.0);
                call(REQUEST_COLLISION_AT_COORD, &[v[0], v[1]])?;
                match ground_z(x, y)? {
                    Some(z) => {
                        // The player beside the corner, the car on it.
                        let me = player()?;
                        teleport(me, x + 3.0, y, z + 1.0)?;
                        freeze(me, false)?;
                        Phase::FlySpawn(spawn_blista(x, y, z + 0.5, 0.0)?)
                    }
                    None if since.elapsed() > GROUND_WAIT => {
                        return Err(RouteError::Failed(format!(
                            "the ground at the corner did not load in {} s",
                            GROUND_WAIT.as_secs()
                        )));
                    }
                    None => Phase::FlyGround(since),
                }
            }
            Phase::FlySpawn(mut spawning) => {
                let me = player()?;
                match spawning.poll()? {
                    None => Phase::FlySpawn(spawning),
                    Some(car) => {
                        seat(me, car)?;
                        let flight = start_flight(car)?;
                        self.started = true;
                        Phase::Fly(flight)
                    }
                }
            }
            Phase::Fly(mut flight) => {
                flight.step()?;
                Phase::Fly(flight)
            }
            Phase::DriveGround(since) => {
                let (x, y) = bench::DRIVE_WAYPOINTS[0];
                let v = vector(x, y, HOLD_Z - 200.0);
                call(REQUEST_COLLISION_AT_COORD, &[v[0], v[1]])?;
                match ground_z(x, y)? {
                    Some(z) => {
                        // The player beside the start, the car on it.
                        let me = player()?;
                        teleport(me, x + 3.0, y, z + 1.0)?;
                        freeze(me, false)?;
                        let (nx, ny) = bench::DRIVE_WAYPOINTS[1];
                        let heading = bench::heading((x, y), (nx, ny));
                        Phase::DriveSpawn(spawn_blista(x, y, z + 0.5, heading)?, z)
                    }
                    None if since.elapsed() > GROUND_WAIT => {
                        return Err(RouteError::Failed(format!(
                            "the ground at the start did not load in {} s",
                            GROUND_WAIT.as_secs()
                        )));
                    }
                    None => Phase::DriveGround(since),
                }
            }
            Phase::DriveSpawn(mut spawning, ground) => match spawning.poll()? {
                None => Phase::DriveSpawn(spawning, ground),
                Some(car) => {
                    let me = player()?;
                    seat(me, car)?;
                    set_invincible(car)?;
                    let model = call(GET_ENTITY_MODEL, &[car.0[0], car.0[1]])?[0] as u32;
                    let (x, y) = bench::DRIVE_WAYPOINTS[0];
                    tracing::info!(
                        "bench route: drive: start at ({x:.0}, {y:.0}), a loop of {} waypoints, the game's AI driving with traffic",
                        bench::DRIVE_WAYPOINTS.len()
                    );
                    if !bench::try_start_route() {
                        return Err(RouteError::Failed(
                            "the benchmark route state changed before start".into(),
                        ));
                    }
                    self.started = true;
                    let now = Instant::now();
                    Phase::Drive(Drive {
                        car,
                        model,
                        ground,
                        goal: 1,
                        legs: 0,
                        tasked: false,
                        leg_start: now,
                        logged: now,
                        reseats: 0,
                        last_reseat: Some(now),
                    })
                }
            },
            Phase::Drive(mut drive) => {
                drive.step()?;
                Phase::Drive(drive)
            }
            Phase::Stopped => Phase::Stopped,
        };
        Ok(())
    }

    fn setup(&mut self) -> Step<Phase> {
        if bench::route_state() != RouteState::Pending {
            return Err(RouteError::Failed(
                "the benchmark route state changed before setup".into(),
            ));
        }
        SETUP_BEGAN.store(true, Ordering::Relaxed);
        fix_time_and_weather()?;
        let me = player()?;
        set_invincible(me)?;
        Ok(match self.route {
            Route::Downtown => {
                let (x, y) = bench::DOWNTOWN_CORNER;
                // Held at the corner while the area streams in; the collision
                // is asked for each frame until the ground is found.
                freeze(me, true)?;
                teleport(me, x, y, HOLD_Z)?;
                tracing::info!(
                    "bench route: downtown: waiting for the ground at ({x:.0}, {y:.0}) to load"
                );
                Phase::FlyGround(Instant::now())
            }
            Route::Drive => {
                let (x, y) = bench::DRIVE_WAYPOINTS[0];
                // Held over the start while the area streams in (from 800 m
                // up its collision never loaded); the collision is asked for
                // each frame until the ground is found.
                freeze(me, true)?;
                teleport(me, x, y, HOLD_Z)?;
                tracing::info!(
                    "bench route: drive: waiting for the ground at ({x:.0}, {y:.0}) to load"
                );
                Phase::DriveGround(Instant::now())
            }
        })
    }
}

/// The downtown flight's start: `mover` made invincible, without collision
/// and frozen in place; then moved each frame.
fn start_flight(mover: Entity) -> Step<Flight> {
    set_invincible(mover)?;
    call(
        SET_ENTITY_COLLISION,
        &[
            mover.0[0],
            mover.0[1],
            flag(false),
            flag(false),
            flag(false),
        ],
    )?;
    freeze(mover, true)?;
    if !bench::try_start_route() {
        return Err(RouteError::Failed(
            "the benchmark route state changed before start".into(),
        ));
    }
    let (x, y) = bench::DOWNTOWN_CORNER;
    tracing::info!(
        "bench route: downtown: start (corner {x:.0} {y:.0}, {:.0} m square, {:.0} m up, {:.0} m/s)",
        bench::DOWNTOWN_SIDE,
        bench::DOWNTOWN_UP,
        bench::DOWNTOWN_SPEED
    );
    let now = Instant::now();
    Ok(Flight {
        mover,
        start: now,
        last: now,
        ground: None,
        laps: 0,
    })
}

impl Flight {
    /// One frame of the flight, as ViceMenu's `flybench`.
    fn step(&mut self) -> Step<()> {
        let now = Instant::now();
        let t = self.start.elapsed().as_secs_f32();
        let dt = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        let ((x, y), heading, laps) = bench::downtown_at(t);
        // Follow the ground, smoothed over time; the last height where it
        // has not streamed in yet.
        if let Some(g) = ground_z(x, y)? {
            let alpha = 1.0 - (-dt / GROUND_SMOOTH).exp();
            self.ground = Some(self.ground.map_or(g, |h| h + (g - h) * alpha));
        }
        let z = bench::downtown_height(self.ground);
        let p = vector(x, y, z);
        let e = self.mover;
        call(
            SET_ENTITY_COORDS_NO_OFFSET,
            &cells_of(&[&e.0, &p, &[0, 0, 0, f(0.0)]]),
        )?;
        call(SET_ENTITY_HEADING, &[e.0[0], e.0[1], f(heading)])?;
        call(SET_CAM_RELATIVE, &[f(bench::downtown_sweep(t)), f(-0.15)])?;
        if laps != self.laps {
            self.laps = laps;
            tracing::info!("bench route: downtown: lap {laps} at {t:.0} s");
        }
        Ok(())
    }
}

impl Drive {
    /// One frame of the drive, as ViceMenu's `stresstest`.
    fn step(&mut self) -> Step<()> {
        let now = Instant::now();
        let me = player()?;
        // The car the player is in (references to it need not compare
        // equal to the one the create gave).
        let car = vehicle_of(me)?;
        if !car.valid() {
            // (Also the first frames after being seated.)
            if self
                .last_reseat
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(2))
            {
                return Ok(());
            }
            let exists = call(DOES_ENTITY_EXIST, &[self.car.0[0], self.car.0[1]])?[0] & 0xff != 0;
            if !exists || self.reseats >= 10 {
                return Err(RouteError::Failed(
                    "the player is out of the route's car and cannot be put back".into(),
                ));
            }
            self.reseats += 1;
            self.last_reseat = Some(now);
            tracing::warn!(
                times = self.reseats,
                "bench route: drive: the player left the car; seated again"
            );
            seat(me, self.car)?;
            self.tasked = false;
            return Ok(());
        }
        let (gx, gy) = bench::DRIVE_WAYPOINTS[self.goal];
        if !self.tasked {
            set_invincible(car)?;
            call(SET_DRIVER_ABILITY, &[me.0[0], me.0[1], f(1.0)])?;
            // The waypoints are near the start's height (as `stresstest`
            // gives its own).
            let goal = vector(gx, gy, self.ground);
            call(
                TASK_VEHICLE_DRIVE_TO_COORD,
                &cells_of(&[
                    &me.0,
                    &car.0,
                    &goal,
                    &[
                        f(30.0),
                        int(1),
                        u64::from(self.model),
                        int(1_074_528_293),
                        f(25.0),
                        f(-1.0),
                    ],
                ]),
            )?;
            self.tasked = true;
        }
        let (x, y, _) = coords(car)?;
        let dist = ((x - gx).powi(2) + (y - gy).powi(2)).sqrt();
        let taken = now.duration_since(self.leg_start);
        if dist < REACHED_M {
            tracing::info!(
                "bench route: drive: leg {} to ({gx:.0}, {gy:.0}) reached in {:.0} s",
                self.legs,
                taken.as_secs_f32()
            );
            self.legs += 1;
            self.goal = (self.goal + 1) % bench::DRIVE_WAYPOINTS.len();
            if self
                .legs
                .is_multiple_of(bench::DRIVE_WAYPOINTS.len() as u32)
            {
                tracing::info!(
                    "bench route: drive: lap {} done",
                    self.legs / bench::DRIVE_WAYPOINTS.len() as u32
                );
            }
            self.leg_start = now;
            self.tasked = false;
        } else if leg_stalled(taken, dist) {
            return Err(RouteError::Failed(format!(
                "the drive's leg {} to ({gx:.0}, {gy:.0}) was not reached in {} s",
                self.legs,
                LEG_LIMIT.as_secs()
            )));
        }
        if now.duration_since(self.logged) > Duration::from_secs(30) {
            let speed = f32::from_bits(call(GET_ENTITY_SPEED, &[car.0[0], car.0[1]])?[0] as u32);
            tracing::info!(
                "bench route: drive: leg {}, {dist:.0} m to go, {:.0} km/h at ({x:.0}, {y:.0})",
                self.legs,
                speed * 3.6
            );
            self.logged = now;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The tick
// ---------------------------------------------------------------------------

fn int_result(n: Native) -> Step<i64> {
    Ok(i64::from(call(n, &[])?[0] as u32 as i32))
}

/// Once per game frame, in the elected script thread: one step of the route.
///
/// This runs on every PLAYER_ENTITY call, before the same-frame early-out, so
/// route runs include the two guarded frame/thread queries per call. Compare
/// route runs with route runs, not with free roam.
fn tick() {
    let frame = match int_result(GET_FRAME_COUNT) {
        Ok(f) => f,
        Err(e) => return stop(&e),
    };
    if frame == LAST_FRAME.load(Ordering::Relaxed) {
        return;
    }
    let thread = match int_result(GET_ID_OF_THIS_THREAD) {
        Ok(t) if t > 0 => t,
        Ok(_) => return,
        Err(e) => return stop(&e),
    };
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(driver) = state.as_mut() else {
        return;
    };
    let elected = driver.elected(frame, thread);
    if driver.thread_lost {
        driver.phase = Phase::Stopped;
        drop(state);
        stop(&RouteError::Failed(
            "the game script thread ended after the route started".into(),
        ));
        return;
    }
    if !elected {
        return;
    }
    LAST_FRAME.store(frame, Ordering::Relaxed);
    if let Err(e) = driver.step() {
        driver.phase = Phase::Stopped;
        drop(state);
        stop(&e);
    }
}

/// Ends the route after `e`: a run that had started keeps its route label
/// and records a stop; a run that had not started is a failed route and the
/// benchmark continues as a normal one.
fn stop(e: &RouteError) {
    if !DONE.swap(true, Ordering::Relaxed) {
        tracing::warn!("bench route: stopped: {e}");
        let setup = SETUP_BEGAN.load(Ordering::Relaxed);
        match bench::route_state() {
            RouteState::Running => bench::set_route_state(RouteState::Stopped),
            RouteState::Pending | RouteState::Failed if setup => {
                bench::set_route_state(RouteState::FailedAfterSetup)
            }
            RouteState::Pending | RouteState::Failed => bench::set_route_state(RouteState::Failed),
            RouteState::FailedAfterSetup | RouteState::Stopped => {}
        }
        // Best effort: put the player back under the game's control after any
        // stop once setup began. It may still be in the route's car, or have
        // been left in the air; the route may also have stopped on a fault.
        if setup {
            release_player();
        }
    }
}

/// Undoes the player's freeze and collision changes, ignoring errors: the
/// route may already be in a bad state. The route's mover or car is not
/// restored here.
fn release_player() {
    let Ok(me) = player() else {
        return;
    };
    if !me.valid() {
        return;
    }
    let _ = call(
        SET_ENTITY_COLLISION,
        &[me.0[0], me.0[1], flag(true), flag(true), flag(true)],
    );
    let _ = freeze(me, false);
}

/// In front of PLAYER_PED_ID's handler.
unsafe extern "system" fn player_ped_id(ctx: *mut NativeContext) {
    // SAFETY: the game passes its native context.
    let query = unsafe { (*ctx).argc } < 0;
    if !query
        && ((ROUTE_ON.load(Ordering::Relaxed) && !DONE.load(Ordering::Relaxed))
            || VEH_BUSY.load(Ordering::Relaxed)
            || VEH_HOOKED.load(Ordering::Relaxed))
        && TICKING
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    {
        let _ticking = Ticking;
        if ROUTE_ON.load(Ordering::Relaxed) && !DONE.load(Ordering::Relaxed) && std::panic::catch_unwind(tick).is_err() {
            stop(&RouteError::Failed("a step panicked".into()));
        }
        if VEH_HOOKED.load(Ordering::Relaxed)
            && std::panic::catch_unwind(veh_tick).is_err()
        {
            veh_fail("a step panicked");
        }
    }
    let original = TRAMPOLINE.load(Ordering::Relaxed);
    // SAFETY: the trampoline runs the handler's displaced head, then the
    // rest of it, with the game's context.
    unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut NativeContext)>(original)(ctx)
    };
}

fn image_size(base: usize) -> Option<usize> {
    static SIZE: OnceLock<usize> = OnceLock::new();
    if let Some(s) = SIZE.get() {
        return Some(*s);
    }
    let pe = base as u64 + u64::from(read::<u32>(base as u64 + 0x3c)?);
    let size = read::<u32>(pe + 24 + 56)? as usize;
    Some(*SIZE.get_or_init(|| size))
}

/// Hooks PLAYER_PED_ID's handler when `LARP_BENCH_ROUTE` names a route.
/// On another game build, or with a handler not as expected, the route is
/// left off (a benchmark run then goes on without it).
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and nothing of it runs
/// yet.
pub unsafe fn apply_asked(base: usize, size: usize) {
    let asked = std::env::var("LARP_BENCH_ROUTE").ok().filter(|v| !v.trim().is_empty());
    // The F11 vehicle menu (larp_hle::vehmenu) spawns from the same hook; LARP_VEH_MENU=0 leaves it off.
    let menu = std::env::var("LARP_VEH_MENU").map_or(true, |v| v.trim() != "0");
    if asked.is_none() && !menu {
        return;
    }
    let give_up = |why: &str| {
        if let Some(asked) = &asked {
            tracing::warn!(route = %asked, "bench route: off: {why}");
            bench::set_route_state(RouteState::Failed);
        }
        if menu {
            tracing::warn!("vehicle menu: off: {why}");
        }
    };
    let route = match &asked {
        Some(_) => match bench::route() {
            Some(r) => Some(r),
            None => return give_up("not a route (downtown or drive)"),
        },
        None => None,
    };
    // The PE header's timestamp.
    let stamp = (|| {
        let pe = base as u64 + u64::from(read::<u32>(base as u64 + 0x3c)?);
        read::<u32>(pe + 8)
    })();
    if stamp != Some(BUILD) {
        return give_up("the routes know game build 1.0.2.1 only");
    }
    for n in ALL {
        if n.rva + 0x100 > size {
            return give_up("a native handler is outside the image");
        }
        // SAFETY: inside the mapped image (checked above); handler_id checks
        // the cold block it follows is inside the image too.
        let id = unsafe { handler_id(base, size, base + n.rva) };
        if id != Some(n.id) {
            return give_up(&format!("{} is not where 1.0.2.1 has it", n.name));
        }
    }
    let at = base + PLAYER_PED_ID.rva;
    // SAFETY: inside the mapped image (checked above).
    let head = unsafe { std::slice::from_raw_parts(at as *const u8, PLAYER_PED_ID_PROLOGUE.len()) };
    if head != PLAYER_PED_ID_PROLOGUE {
        return give_up("PLAYER_PED_ID's handler is already changed (another hook?)");
    }
    let jump = |to: usize| -> [u8; 14] {
        let mut j = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        j[6..].copy_from_slice(&(to as u64).to_le_bytes());
        j
    };
    // SAFETY: a fresh page of our own for the trampoline.
    let trampoline = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            64,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_EXECUTE_READWRITE,
        )
    }
    .cast::<u8>();
    if trampoline.is_null() {
        return give_up("no memory for the hook");
    }
    // SAFETY: our page: the displaced head, then a jump back after it.
    unsafe {
        std::ptr::copy_nonoverlapping(head.as_ptr(), trampoline, head.len());
        let back = jump(at + head.len());
        std::ptr::copy_nonoverlapping(back.as_ptr(), trampoline.add(head.len()), back.len());
    }
    BASE.store(base, Ordering::Relaxed);
    TRAMPOLINE.store(trampoline as usize, Ordering::Relaxed);
    if let Some(route) = route {
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Driver::new(route));
        ROUTE_ON.store(true, Ordering::Relaxed);
    }
    VEH_HOOKED.store(menu, Ordering::Relaxed);
    let patch = jump(player_ped_id as unsafe extern "system" fn(*mut NativeContext) as usize);
    let mut old = 0;
    // SAFETY: the handler's head (checked above), made writable for the
    // write and put back; nothing of the image runs yet.
    unsafe {
        if VirtualProtect(
            at as *const _,
            patch.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old,
        ) == 0
        {
            return give_up(&format!(
                "the handler would not become writable (error {})",
                GetLastError()
            ));
        }
        std::ptr::copy_nonoverlapping(patch.as_ptr(), at as *mut u8, patch.len());
        VirtualProtect(at as *const _, patch.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, patch.len());
    }
    if let Some(route) = route {
        tracing::info!(
            route = route.name(),
            natives = ALL.len(),
            "bench route: natives checked, the route runs from the game's script tick (PLAYER_PED_ID)"
        );
    }
    if menu {
        tracing::info!(natives = ALL.len(), "vehicle menu: natives checked, spawns run from the game's script tick (F11)");
    }
}

// ---------------------------------------------------------------------------
// The vehicle menu's spawns (larp_hle::vehmenu, F11)
// ---------------------------------------------------------------------------

/// A vehicle the F11 menu asks for.
#[derive(Clone, Debug)]
pub struct VehicleAsk {
    pub model: u64,
    /// A named factory preset (the create's setup), or none.
    pub preset: Option<u32>,
    pub name: String,
    /// Put the player in the driver's seat.
    pub inside: bool,
    pub invincible: bool,
    pub bulletproof_tyres: bool,
    /// Marked not stolen and owned by the player (no stolen-car tracking).
    pub no_tracker: bool,
}

enum VehJob {
    Idle,
    /// Waiting for a game script thread whose program can make a vehicle.
    Asked(VehicleAsk, Instant),
    /// Being made, by the create task of that thread.
    Making { ask: VehicleAsk, spawning: Spawning, thread: i64 },
    /// Teleport to the map's waypoint asked.
    TpAsked,
    /// Repair and wash the player's vehicle.
    Repair,
    /// Set the player's vehicle upright.
    Flip,
    /// Take a door off the player's vehicle (0 front left, 1 front right, 2 rear left, 3 rear right,
    /// 4 hood, 5 trunk; -1 all of them).
    RemovePart(i32),
    /// The player (or its vehicle) held high over the waypoint until the ground there has loaded.
    TpHold { mover: Entity, x: f32, y: f32, from: (f32, f32, f32), since: Instant, frame: i64 },
}

/// Upside down for this long (checked four times a second) and the player's vehicle is set upright
/// (`set_auto_flip`).
const FLIP_AFTER: Duration = Duration::from_millis(1500);
static AUTO_FLIP: AtomicBool = AtomicBool::new(true);
/// When the idle look last ran, and since when the vehicle has been upside down.
static FLIP_SEEN: Mutex<(Option<Instant>, Option<Instant>)> = Mutex::new((None, None));
/// When auto flip last looked.
static FLIP_LOOK: Mutex<Option<Instant>> = Mutex::new(None);

/// Auto flip on or off (on at start).
pub fn set_auto_flip(on: bool) {
    AUTO_FLIP.store(on, Ordering::Relaxed);
}

/// The F11 menu's tune for the player's vehicle: an engine power multiplier and metres a second of top speed
/// added (applied to each vehicle the player sits in, once a change).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tune {
    pub power: f32,
    pub top_speed_add: f32,
}

static TUNE: Mutex<(Tune, u64)> = Mutex::new((Tune { power: 1.0, top_speed_add: 0.0 }, 0));
/// When the tune last changed: it is applied once it has held still this long (holding Right in the menu
/// changed it many times a second, and each was applied: 2026-12-07 a crash seconds after).
static TUNE_AT: Mutex<Option<Instant>> = Mutex::new(None);
const TUNE_SETTLE: Duration = Duration::from_millis(700);
/// What each vehicle was last given, so each native is called only when its own value changes.
static GIVEN: Mutex<Option<(Entity, Tune)>> = Mutex::new(None);
/// The vehicle the tune was last applied to, with the tune's change number; and the vehicle's own top
/// speed (m/s, read before any tune) with the vehicle it is for.
static TUNED: Mutex<Option<(Entity, u64)>> = Mutex::new(None);
static BASE_TOP: Mutex<Option<(Entity, f32)>> = Mutex::new(None);
/// The player's vehicle's model key (`GET_ENTITY_MODEL`), read with its top speed.
static MODEL: AtomicU64 = AtomicU64::new(0);

/// Sets the tune (applied at the next idle look to the vehicle the player sits in, and to each later one).
pub fn set_tune(t: Tune) {
    let mut tune = TUNE.lock().unwrap_or_else(|e| e.into_inner());
    if tune.0 != t {
        *tune = (t, tune.1 + 1);
        *TUNE_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
}

pub fn tune() -> Tune {
    TUNE.lock().unwrap_or_else(|e| e.into_inner()).0
}

/// The player's vehicle's model key, while it sits in one (as the vehicle menu's list keys models).
pub fn vehicle_model() -> Option<u64> {
    vehicle_speed()?;
    BASE_TOP.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?;
    Some(MODEL.load(Ordering::Relaxed)).filter(|&m| m != 0)
}

/// The player's vehicle's own top speed (m/s, as the game estimates it before any tune), while it sits in one.
pub fn vehicle_top_speed() -> Option<f32> {
    if vehicle_speed().is_none() {
        return None;
    }
    BASE_TOP.lock().unwrap_or_else(|e| e.into_inner()).map(|b| b.1)
}

/// The tune onto `v` if it changed or `v` is new; its own top speed read first, before anything is applied.
fn apply_tune(v: Entity) {
    {
        let mut base = BASE_TOP.lock().unwrap_or_else(|e| e.into_inner());
        if base.is_none_or(|b| b.0 != v) {
            let top = call(GET_VEHICLE_ESTIMATED_MAX_SPEED, &[v.0[0], v.0[1]]).map(|r| f32::from_bits(r[0] as u32));
            let model = call(GET_ENTITY_MODEL, &[v.0[0], v.0[1]]).map(|r| r[0]).unwrap_or(0);
            match top {
                Ok(top) if top.is_finite() && top > 0.0 => {
                    tracing::info!(model = format!("{model:#018x}"), top_speed_mps = top, "vehicle menu: the player's vehicle");
                    *base = Some((v, top));
                    MODEL.store(model, Ordering::Relaxed);
                }
                _ => {
                    *base = None;
                    return;
                }
            }
        }
    }
    if TUNE_AT.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < TUNE_SETTLE) {
        return;
    }
    let (tune, number) = *TUNE.lock().unwrap_or_else(|e| e.into_inner());
    let mut tuned = TUNED.lock().unwrap_or_else(|e| e.into_inner());
    if *tuned == Some((v, number)) {
        return;
    }
    *tuned = Some((v, number));
    let mut given = GIVEN.lock().unwrap_or_else(|e| e.into_inner());
    // A vehicle given nothing yet stands at the game's own: x1, +0.
    let before = given.filter(|g| g.0 == v).map_or(Tune { power: 1.0, top_speed_add: 0.0 }, |g| g.1);
    if before == tune {
        return;
    }
    *given = Some((v, tune));
    let base = BASE_TOP.lock().unwrap_or_else(|e| e.into_inner()).map_or(0.0, |b| b.1);
    // The top speed modifier is a percentage of the vehicle's own.
    let percent = if base > 0.0 { tune.top_speed_add / base * 100.0 } else { 0.0 };
    let [a, b] = v.0;
    let power = (before.power != tune.power).then(|| call(SET_VEHICLE_CHEAT_POWER_INCREASE, &[a, b, f(tune.power)]).is_ok());
    let top = (before.top_speed_add != tune.top_speed_add).then(|| call(MODIFY_VEHICLE_TOP_SPEED, &[a, b, f(percent)]).is_ok());
    tracing::info!(power = tune.power, top_speed_add_mps = tune.top_speed_add, percent, power_set = ?power, top_set = ?top, "vehicle menu: tune applied");
}

/// Asks for a door, the hood or the trunk of the player's vehicle to be taken off (`part` as
/// [`VehJob::RemovePart`]'s); a repair puts them back.
pub fn remove_part(part: i32) -> bool {
    if !VEH_HOOKED.load(Ordering::Relaxed) {
        return false;
    }
    let mut job = VEH.lock().unwrap_or_else(|e| e.into_inner());
    if !matches!(*job, VehJob::Idle) {
        veh_note("Busy: the last spawn or teleport is still under way.");
        return true;
    }
    *job = VehJob::RemovePart(part);
    VEH_BUSY.store(true, Ordering::Release);
    true
}

/// Asks for the player's vehicle to be repaired and washed, or set upright.
pub fn vehicle_action(flip: bool) -> bool {
    if !VEH_HOOKED.load(Ordering::Relaxed) {
        return false;
    }
    let mut job = VEH.lock().unwrap_or_else(|e| e.into_inner());
    if !matches!(*job, VehJob::Idle) {
        veh_note("Busy: the last spawn or teleport is still under way.");
        return true;
    }
    *job = if flip { VehJob::Flip } else { VehJob::Repair };
    VEH_BUSY.store(true, Ordering::Release);
    true
}

/// The player's vehicle, while it sits in one: the game must say both that the player sits in a vehicle
/// (IS_PED_SITTING_IN_ANY_VEHICLE) and that it is not on foot (IS_PED_ON_FOOT). (GET_VEHICLE_PED_IS_USING
/// alone names the last vehicle after getting out; IS_PED_IN_ANY_VEHICLE said yes on foot too.) Each change
/// is logged with the driver's seat's answer.
fn my_vehicle() -> Step<Option<Entity>> {
    let me = player()?;
    let sitting = call(IS_PED_SITTING_IN_ANY_VEHICLE, &[me.0[0], me.0[1]])?[0] & 0xff != 0;
    let on_foot = call(IS_PED_ON_FOOT, &[me.0[0], me.0[1]])?[0] & 0xff != 0;
    let inside = sitting && !on_foot;
    static WAS: Mutex<Option<(bool, bool)>> = Mutex::new(None);
    let mut was = WAS.lock().unwrap_or_else(|e| e.into_inner());
    if *was != Some((sitting, on_foot)) {
        *was = Some((sitting, on_foot));
        let v = vehicle_of(me).unwrap_or_default();
        let driver = if v.valid() {
            call(GET_PED_IN_VEHICLE_SEAT, &[v.0[0], v.0[1], int(-1)]).map(|r| [r[0], r[1]]).unwrap_or_default()
        } else {
            [0, 0]
        };
        tracing::info!(
            sitting,
            on_foot,
            driver_is_player = driver == me.0,
            driver_first_cell_is_player = driver[0] == me.0[0],
            "vehicle menu: the player is {} a vehicle",
            if inside { "in" } else { "out of" }
        );
    }
    if !inside {
        return Ok(None);
    }
    let v = vehicle_of(me)?;
    Ok(v.valid().then_some(v))
}

fn repair(v: Entity) -> Step<()> {
    let [a, b] = v.0;
    call(SET_VEHICLE_FIXED, &[a, b])?;
    call(SET_VEHICLE_ENGINE_HEALTH, &[a, b, f(1000.0)])?;
    call(SET_VEHICLE_BODY_HEALTH, &[a, b, f(1000.0)])?;
    call(SET_VEHICLE_PETROL_TANK_HEALTH, &[a, b, f(1000.0)])?;
    call(SET_VEHICLE_DIRT_LEVEL, &[a, b, f(0.0)])?;
    call(WASH_DECALS_FROM_VEHICLE, &[a, b, f(1.0)])?;
    Ok(())
}

/// Upright on its heading, a metre up, still.
fn flip(v: Entity) -> Step<()> {
    let (x, y, z) = coords(v)?;
    let heading = f32::from_bits(call(GET_ENTITY_HEADING, &[v.0[0], v.0[1]])?[0] as u32);
    teleport(v, x, y, z + 1.0)?;
    call(SET_ENTITY_ROTATION, &cells_of(&[&v.0, &vector(0.0, 0.0, heading), &[int(2), flag(true)]]))?;
    call(SET_ENTITY_VELOCITY, &cells_of(&[&v.0, &vector(0.0, 0.0, 0.0)]))?;
    Ok(())
}

/// The player's vehicle's speed (m/s, f32 bits) and when it was read (ms since [`SPEED_EPOCH`]).
static SPEED: AtomicI64 = AtomicI64::new(0);
static SPEED_AT: AtomicI64 = AtomicI64::new(i64::MIN);
static SPEED_EPOCH: OnceLock<Instant> = OnceLock::new();

fn since_epoch_ms() -> i64 {
    SPEED_EPOCH.get_or_init(Instant::now).elapsed().as_millis() as i64
}

/// Whether the player sits in a vehicle, by the game (read in the last half second); none when the script
/// tick's hook is not in (another game build), so callers keep their own guess.
pub fn in_vehicle() -> Option<bool> {
    VEH_HOOKED.load(Ordering::Relaxed).then(|| vehicle_speed().is_some())
}

/// The player's vehicle's speed, m/s, read in the last half second (none on foot).
pub fn vehicle_speed() -> Option<f32> {
    // (Never read: SPEED_AT is i64::MIN, and the difference saturates far past the half second.)
    // 1.5 s: a slow stretch of script ticks made it lapse at half a second, and the gauge blinked off.
    (since_epoch_ms().saturating_sub(SPEED_AT.load(Ordering::Relaxed)) < 1500)
        .then(|| f32::from_bits(SPEED.load(Ordering::Relaxed) as u32))
}

/// The idle look, twenty times a second: the player's vehicle's speed (for the gauge), and four times a
/// second auto flip's: upside down for [`FLIP_AFTER`], it is set upright.
fn auto_flip() {
    let now = Instant::now();
    let mut seen = FLIP_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.0.is_some_and(|t| now.duration_since(t) < Duration::from_millis(50)) {
        return;
    }
    seen.0 = Some(now);
    let Ok(Some(v)) = my_vehicle() else {
        seen.1 = None;
        carvol::tick(None);
        smoke::tick(None, None);
        handling::track_drivetrain(None);
        return;
    };
    if let Ok(r) = call(GET_ENTITY_SPEED, &[v.0[0], v.0[1]]) {
        SPEED.store(i64::from(r[0] as u32), Ordering::Relaxed);
        SPEED_AT.store(since_epoch_ms(), Ordering::Relaxed);
    }
    apply_tune(v);
    handling::tick(v);
    stance::tick(v);
    wheels::tick(v);
    carvol::tick(Some(v));
    handling::track_drivetrain(Some(v));
    let ptr = (smoke::level() > 0 || enginesnd::active()).then(|| handling::vehicle_ptr(v)).flatten();
    smoke::tick(Some(v), ptr);
    enginesnd::tick(Some(v), ptr);
    if !AUTO_FLIP.load(Ordering::Relaxed) {
        seen.1 = None;
        return;
    }
    let mut flip_look = FLIP_LOOK.lock().unwrap_or_else(|e| e.into_inner());
    if flip_look.is_some_and(|t| now.duration_since(t) < Duration::from_millis(250)) {
        return;
    }
    *flip_look = Some(now);
    let upside_down = call(IS_ENTITY_UPSIDEDOWN, &[v.0[0], v.0[1]]).is_ok_and(|r| r[0] & 0xff != 0);
    if !upside_down {
        seen.1 = None;
        return;
    }
    let since = *seen.1.get_or_insert(now);
    if now.duration_since(since) >= FLIP_AFTER {
        seen.1 = None;
        match flip(v) {
            Ok(()) => tracing::info!("vehicle menu: auto flip: set upright"),
            Err(e) => tracing::warn!("vehicle menu: auto flip failed: {e}"),
        }
    }
}

/// How long a teleport waits for the ground at the waypoint to load before going back.
const TP_WAIT: Duration = Duration::from_secs(20);
/// Above the ground found, where the teleport sets the player down (about a foot).
const TP_ABOVE: f32 = 0.3;

/// Asks for a teleport to the map's waypoint, landing on the ground there; false when the hook is not in.
pub fn teleport_to_waypoint() -> bool {
    if !VEH_HOOKED.load(Ordering::Relaxed) {
        return false;
    }
    let mut job = VEH.lock().unwrap_or_else(|e| e.into_inner());
    if !matches!(*job, VehJob::Idle) {
        veh_note("Busy: the last spawn or teleport is still under way.");
        return true;
    }
    veh_note("Teleporting to the waypoint...");
    *job = VehJob::TpAsked;
    VEH_BUSY.store(true, Ordering::Release);
    true
}

/// The entity that moves: the player's vehicle when in one, else the player.
fn mover() -> Step<Entity> {
    match my_vehicle()? {
        Some(v) => Ok(v),
        None => player(),
    }
}

fn tp_start() -> Step<VehJob> {
    if call(IS_WAYPOINT_ACTIVE, &[])?[0] & 0xff == 0 {
        return Err(RouteError::Failed("no waypoint set on the map".into()));
    }
    let r = call(GET_WAYPOINT_COORDS, &[])?;
    let (x, y) = (f32::from_bits(r[0] as u32), f32::from_bits((r[0] >> 32) as u32));
    if !x.is_finite() || !y.is_finite() || x.abs() > 20_000.0 || y.abs() > 20_000.0 || (x == 0.0 && y == 0.0) {
        return Err(RouteError::Failed(format!("the waypoint's place reads wrong ({x}, {y})")));
    }
    let mover = mover()?;
    let from = coords(mover)?;
    freeze(mover, true)?;
    teleport(mover, x, y, HOLD_Z)?;
    tracing::info!(x, y, "vehicle menu: teleport: held over the waypoint until its ground loads");
    Ok(VehJob::TpHold { mover, x, y, from, since: Instant::now(), frame: -1 })
}

/// One frame of the hold: the collision asked for, and once the ground is there, set down on it.
fn tp_step(mover: Entity, x: f32, y: f32, from: (f32, f32, f32), since: Instant) -> Step<Option<VehJob>> {
    let v = vector(x, y, HOLD_Z);
    call(REQUEST_COLLISION_AT_COORD, &v)?;
    if let Some(z) = ground_z(x, y)? {
        teleport(mover, x, y, z + TP_ABOVE)?;
        call(SET_ENTITY_VELOCITY, &cells_of(&[&mover.0, &vector(0.0, 0.0, 0.0)]))?;
        freeze(mover, false)?;
        tracing::info!(x, y, z, "vehicle menu: teleport: set down on the ground");
        return Ok(None);
    }
    if since.elapsed() > TP_WAIT {
        teleport(mover, from.0, from.1, from.2)?;
        freeze(mover, false)?;
        return Err(RouteError::Failed("the ground at the waypoint did not load; put back where you were".into()));
    }
    Ok(Some(VehJob::TpHold { mover, x, y, from, since, frame: -1 }))
}

/// The hook is in for the menu.
static VEH_HOOKED: AtomicBool = AtomicBool::new(false);
/// A job is asked or under way (the script tick looks at nothing else while not).
static VEH_BUSY: AtomicBool = AtomicBool::new(false);
static VEH: Mutex<VehJob> = Mutex::new(VehJob::Idle);
static VEH_NOTE: Mutex<Option<String>> = Mutex::new(None);
/// Script threads whose program had no vehicle create type, in the frame tried (not asked again that frame).
static VEH_TRIED: Mutex<(i64, Vec<i64>)> = Mutex::new((-1, Vec::new()));
/// How long a spawn may wait for a script thread that can make it.
const VEH_ASK_WAIT: Duration = Duration::from_secs(15);

/// Whether the menu can spawn (the hook is in, on the known game build).
pub fn vehicles_ready() -> bool {
    VEH_HOOKED.load(Ordering::Relaxed)
}

/// Asks for `ask` to be spawned from the next script ticks; false when the menu's hook is not in.
pub fn spawn_vehicle(ask: VehicleAsk) -> bool {
    if !VEH_HOOKED.load(Ordering::Relaxed) {
        return false;
    }
    let mut job = VEH.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*job, VehJob::Making { .. }) {
        veh_note("Still making the last vehicle.");
        return true;
    }
    veh_note(&format!("Spawning {}...", ask.name));
    *job = VehJob::Asked(ask, Instant::now());
    VEH_BUSY.store(true, Ordering::Release);
    true
}

/// The latest spawn's word for the menu, taken.
pub fn vehicle_note() -> Option<String> {
    VEH_NOTE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn veh_note(text: &str) {
    *VEH_NOTE.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.to_owned());
}

/// Ends the job (the caller has left it idle).
fn veh_fail(why: &str) {
    veh_fail_as("Spawn failed", why);
}

fn veh_fail_as(what: &str, why: &str) {
    tracing::warn!("vehicle menu: {what}: {why}");
    veh_note(&format!("{what}: {why}"));
    VEH_BUSY.store(false, Ordering::Release);
}

/// One step of the menu's job, on a game script thread's PLAYER_PED_ID call.
fn veh_tick() {
    let Ok(mut job) = VEH.try_lock() else {
        return;
    };
    match std::mem::replace(&mut *job, VehJob::Idle) {
        VehJob::Idle => {
            VEH_BUSY.store(false, Ordering::Release);
            drop(job);
            carvol::pulse();
            auto_flip();
            drift::tick();
        }
        VehJob::RemovePart(part) => {
            drop(job);
            let parts: Vec<i32> = if part < 0 { (0..6).collect() } else { vec![part] };
            let result = my_vehicle().and_then(|v| match v {
                None => Err(RouteError::Failed("you are not in a vehicle".into())),
                Some(v) => {
                    for p in &parts {
                        // The door gone (true: deleted, not dropped on the road).
                        call(SET_VEHICLE_DOOR_BROKEN, &[v.0[0], v.0[1], int(*p), flag(true)])?;
                    }
                    Ok(())
                }
            });
            match result {
                Ok(()) => {
                    veh_note("Taken off (Repair & wash puts it back).");
                    VEH_BUSY.store(false, Ordering::Release);
                }
                Err(e) => veh_fail_as("Removing failed", &e.to_string()),
            }
        }
        done @ (VehJob::Repair | VehJob::Flip) => {
            drop(job);
            let flipping = matches!(done, VehJob::Flip);
            let what = if flipping { "Flip" } else { "Repair" };
            let result = my_vehicle().and_then(|v| match v {
                None => Err(RouteError::Failed("you are not in a vehicle".into())),
                Some(v) if flipping => flip(v),
                Some(v) => repair(v),
            });
            match result {
                Ok(()) => {
                    veh_note(if flipping { "Flipped upright." } else { "Repaired and washed." });
                    VEH_BUSY.store(false, Ordering::Release);
                }
                Err(e) => veh_fail_as(&format!("{what} failed"), &e.to_string()),
            }
        }
        VehJob::TpAsked => match tp_start() {
            Ok(next) => *job = next,
            Err(e) => {
                drop(job);
                veh_fail_as("Teleport failed", &e.to_string());
            }
        },
        VehJob::TpHold { mover, x, y, from, since, frame } => {
            // One step a game frame.
            let Ok(now) = int_result(GET_FRAME_COUNT) else {
                *job = VehJob::TpHold { mover, x, y, from, since, frame };
                return;
            };
            if now == frame {
                *job = VehJob::TpHold { mover, x, y, from, since, frame };
                return;
            }
            match tp_step(mover, x, y, from, since) {
                Ok(Some(VehJob::TpHold { mover, x, y, from, since, .. })) => {
                    *job = VehJob::TpHold { mover, x, y, from, since, frame: now }
                }
                Ok(_) => {
                    drop(job);
                    veh_note("Teleported to the waypoint.");
                    VEH_BUSY.store(false, Ordering::Release);
                }
                Err(e) => {
                    drop(job);
                    let _ = freeze(mover, false);
                    veh_fail_as("Teleport failed", &e.to_string());
                }
            }
        }
        VehJob::Asked(ask, since) => {
            if since.elapsed() > VEH_ASK_WAIT {
                drop(job);
                return veh_fail("no game script could make a vehicle (still loading?)");
            }
            let (Ok(frame), Ok(thread)) = (int_result(GET_FRAME_COUNT), int_result(GET_ID_OF_THIS_THREAD)) else {
                *job = VehJob::Asked(ask, since);
                return;
            };
            {
                let mut tried = VEH_TRIED.lock().unwrap_or_else(|e| e.into_inner());
                if tried.0 != frame {
                    *tried = (frame, Vec::new());
                }
                if thread <= 0 || tried.1.contains(&thread) {
                    *job = VehJob::Asked(ask, since);
                    return;
                }
                // Only a program with the vehicle create task type can make one.
                if token_for(VEHICLE_TASK).is_err() {
                    tried.1.push(thread);
                    *job = VehJob::Asked(ask, since);
                    return;
                }
            }
            match veh_start(&ask) {
                Ok(spawning) => *job = VehJob::Making { ask, spawning, thread },
                Err(e) => {
                    drop(job);
                    veh_fail(&e.to_string());
                }
            }
        }
        VehJob::Making { ask, mut spawning, thread } => {
            // The task is held through this thread's script context: polled from it only.
            if !matches!(int_result(GET_ID_OF_THIS_THREAD), Ok(t) if t == thread) {
                *job = VehJob::Making { ask, spawning, thread };
                return;
            }
            match spawning.poll() {
                Ok(None) => *job = VehJob::Making { ask, spawning, thread },
                Ok(Some(vehicle)) => {
                    drop(job);
                    match veh_finish(&ask, vehicle) {
                        Ok(()) => {
                            tracing::info!(model = format!("{:#018x}", ask.model), preset = ?ask.preset, "vehicle menu: spawned {}", ask.name);
                            veh_note(&format!("Spawned {}.", ask.name));
                            VEH_BUSY.store(false, Ordering::Release);
                        }
                        Err(e) => veh_fail(&format!("spawned, but {e}")),
                    }
                }
                Err(e) => {
                    drop(job);
                    veh_fail(&e.to_string());
                }
            }
        }
    }
}

/// Starts the create five metres in front of the player, facing its way.
fn veh_start(ask: &VehicleAsk) -> Step<Spawning> {
    let me = player()?;
    if !me.valid() {
        return Err(RouteError::Failed("no player in the world yet".into()));
    }
    let (x, y, z) = coords(me)?;
    let heading = f32::from_bits(call(GET_ENTITY_HEADING, &[me.0[0], me.0[1]])?[0] as u32);
    let rad = heading.to_radians();
    let (ahead_x, ahead_y) = (x - rad.sin() * 5.0, y + rad.cos() * 5.0);
    spawn_model(ask.model, ask.preset, ahead_x, ahead_y, z + 0.5, heading)
}

/// The asked settings on the made vehicle, through the game's own natives.
fn veh_finish(ask: &VehicleAsk, v: Entity) -> Step<()> {
    // The named factory preset once more, by the native the game's scripts use (the create's setup alone
    // left some as the base model: the Murica Dominator, 2026-12-07).
    if let Some(preset) = ask.preset {
        match call(APPLY_VEHICLE_PRESET, &[v.0[0], v.0[1], u64::from(preset)]) {
            Ok(_) => tracing::info!(preset = format!("{preset:#010x}"), "vehicle menu: preset applied"),
            Err(e) => tracing::warn!(error = %e, "vehicle menu: the preset was not applied"),
        }
    }
    let [a, b] = v.0;
    call(SET_VEHICLE_DOORS_LOCKED, &[a, b, int(1)])?;
    if ask.no_tracker {
        call(SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER, &[a, b, flag(true)])?;
        call(SET_VEHICLE_IS_STOLEN, &[a, b, flag(false)])?;
    }
    if ask.invincible {
        call(SET_ENTITY_INVINCIBLE, &[a, b, flag(true)])?;
        call(SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED, &[a, b, flag(false)])?;
    }
    if ask.bulletproof_tyres {
        call(SET_VEHICLE_TYRES_CAN_BURST, &[a, b, flag(false)])?;
    }
    if ask.inside {
        let me = player()?;
        seat(me, v)?;
        call(SET_VEHICLE_ENGINE_ON, &[a, b, flag(true), flag(true), flag(false)])?;
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_take_two_cells() {
        let v = vector(1.0, 2.0, 3.0);
        assert_eq!(v[0] as u32, 1.0f32.to_bits());
        assert_eq!((v[0] >> 32) as u32, 2.0f32.to_bits());
        assert_eq!(v[1], u64::from(3.0f32.to_bits()));
        assert_eq!(int(-1), 0xffff_ffff);
    }

    #[test]
    fn a_handler_reads_the_id_in_its_cold_block() {
        let mut code = vec![0u8; 0x60];
        code[..4].copy_from_slice(&[0x83, 0x79, 0x10, 0x00]);
        code[4..6].copy_from_slice(&[0x0f, 0x88]);
        // js rel32 from after the six-byte instruction to 0x40.
        code[6..10].copy_from_slice(&(0x40i32 - 10).to_le_bytes());
        code[0x40..0x42].copy_from_slice(&[0x48, 0xb8]);
        let id = 0x1122_3344_5566_7788u64;
        code[0x42..0x4a].copy_from_slice(&id.to_le_bytes());
        let base = code.as_ptr() as usize;
        // SAFETY: the test's own buffer is mapped and long enough.
        assert_eq!(unsafe { handler_id(base, code.len(), base) }, Some(id));
    }

    #[test]
    fn a_short_jump_and_a_second_register_encode_the_same_id() {
        for (jump, opcode) in [
            (vec![0x78, (0x40i8 - 6) as u8], [0x48u8, 0xb8]),
            (vec![0x0f, 0x88, 0x36, 0x00, 0x00, 0x00], [0x49, 0xba]),
        ] {
            let mut code = vec![0u8; 0x60];
            code[..4].copy_from_slice(&[0x83, 0x79, 0x10, 0x00]);
            code[4..4 + jump.len()].copy_from_slice(&jump);
            code[0x40..0x42].copy_from_slice(&opcode);
            let id = 0x8877_6655_4433_2211u64;
            code[0x42..0x4a].copy_from_slice(&id.to_le_bytes());
            let base = code.as_ptr() as usize;
            // SAFETY: the test's own buffer is mapped and long enough.
            assert_eq!(unsafe { handler_id(base, code.len(), base) }, Some(id));
        }
    }

    #[test]
    fn a_cold_block_outside_the_image_is_refused() {
        let mut code = vec![0u8; 0x60];
        code[..4].copy_from_slice(&[0x83, 0x79, 0x10, 0x00]);
        code[4..6].copy_from_slice(&[0x0f, 0x88]);
        // js rel32 to 0x1000, well outside this 0x60-byte image.
        code[6..10].copy_from_slice(&(0x1000i32 - 10).to_le_bytes());
        let base = code.as_ptr() as usize;
        // SAFETY: the test's own buffer is mapped and long enough.
        assert_eq!(unsafe { handler_id(base, code.len(), base) }, None);
    }

    #[test]
    fn a_handler_without_the_usual_head_is_refused() {
        let code = vec![0u8; 0x60];
        let base = code.as_ptr() as usize;
        // SAFETY: the test's own buffer is mapped and long enough.
        assert_eq!(unsafe { handler_id(base, code.len(), base) }, None);
    }

    #[test]
    fn election_needs_sixty_frames_and_replaces_a_lost_thread() {
        let mut driver = Driver::new(Route::Downtown);
        for frame in 0..60 {
            assert!(!driver.elected(frame, 7));
        }
        assert!(driver.elected(60, 7));
        assert!(driver.elected(61, 7));
        assert!(!driver.elected(62, 8));
        assert!(!driver.elected(151, 8));
        for frame in 152..=210 {
            assert!(!driver.elected(frame, 8));
        }
        assert!(driver.elected(211, 8));
    }

    #[test]
    fn losing_the_thread_after_start_is_reported() {
        let mut driver = Driver::new(Route::Downtown);
        for frame in 0..60 {
            assert!(!driver.elected(frame, 7));
        }
        assert!(driver.elected(60, 7));
        assert!(driver.elected(61, 7));
        driver.started = true;
        assert!(!driver.elected(151, 8));
        assert!(driver.thread_lost);
    }

    #[test]
    fn a_fault_in_a_guarded_call_is_caught() {
        unsafe extern "system" fn fault(_: usize, _: usize) -> u64 {
            // SAFETY: deliberately unmapped; the guard is what is tested.
            unsafe { std::ptr::read_volatile(1 as *const u64) }
        }
        // SAFETY: deliberately faults; the guard catches it.
        let caught = unsafe { guarded(fault as *const () as usize, 0, 0) };
        assert!(matches!(caught, Err(Fault(_))));
    }

    #[test]
    fn a_leg_is_stalled_only_after_the_limit_and_out_of_reach() {
        assert!(!leg_stalled(Duration::from_secs(599), 100.0));
        assert!(leg_stalled(Duration::from_secs(601), 100.0));
        assert!(!leg_stalled(Duration::from_secs(601), REACHED_M - 1.0));
    }
}
