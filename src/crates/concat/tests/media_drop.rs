// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! A fast video drop may have just one mouse move before release.
#![recursion_limit = "1024"]

use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};
use std::cell::RefCell;
use std::rc::Rc;

mod fixture {
    slint::slint! {
        #[edition = "1.19"]
        import { MediaCard, MediaKind } from "../ui/workspace/media-pane.slint";
        import { Lanes } from "../ui/timeline/lanes.slint";
        import { Payload } from "../ui/util.slint";
        export { Payload }
        export component Desktop inherits Window {
            callback place(string, float, length);
            MediaCard { x: 14px; y: 18px; width: 115px; height: 92px;
                        item: {id: 8, name: "clip", kind: MediaKind.video}; }
            Lanes { x: 190px; y: 150px; width: 430px; height: 230px;
                    scroll-left: 2; track-scroll: 20px;
                    dropped(name, at, row) => { root.place(name, at, row); } }
        }
    }
}
use fixture::*;

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn video_drop_uses_lane_coordinates_and_ignores_the_ruler() {
    let window = MinimalSoftwareWindow::new(Default::default());
    slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
    let ui = Desktop::new().unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    ui.on_place(move |name, at, row| log.borrow_mut().push((name.to_string(), at, row)));
    ui.global::<Payload>().set_local_video(true);
    ui.show().unwrap();
    window.set_size(PhysicalSize::new(640, 400));
    let frame = || {
        let mut pixels = vec![Rgb8Pixel::default(); 640 * 400];
        slint::platform::update_timers_and_animations();
        ui.window().request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut pixels, 640);
        });
    };
    frame();
    let drag = |x, y| {
        let start = LogicalPosition::new(50., 44.);
        let button = PointerEventButton::Left;
        let position = LogicalPosition::new(x, y);
        for event in [
            WindowEvent::PointerMoved { position: start },
            WindowEvent::PointerPressed {
                position: start,
                button,
            },
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerReleased { position, button },
        ] {
            ui.window().dispatch_event(event);
        }
        frame();
        frame();
    };
    drag(50., 44.);
    drag(211., 160.);
    drag(186., 202.);
    assert!(events.borrow().is_empty());
    drag(210., 200.);
    assert_eq!(&*events.borrow(), &[("media:8".into(), 3., 42.)]);
}
