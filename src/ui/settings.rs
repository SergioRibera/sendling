//! Settings: only options backed by the protocol crates or the shell.

use freya::prelude::*;
use freya::radio::use_radio;

use super::theme::{font, space, use_palette};
use super::widgets::{
    Btn, Glyph, Segmented, Toggle, caption, centered, divider, radio_row, text, title,
};
use crate::controller::Controller;
use crate::service::Visibility;
use crate::settings::ThemeMode;
use crate::state::{AppState, Channel};

/// A labelled row with its control on the right.
fn row(
    label: &str,
    detail: Option<&str>,
    control: impl IntoElement,
    palette: &super::theme::Palette,
) -> Rect {
    rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::flex())
        .cross_align(Alignment::Center)
        .spacing(space::S6)
        .padding((space::S4, 0.))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(space::S1)
                .child(text(label.to_owned(), font::size::SM + 1., palette.text))
                .maybe_child(detail.map(|detail| caption(detail.to_owned(), palette))),
        )
        .child(control)
}

fn section(name: &str, palette: &super::theme::Palette) -> Label {
    text(name.to_owned(), font::size::SM, palette.accent_text).font_weight(FontWeight::MEDIUM)
}

#[derive(PartialEq)]
pub(crate) struct SettingsPage;

impl Component for SettingsPage {
    fn render(&self) -> impl IntoElement {
        let palette = use_palette();
        let controller = use_consume::<Controller>();
        let radio = use_radio::<AppState, Channel>(Channel::Settings);
        let settings = radio.read().settings.clone();
        let mut name = use_state(|| settings.device_name.clone());
        let mut port = use_state(|| {
            if settings.port == 0 {
                String::new()
            } else {
                settings.port.to_string()
            }
        });
        let mut port_error = use_state(|| None::<&'static str>);

        let c = controller.clone();
        let save_name = move |value: String| {
            let value = value.trim().to_owned();
            if value.is_empty() {
                name.set(c.station().peek().settings.device_name.clone());
            } else {
                c.update_settings(|settings| settings.device_name = value);
            }
        };

        let toggle = |get: fn(&crate::settings::Settings) -> bool,
                      set: fn(&mut crate::settings::Settings, bool)| {
            let c = controller.clone();
            Toggle::new(get(&settings), move |on| c.update_settings(|s| set(s, on)))
        };

        let c = controller.clone();
        let theme = Segmented::new(
            vec!["System", "Light", "Dark"],
            match settings.theme {
                ThemeMode::System => 0,
                ThemeMode::Light => 1,
                ThemeMode::Dark => 2,
            },
            move |index| {
                let mode = match index {
                    1 => ThemeMode::Light,
                    2 => ThemeMode::Dark,
                    _ => ThemeMode::System,
                };
                c.update_settings(|s| s.theme = mode);
            },
        );

        let visibility = [
            (
                Visibility::Everyone,
                "Everyone",
                "Any phone nearby can find this computer and send to it.",
            ),
            (
                Visibility::Temporary,
                "Everyone for 10 minutes",
                "Then goes back to No one.",
            ),
            (
                Visibility::Hidden,
                "No one",
                "Hidden. When a phone nearby is sharing you get a notice to become visible.",
            ),
        ]
        .into_iter()
        .map(|(option, label, detail)| {
            let c = controller.clone();
            radio_row(
                &palette,
                settings.visibility == option,
                label,
                detail,
                move |_| c.set_visibility(option),
            )
            .key(label)
            .into()
        })
        .collect::<Vec<Element>>();

        let fixed_port = settings.port != 0;
        let c = controller.clone();
        let port_mode = Segmented::new(
            vec!["Automatic", "Fixed"],
            usize::from(fixed_port),
            move |index| {
                if index == 0 {
                    port.set(String::new());
                    port_error.set(None);
                    c.update_settings(|s| s.port = 0);
                } else if port.read().is_empty() {
                    port.set("41233".to_owned());
                    c.update_settings(|s| s.port = 41233);
                }
            },
        );
        let port_error_now = *port_error.read();
        let c = controller.clone();
        let port_input = fixed_port.then(|| {
            rect()
                .width(Size::fill())
                .horizontal()
                .content(Content::flex())
                .main_align(Alignment::End)
                .cross_align(Alignment::Center)
                .spacing(space::S3)
                .maybe_child(port_error_now.map(|error| {
                    rect()
                        .horizontal()
                        .content(Content::flex())
                        .spacing(space::S1)
                        .cross_align(Alignment::Center)
                        .child(Glyph::circle_alert().view(14., palette.danger))
                        .child(text(error, font::size::XS, palette.danger))
                }))
                .child(
                    Input::new(port)
                        .width(Size::px(120.))
                        .placeholder("41233")
                        .on_submit(move |value: String| match value.trim().parse::<u16>() {
                            Ok(number) if number >= 1024 => {
                                port_error.set(None);
                                c.update_settings(|s| s.port = number);
                            }
                            _ => port_error.set(Some("Use a port from 1024 to 65535")),
                        }),
                )
        });

        let c = controller.clone();
        let change_dir = controller.clone();
        let save_dir = settings.save_dir.display().to_string();

        let content = rect()
            .width(Size::fill())
            .padding(space::S8)
            .spacing(space::S2)
            .child(title("Settings", &palette))
            .child(rect().height(Size::px(space::S4)))
            .child(section("General", &palette))
            .child(row(
                "Device name",
                Some("How phones nearby see this computer."),
                Input::new(name).width(Size::px(240.)).on_submit(save_name),
                &palette,
            ))
            .child(divider(&palette))
            .child(row(
                "Open at login",
                Some("Starts in the tray, without a window, so phones can find you."),
                toggle(|s| s.open_at_login, |s, on| s.open_at_login = on),
                &palette,
            ))
            .child(divider(&palette))
            .child(row(
                "Start minimized",
                Some("Open to the tray instead of showing the window."),
                toggle(|s| s.start_minimized, |s, on| s.start_minimized = on),
                &palette,
            ))
            .child(divider(&palette))
            .child(row(
                "Keep running when the window closes",
                Some("Sendling stays in the tray and keeps receiving."),
                toggle(|s| s.keep_running, |s, on| s.keep_running = on),
                &palette,
            ))
            .child(divider(&palette))
            .child(row("Theme", None, theme, &palette))
            .child(rect().height(Size::px(space::S6)))
            .child(section("Receiving", &palette))
            .child(
                rect()
                    .padding((space::S3, 0.))
                    .spacing(space::S1)
                    .child(text("Visible to", font::size::SM + 1., palette.text))
                    .children(visibility),
            )
            .child(divider(&palette))
            .child(row(
                "Save files to",
                Some("Space is checked before every transfer."),
                rect()
                    .horizontal()
                    .content(Content::flex())
                    .cross_align(Alignment::Center)
                    .spacing(space::S3)
                    .child(
                        rect()
                            .horizontal()
                            .content(Content::flex())
                            .spacing(space::S2)
                            .cross_align(Alignment::Center)
                            .child(Glyph::folder().view(16., palette.muted))
                            .child(text(save_dir, font::size::SM, palette.text).max_lines(1)),
                    )
                    .child(Btn::new("Change").on_press(move |()| change_dir.pick_save_dir())),
                &palette,
            ))
            .child(rect().height(Size::px(space::S6)))
            .child(section("Sending", &palette))
            .child(row(
                "Wake up phones over Bluetooth",
                Some(if cfg!(target_os = "macos") {
                    "Not available on macOS."
                } else {
                    "Phones with Quick Share closed start listening when you pick files."
                }),
                toggle(
                    |s| s.wake_over_bluetooth,
                    |s, on| s.wake_over_bluetooth = on,
                ),
                &palette,
            ))
            .child(rect().height(Size::px(space::S6)))
            .child(section("Notifications", &palette))
            .child(row(
                "Tell me when a phone nearby is sharing",
                Some("Only while visibility is No one."),
                toggle(|s| s.notify_nearby, |s, on| s.notify_nearby = on),
                &palette,
            ))
            .child(rect().height(Size::px(space::S6)))
            .child(section("Network", &palette))
            .child(row(
                "Receive port",
                Some("Pin a port to allow it in your firewall, together with mDNS (UDP 5353)."),
                port_mode,
                &palette,
            ))
            .maybe_child(port_input)
            .child(rect().height(Size::px(space::S6)))
            .child(section("Privacy", &palette))
            .child(row(
                "Save a report if Sendling crashes",
                Some(
                    "Kept on this computer and never sent on its own. It records what \
                     Sendling was doing, not your files, device names or addresses. \
                     Turning it off deletes saved reports.",
                ),
                toggle(|s| s.crash_reports, |s, on| s.crash_reports = on),
                &palette,
            ))
            .child(rect().height(Size::px(space::S6)))
            .child(section("About", &palette))
            .child(
                rect()
                    .padding((space::S3, 0.))
                    .spacing(space::S1)
                    .child(text(
                        format!("Sendling {} · MIT or Apache-2.0", env!("CARGO_PKG_VERSION")),
                        font::size::SM + 1.,
                        palette.text,
                    ))
                    .child(caption(
                        "Independent project, not affiliated with Google. \
                         Quick Share is a trademark of Google LLC.",
                        &palette,
                    )),
            );
        let _ = c;

        ScrollView::new()
            .height(Size::fill())
            .child(centered(content, Size::auto()))
    }
}
