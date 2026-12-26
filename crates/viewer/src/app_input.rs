//! Explicit native keyboard/wheel capture. No global hooks, clipboard or OS
//! injection. The captured identity is a process epoch plus surface ID.
use crate::{
    Interaction, Model,
    keyboard_desk::KeyboardDesk,
    native_apps::{NativeApps, SurfaceKey},
    presentation::Presentation,
};
use bevy::{
    input::{ButtonState, mouse::MouseScrollUnit},
    prelude::*,
    window::{PrimaryWindow, WindowEvent},
};
use wyndlet_core::AppId;
use wyndlet_surface::Input;

#[derive(Resource, Default)]
pub(crate) struct Capture {
    target: Option<(AppId, SurfaceKey)>,
    // Prevent the release frame (or held navigation keys) from operating the desktop.
    consumed: bool,
    draining: bool,
}

impl Capture {
    pub(crate) fn target(&self) -> Option<AppId> {
        self.target.map(|(app, _)| app)
    }
    pub(crate) fn blocks_shortcuts(&self) -> bool {
        self.target.is_some() || self.consumed || self.draining
    }
    fn leave(&mut self, apps: &mut NativeApps) {
        if let Some((app, key)) = self.target.take() {
            apps.cancel_input(app, key);
        }
        self.consumed = true;
        self.draining = true;
    }
}

fn usage(key: KeyCode) -> Option<u16> {
    use KeyCode::*;
    let letters = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    if let Some(i) = letters.iter().position(|&k| k == key) {
        return Some(0x04 + i as u16);
    }
    let digits = [
        Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0,
    ];
    if let Some(i) = digits.iter().position(|&k| k == key) {
        return Some(0x1e + i as u16);
    }
    Some(match key {
        Enter => 0x28,
        Backspace => 0x2a,
        Tab => 0x2b,
        Space => 0x2c,
        Minus => 0x2d,
        Equal => 0x2e,
        BracketLeft => 0x2f,
        BracketRight => 0x30,
        Backslash => 0x31,
        Semicolon => 0x33,
        Quote => 0x34,
        Backquote => 0x35,
        Comma => 0x36,
        Period => 0x37,
        Slash => 0x38,
        CapsLock => 0x39,
        F2 => 0x3b,
        F3 => 0x3c,
        F4 => 0x3d,
        F5 => 0x3e,
        F7 => 0x40,
        F8 => 0x41,
        F9 => 0x42,
        F10 => 0x43,
        F11 => 0x44,
        F12 => 0x45,
        Insert => 0x49,
        Home => 0x4a,
        PageUp => 0x4b,
        Delete => 0x4c,
        End => 0x4d,
        PageDown => 0x4e,
        ArrowRight => 0x4f,
        ArrowLeft => 0x50,
        ArrowDown => 0x51,
        ArrowUp => 0x52,
        ControlLeft => 0xe0,
        ShiftLeft => 0xe1,
        AltLeft => 0xe2,
        SuperLeft => 0xe3,
        ControlRight => 0xe4,
        ShiftRight => 0xe5,
        AltRight => 0xe6,
        SuperRight => 0xe7,
        _ => return None,
    })
}

fn wheel(value: f32, unit: MouseScrollUnit) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let lines = match unit {
        MouseScrollUnit::Line => value,
        MouseScrollUnit::Pixel => value / 40.0,
    };
    (lines * 120.0).round().clamp(-960.0, 960.0) as i32
}

