use std::ffi::CStr;
use std::path::PathBuf;
use std::sync::OnceLock;

use objc2::MainThreadMarker;
use objc2::ffi;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObjectProtocol, ProtocolObject, Sel};
use objc2::sel;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameDarkAqua, NSApplication, NSColor, NSColorSpace, NSPasteboard,
    NSPasteboardTypeString,
};
use objc2_foundation::{NSActivityOptions, NSArray, NSProcessInfo, NSString, NSURL};

type OnOpen = Box<dyn Fn(Vec<PathBuf>) + Send + Sync>;

static ON_OPEN: OnceLock<OnOpen> = OnceLock::new();

/// The class winit makes for the application delegate (winit 0.30).
const DELEGATE_CLASS: &CStr = c"WinitApplicationDelegate";

/// Call `on_open` with the paths of files the person opens in Patina from
/// Finder or the Dock, and with the `patina://` links they follow in a
/// browser, whole: AppKit sends them to the application delegate as
/// `application:openURLs:`, which winit's delegate does not implement, so
/// this adds that method to it.
///
/// Call it after the winit event loop exists (the delegate class is made
/// then) and before it runs, so files that launched the app arrive too.
/// Returns false if the delegate class is not there or already has the
/// method; then files opened from Finder only start the app.
pub fn install_open_files_handler(on_open: OnOpen) -> bool {
    if ON_OPEN.set(on_open).is_err() {
        return false;
    }
    let Some(class) = AnyClass::get(DELEGATE_CLASS) else {
        return false;
    };
    let types = c"v@:@@";
    let imp: extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>) = open_urls;
    // SAFETY: `imp` has the signature that `types` describes (void return;
    // self, _cmd, then two objects) and that AppKit calls
    // `application:openURLs:` with. class_addMethod only adds the method
    // when the class does not have one already.
    #[allow(unsafe_code)]
    let added = unsafe {
        let imp: Imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>),
            Imp,
        >(imp);
        ffi::class_addMethod(
            class as *const AnyClass as *mut AnyClass,
            sel!(application:openURLs:),
            imp,
            types.as_ptr(),
        )
    };
    added.as_bool()
}

extern "C-unwind" fn open_urls(
    _this: &AnyObject,
    _cmd: Sel,
    _app: &AnyObject,
    urls: &NSArray<NSURL>,
) {
    let paths: Vec<PathBuf> = urls
        .iter()
        .filter_map(|u| {
            if u.isFileURL() {
                u.path()
            } else {
                u.absoluteString()
            }
        })
        .map(|p| PathBuf::from(p.to_string()))
        .collect();
    if let Some(f) = ON_OPEN.get()
        && !paths.is_empty()
    {
        f(paths);
    }
}

/// The plain text on the general pasteboard, if there is any.
pub fn pasteboard_text() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    // SAFETY: NSPasteboardTypeString is an immutable string constant that
    // AppKit defines for the life of the process.
    #[allow(unsafe_code)]
    let kind = unsafe { NSPasteboardTypeString };
    pb.stringForType(kind).map(|s| s.to_string())
}

/// A number that goes up each time any app puts something on the general
/// pasteboard.
pub fn pasteboard_change_count() -> i64 {
    NSPasteboard::generalPasteboard().changeCount() as i64
}

/// The accent colour chosen in System Settings > Appearance, in sRGB.
pub fn accent_color() -> Option<[u8; 3]> {
    let c = NSColor::controlAccentColor();
    let c = c.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let ch = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some([
        ch(c.redComponent()),
        ch(c.greenComponent()),
        ch(c.blueComponent()),
    ])
}

/// Give the whole app the dark appearance, so the native parts (menus,
/// file dialogs, alerts, the title bar's buttons) match Patina's dark
/// window. Does nothing off the main thread.
pub fn use_dark_appearance() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // SAFETY: NSAppearanceNameDarkAqua is an immutable string constant that
    // AppKit defines for the life of the process.
    #[allow(unsafe_code)]
    let name = unsafe { NSAppearanceNameDarkAqua };
    let dark = NSAppearance::appearanceNamed(name);
    NSApplication::sharedApplication(mtm).setAppearance(dark.as_deref());
}

/// Work that somebody started is under way, until this is dropped: macOS
/// does not slow the app down (App Nap) while its window is hidden or the
/// screen is locked. The Mac may still go to sleep by itself.
pub struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: the token is never looked into, only handed back to
// `endActivity:`. NSProcessInfo takes calls from any thread, and retaining
// and releasing an object is safe on any.
#[allow(unsafe_code)]
unsafe impl Send for Activity {}

impl Activity {
    /// `reason` shows in the system's own tools, such as `pmset -g assertions`.
    pub fn begin(reason: &str) -> Self {
        Self(
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
                &NSString::from_str(reason),
            ),
        )
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        // SAFETY: the token came from `beginActivityWithOptions:reason:` and
        // is ended once, here.
        #[allow(unsafe_code)]
        unsafe {
            NSProcessInfo::processInfo().endActivity(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Activity;

    #[test]
    fn an_activity_begins_and_ends_on_different_threads() {
        let a = Activity::begin("Patina's test");
        let b = Activity::begin("Patina's other test");
        std::thread::spawn(move || drop(a)).join().unwrap();
        drop(b);
    }
}
