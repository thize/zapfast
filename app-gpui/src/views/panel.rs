//! The right-hand pane for an open chat: header, messages, the reply bar and
//! the composer.

use super::composer::{Composer, StartRecording, Submit, ToggleAttach, ToggleEmoji};
use super::conversation::{ConversationView, ConversationViewEvent, ReplyDraft};
use super::emoji_picker::{EmojiEvent, EmojiPicker};
use super::recording_bar::{self, RecordingBar, RecordingBarEvent};
use super::search::{SearchBar, SearchEvent};
use super::timefmt;
use super::viewer::ViewerItem;
use crate::bench::Stats;
use crate::state::{
    ChatList, Conversation, ConversationEvent, Recording, RecordingEvent, Store, StoreEvent,
};
use crate::ui::{avatar_picture as avatar, icon, name_color, palette};
use crate::views::avatar::Avatars;
use gpui::{
    AppContext as _, Context, CursorStyle, Entity, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, Role, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, Window, div, px,
};
use std::rc::Rc;
use zapfast::backend::Unsent;
use zapfast::model::{ChatId, ChatKind, ReplyTarget};

/// What the panel asks of the window around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelEvent {
    /// Open the picture viewer on `items[index]`.
    OpenViewer {
        items: Vec<ViewerItem>,
        index: usize,
    },
}

impl gpui::EventEmitter<PanelEvent> for ChatPanel {}

