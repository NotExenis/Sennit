pub mod apps;
pub mod outputs;
pub mod portal;
pub mod shortcut;
mod windows;
pub mod x11;

use ashpd::zbus;
use futures_lite::future::block_on;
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

/// A bus that is asked one thing at a time.
struct Bus(zbus::Connection);

impl Bus {
    fn session() -> zbus::Result<Self> {
        block_on(zbus::Connection::session()).map(Self)
    }

    /// Asks `to` (a name on the bus and a path in it) and reads the answer.
    fn ask<B, R>(
        &self,
        to: (&str, &str),
        interface: &str,
        method: &str,
        body: &B,
    ) -> zbus::Result<R>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        let answer = self
            .0
            .call_method(Some(to.0), to.1, Some(interface), method, body);
        block_on(answer)?.body().deserialize()
    }
}
