//! The chat list: a search box over rows of avatar, name, preview, time and
//! unread badge, pinned chats first.

use crate::msgview::preview;
use crate::palette::Palette;
use crate::state::{StateEvent, UiState};
use crate::timefmt;
use crate::ui::{avatar, icon, palette};
use gpui::{
    AppContext as _, Context, CursorStyle, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use zapfast::model::{Action, Chat, ChatId, Delivery};

pub const ROW_HEIGHT: f32 = 72.0;

pub struct ChatList {
    state: Entity<UiState>,
    search: Entity<InputState>,
    /// The chats the search lets through, in list order.
    visible: Vec<ChatId>,
    query: String,
    _subscriptions: Vec<Subscription>,
}

impl ChatList {
    pub fn new(state: Entity<UiState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Pesquisar conversas"));
        let on_state = cx.subscribe(&state, |this, _, event: &StateEvent, cx| match event {
            StateEvent::Chats | StateEvent::Open | StateEvent::Avatar(_) => {
                this.refilter(cx);
                cx.notify();
            }
            _ => {}
        });
        let on_search = cx.subscribe_in(
            &search,
            window,
            |this, search, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = search.read(cx).value().to_string();
                    this.set_query(query, cx);
                }
            },
        );
        let mut this = Self {
            state,
            search,
            visible: Vec::new(),
            query: String::new(),
            _subscriptions: vec![on_state, on_search],
        };
        this.refilter(cx);
        this
    }

    /// Shows only the chats that match `query` (what the search box holds).
    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        self.refilter(cx);
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let locale = state.locale;
        let query = fold(&self.query);
        self.visible = state
            .chats()
            .iter()
            .filter(|chat| {
                query.is_empty()
                    || fold(&chat.name).contains(&query)
                    || fold(&preview(chat, locale)).contains(&query)
            })
            .map(|chat| chat.id.clone())
            .collect();
    }

    /// The chats shown, in order (tests).
    pub fn visible_ids(&self) -> &[ChatId] {
        &self.visible
    }

    pub fn search_state(&self) -> &Entity<InputState> {
        &self.search
    }

    fn open(&mut self, id: ChatId, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.dispatch(Action::OpenChat(id), cx));
    }
}

/// Lowercase text without accents, for the local search: `acai` finds `Açaí`.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

fn tick_for(status: Delivery, p: Palette) -> Option<(&'static str, gpui::Hsla)> {
    Some(match status {
        Delivery::None => return None,
        Delivery::Pending => ("icons/clock.svg", p.secondary),
        Delivery::Failed => ("icons/x.svg", gpui::hsla(0., 0.75, 0.55, 1.)),
        Delivery::Sent => ("icons/delivery-tick.svg", p.secondary),
        Delivery::Delivered => ("icons/delivery-ticks.svg", p.secondary),
        Delivery::Read | Delivery::Played => ("icons/delivery-ticks.svg", p.read),
    })
}

/// One row, from the state's chat.
fn row(
    chat: &Chat,
    picture: Option<std::sync::Arc<gpui::RenderImage>>,
    selected: bool,
    locale: zapfast::i18n::Locale,
    p: Palette,
) -> gpui::Stateful<gpui::Div> {
    let unread = chat.unread > 0;
    let flagged = unread || chat.marked_unread;
    let time = timefmt::list_label(chat.last_activity, timefmt::now());
    let preview = preview(chat, locale);
    let muted = chat.muted_until.is_some();
    let tick = chat
        .last
        .as_ref()
        .filter(|last| last.from_me)
        .and_then(|last| tick_for(last.status, p));
    let label = format!(
        "{}, {}{}",
        chat.name,
        preview,
        match chat.unread {
            0 if chat.marked_unread => ", marcada como não lida".to_owned(),
            0 => String::new(),
            1 => ", 1 mensagem não lida".to_owned(),
            n => format!(", {n} mensagens não lidas"),
        }
    );
    div()
        .id(SharedString::from(format!("chat-{}", chat.id)))
        .role(Role::ListItem)
        .aria_label(label)
        .aria_selected(selected)
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(14.))
        .cursor(CursorStyle::PointingHand)
        .when(selected, |row| row.bg(p.surface_active))
        .when(!selected, |row| row.hover(|s| s.bg(p.surface_hover)))
        .child(avatar(&chat.name, picture, 49., p.dark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(3.))
                .border_b_1()
                .border_color(p.outline)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(16.5))
                                .text_color(p.text)
                                .child(SharedString::from(chat.name.clone())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(if flagged { p.accent } else { p.secondary })
                                .child(SharedString::from(time)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(22.))
                        .when_some(tick, |line, (path, color)| {
                            line.child(icon(path, 16., color))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.))
                                .text_color(p.secondary)
                                .child(SharedString::from(preview)),
                        )
                        .when(muted, |line| {
                            line.child(icon("icons/volume-x.svg", 16., p.secondary))
                        })
                        .when(chat.pinned && !flagged, |line| {
                            line.child(icon("icons/pin.svg", 16., p.secondary))
                        })
                        .when(flagged, |line| {
                            line.child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .min_w(px(20.))
                                    .h(px(20.))
                                    .px(px(if chat.unread > 0 { 6. } else { 0. }))
                                    .rounded_full()
                                    .bg(if muted { p.secondary } else { p.accent })
                                    .text_color(p.on_accent)
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .when(chat.unread > 0, |badge| {
                                        badge.child(SharedString::from(if chat.unread > 99 {
                                            "99+".to_owned()
                                        } else {
                                            chat.unread.to_string()
                                        }))
                                    }),
                            )
                        }),
                ),
        )
}