pub struct ChatPanel {
    store: Entity<Store>,
    chats: Entity<ChatList>,
    avatars: Entity<Avatars>,
    chat: ChatId,
    conversation: Entity<ConversationView>,
    composer: Entity<Composer>,
    /// The message being answered, drawn as the bar above the composer.
    reply: Option<ReplyDraft>,
    /// The chat's state, which the search bar reads its hits from.
    state: Entity<Conversation>,
    /// The search bar under the header, while the reader has it open.
    search: Option<Entity<SearchBar>>,
    /// Whether the header's "more" menu is open.
    menu: bool,
    /// The emoji panel above the composer, while the reader has it open.
    emoji: Option<Entity<EmojiPicker>>,
    /// Whether the clip's menu (photo or document) is open.
    attach_menu: bool,
    /// The take being recorded, and the bar that shows it.
    recording: Entity<Recording>,
    recording_bar: Entity<RecordingBar>,
    _emoji_events: Option<Subscription>,
    _search_events: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl ChatPanel {
    pub fn new(
        store: Entity<Store>,
        conversation: Entity<Conversation>,
        avatars: Entity<Avatars>,
        stats: Rc<Stats>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chat = conversation.read(cx).chat.clone();
        let chats = store.read(cx).chats.clone();
        let state = conversation.clone();
        let view = {
            let store = store.clone();
            cx.new(|cx| ConversationView::new(store, conversation, stats, cx))
        };
        let composer = cx.new(|cx| Composer::new(window, cx));
        let on_submit = cx.subscribe(&composer, |this, _, Submit(text), cx| {
            this.send(text.clone(), cx);
        });
        let on_toggle_emoji =
            cx.subscribe_in(&composer, window, |this, _, _: &ToggleEmoji, window, cx| {
                this.toggle_emoji(window, cx)
            });
        let on_toggle_attach = cx.subscribe(&composer, |this, _, _: &ToggleAttach, cx| {
            this.attach_menu = !this.attach_menu;
            cx.notify();
        });
        // The microphone of an empty box starts a take in this chat.
        let on_record = cx.subscribe(&composer, |this, _, _: &StartRecording, cx| {
            let chat = this.chat.clone();
            this.store
                .update(cx, |store, cx| store.start_recording(&chat, cx));
        });
        // The bar takes the composer's place while a take runs here, and the
        // composer comes back when it ends; a failed microphone says so.
        let recording = store.read(cx).recording.clone();
        let bar = {
            let recording = recording.clone();
            cx.new(|cx| RecordingBar::new(recording, cx))
        };
        let on_recording = cx.subscribe_in(
            &recording,
            window,
            |this, _, event: &RecordingEvent, window, cx| {
                if matches!(event, RecordingEvent::Stopped) {
                    this.composer
                        .update(cx, |composer, cx| composer.focus(window, cx));
                }
                cx.notify();
            },
        );
        let on_bar = cx.subscribe(&bar, |this, _, event: &RecordingBarEvent, cx| match event {
            RecordingBarEvent::Cancel => this
                .store
                .update(cx, |store, cx| store.cancel_recording(cx)),
            RecordingBarEvent::Send => this.send_recording(cx),
        });
        // Staged files let an empty box be sent, and their strip is drawn from
        // the state.
        let on_outgoing = cx.subscribe(&state, |this, state, event: &ConversationEvent, cx| {
            if *event == ConversationEvent::Outgoing {
                let staged = state.read(cx).staged.is_some();
                this.composer
                    .update(cx, |composer, cx| composer.set_allow_empty(staged, cx));
                cx.notify();
            }
        });
        // Choosing to reply puts the caret in the box; the bar itself is drawn
        // from the draft.
        let on_reply = cx.subscribe_in(
            &view,
            window,
            |this, _, event: &ConversationViewEvent, window, cx| match event {
                ConversationViewEvent::Reply(draft) => {
                    this.reply = Some(draft.clone());
                    this.composer
                        .update(cx, |composer, cx| composer.focus(window, cx));
                    cx.notify();
                }
                ConversationViewEvent::OpenMedia { message, .. } => {
                    let (items, at) = this.conversation.read(cx).pictures(message);
                    if let Some(index) = at {
                        cx.emit(PanelEvent::OpenViewer { items, index });
                    }
                }
            },
        );
        // A text the worker refused to send (no connection, a blocked
        // contact) comes back into the box instead of being lost.
        let on_refused =
            cx.subscribe_in(&store, window, |this, _, event: &StoreEvent, window, cx| {
                if let StoreEvent::SendRefused {
                    chat,
                    unsent: Unsent::Text(text),
                    ..
                } = event
                    && *chat == this.chat
                {
                    this.composer
                        .update(cx, |composer, cx| composer.restore(text, window, cx));
                }
            });
        let on_chats = cx.observe(&chats, |_, _, cx| cx.notify());
        let on_avatars = cx.observe(&avatars, |_, _, cx| cx.notify());
        Self {
            store,
            chats,
            avatars,
            chat,
            conversation: view,
            composer,
            reply: None,
            state,
            search: None,
            menu: false,
            emoji: None,
            attach_menu: false,
            recording,
            recording_bar: bar,
            _emoji_events: None,
            _search_events: None,
            _subscriptions: vec![
                on_record,
                on_recording,
                on_bar,
                on_submit,
                on_toggle_emoji,
                on_toggle_attach,
                on_outgoing,
                on_reply,
                on_refused,
                on_chats,
                on_avatars,
            ],
        }
    }

    /// Opens the emoji panel above the composer, or closes it when open.
    pub fn toggle_emoji(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.emoji.is_some() {
            return self.close_emoji(window, cx);
        }
        let picker = cx.new(|cx| EmojiPicker::new(window, cx));
        self._emoji_events = Some(cx.subscribe_in(
            &picker,
            window,
            |this, _, event: &EmojiEvent, window, cx| match event {
                EmojiEvent::Picked(text) => {
                    this.composer
                        .update(cx, |composer, cx| composer.insert(text, window, cx));
                }
                EmojiEvent::Close => this.close_emoji(window, cx),
            },
        ));
        picker.update(cx, |picker, cx| {
            picker
                .input()
                .update(cx, |input, cx| input.focus(window, cx))
        });
        self.emoji = Some(picker);
        cx.notify();
    }

    /// Closes the emoji panel and puts the caret back in the message box.
    pub fn close_emoji(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.emoji.take().is_none() {
            return;
        }
        self._emoji_events = None;
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
        cx.notify();
    }

    pub fn emoji_picker(&self) -> Option<&Entity<EmojiPicker>> {
        self.emoji.as_ref()
    }

    /// Opens the search bar under the header, or closes it when open.
    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() {
            return self.close_search(window, cx);
        }
        let (store, state) = (self.store.clone(), self.state.clone());
        let bar = cx.new(|cx| SearchBar::new(store, state, window, cx));
        self._search_events = Some(cx.subscribe_in(
            &bar,
            window,
            |this, _, event: &SearchEvent, window, cx| {
                match event {
                    SearchEvent::Show(id) => this
                        .conversation
                        .update(cx, |view, cx| view.jump_to_id(id, cx)),
                    SearchEvent::Close => this.close_search(window, cx),
                }
            },
        ));
        self.search = Some(bar);
        cx.notify();
    }

