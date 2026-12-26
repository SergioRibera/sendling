//! Renders every screen headless, to compare layouts
//! without a window:
//!
//! ```text
//! cargo test -p sendling snapshots -- --ignored
//! ```
//!
//! PNGs land in `target/snapshots/`.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use freya::radio::RadioStation;
use freya_testing::prelude::*;
use istmo::plugins::{LinkKind, NetworkState};
use istmo::{Runtime, RuntimeConfig, RuntimeInit};
use istmo_data_store::{DataStoreHost, DesktopDataStoreFactory};
use istmo_file_picker::{DesktopFilePicker, FilePickerClient, FilePickerHost};
use istmo_opener::{DesktopOpener, OpenerClient, OpenerHost};
use sendling_share::{Decline, DeviceType, Progress, WifiNetwork, WifiSecurity};

use crate::controller::Controller;
use crate::memory::{Memory, Remembered};
use crate::service::{
    Device, IncomingFile, IncomingRequest, ItemKind, Outcome, PreparedItem, Radio, Service,
    Visibility,
};
use crate::settings::{Settings, SettingsStore, ThemeMode};
use crate::state::{
    AppState, Draft, Incoming, NetworkStatus, Outgoing, Page, Phase, RecentEntry, RecentKind, Toast,
};

/// Window sizes every screen is rendered at: the default one (no suffix),
/// the smallest the window allows and a large monitor.
const SIZES: [(&str, f32, f32); 3] = [
    ("", 960., 640.),
    ("-min", 600., 560.),
    ("-wide", 1440., 900.),
];

/// The istmo runtime and tokio, once per test process.
struct Shared {
    runtime: Arc<Runtime>,
    tokio: tokio::runtime::Runtime,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let RuntimeInit { runtime, .. } =
            Runtime::init(RuntimeConfig::inline()).expect("istmo runtime");
        runtime.register_host(DataStoreHost::new(DesktopDataStoreFactory));
        runtime.register_host(FilePickerHost::new(DesktopFilePicker::new()));
        runtime.register_host(OpenerHost::new(DesktopOpener::default()));
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio");
        Shared { runtime, tokio }
    })
}

fn render(name: &str, state: AppState) {
    render_with(name, state, |_| {});
}

/// [`render`] after `interact` ran on the mounted screen.
fn render_with(name: &str, state: AppState, interact: impl Fn(&mut TestingRunner)) {
    let states = std::iter::repeat_n(state, SIZES.len());
    for ((suffix, width, height), state) in SIZES.into_iter().zip(states) {
        render_at(
            &format!("{name}{suffix}"),
            (width, height),
            state,
            &interact,
        );
    }
}

fn render_at(
    name: &str,
    size: (f32, f32),
    state: AppState,
    interact: &impl Fn(&mut TestingRunner),
) {
    let shared = shared();
    let _tokio = shared.tokio.enter();
    let store = shared
        .tokio
        .block_on(SettingsStore::open(&shared.runtime))
        .expect("settings store");
    let memory = shared
        .tokio
        .block_on(Memory::open(&shared.runtime))
        .expect("memory");
    let picker = FilePickerClient::from_runtime(&shared.runtime).expect("picker");
    let opener = OpenerClient::from_runtime(&shared.runtime).expect("opener");
    let (service, _events) = Service::start();

    let (mut test, ()) = TestingRunner::new(
        super::app,
        size.into(),
        move |runner| {
            let station = runner.provide_root_context(|| RadioStation::create(state));
            runner.provide_root_context(|| {
                Controller::new(station, service, store, memory, picker, opener)
            });
        },
        1.0,
    );
    test.set_fonts(
        std::iter::once((sendling_tokens::font::FAMILY_UI, crate::shell::FIGTREE)).collect(),
    );
    test.set_default_fonts(&[sendling_tokens::font::FAMILY_UI.into()]);
    test.sync_and_update();
    test.sync_and_update();
    interact(&mut test);
    test.sync_and_update();

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/snapshots");
    std::fs::create_dir_all(&dir).expect("snapshot dir");
    test.render_to_file(dir.join(format!("{name}.png")));
}

