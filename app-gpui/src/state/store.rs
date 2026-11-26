//! The app's state root: one entity that owns the others and is the only
//! place a backend event is applied and a user's intent becomes a command.
//!
//! Event path: the backend's worker sends an [`Event`], the bridge hands it to
//! [`Store::apply_event`], which updates the entity it concerns
//! ([`Session`], [`ChatList`], one [`Conversation`]); those notify, and the
//! views observing them render. Nothing else writes the state.
//!
//! Command path: a view calls an intent (`open_chat`, `send_text`, `react`,
//! `load_older`, ...), which updates the state it can already know (a chat
//! read, a flag that a page was asked for) and sends the [`Command`] through
//! the [`CommandSink`]. The sink is the backend in a real run and a recorder
//! in `--demo` and in tests, so the same code runs in all of them.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui::{AppContext as _, Context, Entity, EventEmitter, Subscription};
use zapfast::backend::{Command, Event, Refusal, Unsent};
use zapfast::calls::{CallPhase, CallUpdate, GroupCall};
use zapfast::model::{
    Chat, ChatId, ChatKind, Content, MediaState, Message, ReplyTarget, Upload, phone_of,
};

use super::calls::{CallPictures, Calls};
use super::chats::ChatList;
use super::contacts::Contacts;
use super::conversation::Conversation;
use super::recording::Recording;
use super::session::{Me, Session};
use super::settings::{AppSettings, SettingsEvent};
use super::voice::Voice;

/// Where commands go. The real one is the backend (see `bridge`); a demo's
/// answers events through the same bridge.
pub trait CommandSink {
    fn send(&self, command: Command);
}

/// A sink that keeps what was sent, for tests and for `--demo`'s responder.
#[derive(Default)]
pub struct RecordingSink {
    sent: RefCell<Vec<Command>>,
}

impl RecordingSink {
    /// Takes what was sent so far.
    pub fn take(&self) -> Vec<Command> {
        std::mem::take(&mut *self.sent.borrow_mut())
    }
}

impl CommandSink for RecordingSink {
    fn send(&self, command: Command) {
        self.sent.borrow_mut().push(command);
    }
}

/// What the state says beyond a repaint, for whatever shows toasts, plays
/// sounds and posts notifications.
#[derive(Debug)]
pub enum StoreEvent {
    /// A live message arrived (not history): the notification's moment.
    Incoming { chat: ChatId, message: Box<Message> },
    /// A send was refused before anything left; it carries what was being
    /// sent so the composer can take it back.
    SendRefused {
        chat: ChatId,
        quoting: Option<ReplyTarget>,
        unsent: Unsent,
        reason: Refusal,
    },
    /// A call to us started ringing: the notification's moment.
    CallRinging {
        chat: ChatId,
        video: bool,
        /// Who rang, on a group call.
        caller: Option<String>,
    },
    /// Something went wrong that the reader should see.
    Error(String),
    /// Something the reader should know.
    Info(String),
}

impl EventEmitter<StoreEvent> for Store {}

pub struct Store {
    pub session: Entity<Session>,
    pub chats: Entity<ChatList>,
    /// The people the account has a name for, for starting new chats.
    pub contacts: Entity<Contacts>,
    /// The player of voice messages and audio, one clip at a time.
    pub voice: Entity<Voice>,
    /// The voice message being recorded, if any.
    pub recording: Entity<Recording>,
    /// The call, and the pictures of a video call.
    pub calls: Entity<Calls>,
    pub call_pictures: Entity<CallPictures>,
    /// The voice messages whose played receipt was sent in this run.
    played: HashSet<String>,
    conversations: HashMap<ChatId, Entity<Conversation>>,
    sink: Rc<dyn CommandSink>,
    /// Whether the window is the one the reader is looking at: a chat read in
    /// a window nobody sees is not read.
    window_active: bool,
    /// Whether opening a chat tells the sender it was read (the account's
    /// read-receipts setting; on until settings are read in this app).
    pub send_read_receipts: bool,
    /// Whether pictures, clips and the like download as their rows come into
    /// view (the account's setting; on until settings are read in this app).
    /// Stickers always do.
    pub auto_download: bool,
    /// The reader's settings. The two switches above follow them.
    pub settings: Entity<AppSettings>,
    _settings: Subscription,
    /// Events applied, for tests and for the idle benchmark's accounting.
    pub applied: u64,
}

impl Store {
    pub fn new(sink: Rc<dyn CommandSink>, cx: &mut Context<Self>) -> Self {
        let settings = cx.new(|_| AppSettings::in_memory());
        let follow = cx.subscribe(&settings, |this, settings, _: &SettingsEvent, cx| {
            let settings = settings.read(cx).get();
            this.send_read_receipts = settings.send_read_receipts;
            this.auto_download = settings.auto_download;
        });
        Self {
            settings,
            _settings: follow,
            session: cx.new(|_| Session::default()),
            chats: cx.new(|_| ChatList::default()),
            contacts: cx.new(|_| Contacts::default()),
            voice: cx.new(Voice::new),
            recording: cx.new(Recording::new),
            calls: cx.new(|_| Calls::default()),
            call_pictures: cx.new(|_| CallPictures::default()),
            played: HashSet::new(),
            conversations: HashMap::new(),
            sink,
            window_active: true,
            send_read_receipts: true,
            auto_download: true,
            applied: 0,
        }
    }

    /// The loaded history of a chat, created empty on first use.
    pub fn conversation(&mut self, chat: &str, cx: &mut Context<Self>) -> Entity<Conversation> {
        self.conversations
            .entry(chat.to_owned())
            .or_insert_with(|| cx.new(|_| Conversation::new(chat.to_owned())))
            .clone()
    }

    /// The conversation if it was ever opened or filled.
    pub fn existing_conversation(&self, chat: &str) -> Option<&Entity<Conversation>> {
        self.conversations.get(chat)
    }

    // ---- Events -----------------------------------------------------------

