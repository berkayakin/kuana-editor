//! System notifications are GPUI's (`App::show_system_notification`); what's
//! left here is asking for them at the right moment. On macOS the system asks
//! the user once whether Kuana may notify. GPUI asks with the first
//! notification, which comes while the user is elsewhere and is lost until
//! they answer, so Kuana asks earlier, when the user is there (`prepare`).

/// Asks the system's permission to notify where it asks (macOS, once ever):
/// call it when the user is there to answer, before the first notification.
pub fn prepare() {
    imp::prepare();
}

#[cfg(target_os = "macos")]
mod imp {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSBundle, NSError};
    use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};

    pub fn prepare() {
        // The framework throws outside an app bundle (a development build run
        // from a terminal); GPUI posts nothing there either.
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return;
        }
        let answered = RcBlock::new(|_granted: Bool, _error: *mut NSError| {});
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &answered);
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn prepare() {}
}
