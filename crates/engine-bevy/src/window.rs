//! Shows a run in a window, as fast as the clock says, to somebody who plays it with the keyboard.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    env, mem,
    rc::Rc,
    time::Duration,
};

use bevy::{
    a11y::AccessibilityPlugin,
    app::TerminalCtrlCHandlerPlugin,
    input::InputPlugin,
    prelude::{AppExit, ButtonInput, KeyCode, Real, Time, Update, Vec3, Window, World},
    reflect::{
        FromReflect, TypeInfo, Typed,
        enums::{DynamicEnum, DynamicVariant, VariantInfo},
    },
    window::{WindowPlugin, WindowResolution},
    winit::WinitPlugin,
};
use engine_core::{RenderError, WorldState};
use engine_protocol::{ComponentValue, Event};

use crate::{
    components::vector,
    speakers::Speakers,
    stage::{Failure, Stage, failed},
};

const STEP: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// After a hitch, such as a window being dragged, the game goes on where it was instead of jumping
/// ahead by more than this many steps.
const MOST_STEPS: usize = 4;

/// Where the camera is, seen from what it follows.
const CAMERA: Vec3 = Vec3::new(0.0, 4.0, 14.0);

#[derive(Debug, thiserror::Error)]
pub enum WindowError {
    #[error("there is no display to open a window on")]
    NoDisplay,
    #[error("a window needs a GPU: {0}")]
    NoGpu(String),
    #[error(transparent)]
    Render(RenderError),
}

impl From<RenderError> for WindowError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::NoGpu(reason) => Self::NoGpu(reason),
            error => Self::Render(error),
        }
    }
}

/// Which action each key holds.
pub struct Keys(BTreeMap<KeyCode, String>);

impl Default for Keys {
    fn default() -> Self {
        let keys = [
            (KeyCode::ArrowLeft, "MoveLeft"),
            (KeyCode::ArrowRight, "MoveRight"),
            (KeyCode::ArrowUp, "MoveForward"),
            (KeyCode::ArrowDown, "MoveBack"),
            (KeyCode::KeyA, "MoveLeft"),
            (KeyCode::KeyD, "MoveRight"),
            (KeyCode::KeyW, "MoveForward"),
            (KeyCode::KeyS, "MoveBack"),
            (KeyCode::Space, "Jump"),
        ];
        Self(keys.map(|(key, action)| (key, action.to_owned())).into())
    }
}

impl Keys {
    /// Gives a key another action. Keys have the names of `KeyboardEvent.code` in browsers, and letters
    /// and digits stand for themselves. Returns false if there is no such key.
    pub fn bind(&mut self, key: &str, action: &str) -> bool {
        let name = match key.as_bytes() {
            [b'a'..=b'z' | b'A'..=b'Z'] => format!("Key{}", key.to_ascii_uppercase()),
            [b'0'..=b'9'] => format!("Digit{key}"),
            // The only names that bevy changed.
            b"MetaLeft" | b"MetaRight" => key.replace("Meta", "Super"),
            _ => key.to_owned(),
        };
        let TypeInfo::Enum(all) = KeyCode::type_info() else {
            return false;
        };
        if !matches!(all.variant(&name), Some(VariantInfo::Unit(_))) {
            return false;
        }
        let key = KeyCode::from_reflect(&DynamicEnum::new(name, DynamicVariant::Unit));
        key.map(|key| self.0.insert(key, action.to_owned()))
            .is_some()
    }
}

/// Turns the keys that are down, and the time that passes, into steps of the game.
struct Pace {
    keys: Keys,
    /// The actions of the keys pressed since the last step. The next one holds them even if the keys are
    /// up again by then.
    pending: BTreeSet<String>,
    behind: Duration,
}

impl Pace {
    fn new(keys: Keys) -> Self {
        Self {
            keys,
            pending: BTreeSet::new(),
            behind: Duration::ZERO,
        }
    }

