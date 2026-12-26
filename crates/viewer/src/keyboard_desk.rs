//! A non-spatial, keyboard-first control surface. The desktop model remains
//! authoritative; assistive-technology actions use the same bounded commands.
#![allow(deprecated)] // Bevy 0.20's native UI Interaction is still supported.

use crate::{Interaction, Model, presentation::Presentation};
use accesskit::{Action as AccessAction, Node as AccessNode, Role, TreeId};
use bevy::{
    a11y::{AccessibilityNode, ActionRequest},
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    ui::{FocusPolicy, Interaction as UiInteraction},
    window::PrimaryWindow,
};
use wyndlet_core::{
    Action, AppId, Desktop, Mode,
    groups::{Arrangement, WindowSet},
    spatial::DockSlot,
};

const STEP: f32 = 0.16;
const ANGLE: f32 = 0.07;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Window,
    Geometry,
    Groups,
}

impl Page {
    const ALL: [Self; 3] = [Self::Window, Self::Geometry, Self::Groups];

    fn label(self) -> &'static str {
        match self {
            Self::Window => "Window",
            Self::Geometry => "Geometry",
            Self::Groups => "Groups",
        }
    }

    fn actions(self) -> &'static [Command] {
        match self {
            Self::Window => &[
                Command::Show,
                Command::Minimise,
                Command::Maximise,
                Command::Close,
                Command::Dock(DockSlot::Left),
                Command::Dock(DockSlot::Right),
                Command::Dock(DockSlot::Top),
                Command::Dock(DockSlot::Bottom),
                Command::Undock,
            ],
            Self::Geometry => &[
                Command::Move(-1, 0),
                Command::Move(1, 0),
                Command::Move(0, 1),
                Command::Move(0, -1),
                Command::Resize(1, 0),
                Command::Resize(-1, 0),
                Command::Resize(0, 1),
                Command::Resize(0, -1),
                Command::Rotate(-1, 0),
                Command::Rotate(1, 0),
                Command::Rotate(0, 1),
                Command::Rotate(0, -1),
                Command::Level,
            ],
            Self::Groups => &[
                Command::Select,
                Command::SelectAll,
                Command::ClearSelection,
                Command::Link,
                Command::Unlink,
                Command::Tile,
                Command::Cascade,
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Show,
    Minimise,
    Maximise,
    Close,
    Dock(DockSlot),
    Undock,
    Move(i8, i8),
    Resize(i8, i8),
    Rotate(i8, i8),
    Level,
    Select,
    SelectAll,
    ClearSelection,
    Link,
    Unlink,
    Tile,
    Cascade,
}

impl Command {
    fn label(self) -> &'static str {
        match self {
            Self::Show => "Show / focus",
            Self::Minimise => "Minimise",
            Self::Maximise => "Maximise / restore",
            Self::Close => "Close window",
            Self::Dock(DockSlot::Left) => "Dock left",
            Self::Dock(DockSlot::Right) => "Dock right",
            Self::Dock(DockSlot::Top) => "Dock top",
            Self::Dock(DockSlot::Bottom) => "Dock bottom",
            Self::Undock => "Undock",
            Self::Move(-1, 0) => "Move left",
            Self::Move(1, 0) => "Move right",
            Self::Move(0, 1) => "Move up",
            Self::Move(0, -1) => "Move down",
            Self::Resize(1, 0) => "Wider",
            Self::Resize(-1, 0) => "Narrower",
            Self::Resize(0, 1) => "Taller",
            Self::Resize(0, -1) => "Shorter",
            Self::Rotate(-1, 0) => "Yaw left",
            Self::Rotate(1, 0) => "Yaw right",
            Self::Rotate(0, 1) => "Pitch up",
            Self::Rotate(0, -1) => "Pitch down",
            Self::Level => "Face forward",
            Self::Select => "Toggle selection",
            Self::SelectAll => "Select all visible",
            Self::ClearSelection => "Clear selection",
            Self::Link => "Link selection",
            Self::Unlink => "Unlink selection",
            Self::Tile => "Tile selection",
            Self::Cascade => "Cascade selection",
            _ => "Adjust window",
        }
    }

    fn enabled(self, model: &Desktop, app: AppId, allowed: WindowSet) -> bool {
        let normal = model.selectable(app) && allowed.contains(app);
        let visible = model.presented(app) && allowed.contains(app);
        let selection = model.selection();
        let selected_ready = !selection.is_empty() && selection.intersection(allowed) == selection;
        match self {
            Self::Show => !app.is_auxiliary() || model.window(app).mode != Mode::Closed,
            Self::Minimise | Self::Maximise | Self::Close => visible,
            Self::Undock => normal && model.docked_slot(app).is_some(),
            Self::Dock(slot) => {
                normal
                    && (model.docked_slot(app) == Some(slot)
                        || model.size_limits(app).accepts(slot.pose()))
            }
            Self::Resize(x, y) => {
                normal
                    && model.window(app).pose
                        != model.window(app).pose.resized_with_limits(
                            f32::from(x) * STEP,
                            f32::from(y) * STEP,
                            false,
                            model.size_limits(app),
                        )
            }
            Self::SelectAll => !allowed
                .intersection(WindowSet::from_filter(|id| model.selectable(id)))
                .is_empty(),
            Self::ClearSelection => !selection.is_empty(),
            Self::Link => selected_ready && selection.len() >= 2,
            Self::Unlink => {
                selected_ready
                    && selection
                        .iter()
                        .any(|id| !model.group_members(id).is_empty())
            }
            Self::Tile => model.can_arrange_selection(Arrangement::Tile, allowed),
            Self::Cascade => model.can_arrange_selection(Arrangement::Cascade, allowed),
            _ => normal,
        }
    }

    fn apply(self, model: &mut Desktop, app: AppId, allowed: WindowSet) -> bool {
        if !self.enabled(model, app, allowed) {
            return false;
        }
        let mut pose = model.window(app).pose;
        match self {
            Self::Show => model.dispatch(app, Action::Restore),
            Self::Minimise => model.dispatch(app, Action::Minimise),
            Self::Maximise => model.dispatch(app, Action::ToggleMaximise),
            Self::Close => model.dispatch(app, Action::Close),
            Self::Dock(slot) => model.dock(app, slot),
            Self::Undock => model.undock(app),
            Self::Move(x, y) => {
                model.dispatch(app, Action::Focus);
                model.select_for_move(app, allowed);
                let capture = model.capture_move(app, allowed);
                model.translate_group(capture, f32::from(x) * STEP, f32::from(y) * STEP);
            }
            Self::Resize(x, y) => model.set_pose(
                app,
                pose.resized(f32::from(x) * STEP, f32::from(y) * STEP, false),
            ),
            Self::Rotate(x, y) => {
                pose.yaw += f32::from(x) * ANGLE;
                pose.pitch += f32::from(y) * ANGLE;
                model.set_pose(app, pose);
            }
            Self::Level => {
                pose.yaw = 0.0;
                pose.pitch = 0.0;
                model.set_pose(app, pose);
            }
            Self::Select => model.toggle_selection(app),
            Self::SelectAll => model.select_all(allowed),
            Self::ClearSelection => model.clear_selection(),
            Self::Link => model.group_selection(),
            Self::Unlink => model.ungroup_selection(),
            Self::Tile => model.arrange_selection(Arrangement::Tile, allowed),
            Self::Cascade => model.arrange_selection(Arrangement::Cascade, allowed),
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Component)]
pub(crate) enum Control {
    Launcher,
    App(AppId),
    Page(Page),
    Execute(Page, Command),
    Done,
}

impl Control {
    fn visible(self, desk: &KeyboardDesk) -> bool {
        match self {
            Self::Launcher => !desk.open,
            Self::Execute(page, _) => desk.open && page == desk.page,
            _ => desk.open,
        }
    }

    fn enabled(self, desk: &KeyboardDesk, model: &Desktop, allowed: WindowSet) -> bool {
        self.visible(desk)
            && match self {
                Self::Execute(_, cmd) => cmd.enabled(model, desk.app, allowed),
                Self::App(id) if id.is_auxiliary() => model.window(id).mode != Mode::Closed,
                _ => true,
            }
    }

    fn label(self, desk: &KeyboardDesk, model: &Desktop) -> String {
        match self {
            Self::Launcher => "F1  Keyboard desk".into(),
            Self::App(id) => {
                let selected = if model.selection().contains(id) {
                    ", selected"
                } else {
                    ""
                };
                let target = if desk.app == id { "> " } else { "" };
                format!(
                    "{target}{}\n{:?}{selected}",
                    model.title(id),
                    model.window(id).mode
                )
            }
            Self::Page(page) => format!(
                "{}{}",
                if desk.page == page { "> " } else { "" },
                page.label()
            ),
            Self::Execute(_, cmd) => cmd.label().into(),
            Self::Done => "Return to desktop (Esc)".into(),
        }
    }

    fn accessible_label(self, desk: &KeyboardDesk, model: &Desktop) -> String {
        match self {
            Self::Execute(_, cmd) => format!("{} — {}", cmd.label(), model.title(desk.app)),
            Self::App(id) => format!(
                "Choose {}, {:?}{}{}",
                model.title(id),
                model.window(id).mode,
                if desk.app == id {
                    ", current target"
                } else {
                    ""
                },
                if model.selection().contains(id) {
                    ", selected"
                } else {
                    ""
                }
            ),
            Self::Page(page) => format!(
                "{} commands{}",
                page.label(),
                if desk.page == page {
                    ", current page"
                } else {
                    ""
                }
            ),
            _ => self.label(desk, model),
        }
    }
}

#[derive(Resource)]
pub(crate) struct KeyboardDesk {
    open: bool,
    page: Page,
    app: AppId,
    cursor: Control,
    armed: Option<Control>,
    consumed: bool,
}

impl Default for KeyboardDesk {
    fn default() -> Self {
        Self {
            open: false,
            page: Page::Window,
            app: AppId::Notes,
            cursor: Control::Launcher,
            armed: None,
            consumed: false,
        }
    }
}

impl KeyboardDesk {
    pub fn open(&self) -> bool {
        self.open
    }
    pub fn blocks_scene(&self) -> bool {
        self.open || self.consumed || self.armed.is_some()
    }
    pub fn target(&self) -> AppId {
        self.app
    }
    pub fn page_name(&self) -> &'static str {
        self.page.label()
    }
    pub fn focused_label(&self, model: &Desktop) -> String {
        self.cursor.accessible_label(self, model)
    }

    fn enter(&mut self, model: &Desktop) {
        self.open = true;
        self.app = model.focused().unwrap_or(self.app);
        self.cursor = Control::App(self.app);
        self.armed = None;
    }

    fn leave(&mut self) {
        self.open = false;
        self.cursor = Control::Launcher;
        self.armed = None;
        self.consumed = true;
    }

    fn available(&self, model: &Desktop, allowed: WindowSet) -> Vec<Control> {
        if !self.open {
            return vec![Control::Launcher];
        }
        AppId::ALL
            .into_iter()
            .map(Control::App)
            .chain(Page::ALL.into_iter().map(Control::Page))
            .chain(
                self.page
                    .actions()
                    .iter()
                    .copied()
                    .map(|cmd| Control::Execute(self.page, cmd)),
            )
            .chain([Control::Done])
            .filter(|control| control.enabled(self, model, allowed))
            .collect()
    }

    fn navigate(&mut self, model: &Desktop, allowed: WindowSet, backward: bool) {
        let controls = self.available(model, allowed);
        let current = controls.iter().position(|control| *control == self.cursor);
        let index = match current {
            Some(i) if backward => (i + controls.len() - 1) % controls.len(),
            Some(i) => (i + 1) % controls.len(),
            None if backward => controls.len() - 1,
            None => 0,
        };
        self.cursor = controls[index];
    }

    fn activate(&mut self, control: Control, model: &mut Desktop, allowed: WindowSet) {
        if !control.enabled(self, model, allowed) {
            return;
        }
        self.cursor = control;
        match control {
            Control::Launcher => self.enter(model),
            Control::App(app) => self.app = app,
            Control::Page(page) => self.page = page,
            Control::Execute(_, cmd) => {
                cmd.apply(model, self.app, allowed);
            }
            Control::Done => self.leave(),
        }
    }
}

