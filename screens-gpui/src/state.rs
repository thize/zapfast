//! The screens' state, one GPUI entity. Backend events go in through
//! [`UiState::apply_event`], the same function for the real backend and for
//! `--demo`; what the reader does comes out as [`StateEvent::Action`], the
//! model's own `Action`s, for whoever owns the backend to carry out. See
//! `src/app.rs`'s `apply_backend_event` for the egui twin of the first half.

use gpui::{Context, EventEmitter, RenderImage};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use zapfast::backend::{Event, LinkStatus};
use zapfast::i18n::Locale;
use zapfast::model::{Action, Chat, ChatId, Message, ReplyTarget};

/// How a conversation's messages changed, so the open view can splice its list
/// instead of rebuilding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// `n` new messages at the end.
    Appended(usize),
    /// `n` older messages at the start.
    Prepended(usize),
    /// The message at this index changed in place.
    Updated(usize),
    /// Anything else (a first page, a message moved): rebuild.
    Reset,
    /// Nothing changed in the list (an empty page, the end of the history).
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StateEvent {
    Link,
    Chats,
    /// The open chat changed.
    Open,
    Messages {
        chat: ChatId,
        change: Change,
    },
    /// A chat's picture arrived.
    Avatar(ChatId),
    /// The reply being composed changed.
    Reply,
    /// The reader did something the backend has to carry out.
    Action(Action),
}

/// Loaded history of one chat and its paging state.
#[derive(Clone, Debug, Default)]
pub struct Conversation {
    /// Oldest first.
    pub messages: Vec<Message>,
    /// Whether the archive has nothing earlier.
    pub complete: bool,
    pub loading_older: bool,
    /// Whether the first page has arrived.
    pub loaded: bool,
}

impl Conversation {
    fn position(&self, id: &str) -> Option<usize> {
        self.messages.iter().position(|message| message.id == id)
    }

    fn key(message: &Message) -> (i64, i64) {
        (message.timestamp, message.history_order.unwrap_or(i64::MAX))
    }

    /// Adds or replaces one message.
    fn upsert(&mut self, message: Message) -> Change {
        if let Some(index) = self.position(&message.id) {
            let moved = self.messages[index].timestamp != message.timestamp;
            self.messages[index] = message;
            if moved {
                self.sort();
                return Change::Reset;
            }
            return Change::Updated(index);
        }
        let newest = self
            .messages
            .last()
            .is_none_or(|last| Self::key(last) <= Self::key(&message));
        self.messages.push(message);
        if newest {
            Change::Appended(1)
        } else {
            self.sort();
            Change::Reset
        }
    }

    fn sort(&mut self) {
        self.messages.sort_by_key(Self::key);
    }

    /// Merges a page. An older page that is entirely new and entirely earlier
    /// prepends, as the egui app's `Conversation::merge` does.
    fn merge(&mut self, mut incoming: Vec<Message>, older: bool) -> Change {
        if incoming.is_empty() {
            return Change::Nothing;
        }
        if self.messages.is_empty() {
            incoming.sort_by_key(Self::key);
            incoming.dedup_by(|a, b| a.id == b.id);
            self.messages = incoming;
            return Change::Reset;
        }
        let first = Self::key(&self.messages[0]);
        let all_new = incoming
            .iter()
            .all(|m| self.position(&m.id).is_none() && Self::key(m) < first);
        if older && all_new {
            incoming.sort_by_key(Self::key);
            let count = incoming.len();
            let mut merged = incoming;
            merged.append(&mut self.messages);
            self.messages = merged;
            return Change::Prepended(count);
        }
        let mut appended = 0;
        let mut only_appends = true;
        for message in incoming {
            match self.upsert(message) {
                Change::Appended(n) => appended += n,
                Change::Updated(_) => only_appends = false,
                _ => return Change::Reset,
            }
        }
        if appended > 0 && only_appends {
            Change::Appended(appended)
        } else {
            Change::Reset
        }
    }
}

