//! Boots GPUI, opens the window, and runs the automated modes.

use crate::assets::{Assets, INTER};
use crate::chat::conversation::{ClearSelection, CopySelection};
use crate::cli::{BenchKind, Cli};
use crate::demo::{self, DemoBackend};
use crate::login::Mode;
use crate::palette::Palette;
use crate::selection::{Pos, Selection};
use crate::shell::{AppView, apply_theme};
use crate::state::UiState;
use crate::stats::{Stats, idle_line};
use crate::ui::ActivePalette;
use gpui::{
    ActivationPolicy, App, AppContext as _, Bounds, Entity, Global, KeyBinding, TitlebarOptions,
    WindowBounds, WindowHandle, WindowOptions, px, size,
};
use std::borrow::Cow;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use zapfast::backend::Event;
use zapfast::i18n::Locale;
use zapfast::model::Action;

/// The name in the title bar and the menu bar; the app crate owns the real one.
pub const APP_NAME: &str = "ZapFast GPUI (telas)";

/// A keystroke with the platform's secondary modifier: `KeyBinding::new` only
/// takes explicit modifiers (the `secondary-` alias needs `KeyBinding::load`).
#[cfg(target_os = "macos")]
macro_rules! secondary {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}

#[cfg(not(target_os = "macos"))]
macro_rules! secondary {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

/// Keeps the demo backend alive for the life of the app.
pub struct DemoHandle(pub Entity<DemoBackend>);

impl Global for DemoHandle {}

pub fn run(cli: Cli) {
    let app = gpui_platform::application().with_assets(Assets);
    // Automated runs must be an Accessory app before the run loop starts:
    // switching the policy inside `boot`, after launch, still lets macOS hand
    // the window focus.
    let app = if cli.automated() && cfg!(target_os = "macos") {
        app.with_windowing(gpui::WindowingRequest::Headless)
    } else {
        app
    };
    app.run(move |cx: &mut App| boot(cli, cx));
}

/// Prepares the globals every window needs: fonts, the component theme, the
/// palette, key bindings and the menu bar. Tests use it too.
pub fn init(dark: Option<bool>, cx: &mut App) {
    if let Err(error) = cx.text_system().add_fonts(vec![Cow::Borrowed(INTER)]) {
        eprintln!("could not load Inter: {error:#}");
    }
    gpui_component::init(cx);
    let palette = match dark {
        Some(dark) => Palette::for_appearance(dark),
        None => Palette::for_window(cx.window_appearance()),
    };
    cx.set_global(ActivePalette(palette));
    apply_theme(palette, cx);
    crate::timefmt::use_fixed_offset(0);
    crate::timefmt::set_now(demo::now());
}

fn boot(cli: Cli, cx: &mut App) {
    init(cli.dark, cx);
    crate::menus::install(APP_NAME, cx);
    cx.bind_keys([
        // The secondary modifier is Cmd on macOS and Ctrl elsewhere.
        KeyBinding::new(secondary!("c"), CopySelection, Some("Conversation")),
        KeyBinding::new("escape", ClearSelection, Some("Conversation")),
    ]);

    let background = cli.automated();
    let window_size = size(px(1200.), px(800.));
    let bounds = if background {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        match cx.primary_display() {
            Some(display) => {
                let screen = display.bounds();
                Bounds::new(
                    gpui::point(
                        screen.right() - window_size.width,
                        screen.bottom() - window_size.height,
                    ),
                    window_size,
                )
            }
            None => Bounds::centered(None, window_size, cx),
        }
    } else {
        Bounds::centered(None, window_size, cx)
    };
    let started = Instant::now();
    let state = cx.new(|_| UiState::new(Locale::PortugueseBrazil));
    let backend = DemoBackend::start(&state, cli.start, cx);
    cx.set_global(DemoHandle(backend));
    let stats = Stats::new();
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_NAME.into()),
                    ..Default::default()
                }),
                focus: !background,
                // GPUI paints an unfocused window at most every 33 ms by
                // default; a background run measures the app itself.
                inactive_frame_interval: if background {
                    None
                } else {
                    WindowOptions::default().inactive_frame_interval
                },
                low_power_frame_interval: if background {
                    None
                } else {
                    WindowOptions::default().low_power_frame_interval
                },
                ..Default::default()
            },
            {
                let (state, stats, dark) = (state.clone(), stats.clone(), cli.dark);
                move |window, cx| {
                    let view = cx.new(|cx| AppView::new(state, stats, dark, window, cx));
                    cx.new(|cx| gpui_component::Root::new(view, window, cx))
                }
            },
        )
        .expect("the window opens");
    if !background {
        cx.activate(true);
    }

    match (&cli.bench, &cli.snapshot) {
        (Some((BenchKind::Idle, seconds)), _) => idle_bench(stats, *seconds, started, cx),
        (_, Some(dir)) => snapshot(window, state, dir.clone(), cli.start, cx),
        _ => {}
    }
}

/// Waits `seconds`, then reports how often the views rendered in the last
/// `seconds - 2` of them. The bench opens the group chat first, so the
/// number covers the conversation, the list and the composer.
fn idle_bench(stats: std::rc::Rc<Stats>, seconds: u64, started: Instant, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(
                (started + Duration::from_secs(seconds)).saturating_duration_since(Instant::now()),
            )
            .await;
        let since = started + Duration::from_secs(2);
        println!("{}", idle_line(stats.renders_since(since), seconds));
        cx.update(|cx| cx.quit());
    })
    .detach();
}

