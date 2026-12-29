# AudioVek: English, the source language.
#
# Every other locales/<language>.ftl translates these same message
# ids; see CONTRIBUTING.md, "Translating the GUI". Brand and product
# names (Bose, Bose Connect, BlueZ, RFCOMM) stay untranslated.

## Window, header bar and main menu

page-overview-subtitle = Controls and settings
page-mybose-title = My Bose devices
page-mybose-subtitle = Bose devices paired with this computer
header-back = Back to the device
header-theme = Switch between light and dark
header-menu = Main menu
menu-refresh = Refresh
menu-mybose = My Bose devices
menu-experimental = Experimental features
menu-about = About AudioVek
menu-quit = Quit
about-comments =
    Control Bose headphones and speakers over Bluetooth RFCOMM on Linux.
    Protocol engine: audiovek v{ $version }
    Bose is a trademark of Bose Corporation. AudioVek is not affiliated with or endorsed by Bose.

## Device menu (top left)

device-button-connecting = Connecting…
device-button-none = No device
device-menu-title = Paired Bose devices
device-menu-empty = No Bose device is paired with this computer
device-menu-connected = { $address } · Connected
device-menu-disconnected = { $address } · Not connected
device-menu-manage = Manage devices…
bluez-down-title = BlueZ is not responding
bluez-down-subtitle = Could not read the list of paired devices

## Dialogs

dialog-cancel = Cancel
dialog-save = Save
rename-title = Rename device
rename-body = Enter the new Bluetooth name of the device (31 bytes at most):
rename-counter = { $length } / 31 bytes
forget-title = Forget this device?
forget-body = Remove “{ $name }” ({ $address }) from the memory of the Bose device? You will have to pair it again by hand.
forget-confirm = Forget

## Device card

hero-connecting = Connecting to { $name }…
hero-lost = { $name } is not answering
hero-lost-detail = Switched off or out of range. The window connects again once it is back.
device-busy = Waiting for the device…
command-failed = { $what }: it did not work ({ $error })
hero-failed = Could not connect
hero-failed-unreachable = Switched off or out of range.
hero-failed-no-answer = It accepted the connection but does not answer. Check that it is still on, or switch it off and on again.
hero-failed-busy = This computer already has a connection to it, open or still closing. Close any other program that uses it, check that it is on, and try again in half a minute.
hero-no-sessions-left = Not connected: the next session would switch the speaker off, and it would then need its charger to power on.
hero-none = No device connected
hero-pick = Pick a device to control it
hero-rename = Rename device
hero-via-bd-addr = Connected over RFCOMM · BD_ADDR: { $address }
hero-via-mac = Connected over RFCOMM · MAC: { $address }
status-connected = ● Connected
status-connecting = ○ Connecting…
status-disconnected = ○ Disconnected

## Audio and playback

group-audio = Audio and playback
audio-row-title = Audio on this computer
audio-unknown = Not paired with this computer
audio-disconnected = No audio link with this computer
audio-without-audio = Connected, but without working audio from this computer
audio-idle = Audio ready (paused)
audio-playing = Playing audio from this computer
audio-reconnect-hint = Connected, but without working audio from this computer. If you expect sound from here, disconnect the device and connect it again from this computer: when the device starts the connection, BlueZ may not open the audio.
media-title = Playback
media-subtitle = Pause, resume or skip tracks
media-previous = Previous track
media-play = Play
media-pause = Pause
media-next = Next track
media-nothing = Nothing is playing
media-paused = Paused
media-unknown = Playing or paused (the source has not said)
media-playing-unknown = Playing (the source sends no track details)
media-play-pause-locked = Play or pause on the headphones or the phone: on these headphones this key does not reach every source
volume-title = Device volume
volume-subtitle = Volume of the source that plays (0 to { $max })
volume-unknown = No volume from the device now
volume-value = { $level } / { $max } ({ $percent }%)
avrcp-player-title = The device's volume does not reach this computer
avrcp-player-stopped = This computer plays to the device, but no media player of this computer is registered with Bluetooth (mpris-proxy does not run): the device's buttons, and its volume set from another app, leave this computer's volume alone. The slider above still works.
avrcp-player-missing = This computer plays to the device, but no media player of this computer is registered with Bluetooth: the device's buttons leave this computer's volume alone. Install BlueZ's mpris-proxy (in bluez-utils or bluez, depending on the distribution) and start it. The slider above still works.
avrcp-player-starting = Starting mpris-proxy…
avrcp-player-enable = Start mpris-proxy
avrcp-player-enable-title = Start mpris-proxy?
avrcp-player-enable-body = This starts BlueZ's mpris-proxy user service now and at every login (systemctl --user enable --now mpris-proxy.service). It registers this computer's media players with Bluetooth, so the device's volume and its play and pause buttons reach them.