#[derive(Component)]
pub(crate) struct DeskRoot;
#[derive(Component)]
pub(crate) struct ButtonLabel(Control);
#[derive(Component)]
pub(crate) struct DeskStatus;

fn accessible(role: Role, label: impl Into<String>) -> AccessibilityNode {
    let mut node = AccessNode::new(role);
    let label: String = label.into();
    node.set_label(label);
    AccessibilityNode::from(node)
}

fn button(
    commands: &mut Commands,
    parent: Option<Entity>,
    control: Control,
    label: String,
    style: Node,
) {
    let mut semantic = accessible(Role::Button, label.clone());
    semantic.add_action(AccessAction::Click);
    semantic.add_action(AccessAction::Focus);
    if control != Control::Launcher {
        semantic.set_hidden();
    } else {
        semantic.set_keyboard_shortcut("F1");
    }
    let mut button = commands.spawn((
        control,
        style,
        semantic,
        UiInteraction::None,
        FocusPolicy::Block,
        BackgroundColor(Color::srgb(0.12, 0.17, 0.23)),
        BorderColor::all(Color::srgb(0.40, 0.48, 0.56)),
    ));
    if let Some(parent) = parent {
        button.insert(ChildOf(parent));
    } else {
        button.insert(GlobalZIndex(90));
    }
    let entity = button.id();
    commands.spawn((
        ButtonLabel(control),
        Text::new(label),
        TextFont::from_font_size(16.0),
        TextColor(Color::WHITE),
        ChildOf(entity),
    ));
}

