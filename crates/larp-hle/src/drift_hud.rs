//! The drift missions' panel at the top of the picture, and their key (F12): the missions run in the game's
//! script tick (`larp_loader::bench_route::drift`); this draws what they say (`larp_gpu::fui`, the look of
//! `crate::fstyle`) and passes the key on.

use std::sync::Mutex;
use std::time::Duration;

use larp_gpu::fui::{self, Align, Face, Item, Layer, Slot};
use larp_loader::bench_route::drift::{self, Hud, clock, group};

use crate::fstyle::*;

/// The drift panels' size against the menu's.
const HUD_SCALE: f32 = 0.72;

/// One poll of the layer's input: `f12` the F12 key held. Returns whether it went down now.
pub fn input(f12: bool) -> bool {
    static HELD: Mutex<bool> = Mutex::new(false);
    let pressed = {
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let pressed = f12 && !*held;
        *held = f12;
        pressed
    };
    if pressed {
        drift::key_pressed();
    }
    draw();
    pressed
}

fn draw() {
    static SHOWN: Mutex<Option<Hud>> = Mutex::new(None);
    let now = drift::hud();
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if *shown == now {
        return;
    }
    match &now {
        None => fui::hide(Slot::Hud),
        Some(h) => fui::show(Slot::Hud, Layer { anchor: [0.5, 0.0], scale: HUD_SCALE, items: layout(h) }),
    }
    *shown = now;
}

fn upper(s: &str) -> String {
    s.to_uppercase()
}

/// A slanted pink tag with a label, its left at x; returns its right.
fn tag(out: &mut Vec<Item>, x: f32, y: f32, label: &str, colour: [f32; 4]) -> f32 {
    let w = fui::measure(Face::Title, 20.0, label) + 30.0;
    out.push(solid(x, y, w, 30.0, 10.0, colour));
    out.push(text(x + 15.0, y + 22.0, 20.0, Face::Title, Align::Left, WHITE, label));
    x + w
}