## Profiles and quiet mode (products with noise-cancelling levels)

group-profiles = Profiles
profile-focus = Focus
profile-travel = Travel
profile-home = Home
profile-quiet = Quiet
profile-noise = Noise cancelling: { $level }
profile-voice-on = Voice prompts on
profile-voice-off = Voice prompts off
profile-auto-off = Auto-off: { $time }
quiet-mode-title = Quiet mode
quiet-mode-subtitle = Uses the settings of the { $profile } profile. Turning it off brings back the settings from before.
quiet-mode-unavailable = Not available: the app could not read the three settings from the headphones, so it could not bring them back.

## Headset controls

group-experimental = Experimental
experimental-description = Nobody has tested these features on this product yet. They may do nothing, or the device may refuse them. Turn them off in the menu.
experimental-title = { $title } (experimental)
group-headset = Headset controls
anc-title = Active noise cancelling (ANC)
anc-subtitle = How much outside sound is attenuated
level-off = Off
level-low = Low
level-medium = Medium
level-high = High
self-voice-title = Self voice
self-voice-subtitle = Hear your own voice naturally during calls
shortcut-title = Shortcut
shortcut-subtitle = What a long press on the right earcup does
shortcut-subtitle-action-button = What the Action button on the left earcup does
shortcut-assistant = Voice assistant
shortcut-noise-cancelling = Noise cancelling
shortcut-battery = Battery level
shortcut-spotify = Spotify Tap
shortcut-wake-word = Wake word
shortcut-immersive = Immersive audio
shortcut-off = Off

## Voice prompts

group-voice = Voice and prompts
voice-prompts-title = Voice prompts
voice-prompts-subtitle = Spoken status and battery announcements
prompt-language-title = Prompt language
prompt-language-subtitle = Language of the voice prompts
prompt-language-unknown = Unknown ({ $code })

## Power

group-power = Power and battery
auto-off-title = Auto-off
auto-off-subtitle = Turns the device off after inactivity to save battery
auto-off-never = Never
auto-off-minutes = { $minutes } min

## Sources paired with the Bose device (multipoint)

group-multipoint = Sources paired with the Bose device (multipoint)
pairing-title = Visible for pairing
pairing-subtitle = Lets other phones or computers find this Bose device
sources-empty = No other paired devices
sources-empty-hint = Turn on “Visible for pairing” to connect new devices
source-this = This computer
source-active-audio = Active audio
source-unnamed = Device { $address }
action-connect = Connect
action-disconnect = Disconnect
action-forget = Forget device

## Device information

group-info = Device information
info-device-id = Hardware id
info-bd-addr = Physical Bluetooth address (BD_ADDR)
info-bd-addr-subtitle = Hardware MAC address of the Bose module
info-firmware = Firmware version
info-serial = Serial number
info-serial-show = Show serial number
info-serial-hide = Hide serial number
group-advanced = Advanced
info-versions = Versions

## Not connected, no paired device, My Bose page

pairing-steps =
    1. Put the Bose device in pairing mode: hold its Bluetooth button until the light blinks blue.
    2. Pair it in the desktop's Bluetooth settings (or with bluetoothctl).
    3. It appears here and in the device menu.
no-devices-title = No Bose device paired
no-devices-body = This computer has no Bose device paired.
no-devices-again = Check again
device-connected = Connected
device-not-connected = Not connected
device-in-use = In use
action-use = Use
action-connecting = Connecting…
connect-group-title = Connect to a device
connect-group-description = Pick one of the Bose devices paired with this computer.
mybose-group-title = Bose devices paired with this computer
mybose-reload = Read the BlueZ list again
mybose-pair-title = Pair a new device

## Desktop notifications and tray icon

notify-battery-critical = Battery critical — last 5 %. Plug in now.
notify-battery-low = Battery low — plug in soon.
notify-battery-threshold = Battery dropped below the threshold.
tray-battery = AudioVek ({ $percent }%)
tray-battery-low = AudioVek — battery is low