fn app_of(window: WindowHandle<gpui_component::Root>, cx: &mut App) -> Entity<AppView> {
    window
        .read_with(cx, |root, _| {
            root.view()
                .clone()
                .downcast::<AppView>()
                .expect("the root view is the app view")
        })
        .expect("the window is open")
}

/// Saves one PNG per screen: the QR login, the pairing code, the chat list,
/// an open chat, a selection across messages, a reply being composed, and the
/// reaction bar.
fn snapshot(
    window: WindowHandle<gpui_component::Root>,
    state: Entity<UiState>,
    dir: PathBuf,
    start: demo::Start,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let report = |message: String| println!("{message}");
        if let Err(error) = std::fs::create_dir_all(&dir) {
            report(format!(
                "SNAPSHOT unsupported: cannot create {}: {error}",
                dir.display()
            ));
            cx.update(|cx| cx.quit());
            return;
        }
        type Step = Box<dyn Fn(&Entity<AppView>, &Entity<UiState>, &mut Window, &mut App)>;
        use gpui::Window;
        let group = demo::GROUP.to_owned();
        let mut steps: Vec<(&str, Step)> = Vec::new();
        if start == demo::Start::Login {
            steps.push(("login-qr", Box::new(|_, _, _, _| {})));
            steps.push((
                "login-phone",
                Box::new(|app, state, _, cx| {
                    app.read(cx)
                        .login()
                        .clone()
                        .update(cx, |login, cx| login.set_mode(Mode::Phone, cx));
                    state.update(cx, |state, cx| {
                        state.apply_event(
                            Event::Link(zapfast::backend::LinkStatus::Unlinked {
                                qr: None,
                                pair_code: Some(demo::DEMO_PAIR_CODE.to_owned()),
                                pairing_phone: Some("5511911110001".to_owned()),
                            }),
                            cx,
                        )
                    });
                }),
            ));
            steps.push((
                "connected",
                Box::new(|_, state, _, cx| {
                    state.update(cx, |state, cx| {
                        state.apply_event(Event::Link(zapfast::backend::LinkStatus::Connected), cx);
                        state.apply_event(Event::Chats(demo::chats()), cx);
                        for event in demo::avatar_events() {
                            state.apply_event(event, cx);
                        }
                    });
                }),
            ));
        } else {
            steps.push(("chats", Box::new(|_, _, _, _| {})));
        }
        steps.push((
            "chat",
            Box::new(move |_, state, _, cx| {
                let group = group.clone();
                state.update(cx, |state, cx| state.dispatch(Action::OpenChat(group), cx));
            }),
        ));
        steps.push((
            "chat-selection",
            Box::new(|app, _, _, cx| {
                let Some(panel) = app.read(cx).panel().cloned() else {
                    return;
                };
                let conversation = panel.read(cx).conversation().clone();
                conversation.update(cx, |view, cx| {
                    let last = view.message_count() - 1;
                    view.set_selection(
                        Some(Selection::new(
                            Pos::new(last - 5, 4),
                            Pos::new(last - 1, 12),
                        )),
                        cx,
                    );
                });
            }),
        ));
        steps.push((
            "chat-reply",
            Box::new(|app, _, _, cx| {
                let Some(panel) = app.read(cx).panel().cloned() else {
                    return;
                };
                let conversation = panel.read(cx).conversation().clone();
                conversation.update(cx, |view, cx| {
                    view.set_selection(None, cx);
                    let last = view.message_count() - 2;
                    view.reply_to(last, cx);
                });
            }),
        ));
        steps.push((
            "chat-reactions",
            Box::new(|app, _, _, cx| {
                let Some(panel) = app.read(cx).panel().cloned() else {
                    return;
                };
                let conversation = panel.read(cx).conversation().clone();
                conversation.update(cx, |view, cx| {
                    let last = view.message_count() - 3;
                    view.show_menu(last, crate::chat::conversation::MenuKind::Reactions, cx);
                });
            }),
        ));
        for (name, step) in steps {
            let app = cx.update(|cx| app_of(window, cx));
            let ran = cx.update(|cx| {
                window
                    .update(cx, |_, window, cx| step(&app, &state, window, cx))
                    .is_ok()
            });
            if !ran {
                break;
            }
            // A few frames to lay out, decode the avatars and paint.
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;
            let image = cx.update(|cx| {
                cx.update_window(window.into(), |_, window, cx| {
                    // Draw now rather than trust the frame loop, which pauses
                    // while the window is occluded.
                    window.draw(cx).clear(cx);
                    window.render_to_image()
                })
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()))
            });
            match image {
                Ok(image) => {
                    let path = dir.join(format!("{name}.png"));
                    match image.save(&path) {
                        Ok(()) => report(format!(
                            "SNAPSHOT {} {}x{}",
                            path.display(),
                            image.width(),
                            image.height()
                        )),
                        Err(error) => report(format!(
                            "SNAPSHOT unsupported: cannot write {}: {error}",
                            path.display()
                        )),
                    }
                }
                Err(error) => {
                    report(format!("SNAPSHOT unsupported: {error}"));
                    break;
                }
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}
