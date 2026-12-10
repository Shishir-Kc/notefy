//! Touchpad pinch on Wayland: winit only passes it on macOS, so we listen for it on winit's own
//! Wayland connection (pointer-gestures protocol). winit reads the socket and the UI thread
//! dispatches our events in `take_pinch`: one reader only (a second reading thread crashed the
//! app). On a touchscreen, and Ctrl+scroll everywhere, egui's own `zoom_delta` does the job. No UI.

use eframe::egui;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Zoom pinched since the last `take_pinch`, as f32 bits (1.0 = none).
static PINCH: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// Fingers down in a pinch: draw every frame until it ends.
static PINCHING: AtomicBool = AtomicBool::new(false);
/// Is a listener set up (Wayland with pointer gestures)?
static LISTENING: AtomicBool = AtomicBool::new(false);

/// The zoom pinched since last time (1.0 = none).
pub fn take_pinch(ctx: &egui::Context) -> f32 {
    #[cfg(target_os = "linux")]
    wayland::dispatch();
    if PINCHING.load(Ordering::Relaxed) {
        ctx.request_repaint();
    }
    f32::from_bits(PINCH.swap(1.0_f32.to_bits(), Ordering::Relaxed))
}

/// Can a pinch arrive? Then a view that zooms must look for one now and then: winit doesn't
/// wake the app for events it doesn't know.
pub fn listening() -> bool {
    LISTENING.load(Ordering::Relaxed)
}

/// Multiply the pending zoom by `k`.
fn add_pinch(k: f32) {
    let _ = PINCH.try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
        Some((f32::from_bits(b) * k).to_bits())
    });
}

/// Listen for pinches if the window is on Wayland; does nothing elsewhere.
#[cfg(not(target_os = "linux"))]
pub fn start(_: &eframe::CreationContext<'_>) {}

#[cfg(target_os = "linux")]
pub use wayland::start;

#[cfg(target_os = "linux")]
mod wayland {
    use super::Ordering;
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    use std::sync::Mutex;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_pointer::WlPointer, wl_registry::WlRegistry, wl_seat};
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop};
    use wayland_protocols::wp::pointer_gestures::zv1::client::{
        zwp_pointer_gesture_pinch_v1::{self as pinch, ZwpPointerGesturePinchV1},
        zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
    };

    /// Our queue and its state. Never dropped: at exit winit may free the display first, and
    /// destroying our objects on it then crashes.
    static LISTENER: Mutex<Option<(EventQueue<State>, State)>> = Mutex::new(None);

    struct State {
        gestures: ZwpPointerGesturesV1,
        /// Our own pointer on the seat, made once it has one (its events are ignored).
        pointer: Option<WlPointer>,
        /// The pinch's scale at the last update (the protocol's is since its start).
        last: f64,
    }

    pub fn start(cc: &eframe::CreationContext<'_>) {
        let Ok(RawDisplayHandle::Wayland(h)) = cc.display_handle().map(|d| d.as_raw()) else {
            return; // X11 or no window
        };
        // Safety: winit's display lives as long as the app.
        let backend = unsafe {
            wayland_backend::client::Backend::from_foreign_display(h.display.as_ptr().cast())
        };
        let conn = Connection::from_backend(backend);
        // the round trips read the socket, safe here: winit's own thread is running this
        let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
            return;
        };
        let qh = queue.handle();
        // no gestures on this compositor: Ctrl+scroll still zooms
        let Ok(gestures) = globals.bind(&qh, 1..=1, ()) else {
            return;
        };
        if globals
            .bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ())
            .is_err()
        {
            return;
        }
        let mut state = State {
            gestures,
            pointer: None,
            last: 1.0,
        };
        let _ = queue.roundtrip(&mut state); // the seat's pointer
        *LISTENER.lock().unwrap_or_else(|e| e.into_inner()) = Some((queue, state));
        super::LISTENING.store(true, Ordering::Relaxed);
    }

    /// Handle the pinch events winit has read since last time.
    pub fn dispatch() {
        if let Some((queue, state)) = LISTENER.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = queue.dispatch_pending(state);
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for State {
        fn event(
            s: &mut Self,
            seat: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(c),
            } = event
                && c.contains(wl_seat::Capability::Pointer)
                && s.pointer.is_none()
            {
                let pointer = seat.get_pointer(qh, ());
                s.gestures.get_pinch_gesture(&pointer, qh, ());
                s.pointer = Some(pointer);
            }
        }
    }

    impl Dispatch<ZwpPointerGesturePinchV1, ()> for State {
        fn event(
            s: &mut Self,
            _: &ZwpPointerGesturePinchV1,
            event: pinch::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                pinch::Event::Begin { .. } => {
                    s.last = 1.0;
                    super::PINCH.store(1.0_f32.to_bits(), Ordering::Relaxed);
                    super::PINCHING.store(true, Ordering::Relaxed);
                }
                pinch::Event::Update { scale, .. } if scale > 0.0 => {
                    super::add_pinch((scale / s.last) as f32);
                    s.last = scale;
                }
                pinch::Event::End { .. } => super::PINCHING.store(false, Ordering::Relaxed),
                _ => {}
            }
        }
    }

    impl Dispatch<WlRegistry, GlobalListContents> for State {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wayland_client::protocol::wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    delegate_noop!(State: ignore WlPointer);
    delegate_noop!(State: ZwpPointerGesturesV1);
}

#[cfg(test)]
mod tests {
    #[test]
    fn pinches_multiply_and_are_taken_once() {
        let ctx = super::egui::Context::default();
        super::take_pinch(&ctx);
        super::add_pinch(2.0);
        super::add_pinch(1.5);
        assert_eq!(super::take_pinch(&ctx), 3.0);
        assert_eq!(super::take_pinch(&ctx), 1.0);
    }
}
