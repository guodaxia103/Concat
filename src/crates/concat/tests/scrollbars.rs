// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Exercise the same scrollbar primitives used by the editor, with no OS window.
use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};
use std::rc::Rc;

slint::slint! {
    #[edition = "1.19"]
    import { FlickScrollbar, ThinHScrollbar } from "../ui/primitives/scrollbar.slint";
    export component ScrollFixture inherits Window {
        background: #15171a;
        in-out property <length> scroll-y;
        in-out property <length> scroll-x;
        in property <length> extent: 400px;
        FlickScrollbar {
            x: parent.width - self.width;
            y: 0;
            height: 100px;
            content: root.extent;
            content-y <=> root.scroll-y;
        }
        ThinHScrollbar {
            x: 0;
            y: parent.height - self.height;
            width: 100px;
            content: root.extent;
            viewport: self.width;
            offset: root.scroll-x;
            scrolled(to) => { root.scroll-x = to; }
        }
    }
}

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn shared_scrollbars_expand_to_the_edge_drag_and_hide_when_content_fits() {
    let window = MinimalSoftwareWindow::new(Default::default());
    slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
    let fixture = ScrollFixture::new().unwrap();
    fixture.show().unwrap();
    let dispatch = |event| fixture.window().dispatch_event(event);
    dispatch(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
    window.set_size(PhysicalSize::new(180, 180));
    let draw = || {
        slint::platform::update_timers_and_animations();
        let mut pixels = vec![Rgb8Pixel::default(); 180 * 180];
        fixture.window().request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 180);
        });
        pixels
    };
    let mark = |horizontal: bool| {
        let pixels = draw();
        (160..180)
            .filter(|&i| {
                let p = if horizontal {
                    pixels[i * 180 + 16]
                } else {
                    pixels[16 * 180 + i]
                };
                p != pixels[0]
            })
            .collect::<Vec<_>>()
    };
    for horizontal in [false, true] {
        let at = |n| {
            if horizontal {
                LogicalPosition::new(n, 118.)
            } else {
                LogicalPosition::new(118., n)
            }
        };
        let offset = || {
            if horizontal {
                fixture.get_scroll_x()
            } else {
                -fixture.get_scroll_y()
            }
        };
        let idle = mark(horizontal);
        assert!((3..=4).contains(&idle.len()));
        assert!(idle.last().unwrap() < &179);
        dispatch(WindowEvent::PointerMoved { position: at(10.) });
        assert_eq!(mark(horizontal), (174..180).collect::<Vec<_>>());
        assert_eq!(offset(), 0.);
        dispatch(WindowEvent::PointerScrolled {
            position: at(10.),
            delta_x: 0.,
            delta_y: -20.,
        });
        assert_eq!(offset(), 20.);
        draw();
        dispatch(WindowEvent::PointerPressed {
            position: at(10.),
            button: PointerEventButton::Left,
        });
        dispatch(WindowEvent::PointerMoved { position: at(98.) });
        dispatch(WindowEvent::PointerReleased {
            position: at(98.),
            button: PointerEventButton::Left,
        });
        assert_eq!(offset(), 300.);
        dispatch(WindowEvent::PointerExited);
    }
    fixture.set_extent(100.);
    assert!(mark(false).is_empty());
    assert!(mark(true).is_empty());
}
