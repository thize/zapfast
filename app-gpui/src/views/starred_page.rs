//! "Mensagens favoritas": a page over the chat list with every message the
//! reader starred, the newest star first. A click on one asks the window to
//! open its chat at that message.

use std::ops::Range;

use gpui::{
    AnyElement, Context, CursorStyle, Entity, EventEmitter, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px, uniform_list,
};

use crate::state::{StarredMessages, Store};
use crate::ui::{icon, locale, name_color, palette};
use crate::views::msgview::{MsgView, sender_name};
use crate::views::timefmt;

pub const ROW_HEIGHT: f32 = 78.0;

/// What the page asks of the window around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StarredEvent {
    Close,
    /// Open `chat` at `message`.
    Open {
        chat: String,
        message: String,
    },
}

impl EventEmitter<StarredEvent> for StarredPage {}

pub struct StarredPage {
    store: Entity<Store>,
    starred: Entity<StarredMessages>,
    _subscription: Subscription,
}

impl StarredPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let starred = store.read(cx).starred.clone();
        let subscription = cx.observe(&starred, |_, _, cx| cx.notify());
        // The list is asked for each time the page opens: stars made on the
        // phone since arrive with the answer.
        store.update(cx, |store, cx| store.load_starred(cx));
        Self {
            store,
            starred,
            _subscription: subscription,
        }
    }

    /// How many messages the page lists.
    pub fn count(&self, cx: &gpui::App) -> usize {
        self.starred.read(cx).items().len()
    }

    /// Opens the chat of row `index` at its message.
    pub fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(item) = self.starred.read(cx).items().get(index) else {
            return;
        };
        let event = StarredEvent::Open {
            chat: item.message.chat.clone(),
            message: item.message.id.clone(),
        };
        cx.emit(event);
    }

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let locale = locale(cx);
        let now = timefmt::now();
        range
            .filter_map(|index| {
                let message = self.starred.read(cx).items().get(index)?.message.clone();
                let chat_name = self
                    .store
                    .read(cx)
                    .chats
                    .read(cx)
                    .chat(&message.chat)
                    .map_or_else(String::new, |chat| chat.name.clone());
                let sender = sender_name(&message);
                let when = timefmt::list_label(message.timestamp, now);
                let view = MsgView::new(message, locale);
                let body = match (&view.chip, view.text().is_empty()) {
                    (Some(chip), true) => chip.clone(),
                    (Some(chip), false) => format!("{chip} {}", view.text()),
                    (None, _) => view.text().to_owned(),
                };
                let heading = if chat_name.is_empty() || chat_name == sender {
                    sender.clone()
                } else {
                    format!("{sender} · {chat_name}")
                };
                Some(
                    div()
                        .id(("starred", index))
                        .role(Role::ListItem)
                        .aria_label(format!("{heading}, {when}: {body}"))
                        .h(px(ROW_HEIGHT))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(2.))
                        .px(px(16.))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(p.surface_hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(name_color(&sender, p.dark))
                                        .child(SharedString::from(heading)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(4.))
                                        .text_color(p.secondary)
                                        .child(icon("icons/star-fill.svg", 11., p.secondary))
                                        .child(SharedString::from(when)),
                                ),
                        )
                        .child(
                            div()
                                .line_clamp(2)
                                .text_size(px(14.))
                                .text_color(p.text)
                                .child(SharedString::from(body)),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Render for StarredPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let (count, loaded) = {
            let starred = self.starred.read(cx);
            (starred.items().len(), starred.is_loaded())
        };
        div()
            .id("starred-page")
            .role(Role::Dialog)
            .aria_label("Mensagens favoritas")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(p.panel)
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(StarredEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .h(px(60.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .child(
                        div()
                            .id("starred-back")
                            .role(Role::Button)
                            .aria_label("Voltar")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(40.))
                            .rounded_full()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(StarredEvent::Close)))
                            .child(icon("icons/chevron-left.svg", 22., p.secondary)),
                    )
                    .child(
                        div()
                            .id("starred-title")
                            .role(Role::Heading)
                            .text_size(px(20.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Mensagens favoritas"),
                    ),
            )
            .child(
                div()
                    .id("starred-list")
                    .role(Role::List)
                    .aria_label("Mensagens favoritas")
                    .flex_1()
                    .min_h_0()
                    .child(if count == 0 {
                        div()
                            .flex()
                            .justify_center()
                            .px(px(24.))
                            .pt(px(32.))
                            .text_size(px(14.))
                            .text_color(p.secondary)
                            .child(if loaded {
                                "Nenhuma mensagem favorita"
                            } else {
                                "Carregando…"
                            })
                            .into_any_element()
                    } else {
                        uniform_list(
                            "starred-rows",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| this.rows(range, cx)),
                        )
                        .size_full()
                        .into_any_element()
                    }),
            )
    }
}