pub(crate) fn route(
    mut capture: ResMut<Capture>,
    mut apps: ResMut<NativeApps>,
    model: Res<Model>,
    presentation: Res<Presentation>,
    interaction: Res<Interaction>,
    desk: Res<KeyboardDesk>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut events: MessageReader<WindowEvent>,
) {
    let batch: Vec<_> = events.read().collect();
    capture.consumed = false;
    if capture.draining {
        capture.consumed = true;
        if keys.get_pressed().next().is_none() {
            capture.draining = false;
        }
    }
    let Ok((primary, window)) = windows.single() else {
        capture.leave(&mut apps);
        return;
    };
    let lost = !window.focused
        || batch.iter().any(|event| {
            matches!(event,
        WindowEvent::WindowFocused(e) if e.window == primary && !e.focused)
        });
    let clicked = mouse.get_just_pressed().next().is_some()
        || batch.iter().any(|event| {
            matches!(event,
        WindowEvent::MouseButtonInput(e) if e.window == primary && e.state == ButtonState::Pressed)
        });
    let busy = interaction.grab.is_some()
        || interaction.press.held().is_some()
        || interaction.surface_press.is_some();
    if let Some((app, key)) = capture.target {
        if lost
            || clicked
            || busy
            || desk.open()
            || !model.0.presented(app)
            || !presentation.window(app).interactive()
            || model.0.focused() != Some(app)
            || apps.key(app) != Some(key)
            || keys.just_pressed(KeyCode::Escape)
            || keys.just_pressed(KeyCode::F6)
            || keys.just_pressed(KeyCode::F1)
        {
            capture.leave(&mut apps);
            return;
        }
        for event in batch {
            let mut pending = Vec::new();
            match event {
                WindowEvent::KeyboardInput(event) if event.window == primary => {
                    let pressed = event.state == ButtonState::Pressed;
                    if let Some(usage) = usage(event.key_code) {
                        pending.push(Input::Key {
                            usage,
                            pressed,
                            repeat: pressed && event.repeat,
                        });
                    }
                    if pressed
                        && !matches!(event.key_code, KeyCode::F1 | KeyCode::F6 | KeyCode::Escape)
                    {
                        if let Some(text) = &event.text {
                            // Send a bounded, complete text event, not a truncated prefix.
                            if text.chars().count() > 16 {
                                capture.leave(&mut apps);
                                return;
                            }
                            pending.extend(
                                text.chars().filter(|ch| !ch.is_control()).map(Input::Text),
                            );
                        }
                    }
                }
                WindowEvent::MouseWheel(event) if event.window == primary => {
                    let (x, y) = (wheel(event.x, event.unit), wheel(event.y, event.unit));
                    if x != 0 || y != 0 {
                        pending.push(Input::Wheel(x, y));
                    }
                }
                _ => {}
            }
            if !pending.is_empty() && !apps.enqueue_input(app, key, &pending) {
                // Backpressure must never leave a key held in a child.
                capture.leave(&mut apps);
                return;
            }
        }
    } else if keys.just_pressed(KeyCode::F6) {
        capture.consumed = true;
        if !lost
            && !clicked
            && !busy
            && !desk.open()
            && !capture.draining
            && mouse.get_pressed().next().is_none()
        {
            if let Some(app) = model
                .0
                .focused()
                .filter(|app| app.is_native() && presentation.window(*app).interactive())
            {
                if let Some(key) = apps.key(app) {
                    if apps.enqueue_input(app, key, &[Input::Focus(true)]) {
                        capture.target = Some((app, key));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_codes_are_stable_and_desktop_escape_keys_reserved() {
        assert_eq!(usage(KeyCode::ArrowRight), Some(0x4f));
        assert_eq!(usage(KeyCode::KeyA), Some(4));
        assert_eq!(usage(KeyCode::F6), None);
        assert_eq!(usage(KeyCode::Escape), None);
        assert_eq!(usage(KeyCode::F1), None);
    }
    #[test]
    fn wheel_quantisation_is_bounded() {
        assert_eq!(wheel(1.0, MouseScrollUnit::Line), 120);
        assert_eq!(wheel(-40.0, MouseScrollUnit::Pixel), -120);
        assert_eq!(wheel(1000.0, MouseScrollUnit::Line), 960);
        assert_eq!(wheel(f32::NAN, MouseScrollUnit::Line), 0);
    }
}
