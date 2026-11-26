//! "Chamadas": a page over the chat list with the account's call history,
//! newest first, as WhatsApp lists it: who, the arrow of its direction (red
//! for a missed call), when and how long, and a button to call back. A click
//! on a row opens its chat.

use std::ops::Range;

use gpui::{
    AnyElement, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px, rgb, uniform_list,
};
use zapfast::model::{CALL_LINK_CHAT, CallStatus, Content, Message};

use crate::state::{Calls, ChatList, Store};
use crate::ui::{avatar, icon, palette};
use crate::views::timefmt;

pub const ROW_HEIGHT: f32 = 64.0;

/// What the page asks of the window around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallLogEvent {
    Close,
}

impl EventEmitter<CallLogEvent> for CallLogPage {}

/// One row of the history, worked out from its call entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub chat: String,
    pub name: String,
    pub video: bool,
    /// Which arrow: we called, they called, or they called and nobody answered.
    pub arrow: Arrow,
    /// "Hoje 14:32 · 5 min".
    pub detail: String,
    /// Whether the call is one to notice (missed, refused, never up).
    pub bad: bool,
    /// A call joined through a link has no chat to open or call back.
    pub link: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Outgoing,
    Incoming,
    Missed,
}

impl Arrow {
    fn path(self) -> &'static str {
        match self {
            Arrow::Outgoing => "icons/phone-outgoing.svg",
            Arrow::Incoming => "icons/phone-incoming.svg",
            Arrow::Missed => "icons/phone-missed.svg",
        }
    }
}

/// How long an answered call lasted, as a few words.
pub fn length_text(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 => format!("{} min", seconds / 60),
        _ => format!("{} h {:02} min", seconds / 3600, seconds / 60 % 60),
    }
}

fn status_word(status: CallStatus) -> &'static str {
    match status {
        CallStatus::Answered | CallStatus::AnsweredElsewhere => "",
        CallStatus::Missed => "Perdida",
        CallStatus::Declined | CallStatus::DeclinedElsewhere => "Recusada",
        CallStatus::Busy => "Ocupado",
        CallStatus::Failed => "Não completada",
        CallStatus::NoAnswer => "Sem resposta",
        CallStatus::ConnectionLost => "Conexão perdida",
    }
}

/// The row of a call entry, or `None` for a message that is no call.
pub fn line_of(message: &Message, name: String, now: i64) -> Option<Line> {
    let Content::Call {
        video,
        status,
        duration,
        group,
        ..
    } = &message.content
    else {
        return None;
    };
    let arrow = if message.from_me {
        Arrow::Outgoing
    } else if matches!(status, CallStatus::Missed) {
        Arrow::Missed
    } else {
        Arrow::Incoming
    };
    let mut detail = timefmt::list_label(message.timestamp, now);
    let tail = match status {
        CallStatus::Answered if *duration > 0 => length_text(*duration),
        other => status_word(*other).to_owned(),
    };
    if !tail.is_empty() {
        detail = format!("{detail} · {tail}");
    }
    if *group {
        detail = format!("{detail} · grupo");
    }
    Some(Line {
        chat: message.chat.clone(),
        name,
        video: *video,
        arrow,
        detail,
        bad: !message.from_me && status.is_bad(),
        link: message.chat == CALL_LINK_CHAT,
    })
}

pub struct CallLogPage {
    store: Entity<Store>,
    calls: Entity<Calls>,
    chats: Entity<ChatList>,
    lines: Vec<Line>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl CallLogPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let (calls, chats) = {
            let state = store.read(cx);
            (state.calls.clone(), state.chats.clone())
        };
        let subscriptions = vec![
            cx.observe(&calls, |this, _, cx| {
                this.refresh(cx);
                cx.notify();
            }),
            cx.observe(&chats, |this, _, cx| {
                this.refresh(cx);
                cx.notify();
            }),
        ];
        // The worker reads the history on request: ask each time the page opens.
        store.update(cx, |store, cx| store.load_call_log(cx));
        let mut this = Self {
            store,
            calls,
            chats,
            lines: Vec::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let now = timefmt::now();
        let store = self.store.read(cx);
        self.lines = self
            .calls
            .read(cx)
            .log()
            .iter()
            .filter_map(|message| {
                let name = if message.chat == CALL_LINK_CHAT {
                    "Link de chamada".to_owned()
                } else {
                    store.person_name(&message.chat, cx)
                };
                line_of(message, name, now)
            })
            .collect();
        let _ = &self.chats;
    }

    /// The rows shown (tests).
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Opens the chat of row `index` and closes the page.
    pub fn open(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(line) = self.lines.get(index).filter(|line| !line.link).cloned() else {
            return;
        };
        self.store
            .update(cx, |store, cx| store.open_chat(Some(line.chat), cx));
        cx.emit(CallLogEvent::Close);
    }