# Party mode (SoundLink Color II)
group-party = Party mode
party-description = Two SoundLink Color II play the same music: this speaker receives it and forwards it to the other one.
party-title = Second speaker
party-other-speaker = the other speaker
party-mode-unknown = Unknown: the speaker did not answer
party-mode-off = Not joined to another speaker
party-mode-party = Party: this speaker and { $peer } play the same music
party-mode-stereo = Stereo: this speaker plays the left channel, { $peer } the right one
party-choice-party = Party
party-choice-stereo = Stereo
party-join = Join with…
party-leave = Separate
party-leave-unknown = Join the other speaker from this app to separate it here
party-busy = Waiting for the speaker…
party-error = The speaker did not do it
party-no-places = By its session count, { $name } ({ $address }) does not have enough free places for the join besides those of the control connection: the join could switch it off. Connect to it here and start its count from zero (“Reset”), then try again.
party-lockup-title = These speakers lock up now and then
party-lockup-body = In party mode a SoundLink Color II sometimes stops responding, also with a phone and the Bose app. Switch it off and on again.
party-volume-title = Volume
party-volume-body = The volume set from this app changes both speakers. The volume buttons of this speaker change only this speaker, and those of the other speaker do nothing.
party-peer-use-title = Break the party?
party-peer-use-body = { $name } was joined to another speaker from this app and may still be in the party. Controlling it from here breaks the party: the other speaker loses its links. Control the volume from the speaker that receives the music.
party-peer-use-confirm = Use it anyway
party-rate-title = Audio link from this computer
party-rate-ok = SBC at { $rate } kHz, as party mode needs
party-rate-wrong = SBC at { $rate } kHz: party mode locked up the speakers at this rate; it needs 44.1 kHz. Switch the speaker off and on and let it connect by itself, or make this computer use 44.1 kHz.
party-rate-reconnect = SBC at { $rate } kHz: this computer now uses 44.1 kHz for new links. Disconnect the speaker and connect it again.
party-rate-fix = Use 44.1 kHz
party-rate-fix-title = Use 44.1 kHz for Bluetooth audio?
party-rate-fix-body = This writes a WirePlumber setting so the Bluetooth audio links this computer opens use 44.1 kHz instead of 48 kHz, for every Bluetooth device, and restarts WirePlumber: the sound stops for a moment.
party-join-title = Join another speaker
party-join-body = Both speakers must be on. Pick the other speaker (not a phone or a computer: the speaker tries to connect to it as a speaker) and the device that plays the music.

    Before joining, put the other speaker in pairing mode (hold its Bluetooth button until the light blinks blue) and disconnect it from this computer and from any phone. In the tests the joins with the other speaker like that worked almost every time; both times it was not in pairing mode, the speaker in use locked up.
party-join-no-peer = Pair the other SoundLink Color II with this computer first, so its address is known here.
party-join-no-source = No music source is connected to this speaker. Connect this computer's audio or a phone first.
party-join-peer = Other speaker
party-join-source = Music from
party-join-confirm = Join
party-source-this = This computer
party-source-this-inline = this computer
party-wait-title = Waiting for a minute of silence
party-wait-checking = Checking the audio from this computer…
party-wait-counting = Joining in { $seconds } s.
party-wait-playing = This computer is playing audio to the speaker: pause it. The countdown starts again when it stops.
party-wait-no-link = This computer has no audio link to the speaker. Connect it again, or cancel and pick another source.
party-wait-paused = Paused on this computer: { $music }.
party-wait-join-now = Join now
party-wait-hint = The speakers locked up when they were joined while this computer sent audio, or less than a minute after it stopped. "Join now" skips the wait at that risk.
party-swap = Swap left/right
party-swap-unknown = Join the speakers from this app, with this computer or one phone as the source, to swap them here
party-swap-title = Swap left and right?
party-swap-body = { $peer } will play the left channel and { $this } the right one. AudioVek separates the speakers, gives { $peer } the music from { $source } and this app's control, waits a minute without audio and joins them again in stereo. It takes about three minutes, without music.
party-swap-phone = The phone must be paired with both speakers.
party-swap-confirm = Swap
party-swap-progress-title = Swapping left and right
party-swap-leaving = Separating the speakers…
party-swap-moving = Moving the music from { $source } and the control to { $peer }…
party-swap-quiet = Waiting for a minute without audio: { $seconds } s left. Do not play music.
party-swap-joining = Joining { $this } to { $peer }…
party-swap-settling = Stereo in { $seconds } s.
party-swap-stereo = Switching to stereo…
party-swap-hint = Why the minute without audio: joined while music plays, or less than a minute after it stops, the speakers lock up.
party-swap-hide = Hide

