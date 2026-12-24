//! The sound of a notification.

use std::thread;

use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ALIAS, SND_FILENAME, SND_NODEFAULT, SND_SENTRY, SND_SYNC,
};
use windows::core::HSTRING;

use crate::config::Sound;

/// Does not wait until it has been played, or for the drive it is on.
pub fn play(sound: &Sound) {
    let (name, kind) = match sound {
        // the user can choose another one, or none, in the settings of Windows
        Sound::System => (HSTRING::from("Notification.Default"), SND_ALIAS),
        Sound::File(file) => (HSTRING::from(file.as_os_str()), SND_FILENAME),
        Sound::Off => return,
    };
    thread::spawn(move || unsafe {
        let _ = PlaySoundW(&name, None, kind | SND_SYNC | SND_NODEFAULT | SND_SENTRY);
    });
}
