//! Asks the Wayland compositor how large the whole desktop is, in the same units the portal
//! places its screens in. The portal's screenshot shows all of it, also screens not shared.
use std::collections::HashMap;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_output::WlOutput, wl_registry::WlRegistry};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{Event, ZxdgOutputV1},
};

#[derive(Default)]
struct Outputs {
    /// Position and size per output.
    list: HashMap<usize, (i32, i32, i32, i32)>,
}

/// Left, top, right and bottom of the desktop.
pub fn desktop_bounds() -> Option<(i32, i32, i32, i32)> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Outputs>(&connection).ok()?;
    let handle = queue.handle();
    let manager: ZxdgOutputManagerV1 = globals.bind(&handle, 1..=3, ()).ok()?;
    let mut outputs = Outputs::default();
    let names = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| (g.name, g.version))
            .collect::<Vec<_>>()
    });
    for (i, (name, version)) in names.into_iter().enumerate() {
        let output: WlOutput = globals.registry().bind(name, version.min(2), &handle, ());
        manager.get_xdg_output(&output, &handle, i);
    }
    queue.roundtrip(&mut outputs).ok()?;
    let all = outputs.list.values().filter(|o| o.2 > 0 && o.3 > 0);
    all.map(|&(x, y, w, h)| (x, y, x + w, y + h))
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

impl Dispatch<ZxdgOutputV1, usize> for Outputs {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: Event,
        output: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let o = state.list.entry(*output).or_default();
        match event {
            Event::LogicalPosition { x, y } => (o.0, o.1) = (x, y),
            Event::LogicalSize { width, height } => (o.2, o.3) = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Outputs {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Outputs: ignore WlOutput);
delegate_noop!(Outputs: ignore ZxdgOutputManagerV1);