    /// Applies one event from the backend. Events the app has no use for yet
    /// (everything the later phases show) are dropped here, in one place.
    pub fn apply_event(&mut self, event: Event, cx: &mut Context<Self>) {
        self.applied += 1;
        match event {
            Event::Link(status) => {
                let connected = status.is_connected();
                self.session
                    .update(cx, |session, cx| session.set_link(status, cx));
                if connected && let Some(open) = self.chats.read(cx).open.clone() {
                    self.ensure_loaded(&open, cx);
                }
            }
            Event::Me {
                id,
                lid,
                name,
                about,
            } => self.session.update(cx, |session, cx| {
                session.set_me(
                    Me {
                        id,
                        lid,
                        name,
                        about,
                    },
                    cx,
                )
            }),
            Event::Syncing(syncing) => self
                .session
                .update(cx, |session, cx| session.set_syncing(syncing, cx)),
            Event::SyncProgress(percent) => self
                .session
                .update(cx, |session, cx| session.set_sync_progress(percent, cx)),
            Event::Chats(chats) => {
                self.chats.update(cx, |list, cx| list.set_chats(chats, cx));
                if let Some(open) = self.chats.read(cx).open.clone() {
                    self.ensure_loaded(&open, cx);
                }
            }
            Event::ChatUpdated(chat) => self.chat_updated(*chat, cx),
            Event::Messages {
                chat,
                messages,
                older,
                complete,
            } => {
                let conversation = self.conversation(&chat, cx);
                conversation.update(cx, |c, cx| c.merge(messages, older, complete, cx));
            }
            Event::MessageUpdated(message) => {
                let conversation = self.conversation(&message.chat, cx);
                conversation.update(cx, |c, cx| c.update(*message, cx));
            }
            Event::MessageDeleted { chat, id } => {
                if let Some(conversation) = self.conversations.get(&chat) {
                    conversation.update(cx, |c, cx| c.remove(&id, cx));
                }
            }
            Event::ChatRemoved { chat } => {
                self.conversations.remove(&chat);
                self.chats.update(cx, |list, cx| list.remove(&chat, cx));
            }
            Event::ChatCleared { chat, through } => {
                if let Some(conversation) = self.conversations.get(&chat) {
                    conversation.update(cx, |c, cx| c.clear_through(through, cx));
                }
            }
            Event::OlderFetched { chat, more, .. } => {
                if let Some(conversation) = self.conversations.get(&chat) {
                    conversation.update(cx, |c, cx| c.phone_answered(more, cx));
                }
            }
            Event::HistoryUnavailable { chat, error } => {
                if let Some(conversation) = self.conversations.get(&chat) {
                    conversation.update(cx, |c, cx| {
                        c.set_loading_older(false, cx);
                        c.phone_answered(false, cx);
                    });
                }
                cx.emit(StoreEvent::Error(error));
            }
            Event::Typing {
                chat,
                sender,
                activity,
            } => self
                .chats
                .update(cx, |list, cx| list.set_typing(chat, sender, activity, cx)),
            Event::Avatar { id, full, path } => {
                if !full {
                    self.chats
                        .update(cx, |list, cx| list.set_avatar(id, path, cx));
                }
            }
            Event::Incoming { chat, message } => {
                cx.emit(StoreEvent::Incoming { chat, message });
            }
            Event::SendRefused {
                chat,
                quoting,
                unsent,
                reason,
            } => cx.emit(StoreEvent::SendRefused {
                chat,
                quoting,
                unsent,
                reason,
            }),
            Event::Media {
                card: None,
                chat,
                message,
                result,
            } => {
                if let Some(conversation) = self.conversations.get(&chat) {
                    conversation.update(cx, |c, cx| c.set_media(&message, result, cx));
                }
            }
            Event::DownloadProgress {
                chat,
                message,
                percent,
            } => {
                if let Some(conversation) = self.conversations.get(&chat) {
                    conversation.update(cx, |c, cx| c.set_progress(&message, percent, cx));
                }
            }
            Event::Picked {
                chat,
                paths,
                documents,
            } => {
                let conversation = self.conversation(&chat, cx);
                conversation.update(cx, |c, cx| c.stage(paths, documents, cx));
            }
            Event::UploadProgress {
                id,
                gate,
                chat,
                name,
                percent,
                seconds_left,
            } => {
                let conversation = self.conversation(&chat, cx);
                let upload = Upload {
                    id,
                    gate,
                    chat,
                    name,
                    percent,
                    seconds_left,
                };
                conversation.update(cx, |c, cx| c.set_upload(upload, cx));
            }
            Event::UploadEnded { id } => {
                for conversation in self.conversations.values() {
                    if conversation.update(cx, |c, cx| c.end_upload(id, cx)) {
                        break;
                    }
                }
            }
            Event::Contacts(contacts) => self
                .contacts
                .update(cx, |known, cx| known.upsert(contacts, cx)),
            Event::ChatHits {
                chat,
                query,
                from: None,
                until: None,
                messages,
                truncated,
            } => {
                if let Some(conversation) = self.conversations.get(&chat) {
                    conversation
                        .update(cx, |c, cx| c.finish_search(&query, messages, truncated, cx));
                }
            }
            Event::Call(update) => self.apply_call(*update, cx),
            Event::PhoneOnlyCall(update) => {
                // A group call this app cannot join rings on the phone only.
                if update.phase == CallPhase::Incoming {
                    let name = self
                        .chats
                        .read(cx)
                        .chat(&update.chat)
                        .map_or_else(|| "Alguém".to_owned(), |chat| chat.name.clone());
                    cx.emit(StoreEvent::Info(format!(
                        "{name} está ligando. O ZapFast ainda não entra em chamadas em grupo: atenda no celular."
                    )));
                }
            }
            Event::CallDevices(devices) => self
                .calls
                .update(cx, |calls, cx| calls.set_devices(*devices, cx)),
            Event::CallLog(log) => self.calls.update(cx, |calls, cx| calls.set_log(log, cx)),
            Event::CallVideo {
                local,
                remote,
                from,
            } => {
                if self.calls.read(cx).live() {
                    self.call_pictures
                        .update(cx, |pictures, cx| pictures.set(local, remote, from, cx));
                }
            }
            Event::Error(message) => cx.emit(StoreEvent::Error(message)),
            Event::Info(message) => cx.emit(StoreEvent::Info(message)),
            _ => {}
        }
    }

    /// One snapshot of the call: the state takes it, the pictures follow what
    /// the call still carries, and a call that rings is announced.
    fn apply_call(&mut self, update: CallUpdate, cx: &mut Context<Self>) {
        let (chat, video) = (update.chat.clone(), update.video);
        let caller = update
            .group
            .as_ref()
            .and_then(|group| group.caller.clone())
            .map(|id| self.person_name(&id, cx));
        let rings = self
            .calls
            .update(cx, |calls, cx| calls.apply_update(update, cx));
        let call = self.calls.read(cx).call().cloned();
        self.call_pictures
            .update(cx, |pictures, cx| pictures.follow(call.as_ref(), cx));
        if rings {
            cx.emit(StoreEvent::CallRinging {
                chat,
                video,
                caller,
            });
        }
    }

    /// The name the account has for `id`: its chat's, or a contact's, or its
    /// number.
    pub fn person_name(&self, id: &str, cx: &gpui::App) -> String {
        self.chats
            .read(cx)
            .chat(id)
            .map(|chat| chat.name.clone())
            .or_else(|| self.contacts.read(cx).name_of(id))
            .unwrap_or_else(|| {
                phone_of(id).map_or_else(|| id.to_owned(), |phone| format!("+{phone}"))
            })
    }

    /// A chat that changed: when it is the one the reader has open and is
    /// looking at, what arrived in it is read.
    fn chat_updated(&mut self, mut chat: zapfast::model::Chat, cx: &mut Context<Self>) {
        let looking = self.window_active
            && !chat.locked
            && chat.unread > 0
            && self.chats.read(cx).open.as_deref() == Some(chat.id.as_str());
        if looking {
            chat.unread = 0;
            chat.marked_unread = false;
            chat.unread_mention = None;
            self.send_mark_read(&chat.id);
        }
        self.chats.update(cx, |list, cx| list.upsert(chat, cx));
    }

    // ---- Intents ----------------------------------------------------------