/// A message being answered.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplyDraft {
    pub chat: ChatId,
    pub message: String,
    pub sender: String,
    pub summary: String,
}

pub struct UiState {
    pub locale: Locale,
    pub link: LinkStatus,
    chats: Vec<Chat>,
    conversations: HashMap<ChatId, Conversation>,
    open: Option<ChatId>,
    reply: Option<ReplyDraft>,
    avatars: HashMap<ChatId, Arc<RenderImage>>,
}

impl EventEmitter<StateEvent> for UiState {}

impl UiState {
    pub fn new(locale: Locale) -> Self {
        Self {
            locale,
            link: LinkStatus::Starting,
            chats: Vec::new(),
            conversations: HashMap::new(),
            open: None,
            reply: None,
            avatars: HashMap::new(),
        }
    }

    // ----- reading ---------------------------------------------------------

    /// The chats in list order: pinned first (latest pin first), then the
    /// rest by latest activity. Archived chats are left out.
    pub fn chats(&self) -> &[Chat] {
        &self.chats
    }

    pub fn chat(&self, id: &str) -> Option<&Chat> {
        self.chats.iter().find(|chat| chat.id == id)
    }

    pub fn open(&self) -> Option<&ChatId> {
        self.open.as_ref()
    }

    pub fn conversation(&self, id: &str) -> Option<&Conversation> {
        self.conversations.get(id)
    }

    pub fn reply(&self) -> Option<&ReplyDraft> {
        self.reply.as_ref()
    }

    pub fn avatar(&self, id: &str) -> Option<Arc<RenderImage>> {
        self.avatars.get(id).cloned()
    }

    pub fn is_linked(&self) -> bool {
        !matches!(
            self.link,
            LinkStatus::Starting | LinkStatus::Unlinked { .. } | LinkStatus::LoggedOut
        )
    }

    // ----- backend events --------------------------------------------------

