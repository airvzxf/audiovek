//! The profiles and the quiet mode: a group of the overview page, for
//! the products with noise-cancelling levels (QC35 series).

use adw::prelude::*;
use audiovek::{AutoOff, NoiseCancelling};
use gtk::{CheckButton, Image};

use crate::app::model::{AppModel, AppMsg};
use crate::app::widgets::{group_title, SenderExt};
use crate::services::device::Availability;
use crate::services::state::{ProfileName, ProfileSettings, Profiles};
use crate::t;

/// What the group shows, apart from its widgets.
#[derive(Debug, PartialEq, Eq)]
struct Contents {
    availability: Availability,
    /// The marked profile.
    in_use: Option<ProfileName>,
    quiet_mode: bool,
    can_switch_quiet_mode: bool,
}

impl Contents {
    /// `None` for products without noise-cancelling levels.
    fn of(model: &AppModel) -> Option<Self> {
        let snapshot = model.shown_snapshot()?;
        let availability = snapshot.capabilities.noise_cancelling;
        availability.is_shown().then(|| Self {
            availability,
            in_use: Profiles::in_use(&snapshot.status),
            quiet_mode: model.shown_quiet_mode(),
            can_switch_quiet_mode: model.can_switch_quiet_mode(),
        })
    }
}

/// The "Profiles" group; `None` for products without noise-cancelling
/// levels.
pub fn profiles_group(model: &AppModel, sender: &flume::Sender<AppMsg>) -> Option<gtk::Widget> {
    let contents = Contents::of(model)?;
    let group = adw::PreferencesGroup::new();
    group.set_title(&group_title(t!("group-profiles"), contents.availability));

    let mut first: Option<CheckButton> = None;
    for profile in ProfileName::ALL {
        let row = adw::ActionRow::new();
        row.set_title(&profile_title(profile));
        row.set_subtitle(&describe(Profiles::resolve(profile)));

        let check = CheckButton::new();
        check.set_valign(gtk::Align::Center);
        check.set_group(first.as_ref());
        // Before the handler: showing the state sends nothing.
        check.set_active(contents.in_use == Some(profile));
        let s = sender.clone();
        check.connect_toggled(move |c| {
            if c.is_active() {
                s.send_app(AppMsg::ApplyProfile(profile));
            }
        });
        row.add_prefix(&check);
        row.set_activatable_widget(Some(&check));
        first.get_or_insert(check);
        group.add(&row);
    }

    let quiet = adw::SwitchRow::new();
    quiet.set_title(&t!("quiet-mode-title"));
    quiet.set_subtitle(&quiet_mode_subtitle(contents.can_switch_quiet_mode));
    quiet.add_prefix(&Image::from_icon_name("notifications-disabled-symbolic"));
    quiet.set_active(contents.quiet_mode);
    quiet.set_sensitive(contents.can_switch_quiet_mode);
    let s = sender.clone();
    quiet.connect_active_notify(move |r| {
        s.send_app(AppMsg::SetQuietMode(r.is_active()));
    });
    group.add(&quiet);
    Some(group.upcast())
}

/// What the quiet mode does, or why its switch is disabled.
fn quiet_mode_subtitle(can_switch: bool) -> String {
    if can_switch {
        t!(
            "quiet-mode-subtitle",
            profile = profile_title(ProfileName::Quiet)
        )
    } else {
        t!("quiet-mode-unavailable")
    }
}

/// The name of a profile, as the window shows it.
pub fn profile_title(profile: ProfileName) -> String {
    match profile {
        ProfileName::Focus => t!("profile-focus"),
        ProfileName::Travel => t!("profile-travel"),
        ProfileName::Home => t!("profile-home"),
        ProfileName::Quiet => t!("profile-quiet"),
    }
}

