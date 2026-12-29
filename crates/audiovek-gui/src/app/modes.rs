//! Audio modes of the QC Ultra and the QuietComfort Headphones (2nd
//! Gen): the "Audio modes" group of the overview page and the dialogs to
//! create, change and delete the user's own modes.

use adw::prelude::*;
use audiovek::{AudioModeSettings, AudioModeSlot, ImmersiveAudio};
use gtk::{Box as GtkBox, Button, CheckButton, Image, Label, Orientation, StringList};

use crate::app::model::{AppModel, AppMsg};
use crate::app::widgets::SenderExt;
use crate::services::device::AudioModes;
use crate::t;

/// The strongest noise cancelling, the only one wind block works with.
const MAX_NOISE: u8 = 10;

/// Longest name the headphones store, in bytes.
const MAX_NAME_BYTES: usize = 31;

const IMMERSIVE: [ImmersiveAudio; 3] = [
    ImmersiveAudio::Off,
    ImmersiveAudio::Still,
    ImmersiveAudio::Motion,
];

/// The "Audio modes" group; `None` for devices without custom modes.
pub fn modes_group(model: &AppModel, sender: &flume::Sender<AppMsg>) -> Option<gtk::Widget> {
    let snapshot = model.shown_snapshot()?;
    let modes = snapshot.audio_modes.as_ref()?;
    let group = adw::PreferencesGroup::new();
    group.set_title(&crate::app::widgets::group_title(
        t!("group-modes"),
        snapshot.capabilities.audio_modes,
    ));
    if modes.favorites.is_some() {
        group.set_description(Some(&t!("modes-favorites-help")));
    }

    let new = Button::from_icon_name("list-add-symbolic");
    new.add_css_class("flat");
    new.update_property(&[gtk::accessible::Property::Label(&t!("modes-new"))]);
    let free = modes.free_slot().is_some();
    new.set_sensitive(free);
    new.set_tooltip_text(Some(&if free {
        t!("modes-new")
    } else {
        t!("modes-full")
    }));
    let s = sender.clone();
    let taken = other_names(&modes.slots, None);
    new.connect_clicked(move |b| open_mode_dialog(b, None, taken.clone(), &s));
    group.set_header_suffix(Some(&new));

    let mut first: Option<CheckButton> = None;
    for slot in &modes.slots {
        let Some(mode) = &slot.mode else { continue };
        let in_use = slot.index == modes.current;
        let row = adw::ActionRow::new();
        row.set_use_markup(false);
        row.set_title(&mode.name);
        row.set_subtitle(&describe(mode));

        let check = CheckButton::new();
        check.set_valign(gtk::Align::Center);
        check.set_group(first.as_ref());
        check.set_active(in_use);
        let s = sender.clone();
        let index = slot.index;
        check.connect_toggled(move |c| {
            if c.is_active() {
                s.send_app(AppMsg::SetAudioMode(index));
            }
        });
        row.add_prefix(&check);
        row.set_activatable_widget(Some(&check));
        first.get_or_insert(check);

        if slot.editable {
            let edit = row_button(
                "document-edit-symbolic",
                &t!("modes-edit", name = &*mode.name),
            );
            let s = sender.clone();
            let taken = other_names(&modes.slots, Some(slot.index));
            let current = (slot.index, mode.clone());
            edit.connect_clicked(move |b| {
                open_mode_dialog(b, Some(current.clone()), taken.clone(), &s);
            });
            row.add_suffix(&edit);

            let delete = row_button(
                "user-trash-symbolic",
                &t!("modes-delete", name = &*mode.name),
            );
            if let Some(problem) = delete_problem(modes, index) {
                delete.set_sensitive(false);
                delete.set_tooltip_text(Some(&problem));
            }
            let s = sender.clone();
            let name = mode.name.clone();
            delete.connect_clicked(move |b| open_delete_dialog(b, index, &name, &s));
            add_button(&row, &delete);
        }

        // The last suffix, so the stars of all rows line up.
        if modes.favorites.is_some() {
            let favorite = modes.is_favorite(index);
            let star = if favorite {
                row_button(
                    "starred-symbolic",
                    &t!("modes-favorite-remove", name = &*mode.name),
                )
            } else {
                row_button(
                    "non-starred-symbolic",
                    &t!("modes-favorite-add", name = &*mode.name),
                )
            };
            if modes.is_required_favorite(index) {
                star.set_sensitive(false);
                star.set_tooltip_text(Some(&t!("modes-favorite-required")));
            }
            let s = sender.clone();
            star.connect_clicked(move |_| {
                s.send_app(AppMsg::SetAudioModeFavorite {
                    slot: index,
                    favorite: !favorite,
                });
            });
            add_button(&row, &star);
        }
        group.add(&row);
    }

    if let Some(error) = &model.modes_error {
        let row = adw::ActionRow::new();
        row.set_use_markup(false);
        row.set_title(&t!("modes-error"));
        row.set_subtitle(error);
        row.set_subtitle_lines(0);
        let icon = Image::from_icon_name("dialog-error-symbolic");
        icon.add_css_class("error");
        row.add_prefix(&icon);
        group.add(&row);
    }
    Some(group.upcast())
}