    /// Applies one backend event. Events this phase does not draw are ignored.
    pub fn apply_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Link(status) => {
                self.link = status;
                cx.emit(StateEvent::Link);
            }
            Event::Chats(chats) => {
                self.chats = chats;
                self.sort_chats();
                if let Some(open) = &self.open
                    && self.chat(open).is_none()
                {
                    self.open = None;
                    cx.emit(StateEvent::Open);
                }
                cx.emit(StateEvent::Chats);
            }
            Event::ChatUpdated(chat) => {
                match self.chats.iter_mut().find(|c| c.id == chat.id) {
                    Some(slot) => *slot = *chat,
                    None => self.chats.push(*chat),
                }
                self.sort_chats();
                cx.emit(StateEvent::Chats);
            }
            Event::Messages {
                chat,
                messages,
                older,
                complete,
            } => {
                let conversation = self.conversations.entry(chat.clone()).or_default();
                let was_empty = conversation.messages.is_empty();
                let change = conversation.merge(messages, older);
                if older {
                    conversation.loading_older = false;
                    conversation.complete = complete;
                } else if was_empty {
                    conversation.complete = complete;
                }
                conversation.loaded = true;
                cx.emit(StateEvent::Messages { chat, change });
            }
            Event::MessageUpdated(message) => {
                let chat = message.chat.clone();
                let conversation = self.conversations.entry(chat.clone()).or_default();
                let change = conversation.upsert(*message);
                cx.emit(StateEvent::Messages { chat, change });
            }
            Event::HistoryUnavailable { chat, .. }
            | Event::OlderFetched {
                chat, more: false, ..
            } => {
                if let Some(conversation) = self.conversations.get_mut(&chat) {
                    conversation.loading_older = false;
                    conversation.complete = true;
                }
                cx.emit(StateEvent::Messages {
                    chat,
                    change: Change::Nothing,
                });
            }
            Event::Avatar {
                id,
                path: Some(path),
                full: false,
            } => self.load_avatar(id, path, cx),
            _ => {}
        }
    }

    fn sort_chats(&mut self) {
        self.chats.retain(|chat| !chat.archived && !chat.locked);
        self.chats.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.pinned_at.cmp(&a.pinned_at))
                .then_with(|| b.last_activity.cmp(&a.last_activity))
        });
    }

    fn load_avatar(&mut self, id: ChatId, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let image = cx
                .background_executor()
                .spawn(async move { crate::avatar::load(&path) })
                .await;
            if let Some(image) = image {
                this.update(cx, |this, cx| {
                    this.avatars.insert(id.clone(), image);
                    cx.emit(StateEvent::Avatar(id));
                })
                .ok();
            }
        })
        .detach();
    }

    // ----- what the reader does --------------------------------------------

    /// Carries out the local half of an action and hands the whole to the
    /// backend through [`StateEvent::Action`].
    pub fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) {
        let local = action.clone();
        match &local {
            Action::OpenChat(id) => {
                if self.open.as_ref() != Some(id) {
                    self.open = Some(id.clone());
                    self.reply = None;
                    cx.emit(StateEvent::Open);
                    cx.emit(StateEvent::Reply);
                }
                let unread = self
                    .chat(id)
                    .is_some_and(|chat| chat.unread > 0 || chat.marked_unread);
                cx.emit(StateEvent::Action(action));
                if unread {
                    self.dispatch(Action::MarkRead(id.clone()), cx);
                }
                return;
            }
            Action::CloseChat => {
                self.open = None;
                self.reply = None;
                cx.emit(StateEvent::Open);
            }
            Action::MarkRead(id) => {
                if let Some(chat) = self.chats.iter_mut().find(|chat| &chat.id == id) {
                    chat.unread = 0;
                    chat.marked_unread = false;
                    chat.unread_mention = None;
                }
                cx.emit(StateEvent::Chats);
            }
            Action::LoadOlder { chat, .. } => {
                let conversation = self.conversations.entry(chat.clone()).or_default();
                if conversation.loading_older || conversation.complete {
                    return;
                }
                conversation.loading_older = true;
            }
            Action::SendText { .. } if self.reply.take().is_some() => {
                cx.emit(StateEvent::Reply);
            }
            _ => {}
        }
        cx.emit(StateEvent::Action(action));
    }

    /// Starts answering a message of the open chat.
    pub fn start_reply(&mut self, draft: ReplyDraft, cx: &mut Context<Self>) {
        self.reply = Some(draft);
        cx.emit(StateEvent::Reply);
        cx.notify();
    }

    pub fn cancel_reply(&mut self, cx: &mut Context<Self>) {
        if self.reply.take().is_some() {
            cx.emit(StateEvent::Reply);
            cx.notify();
        }
    }

    /// What the composer sends: the text, quoting the reply being composed.
    pub fn send_text(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(chat) = self.open.clone() else {
            return;
        };
        let quoting = self
            .reply
            .as_ref()
            .filter(|draft| draft.chat == chat)
            .map(|draft| ReplyTarget::from(draft.message.as_str()));
        self.dispatch(
            Action::SendText {
                chat,
                text,
                quoting,
            },
            cx,
        );
    }

    /// Reacts to a message of the open chat. Reacting again with the emoji
    /// already given takes the reaction back, as WhatsApp does.
    pub fn react(&mut self, message: &str, emoji: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.open.clone() else {
            return;
        };
        let mine = self
            .conversation(&chat)
            .and_then(|c| c.messages.iter().find(|m| m.id == message))
            .and_then(|m| m.reactions.iter().find(|r| r.from_me))
            .map(|r| r.emoji.clone());
        let emoji = if mine.as_deref() == Some(emoji) {
            String::new()
        } else {
            emoji.to_owned()
        };
        self.dispatch(
            Action::React {
                chat,
                message: message.to_owned(),
                emoji,
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use gpui::{AppContext as _, TestAppContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn state(cx: &mut TestAppContext) -> gpui::Entity<UiState> {
        cx.new(|_| UiState::new(Locale::PortugueseBrazil))
    }

    fn record(
        cx: &mut TestAppContext,
        state: &gpui::Entity<UiState>,
    ) -> Rc<RefCell<Vec<StateEvent>>> {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(state, move |_, event: &StateEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
        });
        std::mem::forget(subscription);
        seen
    }

    fn actions(seen: &Rc<RefCell<Vec<StateEvent>>>) -> Vec<Action> {
        seen.borrow()
            .iter()
            .filter_map(|event| match event {
                StateEvent::Action(action) => Some(action.clone()),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn link_and_chat_events_fill_the_state(cx: &mut TestAppContext) {
        let state = state(cx);
        assert!(!state.read_with(cx, |s, _| s.is_linked()));
        state.update(cx, |s, cx| {
            s.apply_event(Event::Link(LinkStatus::Connected), cx);
            s.apply_event(Event::Chats(demo::chats()), cx);
        });
        state.read_with(cx, |s, _| {
            assert!(s.is_linked());
            assert!(s.chats().len() >= 8);
            // Pinned chats lead, then newest first.
            let pinned = s.chats().iter().take_while(|c| c.pinned).count();
            assert!(pinned >= 1);
            assert!(
                s.chats()[pinned..]
                    .windows(2)
                    .all(|w| w[0].last_activity >= w[1].last_activity)
            );
            assert!(s.chats().iter().all(|c| !c.archived));
        });
    }

    #[gpui::test]
    fn pages_merge_in_order_and_older_pages_prepend(cx: &mut TestAppContext) {
        let state = state(cx);
        let chat = demo::GROUP.to_owned();
        let all = demo::messages(&chat, 90);
        let (older, newest) = all.split_at(40);
        let seen = record(cx, &state);
        state.update(cx, |s, cx| {
            s.apply_event(
                Event::Messages {
                    chat: chat.clone(),
                    messages: newest.to_vec(),
                    older: false,
                    complete: false,
                },
                cx,
            );
            s.apply_event(
                Event::Messages {
                    chat: chat.clone(),
                    messages: older.to_vec(),
                    older: true,
                    complete: true,
                },
                cx,
            );
        });
        state.read_with(cx, |s, _| {
            let conversation = s.conversation(&chat).unwrap();
            assert_eq!(conversation.messages.len(), 90);
            assert!(conversation.complete);
            assert!(!conversation.loading_older);
            assert!(
                conversation
                    .messages
                    .windows(2)
                    .all(|w| w[0].timestamp <= w[1].timestamp)
            );
        });
        let changes: Vec<Change> = seen
            .borrow()
            .iter()
            .filter_map(|e| match e {
                StateEvent::Messages { change, .. } => Some(*change),
                _ => None,
            })
            .collect();
        assert_eq!(changes, vec![Change::Reset, Change::Prepended(40)]);
    }

    #[gpui::test]
    fn a_live_message_appends_and_an_update_replaces_in_place(cx: &mut TestAppContext) {
        let state = state(cx);
        let chat = demo::GROUP.to_owned();
        let mut messages = demo::messages(&chat, 10);
        let seen = record(cx, &state);
        state.update(cx, |s, cx| {
            s.apply_event(
                Event::Messages {
                    chat: chat.clone(),
                    messages: messages.clone(),
                    older: false,
                    complete: true,
                },
                cx,
            );
            let mut fresh = messages.last().unwrap().clone();
            fresh.id = "new-1".into();
            fresh.timestamp += 60;
            s.apply_event(Event::MessageUpdated(Box::new(fresh.clone())), cx);
            fresh.status = zapfast::model::Delivery::Read;
            s.apply_event(Event::MessageUpdated(Box::new(fresh)), cx);
            messages.clear();
        });
        let changes: Vec<Change> = seen
            .borrow()
            .iter()
            .filter_map(|e| match e {
                StateEvent::Messages { change, .. } => Some(*change),
                _ => None,
            })
            .collect();
        assert_eq!(
            changes,
            vec![Change::Reset, Change::Appended(1), Change::Updated(10)]
        );
        state.read_with(cx, |s, _| {
            let last = s.conversation(&chat).unwrap().messages.last().unwrap();
            assert_eq!(last.status, zapfast::model::Delivery::Read);
        });
    }

    #[gpui::test]
    fn opening_a_chat_marks_it_read_once(cx: &mut TestAppContext) {
        let state = state(cx);
        let seen = record(cx, &state);
        let unread = demo::chats()
            .into_iter()
            .find(|c| c.unread > 0)
            .expect("a chat with unread messages");
        state.update(cx, |s, cx| {
            s.apply_event(Event::Chats(demo::chats()), cx);
            s.dispatch(Action::OpenChat(unread.id.clone()), cx);
        });
        assert_eq!(
            actions(&seen),
            vec![
                Action::OpenChat(unread.id.clone()),
                Action::MarkRead(unread.id.clone())
            ]
        );
        state.read_with(cx, |s, _| {
            assert_eq!(s.open(), Some(&unread.id));
            assert_eq!(s.chat(&unread.id).unwrap().unread, 0);
        });
        // Opening it again does not ask again: nothing is unread now.
        state.update(cx, |s, cx| {
            s.dispatch(Action::OpenChat(unread.id.clone()), cx)
        });
        assert_eq!(actions(&seen).len(), 3);
    }

    #[gpui::test]
    fn loading_older_is_requested_once_until_the_page_arrives(cx: &mut TestAppContext) {
        let state = state(cx);
        let seen = record(cx, &state);
        let chat = demo::GROUP.to_owned();
        let older = Action::LoadOlder {
            chat: chat.clone(),
            explicit: true,
        };
        state.update(cx, |s, cx| {
            s.dispatch(older.clone(), cx);
            s.dispatch(older.clone(), cx);
        });
        assert_eq!(actions(&seen), vec![older.clone()]);
        state.update(cx, |s, cx| {
            s.apply_event(
                Event::Messages {
                    chat: chat.clone(),
                    messages: Vec::new(),
                    older: true,
                    complete: true,
                },
                cx,
            );
            // Nothing earlier exists: asking again does nothing.
            s.dispatch(older.clone(), cx);
        });
        assert_eq!(actions(&seen), vec![older]);
    }

    #[gpui::test]
    fn replying_quotes_the_message_and_reacting_toggles(cx: &mut TestAppContext) {
        let state = state(cx);
        let seen = record(cx, &state);
        let chat = demo::GROUP.to_owned();
        let messages = demo::messages(&chat, 12);
        let target = messages[3].clone();
        state.update(cx, |s, cx| {
            s.apply_event(Event::Chats(demo::chats()), cx);
            s.apply_event(
                Event::Messages {
                    chat: chat.clone(),
                    messages,
                    older: false,
                    complete: true,
                },
                cx,
            );
            s.dispatch(Action::OpenChat(chat.clone()), cx);
            s.start_reply(
                ReplyDraft {
                    chat: chat.clone(),
                    message: target.id.clone(),
                    sender: "Ana".into(),
                    summary: "oi".into(),
                },
                cx,
            );
            s.send_text("combinado".into(), cx);
        });
        let sent = actions(&seen)
            .into_iter()
            .find(|a| matches!(a, Action::SendText { .. }))
            .expect("a send");
        assert_eq!(
            sent,
            Action::SendText {
                chat: chat.clone(),
                text: "combinado".into(),
                quoting: Some(ReplyTarget::from(target.id.as_str())),
            }
        );
        assert!(
            state.read_with(cx, |s, _| s.reply().is_none()),
            "the reply is spent"
        );

        state.update(cx, |s, cx| s.react(&target.id, "👍", cx));
        assert!(actions(&seen).contains(&Action::React {
            chat: chat.clone(),
            message: target.id.clone(),
            emoji: "👍".into(),
        }));
    }
}
