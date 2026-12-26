//! Preserve native pointer event order within one ECS update. A frame's final
//! cursor position is not necessarily the position at a button transition.
use bevy::{input::ButtonState, prelude::*, window::WindowEvent};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PointerAction {
    Press(MouseButton, Option<Vec2>),
    Release(MouseButton, Option<Vec2>),
    Move(Vec2),
    Cancel,
}

pub(crate) struct PointerTimeline {
    cursor: Option<Vec2>,
    focused: bool,
}

impl Default for PointerTimeline {
    fn default() -> Self {
        Self {
            cursor: None,
            focused: true,
        }
    }
}

impl PointerTimeline {
    pub(crate) fn reset(&mut self, focused: bool, cursor: Option<Vec2>) {
        self.focused = focused;
        self.cursor = cursor.filter(|point| point.is_finite());
    }

    pub(crate) fn cursor(&self) -> Option<Vec2> {
        self.cursor
    }

    /// A stationary cursor can already be inside the host window when it gains
    /// focus. Only seed from a snapshot when no ordered motion/leave events in
    /// the batch could make that snapshot newer than a button press.
    pub(crate) fn seed_cursor(&mut self, cursor: Option<Vec2>) {
        if self.cursor.is_none() {
            self.cursor = cursor.filter(|point| point.is_finite());
        }
    }

    /// Coalesce motion only between button/focus boundaries. Button transitions
    /// retain the cursor position that preceded them, including in a single
    /// frame containing press, movement and release.
    pub(crate) fn observe(
        &mut self,
        primary: Entity,
        event: &WindowEvent,
    ) -> Option<PointerAction> {
        match event {
            WindowEvent::WindowFocused(event) if event.window == primary => {
                self.focused = event.focused;
                if !self.focused {
                    self.cursor = None;
                    return Some(PointerAction::Cancel);
                }
            }
            WindowEvent::CursorLeft(event) if event.window == primary => {
                self.cursor = None;
                return Some(PointerAction::Cancel);
            }
            WindowEvent::CursorMoved(event) if event.window == primary => {
                self.cursor = Some(event.position).filter(|point| point.is_finite());
                if self.focused {
                    return self.cursor.map(PointerAction::Move);
                }
            }
            WindowEvent::MouseButtonInput(event) if event.window == primary && self.focused => {
                return match event.state {
                    ButtonState::Pressed => Some(PointerAction::Press(event.button, self.cursor)),
                    ButtonState::Released => {
                        Some(PointerAction::Release(event.button, self.cursor))
                    }
                };
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        input::mouse::MouseButtonInput,
        window::{CursorLeft, CursorMoved, WindowFocused},
    };

    fn moved(window: Entity, x: f32, y: f32) -> WindowEvent {
        WindowEvent::CursorMoved(CursorMoved {
            window,
            position: Vec2::new(x, y),
            delta: None,
        })
    }

    fn button(window: Entity, state: ButtonState) -> WindowEvent {
        WindowEvent::MouseButtonInput(MouseButtonInput {
            window,
            button: MouseButton::Left,
            state,
        })
    }

    #[test]
    fn press_motion_and_release_in_one_batch_keep_both_endpoints() {
        let window = Entity::PLACEHOLDER;
        let mut timeline = PointerTimeline::default();
        timeline.observe(window, &moved(window, 100., 80.));
        let down = timeline.observe(window, &button(window, ButtonState::Pressed));
        assert_eq!(
            timeline.observe(window, &moved(window, 130., 90.)),
            Some(PointerAction::Move(Vec2::new(130., 90.)))
        );
        timeline.observe(window, &moved(window, 155., 103.));
        let up = timeline.observe(window, &button(window, ButtonState::Released));
        timeline.observe(window, &moved(window, 200., 200.));
        assert_eq!(
            down,
            Some(PointerAction::Press(
                MouseButton::Left,
                Some(Vec2::new(100., 80.))
            ))
        );
        assert_eq!(
            up,
            Some(PointerAction::Release(
                MouseButton::Left,
                Some(Vec2::new(155., 103.))
            ))
        );
        assert_eq!(timeline.cursor(), Some(Vec2::new(200., 200.)));
    }

    #[test]
    fn movement_after_press_is_available_without_waiting_for_another_frame() {
        let window = Entity::PLACEHOLDER;
        let mut timeline = PointerTimeline::default();
        timeline.observe(window, &moved(window, 10., 20.));
        let press = timeline.observe(window, &button(window, ButtonState::Pressed));
        timeline.observe(window, &moved(window, 40., 60.));
        assert_eq!(
            press,
            Some(PointerAction::Press(
                MouseButton::Left,
                Some(Vec2::new(10., 20.))
            ))
        );
        assert_eq!(timeline.cursor(), Some(Vec2::new(40., 60.)));
    }

    #[test]
    fn loss_of_focus_or_cursor_cancels_and_never_reuses_stale_coordinates() {
        let window = Entity::PLACEHOLDER;
        let mut timeline = PointerTimeline::default();
        timeline.observe(window, &moved(window, 20., 30.));
        assert_eq!(
            timeline.observe(window, &WindowEvent::CursorLeft(CursorLeft { window })),
            Some(PointerAction::Cancel)
        );
        assert_eq!(timeline.cursor(), None);
        timeline.observe(window, &moved(window, 40., 50.));
        assert_eq!(
            timeline.observe(
                window,
                &WindowEvent::WindowFocused(WindowFocused {
                    window,
                    focused: false
                })
            ),
            Some(PointerAction::Cancel)
        );
        assert_eq!(
            timeline.observe(window, &button(window, ButtonState::Pressed)),
            None
        );
        timeline.observe(
            window,
            &WindowEvent::WindowFocused(WindowFocused {
                window,
                focused: true,
            }),
        );
        assert_eq!(
            timeline.observe(window, &button(window, ButtonState::Released)),
            Some(PointerAction::Release(MouseButton::Left, None))
        );
    }

    #[test]
    fn stationary_cursor_can_start_first_drag_after_focus_returns() {
        let window = Entity::PLACEHOLDER;
        let mut timeline = PointerTimeline::default();
        timeline.reset(false, Some(Vec2::new(32., 48.)));
        assert_eq!(
            timeline.observe(window, &button(window, ButtonState::Pressed)),
            None
        );
        timeline.observe(
            window,
            &WindowEvent::WindowFocused(WindowFocused {
                window,
                focused: true,
            }),
        );
        assert_eq!(
            timeline.observe(window, &button(window, ButtonState::Pressed)),
            Some(PointerAction::Press(
                MouseButton::Left,
                Some(Vec2::new(32., 48.))
            ))
        );
    }
}
