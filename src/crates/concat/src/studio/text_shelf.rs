// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah

//! The Text page's shelf: every look a title can be given, each a picture
//! of its own words painted by the title painter, so a card is what lands
//! on the timeline. Narrowed here by shelf and by search, as the effect
//! libraries are.

use super::listed::TEXT as SHELF;
use super::*;
use crate::ui::CardState;

/// How many cards are handed to the window at a time while they are
/// painted: each is a redraw of the page.
const BATCH: usize = 24;

/// The cards' pictures.
#[derive(Default)]
pub struct TextShelf {
    /// System faces with glyphs for the Chinese picker sample.
    pub(super) han_families: HashSet<String>,
    /// By preset id. One painted again takes the place of the one before.
    pictures: HashMap<String, slint::Image>,
    /// The page was opened this launch: nothing is painted before it is.
    shown: bool,
    /// The library's own pictures of its styles are in, as many as came:
    /// a style of its without one is painted here.
    pub(super) pictured: bool,
    painting: bool,
    /// The presets changed while they were being painted.
    again: bool,
}

impl TextShelf {
    /// Whether the page was opened this launch.
    pub(super) fn is_shown(&self) -> bool {
        self.shown
    }
}

type Pixels = slint::SharedPixelBuffer<slint::Rgb8Pixel>;

// A uniform specimen makes outlines, shadows and colours comparable across
// styles. Keep saved examples and runs whose offsets refer to specific words.
fn sample_in_chinese(preset: &TextPreset) -> bool {
    preset.category != presets::OWN_SHELF && preset.style.runs.is_empty()
}

impl Studio {
    /// Repaint on a language change even when the shelf has already been opened.
    pub(crate) fn refresh_text_samples(&mut self) {
        self.text_shelf.pictures.clear();
        self.paint_text_cards();
    }

    /// The Text page came up: its cards are painted, the first time.
    pub fn show_text_shelf(&mut self) {
        if !self.text_shelf.shown {
            self.text_shelf.shown = true;
            self.paint_text_cards();
            self.fetch_card_pictures(true);
        }
        self.ask_library_again();
    }

    /// Paints missing cards and localized samples of installed presets
    /// on a thread of its own, a batch at a
    /// time. One painted before is read back from the previews folder, so
    /// it is only the first time that takes a moment.
    pub(super) fn paint_text_cards(&mut self) {
        if !self.text_shelf.shown {
            return;
        }
        if self.text_shelf.painting {
            self.text_shelf.again = true;
            return;
        }
        let language = i18n::current();
        let chinese = language.starts_with("zh");
        let looks: Vec<(String, Title, Option<std::path::PathBuf>)> = self
            .text_presets
            .iter()
            .filter_map(|preset| {
                // Use the actual renderer and its fallback fonts for Chinese previews.
                // Keep user-authored samples, styled runs and the preset itself intact.
                let localize = chinese && sample_in_chinese(preset);
                if !localize
                    && (self.listed.picture(&preset.id).is_some()
                        || (!self.text_shelf.pictured && self.listed.draws(&preset.id)))
                {
                    return None;
                }
                let mut style = self.title_of_preset(preset);
                if localize {
                    style.content = "文字".to_owned();
                }
                Some((preset.id.clone(), style, preset.font.clone()))
            })
            .collect();
        if looks.is_empty() {
            return;
        }
        let dirs = self.host.dirs.clone();
        let spawned = std::thread::Builder::new()
            .name("concat text cards".to_owned())
            .spawn(move || {
                // A painter of its own: the library's fonts are read for
                // the cards, and let go of with it.
                let titles = concat_host::titles::Titles::new(&dirs);
                for some in looks.chunks(BATCH) {
                    let painted: Vec<(String, Pixels)> = some
                        .iter()
                        .filter_map(|(id, look, font)| {
                            let card = titles.text_card(look, font.as_deref());
                            match card.and_then(|path| pixels_at(&path)) {
                                Ok(pixels) => Some((id.clone(), pixels)),
                                Err(why) => {
                                    log::warn!("text: the card of {id} was not painted: {why}");
                                    None
                                }
                            }
                        })
                        .collect();
                    let painted_language = language.clone();
                    crate::host::on_ui(move |studio, _, _| {
                        // A language switch queues another pass. Don't put
                        // samples from this pass back in the cleared cache.
                        if painted_language != i18n::current() {
                            return;
                        }
                        let painted = painted
                            .into_iter()
                            .map(|(id, pixels)| (id, slint::Image::from_rgb8(pixels)));
                        studio.text_shelf.pictures.extend(painted);
                    });
                }
                crate::host::on_ui(|studio, _, _| {
                    studio.text_shelf.painting = false;
                    if std::mem::take(&mut studio.text_shelf.again) {
                        studio.paint_text_cards();
                    }
                });
            });
        match spawned {
            Ok(_) => self.text_shelf.painting = true,
            Err(error) => log::warn!("text: wanted a thread for the cards and got none: {error}"),
        }
    }

