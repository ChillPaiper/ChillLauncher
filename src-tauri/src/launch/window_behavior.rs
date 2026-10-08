use std::sync::Mutex;
use tauri::Manager;

#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowBehavior {
    #[default]
    HideRestore,
    HideExit,
    Keep,
}

#[derive(Debug, PartialEq)]
enum ExitAction {
    None,
    Restore,
    Exit,
}

#[derive(Default)]
struct Sessions {
    active: usize,
    hidden: bool,
    restore: bool,
    failed: bool,
}

impl Sessions {
    fn started(&mut self, behavior: WindowBehavior, hidden: bool) -> usize {
        self.active += 1;
        self.hidden |= hidden;
        self.restore |= matches!(behavior, WindowBehavior::HideRestore);
        self.active
    }

    fn finished(&mut self, success: bool) -> (usize, ExitAction) {
        self.active = self.active.saturating_sub(1);
        self.failed |= !success;
        if self.active > 0 {
            return (self.active, ExitAction::None);
        }
        let action = if !self.hidden {
            ExitAction::None
        } else if self.restore || self.failed {
            ExitAction::Restore
        } else {
            ExitAction::Exit
        };
        *self = Self::default();
        (0, action)
    }
}

static SESSIONS: Mutex<Sessions> = Mutex::new(Sessions {
    active: 0,
    hidden: false,
    restore: false,
    failed: false,
});

pub fn running_count() -> usize {
    SESSIONS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .active
}

// Called only after Java has spawned successfully. Keep the process alive so
// logs, multiplayer rooms and completion monitoring continue while hidden.
pub fn started(app: &tauri::AppHandle, behavior: WindowBehavior) -> usize {
    SESSIONS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .started(behavior, false);
    let hidden = !matches!(behavior, WindowBehavior::Keep)
        && app
            .get_webview_window("main")
            .is_some_and(|window| window.hide().is_ok());
    let mut sessions = SESSIONS.lock().unwrap_or_else(|error| error.into_inner());
    sessions.hidden |= hidden;
    sessions.active
}

pub fn finished(app: &tauri::AppHandle, success: bool) -> usize {
    let (remaining, action) = SESSIONS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .finished(success);
    match action {
        ExitAction::Restore => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }
        ExitAction::Exit => {
            // A new session may have started while the exit was being handled.
            if running_count() == 0 {
                app.exit(0);
            }
        }
        ExitAction::None => {}
    }
    remaining
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_restores_only_after_last_game() {
        let mut sessions = Sessions::default();
        assert_eq!(sessions.started(WindowBehavior::HideRestore, true), 1);
        assert_eq!(sessions.started(WindowBehavior::HideRestore, true), 2);
        assert_eq!(sessions.finished(true), (1, ExitAction::None));
        assert_eq!(sessions.finished(true), (0, ExitAction::Restore));
        assert_eq!(sessions.active, 0);
    }

    #[test]
    fn hidden_exit_still_restores_on_crash_in_any_session() {
        let mut sessions = Sessions::default();
        sessions.started(WindowBehavior::HideExit, true);
        assert_eq!(sessions.finished(true), (0, ExitAction::Exit));
        sessions.started(WindowBehavior::HideExit, true);
        sessions.started(WindowBehavior::HideExit, true);
        assert_eq!(sessions.finished(false), (1, ExitAction::None));
        assert_eq!(sessions.finished(true), (0, ExitAction::Restore));
    }

    #[test]
    fn keep_and_failed_hiding_never_exit_or_restore() {
        let mut sessions = Sessions::default();
        sessions.started(WindowBehavior::Keep, false);
        assert_eq!(sessions.finished(false), (0, ExitAction::None));
        sessions.started(WindowBehavior::HideExit, false);
        assert_eq!(sessions.finished(true), (0, ExitAction::None));
    }

    #[test]
    fn policies_do_not_leak_between_games_and_restore_wins() {
        let mut sessions = Sessions::default();
        sessions.started(WindowBehavior::HideExit, true);
        sessions.started(WindowBehavior::HideRestore, true);
        sessions.finished(false);
        assert_eq!(sessions.finished(true), (0, ExitAction::Restore));
        sessions.started(WindowBehavior::HideExit, true);
        assert_eq!(sessions.finished(true), (0, ExitAction::Exit));
    }
}
