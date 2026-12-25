//! The session count of a SoundLink Color II on the device page: the
//! sessions it has left before it switches itself off, the reset that
//! starts its count from zero, and the button that connects anyway
//! when the window refused the last session (see
//! [`crate::services::sessions`]).

use std::time::Duration;

use adw::prelude::*;
use audiovek::session_count::{sessions_left, OpenChannels, PLACES, RESET_MAX_SESSIONS};
use gtk::{glib, Button, Image};

use crate::app::model::{AppModel, AppMsg};
use crate::app::widgets::SenderExt;
use crate::services::sessions::{self, NoFolder, ResetFailure, ResetState, SessionCount};
use crate::t;

/// The "Session count" group of the connected device, or `None`
/// unless it is a SoundLink Color II. When its count is unknown, the
/// group holds only the legend and the reset, or why there is no reset.
pub fn group(model: &AppModel, sender: &flume::Sender<AppMsg>) -> Option<adw::PreferencesGroup> {
    let snapshot = model.snapshot.as_ref()?;
    let count = snapshot.sessions?;
    let group = adw::PreferencesGroup::new();
    group.set_title(&t!("sessions-title"));
    group.set_description(Some(&t!("sessions-legend")));
    if let Some(row) = count_row(count) {
        group.add(&row);
    }
    group.add(&reset_row(model, count, &snapshot.name, sender));
    Some(group)
}

/// "At most N sessions left", or `None` when the count is unknown.
fn count_row(count: SessionCount) -> Option<adw::ActionRow> {
    let used = count.used?;
    let left = count.left()?;
    let row = adw::ActionRow::new();
    if left == 0 {
        row.set_title(&t!("sessions-none-left"));
        row.add_prefix(&Image::from_icon_name("dialog-warning-symbolic"));
    } else {
        row.set_title(&t!("sessions-left", left = left));
        row.add_prefix(&Image::from_icon_name("system-shutdown-symbolic"));
    }
    // Past the limit when the window took the last session anyway.
    row.set_subtitle(&t!(
        "sessions-places",
        used = used.min(PLACES),
        places = PLACES,
        open = count.open_places
    ));
    Some(row)
}

/// The reset, or why there is none.
fn reset_row(
    model: &AppModel,
    count: SessionCount,
    name: &str,
    sender: &flume::Sender<AppMsg>,
) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(&t!("sessions-reset-title"));
    row.add_prefix(&Image::from_icon_name("view-refresh-symbolic"));
    if let Some(reason) = no_reset_text(count) {
        row.set_subtitle(&reason);
        return row;
    }
    row.set_subtitle(&t!("sessions-reset-subtitle"));
    let button = Button::with_label(&t!("sessions-reset-button"));
    button.set_valign(gtk::Align::Center);
    button.add_css_class("destructive-action");
    button.set_sensitive(!model.sessions_resetting);
    let name = name.to_owned();
    let sender = sender.clone();
    button.connect_clicked(move |b| open_reset_dialog(b, &name, &sender));
    row.add_suffix(&button);
    row
}

/// Why the page offers no reset, or `None` when it offers it: it does
/// for an unknown count too, while there is a folder to keep it in.
fn no_reset_text(count: SessionCount) -> Option<String> {
    count.no_folder.map(no_folder_text)
}

/// Why the count cannot start from zero here.
fn no_folder_text(reason: NoFolder) -> String {
    match reason {
        NoFolder::NotShared => t!("sessions-folder-not-shared"),
        NoFolder::ReadOnly => t!("sessions-folder-read-only"),
        NoFolder::Unnamed => t!("sessions-no-folder"),
    }
}

