//! The window's root view: the login screen until the account is linked, then
//! the chat list beside the open chat. It holds the [`Store`] and observes only
//! the entities it draws, so an idle app renders nothing.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, img, px,
};
use gpui_component::{Theme, ThemeMode};
use zapfast::settings::ThemeChoice;

use crate::bench::Stats;
use crate::palette::Palette;
use crate::state::{
    ChatList, ChatListEvent, RecordingEvent, Session, SettingsEvent, Store, StoreEvent, VoiceEvent,
};
use crate::ui::{ActivePalette, palette};
use crate::views::avatar::Avatars;
use crate::views::call::CallScreen;
use crate::views::call_log::{CallLogEvent, CallLogPage};
use crate::views::chat_list::{ChatListView, ChatListViewEvent};
use crate::views::login::LoginView;
use crate::views::new_chat::{NewChat, NewChatEvent};
use crate::views::panel::{ChatPanel, PanelEvent};
use crate::views::settings::{SettingsView, SettingsViewEvent};
use crate::views::toast::{self, LIFETIME, Toast, ToastKind};
use crate::views::viewer::{Viewer, ViewerEvent, ViewerItem};

pub const SIDEBAR_WIDTH: f32 = 400.0;

/// Makes gpui-component's theme (used by the text area) match the palette.
pub fn apply_theme(palette: Palette, cx: &mut gpui::App) {
    Theme::change(
        if palette.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    Theme::update(cx, |theme| {
        theme.colors.foreground = palette.text;
        theme.colors.background = palette.surface;
        theme.colors.muted_foreground = palette.secondary;
        theme.colors.caret = palette.text;
        theme.colors.selection = palette.selection;
        theme.colors.input = palette.outline;
        theme.cursor_blink = caret_policy(true);
    });
}

/// A caret that blinks for a few seconds after typing, then rests; steady (no
/// timer at all) while the window is not the active one. gpui-component only
/// restarts the blink on activation and never stops it on deactivation
/// (gpui-base input/base/state.rs:972-985), so the policy does it.
pub fn caret_policy(window_active: bool) -> gpui_component::input::CursorBlink {
    use gpui_component::input::CursorBlink;
    if window_active {
        CursorBlink::blinking(std::time::Duration::from_millis(530))
            .with_idle_timeout(std::time::Duration::from_secs(4))
    } else {
        CursorBlink::steady()
    }
}

/// Sets the palette the window is forced to, or the system's, and draws it.
fn paint_appearance(forced: &Cell<Option<bool>>, window: &mut Window, cx: &mut gpui::App) {
    let palette = match forced.get() {
        Some(dark) => Palette::for_appearance(dark),
        None => Palette::for_window(window.appearance()),
    };
    cx.set_global(ActivePalette(palette));
    apply_theme(palette, cx);
    window.refresh();
}

pub struct Shell {
    store: Entity<Store>,
    session: Entity<Session>,
    chats: Entity<ChatList>,
    avatars: Entity<Avatars>,
    login: Entity<LoginView>,
    list: Entity<ChatListView>,
    panel: Option<Entity<ChatPanel>>,
    /// The picture viewer, over the whole window while it is open.
    viewer: Option<Entity<Viewer>>,
    /// The settings page, over the whole window while it is open.
    settings_view: Option<Entity<SettingsView>>,
    _settings_events: Option<Subscription>,
    /// The new-chat page, over the chat list while it is open.
    new_chat: Option<Entity<NewChat>>,
    _new_chat_events: Option<Subscription>,
    /// The call: a card while it rings, a screen over the window otherwise.
    call_screen: Entity<CallScreen>,
    call_shown: bool,
    /// The call history, over the chat list while it is open.
    call_log: Option<Entity<CallLogPage>>,
    _call_log_events: Option<Subscription>,
    /// The appearance the window is forced to (`Some(dark)`), `None` to
    /// follow the system: the command line's, else the settings' theme.
    forced: Rc<Cell<Option<bool>>>,
    /// Whether the command line forced it, which settings do not override.
    cli_forced: bool,
    /// What listens to the open panel and the viewer.
    _panel_events: Option<Subscription>,
    _viewer_events: Option<Subscription>,
    stats: Rc<Stats>,
    focus: FocusHandle,
    /// The notice over the bottom of the window, and which one it is, so an
    /// older notice's timer never takes a newer one away.
    toast: Option<Toast>,
    toast_seq: u64,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        store: Entity<Store>,
        stats: Rc<Stats>,
        forced_dark: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (session, chats) = {
            let store = store.read(cx);
            (store.session.clone(), store.chats.clone())
        };
        let avatars = cx.new(|_| Avatars::default());
        let login = cx.new(|cx| LoginView::new(store.clone(), window, cx));
        let list = cx.new(|cx| ChatListView::new(store.clone(), avatars.clone(), window, cx));
        let on_open = cx.subscribe_in(
            &chats,
            window,
            |this, _, event: &ChatListEvent, window, cx| {
                if let ChatListEvent::Opened(open) = event {
                    this.show_chat(open.clone(), window, cx);
                }
            },
        );
        let forced = Rc::new(Cell::new(forced_dark));
        let appearance = window.observe_window_appearance({
            let forced = forced.clone();
            move |window, cx| paint_appearance(&forced, window, cx)
        });
        let on_settings = cx.subscribe_in(
            &store.read(cx).settings.clone(),
            window,
            |this, _, _: &SettingsEvent, window, cx| this.follow_theme(window, cx),
        );
        let on_menu = cx.subscribe_in(
            &list,
            window,
            |this, _, event: &ChatListViewEvent, window, cx| match event {
                ChatListViewEvent::OpenSettings => this.open_settings(window, cx),
                ChatListViewEvent::NewChat => this.open_new_chat(window, cx),
                ChatListViewEvent::Calls => this.open_call_log(window, cx),
            },
        );
        let call_screen = {
            let (store, avatars) = (store.clone(), avatars.clone());
            cx.new(|cx| CallScreen::new(store, avatars, cx))
        };
        // The shell draws again only when a call comes or goes: the call
        // screen follows the rest of the call by itself.
        let on_call = cx.observe(&store.read(cx).calls.clone(), |this, calls, cx| {
            let shown = calls.read(cx).call().is_some();
            if shown != this.call_shown {
                this.call_shown = shown;
                cx.notify();
            }
        });
        // GPUI redraws every view when the window gains or loses focus; the
        // idle benchmark discounts that, and the store reads or leaves a chat
        // unread by whether the window is the one in front.
        let activation_stats = stats.clone();
        let activation_store = store.clone();
        let activation = cx.observe_window_activation(window, move |_, window, cx| {
            activation_stats.activation_changed();
            let active = window.is_window_active();
            Theme::update(cx, |theme| theme.cursor_blink = caret_policy(active));
            activation_store.update(cx, |store, cx| store.set_window_active(active, cx));
        });
        let on_voice = cx.subscribe(
            &store.read(cx).voice.clone(),
            |this, _, event: &VoiceEvent, cx| {
                if let VoiceEvent::Error(error) = event {
                    this.show_toast(
                        Toast {
                            text: format!("Não foi possível tocar o áudio: {error}"),
                            kind: ToastKind::Error,
                        },
                        cx,
                    );
                }
            },
        );
        let on_recording = cx.subscribe(
            &store.read(cx).recording.clone(),
            |this, _, event: &RecordingEvent, cx| {
                if let RecordingEvent::Error(error) = event {
                    this.show_toast(
                        Toast {
                            text: format!("Não foi possível gravar: {error}"),
                            kind: ToastKind::Error,
                        },
                        cx,
                    );
                }
            },
        );
        let on_store = cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
            if let Some(toast) = Toast::from_event(event) {
                this.show_toast(toast, cx);
            }
        });
        let subscriptions = vec![
            cx.observe(&session, |_, _, cx| cx.notify()),
            on_store,
            on_voice,
            on_recording,
            on_open,
            on_settings,
            on_menu,
            on_call,
            appearance,
            activation,
        ];
        let mut this = Self {
            store,
            session,
            chats,
            avatars,
            login,
            list,
            panel: None,
            viewer: None,
            settings_view: None,
            _settings_events: None,
            new_chat: None,
            _new_chat_events: None,
            call_screen,
            call_shown: false,
            call_log: None,
            _call_log_events: None,
            forced: forced.clone(),
            cli_forced: forced_dark.is_some(),
            _panel_events: None,
            _viewer_events: None,
            stats,
            focus: cx.focus_handle(),
            toast: None,
            toast_seq: 0,
            _subscriptions: subscriptions,
        };
        let open = this.chats.read(cx).open.clone();
        this.show_chat(open, window, cx);
        this.follow_theme(window, cx);
        this
    }

    /// Shows `toast` over the window for [`LIFETIME`], in place of any other.
    /// The only timer is one sleep per notice.
    pub fn show_toast(&mut self, toast: Toast, cx: &mut Context<Self>) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some(toast);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LIFETIME).await;
            this.update(cx, |this, cx| {
                if this.toast_seq == seq {
                    this.dismiss_toast(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.toast.take().is_some() {
            cx.notify();
        }
    }

    pub fn toast(&self) -> Option<&Toast> {
        self.toast.as_ref()
    }

    /// Takes the theme the settings choose (unless the command line forced
    /// one): light, dark, or the system's.
    fn follow_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cli_forced {
            return;
        }
        let theme = self.store.read(cx).settings.read(cx).get().theme;
        let chosen = match theme {
            ThemeChoice::Light => Some(false),
            ThemeChoice::Dark => Some(true),
            ThemeChoice::System | ThemeChoice::Messages => None,
        };
        if self.forced.replace(chosen) != chosen {
            paint_appearance(&self.forced, window, cx);
        }
    }

    /// Opens the new-chat page over the chat list.
    pub fn open_new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_chat.is_some() {
            return;
        }
        let store = self.store.clone();
        let page = cx.new(|cx| NewChat::new(store, window, cx));
        self._new_chat_events = Some(cx.subscribe_in(
            &page,
            window,
            |this, _, NewChatEvent::Close, window, cx| this.close_new_chat(window, cx),
        ));
        self.new_chat = Some(page);
        cx.notify();
    }

    /// Closes the new-chat page: the open chat, or the shell, has the keys.
    pub fn close_new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_chat.take().is_none() {
            return;
        }
        self._new_chat_events = None;
        match &self.panel {
            Some(panel) => {
                let handle = panel.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub fn new_chat(&self) -> Option<&Entity<NewChat>> {
        self.new_chat.as_ref()
    }

    /// Opens the call history over the chat list.
    pub fn open_call_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.call_log.is_some() {
            return;
        }
        let store = self.store.clone();
        let page = cx.new(|cx| CallLogPage::new(store, cx));
        self._call_log_events = Some(cx.subscribe_in(
            &page,
            window,
            |this, _, CallLogEvent::Close, window, cx| this.close_call_log(window, cx),
        ));
        window.focus(&page.read(cx).focus_handle(cx), cx);
        self.call_log = Some(page);
        cx.notify();
    }

    /// Closes the call history: the open chat, or the shell, has the keys.
    pub fn close_call_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.call_log.take().is_none() {
            return;
        }
        self._call_log_events = None;
        match &self.panel {
            Some(panel) => {
                let handle = panel.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub fn call_log(&self) -> Option<&Entity<CallLogPage>> {
        self.call_log.as_ref()
    }

    pub fn call_screen(&self) -> &Entity<CallScreen> {
        &self.call_screen
    }

    /// Whether the call screen (or the card of a ringing call) is up.
    pub fn call_visible(&self) -> bool {
        self.call_shown
    }

    /// Opens the settings page over the window.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_view.is_some() {
            return;
        }
        let settings = self.store.read(cx).settings.clone();
        let page = cx.new(|cx| SettingsView::new(settings, cx));
        self._settings_events = Some(cx.subscribe_in(
            &page,
            window,
            |this, _, SettingsViewEvent::Close, window, cx| this.close_settings(window, cx),
        ));
        window.focus(&page.read(cx).focus_handle(cx), cx);
        self.settings_view = Some(page);
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_view.take().is_none() {
            return;
        }
        self._settings_events = None;
        match &self.panel {
            Some(panel) => {
                let handle = panel.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub fn settings_view(&self) -> Option<&Entity<SettingsView>> {
        self.settings_view.as_ref()
    }

    /// Opens the pane of `chat`, or closes it with `None`.
    fn show_chat(&mut self, chat: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = chat.map(|chat| {
            let conversation = self
                .store
                .update(cx, |store, cx| store.conversation(&chat, cx));
            let (store, avatars, stats) =
                (self.store.clone(), self.avatars.clone(), self.stats.clone());
            cx.new(|cx| ChatPanel::new(store, conversation, avatars, stats, window, cx))
        });
        self.viewer = None;
        self._viewer_events = None;
        self._panel_events = self.panel.as_ref().map(|panel| {
            cx.subscribe_in(panel, window, |this, _, event: &PanelEvent, window, cx| {
                let PanelEvent::OpenViewer { items, index } = event;
                this.open_viewer(items.clone(), *index, window, cx);
            })
        });
        if let Some(panel) = &self.panel {
            let handle = panel.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// Opens the picture viewer over the window.
    pub fn open_viewer(
        &mut self,
        items: Vec<ViewerItem>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let viewer = cx.new(|cx| Viewer::new(items, index, cx));
        self._viewer_events = Some(cx.subscribe_in(
            &viewer,
            window,
            |this, _, ViewerEvent::Close, window, cx| this.close_viewer(window, cx),
        ));
        window.focus(&viewer.read(cx).focus_handle(cx), cx);
        self.viewer = Some(viewer);
        cx.notify();
    }

    /// Closes the picture viewer, and the chat has the keys again.
    pub fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.take().is_none() {
            return;
        }
        self._viewer_events = None;
        if let Some(panel) = &self.panel {
            let handle = panel.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    pub fn viewer(&self) -> Option<&Entity<Viewer>> {
        self.viewer.as_ref()
    }

    pub fn stats(&self) -> Rc<Stats> {
        self.stats.clone()
    }

    pub fn store(&self) -> &Entity<Store> {
        &self.store
    }

    pub fn login(&self) -> &Entity<LoginView> {
        &self.login
    }

    pub fn chat_list(&self) -> &Entity<ChatListView> {
        &self.list
    }

    pub fn panel(&self) -> Option<&Entity<ChatPanel>> {
        self.panel.as_ref()
    }
}

impl Focusable for Shell {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.stats.render();
        let p = palette(cx);
        if self.session.read(cx).needs_login() {
            return div()
                .size_full()
                .key_context("Shell")
                .track_focus(&self.focus)
                .child(self.login.clone())
                .into_any_element();
        }
        let right = match &self.panel {
            Some(panel) => div().size_full().child(panel.clone()).into_any_element(),
            None => div()
                .id("no-chat")
                .role(Role::Group)
                .aria_label("Nenhuma conversa aberta")
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .bg(p.window)
                .child(img("logo.svg").size(px(72.)))
                .child(div().text_size(px(28.)).text_color(p.text).child("ZapFast"))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(p.secondary)
                        .child(SharedString::from("Escolha uma conversa para começar.")),
                )
                .into_any_element(),
        };
        div()
            .size_full()
            .relative()
            .flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            .bg(p.window)
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(SIDEBAR_WIDTH))
                    .h_full()
                    .border_r_1()
                    .border_color(p.outline)
                    .child(self.list.clone())
                    .children(self.new_chat.clone())
                    .children(self.call_log.clone()),
            )
            .child(div().flex_1().min_w_0().h_full().child(right))
            .children(self.viewer.clone())
            .children(self.settings_view.clone())
            .children(self.call_shown.then(|| self.call_screen.clone()))
            .children(self.toast.as_ref().map(|toast| {
                let shell = cx.entity().downgrade();
                toast::element(toast, p, move |_, cx| {
                    shell.update(cx, |shell, cx| shell.dismiss_toast(cx)).ok();
                })
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{self, ANA, PAGE};
    use crate::views::testing::launch;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_picture_opens_in_the_viewer_zooms_and_escape_closes_it(cx: &mut TestAppContext) {
        let demo = launch(cx, true);
        let store = demo.store.clone();
        let (shell, cx) = cx.add_window_view({
            let store = store.clone();
            move |window, cx| Shell::new(store, Stats::new(), Some(true), window, cx)
        });
        store.update(cx, |store, cx| store.open_chat(Some(ANA.to_owned()), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let view = shell
            .read_with(cx, |shell, cx| {
                shell
                    .panel()
                    .map(|panel| panel.read(cx).conversation().clone())
            })
            .expect("the panel opened");
        let photo = view
            .read_with(cx, |view, _| {
                (0..view.message_count()).find(|&i| {
                    matches!(
                        view.message(i).message.content,
                        zapfast::model::Content::Image { .. }
                    )
                })
            })
            .expect("a photo in the first page");
        // The first click downloads the picture, the second opens it.
        view.update(cx, |view, cx| view.media_clicked(photo, cx));
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.viewer().is_none()));
        view.update(cx, |view, cx| view.media_clicked(photo, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let viewer = shell
            .read_with(cx, |shell, _| shell.viewer().cloned())
            .expect("the viewer opened");
        assert_eq!(viewer.read_with(cx, |v, _| v.count()), 1);

        cx.update(|window, cx| {
            viewer.update(cx, |viewer, cx| {
                viewer.zoom_by(crate::views::viewer::ZOOM_STEP, None, window, cx)
            })
        });
        assert_eq!(
            viewer.read_with(cx, |v, _| v.zoom().scale),
            crate::views::viewer::ZOOM_STEP
        );
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.viewer().is_none()));
    }

    #[gpui::test]
    fn the_new_chat_page_lists_people_and_starts_a_chat_with_one_or_a_number(
        cx: &mut TestAppContext,
    ) {
        use crate::demo::{DANIEL, contacts};
        use crate::views::new_chat::Row;
        let demo = launch(cx, true);
        let store = demo.store.clone();
        let (shell, cx) = cx.add_window_view({
            let store = store.clone();
            move |window, cx| Shell::new(store, Stats::new(), Some(true), window, cx)
        });
        let open_page = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| shell.update(cx, |shell, cx| shell.open_new_chat(window, cx)));
            cx.update(|window, cx| window.draw(cx).clear(cx));
            shell
                .read_with(cx, |shell, _| shell.new_chat().cloned())
                .expect("the page opened")
        };
        let page = open_page(cx);
        assert_eq!(
            page.read_with(cx, |page, _| page.rows().len()),
            contacts().len()
        );

        // Typing narrows the list; a pick opens the chat that did not exist.
        cx.simulate_input("daniel");
        cx.run_until_parked();
        let rows = page.read_with(cx, |page, _| page.rows().to_vec());
        assert!(matches!(&rows[..], [Row::Person(person)] if person.id == DANIEL));
        page.update(cx, |page, cx| page.choose(0, cx));
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.new_chat().is_none()));
        store.read_with(cx, |store, cx| {
            let list = store.chats.read(cx);
            assert_eq!(list.open.as_deref(), Some(DANIEL));
            assert_eq!(list.chat(DANIEL).unwrap().name, "Daniel Rocha");
        });

        // A number nobody saved: the first row starts a chat with it.
        let page = open_page(cx);
        cx.simulate_input("+55 11 91234-5678");
        cx.run_until_parked();
        let first = page.read_with(cx, |page, _| page.rows().first().cloned());
        let number = "5511912345678@s.whatsapp.net";
        assert!(matches!(first, Some(Row::Number { ref id, .. }) if id == number));
        page.update(cx, |page, cx| page.choose(0, cx));
        cx.run_until_parked();
        store.read_with(cx, |store, cx| {
            let list = store.chats.read(cx);
            assert_eq!(list.open.as_deref(), Some(number));
            assert_eq!(list.chat(number).unwrap().name, "+5511912345678");
        });

        // Escape leaves the page without choosing anything.
        let _ = open_page(cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.new_chat().is_none()));
    }

    #[gpui::test]
    fn a_clip_the_player_could_not_play_says_so_in_a_notice(cx: &mut TestAppContext) {
        use crate::state::VoiceEvent;
        let demo = launch(cx, true);
        let store = demo.store.clone();
        let (shell, cx) = cx.add_window_view({
            let store = store.clone();
            move |window, cx| Shell::new(store, Stats::new(), Some(true), window, cx)
        });
        let voice = store.read_with(cx, |store, _| store.voice.clone());
        voice.update(cx, |_, cx| {
            cx.emit(VoiceEvent::Error("The clip is empty".into()))
        });
        let toast = shell.read_with(cx, |shell, _| shell.toast().cloned());
        let toast = toast.expect("a notice");
        assert_eq!(toast.kind, ToastKind::Error);
        assert!(toast.text.starts_with("Não foi possível tocar o áudio"));
        // A clip that merely ended says nothing.
        shell.update(cx, |shell, cx| shell.dismiss_toast(cx));
        voice.update(cx, |_, cx| cx.emit(VoiceEvent::Finished("m1".into())));
        assert!(shell.read_with(cx, |shell, _| shell.toast().is_none()));
    }

    #[gpui::test]
    fn a_notice_shows_is_replaced_and_goes_away_by_itself(cx: &mut TestAppContext) {
        let demo = launch(cx, true);
        let store = demo.store.clone();
        let (shell, cx) = cx.add_window_view({
            let store = store.clone();
            move |window, cx| Shell::new(store, Stats::new(), Some(true), window, cx)
        });
        let text = |shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext| {
            shell.read_with(cx, |shell, _| shell.toast().map(|toast| toast.text.clone()))
        };
        assert_eq!(text(&shell, cx), None);

        store.update(cx, |_, cx| cx.emit(StoreEvent::Info("um".into())));
        assert_eq!(text(&shell, cx).as_deref(), Some("um"));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        // A newer notice replaces it, and the first one's timer, firing
        // later, does not take the newer one away.
        cx.executor().advance_clock(LIFETIME / 2);
        store.update(cx, |_, cx| cx.emit(StoreEvent::Error("dois".into())));
        cx.executor()
            .advance_clock(LIFETIME / 2 + std::time::Duration::from_millis(1));
        cx.run_until_parked();
        assert_eq!(text(&shell, cx).as_deref(), Some("dois"));

        cx.executor().advance_clock(LIFETIME);
        cx.run_until_parked();
        assert_eq!(text(&shell, cx), None);

        // A click takes it away too.
        store.update(cx, |_, cx| cx.emit(StoreEvent::Info("três".into())));
        shell.update(cx, |shell, cx| shell.dismiss_toast(cx));
        assert_eq!(text(&shell, cx), None);
    }

    #[gpui::test]
    fn the_settings_page_opens_follows_the_theme_and_escape_closes_it(cx: &mut TestAppContext) {
        let demo = launch(cx, true);
        let store = demo.store.clone();
        let (shell, cx) = cx.add_window_view({
            let store = store.clone();
            move |window, cx| Shell::new(store, Stats::new(), None, window, cx)
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(shell.read_with(cx, |shell, _| shell.settings_view().is_some()));

        // The theme the reader picks becomes the app's palette at once.
        let settings = store.read_with(cx, |store, _| store.settings.clone());
        settings.update(cx, |s, cx| {
            s.update(|s| s.theme = zapfast::settings::ThemeChoice::Light, cx)
        });
        assert!(!cx.update(|_, cx| crate::ui::palette(cx).dark));
        settings.update(cx, |s, cx| {
            s.update(|s| s.theme = zapfast::settings::ThemeChoice::Dark, cx)
        });
        assert!(cx.update(|_, cx| crate::ui::palette(cx).dark));

        // The switches the store reads follow the settings.
        settings.update(cx, |s, cx| {
            s.update(
                |s| {
                    s.auto_download = false;
                    s.send_read_receipts = false;
                },
                cx,
            )
        });
        assert!(!store.read_with(cx, |store, _| store.auto_download));
        assert!(!store.read_with(cx, |store, _| store.send_read_receipts));

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.settings_view().is_none()));
    }

    #[gpui::test]
    fn a_forced_appearance_is_not_overridden_by_the_settings(cx: &mut TestAppContext) {
        let demo = launch(cx, true);
        let store = demo.store.clone();
        let (_shell, cx) = cx.add_window_view({
            let store = store.clone();
            move |window, cx| Shell::new(store, Stats::new(), Some(true), window, cx)
        });
        let settings = store.read_with(cx, |store, _| store.settings.clone());
        settings.update(cx, |s, cx| {
            s.update(|s| s.theme = zapfast::settings::ThemeChoice::Light, cx)
        });
        assert!(cx.update(|_, cx| crate::ui::palette(cx).dark));
    }

    #[gpui::test]
    fn login_gives_way_to_the_chats_once_linked_and_a_chat_opens_and_closes(
        cx: &mut TestAppContext,
    ) {
        let demo = launch(cx, false);
        let store = demo.store.clone();
        let (shell, cx) = cx.add_window_view({
            let store = store.clone();
            move |window, cx| Shell::new(store, Stats::new(), Some(true), window, cx)
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(store.read_with(cx, |s, cx| s.session.read(cx).needs_login()));
        assert!(shell.read_with(cx, |shell, _| shell.panel().is_none()));

        // The phone accepts the link: the chat list takes the window.
        demo::start(&demo.injector);
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(!store.read_with(cx, |s, cx| s.session.read(cx).needs_login()));
        assert_eq!(
            shell.read_with(cx, |shell, cx| shell
                .chat_list()
                .read(cx)
                .visible_ids()
                .len()),
            5
        );
        assert!(shell.read_with(cx, |shell, _| shell.panel().is_none()));

        // Opening a chat shows its conversation, loaded from the backend.
        store.update(cx, |store, cx| store.open_chat(Some(ANA.to_owned()), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let panel = shell
            .read_with(cx, |shell, _| shell.panel().cloned())
            .expect("the panel opened");
        assert_eq!(panel.read_with(cx, |panel, _| panel.chat().clone()), ANA);
        assert_eq!(
            panel.read_with(cx, |panel, cx| panel
                .conversation()
                .read(cx)
                .message_count()),
            PAGE
        );

        // Closing it goes back to the empty pane.
        store.update(cx, |store, cx| store.open_chat(None, cx));
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.panel().is_none()));
    }

    #[gpui::test]
    fn a_window_in_the_background_does_not_read_the_open_chat(cx: &mut TestAppContext) {
        let demo = launch(cx, true);
        let store = demo.store.clone();
        let unread = |cx: &mut TestAppContext| {
            store.read_with(cx, |s, cx| s.chats.read(cx).chat(ANA).unwrap().unread)
        };
        store.update(cx, |store, cx| store.set_window_active(false, cx));
        store.update(cx, |store, cx| store.open_chat(Some(ANA.to_owned()), cx));
        cx.run_until_parked();
        assert!(
            unread(cx) > 0,
            "an open chat behind other windows stays unread"
        );
        store.update(cx, |store, cx| store.set_window_active(true, cx));
        cx.run_until_parked();
        assert_eq!(unread(cx), 0, "coming back to the front reads it");
    }
}
