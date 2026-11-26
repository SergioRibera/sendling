//! Home: the drop zone and Recent.

use freya::prelude::*;
use freya::radio::use_radio;

use super::format;
use super::theme::{font, radius, space, use_palette};
use super::widgets::{Btn, Glyph, IconBtn, caption, plain_tile, text, tile};
use crate::controller::Controller;
use crate::state::{Action, AppState, Channel, RecentEntry, RecentKind};

#[derive(PartialEq)]
pub(crate) struct Home {
    pub dragging: bool,
    pub on_text: EventHandler<()>,
}

impl Component for Home {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let pick_files = controller.clone();
        let pick_folder = controller;
        let on_text = self.on_text.clone();
        let dragging = self.dragging;

        let drop_zone = rect()
            .width(Size::fill())
            .padding(space::S8)
            .spacing(space::S2)
            .cross_align(Alignment::Center)
            .corner_radius(radius::LG)
            .background(if dragging {
                palette.soft(palette.accent)
            } else {
                palette.bg
            })
            .border(
                Border::new()
                    .fill(if dragging {
                        palette.accent
                    } else {
                        palette.border_strong.with_a(140)
                    })
                    .width(if dragging { 2. } else { 1.5 }),
            )
            .child(tile(Glyph::upload(), palette.accent, &palette, 56.))
            .child(rect().height(Size::px(space::S2)))
            .child(
                text(
                    if dragging {
                        "Drop to send"
                    } else {
                        "Drop files or folders here"
                    },
                    font::size::LG - 2.,
                    palette.text,
                )
                .font_weight(FontWeight::SEMI_BOLD),
            )
            .child(caption(
                "Send to a phone, tablet or computer nearby.",
                &palette,
            ))
            .child(rect().height(Size::px(space::S3)))
            .child(
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .spacing(space::S2)
                    .child(
                        Btn::new("Choose files")
                            .icon(Glyph::file())
                            .primary()
                            .on_press(move |()| pick_files.pick_files()),
                    )
                    .child(
                        Btn::new("Choose folder")
                            .icon(Glyph::folder())
                            .on_press(move |()| pick_folder.pick_folder_to_send()),
                    )
                    .child(
                        Btn::new("Text or link")
                            .icon(Glyph::file_text())
                            .on_press(move |()| on_text.call(())),
                    ),
            );

        rect()
            .expanded()
            .padding(space::S8)
            .spacing(space::S8)
            .child(drop_zone)
            .child(Recent)
    }
}

#[derive(PartialEq)]
struct Recent;

impl Component for Recent {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let recent = use_radio::<AppState, Channel>(Channel::Recent);
        let entries = recent.read().recent.clone();
        let clear = controller;

        let header = rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::flex())
            .cross_align(Alignment::Center)
            .child(
                rect().width(Size::flex(1.)).child(
                    text("Recent", font::size::MD - 1., palette.text)
                        .font_weight(FontWeight::SEMI_BOLD),
                ),
            )
            .maybe_child((!entries.is_empty()).then(|| {
                Btn::new("Clear")
                    .ghost()
                    .on_press(move |()| clear.dispatch(Action::ClearRecent))
            }));

        let body: Element =
            if entries.is_empty() {
                rect()
                    .width(Size::fill())
                    .padding((space::S6, 0.))
                    .cross_align(Alignment::Center)
                    .spacing(space::S1)
                    .child(text("Nothing yet", font::size::SM, palette.muted))
                    .child(caption(
                        "Files and links you send or receive show up here.",
                        &palette,
                    ))
                    .into()
            } else {
                ScrollView::new()
                    .height(Size::fill())
                    .child(rect().width(Size::fill()).children(
                        entries.into_iter().enumerate().map(|(index, entry)| {
                            rect().key(index).child(RecentRow { entry }).into_element()
                        }),
                    ))
                    .into()
            };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .spacing(space::S2)
            .child(header)
            .child(body)
    }
}

#[derive(PartialEq)]
struct RecentRow {
    entry: RecentEntry,
}

impl Component for RecentRow {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let entry = &self.entry;
        let (glyph, detail) = match &entry.kind {
            RecentKind::Received { .. } => (
                Glyph::download(),
                format!(
                    "From {} · {} · {}",
                    entry.peer,
                    format::bytes(entry.size),
                    format::ago(entry.at)
                ),
            ),
            RecentKind::Sent => (
                Glyph::upload(),
                format!(
                    "Sent to {} · {} · {}",
                    entry.peer,
                    format::bytes(entry.size),
                    format::ago(entry.at)
                ),
            ),
            RecentKind::Text(text) if format::is_link(text) => (
                Glyph::link(),
                format!("Link from {} · {}", entry.peer, format::ago(entry.at)),
            ),
            RecentKind::Text(_) => (
                Glyph::file_text(),
                format!("Text from {} · {}", entry.peer, format::ago(entry.at)),
            ),
        };

        let actions: Vec<Element> = match &entry.kind {
            RecentKind::Received { files } => files
                .first()
                .cloned()
                .map(|first| {
                    let show = controller.clone();
                    IconBtn::new(Glyph::folder(), "Show in folder", move |()| {
                        show.show_in_folder(&first);
                    })
                    .into()
                })
                .into_iter()
                .collect(),
            RecentKind::Sent => Vec::new(),
            RecentKind::Text(text) => {
                let mut actions = Vec::new();
                if format::is_link(text) {
                    let open = controller.clone();
                    let link = text.clone();
                    actions.push(
                        IconBtn::new(Glyph::external_link(), "Open link", move |()| {
                            open.open(&link);
                        })
                        .into(),
                    );
                }
                let copied = text.clone();
                actions.push(
                    IconBtn::new(Glyph::copy(), "Copy", move |()| {
                        Controller::copy(copied.clone());
                    })
                    .into(),
                );
                actions
            }
        };
        let remove = controller;
        let id = entry.id;

        rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::flex())
            .spacing(space::S4)
            .padding((space::S2 + 2., 0.))
            .border(Border::bottom(palette.border, 1.))
            .cross_align(Alignment::Center)
            .on_secondary_down(move |_| remove.dispatch(Action::RemoveRecent(id)))
            .child(plain_tile(glyph, &palette))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(space::S1)
                    .child(
                        text(entry.title.clone(), font::size::SM + 1., palette.text)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(caption(detail, &palette)),
            )
            .child(
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .spacing(space::S1)
                    .children(actions),
            )
    }
}
