// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Exercise the real desktop text inspector in a narrow pane.
#![recursion_limit = "1024"]

use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

mod fixture {
    slint::slint! {
        #[edition = "1.19"]
        import { ClipField } from "../ui/timeline/model.slint";
        import { ConfigPane } from "../ui/workspace/config-pane.slint";
        import { PaneHeader } from "../ui/workspace/pane.slint";
        import { Theme } from "../ui/theme/theme.slint";
        import { Look } from "../ui/inspector/look-panel.slint";
        import { FontSearch } from "../ui/inspector/font-picker.slint";
        import { I18n } from "../ui/i18n.slint";
        export { Look, FontSearch, I18n }
        export component Desktop inherits Window {
            callback font(string);
            callback size(float);
            in property <int> canvas-height: 1920;
            in property <string> content: "剪辑一条";
            in property <bool> reference;
            ConfigPane {
                width: parent.width;
                height: parent.height;
                selected: {present: true, kind: text, id: "caption", content: root.content,
                    frame-width: 1080, frame-height: root.canvas-height, font-family: "Arial", font-size: 80.0 / root.canvas-height, scale: 1, text-opacity: 1, line-height: 1.2, fill: #fff};
                clip-set-text(field, value) => { root.font(value); }
                clip-set(field, value) => {
                    if (field == ClipField.font-size) { root.size(value); }
                }
            }
            if root.reference: PaneHeader {
                background: Theme.panel;
                title: I18n.t("common.text");
                y: 0px;
            }
        }
    }
}
use fixture::*;

struct Headless(Rc<MinimalSoftwareWindow>, Rc<Cell<u64>>);

impl Platform for Headless {
    fn duration_since_start(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.1.get())
    }

    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn caption_inspector_switches_pages_and_applies_a_font_without_changing_the_words() {
    let window = MinimalSoftwareWindow::new(Default::default());
    let clock = Rc::new(Cell::new(1000));
    slint::platform::set_platform(Box::new(Headless(window.clone(), clock.clone()))).unwrap();
    let ui = Desktop::new().unwrap();
    let labels: serde_json::Value =
        serde_json::from_str(include_str!("../locales/zh-Hans.json")).unwrap();
    let plain = labels.clone();
    ui.global::<I18n>()
        .on_lookup(move |_, key| plain[key.as_str()].as_str().unwrap_or("").into());
    ui.global::<I18n>().on_lookup1(move |_, key, arg| {
        labels[key.as_str()]
            .as_str()
            .unwrap_or("")
            .replace("{0}", &arg)
            .into()
    });
    let look = ui.global::<Look>();
    look.set_caption_lane(true);
    look.set_all_captions(true);
    let scope = Rc::new(Cell::new(None));
    let changed = scope.clone();
    look.on_caption_scope(move |all| changed.set(Some(all)));
    let size = Rc::new(Cell::new(0.08));
    let resized = size.clone();
    ui.on_size(move |value| resized.set(value));
    let font = Rc::new(RefCell::new(String::new()));
    let picked = font.clone();
    ui.on_font(move |family| *picked.borrow_mut() = family.to_string());
    ui.global::<FontSearch>()
        .set_matches(slint::ModelRc::new(slint::VecModel::from(vec![
            "Arial".into(),
            "Microsoft YaHei".into(),
            "SimSun".into(),
        ])));
    let opened = Rc::new(Cell::new(false));
    let styled = opened.clone();
    look.on_shown(move || styled.set(true));
    ui.show().unwrap();
    window.set_size(PhysicalSize::new(294, 660));
    let draw = || {
        let mut pixels = vec![Rgb8Pixel::default(); 294 * 660];
        slint::platform::update_timers_and_animations();
        ui.window().request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 294);
        });
        pixels
    };
    let click = |x, y| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        for event in [
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerPressed { position, button },
            WindowEvent::PointerReleased { position, button },
            WindowEvent::PointerExited,
        ] {
            ui.window().dispatch_event(event);
        }
        draw();
    };
    // Compare the title area with Preview's header using the same label.
    // Exclude the rounded corners and the pane switcher.
    let inspector = draw();
    ui.set_reference(true);
    let reference = draw();
    for row in 8..44 {
        let title = (294 * row + 10)..(294 * row + 100);
        assert_eq!(
            inspector[title.clone()],
            reference[title],
            "title row {row}"
        );
    }
    ui.set_reference(false);
    draw();
    assert!(
        !opened.get(),
        "the preset shelf must not displace the editor"
    );
    // One key step in the numeric field is one output pixel, not 0.5%.
    click(222., 174.);
    let key = slint::platform::Key::UpArrow.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: slint::platform::Key::UpArrow.into(),
    });
    draw();
    assert!((size.get() * 1920.0 - 81.0).abs() < 0.001, "{}", size.get());
    // 294px pane, 14px margins, 60px label, 12px gap and 68px field.
    // The 126px rail has a 6px thumb inset at both ends.
    let pixels = || size.get() * ui.get_canvas_height() as f32;
    for height in [720, 1080, 3840, 1920] {
        ui.set_canvas_height(height);
        draw();
        let h = height as f32;
        let min = (h * 0.01).ceil();
        let max = (h * 0.5).floor();
        for expected in [min, (h * 0.09).round(), 500_f32.min(max), max] {
            let x = 80.0 + (expected - min) / (max - min) * 114.0;
            clock.set(clock.get() + 1000);
            click(x, 174.);
            assert!(
                (pixels() - expected).abs() < 0.001,
                "height {h}, x {x}: {}",
                pixels()
            );
        }
    }
    // One held gesture can reach both ends. A double click restores 9% of
    // frame height, the document default, regardless of the drag range.
    clock.set(clock.get() + 1000);
    let button = PointerEventButton::Left;
    let position = LogicalPosition::new(76., 174.);
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    assert!((pixels() - 20.).abs() < 0.001);
    let position = LogicalPosition::new(198., 174.);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    assert!((pixels() - 960.).abs() < 0.001);
    let position = LogicalPosition::new(118., 174.);
    for delay in [1000, 100] {
        clock.set(clock.get() + delay);
        slint::platform::update_timers_and_animations();
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    }
    assert!((pixels() - 173.).abs() < 0.001, "reset: {}", pixels());
    click(263., 639.);
    assert_eq!(scope.get(), Some(false));
    click(147., 71.);
    click(145., 207.);
    assert_eq!(font.borrow().as_str(), "Microsoft YaHei");
    click(205., 71.);
    assert!(opened.get());
    click(33., 71.);
    click(262., 71.);
    scope.set(None);
    click(263., 639.);
    assert_eq!(scope.get(), Some(false), "motion also supports lane scope");
    click(90., 71.);
    assert_eq!(ui.get_content(), "剪辑一条");
    // The compact desktop inspector must keep a draggable rail, too.
    window.set_size(PhysicalSize::new(246, 660));
    clock.set(clock.get() + 1000);
    draw();
    click(84., 174.);
    let low = pixels();
    clock.set(clock.get() + 1000);
    click(139., 174.);
    assert!(pixels() > low, "compact rail did not move");
}
