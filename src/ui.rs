//! The window: sidebar, the page on the right, and the sheets over both.

pub(crate) mod format;
mod home;
pub(crate) mod receive;
mod send;
mod settings;
mod sidebar;
#[cfg(test)]
mod snapshots;
pub(crate) mod theme;
mod widgets;

use freya::prelude::*;
use freya::radio::use_radio;

use crate::controller::Controller;
use crate::service::Visibility;
use crate::state::{Action, AppState, Channel, Page};
use theme::{Palette, font, space, use_palette};
use widgets::{Btn, Glyph, body, caption, sheet, text, title};

/// The root component of the window.
pub(crate) fn app() -> impl IntoElement {
    let controller = use_consume::<Controller>();
    let settings = use_radio::<AppState, Channel>(Channel::Settings);
    let page = use_radio::<AppState, Channel>(Channel::Page);
    let window = Platform::get().current_window();
    let preferred = *window.preferred_theme.read();
    let palette = Palette::resolve(
        settings.read().settings.theme,
        settings.read().system_dark,
        preferred,
    );

    let mut palette_state = use_hook(|| {
        let state = State::create(palette);
        provide_context(state);
        state
    });
    if *palette_state.peek() != palette {
        palette_state.set(palette);
    }
    let mut freya_theme = use_init_theme(|| palette.freya_theme());
    if freya_theme.peek().colors != palette.freya_theme().colors {
        freya_theme.set(palette.freya_theme());
    }

    let mut text_sheet = use_state(|| false);
    let asking_quit = page.read().asking_quit;
    let crashed = page.read().crash.as_ref().map(|crash| crash.what.clone());

    let keys = controller.clone();
    let on_key = move |event: Event<KeyboardEventData>| {
        let ctrl = event.modifiers.ctrl() || event.modifiers.meta();
        match &event.key {
            Key::Character(c) if ctrl && c == "," => {
                let page = keys.station().peek().page;
                keys.navigate(if page == Page::Settings {
                    Page::Home
                } else {
                    Page::Settings
                });
            }
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("q") => {
                if keys.station().peek().is_transferring() {
                    keys.dispatch(Action::AskQuit(true));
                } else {
                    keys.quit();
                }
            }
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("v") => {
                let paste = keys.clone();
                spawn(async move {
                    if let Ok(text) = Clipboard::get_text().await {
                        paste.add_text(&text);
                    }
                });
            }
            Key::Named(NamedKey::Escape) => {
                text_sheet.set(false);
                keys.dispatch(Action::AskQuit(false));
                keys.crash_answered();
            }
            _ => {}
        }
    };

    let hover = controller.clone();
    let leave = controller.clone();
    let drop = controller.clone();
    let close_quit = controller;
    let text_open = move |()| text_sheet.set(true);

    rect()
        .expanded()
        .horizontal()
        .content(Content::flex())
        .background(palette.bg)
        .color(palette.text)
        .font_family(font::FAMILY_UI)
        .font_size(font::size::SM)
        .on_global_key_down(on_key)
        .on_drag_over(move |event: Event<DragEventData>| {
            if event.data.has_files() {
                event.accept(DropAction::Copy);
                hover.dispatch(Action::Dragging(true));
            }
        })
        .on_drag_leave(move |_| leave.dispatch(Action::Dragging(false)))
        .on_drop(move |event: Event<DragEventData>| {
            drop.dispatch(Action::Dragging(false));
            let data = event.data.clone();
            let drop = drop.clone();
            spawn(async move {
                match data.read_files().await {
                    Ok(paths) => drop.add_paths(paths),
                    Err(err) => log::warn!("cannot read the dropped files: {err:?}"),
                }
            });
        })
        .child(sidebar::Sidebar)
        .child(Main {
            on_text: EventHandler::new(text_open),
        })
        .child(receive::RequestSheet)
        .maybe_child(text_sheet.read().then(|| TextSheet {
            on_close: EventHandler::new(move |()| text_sheet.set(false)),
        }))
        .map(crashed, |root, what| root.child(CrashDialog { what }))
        .maybe_child(asking_quit.then(|| QuitDialog {
            on_close: EventHandler::new(move |()| close_quit.dispatch(Action::AskQuit(false))),
        }))
        .child(ToastBar)
}

/// The page on the right.
#[derive(PartialEq)]
struct Main {
    on_text: EventHandler<()>,
}

impl Component for Main {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let page = use_radio::<AppState, Channel>(Channel::Page);
        let incoming = use_radio::<AppState, Channel>(Channel::Incoming);
        let dragging = page.read().dragging;
        let page = page.read().page;
        let receiving = incoming.read().receiving().next().is_some();
        let content: Element = match page {
            Page::Settings => settings::SettingsPage.into(),
            _ if receiving => receive::Receiving.into(),
            Page::Send => send::Send.into(),
            Page::Home => home::Home {
                dragging,
                on_text: self.on_text.clone(),
            }
            .into(),
        };
        rect()
            .expanded()
            .background(palette.bg)
            .child(NearbyBanner)
            .child(content)
    }
}

/// "A phone nearby is sharing" while hidden.
#[derive(PartialEq)]
struct NearbyBanner;

impl Component for NearbyBanner {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let status = use_radio::<AppState, Channel>(Channel::Status);
        if !status.read().nearby_sharing {
            return rect().into_element();
        }
        let show = controller.clone();
        let dismiss = controller;
        rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::flex())
            .cross_align(Alignment::Center)
            .spacing(space::S3)
            .padding((space::S3, space::S8))
            .background(palette.soft(palette.accent))
            .child(Glyph::eye_off().view(18., palette.accent_text))
            .child(rect().width(Size::flex(1.)).child(body(
                "A phone nearby is sharing. Become visible to receive it.",
                &palette,
            )))
            .child(
                Btn::new("Visible for 10 minutes")
                    .primary()
                    .on_press(move |()| show.set_visibility(Visibility::Temporary)),
            )
            .child(
                Btn::new("Dismiss")
                    .ghost()
                    .on_press(move |()| dismiss.dispatch(Action::DismissNearby)),
            )
            .into_element()
    }
}

