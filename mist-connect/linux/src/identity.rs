//! Centralized Linux application identity and configuration defaults.

use std::env;
use std::io;
use std::path::PathBuf;

use mist_sdk::AppConfig;

/// Stable identifier of the Mist Linux application.
pub const APP_ID: &str = "io.github.vafu.mist";
/// Default OS keyring service namespace for the Mist Linux daemon.
pub const DEFAULT_SECRET_SERVICE: &str = APP_ID;
/// Well-known session bus name owned by `mistd`.
pub const BUS_NAME: &str = "io.github.vafu.Mist";
/// Root object exported by `mistd`.
pub const OBJECT_PATH: &str = "/io/github/vafu/Mist";
/// Versioned Mist D-Bus interface. Must match the literal in `zbus` macros.
pub const INTERFACE_NAME: &str = "io.github.vafu.Mist1";

/// MPRIS well-known bus name prefix.
pub const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
/// Object path shared by MPRIS players.
pub const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
/// MPRIS player interface name.
pub const MPRIS_PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";
/// MPRIS root interface name.
pub const MPRIS_ROOT_INTERFACE: &str = "org.mpris.MediaPlayer2";
/// Local fallback player identity when no remote player is exported.
pub const MPRIS_PLAYER_NAME: &str = "org.mpris.MediaPlayer2.mist";
/// Bus name prefix for remote players exported by `mistd`.
pub const MPRIS_REMOTE_PREFIX: &str = "org.mpris.MediaPlayer2.mist.";

/// Application name attached to notifications originated by `mistd`.
pub const NOTIFICATION_APP_NAME: &str = "Mist Linux";
/// Prefix of notification IDs originated by `mistd`.
pub const NOTIFICATION_ID_PREFIX: &str = "linux:";
/// Fallback display name when no kernel or environment hostname is available.
pub const FALLBACK_DISPLAY_NAME: &str = "Mist Linux";

/// Returns the state directory for the Linux daemon.
///
/// # Errors
///
/// Returns an error when neither `XDG_STATE_HOME` nor `HOME` is set.
pub fn state_directory() -> io::Result<PathBuf> {
    if let Some(path) = env::var_os("XDG_STATE_HOME") {
        return Ok(PathBuf::from(path).join("mist"));
    }
    let home = env::var_os("HOME").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "HOME is not set and XDG_STATE_HOME is unavailable",
        )
    })?;
    Ok(PathBuf::from(home).join(".local/state/mist"))
}

/// Returns the OS keyring service namespace for the daemon.
///
/// `MIST_SECRET_SERVICE` overrides [`DEFAULT_SECRET_SERVICE`].
#[must_use]
pub fn secret_namespace() -> String {
    env::var("MIST_SECRET_SERVICE").unwrap_or_else(|_| DEFAULT_SECRET_SERVICE.to_owned())
}

/// Builds the daemon's [`AppConfig`] from the environment.
///
/// # Errors
///
/// Returns an error when the state directory cannot be resolved.
pub fn app_config() -> io::Result<AppConfig> {
    let state = state_directory()?;
    Ok(AppConfig {
        app_id: APP_ID.to_owned(),
        secret_namespace: secret_namespace(),
        state_directory: state.to_string_lossy().into_owned(),
    })
}
