//! The message box: a gpui-component multi-line text area (which brings IME and
//! marked-text handling) between the emoji/attach buttons and send/mic.

use crate::ui::{icon, palette};
use gpui::{
    AppContext as _, Context, CursorStyle, Entity, EventEmitter, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};

pub const MAX_ROWS: usize = 6;

/// Emitted when the user presses Enter on a non-empty message.
pub struct Submit(pub String);

/// Emitted when the emoji button is pressed: the pane shows or hides the panel.
pub struct ToggleEmoji;

/// Emitted when the clip button is pressed: the pane shows or hides its menu.
pub struct ToggleAttach;

/// Emitted when the microphone is pressed (the send button of an empty box):
/// the pane starts recording a voice message.
pub struct StartRecording;

pub struct Composer {
    state: Entity<TextareaState>,
    /// Whether an empty box may be sent: files wait for it, and their caption
    /// can be empty.
    allow_empty: bool,
    _subscription: Subscription,
}

impl EventEmitter<Submit> for Composer {}
impl EventEmitter<ToggleEmoji> for Composer {}
impl EventEmitter<ToggleAttach> for Composer {}
impl EventEmitter<StartRecording> for Composer {}

impl Composer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, MAX_ROWS)
                .submit_on_enter(true)
                .placeholder("Digite uma mensagem")
        });
        let subscription = cx.subscribe_in(
            &state,
            window,
            |this, state, event: &InputEvent, window, cx| {
                match event {
                    // Enter submits; Shift+Enter inserts a newline and also lands
                    // here, with `shift` set.
                    InputEvent::PressEnter { shift: false, .. } => this.submit(state, window, cx),
                    // The send/mic button follows whether there is text.
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            },
        );
        Self {
            state,
            allow_empty: false,
            _subscription: subscription,
        }
    }

    /// Lets an empty box be sent (files wait for a caption), or not.
    pub fn set_allow_empty(&mut self, allow: bool, cx: &mut Context<Self>) {
        if self.allow_empty != allow {
            self.allow_empty = allow;
            cx.notify();
        }
    }

    /// Puts the caret in the box (after choosing to reply).
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        state.update(cx, |state, cx| state.focus(window, cx));
    }

    /// Types `text` at the caret, as the keyboard would (the emoji panel's).
    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.insert(text.to_owned(), window, cx));
        cx.notify();
    }

    /// Puts back the text of a refused send, unless something new was typed
    /// in the meantime.
    pub fn restore(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.read(cx).value().trim().is_empty() {
            return;
        }
        self.state
            .update(cx, |state, cx| state.set_value(text, window, cx));
        cx.notify();
    }

    #[cfg(test)]
    pub fn state(&self) -> &Entity<TextareaState> {
        &self.state
    }

    fn submit(
        &mut self,
        state: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = state.read(cx).value().to_string();
        let text = text.trim_end().to_owned();
        if text.trim().is_empty() && !self.allow_empty {
            return;
        }
        state.update(cx, |state, cx| state.set_value("", window, cx));
        cx.emit(Submit(text));
        cx.notify();
    }
}

impl Render for Composer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let has_text = !self.state.read(cx).value().trim().is_empty() || self.allow_empty;
        let state = self.state.clone();
        let button = |id: &'static str, label: &'static str, path: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded_full()
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(p.surface_hover))
                .child(icon(path, 24., p.secondary))
        };
        div()
            .w_full()
            .flex_none()
            .flex()
            .items_end()
            .gap(px(6.))
            .px(px(14.))
            .py(px(10.))
            .bg(p.panel)
            .border_t_1()
            .border_color(p.outline)
            .child(
                button("emoji", "Emoji", "icons/smile.svg")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ToggleEmoji))),
            )
            .child(
                button("attach", "Anexar", "icons/paperclip.svg")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ToggleAttach))),
            )
            .child(
                // No accessibility wrapper: gpui-component's Textarea already
                // publishes a multi-line text input node (label taken from the
                // placeholder, a text run, Focus and SetValue actions), as the
                // `--a11y-dump` tree shows. A wrapper node of mine would only
                // nest a second text input around it.
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(10.))
                    .bg(p.surface)
                    .text_color(p.text)
                    .text_size(px(15.))
                    .child(Textarea::new(&state).appearance(false).bordered(false)),
            )
            .child(
                button(
                    "send",
                    if has_text {
                        "Enviar mensagem"
                    } else {
                        "Gravar mensagem de voz"
                    },
                    if has_text {
                        "icons/send.svg"
                    } else {
                        "icons/mic.svg"
                    },
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    let state = this.state.clone();
                    // An empty box is a microphone: the click starts a take.
                    if state.read(cx).value().trim().is_empty() && !this.allow_empty {
                        cx.emit(StartRecording);
                    } else {
                        this.submit(&state, window, cx);
                    }
                })),
            )
    }
}