    /// Closes the search bar and gives the keys back to the chat.
    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.search.take() else {
            return;
        };
        self._search_events = None;
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.end_chat_search(&chat, cx));
        drop(bar);
        let handle = self.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn search_bar(&self) -> Option<&Entity<SearchBar>> {
        self.search.as_ref()
    }

    // ----- the header's menu ---------------------------------------------------

    pub fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = !self.menu;
        cx.notify();
    }

    pub fn menu_open(&self) -> bool {
        self.menu
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.menu) {
            cx.notify();
        }
    }

    /// Mutes the chat for `seconds` from now, forever for `None`, and the
    /// menu closes. `unmute` takes it back.
    pub fn mute(&mut self, seconds: Option<i64>, cx: &mut Context<Self>) {
        let until = match seconds {
            Some(seconds) => timefmt::now() + seconds,
            None => 0,
        };
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.set_muted(&chat, Some(until), cx));
        self.close_menu(cx);
    }

    pub fn unmute(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.set_muted(&chat, None, cx));
        self.close_menu(cx);
    }

    /// Marks the chat unread and closes it, as WhatsApp does.
    pub fn mark_unread(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self.store.update(cx, |store, cx| {
            store.mark_unread(&chat, cx);
            store.open_chat(None, cx);
        });
        self.close_menu(cx);
    }

    /// Archives the chat, or brings it back when it is archived. The list
    /// follows once the phone confirms.
    pub fn toggle_archived(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        let archived = self
            .chats
            .read(cx)
            .chat(&chat)
            .is_some_and(|known| known.archived);
        self.store
            .update(cx, |store, cx| store.set_archived(&chat, !archived, cx));
        self.close_menu(cx);
    }

    /// Closes the chat: the pane goes back to its empty state.
    pub fn close_chat(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.open_chat(None, cx));
        self.close_menu(cx);
    }

    /// Sends `text`, quoting the message being answered; the bar goes away
    /// once the store took the text.
    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let quoting = self
            .reply
            .as_ref()
            .map(|draft| ReplyTarget::from(draft.message.as_str()));
        let chat = self.chat.clone();
        // Files waiting for a caption go with this text (which may be empty).
        let staged = self.state.read(cx).staged.is_some();
        let sent = self.store.update(cx, |store, cx| {
            if staged {
                store.send_staged(&chat, &text, quoting, cx)
            } else {
                store.send_text(&chat, &text, quoting, cx)
            }
        });
        if sent && self.reply.take().is_some() {
            cx.notify();
        }
    }

    // ----- voice messages --------------------------------------------------------

    /// The bar that shows the take, shown in the composer's place.
    pub fn recording_bar(&self) -> &Entity<RecordingBar> {
        &self.recording_bar
    }

    /// Whether a take is being recorded in this chat.
    pub fn is_recording(&self, cx: &gpui::App) -> bool {
        self.recording.read(cx).chat() == Some(self.chat.as_str())
    }

    /// Ends the take and sends it, as a reply when one is open.
    pub fn send_recording(&mut self, cx: &mut Context<Self>) {
        let quoting = self
            .reply
            .as_ref()
            .map(|draft| ReplyTarget::from(draft.message.as_str()));
        let sent = self
            .store
            .update(cx, |store, cx| store.send_recording(quoting, cx));
        if sent && self.reply.take().is_some() {
            cx.notify();
        }
    }

    // ----- attachments -----------------------------------------------------------

    pub fn attach_menu_open(&self) -> bool {
        self.attach_menu
    }

    /// Asks for the file dialog (`documents`: to go as documents, pictures
    /// included) and closes the clip's menu. The files come back staged.
    pub fn pick_files(&mut self, documents: bool, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.pick_files(&chat, documents, cx));
        self.attach_menu = false;
        cx.notify();
    }

    /// Takes the waiting files back without sending them.
    pub fn discard_staged(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.discard_staged(&chat, cx));
    }

    /// Stops the upload `id`.
    pub fn cancel_upload(&mut self, id: u64, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.cancel_upload(&chat, id, cx));
    }

    pub fn cancel_reply(&mut self, cx: &mut Context<Self>) {
        if self.reply.take().is_some() {
            cx.notify();
        }
    }

    pub fn reply(&self) -> Option<&ReplyDraft> {
        self.reply.as_ref()
    }

    pub fn chat(&self) -> &ChatId {
        &self.chat
    }

    pub fn conversation(&self) -> &Entity<ConversationView> {
        &self.conversation
    }

    pub fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    pub fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        gpui::Focusable::focus_handle(self.conversation.read(cx), cx)
    }
}