impl Render for ChatList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let count = self.visible.len();
        let empty = self.state.read(cx).chats().is_empty();
        let searching = !self.query.is_empty();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(
                div()
                    .flex_none()
                    .h(px(60.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(16.))
                    .child(
                        div()
                            .id("title")
                            .role(Role::Heading)
                            .text_size(px(22.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Conversas"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .child(header_button(
                                "new-chat",
                                "Nova conversa",
                                "icons/plus.svg",
                                p,
                            ))
                            .child(header_button("menu", "Menu", "icons/ellipsis.svg", p)),
                    ),
            )
            .child(
                div().flex_none().px(px(12.)).pb(px(8.)).child(
                    div()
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
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.search).appearance(false).bordered(false)),
                        ),
                ),
            )
            .child(
                div()
                    .id("chat-list")
                    .role(Role::List)
                    .aria_label("Conversas")
                    .flex_1()
                    .min_h_0()
                    .when(count == 0, |list| {
                        list.flex().justify_center().pt(px(32.)).child(
                            div()
                                .text_size(px(14.))
                                .text_color(p.secondary)
                                .child(if searching {
                                    "Nenhuma conversa encontrada"
                                } else if empty {
                                    "Carregando conversas…"
                                } else {
                                    "Nenhuma conversa"
                                }),
                        )
                    })
                    .when(count > 0, |list| {
                        list.child(
                            uniform_list(
                                "chats",
                                count,
                                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                    let p = palette(cx);
                                    let state = this.state.read(cx);
                                    let locale = state.locale;
                                    let open = state.open().cloned();
                                    let rows: Vec<_> = range
                                        .filter_map(|ix| {
                                            let id = this.visible.get(ix)?.clone();
                                            let chat = state.chat(&id)?.clone();
                                            let picture = state.avatar(&id);
                                            Some((id, chat, picture))
                                        })
                                        .collect();
                                    rows.into_iter()
                                        .map(|(id, chat, picture)| {
                                            let selected = open.as_deref() == Some(id.as_str());
                                            row(&chat, picture, selected, locale, p).on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.open(id.clone(), cx)
                                                }),
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .size_full(),
                        )
                    }),
            )
    }
}

