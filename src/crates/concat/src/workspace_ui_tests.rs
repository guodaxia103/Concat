// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Hit the real App -> TitleBar and App -> Workspace -> Seat routes. Only the
//! host side of the globals is replaced, so a missing binding fails the test.

use crate::ui::{
    App, Editor, Focus, I18n, KaiPai, Library, MediaCrumb, MediaItemData, PaneKind, Payload,
    SeatBox, Sounds, TextCardData, TextShelf,
};
use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{
    ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, Rgb8Pixel, SharedString, VecModel,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

struct Desktop {
    app: App,
    window: Rc<MinimalSoftwareWindow>,
}

impl Desktop {
    fn new() -> Self {
        let window = MinimalSoftwareWindow::new(Default::default());
        slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
        let app = App::new().unwrap();
        // Keep measurements independent of the system font and locale.
        app.global::<I18n>()
            .on_lookup(|_, _| SharedString::default());
        let weak = app.as_weak();
        app.global::<Focus>()
            .on_release(move || weak.unwrap().invoke_blur());
        app.global::<Editor>().set_layout_available(true);
        app.set_on_start(false);
        app.show().unwrap();
        window.set_size(PhysicalSize::new(1000, 800));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let desktop = Self { app, window };
        desktop.seat(600.);
        desktop
    }

    fn seat(&self, width: f32) {
        self.app.global::<Editor>().set_media_available(true);
        self.app
            .global::<Editor>()
            .set_seats(ModelRc::from([SeatBox {
                kind: PaneKind::Media,
                width,
                height: 740.,
                ..Default::default()
            }]));
        self.draw();
    }

    fn draw(&self) {
        let mut pixels = vec![Rgb8Pixel::default(); 1000 * 800];
        slint::platform::update_timers_and_animations();
        self.app.window().request_redraw();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 1000);
        });
        slint::platform::update_timers_and_animations();
    }

    fn click(&self, x: f32, y: f32) {
        self.pointer((x, y), (x, y), PointerEventButton::Left);
    }

    fn pointer(&self, from: (f32, f32), to: (f32, f32), button: PointerEventButton) {
        let start = LogicalPosition::new(from.0, from.1);
        let position = LogicalPosition::new(to.0, to.1);
        for event in [
            WindowEvent::PointerMoved { position: start },
            WindowEvent::PointerPressed {
                position: start,
                button,
            },
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerReleased { position, button },
            WindowEvent::PointerExited,
        ] {
            self.app.window().dispatch_event(event);
        }
        self.draw();
    }

    fn key(&self, text: impl Into<SharedString>) {
        let text = text.into();
        self.app
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.app
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.draw();
    }

    fn task(&self, row: u32) {
        // 32px title bar, 5px padding, 62px task and 4px gap.
        self.click(32., 68. + row as f32 * 66.);
    }
}

#[test]
fn title_bar_uses_the_editors_preset_and_forwards_choices_and_reset() {
    let ui = Desktop::new();
    let editor = ui.app.global::<Editor>();
    let choices = Rc::new(RefCell::new(Vec::new()));
    let picked = choices.clone();
    editor.on_layout_selected(move |index| picked.borrow_mut().push(index));
    // The title bar's leftmost trailing button. Return accepts the current
    // preset, so this checks both directions without invoking the callback.
    for preset in 0..5 {
        editor.set_layout_preset(preset);
        ui.draw();
        ui.click(860., 16.);
        ui.key(Key::Return);
    }
    ui.click(860., 16.);
    ui.key(Key::End);
    ui.key(Key::Return);
    assert_eq!(*choices.borrow(), [0, 1, 2, 3, 4, -1]);
    editor.set_layout_available(false);
    ui.draw();
    ui.click(860., 16.);
    ui.key(Key::Return);
    assert_eq!(choices.borrow().len(), 6, "compact layout has no picker");
}