    /// Returns the actions that are held in each step that is due after `passed`.
    fn steps(&mut self, keys: &ButtonInput<KeyCode>, passed: Duration) -> Vec<BTreeSet<String>> {
        let actions = |is_down: &dyn Fn(KeyCode) -> bool| -> BTreeSet<String> {
            let down = self.keys.0.iter().filter(|(key, _)| is_down(**key));
            down.map(|(_, action)| action.clone()).collect()
        };
        let down = actions(&|key| keys.pressed(key));
        self.pending.extend(actions(&|key| keys.just_pressed(key)));

        self.behind += passed;
        let mut steps = Vec::new();
        while self.behind >= STEP && steps.len() < MOST_STEPS {
            self.behind -= STEP;
            let mut held = mem::take(&mut self.pending);
            held.extend(down.iter().cloned());
            steps.push(held);
        }
        self.behind = self.behind.min(STEP);
        steps
    }
}

/// What the systems of the window need. The run is often tied to this thread, like a Lua VM.
struct Show<F> {
    play: F,
    pace: Pace,
    world: WorldState,
    /// What the camera looks at.
    center: Vec3,
    stage: Stage,
    speakers: Speakers,
    /// Why the window closed by itself.
    error: Rc<RefCell<Option<RenderError>>>,
}

