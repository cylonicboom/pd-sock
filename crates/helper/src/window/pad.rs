//! Gamepad, keys and mouse all end up as the same few moves.
//!
//! The pad comes through gilrs, polled from the UI thread every frame (gilrs
//! is not Send everywhere). D-pad and left stick move, South (A / cross)
//! chooses, East (B / circle) goes back; the stick repeats while held. On a
//! Deck in Game Mode, Steam Input shows the built-in controls as a pad.

use std::time::{Duration, Instant};

use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Choose,
    Back,
}

const STICK_ON: f32 = 0.6;
const STICK_OFF: f32 = 0.3;
const REPEAT_FIRST: Duration = Duration::from_millis(400);
const REPEAT_NEXT: Duration = Duration::from_millis(120);

pub struct Pad {
    gilrs: Option<gilrs::Gilrs>,
    held: Option<(Nav, Instant)>,
}

impl Pad {
    pub fn new() -> Self {
        let gilrs = match gilrs::Gilrs::new() {
            Ok(g) => Some(g),
            Err(e) => {
                tracing::warn!("no gamepad support: {e}");
                None
            }
        };
        Self { gilrs, held: None }
    }

    pub fn poll(&mut self) -> Vec<Nav> {
        use gilrs::{Axis, Button, EventType};
        let mut out = Vec::new();
        let Some(g) = self.gilrs.as_mut() else {
            return out;
        };
        while let Some(ev) = g.next_event() {
            match ev.event {
                EventType::ButtonPressed(b, _) => {
                    if let Some(n) = match b {
                        Button::DPadUp => Some(Nav::Up),
                        Button::DPadDown => Some(Nav::Down),
                        Button::DPadLeft => Some(Nav::Left),
                        Button::DPadRight => Some(Nav::Right),
                        Button::South => Some(Nav::Choose),
                        Button::East => Some(Nav::Back),
                        _ => None,
                    } {
                        out.push(n);
                    }
                }
                EventType::AxisChanged(Axis::LeftStickY, v, _) => {
                    // gilrs: up is positive
                    let want = if v > STICK_ON {
                        Some(Nav::Up)
                    } else if v < -STICK_ON {
                        Some(Nav::Down)
                    } else if v.abs() < STICK_OFF {
                        None
                    } else {
                        self.held.map(|(n, _)| n)
                    };
                    match (want, self.held) {
                        (Some(n), Some((h, _))) if n == h => {}
                        (Some(n), _) => {
                            out.push(n);
                            self.held = Some((n, Instant::now() + REPEAT_FIRST));
                        }
                        (None, _) => self.held = None,
                    }
                }
                _ => {}
            }
        }
        if let Some((n, at)) = self.held {
            if Instant::now() >= at {
                out.push(n);
                self.held = Some((n, Instant::now() + REPEAT_NEXT));
            }
        }
        out
    }
}

/// The same moves from the keyboard.
pub fn keys(ctx: &egui::Context) -> Vec<Nav> {
    use egui::Key;
    ctx.input(|i| {
        [
            (Key::ArrowUp, Nav::Up),
            (Key::ArrowDown, Nav::Down),
            (Key::ArrowLeft, Nav::Left),
            (Key::ArrowRight, Nav::Right),
            (Key::Enter, Nav::Choose),
            (Key::Space, Nav::Choose),
            (Key::Escape, Nav::Back),
            (Key::Backspace, Nav::Back),
        ]
        .into_iter()
        .filter(|(k, _)| i.key_pressed(*k))
        .map(|(_, n)| n)
        .collect()
    })
}