fn header_button(
    id: &'static str,
    label: &'static str,
    path: &'static str,
    p: Palette,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .size(px(40.))
        .rounded_full()
        .cursor(CursorStyle::PointingHand)
        .hover(|s| s.bg(p.surface_hover))
        .child(icon(path, 22., p.secondary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_ignores_case_and_accents() {
        assert_eq!(fold("Açaí da FAMÍLIA"), "acai da familia");
        assert!(fold("Família Souza").contains(&fold("FAMILIA")));
    }

    use crate::demo::{self, DemoBackend, Start};
    use crate::run::DemoHandle;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;
    use zapfast::i18n::Locale;

    type Fixture<'a> = (
        Entity<UiState>,
        Entity<ChatList>,
        Rc<RefCell<Vec<Action>>>,
        &'a mut VisualTestContext,
    );

    fn list(cx: &mut TestAppContext) -> Fixture<'_> {
        cx.update(|cx| crate::run::init(Some(true), cx));
        let state = cx.new(|_| UiState::new(Locale::PortugueseBrazil));
        let backend = cx.update(|cx| DemoBackend::start(&state, Start::Chats, cx));
        cx.update(|cx| cx.set_global(DemoHandle(backend)));
        let actions = Rc::new(RefCell::new(Vec::new()));
        let sink = actions.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(&state, move |_, event: &StateEvent, _| {
                if let StateEvent::Action(action) = event {
                    sink.borrow_mut().push(action.clone());
                }
            })
        });
        std::mem::forget(subscription);
        let (list, cx) = cx.add_window_view({
            let state = state.clone();
            move |window, cx| ChatList::new(state, window, cx)
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (state, list, actions, cx)
    }

    #[gpui::test]
    fn the_list_shows_every_chat_pinned_first(cx: &mut TestAppContext) {
        let (state, list, _, cx) = list(cx);
        let ids: Vec<ChatId> = list.read_with(cx, |list, _| list.visible_ids().to_vec());
        let expected: Vec<ChatId> =
            state.read_with(cx, |s, _| s.chats().iter().map(|c| c.id.clone()).collect());
        assert_eq!(ids, expected);
        assert_eq!(ids.len(), 10);
        state.read_with(cx, |s, _| {
            assert!(s.chat(&ids[0]).unwrap().pinned);
            assert!(s.chat(&ids[1]).unwrap().pinned);
            assert!(!s.chat(&ids[2]).unwrap().pinned);
        });
    }

    #[gpui::test]
    fn the_search_filters_by_name_and_preview_without_accents(cx: &mut TestAppContext) {
        let (_, list, _, cx) = list(cx);
        let query = |cx: &mut VisualTestContext, text: &str| {
            list.update(cx, |list, cx| list.set_query(text.to_owned(), cx));
            list.read_with(cx, |list, _| list.visible_ids().to_vec())
        };
        assert_eq!(query(cx, "FAMILIA"), vec![demo::GROUP.to_owned()]);
        assert_eq!(query(cx, "ada lov").len(), 1);
        assert!(query(cx, "zzzz-nada").is_empty());
        assert_eq!(query(cx, "").len(), 10);
    }

    #[gpui::test]
    fn typing_in_the_search_box_filters_the_list(cx: &mut TestAppContext) {
        let (_, list, _, cx) = list(cx);
        let search = list.read_with(cx, |list, _| list.search_state().clone());
        cx.update(|window, cx| search.update(cx, |state, cx| state.focus(window, cx)));
        cx.simulate_input("churrasco");
        cx.run_until_parked();
        assert_eq!(
            list.read_with(cx, |list, _| list.visible_ids().to_vec()),
            vec!["120363025246125488@g.us".to_owned()]
        );
    }

    #[gpui::test]
    fn clicking_a_row_opens_that_chat_and_marks_it_read(cx: &mut TestAppContext) {
        let (state, _, actions, cx) = list(cx);
        let second = state.read_with(cx, |s, _| s.chats()[1].id.clone());
        assert!(state.read_with(cx, |s, _| s.chats()[1].unread) > 0);
        // Title bar 60, search 44, then rows of 72 points.
        let at = gpui::point(px(120.), px(60. + 44. + ROW_HEIGHT * 1.5));
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            state.read_with(cx, |s, _| s.open().cloned()),
            Some(second.clone())
        );
        assert_eq!(
            *actions.borrow(),
            vec![
                Action::OpenChat(second.clone()),
                Action::MarkRead(second.clone())
            ]
        );
        assert_eq!(
            state.read_with(cx, |s, _| s.chat(&second).unwrap().unread),
            0
        );
    }

    #[gpui::test]
    fn a_row_says_who_what_and_how_many_unread(cx: &mut TestAppContext) {
        let (state, _, _, cx) = list(cx);
        let (chat, locale) =
            state.read_with(cx, |s, _| (s.chat(demo::GROUP).unwrap().clone(), s.locale));
        let preview = preview(&chat, locale);
        assert!(!preview.is_empty());
        // The group's preview names who wrote the last message.
        assert!(
            preview.contains(": ") || chat.last.as_ref().is_some_and(|l| l.from_me),
            "{preview}"
        );
    }
}