fn row(commands: &mut Commands, parent: Entity, name: &str) -> Entity {
    commands
        .spawn((
            accessible(Role::Group, name),
            Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(6.0),
                row_gap: Val::Px(6.0),
                ..default()
            },
            ChildOf(parent),
        ))
        .id()
}

fn button_style(width: f32) -> Node {
    Node {
        width: Val::Percent(width),
        min_height: Val::Px(38.0),
        padding: UiRect::all(Val::Px(7.0)),
        border: UiRect::all(Val::Px(2.0)),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        ..default()
    }
}

pub(crate) fn setup(mut commands: Commands, model: Res<Model>, desk: Res<KeyboardDesk>) {
    button(
        &mut commands,
        None,
        Control::Launcher,
        Control::Launcher.label(&desk, &model.0),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(8.0),
            right: Val::Px(8.0),
            padding: UiRect::all(Val::Px(8.0)),
            border: UiRect::all(Val::Px(2.0)),
            ..default()
        },
    );
    let mut semantic = accessible(Role::Dialog, "Wyndlet keyboard desk");
    semantic.set_modal();
    semantic.set_description("Tab or arrow keys navigate, Enter or Space activates, Escape or F1 returns to the desktop.");
    semantic.set_hidden();
    let root = commands
        .spawn((
            DeskRoot,
            semantic,
            GlobalZIndex(100),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                top: Val::Px(8.0),
                right: Val::Px(8.0),
                width: Val::Percent(97.0),
                max_width: Val::Px(760.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                padding: UiRect::all(Val::Px(12.0)),
                border: UiRect::all(Val::Px(2.0)),
                ..default()
            },
            BackgroundColor(Color::srgb(0.035, 0.055, 0.085)),
            BorderColor::all(Color::srgb(0.76, 0.84, 0.93)),
            FocusPolicy::Block,
        ))
        .id();
    commands.spawn((
        Text::new("Keyboard desk"),
        TextFont::from_font_size(25.0),
        TextColor(Color::WHITE),
        ChildOf(root),
    ));
    commands.spawn((
        Text::new("Tab / arrows: navigate    Enter / Space: activate    Esc / F1: return"),
        TextFont::from_font_size(14.0),
        TextColor(Color::srgb(0.85, 0.91, 0.98)),
        ChildOf(root),
    ));
    commands.spawn((
        DeskStatus,
        accessible(Role::Label, "Current window status"),
        Text::new("Choose an application"),
        TextFont::from_font_size(16.0),
        TextColor(Color::WHITE),
        ChildOf(root),
    ));
    let apps = row(&mut commands, root, "Application targets");
    for app in AppId::ALL {
        let control = Control::App(app);
        button(
            &mut commands,
            Some(apps),
            control,
            control.label(&desk, &model.0),
            button_style(24.0),
        );
    }
    let pages = row(&mut commands, root, "Command categories");
    for page in Page::ALL {
        let control = Control::Page(page);
        button(
            &mut commands,
            Some(pages),
            control,
            control.label(&desk, &model.0),
            button_style(32.0),
        );
    }
    let actions = row(&mut commands, root, "Available commands");
    for page in Page::ALL {
        for &cmd in page.actions() {
            let control = Control::Execute(page, cmd);
            button(
                &mut commands,
                Some(actions),
                control,
                control.label(&desk, &model.0),
                button_style(24.0),
            );
        }
    }
    button(
        &mut commands,
        Some(root),
        Control::Done,
        Control::Done.label(&desk, &model.0),
        button_style(100.0),
    );
}