/// Ask before the reset switches the speaker off; then run it and show
/// how it goes.
fn open_reset_dialog(parent: &Button, name: &str, sender: &flume::Sender<AppMsg>) {
    let root = parent.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    let dialog = adw::AlertDialog::new(
        Some(&t!("sessions-reset-dialog-title")),
        Some(&t!(
            "sessions-reset-dialog-body",
            name = name,
            max = RESET_MAX_SESSIONS
        )),
    );
    dialog.add_response("cancel", &t!("dialog-cancel"));
    dialog.add_response("reset", &t!("sessions-reset-confirm"));
    dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    let sender = sender.clone();
    let window = root.clone();
    dialog.choose(root.as_ref(), None::<&gtk::gio::Cancellable>, move |r| {
        if r != "reset" {
            return;
        }
        tracing::info!(target: "sessions", "resetting the session count, as asked");
        let started = sessions::started();
        sender.send_app(AppMsg::ResetSessions);
        open_progress(window.as_ref(), started);
    });
}

/// How the reset goes, until it ends. The device thread is busy with
/// it until then, so the dialog stays open; "Stop" ends it at its next
/// pause. It shows nothing of a reset that started before `started`.
fn open_progress(root: Option<&gtk::Window>, started: u64) {
    let dialog = adw::AlertDialog::new(
        Some(&t!("sessions-progress-title")),
        Some(&running_text(0, false)),
    );
    dialog.set_can_close(false);
    let stop = Button::with_label(&t!("sessions-progress-stop"));
    stop.set_halign(gtk::Align::Center);
    // Until the window starts the reset: starting it clears a stop.
    stop.set_sensitive(false);
    let stopping = std::rc::Rc::new(std::cell::Cell::new(false));
    let asked = stopping.clone();
    stop.connect_clicked(move |b| {
        tracing::info!(target: "sessions", "stopping the reset, as asked");
        asked.set(true);
        sessions::stop();
        b.set_label(&t!("sessions-progress-stopping"));
        b.set_sensitive(false);
    });
    dialog.set_extra_child(Some(&stop));
    dialog.present(root);
    glib::timeout_add_local(Duration::from_millis(500), move || {
        if sessions::started() == started {
            // The window has not started it yet.
            return glib::ControlFlow::Continue;
        }
        match sessions::state() {
            Some(ResetState::Running { sessions, waiting }) => {
                if !stopping.get() {
                    stop.set_sensitive(true);
                }
                dialog.set_body(&running_text(sessions, waiting));
                glib::ControlFlow::Continue
            }
            Some(ResetState::Done(result)) => {
                dialog.set_body(&end_text(&result));
                stop.set_visible(false);
                dialog.set_can_close(true);
                dialog.add_response("close", &t!("sessions-progress-close"));
                dialog.set_default_response(Some("close"));
                dialog.set_close_response("close");
                glib::ControlFlow::Break
            }
            None => glib::ControlFlow::Continue,
        }
    });
}

/// The reset so far: the sessions that reached the speaker, and
/// whether the last opening did not.
fn running_text(sessions: u32, waiting: bool) -> String {
    match (sessions, waiting) {
        (0, false) => t!("sessions-progress-starting"),
        (_, false) => t!("sessions-progress-running", sessions = sessions),
        (_, true) => t!("sessions-progress-waiting", sessions = sessions),
    }
}

/// That a reset did not start, and why.
fn not_started_text(reason: &str) -> String {
    format!("{} {reason}", t!("sessions-failed-not-started"))
}

/// How the reset ended.
fn end_text(result: &Result<audiovek::session_count::ResetEnd, ResetFailure>) -> String {
    match result {
        Ok(end) => {
            let mut text = t!("sessions-end", left = end.left);
            if let Some(predicted) = end.predicted {
                text.push(' ');
                text.push_str(&t!("sessions-end-predicted", predicted = predicted));
            }
            text.push_str("\n\n");
            text.push_str(&if end.saved {
                t!(
                    "sessions-end-charge",
                    max = sessions_left(0, OpenChannels::default())
                )
            } else {
                t!("sessions-end-not-saved")
            });
            text
        }
        Err(failure) => {
            let mut text = match failure {
                ResetFailure::NotAnswering => t!("sessions-failed-not-answering"),
                ResetFailure::StillConnected => t!("sessions-failed-still-connected"),
                ResetFailure::DidNotSwitchOff => {
                    t!("sessions-failed-still-on", max = RESET_MAX_SESSIONS)
                }
                ResetFailure::Stopped => t!("sessions-failed-stopped"),
                // No session ran, so there is none that the count kept.
                ResetFailure::NoFolder(reason) => {
                    return not_started_text(&no_folder_text(*reason));
                }
                ResetFailure::NotWritable(error) => {
                    return not_started_text(&t!("sessions-not-writable", error = error.as_str()));
                }
                ResetFailure::Other(error) => t!("sessions-failed-other", error = error.as_str()),
            };
            text.push(' ');
            text.push_str(&t!("sessions-failed-count-kept"));
            text
        }
    }
}