fn settings() -> Settings {
    Settings {
        device_name: "Sergio's ThinkPad".to_owned(),
        save_dir: PathBuf::from("/home/sergio/Downloads"),
        theme: ThemeMode::Light,
        ..Settings::default()
    }
}

fn base() -> AppState {
    let mut state = AppState::new(settings(), Remembered::default());
    state.network = NetworkStatus::Listening(41233);
    state.bluetooth = Radio::On;
    state.wifi_ssid = Some("Casa 5G".to_owned());
    state
}

fn ago(minutes: u64) -> SystemTime {
    SystemTime::now()
        .checked_sub(Duration::from_secs(minutes * 60))
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn recent() -> Vec<RecentEntry> {
    vec![
        RecentEntry {
            id: Service::new_transfer_id(),
            title: "Casa 5G".to_owned(),
            peer: "POCO X6".to_owned(),
            size: 0,
            kind: RecentKind::WifiSent {
                ssid: "Casa 5G".to_owned(),
            },
            at: ago(1),
        },
        RecentEntry {
            id: Service::new_transfer_id(),
            title: "IMG_2041.jpg and 4 more".to_owned(),
            peer: "Tablet de Sergio".to_owned(),
            size: 24_300_000,
            kind: RecentKind::Received {
                files: vec![PathBuf::from("/home/sergio/Downloads/IMG_2041.jpg")],
            },
            at: ago(2),
        },
        RecentEntry {
            id: Service::new_transfer_id(),
            title: "https://github.com/SergioRibera/sendling".to_owned(),
            peer: "POCO X6".to_owned(),
            size: 40,
            kind: RecentKind::Text("https://github.com/SergioRibera/sendling".to_owned()),
            at: ago(60),
        },
        RecentEntry {
            id: Service::new_transfer_id(),
            title: "report-q3.pdf".to_owned(),
            peer: "Tablet de Sergio".to_owned(),
            size: 1_200_000,
            kind: RecentKind::Sent,
            at: ago(60 * 26),
        },
    ]
}

fn item(name: &str, size: u64, kind: ItemKind, mime: &str) -> PreparedItem {
    PreparedItem {
        path: PathBuf::from(format!("/home/sergio/{name}")),
        name: name.to_owned(),
        kind,
        size,
        mime_type: mime.to_owned(),
        error: None,
    }
}

fn draft() -> Draft {
    Draft {
        items: vec![
            item("IMG_2041.jpg", 4_800_000, ItemKind::File, "image/jpeg"),
            item("IMG_2042.jpg", 5_100_000, ItemKind::File, "image/jpeg"),
            item("holidays", 14_400_000, ItemKind::Folder { files: 3 }, ""),
            item("notes.txt", 2_000, ItemKind::File, "text/plain"),
        ],
        texts: vec!["https://sergioribera.rs".to_owned()],
        wifi: None,
        preparing: 0,
    }
}

fn device(id: &str, name: &str, kind: DeviceType, reachable: bool) -> Device {
    Device {
        id: id.to_owned(),
        name: name.to_owned(),
        kind,
        addresses: if reachable {
            vec!["192.168.1.20:41233".parse().expect("address")]
        } else {
            Vec::new()
        },
        bluetooth: None,
    }
}

fn outgoing(phase: Phase) -> Outgoing {
    Outgoing {
        id: Service::new_transfer_id(),
        device: device("ABCD", "Tablet de Sergio", DeviceType::Tablet, true),
        draft: draft(),
        phase,
        started: Instant::now(),
        last_fraction: 0.64,
    }
}

fn request() -> IncomingRequest {
    let file = |name: &str, size| IncomingFile {
        name: name.to_owned(),
        size,
        mime_type: "image/jpeg".to_owned(),
    };
    IncomingRequest {
        sender: "Tablet de Sergio".to_owned(),
        device: DeviceType::Tablet,
        pin: "4821".to_owned(),
        files: vec![
            file("IMG_2041.jpg", 4_800_000),
            file("IMG_2042.jpg", 5_100_000),
            file("IMG_2043.jpg", 4_900_000),
            file("IMG_2044.jpg", 4_700_000),
            file("IMG_2045.jpg", 4_800_000),
        ],
        texts: Vec::new(),
        networks: Vec::new(),
        unsupported: 0,
        total: 24_300_000,
    }
}

fn incoming(phase: Phase) -> Incoming {
    Incoming {
        id: Service::new_transfer_id(),
        request: request(),
        phase,
        save_dir: PathBuf::from("/home/sergio/Downloads"),
        available: Some(412_000_000_000),
        dismissed: false,
    }
}

#[test]
#[ignore = "renders PNGs for layout review"]
fn screens() {
    let mut home = base();
    home.recent = recent();
    render("home", home.clone());

    render_with("home-context-menu", home.clone(), |test| {
        test.send_event(PlatformEvent::Mouse {
            name: MouseEventName::MouseDown,
            cursor: (600., 381.).into(),
            button: Some(MouseButton::Right),
        });
    });

    render_with("home-visibility-open", home.clone(), |test| {
        test.click_cursor((128., 183.));
    });

    // The rail's icon, in a window narrow enough for the rail.
    render_at(
        "home-visibility-open-rail",
        (600., 560.),
        home.clone(),
        &|test: &mut TestingRunner| test.click_cursor((32., 90.)),
    );

    render_with("home-visibility-closed-outside", home.clone(), |test| {
        test.click_cursor((128., 183.));
        test.sync_and_update();
        test.click_cursor((600., 500.));
    });

    let mut wired = home.clone();
    wired.wifi_ssid = None;
    wired.link = Some(NetworkState {
        online: true,
        link: LinkKind::Ethernet,
        metered: false,
        expensive: false,
        constrained: false,
    });
    render("home-wired", wired);

    let mut empty = base();
    empty.bluetooth = Radio::Off;
    render("home-empty-bluetooth-off", empty);

    let mut hidden = base();
    hidden.settings.visibility = Visibility::Hidden;
    hidden.network = NetworkStatus::Hidden;
    hidden.nearby_sharing = true;
    render("home-hidden-nearby", hidden);

    let mut crashed = home.clone();
    crashed.crash = Some(crate::crashes::Crash::sample(
        "SIGSEGV (invalid memory access)",
    ));
    render("home-crashed", crashed);

    let mut dark = home.clone();
    dark.settings.theme = ThemeMode::Dark;
    render("home-dark", dark);

    let mut choose = base();
    choose.page = Page::Send;
    choose.draft = draft();
    choose.devices = vec![
        device("ABCD", "Tablet de Sergio", DeviceType::Tablet, true),
        device("EFGH", "POCO X6", DeviceType::Phone, true),
        Device {
            bluetooth: Some([0xBC, 0x7F, 0xA4, 0x00, 0x00, 0x01]),
            ..device("IJKL", "Pixel 8 Pro", DeviceType::Phone, false)
        },
        device("MNOP", "Work laptop", DeviceType::Laptop, true),
    ];
    let mut wifi_draft = base();
    wifi_draft.page = Page::Send;
    wifi_draft.draft = Draft {
        wifi: Some(WifiNetwork {
            ssid: "Casa 5G".to_owned(),
            security: WifiSecurity::WpaPsk,
            password: "correct horse battery".to_owned(),
            hidden: false,
        }),
        ..Draft::default()
    };
    wifi_draft.devices = choose.devices.clone();
    render("send-choose-device", choose);
    render("send-wifi", wifi_draft);

    let mut many = base();
    many.page = Page::Send;
    many.draft = Draft {
        items: (0..26)
            .map(|n| {
                item(
                    &format!("IMG_20261121_1900{n:02}_edit.jpg"),
                    880_000 + n * 1000,
                    ItemKind::File,
                    "image/jpeg",
                )
            })
            .collect(),
        texts: Vec::new(),
        wifi: None,
        preparing: 0,
    };
    many.devices = vec![device("ABCD", "Tablet de Sergio", DeviceType::Tablet, true)];
    render("send-many-items", many);

    let mut waiting = base();
    waiting.page = Page::Send;
    waiting.outgoing = Some(outgoing(Phase::Waiting {
        pin: "4821".to_owned(),
    }));
    render("send-waiting", waiting);

    let mut sending = base();
    sending.page = Page::Send;
    sending.outgoing = Some(outgoing(Phase::Moving {
        progress: Progress {
            transferred: 14_100_000,
            total: 24_302_000,
        },
        started: Instant::now(),
    }));
    render("send-progress", sending);

    for (name, outcome) in [
        ("send-delivered", Outcome::Delivered),
        ("send-declined", Outcome::Declined(Decline::Rejected)),
        ("send-no-space", Outcome::Declined(Decline::NotEnoughSpace)),
        (
            "send-failed",
            Outcome::Failed("The connection was lost.".to_owned()),
        ),
    ] {
        let mut done = base();
        done.page = Page::Send;
        done.outgoing = Some(outgoing(Phase::Done {
            outcome,
            elapsed: Duration::from_secs(2),
        }));
        render(name, done);
    }

    let mut toast = home.clone();
    toast.toast = Some(Toast {
        id: 0,
        message: "Recent cleared".to_owned(),
        undo: Some(Vec::new()),
    });
    toast.recent.clear();
    render("home-undo-toast", toast);

    let mut asking = home;
    asking.incoming = vec![incoming(Phase::Asking)];
    render("receive-request", asking);

    let mut no_space = base();
    let mut full = incoming(Phase::Asking);
    full.available = Some(8_000_000);
    no_space.incoming = vec![full];
    render("receive-no-space", no_space);

    let mut receiving = base();
    receiving.incoming = vec![incoming(Phase::Moving {
        progress: Progress {
            transferred: 9_000_000,
            total: 24_300_000,
        },
        started: Instant::now(),
    })];
    render("receive-progress", receiving);

    let mut received = base();
    received.incoming = vec![incoming(Phase::Done {
        outcome: Outcome::Received {
            files: (1..=5)
                .map(|n| PathBuf::from(format!("/home/sergio/Downloads/IMG_204{n}.jpg")))
                .collect(),
            texts: vec!["https://github.com/SergioRibera/sendling".to_owned()],
            wifi: Vec::new(),
        },
        elapsed: Duration::from_secs(2),
    })];
    render("receive-done", received);

    let mut wifi_request = base();
    let mut network = incoming(Phase::Asking);
    network.request.files.clear();
    network.request.networks = vec!["Casa 5G".to_owned()];
    network.request.total = 0;
    wifi_request.incoming = vec![network];
    render("receive-wifi-request", wifi_request);

    let mut wifi_done = base();
    wifi_done.incoming = vec![incoming(Phase::Done {
        outcome: Outcome::Received {
            files: Vec::new(),
            texts: Vec::new(),
            wifi: vec![WifiNetwork {
                ssid: "Casa 5G".to_owned(),
                security: WifiSecurity::WpaPsk,
                password: "correct horse battery".to_owned(),
                hidden: false,
            }],
        },
        elapsed: Duration::from_secs(1),
    })];
    render("receive-wifi-done", wifi_done);

    // Worst-case names: every label has to truncate or wrap, never overflow.
    let mut long = base();
    long.settings.device_name = "Sergio Alejandro's ThinkPad X1 Carbon Gen 12".to_owned();
    long.settings.save_dir =
        PathBuf::from("/home/sergio/Documents/Received from phones and tablets nearby");
    long.wifi_ssid = Some("Departamento 4B · Red de invitados 5 GHz".to_owned());
    long.recent = recent()
        .into_iter()
        .map(|entry| RecentEntry {
            peer: "Galaxy Tab S9 Ultra de María Fernanda".to_owned(),
            ..entry
        })
        .collect();
    render("home-long-names", long.clone());
    long.page = Page::Send;
    long.draft = draft();
    long.devices = vec![
        device(
            "ABCD",
            "Galaxy Tab S9 Ultra de María Fernanda",
            DeviceType::Tablet,
            true,
        ),
        device("EFGH", "Pixel 9 Pro Fold", DeviceType::Phone, true),
    ];
    render("send-long-names", long);

    let mut settings_page = base();
    settings_page.page = Page::Settings;
    render("settings", settings_page);
}