#[test]
fn text_task_opens_the_native_shelf_and_forwards_group_search_and_add() {
    let ui = Desktop::new();
    let text = ui.app.global::<TextShelf>();
    let library = ui.app.global::<Library>();
    let shown = Rc::new(Cell::new(false));
    let opened = shown.clone();
    text.on_shown(move || opened.set(true));
    let group = Rc::new(Cell::new(None));
    let chosen = group.clone();
    library.on_group_changed(move |shelf, index| chosen.set(Some((shelf, index))));
    let query = Rc::new(RefCell::new(None));
    let searched = query.clone();
    library.on_query_changed(move |shelf, text| *searched.borrow_mut() = Some((shelf, text)));
    let title = Rc::new(RefCell::new(Vec::new()));
    let placed = title.clone();
    ui.app
        .global::<Editor>()
        .on_library_add_text(move |id| placed.borrow_mut().push(id.to_string()));

    assert!(!shown.get());
    ui.task(4);
    assert!(shown.get(), "cold open must request the card artwork");
    text.set_groups(ModelRc::from(["Saved".into()]));
    text.set_cards(ModelRc::from([TextCardData {
        id: "mine.1".into(),
        name: "Heading".into(),
        ..Default::default()
    }]));
    ui.draw();
    ui.click(110., 192.);
    assert_eq!(group.get(), Some((4, 0)));
    ui.click(240., 149.);
    ui.key("x");
    assert_eq!(*query.borrow(), Some((4, "x".into())));
    ui.click(240., 204.);
    assert_eq!(*title.borrow(), ["mine.1"]);
}

#[test]
fn desktop_caption_command_leaves_kaipai_even_on_the_current_tab() {
    let ui = Desktop::new();
    let editor = ui.app.global::<Editor>();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let shown = opened.clone();
    editor.on_captions_shown(move |on| shown.borrow_mut().push(on));
    let syncs = Rc::new(Cell::new(0));
    let synced = syncs.clone();
    ui.app
        .global::<KaiPai>()
        .on_sync(move || synced.set(synced.get() + 1));
    ui.task(2);
    ui.click(500., 104.); // KaiPai templates
    ui.task(3); // Manual navigation keeps the chosen source.
    assert_eq!(syncs.get(), 1);
    assert!(opened.borrow().is_empty());
    editor.set_captions_jump_token(1);
    ui.draw();
    assert_eq!(*opened.borrow(), [true]);
    ui.click(500., 104.); // KaiPai captions
    editor.set_captions_jump_token(2);
    ui.draw();
    assert_eq!(*opened.borrow(), [true, false, true]);
    ui.task(2);
    ui.click(132., 104.); // Saved templates
    assert_eq!(syncs.get(), 3);
    editor.set_captions_jump_token(3);
    ui.draw();
    assert_eq!(*opened.borrow(), [true, false, true, false, true]);
}

#[test]
fn audio_drops_target_the_sound_library_only_while_its_source_is_visible() {
    let ui = Desktop::new();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let shown = opened.clone();
    ui.app
        .global::<Sounds>()
        .on_shown(move |on| shown.borrow_mut().push(on));
    ui.task(5); // Audio
    ui.click(500., 104.); // KaiPai
    assert_eq!(*opened.borrow(), [true, false]);
    ui.task(3); // Captions, preserving the source
    ui.task(5);
    assert_eq!(*opened.borrow(), [true, false]);
    ui.click(132., 104.); // Concat
    ui.app.set_on_start(true);
    ui.draw();
    assert_eq!(*opened.borrow(), [true, false, true, false]);
    ui.app.set_on_start(false);
    ui.draw();
    ui.task(5);
    ui.task(0);
    assert_eq!(*opened.borrow(), [true, false, true, false, true, false]);

    ui.task(2);
    ui.click(500., 104.); // KaiPai templates
    let released = Rc::new(Cell::new(false));
    let cleared = released.clone();
    ui.app
        .global::<KaiPai>()
        .on_view_covers(move |_, from, to| {
            cleared.set(from == 0. && to == 0.);
        });
    let editor = ui.app.global::<Editor>();
    editor.set_seats(ModelRc::default());
    editor.set_media_available(false);
    ui.draw();
    assert!(released.get(), "removing the media seat cancels its covers");
}

