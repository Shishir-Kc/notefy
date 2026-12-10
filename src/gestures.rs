//! Touchpad pinch on Wayland: winit only passes it on macOS, so a thread listens on the app's own
//! Wayland connection (pointer-gestures protocol). `take_pinch` hands the zoom to the PDF pane.
//! On a touchscreen, and Ctrl+scroll everywhere, egui's own `zoom_delta` does the job. No UI.

use std::sync::atomic::{AtomicU32, Ordering};

/// Zoom pinched since the last `take_pinch`, as f32 bits (1.0 = none).
static PINCH: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// The zoom pinched since last time (1.0 = none).
pub fn take_pinch() -> f32 {
    f32::from_bits(PINCH.swap(1.0_f32.to_bits(), Ordering::Relaxed))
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
    use eframe::egui;
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_pointer::WlPointer, wl_registry::WlRegistry, wl_seat};
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
    use wayland_protocols::wp::pointer_gestures::zv1::client::{
        zwp_pointer_gesture_pinch_v1::{self as pinch, ZwpPointerGesturePinchV1},
        zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
    };

    struct State {
        ctx: egui::Context,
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
        let display = h.display.as_ptr() as usize;
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            // Safety: winit's display lives as long as the app.
            let backend = unsafe {
                wayland_backend::client::Backend::from_foreign_display(display as *mut _)
            };
            let conn = Connection::from_backend(backend);
            let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
                return;
            };
            let qh = queue.handle();
            // no gestures on this compositor: Ctrl+scroll still zooms
            let Ok(gestures) = globals.bind(&qh, 1..=1, ()) else {
                return;
            };
            let Ok(_seat) = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ()) else {
                return;
            };
            let mut state = State {
                ctx,
                gestures,
                pointer: None,
                last: 1.0,
            };
            while queue.blocking_dispatch(&mut state).is_ok() {}
            // the app is closing: winit may have freed the display, so destroying our
            // objects on it would crash. The process ends anyway.
            std::mem::forget((state, queue, conn, globals, qh, _seat));
        });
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
                    super::take_pinch(); // one left from a pinch nobody used
                }
                pinch::Event::Update { scale, .. } if scale > 0.0 => {
                    super::add_pinch((scale / s.last) as f32);
                    s.last = scale;
                    s.ctx.request_repaint();
                }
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
        super::take_pinch();
        super::add_pinch(2.0);
        super::add_pinch(1.5);
        assert_eq!(super::take_pinch(), 3.0);
        assert_eq!(super::take_pinch(), 1.0);
    }
}