fn ready(model: &Desktop, presentation: &Presentation) -> WindowSet {
    WindowSet::from_filter(|id| model.presented(id) && presentation.window(id).interactive())
}

/// Consume shortcuts before the native scene interaction system. Explicit
/// commands never take over an active mouse grab, and modal input cannot leak
/// into the scene on the frame that closes the desk.
pub(crate) fn controls(
    mut desk: ResMut<KeyboardDesk>,
    capture: Res<crate::app_input::Capture>,
    mut model: ResMut<Model>,
    presentation: Res<Presentation>,
    interaction: Res<Interaction>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Query<&Window, With<PrimaryWindow>>,
    buttons: Query<(Entity, &Control, &UiInteraction)>,
    mut actions: MessageReader<ActionRequest>,
) {
    desk.consumed = false;
    let allowed = ready(&model.0, &presentation);
    let focused = window.single().is_ok_and(|window| window.focused);
    let busy = interaction.grab.is_some()
        || interaction.press.held().is_some()
        || interaction.surface_press.is_some();
    if !focused || busy || capture.blocks_shortcuts() {
        desk.armed = None;
        actions.read().for_each(drop);
        return;
    }
    // OS accessibility requests are addressed to the real, current entity.
    // No action from a hidden page, disabled row or stale entity is accepted.
    for request in actions.read() {
        if request.0.target_tree != TreeId::ROOT {
            continue;
        }
        let Some((_, &control, _)) = buttons
            .iter()
            .find(|(entity, _, _)| entity.to_bits() == request.0.target_node.0)
        else {
            continue;
        };
        if !control.enabled(&desk, &model.0, allowed) {
            continue;
        }
        match request.0.action {
            AccessAction::Click => {
                desk.activate(control, &mut model.0, allowed);
                desk.consumed = true;
            }
            AccessAction::Focus => {
                desk.cursor = control;
                desk.consumed = true;
            }
            _ => {}
        }
    }
    if desk.consumed {
        return;
    }
    if keys.just_pressed(KeyCode::F1) {
        if desk.open {
            desk.leave();
        } else {
            desk.enter(&model.0);
        }
        desk.consumed = true;
        return;
    }
    if desk.open && keys.just_pressed(KeyCode::Escape) {
        desk.leave();
        return;
    }
    let over = buttons.iter().find_map(|(_, &control, state)| {
        (control.enabled(&desk, &model.0, allowed) && *state != UiInteraction::None)
            .then_some(control)
    });
    if mouse.just_pressed(MouseButton::Left)
        && let Some(control) = over
    {
        desk.armed = Some(control);
        desk.cursor = control;
        desk.consumed = true;
    }
    if mouse.just_released(MouseButton::Left)
        && let Some(armed) = desk.armed.take()
    {
        desk.consumed = true;
        if over == Some(armed) {
            desk.activate(armed, &mut model.0, allowed);
        }
    } else if !mouse.pressed(MouseButton::Left) {
        desk.armed = None;
    }
    if desk.consumed {
        return;
    }
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    if desk.open {
        let previous = keys.just_pressed(KeyCode::ArrowUp)
            || keys.just_pressed(KeyCode::ArrowLeft)
            || (shift && keys.just_pressed(KeyCode::Tab));
        let next = keys.just_pressed(KeyCode::ArrowDown)
            || keys.just_pressed(KeyCode::ArrowRight)
            || (!shift && keys.just_pressed(KeyCode::Tab));
        if previous || next {
            desk.navigate(&model.0, allowed, previous);
        }
        if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::Space) {
            let control = desk.cursor;
            desk.activate(control, &mut model.0, allowed);
        }
        return;
    }
    // In the 3D view, the same commands are available without opening the desk.
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    if !alt {
        return;
    }
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let direction = [
        (KeyCode::ArrowLeft, -1, 0),
        (KeyCode::ArrowRight, 1, 0),
        (KeyCode::ArrowUp, 0, 1),
        (KeyCode::ArrowDown, 0, -1),
    ]
    .into_iter()
    .find_map(|(key, x, y)| keys.just_pressed(key).then_some((x, y)));
    if let Some((x, y)) = direction {
        desk.consumed = true;
        if let Some(app) = model.0.focused() {
            let cmd = if ctrl {
                Command::Rotate(x, y)
            } else if shift {
                Command::Resize(x, y)
            } else {
                Command::Move(x, y)
            };
            cmd.apply(&mut model.0, app, allowed);
        }
    } else if keys.just_pressed(KeyCode::Home) {
        desk.consumed = true;
        if let Some(app) = model.0.focused() {
            Command::Level.apply(&mut model.0, app, allowed);
        }
    }
}