/// Type or paste a text or link to send.
#[derive(PartialEq)]
struct TextSheet {
    on_close: EventHandler<()>,
}

impl Component for TextSheet {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let value = use_state(String::new);
        let empty = value.read().trim().is_empty();
        let close = self.on_close.clone();
        let done = self.on_close.clone();
        sheet(
            &palette,
            480.,
            rect()
                .width(Size::fill())
                .spacing(space::S4)
                .child(title("Send text or link", &palette))
                .child(caption(
                    "Plain text opens as text on the phone; a link opens in its browser.",
                    &palette,
                ))
                .child(
                    Input::new(value)
                        .width(Size::fill())
                        .height(Size::px(120.))
                        .multiline(true)
                        .auto_focus(true)
                        .placeholder("Paste or type here"),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::flex())
                        .main_align(Alignment::End)
                        .spacing(space::S2)
                        .child(Btn::new("Cancel").on_press(move |()| close.call(())))
                        .child(
                            Btn::new("Choose device")
                                .primary()
                                .enabled(!empty)
                                .on_press(move |()| {
                                    controller.add_text(&value.read());
                                    done.call(());
                                }),
                        ),
                ),
        )
    }
}

/// Quit asks only while something is moving.
#[derive(PartialEq)]
struct QuitDialog {
    on_close: EventHandler<()>,
}

impl Component for QuitDialog {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let close = self.on_close.clone();
        sheet(
            &palette,
            420.,
            rect()
                .width(Size::fill())
                .spacing(space::S4)
                .child(title("Quit while transferring?", &palette))
                .child(text(
                    "Transfers in progress stop and the other device removes the partial files.",
                    font::size::SM,
                    palette.muted,
                ))
                .child(
                    rect()
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::flex())
                        .main_align(Alignment::End)
                        .spacing(space::S2)
                        .child(Btn::new("Quit").on_press(move |()| controller.quit()))
                        .child(
                            Btn::new("Keep sending")
                                .primary()
                                .on_press(move |()| close.call(())),
                        ),
                ),
        )
    }
}

/// The last run crashed: offer to report it.
#[derive(PartialEq)]
struct CrashDialog {
    what: String,
}

impl Component for CrashDialog {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let report = controller.clone();
        let folder = controller.clone();
        let dismiss = controller;
        sheet(
            &palette,
            440.,
            rect()
                .width(Size::fill())
                .spacing(space::S4)
                .child(title("Sendling closed unexpectedly", &palette))
                .child(text(
                    format!(
                        "Last time it stopped because of {}. A crash report with what \
                         Sendling was doing is saved on this computer; nothing was sent.",
                        self.what
                    ),
                    font::size::SM,
                    palette.muted,
                ))
                .child(text(
                    "Reporting opens a GitHub issue, already filled in, and the folder \
                     to attach the report from.",
                    font::size::SM,
                    palette.muted,
                ))
                .child(
                    rect()
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::flex())
                        .main_align(Alignment::End)
                        .spacing(space::S2)
                        .child(Btn::new("Not now").on_press(move |()| dismiss.crash_answered()))
                        .child(
                            Btn::new("Show folder").on_press(move |()| folder.show_crash_folder()),
                        )
                        .child(
                            Btn::new("Report on GitHub")
                                .primary()
                                .on_press(move |()| report.report_crash()),
                        ),
                ),
        )
    }
}

/// How long a toast stays before it goes away on its own.
const TOAST_DURATION: std::time::Duration = std::time::Duration::from_secs(6);

/// The message at the bottom of the window, with Undo when it has one.
#[derive(PartialEq)]
struct ToastBar;

impl Component for ToastBar {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let radio = use_radio::<AppState, Channel>(Channel::Toast);
        let toast = radio.read().toast.clone();
        let mut shown = use_state(|| None::<u64>);
        // Each new toast gets its own timer; an older one never closes it.
        if let Some(toast) = &toast
            && *shown.peek() != Some(toast.id)
        {
            shown.set(Some(toast.id));
            let id = toast.id;
            let expire = controller.clone();
            spawn(async move {
                tokio::time::sleep(TOAST_DURATION).await;
                expire.dispatch(Action::DismissToast(id));
            });
        }
        let Some(toast) = toast else {
            return rect().into_element();
        };
        let undo = controller.clone();
        let close = controller;
        let id = toast.id;
        rect()
            .position(Position::new_global().bottom(space::S6).left(0.))
            .width(Size::window_percent(100.))
            .layer(Layer::Overlay)
            .horizontal()
            .main_align(Alignment::Center)
            .child(
                rect()
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(space::S3)
                    .padding((space::S2, space::S2, space::S2, space::S4))
                    .corner_radius(theme::radius::MD)
                    // Inverse of the window, like the OS toasts.
                    .background(palette.text)
                    .shadow((0., 8., 24., 0., (0, 0, 0, 50)))
                    .child(text(toast.message, font::size::SM, palette.bg))
                    .maybe_child(toast.undo.is_some().then(|| {
                        Btn::new("Undo")
                            .ghost()
                            .on_press(move |()| undo.dispatch(Action::Undo))
                    }))
                    .maybe_child(toast.undo.is_none().then(|| {
                        Btn::new("Close")
                            .ghost()
                            .on_press(move |()| close.dispatch(Action::DismissToast(id)))
                    })),
            )
            .into_element()
    }
}
