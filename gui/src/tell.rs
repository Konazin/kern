//! Notices of the system, for whoever is looking at another window.

use std::path::Path;
use std::thread;

/// Shows a notice. Without anything to show it, nothing happens.
pub fn tell(data: &Path, title: String, text: String) {
    let icon = data.join("kern.png");
    if !icon.exists() {
        let _ = std::fs::write(&icon, include_bytes!("../ui/kern.png"));
    }
    // The system may take a while to answer.
    thread::spawn(move || drop(show(&title, &text, &icon)));
}

#[cfg(target_os = "linux")]
fn show(title: &str, text: &str, icon: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use std::collections::HashMap;
    use zbus::zvariant::Value;

    const NAME: &str = "org.freedesktop.Notifications";
    // Some desktops read the text as HTML.
    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (icon, buttons, hints) = (icon.to_string_lossy(), Vec::<&str>::new(), HashMap::<&str, Value>::new());
    let notice = ("Kern", 0u32, icon.as_ref(), title, text.as_str(), buttons, hints, -1i32);
    zbus::blocking::Connection::session()?.call_method(
        Some(NAME),
        "/org/freedesktop/Notifications",
        Some(NAME),
        "Notify",
        &notice,
    )?;
    Ok(())
}

#[cfg(windows)]
fn show(title: &str, text: &str, _icon: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use tauri_winrt_notification::Toast;

    // Without an installer Kern has no name of its own for Windows.
    Toast::new(Toast::POWERSHELL_APP_ID).title(title).text1(text).show()?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn show(_title: &str, _text: &str, _icon: &Path) -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}