pub(crate) fn sync(
    mut desk: ResMut<KeyboardDesk>,
    model: Res<Model>,
    presentation: Res<Presentation>,
    mut focus: ResMut<InputFocus>,
    mut root: Query<(&mut Node, &mut AccessibilityNode), With<DeskRoot>>,
    mut buttons: Query<
        (
            Entity,
            &Control,
            &mut Node,
            &mut BackgroundColor,
            &mut BorderColor,
            &mut AccessibilityNode,
        ),
        Without<DeskRoot>,
    >,
    mut labels: Query<(&ButtonLabel, &mut Text, &mut TextColor), Without<DeskStatus>>,
    mut status: Query<
        (&mut Text, &mut AccessibilityNode),
        (
            With<DeskStatus>,
            Without<ButtonLabel>,
            Without<DeskRoot>,
            Without<Control>,
        ),
    >,
    mut was_open: Local<Option<bool>>,
    mut launcher: Local<Option<Entity>>,
) {
    // Hidden panels need no text/layout/semantic churn during ordinary 3D drags.
    if !desk.open && *was_open == Some(false) {
        if let Some(entity) = *launcher
            && focus.get() != Some(entity)
        {
            focus.set(entity, FocusCause::Navigated);
        }
        return;
    }
    *was_open = Some(desk.open);
    if desk.app.is_auxiliary() && model.0.window(desk.app).mode == Mode::Closed {
        desk.app = model.0.focused().unwrap_or(AppId::Terminal);
        desk.cursor = Control::App(desk.app);
        desk.armed = None;
    }
    let allowed = ready(&model.0, &presentation);
    let available = desk.available(&model.0, allowed);
    if !available.contains(&desk.cursor) {
        desk.cursor = available[0];
    }
    if let Ok((mut node, mut semantic)) = root.single_mut() {
        let display = if desk.open {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if semantic.is_hidden() == desk.open {
            if desk.open {
                semantic.clear_hidden();
            } else {
                semantic.set_hidden();
            }
        }
    }
    let mut focus_entity = None;
    for (entity, &control, mut node, mut background, mut border, mut semantic) in &mut buttons {
        let visible = control.visible(&desk)
            && !matches!(control, Control::App(id) if id.is_auxiliary() && model.0.window(id).mode == Mode::Closed);
        let enabled = control.enabled(&desk, &model.0, allowed);
        let active = control == desk.cursor && desk.open;
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if semantic.is_hidden() == visible {
            if visible {
                semantic.clear_hidden();
            } else {
                semantic.set_hidden();
            }
        }
        if semantic.is_disabled() == enabled {
            if enabled {
                semantic.clear_disabled();
            } else {
                semantic.set_disabled();
            }
        }
        let label = control.accessible_label(&desk, &model.0);
        if semantic.label() != Some(label.as_str()) {
            semantic.set_label(label);
        }
        let bg = if active {
            Color::srgb(0.17, 0.36, 0.50)
        } else if enabled {
            Color::srgb(0.12, 0.17, 0.23)
        } else {
            Color::srgb(0.08, 0.10, 0.13)
        };
        let line = if active {
            Color::srgb(1.0, 0.84, 0.34)
        } else {
            Color::srgb(0.40, 0.48, 0.56)
        };
        if background.0 != bg {
            background.0 = bg;
        }
        if border.top != line {
            border.set_all(line);
        }
        if control == Control::Launcher {
            *launcher = Some(entity);
        }
        if control == desk.cursor {
            focus_entity = Some(entity);
        }
    }
    if let Some(entity) = focus_entity
        && focus.get() != Some(entity)
    {
        focus.set(entity, FocusCause::Navigated);
    }
    for (label, mut text, mut color) in &mut labels {
        let value = label.0.label(&desk, &model.0);
        if text.0 != value {
            text.0 = value;
        }
        let target = if label.0.enabled(&desk, &model.0, allowed) {
            Color::WHITE
        } else {
            Color::srgb(0.64, 0.69, 0.75)
        };
        if color.0 != target {
            color.0 = target;
        }
    }
    if let Ok((mut text, mut semantic)) = status.single_mut() {
        let pose = model.0.window(desk.app).pose;
        let value = format!(
            "Target: {} | {:?} | Size {:.0}% × {:.0}% | {} selected",
            model.0.title(desk.app),
            model.0.window(desk.app).mode,
            pose.width_scale * 100.0,
            pose.height_scale * 100.0,
            model.0.selection().len()
        );
        if semantic.value() != Some(value.as_str()) {
            semantic.set_value(value.clone());
        }
        if text.0 != value {
            text.0 = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn all() -> WindowSet {
        WindowSet::from_filter(|_| true)
    }

    #[test]
    fn semantic_node_exposes_a_real_button_label_and_actions() {
        let mut node = accessible(Role::Button, "Show Terminal");
        node.add_action(AccessAction::Click);
        node.add_action(AccessAction::Focus);
        assert_eq!(node.role(), Role::Button);
        assert_eq!(node.label(), Some("Show Terminal"));
        assert!(node.supports_action(AccessAction::Click));
        node.set_hidden();
        assert!(node.is_hidden());
    }

    #[test]
    fn navigation_is_reversible_and_wraps() {
        let model = Desktop::default();
        let mut desk = KeyboardDesk::default();
        desk.enter(&model);
        desk.cursor = Control::App(AppId::Terminal);
        desk.navigate(&model, all(), true);
        assert_eq!(desk.cursor, Control::Done);
        desk.navigate(&model, all(), false);
        assert_eq!(desk.cursor, Control::App(AppId::Terminal));
    }

    #[test]
    fn hidden_pages_and_unavailable_commands_cannot_activate() {
        let mut model = Desktop::default();
        let mut desk = KeyboardDesk::default();
        desk.enter(&model);
        let before = model.window(desk.app).pose;
        desk.activate(
            Control::Execute(Page::Geometry, Command::Move(1, 0)),
            &mut model,
            all(),
        );
        assert_eq!(model.window(desk.app).pose, before);
        model.dispatch(desk.app, Action::Minimise);
        assert!(!Command::Resize(1, 0).apply(&mut model, desk.app, all()));
        assert!(Command::Show.apply(&mut model, desk.app, all()));
        assert_eq!(model.window(desk.app).mode, Mode::Normal);
    }

    #[test]
    fn keyboard_geometry_preserves_model_limits_and_restore_pose() {
        let mut model = Desktop::default();
        let app = AppId::Notes;
        for _ in 0..100 {
            Command::Resize(1, 0).apply(&mut model, app, all());
        }
        assert_eq!(model.window(app).pose.width_scale, wyndlet_core::MAX_SCALE);
        let before = model.window(app).pose;
        Command::Move(-1, 0).apply(&mut model, app, all());
        assert!(model.window(app).pose.x < before.x);
        let resized = model.window(app).pose;
        Command::Maximise.apply(&mut model, app, all());
        Command::Maximise.apply(&mut model, app, all());
        assert_eq!(model.window(app).pose, resized);
    }

    #[test]
    fn closing_the_desk_blocks_scene_for_the_current_update() {
        let mut desk = KeyboardDesk::default();
        desk.enter(&Desktop::default());
        assert!(desk.blocks_scene());
        desk.leave();
        assert!(!desk.open());
        assert!(desk.blocks_scene());
        desk.consumed = false;
        assert!(!desk.blocks_scene());
    }
}