/// The device card's button when the window refused to connect to the
/// SoundLink Color II at `address`: its next session switches it off.
/// It lets the next connection take that session, then connects.
pub fn connect_anyway_button(address: &str, sender: &flume::Sender<AppMsg>) -> Button {
    let button = Button::with_label(&t!("sessions-connect-anyway"));
    button.set_halign(gtk::Align::Start);
    button.add_css_class("destructive-action");
    button.set_tooltip_text(Some(&t!("sessions-connect-anyway-tooltip")));
    let address = address.to_owned();
    let sender = sender.clone();
    button.connect_clicked(move |b| {
        // Once: a second click would open one more session.
        b.set_sensitive(false);
        tracing::info!(target: "sessions", "connecting to {address} anyway, as asked");
        // In this order: both go to the device thread's queue.
        sender.send_app(AppMsg::AllowLastSession);
        sender.send_app(AppMsg::Connect(address.clone()));
    });
    button
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiovek::session_count::ResetEnd;

    #[test]
    fn the_reset_texts_follow_its_state() {
        assert_eq!(running_text(0, false), t!("sessions-progress-starting"));
        assert!(running_text(3, false).contains('3'));
        assert!(running_text(3, true).contains('3'));
        let charge = t!(
            "sessions-end-charge",
            max = sessions_left(0, OpenChannels::default())
        );
        let not_saved = t!("sessions-end-not-saved");
        for (saved, says, hides) in [(true, &charge, &not_saved), (false, &not_saved, &charge)] {
            let end = end_text(&Ok(ResetEnd {
                left: 2,
                predicted: Some(2),
                saved,
            }));
            assert!(end.contains(&t!("sessions-end", left = 2)), "{end}");
            assert!(
                end.contains(&t!("sessions-end-predicted", predicted = 2)),
                "{end}"
            );
            assert!(end.contains(says), "{end}");
            assert!(!end.contains(hides), "{end}");
        }
        let stopped = end_text(&Err(ResetFailure::Stopped));
        assert!(
            stopped.ends_with(&t!("sessions-failed-count-kept")),
            "{stopped}"
        );
    }

    #[test]
    fn without_a_folder_the_page_says_why_there_is_no_reset() {
        let count = |used, no_folder| SessionCount {
            used,
            open_places: 0,
            no_folder,
        };
        // With a folder the reset is offered, also for an unknown count.
        assert_eq!(no_reset_text(count(None, None)), None);
        assert_eq!(no_reset_text(count(Some(2), None)), None);
        let reasons = [NoFolder::NotShared, NoFolder::ReadOnly, NoFolder::Unnamed];
        let texts = reasons.map(|reason| {
            let row = no_reset_text(count(None, Some(reason))).expect("a reason");
            let end = end_text(&Err(ResetFailure::NoFolder(reason)));
            assert!(end.contains(&row), "{end}");
            // No session ran and nothing is counted.
            assert!(!end.contains(&t!("sessions-failed-count-kept")), "{end}");
            row
        });
        assert_ne!(texts[0], texts[1]);
        assert_ne!(texts[1], texts[2]);
        assert_ne!(texts[0], texts[2]);
    }

    #[test]
    fn a_count_that_cannot_be_saved_stops_the_reset_before_it_starts() {
        let failure = ResetFailure::NotWritable("/state/audiovek: no room".into());
        let end = end_text(&Err(failure));
        assert!(end.starts_with(&t!("sessions-failed-not-started")), "{end}");
        assert!(end.contains("/state/audiovek: no room"), "{end}");
        assert!(!end.contains(&t!("sessions-failed-count-kept")), "{end}");
    }
}