    /// Calls the person of row `index` back, with video when asked, and
    /// closes the page.
    pub fn call_back(&mut self, index: usize, video: bool, cx: &mut Context<Self>) {
        let Some(line) = self.lines.get(index).filter(|line| !line.link).cloned() else {
            return;
        };
        self.store
            .update(cx, |store, cx| store.place_call(&line.chat, video, cx));
        cx.emit(CallLogEvent::Close);
    }

    fn visible_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let red = Hsla::from(rgb(0xf15c6d));
        range
            .filter_map(|index| {
                let line = self.lines.get(index)?.clone();
                let tint = if line.bad { red } else { p.secondary };
                let call_icon = if line.video {
                    "icons/video.svg"
                } else {
                    "icons/phone.svg"
                };
                Some(
                    div()
                        .id(("call", index))
                        .role(Role::ListItem)
                        .aria_label(format!("{}, {}", line.name, line.detail))
                        .h(px(ROW_HEIGHT))
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .px(px(16.))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(p.surface_hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(index, cx)))
                        .child(avatar(&line.name, 44., p.dark))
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
                                        .text_color(if line.bad { red } else { p.text })
                                        .child(SharedString::from(line.name.clone())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(13.))
                                        .text_color(p.secondary)
                                        .child(icon(line.arrow.path(), 14., tint))
                                        .child(
                                            div()
                                                .truncate()
                                                .child(SharedString::from(line.detail.clone())),
                                        ),
                                ),
                        )
                        .children((!line.link).then(|| {
                            div()
                                .id(("call-back", index))
                                .role(Role::Button)
                                .aria_label(if line.video {
                                    "Ligar com vídeo"
                                } else {
                                    "Ligar"
                                })
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(40.))
                                .rounded_full()
                                .hover(|s| s.bg(p.surface_active))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.call_back(index, line.video, cx)
                                }))
                                .child(icon(call_icon, 20., p.accent))
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Focusable for CallLogPage {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CallLogPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        // Escape needs the focus: the page takes it when it opens.
        if !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let count = self.lines.len();
        let nothing = if self.calls.read(cx).log_loaded() {
            "Nenhuma chamada ainda"
        } else {
            "Carregando…"
        };
        div()
            .id("call-log")
            .role(Role::Dialog)
            .aria_label("Chamadas")
            .track_focus(&self.focus)
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(p.panel)
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(CallLogEvent::Close);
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
                            .id("call-log-back")
                            .role(Role::Button)
                            .aria_label("Voltar")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(40.))
                            .rounded_full()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CallLogEvent::Close)))
                            .child(icon("icons/chevron-left.svg", 22., p.secondary)),
                    )
                    .child(
                        div()
                            .id("call-log-title")
                            .role(Role::Heading)
                            .text_size(px(20.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Chamadas"),
                    ),
            )
            .child(
                div()
                    .id("calls")
                    .role(Role::List)
                    .aria_label("Histórico de chamadas")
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
                            "call-rows",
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

#[cfg(test)]
mod tests {
    use super::*;
    use zapfast::model::{Delivery, Message};

    fn entry(from_me: bool, status: CallStatus, duration: u64, video: bool) -> Message {
        Message {
            id: "zapfast-call-1".into(),
            chat: "5511900000001@s.whatsapp.net".into(),
            sender: String::new(),
            sender_name: None,
            from_me,
            timestamp: 1_000,
            history_order: None,
            content: Content::Call {
                video,
                status,
                duration,
                group: false,
                participants: None,
            },
            status: Delivery::Read,
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        }
    }

    #[test]
    fn the_length_of_a_call_is_a_few_words() {
        assert_eq!(length_text(42), "42 s");
        assert_eq!(length_text(125), "2 min");
        assert_eq!(length_text(3600 + 125), "1 h 02 min");
    }

    #[test]
    fn a_row_says_who_called_which_way_and_how_it_went() {
        let name = || "Ana".to_owned();
        let out = line_of(
            &entry(true, CallStatus::Answered, 125, false),
            name(),
            1_000,
        )
        .unwrap();
        assert_eq!(
            (out.arrow, out.bad, out.video),
            (Arrow::Outgoing, false, false)
        );
        assert!(out.detail.ends_with("2 min"), "{}", out.detail);

        let missed = line_of(&entry(false, CallStatus::Missed, 0, true), name(), 1_000).unwrap();
        assert_eq!(
            (missed.arrow, missed.bad, missed.video),
            (Arrow::Missed, true, true)
        );
        assert!(missed.detail.ends_with("Perdida"), "{}", missed.detail);

        let incoming =
            line_of(&entry(false, CallStatus::Answered, 9, false), name(), 1_000).unwrap();
        assert_eq!((incoming.arrow, incoming.bad), (Arrow::Incoming, false));
    }
}