#[test]
fn bin_supports_empty_floor_rename_folder_and_breadcrumb_drops() {
    let ui = Desktop::new();
    let editor = ui.app.global::<Editor>();
    let context = Rc::new(Cell::new(None));
    let menu = context.clone();
    editor.on_media_context(move |row| menu.set(Some(row)));
    let created = Rc::new(Cell::new(false));
    let new = created.clone();
    editor.on_media_folder_new(move || new.set(true));
    let renamed = Rc::new(RefCell::new(None));
    let name = renamed.clone();
    editor.on_media_renamed(move |row, value| *name.borrow_mut() = Some((row, value)));
    let moves = Rc::new(RefCell::new(Vec::new()));
    let moved = moves.clone();
    editor.on_media_moved(move |row, into| moved.borrow_mut().push((row, into)));
    let opened = Rc::new(RefCell::new(Vec::new()));
    let navigated = opened.clone();
    editor.on_media_open(move |row| navigated.borrow_mut().push(row));

    ui.pointer((340., 400.), (340., 400.), PointerEventButton::Right);
    assert_eq!(context.get(), Some(0));
    ui.click(263., 106.);
    assert!(created.get());
    let mut folder = MediaItemData {
        id: 9,
        folder: true,
        renaming: true,
        name: "Folder".into(),
        ..Default::default()
    };
    editor.set_media(ModelRc::from([folder.clone()]));
    ui.draw();
    ui.key("Z");
    ui.key(Key::Return);
    assert_eq!(*renamed.borrow(), Some((9, "Z".into())));

    folder.renaming = false;
    ui.app.global::<Payload>().set_local_video(true);
    editor.set_media(ModelRc::from([
        MediaItemData {
            id: 8,
            ..Default::default()
        },
        folder,
    ]));
    ui.draw();
    ui.pointer((218., 153.), (330., 153.), PointerEventButton::Left);
    assert_eq!(*moves.borrow(), [(8, 9)]);
    editor.set_media_way(ModelRc::from([
        MediaCrumb {
            id: 3,
            name: "Parent".into(),
        },
        MediaCrumb {
            id: 4,
            name: "Child".into(),
        },
    ]));
    ui.draw();
    ui.pointer((218., 183.), (191., 138.), PointerEventButton::Left);
    assert_eq!(*moves.borrow(), [(8, 9), (8, 0)]);
    editor.set_media(ModelRc::default());
    ui.draw();
    ui.click(229., 138.);
    ui.click(191., 138.);
    assert_eq!(*opened.borrow(), [3, 0]);
}

#[test]
fn media_scrollbar_reaches_the_last_card_with_open_and_folded_categories() {
    let ui = Desktop::new();
    let editor = ui.app.global::<Editor>();
    let selection = Rc::new(Cell::new(0));
    let selected = selection.clone();
    editor.on_media_select(move |row, _, _| selected.set(row));
    let cards: Vec<_> = (1..=80)
        .map(|id| MediaItemData {
            id,
            ..Default::default()
        })
        .collect();
    for width in [600., 330.] {
        ui.seat(width);
        editor.set_media(ModelRc::new(VecModel::from(cards.clone())));
        ui.draw();
        selection.set(0);
        ui.pointer(
            (width - 4., 96.),
            (width - 4., 757.),
            PointerEventButton::Left,
        );
        ui.click(width - 58., 728.);
        assert_eq!(selection.get(), 80, "seat width {width}");
        editor.set_media(ModelRc::default());
        ui.draw();
    }
}
