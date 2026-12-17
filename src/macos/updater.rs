use objc2::{
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSBundle, NSString};

// All windows use the same controller, created on the AppKit thread after launch.
thread_local! {
    static CONTROLLER: Option<Retained<AnyObject>> = load();
}

pub fn configured() -> bool {
    static CONFIGURED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let bundle = NSBundle::mainBundle();
        ["SUFeedURL", "SUPublicEDKey"].iter().all(|key| {
            bundle
                .objectForInfoDictionaryKey(&NSString::from_str(key))
                .and_then(|value| value.downcast::<NSString>().ok())
                .is_some_and(|value| !value.is_empty())
        })
    });
    *CONFIGURED
}

pub fn start() {
    CONTROLLER.with(|_| {});
}

fn load() -> Option<Retained<AnyObject>> {
    let frameworks = NSBundle::mainBundle().privateFrameworksPath()?;
    let path = NSString::from_str(&format!("{frameworks}/Sparkle.framework"));
    let framework = NSBundle::bundleWithPath(&path)?;
    // SAFETY: Load the signed framework embedded in Facet's own bundle.
    if let Err(error) = unsafe { framework.loadAndReturnError() } {
        eprintln!("facet: could not load Sparkle: {error}");
        return None;
    }
    let class = AnyClass::get(c"SPUStandardUpdaterController")?;
    // SAFETY: Sparkle's standard controller starts automatically with both delegates nil.
    unsafe {
        let controller: Allocated<AnyObject> = msg_send![class, alloc];
        msg_send![controller, initWithUpdaterDelegate: None::<&AnyObject>, userDriverDelegate: None::<&AnyObject>]
    }
}

pub fn check() {
    CONTROLLER.with(|controller| {
        if let Some(controller) = controller {
            // SAFETY: AppKit menu action on the main thread with an optional sender.
            unsafe {
                let _: () = msg_send![&**controller, checkForUpdates: None::<&AnyObject>];
            }
        } else {
            super::alert("Couldn’t check for updates", "Sparkle could not start.");
        }
    });
}
