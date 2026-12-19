//! Keep the visible video surface awake on Wayland. GTK's session inhibit
//! does not reach compositors whose idle service listens to Wayland's
//! idle-inhibit protocol, so GTK remains the fallback when that protocol is
//! unavailable.

use std::fmt;

use gdk4_wayland::{WaylandDisplay, WaylandSurface, prelude::*};
use gtk4::prelude::*;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop, protocol::wl_registry,
};
use wayland_protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};

#[derive(Debug)]
pub(super) enum IdleError {
    DisplayClosed,
    MissingSurface,
    NonWaylandSurface,
    SurfaceNotReady,
    Flush {
        action: &'static str,
        source: wayland_client::backend::WaylandError,
    },
    Dispatch(wayland_client::DispatchError),
}

impl fmt::Display for IdleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DisplayClosed => write!(formatter, "Wayland display connection closed"),
            Self::MissingSurface => write!(formatter, "window has no surface"),
            Self::NonWaylandSurface => write!(formatter, "window surface is not Wayland"),
            Self::SurfaceNotReady => write!(formatter, "Wayland surface is not ready"),
            Self::Flush { action, source } => write!(formatter, "cannot {action}: {source}"),
            Self::Dispatch(source) => {
                write!(formatter, "cannot read Wayland idle registry: {source}")
            }
        }
    }
}

impl std::error::Error for IdleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DisplayClosed
            | Self::MissingSurface
            | Self::NonWaylandSurface
            | Self::SurfaceNotReady => None,
            Self::Flush { source, .. } => Some(source),
            Self::Dispatch(source) => Some(source),
        }
    }
}

#[derive(Default)]
struct State {
    manager_name: Option<u32>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == "zwp_idle_inhibit_manager_v1"
        {
            state.manager_name = Some(name);
        }
    }
}

delegate_noop!(State: ignore ZwpIdleInhibitManagerV1);
delegate_noop!(State: ignore ZwpIdleInhibitorV1);

pub(super) struct WaylandIdle {
    connection: Connection,
    queue: wayland_client::EventQueue<State>,
    state: State,
    registry: wl_registry::WlRegistry,
    manager: Option<ZwpIdleInhibitManagerV1>,
    inhibitor: Option<ZwpIdleInhibitorV1>,
}

impl WaylandIdle {
    /// Connect to the Wayland idle-inhibit protocol when available on `window`.
    pub(super) fn new(window: &gtk4::ApplicationWindow) -> Result<Option<Self>, IdleError> {
        let Some(surface) = window.surface() else {
            return Ok(None);
        };
        let Ok(display) = surface.display().downcast::<WaylandDisplay>() else {
            return Ok(None);
        };
        if !display.query_registry("zwp_idle_inhibit_manager_v1") {
            return Ok(None);
        }
        let Some(wl_display) = display.wl_display() else {
            return Ok(None);
        };
        let backend = wl_display
            .backend()
            .upgrade()
            .ok_or(IdleError::DisplayClosed)?;
        let connection = Connection::from_backend(backend);
        let queue = connection.new_event_queue();
        let registry = wl_display.get_registry(&queue.handle(), ());
        connection.flush().map_err(|source| IdleError::Flush {
            action: "query Wayland idle manager",
            source,
        })?;
        Ok(Some(Self {
            connection,
            queue,
            state: State::default(),
            registry,
            manager: None,
            inhibitor: None,
        }))
    }

    pub(super) fn is_active(&self) -> bool {
        self.inhibitor.is_some()
    }

    /// Processes only events already read by GDK; GTK never waits for a reply.
    pub(super) fn inhibit(&mut self, window: &gtk4::ApplicationWindow) -> Result<bool, IdleError> {
        if self.inhibitor.is_some() {
            return Ok(true);
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(IdleError::Dispatch)?;
        let manager = match self.manager.as_ref() {
            Some(manager) => manager,
            None => {
                let Some(name) = self.state.manager_name else {
                    return Ok(false);
                };
                self.manager
                    .insert(self.registry.bind::<ZwpIdleInhibitManagerV1, _, _>(
                        name,
                        1,
                        &self.queue.handle(),
                        (),
                    ))
            }
        };
        let surface = window
            .surface()
            .ok_or(IdleError::MissingSurface)?
            .downcast::<WaylandSurface>()
            .map_err(|_| IdleError::NonWaylandSurface)?;
        let wl_surface = surface.wl_surface().ok_or(IdleError::SurfaceNotReady)?;
        let inhibitor = manager.create_inhibitor(&wl_surface, &self.queue.handle(), ());
        self.inhibitor = Some(inhibitor);
        if let Err(source) = self.connection.flush() {
            self.release();
            return Err(IdleError::Flush {
                action: "activate Wayland idle inhibition",
                source,
            });
        }
        Ok(true)
    }

    /// Drop any active Wayland idle inhibitor and flush the release request.
    pub(super) fn release(&mut self) {
        if let Some(inhibitor) = self.inhibitor.take() {
            inhibitor.destroy();
            if let Err(error) = self.connection.flush() {
                crate::applog!("idle inhibit: cannot release Wayland inhibitor: {error}");
            }
        }
    }
}

impl Drop for WaylandIdle {
    fn drop(&mut self) {
        self.release();
        if let Some(manager) = self.manager.take() {
            manager.destroy();
        }
        if let Err(error) = self.connection.flush() {
            crate::applog!("idle inhibit: cannot flush Wayland teardown: {error}");
        }
    }
}
