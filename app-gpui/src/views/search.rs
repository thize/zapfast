//! The search bar under a chat's header: a box, the number of matches and the
//! matching messages, newest first. A click on one asks the conversation to
//! show it. The archive does the searching (`Store::search_chat`).

use gpui::{
    AppContext as _, Context, CursorStyle, Entity, EventEmitter, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use zapfast::model::ChatId;

use crate::state::{Conversation, ConversationEvent, Store};
use crate::ui::{icon, locale, name_color, palette};
use crate::views::msgview::MsgView;
use crate::views::timefmt;

/// The tallest the list of matches grows before it scrolls.
const LIST_HEIGHT: f32 = 300.0;

/// What the bar asks of the pane around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchEvent {
    /// Show this message in the conversation.
    Show(String),
    /// The reader closed the search.
    Close,
}

impl EventEmitter<SearchEvent> for SearchBar {}

pub struct SearchBar {
    store: Entity<Store>,
    conversation: Entity<Conversation>,
    chat: ChatId,
    input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl SearchBar {
    pub fn new(
        store: Entity<Store>,
        conversation: Entity<Conversation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chat = conversation.read(cx).chat.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Pesquisar mensagens"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let on_input = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
            match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.search(&query, cx);
                }
                // Enter shows the newest match.
                InputEvent::PressEnter { .. } => {
                    let first = this
                        .conversation
                        .read(cx)
                        .search
                        .as_ref()
                        .and_then(|search| search.hits.first())
                        .map(|hit| hit.id.clone());
                    if let Some(id) = first {
                        cx.emit(SearchEvent::Show(id));
                    }
                }
                _ => {}
            }
        });
        let on_conversation = cx.subscribe(&conversation, |_, _, event: &ConversationEvent, cx| {
            if *event == ConversationEvent::Search {
                cx.notify();
            }
        });
        Self {
            store,
            conversation,
            chat,
            input,
            _subscriptions: vec![on_input, on_conversation],
        }
    }

    /// Asks the store to search this chat for `query`.
    pub fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.search_chat(&chat, query, cx));
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Closes the search: the hits go and the pane takes the bar away.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.end_chat_search(&chat, cx));
        cx.emit(SearchEvent::Close);
    }
}

impl Render for SearchBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let locale = locale(cx);
        let search = self.conversation.read(cx).search.clone();
        let status = match &search {
            None => "Pesquise mensagens nesta conversa".to_owned(),
            Some(s) if s.pending && s.hits.is_empty() => "Pesquisando…".to_owned(),
            Some(s) if s.hits.is_empty() => "Nenhum resultado".to_owned(),
            Some(s) if s.hits.len() == 1 => "1 resultado".to_owned(),
            Some(s) if s.truncated => format!("{} resultados mais recentes", s.hits.len()),
            Some(s) => format!("{} resultados", s.hits.len()),
        };
        let hits: Vec<MsgView> = search
            .map(|s| {
                s.hits
                    .into_iter()
                    .map(|message| MsgView::new(message, locale))
                    .collect()
            })
            .unwrap_or_default();
        let now = timefmt::now();
        div()
            .id("chat-search")
            .role(Role::Search)
            .aria_label("Pesquisar na conversa")
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.panel)
            .border_b_1()
            .border_color(p.outline)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(14.))
                    .py(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .h(px(36.))
                            .px(px(12.))
                            .rounded(px(10.))
                            .bg(p.surface)
                            .text_color(p.text)
                            .text_size(px(14.))
                            .child(icon("icons/search.svg", 18., p.secondary))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.input).appearance(false).bordered(false),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .id("close-search")
                            .role(Role::Button)
                            .aria_label("Fechar a pesquisa")
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(32.))
                            .rounded_full()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .child(icon("icons/x.svg", 20., p.secondary)),
                    ),
            )
            .child(
                div()
                    .id("search-status")
                    .role(Role::Status)
                    .px(px(16.))
                    .pb(px(6.))
                    .text_size(px(12.5))
                    .text_color(p.secondary)
                    .child(SharedString::from(status)),
            )
            .child(
                div()
                    .id("search-hits")
                    .role(Role::List)
                    .aria_label("Resultados")
                    .max_h(px(LIST_HEIGHT))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(hits.into_iter().enumerate().map(|(index, hit)| {
                        let id = hit.id().to_owned();
                        let body = match (&hit.chip, hit.text().is_empty()) {
                            (Some(chip), true) => chip.clone(),
                            (Some(chip), false) => format!("{chip} {}", hit.text()),
                            (None, _) => hit.text().to_owned(),
                        };
                        let when = timefmt::list_label(hit.timestamp(), now);
                        div()
                            .id(("hit", index))
                            .role(Role::ListItem)
                            .aria_label(format!("{}, {when}: {body}", hit.sender))
                            .flex_none()
                            .px(px(16.))
                            .py(px(8.))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SearchEvent::Show(id.clone()))
                            }))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .gap(px(8.))
                                    .text_size(px(12.5))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(name_color(&hit.sender, p.dark))
                                            .child(SharedString::from(hit.sender.clone())),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(p.secondary)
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
                    })),
            )
    }
}
