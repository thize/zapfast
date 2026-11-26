//! "Nova conversa": a page over the chat list with the people the account has
//! a name for, a search box, and a way to start a chat with a number typed in.
//! A pick opens the chat (`Store::start_chat`) and the page goes away.

use std::ops::Range;

use gpui::{
    AnyElement, AppContext as _, Context, CursorStyle, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};

use crate::state::contacts::{Person, id_for_number};
use crate::state::{Contacts, Store};
use crate::ui::{avatar, icon, palette};

pub const ROW_HEIGHT: f32 = 60.0;

/// What the page asks of the window around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewChatEvent {
    Close,
}

impl EventEmitter<NewChatEvent> for NewChat {}

pub struct NewChat {
    store: Entity<Store>,
    contacts: Entity<Contacts>,
    input: Entity<InputState>,
    /// What the list shows now: the typed number first, then the people.
    rows: Vec<Row>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Start a chat with the number that was typed.
    Number {
        id: String,
        phone: String,
    },
    Person(Person),
}

impl Row {
    fn id(&self) -> &str {
        match self {
            Row::Number { id, .. } => id,
            Row::Person(person) => &person.id,
        }
    }

    fn name(&self) -> String {
        match self {
            Row::Number { phone, .. } => format!("+{phone}"),
            Row::Person(person) => person.name.clone(),
        }
    }
}

impl NewChat {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let contacts = store.read(cx).contacts.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Nome ou número"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let on_input = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh(cx);
                cx.notify();
            }
        });
        let on_contacts = cx.observe(&contacts, |this, _, cx| {
            this.refresh(cx);
            cx.notify();
        });
        let mut this = Self {
            store,
            contacts,
            input,
            rows: Vec::new(),
            focus: cx.focus_handle(),
            _subscriptions: vec![on_input, on_contacts],
        };
        this.refresh(cx);
        this
    }

    fn query(&self, cx: &gpui::App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// Works the rows out again from the search box and the contacts.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let mut rows = Vec::new();
        if let Some(id) = id_for_number(&query) {
            let phone = id.split('@').next().unwrap_or_default().to_owned();
            rows.push(Row::Number { id, phone });
        }
        rows.extend(
            self.contacts
                .read(cx)
                .find(&query)
                .into_iter()
                .map(Row::Person),
        );
        self.rows = rows;
    }

    /// The rows shown (tests).
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Opens the chat of row `index` and closes the page.
    pub fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        let (id, name) = (row.id().to_owned(), row.name());
        // A number nobody named has no name of its own: the chat is "+number".
        let name = if matches!(row, Row::Number { .. }) {
            String::new()
        } else {
            name
        };
        self.store
            .update(cx, |store, cx| store.start_chat(&id, &name, cx));
        cx.emit(NewChatEvent::Close);
    }

    fn visible_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        range
            .filter_map(|index| {
                let row = self.rows.get(index)?.clone();
                let (title, subtitle) = match &row {
                    Row::Number { phone, .. } => (
                        format!("Conversar com +{phone}"),
                        "Número fora dos seus contatos".to_owned(),
                    ),
                    Row::Person(person) => (person.name.clone(), format!("+{}", person.phone)),
                };
                Some(
                    div()
                        .id(("person", index))
                        .role(Role::ListItem)
                        .aria_label(format!("{title}, {subtitle}"))
                        .h(px(ROW_HEIGHT))
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .px(px(16.))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(p.surface_hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
                        .child(avatar(&row.name(), 40., p.dark))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(16.))
                                        .text_color(p.text)
                                        .child(SharedString::from(title)),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .text_color(p.secondary)
                                        .child(SharedString::from(subtitle)),
                                ),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Focusable for NewChat {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NewChat {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let count = self.rows.len();
        let nothing = if self.query(cx).trim().is_empty() {
            "Seus contatos aparecem aqui quando o WhatsApp os enviar"
        } else {
            "Nenhum contato encontrado"
        };
        div()
            .id("new-chat")
            .role(Role::Dialog)
            .aria_label("Nova conversa")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(p.panel)
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(NewChatEvent::Close);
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
                            .id("new-chat-back")
                            .role(Role::Button)
                            .aria_label("Voltar")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(40.))
                            .rounded_full()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(NewChatEvent::Close)))
                            .child(icon("icons/chevron-left.svg", 22., p.secondary)),
                    )
                    .child(
                        div()
                            .id("new-chat-title")
                            .role(Role::Heading)
                            .text_size(px(20.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Nova conversa"),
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
                                .child(Input::new(&self.input).appearance(false).bordered(false)),
                        ),
                ),
            )
            .child(
                div()
                    .id("people")
                    .role(Role::List)
                    .aria_label("Contatos")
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
                            .child(nothing)
                            .into_any_element()
                    } else {
                        uniform_list(
                            "people-rows",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                this.visible_rows(range, cx)
                            }),
                        )
                        .size_full()
                        .into_any_element()
                    }),
            )
    }
}