    /// Whether the window is the one in front. A window that comes back to
    /// the front reads the chat it shows.
    /// Whether the window is the one in front.
    pub fn is_window_active(&self) -> bool {
        self.window_active
    }

    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.window_active == active {
            return;
        }
        self.window_active = active;
        if active && let Some(open) = self.chats.read(cx).open.clone() {
            self.mark_read(&open, cx);
        }
    }

    /// Opens a chat (or closes the pane with `None`): its first page is asked
    /// for once, and what is unread in it is read.
    pub fn open_chat(&mut self, id: Option<ChatId>, cx: &mut Context<Self>) {
        // A take belongs to the chat it began in: leaving it throws it away.
        self.recording.update(cx, |recording, cx| {
            if recording.chat() != id.as_deref() {
                recording.cancel(cx);
            }
        });
        self.chats.update(cx, |list, cx| list.open(id.clone(), cx));
        if let Some(id) = id {
            self.ensure_loaded(&id, cx);
            self.mark_read(&id, cx);
        }
    }

    /// Asks the archive for a chat's newest page, once.
    pub fn ensure_loaded(&mut self, chat: &str, cx: &mut Context<Self>) {
        let conversation = self.conversation(chat, cx);
        let ask = conversation.update(cx, |c, _| !std::mem::replace(&mut c.requested, true));
        if ask {
            self.sink.send(Command::LoadChat {
                chat: chat.to_owned(),
                before: None,
            });
        }
    }

    /// The reader scrolled to the top: the page before the oldest message,
    /// from the archive, and when the archive has none, from the phone.
    pub fn load_older(&mut self, chat: &str, cx: &mut Context<Self>) {
        let Some(conversation) = self.conversations.get(chat).cloned() else {
            return;
        };
        let (loading, complete, before) = conversation.read_with(cx, |c, _| {
            (
                c.loading_older,
                c.complete,
                c.oldest().map(|m| (m.timestamp, m.id.clone())),
            )
        });
        if loading {
            return;
        }
        let Some(before) = before else {
            return;
        };
        if complete {
            self.fetch_older(chat, true, cx);
            return;
        }
        conversation.update(cx, |c, cx| c.set_loading_older(true, cx));
        self.sink.send(Command::LoadChat {
            chat: chat.to_owned(),
            before: Some(before),
        });
    }

    /// Pages back through the archive until message `id` is loaded, in one
    /// request. False when nothing was asked: the message is there, a page is
    /// already on its way, or nothing is loaded to page before. The answer
    /// arrives as an older page; one without `id` means it is not in the
    /// archive.
    pub fn load_until(&mut self, chat: &str, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(conversation) = self.conversations.get(chat).cloned() else {
            return false;
        };
        let before = conversation.read_with(cx, |c, _| {
            if c.message(id).is_some() || c.loading_older {
                None
            } else {
                c.oldest().map(|m| (m.timestamp, m.id.clone()))
            }
        });
        let Some(before) = before else {
            return false;
        };
        conversation.update(cx, |c, cx| c.set_loading_older(true, cx));
        self.sink.send(Command::LoadUntil {
            chat: chat.to_owned(),
            id: id.to_owned(),
            before,
        });
        true
    }

    /// Searches the messages of one chat for `query`; an empty query closes
    /// the search. The hits come back into the conversation's `search`.
    pub fn search_chat(&mut self, chat: &str, query: &str, cx: &mut Context<Self>) {
        let conversation = self.conversation(chat, cx);
        let asked = conversation.update(cx, |c, cx| c.begin_search(query, cx));
        if asked {
            self.sink.send(Command::SearchChatMessages {
                chat: chat.to_owned(),
                query: query.trim().to_owned(),
                from: None,
                until: None,
            });
        }
    }

    /// Closes the search of one chat.
    pub fn end_chat_search(&mut self, chat: &str, cx: &mut Context<Self>) {
        if let Some(conversation) = self.conversations.get(chat).cloned() {
            conversation.update(cx, |c, cx| c.end_search(cx));
        }
    }

    /// Asks the phone for history older than the archive has. `explicit`: the
    /// reader scrolled to the top, so a silent phone is worth saying.
    pub fn fetch_older(&mut self, chat: &str, explicit: bool, cx: &mut Context<Self>) {
        let Some(conversation) = self.conversations.get(chat).cloned() else {
            return;
        };
        if !self.session.read(cx).is_online() {
            return;
        }
        let ask = conversation.update(cx, |c, _| {
            if c.phone_exhausted || c.fetching_phone {
                false
            } else {
                c.fetching_phone = true;
                true
            }
        });
        if ask {
            self.sink.send(Command::FetchOlder {
                chat: chat.to_owned(),
                explicit,
            });
        }
    }

    /// Marks a chat read, here at once and on the backend. Only when the
    /// window is in front: a chat open behind other windows stays unread.
    pub fn mark_read(&mut self, chat: &str, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let unread = self
            .chats
            .read(cx)
            .chat(chat)
            .is_some_and(|chat| chat.unread > 0 || chat.marked_unread);
        if unread {
            self.chats
                .update(cx, |list, cx| list.mark_read_locally(chat, cx));
            self.send_mark_read(chat);
        }
    }

    /// Starts recording a voice message in `chat`; what plays goes quiet
    /// first. False when a take is running or the chat takes no sends.
    pub fn start_recording(&mut self, chat: &str, cx: &mut Context<Self>) -> bool {
        if !self.chats.read(cx).chat(chat).is_none_or(|c| c.can_send()) {
            return false;
        }
        self.voice.update(cx, |voice, cx| voice.stop(cx));
        self.recording
            .update(cx, |recording, cx| recording.start(chat, cx))
    }

    /// Ends the take and sends it as a voice message (a reply when `quoting`).
    /// False when there was nothing worth sending: no take, or a tap.
    pub fn send_recording(&mut self, quoting: Option<ReplyTarget>, cx: &mut Context<Self>) -> bool {
        let Some(take) = self
            .recording
            .update(cx, |recording, cx| recording.finish(cx))
        else {
            return false;
        };
        self.sink.send(Command::SendVoice {
            chat: take.chat,
            samples: take.samples,
            quoting,
        });
        true
    }

    /// Throws the take away.
    pub fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        self.recording
            .update(cx, |recording, cx| recording.cancel(cx));
    }

    /// Asks for the desktop's file dialog; the files chosen come back staged
    /// in the chat's conversation, to wait for a caption.
    pub fn pick_files(&mut self, chat: &str, documents: bool, cx: &mut Context<Self>) {
        if !self.chats.read(cx).chat(chat).is_none_or(|c| c.can_send()) {
            return;
        }
        self.sink.send(Command::PickFiles {
            chat: chat.to_owned(),
            documents,
        });
    }

    /// Sends the staged files with `caption` on the first (a reply when
    /// `quoting`). False when nothing was staged or the chat takes no sends.
    pub fn send_staged(
        &mut self,
        chat: &str,
        caption: &str,
        quoting: Option<ReplyTarget>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.chats.read(cx).chat(chat).is_none_or(|c| c.can_send()) {
            return false;
        }
        let Some(conversation) = self.conversations.get(chat).cloned() else {
            return false;
        };
        let Some(staged) = conversation.update(cx, |c, cx| c.unstage(cx)) else {
            return false;
        };
        let caption = caption.trim();
        self.sink.send(Command::SendFiles {
            chat: chat.to_owned(),
            paths: staged.paths,
            documents: staged.documents,
            view_once: false,
            caption: (!caption.is_empty()).then(|| caption.to_owned()),
            mentions: Vec::new(),
            quoting,
        });
        true
    }

    /// Takes the staged files back without sending them.
    pub fn discard_staged(&mut self, chat: &str, cx: &mut Context<Self>) {
        if let Some(conversation) = self.conversations.get(chat).cloned() {
            conversation.update(cx, |c, cx| c.unstage(cx));
        }
    }

    /// Stops an upload that has not been committed yet; its strip goes when
    /// the worker reports it over.
    pub fn cancel_upload(&mut self, chat: &str, id: u64, cx: &mut Context<Self>) {
        if let Some(conversation) = self.conversations.get(chat) {
            conversation.read_with(cx, |c, _| {
                if let Some(upload) = c.uploads.iter().find(|upload| upload.id == id) {
                    upload.gate.cancel();
                }
            });
        }
    }

    /// Opens the chat with `id`, making it first when there is none: a chat
    /// with a person never written to is created in the archive (and listed
    /// once a message is sent) before anything is said.
    pub fn start_chat(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        if self.chats.read(cx).chat(id).is_none() {
            let name = if name.is_empty() {
                phone_of(id).map_or_else(|| id.to_owned(), |phone| format!("+{phone}"))
            } else {
                name.to_owned()
            };
            self.chats.update(cx, |list, cx| {
                list.upsert(Chat::new(id.to_owned(), name.clone()), cx)
            });
            self.sink.send(Command::EnsureChat {
                chat: id.to_owned(),
                name,
            });
        }
        self.open_chat(Some(id.to_owned()), cx);
    }

    /// Tells the sender their voice message was played, the first time this
    /// run it is. Our own messages and other audio send nothing; with read
    /// receipts off the worker holds the receipt back.
    pub fn mark_played(&mut self, chat: &str, message: &str, cx: &mut Context<Self>) {
        let Some(conversation) = self.conversations.get(chat).cloned() else {
            return;
        };
        let sender = conversation.read_with(cx, |c, _| {
            c.message(message)
                .filter(|m| {
                    !m.from_me
                        && matches!(
                            m.content,
                            Content::Audio {
                                voice_note: true,
                                ..
                            }
                        )
                })
                .map(|m| m.sender.clone())
        });
        let Some(sender) = sender else {
            return;
        };
        if self.played.insert(message.to_owned()) {
            self.sink.send(Command::MarkPlayed {
                chat: chat.to_owned(),
                message: message.to_owned(),
                sender,
                receipts: self.send_read_receipts,
            });
        }
    }

    /// Mutes a chat until `until` (`Some(0)` always, `None` unmutes): in the
    /// list at once and on the backend.
    pub fn set_muted(&mut self, chat: &str, until: Option<i64>, cx: &mut Context<Self>) {
        if self.chats.read(cx).chat(chat).is_none() {
            return;
        }
        self.chats
            .update(cx, |list, cx| list.set_muted_locally(chat, until, cx));
        self.sink.send(Command::SetMuted(chat.to_owned(), until));
    }

    /// Marks a chat unread, as the phone does for a chat with nothing pending.
    pub fn mark_unread(&mut self, chat: &str, cx: &mut Context<Self>) {
        if self
            .chats
            .update(cx, |list, cx| list.mark_unread_locally(chat, cx))
        {
            self.sink.send(Command::MarkUnread(chat.to_owned()));
        }
    }

    fn send_mark_read(&self, chat: &str) {
        self.sink.send(Command::MarkRead {
            chat: chat.to_owned(),
            receipts: self.send_read_receipts,
        });
    }

    /// Sends a text, optionally as a reply. False when there was nothing to
    /// send: an empty or whitespace-only text, or a chat that cannot be
    /// written to.
    pub fn send_text(
        &mut self,
        chat: &str,
        text: &str,
        quoting: Option<ReplyTarget>,
        cx: &mut Context<Self>,
    ) -> bool {
        let text = text.trim();
        let writable = self.chats.read(cx).chat(chat).is_none_or(|c| c.can_send());
        if text.is_empty() || !writable {
            return false;
        }
        self.sink.send(Command::SendText {
            chat: chat.to_owned(),
            text: text.to_owned(),
            quoting,
            mentions: Vec::new(),
            preview: None,
        });
        true
    }

    // ---- Calls ------------------------------------------------------------

    /// Places a voice or video call to `chat` (in a group, starts the group's
    /// call). The screen shows it as placing in this same frame; the worker's
    /// snapshots move it on once the offer is out.
    pub fn place_call(&mut self, chat: &str, video: bool, cx: &mut Context<Self>) {
        if self.calls.read(cx).live() {
            cx.emit(StoreEvent::Info(
                "Desligue a chamada atual primeiro.".to_owned(),
            ));
            return;
        }
        let group = ChatKind::from_id(chat) == ChatKind::Group;
        if group && !zapfast::calls::group_calls_enabled() {
            cx.emit(StoreEvent::Info(
                "O ZapFast ainda não faz chamadas em grupo: ligue pelo celular.".to_owned(),
            ));
            return;
        }
        let generation = zapfast::calls::next_generation();
        let cancel = Arc::new(AtomicBool::new(false));
        self.sink.send(Command::StartCall {
            chat: chat.to_owned(),
            video,
            generation,
            cancel: Arc::clone(&cancel),
        });
        let mut placing = CallUpdate::placing(generation, chat.to_owned(), video);
        if group {
            placing.group = Some(GroupCall::default());
        }
        self.calls
            .update(cx, |calls, cx| calls.begin(placing, cancel, cx));
    }

    /// Answers the ringing call.
    pub fn answer_call(&mut self, cx: &mut Context<Self>) {
        if self.calls.update(cx, |calls, cx| calls.answer(cx)) {
            self.sink.send(Command::AnswerCall);
        }
    }

    /// Declines the ringing call; its screen goes at once.
    pub fn decline_call(&mut self, cx: &mut Context<Self>) {
        self.sink.send(Command::DeclineCall);
        self.end_call_here(cx);
    }

    /// Hangs up; the screen goes at once, the reader knows how it ended.
    pub fn hang_up(&mut self, cx: &mut Context<Self>) {
        self.sink.send(Command::HangupCall);
        self.end_call_here(cx);
    }

    fn end_call_here(&mut self, cx: &mut Context<Self>) {
        self.calls.update(cx, |calls, cx| calls.dismiss(cx));
        self.call_pictures
            .update(cx, |pictures, cx| pictures.follow(None, cx));
    }

    /// Mutes or unmutes the call's microphone.
    pub fn set_call_muted(&mut self, muted: bool) {
        self.sink.send(Command::SetCallMuted(muted));
    }

    /// Turns the call's camera on or off.
    pub fn set_call_camera(&mut self, on: bool) {
        self.sink.send(Command::SetCallCamera(on));
    }

    /// Asks for the account's call history, for the Calls page.
    pub fn load_call_log(&mut self, cx: &mut Context<Self>) {
        self.calls.update(cx, |calls, _| calls.asked_log());
        self.sink.send(Command::LoadCallLog);
    }

    /// Reacts to a message with `emoji`; reacting again with the same emoji
    /// takes the reaction back (an empty emoji, as the backend reads it).
    pub fn react(&mut self, chat: &str, message: &str, emoji: &str, cx: &mut Context<Self>) {
        let ours = self.conversations.get(chat).and_then(|c| {
            c.read(cx).message(message).and_then(|m| {
                m.reactions
                    .iter()
                    .find(|r| r.from_me)
                    .map(|r| r.emoji.clone())
            })
        });
        let emoji = if ours.as_deref() == Some(emoji) {
            String::new()
        } else {
            emoji.to_owned()
        };
        self.sink.send(Command::React {
            chat: chat.to_owned(),
            message: message.to_owned(),
            emoji,
        });
    }

    /// Downloads the attachment of `message`. `manual` is the reader asking
    /// (no size limit); the automatic kind refuses what is past the limit. The
    /// row shows the download from here on, and asking twice sends one command.
    pub fn download(&mut self, chat: &str, message: &str, manual: bool, cx: &mut Context<Self>) {
        let Some(conversation) = self.conversations.get(chat).cloned() else {
            return;
        };
        let wanted = conversation
            .read(cx)
            .message(message)
            .and_then(|m| m.content.media())
            .is_some_and(|media| {
                media.path.is_none()
                    && !matches!(media.state, MediaState::Downloading)
                    && (manual || media.is_within_download_limit())
            });
        if !wanted {
            return;
        }
        conversation.update(cx, |c, cx| {
            c.set_media_state(message, MediaState::Downloading, cx)
        });
        self.sink.send(Command::Download {
            manual,
            card: None,
            chat: chat.to_owned(),
            message: message.to_owned(),
        });
    }

    /// Asks for a pairing code to type on the phone instead of scanning.
    pub fn pair_with_phone(&mut self, phone: &str) {
        let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            self.sink.send(Command::PairWithPhone(digits));
        }
    }

    /// Asks for an avatar picture once; the answer is `Event::Avatar`.
    pub fn request_avatar(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .chats
            .update(cx, |list, _| list.should_request_avatar(id))
        {
            self.sink.send(Command::FetchAvatar {
                id: id.to_owned(),
                full: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::chats::fixtures::chat;
    use crate::state::conversation::fixtures::{CHAT, message};
    use gpui::TestAppContext;
    use zapfast::backend::LinkStatus;
    use zapfast::model::{Delivery, Reaction};

    fn setup(cx: &mut TestAppContext) -> (Entity<Store>, Rc<RecordingSink>) {
        let sink = Rc::new(RecordingSink::default());
        let store = cx.new(|cx| Store::new(sink.clone(), cx));
        (store, sink)
    }

    fn apply(store: &Entity<Store>, event: Event, cx: &mut TestAppContext) {
        store.update(cx, |store, cx| store.apply_event(event, cx));
    }

    fn connected(store: &Entity<Store>, cx: &mut TestAppContext) {
        apply(store, Event::Link(LinkStatus::Connected), cx);
    }

    fn unread_chat(unread: u32) -> zapfast::model::Chat {
        let mut c = chat(CHAT, "Ana", 100);
        c.unread = unread;
        c
    }

    #[gpui::test]
    fn events_become_session_chats_and_messages(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Link(LinkStatus::Connecting), cx);
        apply(
            &store,
            Event::Me {
                id: "5511@s.whatsapp.net".into(),
                lid: None,
                name: Some("Gigio".into()),
                about: None,
            },
            cx,
        );
        apply(&store, Event::Syncing(true), cx);
        apply(&store, Event::SyncProgress(55), cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![message("m1", 10), message("m2", 20)],
                older: false,
                complete: true,
            },
            cx,
        );
        store.update(cx, |store, cx| {
            let session = store.session.read(cx);
            assert_eq!(session.link, LinkStatus::Connecting);
            assert_eq!(session.me.as_ref().unwrap().name.as_deref(), Some("Gigio"));
            assert!(session.syncing);
            assert_eq!(session.sync_progress, Some(55));
            assert_eq!(store.chats.read(cx).chats().len(), 1);
            let conversation = store.conversation(CHAT, cx);
            assert_eq!(conversation.read(cx).messages.len(), 2);
            assert!(conversation.read(cx).complete);
            assert_eq!(store.applied, 6);
        });
        assert!(sink.take().is_empty(), "applying events sends nothing");
    }

    #[gpui::test]
    fn events_the_app_does_not_use_yet_change_nothing(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Labels(Vec::new()), cx);
        apply(&store, Event::LinkPreviewsDisabled(true), cx);
        assert!(sink.take().is_empty());
        store.read_with(cx, |store, cx| {
            assert_eq!(store.session.read(cx).link, LinkStatus::Starting);
            assert!(store.chats.read(cx).chats().is_empty());
        });
    }

    #[gpui::test]
    fn opening_a_chat_loads_its_first_page_once_and_reads_it(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![unread_chat(3)]), cx);
        store.update(cx, |store, cx| store.open_chat(Some(CHAT.into()), cx));
        let sent = sink.take();
        assert!(matches!(
            &sent[..],
            [
                Command::LoadChat { chat, before: None },
                Command::MarkRead { chat: read, receipts: true },
            ] if chat == CHAT && read == CHAT
        ));
        store.read_with(cx, |store, cx| {
            let list = store.chats.read(cx);
            assert_eq!(list.open.as_deref(), Some(CHAT));
            assert_eq!(list.chat(CHAT).unwrap().unread, 0);
        });
        // Opening it again, or the chat list arriving again, asks for nothing.
        store.update(cx, |store, cx| store.open_chat(Some(CHAT.into()), cx));
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        connected(&store, cx);
        assert!(sink.take().is_empty());
    }

    #[gpui::test]
    fn a_message_that_arrives_in_the_open_chat_is_read_while_looking(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        store.update(cx, |store, cx| store.open_chat(Some(CHAT.into()), cx));
        sink.take();
        apply(&store, Event::ChatUpdated(Box::new(unread_chat(1))), cx);
        assert!(matches!(
            &sink.take()[..],
            [Command::MarkRead { receipts: true, .. }]
        ));
        store.read_with(cx, |store, cx| {
            assert_eq!(store.chats.read(cx).chat(CHAT).unwrap().unread, 0);
        });
        // The window behind others: the chat stays unread, and is read when
        // it comes back.
        store.update(cx, |store, cx| store.set_window_active(false, cx));
        apply(&store, Event::ChatUpdated(Box::new(unread_chat(2))), cx);
        assert!(sink.take().is_empty());
        store.read_with(cx, |store, cx| {
            assert_eq!(store.chats.read(cx).chat(CHAT).unwrap().unread, 2);
        });
        store.update(cx, |store, cx| store.set_window_active(true, cx));
        assert!(matches!(&sink.take()[..], [Command::MarkRead { .. }]));
    }

    #[gpui::test]
    fn the_read_receipts_setting_goes_with_the_command(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![unread_chat(1)]), cx);
        store.update(cx, |store, cx| {
            store.send_read_receipts = false;
            store.mark_read(CHAT, cx);
        });
        assert!(matches!(
            &sink.take()[..],
            [Command::MarkRead {
                receipts: false,
                ..
            }]
        ));
    }

    #[gpui::test]
    fn sending_text_a_reply_and_nothing(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        let sent = store.update(cx, |store, cx| {
            [
                store.send_text(CHAT, "  olá  ", None, cx),
                store.send_text(CHAT, "resposta", Some("m1".into()), cx),
                store.send_text(CHAT, "   \n ", None, cx),
            ]
        });
        assert_eq!(sent, [true, true, false]);
        let commands = sink.take();
        assert_eq!(commands.len(), 2);
        assert!(matches!(
            &commands[0],
            Command::SendText { chat, text, quoting: None, .. } if chat == CHAT && text == "olá"
        ));
        assert!(matches!(
            &commands[1],
            Command::SendText { quoting: Some(target), text, .. }
                if target.id == "m1" && target.chat.is_none() && text == "resposta"
        ));
    }

    #[gpui::test]
    fn a_chat_that_cannot_be_written_to_takes_no_text(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        let mut read_only = chat(CHAT, "Avisos", 1);
        read_only.read_only = true;
        apply(&store, Event::Chats(vec![read_only]), cx);
        assert!(!store.update(cx, |store, cx| store.send_text(CHAT, "oi", None, cx)));
        assert!(sink.take().is_empty());
    }

    #[gpui::test]
    fn reacting_twice_with_the_same_emoji_takes_the_reaction_back(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![message("m1", 10)],
                older: false,
                complete: true,
            },
            cx,
        );
        let react = |store: &Entity<Store>, emoji: &str, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| store.react(CHAT, "m1", emoji, cx));
        };
        react(&store, "👍", cx);
        let mut reacted = message("m1", 10);
        reacted.reactions.push(Reaction {
            sender: "me".into(),
            from_me: true,
            emoji: "👍".into(),
        });
        apply(&store, Event::MessageUpdated(Box::new(reacted)), cx);
        react(&store, "👍", cx);
        react(&store, "❤️", cx);
        let emojis: Vec<String> = sink
            .take()
            .into_iter()
            .map(|command| match command {
                Command::React { emoji, message, .. } => {
                    assert_eq!(message, "m1");
                    emoji
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(emojis, ["👍", "", "❤️"]);
    }

    #[gpui::test]
    fn scrolling_to_the_top_pages_the_archive_then_the_phone(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        connected(&store, cx);
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![message("m5", 50), message("m6", 60)],
                older: false,
                complete: false,
            },
            cx,
        );
        store.update(cx, |store, cx| {
            store.load_older(CHAT, cx);
            store.load_older(CHAT, cx); // already loading: nothing more
        });
        let sent = sink.take();
        assert_eq!(sent.len(), 1);
        assert!(matches!(
            &sent[0],
            Command::LoadChat { before: Some((50, id)), .. } if id == "m5"
        ));
        // The page arrives and is the last the archive has.
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![message("m3", 30)],
                older: true,
                complete: true,
            },
            cx,
        );
        store.update(cx, |store, cx| store.load_older(CHAT, cx));
        assert!(matches!(
            &sink.take()[..],
            [Command::FetchOlder { explicit: true, .. }]
        ));
        // Asked once; the phone's "nothing more" ends it for good.
        store.update(cx, |store, cx| store.load_older(CHAT, cx));
        assert!(sink.take().is_empty());
        apply(
            &store,
            Event::OlderFetched {
                chat: CHAT.into(),
                more: false,
                silent: false,
            },
            cx,
        );
        store.update(cx, |store, cx| store.load_older(CHAT, cx));
        assert!(sink.take().is_empty());
    }

    #[gpui::test]
    fn the_phone_is_not_asked_while_offline(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![message("m1", 10)],
                older: false,
                complete: true,
            },
            cx,
        );
        store.update(cx, |store, cx| store.load_older(CHAT, cx));
        assert!(sink.take().is_empty());
    }

    #[gpui::test]
    fn pairing_by_phone_sends_only_the_digits(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        store.update(cx, |store, _| {
            store.pair_with_phone("+55 (11) 99999-0000");
            store.pair_with_phone("abc");
        });
        assert!(matches!(
            &sink.take()[..],
            [Command::PairWithPhone(phone)] if phone == "5511999990000"
        ));
    }

    #[gpui::test]
    fn an_avatar_is_asked_for_once_and_answered(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        store.update(cx, |store, cx| {
            store.request_avatar("a@s.whatsapp.net", cx);
            store.request_avatar("a@s.whatsapp.net", cx);
        });
        assert!(matches!(
            &sink.take()[..],
            [Command::FetchAvatar { full: false, .. }]
        ));
        apply(
            &store,
            Event::Avatar {
                id: "a@s.whatsapp.net".into(),
                full: false,
                path: Some("/tmp/a.jpg".into()),
            },
            cx,
        );
        store.read_with(cx, |store, cx| {
            assert!(store.chats.read(cx).avatar("a@s.whatsapp.net").is_some());
        });
    }

    #[gpui::test]
    fn a_call_is_placed_by_an_intent_and_followed_by_the_workers_snapshots(
        cx: &mut TestAppContext,
    ) {
        use zapfast::calls::{CallPhase, CallUpdate};
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);

        // The button draws the call at once and sends its command.
        store.update(cx, |store, cx| store.place_call(CHAT, true, cx));
        let sent = sink.take();
        let Some(Command::StartCall {
            chat,
            video: true,
            generation,
            ..
        }) = sent.into_iter().next()
        else {
            panic!("a call to start");
        };
        assert_eq!(chat, CHAT);
        store.read_with(cx, |store, cx| {
            let calls = store.calls.read(cx);
            assert_eq!(calls.call().unwrap().phase, CallPhase::Placing);
            assert!(calls.live_in(CHAT));
        });

        // The worker's snapshots move it on; the pictures follow it.
        let mut up = CallUpdate::placing(generation, CHAT.into(), true);
        up.phase = CallPhase::Active;
        up.remote_video = true;
        apply(&store, Event::Call(Box::new(up)), cx);
        let frame = || {
            Arc::new(zapfast::pixels::PixelImage::filled(
                [2, 2],
                zapfast::pixels::Pixel::from_rgb(9, 9, 9),
            ))
        };
        apply(
            &store,
            Event::CallVideo {
                local: None,
                remote: Some(frame()),
                from: None,
            },
            cx,
        );
        store.read_with(cx, |store, cx| {
            assert_eq!(
                store.calls.read(cx).call().unwrap().phase,
                CallPhase::Active
            );
            assert!(store.call_pictures.read(cx).remote().is_some());
        });

        // Mute and camera are commands; hanging up sends one and takes the
        // call down here at once.
        store.update(cx, |store, _| {
            store.set_call_muted(true);
            store.set_call_camera(false);
        });
        assert!(matches!(
            sink.take().as_slice(),
            [Command::SetCallMuted(true), Command::SetCallCamera(false)]
        ));
        store.update(cx, |store, cx| store.hang_up(cx));
        assert!(matches!(sink.take().as_slice(), [Command::HangupCall]));
        store.read_with(cx, |store, cx| {
            assert!(store.calls.read(cx).call().is_none());
            assert!(store.call_pictures.read(cx).remote().is_none());
        });

        // A frame with no call up is not kept.
        apply(
            &store,
            Event::CallVideo {
                local: None,
                remote: Some(frame()),
                from: None,
            },
            cx,
        );
        store.read_with(cx, |store, cx| {
            assert!(store.call_pictures.read(cx).remote().is_none());
        });
    }

    #[gpui::test]
    fn a_ringing_call_is_announced_once_and_answered_once(cx: &mut TestAppContext) {
        use zapfast::calls::{CallPhase, CallUpdate};
        use zapfast::model::CallDirection;
        let (store, sink) = setup(cx);
        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let log = seen.clone();
        cx.update(|cx| {
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                if let StoreEvent::CallRinging { chat, video, .. } = event {
                    log.borrow_mut().push(format!("{chat} {video}"));
                }
            })
            .detach()
        });
        let mut ring = CallUpdate::placing(41, CHAT.into(), false);
        ring.direction = CallDirection::Incoming;
        ring.phase = CallPhase::Incoming;
        apply(&store, Event::Call(Box::new(ring.clone())), cx);
        apply(&store, Event::Call(Box::new(ring)), cx);
        assert_eq!(*seen.borrow(), [format!("{CHAT} false")]);

        store.update(cx, |store, cx| {
            store.answer_call(cx);
            store.answer_call(cx);
        });
        assert!(matches!(sink.take().as_slice(), [Command::AnswerCall]));
        store.update(cx, |store, cx| store.decline_call(cx));
        assert!(matches!(sink.take().as_slice(), [Command::DeclineCall]));
        store.read_with(cx, |store, cx| {
            assert!(store.calls.read(cx).call().is_none())
        });
    }

    #[gpui::test]
    fn the_call_history_the_devices_and_a_call_for_the_phone_only(cx: &mut TestAppContext) {
        use zapfast::calls::{CallPhase, CallUpdate};
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        store.update(cx, |store, cx| store.load_call_log(cx));
        assert!(matches!(sink.take().as_slice(), [Command::LoadCallLog]));
        apply(&store, Event::CallLog(vec![message("c1", 10)]), cx);
        apply(&store, Event::CallDevices(Box::default()), cx);
        store.read_with(cx, |store, cx| {
            let calls = store.calls.read(cx);
            assert_eq!(calls.log().len(), 1);
            assert!(calls.log_loaded());
        });

        // A group call that rings on the phone only is a notice, never a call.
        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let log = seen.clone();
        cx.update(|cx| {
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                if let StoreEvent::Info(text) = event {
                    log.borrow_mut().push(text.clone());
                }
            })
            .detach()
        });
        let mut ring = CallUpdate::placing(5, CHAT.into(), false);
        ring.phase = CallPhase::Incoming;
        apply(&store, Event::PhoneOnlyCall(Box::new(ring)), cx);
        assert_eq!(seen.borrow().len(), 1);
        assert!(seen.borrow()[0].contains("Ana"));
        store.read_with(cx, |store, cx| {
            assert!(store.calls.read(cx).call().is_none())
        });
    }

    #[gpui::test]
    fn removed_and_cleared_chats(cx: &mut TestAppContext) {
        let (store, _) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![message("m1", 10), message("m2", 20)],
                older: false,
                complete: true,
            },
            cx,
        );
        apply(
            &store,
            Event::ChatCleared {
                chat: CHAT.into(),
                through: 10,
            },
            cx,
        );
        store.update(cx, |store, cx| {
            assert_eq!(store.conversation(CHAT, cx).read(cx).messages.len(), 1);
        });
        apply(
            &store,
            Event::MessageDeleted {
                chat: CHAT.into(),
                id: "m2".into(),
            },
            cx,
        );
        store.update(cx, |store, cx| {
            assert!(store.conversation(CHAT, cx).read(cx).messages.is_empty());
        });
        apply(&store, Event::ChatRemoved { chat: CHAT.into() }, cx);
        store.read_with(cx, |store, cx| {
            assert!(store.chats.read(cx).chats().is_empty());
            assert!(store.existing_conversation(CHAT).is_none());
        });
    }

    #[gpui::test]
    fn what_the_reader_should_hear_about_is_emitted(cx: &mut TestAppContext) {
        let (store, _) = setup(cx);
        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let log = seen.clone();
        cx.update(|cx| {
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                log.borrow_mut().push(match event {
                    StoreEvent::Incoming { chat, message } => {
                        format!("incoming {chat} {}", message.id)
                    }
                    StoreEvent::SendRefused { reason, .. } => format!("refused {reason:?}"),
                    StoreEvent::CallRinging { chat, video, .. } => format!("ring {chat} {video}"),
                    StoreEvent::Error(text) => format!("error {text}"),
                    StoreEvent::Info(text) => format!("info {text}"),
                })
            })
            .detach()
        });
        apply(
            &store,
            Event::Incoming {
                chat: CHAT.into(),
                message: Box::new(message("m9", 9)),
            },
            cx,
        );
        apply(&store, Event::Error("boom".into()), cx);
        apply(&store, Event::Info("fyi".into()), cx);
        apply(
            &store,
            Event::SendRefused {
                chat: CHAT.into(),
                quoting: None,
                unsent: Unsent::Text("oi".into()),
                reason: Refusal::Offline,
            },
            cx,
        );
        assert_eq!(
            *seen.borrow(),
            [
                format!("incoming {CHAT} m9"),
                "error boom".to_owned(),
                "info fyi".to_owned(),
                "refused Offline".to_owned(),
            ]
        );
    }

    #[gpui::test]
    fn a_take_goes_out_as_one_voice_message_in_the_chat_it_began_in(cx: &mut TestAppContext) {
        use std::time::Duration;
        let (store, sink) = setup(cx);
        let mut read_only = chat("1@g.us", "Avisos", 1);
        read_only.read_only = true;
        apply(
            &store,
            Event::Chats(vec![chat(CHAT, "Ana", 100), read_only]),
            cx,
        );
        store.update(cx, |store, cx| {
            store
                .recording
                .update(cx, |r, _| r.rehearse(vec![0.2; 3], Duration::from_secs(2)))
        });
        sink.take();
        let asked = store.update(cx, |store, cx| {
            [
                store.start_recording("1@g.us", cx),
                store.start_recording(CHAT, cx),
                store.start_recording(CHAT, cx),
            ]
        });
        assert_eq!(asked, [false, true, false], "read only, started, running");
        let sent = store.update(cx, |store, cx| {
            [
                store.send_recording(Some("m1".into()), cx),
                store.send_recording(None, cx),
            ]
        });
        assert_eq!(sent, [true, false], "the take goes once");
        assert!(matches!(
            &sink.take()[..],
            [Command::SendVoice { chat, samples, quoting: Some(q) }]
                if chat == CHAT && samples.len() == 48_000 && q.id == "m1"
        ));
        // A take can be thrown away, and sends nothing.
        store.update(cx, |store, cx| {
            store.start_recording(CHAT, cx);
            store.cancel_recording(cx);
        });
        assert!(!store.update(cx, |store, cx| store.send_recording(None, cx)));
        assert!(sink.take().is_empty());
    }

    #[gpui::test]
    fn a_voice_message_is_reported_played_once_and_only_when_it_is_incoming(
        cx: &mut TestAppContext,
    ) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        let voice = |id: &str, from_me: bool, voice_note: bool| {
            let mut message = message(id, 10);
            message.from_me = from_me;
            message.content = Content::Audio {
                media: zapfast::model::Media {
                    mime: "audio/ogg".into(),
                    size: 1,
                    width: None,
                    height: None,
                    album: None,
                    path: None,
                    state: Default::default(),
                },
                seconds: Some(3),
                voice_note,
                waveform: Vec::new(),
            };
            message
        };
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![
                    voice("in", false, true),
                    voice("mine", true, true),
                    voice("file", false, false),
                    message("text", 20),
                ],
                older: false,
                complete: true,
            },
            cx,
        );
        sink.take();
        store.update(cx, |store, cx| {
            for id in ["in", "in", "mine", "file", "text", "missing"] {
                store.mark_played(CHAT, id, cx);
            }
        });
        let sent = sink.take();
        assert!(
            matches!(
                &sent[..],
                [Command::MarkPlayed { chat, message, receipts: true, .. }]
                    if chat == CHAT && message == "in"
            ),
            "{sent:?}"
        );
    }

    #[gpui::test]
    fn picked_files_are_staged_then_sent_once_with_the_caption(cx: &mut TestAppContext) {
        use std::path::PathBuf;
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        store.update(cx, |store, cx| store.pick_files(CHAT, true, cx));
        assert!(matches!(
            &sink.take()[..],
            [Command::PickFiles { chat, documents: true }] if chat == CHAT
        ));
        let staged = |store: &Entity<Store>, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                store.conversation(CHAT, cx).read(cx).staged.clone()
            })
        };
        let picked = |paths: &[&str], documents| Event::Picked {
            chat: CHAT.into(),
            paths: paths.iter().map(PathBuf::from).collect(),
            documents,
        };
        apply(&store, picked(&["a.pdf"], true), cx);
        apply(&store, picked(&["b.pdf", "a.pdf"], true), cx);
        assert_eq!(staged(&store, cx).unwrap().names(), ["a.pdf", "b.pdf"]);
        // The other kind replaces what waits.
        apply(&store, picked(&["c.jpg"], false), cx);
        assert_eq!(staged(&store, cx).unwrap().names(), ["c.jpg"]);

        let sent = store.update(cx, |store, cx| {
            [
                store.send_staged(CHAT, "  olha  ", Some("m1".into()), cx),
                store.send_staged(CHAT, "again", None, cx),
            ]
        });
        assert_eq!(sent, [true, false], "the files go once");
        assert!(staged(&store, cx).is_none());
        assert!(matches!(
            &sink.take()[..],
            [Command::SendFiles { chat, paths, documents: false, view_once: false, caption, quoting: Some(q), .. }]
                if chat == CHAT && paths == &[PathBuf::from("c.jpg")]
                    && caption.as_deref() == Some("olha") && q.id == "m1"
        ));
        // An empty caption is no caption.
        apply(&store, picked(&["d.jpg"], false), cx);
        store.update(cx, |store, cx| store.send_staged(CHAT, " ", None, cx));
        assert!(matches!(
            &sink.take()[..],
            [Command::SendFiles { caption: None, .. }]
        ));
    }

    #[gpui::test]
    fn uploads_show_while_they_go_out_and_can_be_cancelled(cx: &mut TestAppContext) {
        let (store, _) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        let gate = zapfast::model::UploadGate::default();
        let progress = |percent| Event::UploadProgress {
            id: 7,
            gate: gate.clone(),
            chat: CHAT.into(),
            name: "a.pdf".into(),
            percent,
            seconds_left: None,
        };
        let percent = |store: &Entity<Store>, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                store
                    .conversation(CHAT, cx)
                    .read(cx)
                    .uploads
                    .iter()
                    .map(|u| u.percent)
                    .collect::<Vec<_>>()
            })
        };
        apply(&store, progress(0), cx);
        apply(&store, progress(40), cx);
        assert_eq!(percent(&store, cx), [40], "one strip, updated in place");
        store.update(cx, |store, cx| store.cancel_upload(CHAT, 7, cx));
        assert!(gate.is_cancelled());
        apply(&store, Event::UploadEnded { id: 7 }, cx);
        assert!(percent(&store, cx).is_empty());
    }

    #[gpui::test]
    fn starting_a_chat_creates_it_once_and_opens_it(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        sink.take();
        let new = "5511977770000@s.whatsapp.net";
        store.update(cx, |store, cx| {
            store.start_chat(new, "", cx);
            store.start_chat(new, "ignored", cx);
            store.start_chat(CHAT, "Ana", cx);
        });
        let sent = sink.take();
        let ensured: Vec<_> = sent
            .iter()
            .filter_map(|c| match c {
                Command::EnsureChat { chat, name } => Some((chat.as_str(), name.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(ensured, [(new, "+5511977770000")], "once, for the new one");
        store.read_with(cx, |store, cx| {
            let list = store.chats.read(cx);
            assert_eq!(list.open.as_deref(), Some(CHAT), "the last one opened");
            assert_eq!(list.chat(new).unwrap().name, "+5511977770000");
        });
    }

    #[gpui::test]
    fn muting_and_marking_unread_show_at_once_and_reach_the_backend(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        let muted_until = |store: &Entity<Store>, cx: &mut TestAppContext| {
            store.read_with(cx, |s, cx| s.chats.read(cx).chat(CHAT).unwrap().muted_until)
        };
        store.update(cx, |store, cx| store.set_muted(CHAT, Some(500), cx));
        assert_eq!(muted_until(&store, cx), Some(500));
        store.update(cx, |store, cx| store.set_muted(CHAT, None, cx));
        assert_eq!(muted_until(&store, cx), None);
        // A chat that is not in the list is left alone.
        store.update(cx, |store, cx| store.set_muted("nobody", Some(0), cx));
        let sent = sink.take();
        assert!(matches!(
            &sent[..],
            [
                Command::SetMuted(a, Some(500)),
                Command::SetMuted(b, None),
            ] if a == CHAT && b == CHAT
        ));

        store.update(cx, |store, cx| {
            store.mark_unread(CHAT, cx);
            // Already looking unread: nothing more to say.
            store.mark_unread(CHAT, cx);
        });
        assert!(store.read_with(cx, |s, cx| {
            s.chats.read(cx).chat(CHAT).unwrap().marked_unread
        }));
        assert!(matches!(&sink.take()[..], [Command::MarkUnread(c)] if c == CHAT));
    }

    #[gpui::test]
    fn searching_a_chat_asks_once_and_drops_stale_answers(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        store.update(cx, |store, cx| {
            store.search_chat(CHAT, "eng", cx);
            store.search_chat(CHAT, " eng ", cx);
        });
        let asked = sink.take();
        assert!(matches!(
            &asked[..],
            [Command::SearchChatMessages { chat, query, from: None, until: None }]
                if chat == CHAT && query == "eng"
        ));
        let search = |store: &Entity<Store>, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                store
                    .conversation(CHAT, cx)
                    .read(cx)
                    .search
                    .as_ref()
                    .map(|s| (s.query.clone(), s.hits.len(), s.pending))
            })
        };
        let hits = |query: &str, messages: Vec<Message>| Event::ChatHits {
            chat: CHAT.into(),
            query: query.into(),
            from: None,
            until: None,
            messages,
            truncated: false,
        };
        // An answer to another query, or one for a day range, is not ours.
        apply(&store, hits("en", vec![message("m0", 5)]), cx);
        assert_eq!(search(&store, cx), Some(("eng".into(), 0, true)));
        apply(&store, hits("eng", vec![message("m1", 10)]), cx);
        assert_eq!(search(&store, cx), Some(("eng".into(), 1, false)));
        // A new query keeps the old hits on screen until its answer comes.
        store.update(cx, |store, cx| store.search_chat(CHAT, "engine", cx));
        assert_eq!(search(&store, cx), Some(("engine".into(), 1, true)));
        assert_eq!(sink.take().len(), 1);
        // An empty query closes the search and asks nothing.
        store.update(cx, |store, cx| store.search_chat(CHAT, "  ", cx));
        assert_eq!(search(&store, cx), None);
        assert!(sink.take().is_empty());
        // An answer arriving after that finds nothing open.
        apply(&store, hits("engine", vec![message("m1", 10)]), cx);
        assert_eq!(search(&store, cx), None);
    }

    #[gpui::test]
    fn paging_to_a_message_asks_once_and_only_when_it_is_not_loaded(cx: &mut TestAppContext) {
        let (store, sink) = setup(cx);
        apply(&store, Event::Chats(vec![chat(CHAT, "Ana", 100)]), cx);
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![message("m1", 10), message("m2", 20)],
                older: false,
                complete: false,
            },
            cx,
        );
        sink.take();
        let asked = store.update(cx, |store, cx| {
            [
                store.load_until(CHAT, "m2", cx),
                store.load_until(CHAT, "old", cx),
                store.load_until(CHAT, "older", cx),
            ]
        });
        assert_eq!(asked, [false, true, false], "loaded, asked, already asking");
        assert!(matches!(
            &sink.take()[..],
            [Command::LoadUntil { chat, id, before }]
                if chat == CHAT && id == "old" && *before == (10, "m1".to_owned())
        ));
    }

    #[gpui::test]
    fn our_message_goes_from_pending_to_delivered(cx: &mut TestAppContext) {
        let (store, _) = setup(cx);
        let mut sent = message("mine", 10);
        sent.from_me = true;
        sent.status = Delivery::Pending;
        apply(
            &store,
            Event::Messages {
                chat: CHAT.into(),
                messages: vec![sent.clone()],
                older: false,
                complete: true,
            },
            cx,
        );
        sent.status = Delivery::Read;
        apply(&store, Event::MessageUpdated(Box::new(sent)), cx);
        store.update(cx, |store, cx| {
            let conversation = store.conversation(CHAT, cx);
            assert_eq!(
                conversation.read(cx).message("mine").unwrap().status,
                Delivery::Read
            );
        });
    }
}