fn layout(h: &Hud) -> Vec<Item> {
    let mut out = Vec::new();
    match h {
        Hud::Prompt { name, metres, best } => {
            let (x, w) = (-280.0, 560.0);
            tag(&mut out, x, 64.0, "DRIFT ZONE", PINK);
            out.push(panel(x, 94.0, w, 116.0, 0.0));
            out.push(solid(x, 94.0, 6.0, 116.0, 0.0, PINK));
            shadowed(&mut out, x + 28.0, 148.0, 46.0, Face::Title, Align::Left, WHITE, &upper(name));
            let info = match best {
                Some(b) => format!("{:.2} KM     PERSONAL BEST  {}", *metres as f32 / 1000.0, group(*b)),
                None => format!("{:.2} KM     NO RECORD YET", *metres as f32 / 1000.0),
            };
            out.push(text(x + 30.0, 186.0, 21.0, Face::Text, Align::Left, DIM, info));
            // The key: F12 to start.
            out.push(solid(x + w - 118.0, 116.0, 92.0, 46.0, 6.0, with_alpha(WHITE, 0.95)));
            out.push(text(x + w - 72.0, 148.0, 28.0, Face::Title, Align::Centre, INK, "F12"));
            out.push(text(x + w - 72.0, 190.0, 19.0, Face::Title, Align::Centre, PINK, "START"));
        }
        Hud::Countdown { left, .. } => {
            let (s, colour) = if *left == 0 { ("GO!".to_owned(), PINK) } else { (left.to_string(), WHITE) };
            out.push(text(7.0, 337.0, 200.0, Face::Title, Align::Centre, with_alpha(PINK_DEEP, 0.85), s.clone()));
            out.push(text(0.0, 330.0, 200.0, Face::Title, Align::Centre, colour, s));
        }
        Hud::Running { score, seconds, progress, off_route, drift, last, .. } => {
            let (x, w) = (-230.0, 460.0);
            out.push(panel(x, 36.0, w, 104.0, 0.0));
            out.push(solid(x, 36.0, w, 4.0, 0.0, PINK));
            out.push(text(0.0, 68.0, 19.0, Face::Title, Align::Centre, PINK, "DRIFT SCORE"));
            shadowed(&mut out, 0.0, 126.0, 58.0, Face::Title, Align::Centre, WHITE, &group(*score));
            out.push(solid(x, 144.0, w, 36.0, 0.0, with_alpha(PANEL_TOP, 0.9)));
            out.push(text(x + 18.0, 169.0, 22.0, Face::Title, Align::Left, SOFT, clock(Duration::from_secs(u64::from(*seconds)))));
            meter(&mut out, x + 90.0, 159.0, w - 170.0, 6.0, *progress, PINK);
            out.push(text(x + w - 16.0, 169.0, 20.0, Face::Text, Align::Right, DIM, format!("{}%", (progress * 100.0) as u32)));
            match (drift, last) {
                (Some((points, mult, into)), _) => {
                    // The drift under way: its points, the multiplier in a white chip, the way to the next.
                    shadowed(&mut out, 36.0, 262.0, 66.0, Face::Title, Align::Right, PINK, &format!("+{}", group(*points)));
                    out.push(solid(54.0, 206.0, 96.0, 62.0, 14.0, WHITE));
                    out.push(text(104.0, 254.0, 46.0, Face::Title, Align::Centre, INK, format!("x{mult}")));
                    meter(&mut out, -170.0, 284.0, 340.0, 6.0, *into, if *mult >= 5 { YELLOW } else { WHITE });
                    out.push(text(0.0, 316.0, 19.0, Face::Title, Align::Centre, SOFT, "DRIFT"));
                }
                (None, Some((banked, ago))) => {
                    let fade = (1.0 - (ago - 1.2) / 0.6).clamp(0.0, 1.0);
                    match banked {
                        Some(p) => {
                            shadowed(&mut out, 0.0, 256.0, 54.0, Face::Title, Align::Centre, with_alpha(GREEN, fade), &format!("+{}", group(*p)));
                            out.push(text(0.0, 290.0, 20.0, Face::Title, Align::Centre, with_alpha(WHITE, fade), "BANKED"));
                        }
                        None => {
                            shadowed(&mut out, 0.0, 256.0, 44.0, Face::Title, Align::Centre, with_alpha(RED, fade), "DRIFT LOST");
                        }
                    }
                }
                _ => {}
            }
            if *off_route {
                out.push(solid(-210.0, 340.0, 420.0, 46.0, 10.0, with_alpha(RED, 0.9)));
                out.push(text(0.0, 372.0, 26.0, Face::Title, Align::Centre, WHITE, "BACK TO THE ROUTE!"));
            }
        }
        Hud::Result { name, why, finished, score, best_drift, seconds, record } => {
            let (x, w) = (-300.0, 600.0);
            let (label, colour) = if *finished { ("MISSION COMPLETE", PINK) } else { ("RUN OVER", with_alpha(WHITE, 0.35)) };
            tag(&mut out, x, 64.0, label, colour);
            let rows: [(&str, String); 3] = [
                ("SCORE", group(*score)),
                ("BEST DRIFT", group(*best_drift)),
                ("TIME", clock(Duration::from_secs(u64::from(*seconds)))),
            ];
            let height = 96.0 + rows.len() as f32 * 46.0 + if *finished { 20.0 } else { 54.0 };
            out.push(panel(x, 94.0, w, height, 0.0));
            out.push(solid(x, 94.0, 6.0, height, 0.0, colour));
            shadowed(&mut out, x + 28.0, 146.0, 42.0, Face::Title, Align::Left, WHITE, &upper(name));
            if !*finished {
                out.push(text(x + w - 24.0, 146.0, 22.0, Face::Text, Align::Right, DIM, upper(why)));
            }
            let mut y = 172.0;
            for (k, (label, value)) in rows.iter().enumerate() {
                out.push(solid(x + 24.0, y, w - 48.0, 40.0, 0.0, with_alpha(WHITE, if k % 2 == 0 { 0.06 } else { 0.02 })));
                out.push(text(x + 40.0, y + 28.0, 22.0, Face::Text, Align::Left, SOFT, *label));
                let big = if k == 0 { PINK } else { WHITE };
                out.push(text(x + w - 40.0, y + 30.0, 28.0, Face::Title, Align::Right, big, value.clone()));
                y += 46.0;
            }
            if *record {
                out.push(solid(x + w - 210.0, 70.0, 190.0, 34.0, 10.0, YELLOW));
                out.push(text(x + w - 115.0, 94.0, 22.0, Face::Title, Align::Centre, INK, "NEW RECORD!"));
            }
            if !*finished {
                chip(&mut out, x + 28.0, y + 8.0, "F12", "at the start to try again");
            }
        }
    }
    out
}
