//! The window's root view: the login screen until the account is linked, then
//! the chat list beside the open chat.

use crate::chat::panel::ChatPanel;
use crate::chat_list::ChatList;
use crate::login::LoginView;
use crate::palette::Palette;
use crate::state::{StateEvent, UiState};
use crate::stats::Stats;
use crate::ui::{ActivePalette, palette};
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, img, px,
};
use gpui_component::theme::{Theme, ThemeMode};
use std::rc::Rc;

pub const SIDEBAR_WIDTH: f32 = 400.0;

pub struct AppView {
    state: Entity<UiState>,
    login: Entity<LoginView>,
    list: Entity<ChatList>,
    panel: Option<Entity<ChatPanel>>,
    stats: Rc<Stats>,
    focus: FocusHandle,
    /// Forced appearance (`--appearance`); `None` follows the system.
    forced: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

/// Makes gpui-component's theme (used by the text inputs) match the palette.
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

impl AppView {
    pub fn new(
        state: Entity<UiState>,
        stats: Rc<Stats>,
        forced: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let login = cx.new(|cx| LoginView::new(state.clone(), window, cx));
        let list = cx.new(|cx| ChatList::new(state.clone(), window, cx));
        let on_state = cx.subscribe_in(
            &state,
            window,
            |this, state, event: &StateEvent, window, cx| match event {
                StateEvent::Open => {
                    let open = state.read(cx).open().cloned();
                    this.show_chat(open, window, cx);
                }
                StateEvent::Link => cx.notify(),
                _ => {}
            },
        );
        let appearance = window.observe_window_appearance(move |window, cx| {
            let palette = match forced {
                Some(dark) => Palette::for_appearance(dark),
                None => Palette::for_window(window.appearance()),
            };
            cx.set_global(ActivePalette(palette));
            apply_theme(palette, cx);
            window.refresh();
        });
        // GPUI redraws every view when the window gains or loses focus; that
        // is the user's doing, not idle repainting, so the bench discounts it.
        let activation_stats = stats.clone();
        let activation = cx.observe_window_activation(window, move |_, window, cx| {
            activation_stats.activation_changed();
            let active = window.is_window_active();
            Theme::update(cx, |theme| theme.cursor_blink = caret_policy(active));
        });
        let mut this = Self {
            state,
            login,
            list,
            panel: None,
            stats,
            focus: cx.focus_handle(),
            forced,
            _subscriptions: vec![on_state, appearance, activation],
        };
        let open = this.state.read(cx).open().cloned();
        this.show_chat(open, window, cx);
        this
    }

    fn show_chat(&mut self, chat: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = chat.map(|chat| {
            let (state, stats) = (self.state.clone(), self.stats.clone());
            cx.new(|cx| ChatPanel::new(state, chat, stats, window, cx))
        });
        if let Some(panel) = &self.panel {
            let handle = panel.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    pub fn state(&self) -> &Entity<UiState> {
        &self.state
    }

    pub fn login(&self) -> &Entity<LoginView> {
        &self.login
    }

    pub fn chat_list(&self) -> &Entity<ChatList> {
        &self.list
    }

    pub fn panel(&self) -> Option<&Entity<ChatPanel>> {
        self.panel.as_ref()
    }

    pub fn forced_appearance(&self) -> Option<bool> {
        self.forced
    }
}

impl Focusable for AppView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        if !self.state.read(cx).is_linked() {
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
            .flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            .bg(p.window)
            .child(
                div()
                    .flex_none()
                    .w(px(SIDEBAR_WIDTH))
                    .h_full()
                    .border_r_1()
                    .border_color(p.outline)
                    .child(self.list.clone()),
            )
            .child(div().flex_1().min_w_0().h_full().child(right))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{self, DemoBackend, Start};
    use crate::run::DemoHandle;
    use gpui::TestAppContext;
    use zapfast::i18n::Locale;
    use zapfast::model::Action;

    #[gpui::test]
    fn login_gives_way_to_the_chats_once_linked_and_a_click_opens_a_chat(cx: &mut TestAppContext) {
        cx.update(|cx| crate::run::init(Some(true), cx));
        let state = cx.new(|_| UiState::new(Locale::PortugueseBrazil));
        let backend = cx.update(|cx| DemoBackend::start(&state, Start::Login, cx));
        cx.update(|cx| cx.set_global(DemoHandle(backend.clone())));
        let (app, cx) = cx.add_window_view({
            let state = state.clone();
            move |window, cx| AppView::new(state, Stats::new(), Some(true), window, cx)
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(!state.read_with(cx, |s, _| s.is_linked()));
        assert!(app.read_with(cx, |app, _| app.panel().is_none()));

        // The phone accepts the link: the chat list takes the window.
        backend.update(cx, |backend, cx| backend.connect(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(state.read_with(cx, |s, _| s.is_linked()));
        assert_eq!(
            app.read_with(cx, |app, cx| app.chat_list().read(cx).visible_ids().len()),
            10
        );
        assert!(app.read_with(cx, |app, _| app.panel().is_none()));

        // Opening the group shows its conversation.
        state.update(cx, |state, cx| {
            state.dispatch(Action::OpenChat(demo::GROUP.to_owned()), cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let panel = app
            .read_with(cx, |app, _| app.panel().cloned())
            .expect("the panel opened");
        assert_eq!(
            panel.read_with(cx, |panel, _| panel.chat().clone()),
            demo::GROUP
        );
        assert_eq!(
            panel.read_with(cx, |panel, cx| panel
                .conversation()
                .read(cx)
                .message_count()),
            demo::PAGE
        );

        // Closing it goes back to the empty pane.
        state.update(cx, |state, cx| state.dispatch(Action::CloseChat, cx));
        cx.run_until_parked();
        assert!(app.read_with(cx, |app, _| app.panel().is_none()));
    }
}