/// Opens a window with the world `world` and calls `play` 60 times per second with the actions that
/// are held. It answers with the new world and what happened, or with nothing when the run is over.
/// Returns when it is, or when somebody closes the window. Has to run on the main thread.
pub fn show<F>(title: &str, keys: Keys, world: WorldState, play: F) -> Result<(), WindowError>
where
    F: FnMut(&BTreeSet<&str>) -> Option<(WorldState, Vec<Event>)> + 'static,
{
    // winit would panic.
    if cfg!(target_os = "linux") && env::var_os("DISPLAY").is_none_or(|it| it.is_empty()) {
        return Err(WindowError::NoDisplay);
    }
    let window = WindowPlugin {
        primary_window: Some(Window {
            title: title.to_owned(),
            resolution: WindowResolution::new(1280, 720),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (mut app, stage) = Stage::new((
        window,
        AccessibilityPlugin,
        InputPlugin,
        WinitPlugin::default(),
        // Without it Ctrl+C would end the process before anybody can tell what was played.
        TerminalCtrlCHandlerPlugin,
    ))?;
    let error = Rc::default();
    app.insert_non_send(Show {
        play,
        pace: Pace::new(keys),
        world,
        center: Vec3::ZERO,
        stage,
        speakers: Speakers::new(),
        error: Rc::clone(&error),
    });
    app.add_systems(Update, update::<F>);
    app.run();
    error.take().map_or(Ok(()), |error| Err(error.into()))
}

fn update<F>(world: &mut World)
where
    F: FnMut(&BTreeSet<&str>) -> Option<(WorldState, Vec<Event>)> + 'static,
{
    let Some(mut show) = world.remove_non_send::<Show<F>>() else {
        return;
    };
    let goes_on = show.update(world).unwrap_or_else(|error| {
        show.error.replace(Some(error));
        false
    });
    if goes_on {
        world.insert_non_send(show);
    } else {
        world.write_message(AppExit::Success);
    }
}

impl<F> Show<F>
where
    F: FnMut(&BTreeSet<&str>) -> Option<(WorldState, Vec<Event>)>,
{
    /// Returns false when the run is over.
    fn update(&mut self, world: &mut World) -> Result<bool, RenderError> {
        if let Some(Failure(reason)) = world.get_resource() {
            return Err(failed(reason));
        }
        let keys = world.resource::<ButtonInput<KeyCode>>();
        let passed = world.resource::<Time<Real>>().delta();
        for held in self.pace.steps(keys, passed) {
            let held = held.iter().map(String::as_str).collect();
            let Some((state, events)) = (self.play)(&held) else {
                return Ok(false);
            };
            self.world = state;
            for event in &events {
                if let Event::Sound(path) = event {
                    self.speakers.play(path)?;
                }
            }
        }
        self.stage.load(world, &self.world)?;
        self.stage.is_loaded(world)?;
        self.stage.furnish(world, &self.world);
        self.follow();
        let from = self.center + CAMERA;
        self.stage.aim(world, from, self.center, None);
        Ok(true)
    }

    /// Centers the first entity that the keys move.
    fn follow(&mut self) {
        let mut entities = self.world.entities.values();
        let place = entities
            .find(|it| it.contains_key("Controller"))
            .and_then(|it| it.get("Transform")?.get("pos"));
        if let Some(&ComponentValue::Vec3(pos)) = place {
            self.center = vector(pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(pace: &mut Pace, keys: &ButtonInput<KeyCode>, passed: Duration) -> Vec<Vec<String>> {
        let steps = pace.steps(keys, passed).into_iter();
        steps.map(|held| held.into_iter().collect()).collect()
    }

    #[test]
    fn a_short_tap_is_held_for_exactly_one_step() {
        let mut pace = Pace::new(Keys::default());
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::Space);
        keys.release(KeyCode::Space);
        assert!(steps(&mut pace, &keys, STEP / 2).is_empty());
        keys.clear();
        let none: Vec<String> = Vec::new();
        assert_eq!(
            steps(&mut pace, &keys, STEP * 2),
            [vec!["Jump".to_owned()], none]
        );
        assert_eq!(steps(&mut pace, &keys, STEP), [[""; 0]]);
    }

    #[test]
    fn a_step_after_the_release_does_not_hold_the_action() {
        let mut pace = Pace::new(Keys::default());
        let mut keys = ButtonInput::default();
        // With a step in the call that sees the release, and without one.
        for passed in [STEP, STEP / 2] {
            keys.press(KeyCode::Space);
            assert_eq!(steps(&mut pace, &keys, STEP * 2), [["Jump"]; 2]);
            keys.clear();
            keys.release(KeyCode::Space);
            let on_release = steps(&mut pace, &keys, passed);
            keys.clear();
            let later = steps(&mut pace, &keys, STEP * 2 - passed);
            assert_eq!([on_release, later].concat(), [[""; 0]; 2]);
        }
    }

    #[test]
    fn a_press_that_no_step_saw_is_held_in_the_next_one() {
        for time_after_release in [Duration::ZERO, STEP / 2] {
            let mut pace = Pace::new(Keys::default());
            let mut keys = ButtonInput::default();
            keys.press(KeyCode::Space);
            assert!(steps(&mut pace, &keys, STEP / 2).is_empty());
            keys.clear();
            assert!(steps(&mut pace, &keys, Duration::ZERO).is_empty());
            keys.release(KeyCode::Space);
            let on_release = steps(&mut pace, &keys, STEP / 2 - time_after_release);
            keys.clear();
            let later = steps(&mut pace, &keys, time_after_release);
            assert_eq!([on_release, later].concat(), [["Jump"]]);
            assert_eq!(steps(&mut pace, &keys, STEP), [[""; 0]]);
        }
    }

    #[test]
    fn an_action_is_held_while_any_of_its_keys_is() {
        let mut pace = Pace::new(Keys::default());
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyA);
        keys.press(KeyCode::ArrowLeft);
        assert_eq!(steps(&mut pace, &keys, STEP), [["MoveLeft"]]);
        keys.clear();
        keys.release(KeyCode::KeyA);
        assert_eq!(steps(&mut pace, &keys, STEP), [["MoveLeft"]]);
        assert_eq!(steps(&mut pace, &keys, STEP), [["MoveLeft"]]);
        keys.release(KeyCode::ArrowLeft);
        assert_eq!(steps(&mut pace, &keys, STEP), [[""; 0]]);
    }

    #[test]
    fn a_hitch_does_not_make_the_game_jump_ahead() {
        let mut pace = Pace::new(Keys::default());
        let keys = ButtonInput::default();
        assert_eq!(steps(&mut pace, &keys, STEP * 600).len(), MOST_STEPS);
        assert_eq!(steps(&mut pace, &keys, STEP).len(), 2);
        assert_eq!(steps(&mut pace, &keys, STEP).len(), 1);
    }

    #[test]
    fn keys_have_the_names_that_browsers_use() {
        let mut keys = Keys::default();
        for name in ["f", "F", "7", "Enter", "ShiftLeft", "MetaLeft", "MetaRight"] {
            assert!(keys.bind(name, "Fire"), "{name}");
        }
        for name in ["", "é", "Fn+F", "Unidentified"] {
            assert!(!keys.bind(name, "Fire"), "{name}");
        }
        assert_eq!(keys.0[&KeyCode::SuperLeft], "Fire");
    }
}
