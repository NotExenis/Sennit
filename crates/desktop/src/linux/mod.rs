pub mod outputs;
pub mod portal;
pub mod shortcut;
pub mod x11;

use ashpd::zbus;
use std::collections::HashMap;

/// A connection to the portals on which the app has said its name, so dialogs can show it. That
/// can only be done before anything else is asked, and fails harmlessly without an installed
/// desktop entry. (`ashpd` has a call for this, but refuses names without a dot.)
async fn bus() -> zbus::Result<zbus::Connection> {
    let bus = zbus::Connection::session().await?;
    let options: HashMap<&str, zbus::Variant> = HashMap::new();
    let _ = bus
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.host.portal.Registry"),
            "Register",
            &("sennit", options),
        )
        .await;
    Ok(bus)
}