impl Render for ChatPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let chat = self.chats.read(cx).chat(&self.chat).cloned();
        let name = chat.as_ref().map_or_else(String::new, |c| c.name.clone());
        let subtitle = chat.as_ref().and_then(|chat| match chat.kind {
            ChatKind::Group => Some(format!("{} participantes", chat.participants.len() + 1)),
            _ => None,
        });
        let picture = self
            .chats
            .read(cx)
            .avatar(&self.chat)
            .cloned()
            .flatten()
            .and_then(|path| {
                self.avatars
                    .update(cx, |avatars, cx| avatars.get(&path, cx))
            });
        let reply = self.reply.clone();
        let recording_here = self.is_recording(cx);
        let (staged, uploads) = {
            let state = self.state.read(cx);
            (state.staged.clone(), state.uploads.clone())
        };
        let header_button = |id: &'static str, label: &'static str, path: &'static str| {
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
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .key_context("Chat")
            .child(
                div()
                    .id("chat-header")
                    .role(Role::Banner)
                    .aria_label(format!("Conversa com {name}"))
                    .flex_none()
                    .h(px(60.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(16.))
                    .bg(p.panel)
                    .border_b_1()
                    .border_color(p.outline)
                    .child(avatar(&name, picture, 40., p.dark))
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
                                    .child(SharedString::from(name)),
                            )
                            .children(subtitle.map(|text| {
                                div()
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(p.secondary)
                                    .child(SharedString::from(text))
                            })),
                    )
                    .child(header_button(
                        "call-video",
                        "Chamada de vídeo",
                        "icons/video.svg",
                    ))
                    .child(
                        header_button("search", "Pesquisar", "icons/search.svg").on_click(
                            cx.listener(|this, _, window, cx| this.toggle_search(window, cx)),
                        ),
                    )
                    .child(
                        header_button("more", "Mais opções", "icons/ellipsis.svg")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(cx))),
                    ),
            )
            .children(self.search.clone())
            .child(
                div().flex_1().min_h_0().child(
                    // Cached: the view re-renders only when it is notified, so
                    // the composer's caret blinking never re-renders the list.
                    self.conversation
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                ),
            )
            .children(reply.map(|reply| {
                div()
                    .id("reply-bar")
                    .role(Role::Group)
                    .aria_label(format!("Respondendo a {}", reply.sender))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(14.))
                    .pt(px(8.))
                    .bg(p.panel)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .overflow_hidden()
                            .rounded(px(8.))
                            .bg(p.surface)
                            .child(div().w(px(4.)).flex_none().bg(p.accent))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(10.))
                                    .py(px(6.))
                                    .flex()
                                    .flex_col()
                                    .text_size(px(13.))
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(name_color(&reply.sender, p.dark))
                                            .child(SharedString::from(reply.sender.clone())),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(p.secondary)
                                            .child(SharedString::from(reply.summary.clone())),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("cancel-reply")
                            .role(Role::Button)
                            .aria_label("Cancelar resposta")
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(32.))
                            .rounded_full()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_reply(cx)))
                            .child(icon("icons/x.svg", 20., p.secondary)),
                    )
            }))
            .children(uploads.into_iter().map(|upload| {
                let id = upload.id;
                let name = if upload.name.is_empty() {
                    "imagem".to_owned()
                } else {
                    upload.name.clone()
                };
                strip(
                    ("upload", id as usize),
                    "icons/paperclip.svg",
                    format!("Enviando {name}… {}%", upload.percent),
                    None,
                    "Cancelar o envio",
                    p,
                    cx.listener(move |this, _, _, cx| this.cancel_upload(id, cx)),
                )
            }))
            .children(staged.map(|staged| {
                let names = staged.names();
                let title = match names.len() {
                    0 => String::new(),
                    1 | 2 => names.join(", "),
                    n => format!("{} e mais {} arquivos", names[0], n - 1),
                };
                strip(
                    ("staged", 0),
                    "icons/paperclip.svg",
                    title,
                    Some("Digite uma legenda e pressione Enter para enviar"),
                    "Descartar os arquivos",
                    p,
                    cx.listener(|this, _, _, cx| this.discard_staged(cx)),
                )
            }))
            .children(self.emoji.clone())
            .child(if recording_here {
                // Cached: its twenty redraws a second stay out of this pane.
                self.recording_bar
                    .clone()
                    .cached(
                        StyleRefinement::default()
                            .w_full()
                            .h(px(recording_bar::HEIGHT)),
                    )
                    .into_any_element()
            } else {
                self.composer.clone().into_any_element()
            })
            .children(self.attach_menu.then(|| {
                let item = |id: &'static str, label: &'static str, path: &'static str| {
                    div()
                        .id(id)
                        .role(Role::MenuItem)
                        .aria_label(label)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .h(px(40.))
                        .cursor(CursorStyle::PointingHand)
                        .text_size(px(14.5))
                        .text_color(p.text)
                        .hover(|s| s.bg(p.surface_hover))
                        .child(icon(path, 18., p.secondary))
                        .child(label)
                };
                div()
                    .id("attach-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.attach_menu = false;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("attach-menu")
                            .role(Role::Menu)
                            .aria_label("Anexar")
                            .absolute()
                            .bottom(px(66.))
                            .left(px(14.))
                            .w(px(220.))
                            .py(px(6.))
                            .flex()
                            .flex_col()
                            .rounded(px(10.))
                            .bg(p.panel)
                            .border_1()
                            .border_color(p.outline)
                            .shadow_lg()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                item("attach-photo", "Fotos e vídeos", "icons/image.svg").on_click(
                                    cx.listener(|this, _, _, cx| this.pick_files(false, cx)),
                                ),
                            )
                            .child(
                                item("attach-document", "Documento", "icons/file-text.svg")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.pick_files(true, cx)),
                                    ),
                            ),
                    )
            }))
            .children(self.menu.then(|| {
                let muted = chat.as_ref().is_some_and(|chat| chat.muted(timefmt::now()));
                let can_mark = chat.as_ref().is_some_and(|chat| !chat.looks_unread());
                let archived = chat.as_ref().is_some_and(|chat| chat.archived);
                let item = |id: &'static str, label: &'static str, path: &'static str| {
                    div()
                        .id(id)
                        .role(Role::MenuItem)
                        .aria_label(label)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .h(px(40.))
                        .cursor(CursorStyle::PointingHand)
                        .text_size(px(14.5))
                        .text_color(p.text)
                        .hover(|s| s.bg(p.surface_hover))
                        .child(icon(path, 18., p.secondary))
                        .child(label)
                };
                let mut card = div()
                    .id("chat-menu")
                    .role(Role::Menu)
                    .aria_label("Opções da conversa")
                    .absolute()
                    .top(px(56.))
                    .right(px(12.))
                    .w(px(260.))
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.outline)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                if muted {
                    card = card.child(
                        item("menu-unmute", "Reativar notificações", "icons/bell.svg")
                            .on_click(cx.listener(|this, _, _, cx| this.unmute(cx))),
                    );
                } else {
                    card = card
                        .child(
                            item(
                                "menu-mute-8h",
                                "Silenciar por 8 horas",
                                "icons/bell-off.svg",
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.mute(Some(8 * 3600), cx))),
                        )
                        .child(
                            item(
                                "menu-mute-week",
                                "Silenciar por 1 semana",
                                "icons/bell-off.svg",
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.mute(Some(7 * 86_400), cx)),
                            ),
                        )
                        .child(
                            item("menu-mute-always", "Silenciar sempre", "icons/bell-off.svg")
                                .on_click(cx.listener(|this, _, _, cx| this.mute(None, cx))),
                        );
                }
                if can_mark {
                    card = card.child(
                        item(
                            "menu-unread",
                            "Marcar como não lida",
                            "icons/message-circle.svg",
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.mark_unread(cx))),
                    );
                }
                card = card.child(
                    item(
                        "menu-archive",
                        if archived {
                            "Desarquivar conversa"
                        } else {
                            "Arquivar conversa"
                        },
                        "icons/archive.svg",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_archived(cx))),
                );
                card = card.child(
                    item("menu-close", "Fechar conversa", "icons/x.svg")
                        .on_click(cx.listener(|this, _, _, cx| this.close_chat(cx))),
                );
                // A click anywhere else closes the menu.
                div()
                    .id("chat-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_menu(cx)),
                    )
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            this.close_menu(cx);
                        }
                    }))
                    .child(card)
            }))
    }
}

/// A line above the composer: an icon, what it is about, an optional hint, and
/// a button that dismisses it (the staged files, an upload).
fn strip(
    id: (&'static str, usize),
    icon_path: &'static str,
    title: String,
    hint: Option<&'static str>,
    close_label: &'static str,
    p: crate::palette::Palette,
    on_close: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(title.clone())
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .pt(px(8.))
        .bg(p.panel)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(p.surface)
                .child(icon(icon_path, 18., p.secondary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .text_size(px(13.5))
                        .child(div().truncate().text_color(p.text).child(title))
                        .children(hint.map(|hint| {
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(p.secondary)
                                .child(hint)
                        })),
                ),
        )
        .child(
            div()
                .id((id.0, id.1 + 1_000_000))
                .role(Role::Button)
                .aria_label(close_label)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded_full()
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(p.surface_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(on_close)
                .child(icon("icons/x.svg", 20., p.secondary)),
        )
}
