//! The desktop's light or dark preference on Linux, which winit does not report: the settings
//! portal's `color-scheme`, read once and then watched on a thread of its own.

use std::future::poll_fn;

use ashpd::desktop::settings::{ColorScheme, Settings};
use ashpd::zbus::export::futures_core::Stream;
use sonicterm_cfg::theme::Appearance;
use winit::event_loop::EventLoopProxy;

use crate::app::UserEvent;

/// The appearance `scheme` asks for. GNOME writes no preference for its light style, so only an
/// explicit dark preference is dark.
fn appearance_of(scheme: ColorScheme) -> Appearance {
    match scheme {
        ColorScheme::PreferDark => Appearance::Dark,
        ColorScheme::PreferLight | ColorScheme::NoPreference => Appearance::Light,
    }
}

/// Post the desktop's appearance to `proxy` now and after every change. Returns whether the watch
/// started; a desktop without the portal ends it, and the theme stays as it is.
pub(super) fn watch(proxy: EventLoopProxy<UserEvent>) -> bool {
    std::thread::Builder::new()
        .name("sonicterm-appearance".into())
        .spawn(move || {
            if let Err(error) = async_io::block_on(follow(&proxy)) {
                tracing::debug!(target: "sonicterm_app::app", %error, "no desktop appearance");
            }
        })
        .is_ok()
}

/// Report until the event loop or the portal is gone.
async fn follow(proxy: &EventLoopProxy<UserEvent>) -> ashpd::Result<()> {
    let settings = Settings::new().await?;
    // Listening starts before the first read, so a change between the two is not missed.
    let mut changes = std::pin::pin!(settings.receive_color_scheme_changed().await?);
    let mut scheme = Some(settings.color_scheme().await?);
    while let Some(present) = scheme {
        let event = UserEvent::SystemAppearanceChanged(appearance_of(present));
        if proxy.send_event(event).is_err() {
            // When: send_event fails, the event loop is gone and nothing needs the next change.
            break;
        }
        scheme = poll_fn(|context| changes.as_mut().poll_next(context)).await;
    }
    Ok(())
}