    /// The looks there are, here and not, as they stand on the shelves.
    pub(super) fn looks(&self) -> Vec<Look<'_>> {
        let held: HashSet<&str> = self
            .text_presets
            .iter()
            .map(|preset| preset.id.as_str())
            .collect();
        let mut looks: Vec<Look<'_>> = self
            .text_presets
            .iter()
            .map(Look::Here)
            .chain(
                self.listed
                    .away(SHELF)
                    .filter(|(item, _)| !held.contains(item.id.as_str()))
                    .map(|(item, state)| Look::Away(item, state)),
            )
            .collect();
        looks.sort_by_key(|look| match look {
            Look::Here(preset) => preset.order,
            Look::Away(item, _) => item.order,
        });
        looks
    }

    /// The shelves, and the cards the search and the shelf let through.
    pub(super) fn publish_text_shelf(&self, models: &Models) {
        let looks = self.looks();
        let mut groups: Vec<&str> = Vec::new();
        for look in &looks {
            if !groups.contains(&look.category()) {
                groups.push(look.category());
            }
        }
        let view = &self.library[SHELF];
        let query = view.query.trim().to_lowercase();
        let group = usize::try_from(view.group)
            .ok()
            .and_then(|index| groups.get(index).copied());
        let shown: Vec<&Look<'_>> = looks
            .iter()
            .filter(|look| {
                if query.is_empty() {
                    group.is_none_or(|group| look.category() == group)
                } else {
                    // Across every shelf, as the effect libraries search.
                    look.found_by(&query)
                }
            })
            .collect();
        sync(
            &models.text_cards,
            shown.into_iter().map(|look| self.text_card(look)).collect(),
        );
        sync(
            &models.text_groups,
            groups
                .into_iter()
                .map(|group| match group {
                    presets::OWN_SHELF => t("textPanel.myStyles").into(),
                    group => group.into(),
                })
                .collect(),
        );
    }

    /// A look's card.
    pub(super) fn text_card(&self, look: &Look<'_>) -> TextCardData {
        let (id, name, state) = match look {
            Look::Here(preset) => (&preset.id, &preset.name, CardState::Here),
            Look::Away(item, state) => (&item.id, &item.name, *state),
        };
        let art = self.text_shelf.pictures.get(id).cloned();
        // While the Chinese cards are being painted, the catalogue's
        // English thumbnail would flash up in this exact same slot.
        let painting = art.is_none()
            && i18n::current().starts_with("zh")
            && match look {
                Look::Here(preset) => {
                    (!self.text_shelf.shown || self.text_shelf.painting)
                        && sample_in_chinese(preset)
                }
                // On a clean profile the catalogue can arrive before its
                // styles. Keep the real preview if sync is disabled or failed.
                Look::Away(..) => {
                    self.prefs.syncs_library()
                        && (!self.text_shelf.pictured || self.listed.stocking)
                }
            };
        TextCardData {
            id: id.as_str().into(),
            name: if painting {
                t("phoneCommon.loading").into()
            } else {
                name.as_str().into()
            },
            art: if painting {
                slint::Image::default()
            } else {
                art.or_else(|| self.listed.picture(id)).unwrap_or_default()
            },
            own: look.category() == presets::OWN_SHELF,
            state,
        }
    }
}

/// A look on the shelves: one that can be worn, or one the library lists.
pub(super) enum Look<'a> {
    Here(&'a TextPreset),
    Away(&'a concat_host::packs::Item, CardState),
}

impl Look<'_> {
    fn category(&self) -> &str {
        match self {
            Look::Here(preset) => &preset.category,
            Look::Away(item, _) => &item.category,
        }
    }

    pub(super) fn found_by(&self, query: &str) -> bool {
        match self {
            Look::Here(preset) => finds(preset, query),
            Look::Away(item, _) => listed::finds(item, query),
        }
    }
}

/// Whether every word of `query`, in lower case, is somewhere in what a
/// preset is called, is for, says or is set in.
pub(super) fn finds(preset: &TextPreset, query: &str) -> bool {
    let about = [
        &preset.name,
        &preset.category,
        &preset.language,
        &preset.style.content,
        &preset.style.font_family,
    ]
    .into_iter()
    .chain(&preset.tags)
    .map(|text| text.to_lowercase())
    .collect::<Vec<_>>();
    query
        .split_whitespace()
        .all(|word| about.iter().any(|text| text.contains(word)))
}

/// A card's picture, read into what the window draws.
pub(super) fn pixels_at(path: &std::path::Path) -> Result<Pixels, String> {
    let picture = image::open(path).map_err(|error| error.to_string())?;
    let picture = picture.into_rgb8();
    Ok(Pixels::clone_from_slice(
        picture.as_raw(),
        picture.width(),
        picture.height(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_style_samples_preserve_saved_examples_and_styled_words() {
        let mut preset = presets::parse(
            r#"
            id = "t.two"
            name = "Two colours"
            [style]
            content = "One two"
            [[style.runs]]
            start = 4
            end = 7
            italic = true
            "#,
            None,
        )
        .expect("valid preset");
        assert!(!sample_in_chinese(&preset));
        preset.style.runs.clear();
        assert!(sample_in_chinese(&preset));
        preset.category = presets::OWN_SHELF.to_owned();
        assert!(!sample_in_chinese(&preset));
        assert_eq!(preset.style.content, "One two");
    }

    #[test]
    fn a_search_reads_a_presets_name_shelf_words_tags_and_font() {
        let preset = |text: &str| presets::parse(text, None).expect("it reads");
        let sign = preset(
            "id = \"t.sign\"\nname = \"Amber Bulb\"\ncategory = \"Neon\"\ntags = [\"night\"]\n\
             [style]\ncontent = \"Diner\"\nfontFamily = \"Lobster\"\n",
        );
        let plain = preset("id = \"t.plain\"\nname = \"Plain\"\nlanguage = \"Japanese\"\n");
        for query in [
            "amber",
            "neon",
            "diner",
            "night",
            "lobster",
            "latin",
            "bulb neon",
        ] {
            assert!(finds(&sign, query), "{query} finds nothing");
            assert!(!finds(&plain, query), "{query} finds the other");
        }
        assert!(finds(&plain, "japanese plain"));
        assert!(!finds(&plain, "japanese neon"), "every word counts");
    }
}