/// The settings of a profile, with the texts of their own controls.
fn describe(settings: ProfileSettings) -> String {
    let level = match settings.noise_cancelling {
        NoiseCancelling::High => t!("level-high"),
        NoiseCancelling::Low => t!("level-low"),
        NoiseCancelling::Off | NoiseCancelling::Dne => t!("level-off"),
    };
    let time = match settings.auto_off {
        AutoOff::Never => t!("auto-off-never"),
        minutes => t!("auto-off-minutes", minutes = minutes as u16),
    };
    [
        t!("profile-noise", level = level),
        if settings.voice_prompts {
            t!("profile-voice-on")
        } else {
            t!("profile-voice-off")
        },
        t!("profile-auto-off", time = time),
    ]
    .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::device::{DeviceService, MockScenario, MockService};
    use crate::transport::{self, MockSeed};
    use std::sync::Arc;

    fn contents(seed: MockSeed, scenario: MockScenario, experimental: bool) -> Option<Contents> {
        Contents::of(&model(seed, scenario, experimental))
    }

    fn model(seed: MockSeed, scenario: MockScenario, experimental: bool) -> AppModel {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (handle, ticker) = rt.block_on(async { transport::spawn(Some(seed), None) });
        drop(ticker);
        let svc = Arc::new(MockService::with_scenario(handle, scenario));
        svc.set_experimental(experimental);
        let mut model = AppModel::new(svc.clone());
        model.persisted = Default::default();
        model.snapshot = Some(svc.refresh().expect("refresh"));
        model
    }

    #[test]
    fn a_switch_that_cannot_be_turned_on_says_why() {
        let subtitle = |model: &AppModel| {
            let contents = Contents::of(model).expect("the group");
            quiet_mode_subtitle(contents.can_switch_quiet_mode)
        };
        let mut model = model(MockSeed::default(), MockScenario::Connected, false);
        let usual = subtitle(&model);
        assert!(usual.contains(&profile_title(ProfileName::Quiet)));
        // An auto-off the library does not decode.
        let snapshot = model.snapshot.as_mut().expect("a snapshot");
        snapshot.status.minutes = None;
        assert_eq!(subtitle(&model), t!("quiet-mode-unavailable"));
        assert_ne!(subtitle(&model), usual);
        // While it is on, the switch works: it can be turned off.
        model.persisted.before_quiet_mode.insert(
            transport::demo::DEVICE.to_owned(),
            Profiles::resolve(ProfileName::Home),
        );
        assert_eq!(subtitle(&model), usual);
    }

    #[test]
    fn only_products_with_noise_cancelling_levels_show_the_group() {
        assert_eq!(
            contents(MockSeed::default(), MockScenario::Connected, false),
            Some(Contents {
                availability: Availability::Shown,
                in_use: None,
                quiet_mode: false,
                can_switch_quiet_mode: true,
            })
        );
        let nc_700 = || MockSeed {
            device_id: 0x4024,
            ..MockSeed::default()
        };
        // Not even with the experimental features on.
        for experimental in [false, true] {
            let shown = |seed, scenario| contents(seed, scenario, experimental).is_some();
            assert!(!shown(MockSeed::speaker(), MockScenario::Speaker));
            assert!(!shown(MockSeed::qc_ultra(), MockScenario::QcUltra));
            assert!(!shown(nc_700(), MockScenario::Connected));
        }
        // Untested on a QC45: shown as experimental.
        let qc45 = || MockSeed {
            device_id: 0x4039,
            ..MockSeed::default()
        };
        assert_eq!(contents(qc45(), MockScenario::Connected, false), None);
        assert_eq!(
            contents(qc45(), MockScenario::Connected, true).map(|c| c.availability),
            Some(Availability::Experimental)
        );
    }

    #[test]
    fn the_settings_use_the_texts_of_their_controls() {
        let focus = describe(Profiles::resolve(ProfileName::Focus));
        assert!(focus.contains(&t!("level-high")), "{focus}");
        assert!(focus.contains(&t!("profile-voice-off")), "{focus}");
        assert!(
            focus.contains(&t!("auto-off-minutes", minutes = 20)),
            "{focus}"
        );
        let home = describe(Profiles::resolve(ProfileName::Home));
        assert!(home.contains(&t!("level-low")), "{home}");
        assert!(home.contains(&t!("profile-voice-on")), "{home}");
        assert!(home.contains(&t!("auto-off-never")), "{home}");
    }
}