# Audio modes (QC Ultra, QuietComfort Headphones (2nd Gen))
group-modes = Audio modes
modes-new = New mode
modes-full = Every slot is in use: delete a mode first
modes-edit = Change { $name }
modes-delete = Delete { $name }
modes-delete-in-use = Switch to another mode to delete this one
modes-favorites-help = The button on the headphones only goes through the favourite modes, the ones with a star.
modes-favorite-add = Make { $name } a favourite
modes-favorite-remove = Remove { $name } from the favourites
modes-favorite-required = At least two modes have to stay favourites
modes-delete-required-favorite = At least two modes have to stay favourites: make another one a favourite to delete this one
modes-noise = Noise cancelling { $level } of 10
modes-immersive-still = immersive audio: still
modes-immersive-motion = immersive audio: motion
modes-wind = wind block
modes-error = The headphones did not do it
modes-new-title = New audio mode
modes-edit-title = Change audio mode
modes-name = Name
modes-name-empty = Give the mode a name.
modes-name-long = The name is too long (31 bytes at most).
modes-name-reserved = The headphones use this name for free slots.
modes-name-taken = Another mode has this name.
modes-noise-title = Noise cancelling
modes-noise-subtitle = 0 lets the surroundings in, 10 is the strongest
modes-immersive-title = Immersive audio
modes-immersive-off = Off
modes-choice-still = Still: the sound stays in front of you
modes-choice-motion = Motion: the sound follows your head
modes-wind-title = Wind block
modes-wind-subtitle = Only with noise cancelling at 10
modes-delete-title = Delete audio mode?
modes-delete-body = “{ $name }” is deleted from the headphones.
modes-delete-confirm = Delete

# Session count (SoundLink Color II)
sessions-title = Session count
sessions-legend = This speaker switches itself off after about 9 sessions: one each time this app, an audiovek command or the phone's Bose Connect app opens its controls. Its power button does not reset the count.
sessions-left = { $left ->
    [one] At most 1 session left
   *[other] At most { $left } sessions left
}
sessions-none-left = No sessions left: the next one switches it off
sessions-places = An estimate: { $used } of { $places } places used, { $open ->
    [one] 1 taken by an open channel
   *[other] { $open } taken by open channels
}.
sessions-reset-title = Start the count from zero
sessions-reset-subtitle = Opens sessions until the speaker switches itself off; it then needs its charger to power on.
sessions-reset-button = Reset
sessions-no-folder = There is no folder to keep the count in, so the count cannot start from zero.
sessions-folder-not-shared = The folder that keeps the count is not shared with this Flatpak app, so the count cannot start from zero.
sessions-folder-read-only = This Flatpak app can only read the folder that keeps the count, so the count cannot start from zero.
sessions-not-writable = The count cannot be saved, so it cannot start from zero: { $error }
sessions-reset-dialog-title = Reset the session count?
sessions-reset-dialog-body = AudioVek opens sessions on “{ $name }” until it switches itself off (it gives up after { $max }), so that its count starts from zero. It then has to be put on charge and switched on with its button. This takes a few minutes.
sessions-reset-confirm = Reset
sessions-progress-title = Resetting the session count
sessions-progress-starting = Closing this window's connection and opening the first session…
sessions-progress-running = { $sessions ->
    [one] 1 session has reached the speaker. It switches itself off at its last one.
   *[other] { $sessions } sessions have reached the speaker. It switches itself off at its last one.
}
sessions-progress-waiting = { $sessions ->
    [0] No opening has reached the speaker yet; trying again…
    [one] The last opening did not reach the speaker; trying again… (1 session so far)
   *[other] The last opening did not reach the speaker; trying again… ({ $sessions } sessions so far)
}
sessions-progress-stop = Stop
sessions-progress-stopping = Stopping…
sessions-progress-close = Close
sessions-end = { $left ->
    [one] The speaker switched itself off: it had 1 session left.
   *[other] The speaker switched itself off: it had { $left } sessions left.
}
sessions-end-predicted = The count here said at most { $predicted }.
sessions-end-charge = Put it on charge and switch it on with its button: its count starts from zero, at most { $max } sessions.
sessions-end-not-saved = The count could not be saved, so it does not start from zero here and may still say that no sessions are left. Put the speaker on charge and switch it on with its button.
sessions-failed-not-answering = The speaker never answered: is it switched on and in range?
sessions-failed-still-connected = Nothing reached the speaker for several minutes, yet Bluetooth still reports it connected.
sessions-failed-still-on = The speaker was still on after { $max } sessions.
sessions-failed-stopped = Stopped.
sessions-failed-not-started = The reset did not start: no session was opened.
sessions-failed-other = The reset failed: { $error }
sessions-failed-count-kept = The count kept every session that ran.
sessions-connect-anyway = Connect anyway
sessions-connect-anyway-tooltip = Open the session that will probably switch the speaker off.