fn row_button(icon: &str, label: &str) -> Button {
    let button = Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

/// Put `button` at the end of `row`. A disabled button takes no clicks:
/// they would reach the row and switch to its mode, so a box around the
/// button takes them.
fn add_button(row: &adw::ActionRow, button: &Button) {
    if button.get_sensitive() {
        row.add_suffix(button);
        return;
    }
    let holder = GtkBox::new(Orientation::Horizontal, 0);
    holder.set_valign(gtk::Align::Center);
    holder.append(button);
    let click = gtk::GestureClick::new();
    click.connect_pressed(|click, _, _, _| {
        click.set_state(gtk::EventSequenceState::Claimed);
    });
    holder.add_controller(click);
    row.add_suffix(&holder);
}

fn describe(mode: &AudioModeSettings) -> String {
    let mut parts = vec![t!("modes-noise", level = mode.noise_cancelling)];
    match mode.immersive_audio {
        ImmersiveAudio::Off => {}
        ImmersiveAudio::Still => parts.push(t!("modes-immersive-still")),
        ImmersiveAudio::Motion => parts.push(t!("modes-immersive-motion")),
    }
    if mode.wind_block {
        parts.push(t!("modes-wind"));
    }
    parts.join(" · ")
}

/// Why the mode in `slot` cannot be deleted now, for the user. The QC
/// Ultra refuses to delete one of its only two favourites.
fn delete_problem(modes: &AudioModes, slot: u8) -> Option<String> {
    if slot == modes.current {
        Some(t!("modes-delete-in-use"))
    } else if modes.is_required_favorite(slot) {
        Some(t!("modes-delete-required-favorite"))
    } else {
        None
    }
}

/// The names of the modes in every slot but `except`.
fn other_names(slots: &[AudioModeSlot], except: Option<u8>) -> Vec<String> {
    slots
        .iter()
        .filter(|slot| Some(slot.index) != except)
        .filter_map(|slot| Some(slot.mode.as_ref()?.name.clone()))
        .collect()
}

/// Why a mode cannot have this name, for the user.
fn name_problem(name: &str, taken: &[String]) -> Option<String> {
    if name.is_empty() {
        Some(t!("modes-name-empty"))
    } else if name.len() > MAX_NAME_BYTES {
        Some(t!("modes-name-long"))
    } else if name.eq_ignore_ascii_case("None") {
        Some(t!("modes-name-reserved"))
    } else if taken
        .iter()
        .any(|t| t.to_lowercase() == name.to_lowercase())
    {
        Some(t!("modes-name-taken"))
    } else {
        None
    }
}

/// Create a mode, or change `current` (its slot and settings).
fn open_mode_dialog(
    parent: &Button,
    current: Option<(u8, AudioModeSettings)>,
    taken: Vec<String>,
    sender: &flume::Sender<AppMsg>,
) {
    let root = parent.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    let title = if current.is_some() {
        t!("modes-edit-title")
    } else {
        t!("modes-new-title")
    };
    let dialog = adw::AlertDialog::new(Some(&title), None);
    dialog.add_response("cancel", &t!("dialog-cancel"));
    dialog.add_response("save", &t!("dialog-save"));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");

    let (slot, start) = match current {
        Some((slot, mode)) => (Some(slot), mode),
        None => (
            None,
            AudioModeSettings {
                name: String::new(),
                prompt: [0, 0],
                noise_cancelling: MAX_NOISE,
                immersive_audio: ImmersiveAudio::Off,
                wind_block: false,
            },
        ),
    };

    let name = adw::EntryRow::new();
    name.set_title(&t!("modes-name"));
    name.set_text(&start.name);
    name.set_activates_default(true);

    let noise = adw::SpinRow::with_range(0.0, f64::from(MAX_NOISE), 1.0);
    noise.set_title(&t!("modes-noise-title"));
    noise.set_subtitle(&t!("modes-noise-subtitle"));
    noise.set_value(f64::from(start.noise_cancelling));

    let immersive = adw::ComboRow::new();
    immersive.set_title(&t!("modes-immersive-title"));
    immersive.set_model(Some(&StringList::new(&[
        &t!("modes-immersive-off"),
        &t!("modes-choice-still"),
        &t!("modes-choice-motion"),
    ])));
    let selected = IMMERSIVE.iter().position(|i| *i == start.immersive_audio);
    immersive.set_selected(selected.unwrap_or(0) as u32);

    let wind = adw::SwitchRow::new();
    wind.set_title(&t!("modes-wind-title"));
    wind.set_subtitle(&t!("modes-wind-subtitle"));
    wind.set_active(start.wind_block);
    wind.set_sensitive(start.noise_cancelling == MAX_NOISE);
    let wind_row = wind.clone();
    noise.connect_value_notify(move |n| {
        let strongest = n.value() as u8 == MAX_NOISE;
        wind_row.set_sensitive(strongest);
        if !strongest {
            wind_row.set_active(false);
        }
    });

    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    list.append(&name);
    list.append(&noise);
    list.append(&immersive);
    list.append(&wind);
    let problem = Label::new(None);
    problem.set_wrap(true);
    problem.add_css_class("dim-label");
    let content = GtkBox::new(Orientation::Vertical, 12);
    content.append(&list);
    content.append(&problem);
    dialog.set_extra_child(Some(&content));

    let check_name = {
        let dialog = dialog.downgrade();
        move |entry: &adw::EntryRow| {
            let found = name_problem(entry.text().trim(), &taken);
            problem.set_text(found.as_deref().unwrap_or_default());
            if let Some(dialog) = dialog.upgrade() {
                dialog.set_response_enabled("save", found.is_none());
            }
        }
    };
    check_name(&name);
    name.connect_changed(check_name);

    let s = sender.clone();
    dialog.choose(root.as_ref(), None::<&gtk::gio::Cancellable>, move |r| {
        if r != "save" {
            return;
        }
        let noise_cancelling = noise.value() as u8;
        let mode = AudioModeSettings {
            name: name.text().trim().to_owned(),
            prompt: start.prompt,
            noise_cancelling,
            immersive_audio: IMMERSIVE[(immersive.selected() as usize).min(2)],
            wind_block: wind.is_active() && noise_cancelling == MAX_NOISE,
        };
        s.send_app(AppMsg::SaveAudioMode { slot, mode });
    });
}

fn open_delete_dialog(parent: &Button, slot: u8, name: &str, sender: &flume::Sender<AppMsg>) {
    let root = parent.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    let dialog = adw::AlertDialog::new(
        Some(&t!("modes-delete-title")),
        Some(&t!("modes-delete-body", name = name)),
    );
    dialog.add_response("cancel", &t!("dialog-cancel"));
    dialog.add_response("delete", &t!("modes-delete-confirm"));
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let s = sender.clone();
    dialog.choose(root.as_ref(), None::<&gtk::gio::Cancellable>, move |r| {
        if r == "delete" {
            s.send_app(AppMsg::DeleteAudioMode(slot));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::device::{DeviceService, DeviceSnapshot, MockScenario, MockService};
    use crate::transport::{self, MockHandle, MockSeed};
    use audiovek::AudioModeFavorites;

    #[test]
    fn names_the_headphones_refuse_or_would_repeat() {
        let taken = ["Quiet".to_owned()];
        assert_eq!(name_problem("", &taken), Some(t!("modes-name-empty")));
        assert_eq!(
            name_problem("None", &taken),
            Some(t!("modes-name-reserved"))
        );
        assert_eq!(name_problem("quiet", &taken), Some(t!("modes-name-taken")));
        assert_eq!(name_problem(&"a".repeat(31), &taken), None);
        // 16 two-byte letters: the limit is in bytes.
        assert_eq!(
            name_problem(&"ñ".repeat(16), &taken),
            Some(t!("modes-name-long"))
        );
    }

    /// A simulated QC Ultra, and its state.
    fn qc_ultra() -> (MockService, MockHandle) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (handle, ticker) =
            rt.block_on(async { transport::spawn(Some(MockSeed::qc_ultra()), None) });
        drop(ticker);
        let svc = MockService::with_scenario(handle.clone(), MockScenario::QcUltra);
        (svc, handle)
    }

    fn focus() -> AudioModeSettings {
        AudioModeSettings {
            name: "Focus".to_owned(),
            prompt: [0, 0],
            noise_cancelling: 7,
            immersive_audio: ImmersiveAudio::Off,
            wind_block: false,
        }
    }

    #[test]
    fn a_star_is_added_and_taken_away() {
        let (svc, headset) = qc_ultra();
        let stars = |snap: anyhow::Result<DeviceSnapshot>| {
            let modes = snap.expect("answer").audio_modes.expect("modes");
            modes.favorites.expect("favourites").iter().collect()
        };
        let read = || -> Vec<u8> { stars(svc.refresh()) };
        // The three built-in modes.
        assert_eq!(read(), [0, 1, 2]);
        // A new mode has no star until it gets one.
        let created: Vec<u8> = stars(svc.save_audio_mode(None, &focus()));
        assert_eq!(created, [0, 1, 2]);
        let added: Vec<u8> = stars(svc.set_audio_mode_favorite(3, true));
        assert_eq!(added, [0, 1, 2, 3]);
        // A deleted mode loses it.
        let deleted: Vec<u8> = stars(svc.delete_audio_mode(3));
        assert_eq!(deleted, [0, 1, 2]);

        // Three to two, and no further.
        let removed: Vec<u8> = stars(svc.set_audio_mode_favorite(0, false));
        assert_eq!(removed, [1, 2]);
        for slot in [1, 2] {
            let refused = svc.set_audio_mode_favorite(slot, false);
            let refused = refused.expect_err("one of two").to_string();
            assert!(refused.contains("at least two audio modes"), "{refused}");
            assert_eq!(read(), [1, 2]);
        }
        // Already as asked: not an error.
        let same: Vec<u8> = stars(svc.set_audio_mode_favorite(2, true));
        assert_eq!(same, [1, 2]);

        // A favourite free slot does not count, and gives its star to
        // the mode created there.
        let mark = |slot| headset.write().audio_modes.mark_favorite(slot, true);
        mark(3);
        assert!(svc.set_audio_mode_favorite(2, false).is_err());
        let created: Vec<u8> = stars(svc.save_audio_mode(None, &focus()));
        assert_eq!(created, [1, 2, 3]);
        let removed: Vec<u8> = stars(svc.set_audio_mode_favorite(2, false));
        assert_eq!(removed, [1, 3]);
    }

    #[test]
    fn the_mode_in_use_and_one_of_two_favourites_are_not_deleted() {
        let (svc, _headset) = qc_ultra();
        let problem = |current, favorites: Option<u16>| {
            let snap = svc.save_audio_mode(Some(3), &focus()).expect("create");
            let mut modes = snap.audio_modes.expect("modes");
            modes.current = current;
            modes.favorites = favorites.map(|mask| AudioModeFavorites {
                slot_count: 10,
                mask,
            });
            delete_problem(&modes, 3)
        };
        let in_use = Some(t!("modes-delete-in-use"));
        let required = Some(t!("modes-delete-required-favorite"));
        // One of two, with any other one, and the only one.
        for mask in [0b1001, 0b1010, 0b1100, 0b1000] {
            assert_eq!(problem(0, Some(mask)), required);
        }
        // Slot 4 is free: its star does not count.
        assert_eq!(problem(0, Some(0b1_1001)), required);
        // Both: switching to another mode comes first.
        assert_eq!(problem(3, Some(0b1001)), in_use);
        assert_eq!(problem(3, Some(0b1011)), in_use);
        assert_eq!(problem(0, Some(0b1011)), None);
        // Not a favourite.
        assert_eq!(problem(0, Some(0b0011)), None);
        assert_eq!(problem(0, Some(0b0001)), None);
        // Headphones without favourites.
        assert_eq!(problem(0, None), None);
        assert_eq!(problem(3, None), in_use);
    }

    #[test]
    fn a_mode_is_created_changed_and_deleted() {
        let (svc, _headset) = qc_ultra();
        let mut mode = focus();
        let stored = |snap: DeviceSnapshot| snap.audio_modes.expect("modes").slots[3].mode.clone();
        // The first free slot, after the three built-in modes.
        assert_eq!(
            stored(svc.save_audio_mode(None, &mode).expect("create")),
            Some(mode.clone())
        );
        mode.noise_cancelling = 4;
        assert_eq!(
            stored(svc.save_audio_mode(Some(3), &mode).expect("change")),
            Some(mode.clone())
        );
        assert!(svc.save_audio_mode(Some(0), &mode).is_err(), "built in");
        svc.set_audio_mode(3).expect("switch");
        assert!(svc.delete_audio_mode(3).is_err(), "in use");
        svc.set_audio_mode(0).expect("switch");
        assert_eq!(stored(svc.delete_audio_mode(3).expect("delete")), None);
    }
}
