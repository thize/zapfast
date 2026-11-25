//! Synthetic, deterministic data for `--demo` and the tests, and a stand-in
//! for the backend. The data enters the state as the backend's own `Event`s,
//! through [`UiState::apply_event`], so a demo run exercises the path a real
//! account takes. Nothing here reads the network or the clock.

use crate::state::{StateEvent, UiState};
use crate::timefmt::{SECONDS_PER_DAY, days_from_civil};
use gpui::{AppContext as _, Context, Entity, Subscription};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use zapfast::backend::{Event, LinkStatus};
use zapfast::model::{
    Action, Chat, ChatId, ChatKind, Content, Delivery, LastMessage, Media, MediaState, Message,
    Quoted, Reaction,
};

pub const SEED: u64 = 0x5A9F_A57C_0DE5_EED5;
/// The group the conversation tests and snapshots open.
pub const GROUP: &str = "120363025246125486@g.us";
pub const ME: &str = "5511900000000@s.whatsapp.net";
/// How many messages a chat opens with, and how many each older page brings.
pub const PAGE: usize = 40;
/// Not a real pairing payload: it links nothing.
pub const DEMO_QR: &str = "2@ZGVtby1xci1wYXlsb2FkLW5vdC1hLXJlYWwtbGluay1ub3RoaW5nLXRvLXNjYW4tZ29lcy1oZXJl,UFVCTElDLUtFWS1ERU1PLU9OTFk=,SURFTlRJVFktREVNTy1PTkxZ,QURWLURFTU8tT05MWQ==";
pub const DEMO_PAIR_CODE: &str = "ZAPF7K2Q";

/// 2026-09-01 15:00 UTC: what "now" is in the demo.
pub fn now() -> i64 {
    days_from_civil(2026, 9, 1) * SECONDS_PER_DAY + 15 * 3600
}

/// A small, fast, seedable generator (SplitMix64).
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn between(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below(hi - lo + 1)
    }

    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

// ---------------------------------------------------------------------------
// People and chats

struct Person {
    name: &'static str,
    jid: &'static str,
    avatar: Option<&'static str>,
}

const PEOPLE: [Person; 6] = [
    Person {
        name: "Ada Lovelace",
        jid: "5511911110001@s.whatsapp.net",
        avatar: Some("ada.jpg"),
    },
    Person {
        name: "Grace Hopper",
        jid: "5511911110002@s.whatsapp.net",
        avatar: Some("grace.jpg"),
    },
    Person {
        name: "Katherine Johnson",
        jid: "5511911110003@s.whatsapp.net",
        avatar: Some("katherine.jpg"),
    },
    Person {
        name: "Dorothy Vaughan",
        jid: "5511911110004@s.whatsapp.net",
        avatar: Some("dorothy.jpg"),
    },
    Person {
        name: "Margaret Hamilton",
        jid: "5511911110005@s.whatsapp.net",
        avatar: Some("earthrise.jpg"),
    },
    Person {
        name: "Carlos Mendes",
        jid: "5511911110006@s.whatsapp.net",
        avatar: None,
    },
];

/// Members of the groups, besides us.
const MEMBERS: [usize; 4] = [0, 1, 4, 5];

fn blank(id: &str, name: &str, kind: ChatKind) -> Chat {
    Chat {
        id: id.to_owned(),
        name: name.to_owned(),
        group_subject_known: true,
        kind,
        last_activity: 0,
        unread: 0,
        marked_unread: false,
        archived: false,
        pinned: false,
        pinned_at: 0,
        muted_until: None,
        last: None,
        favorite: false,
        favorite_position: 0,
        participants: Vec::new(),
        group_description: None,
        read_only: false,
        left: false,
        info_locked: None,
        admin: false,
        group_settings: None,
        locked: false,
        ephemeral_expiration: None,
        labels: Vec::new(),
        notification_sound: None,
        unread_mention: None,
        voice_speed: None,
    }
}

/// `(id, name, kind, avatar, hours ago of the latest message, unread, pinned,
/// muted, marked unread)`.
type Spec = (
    &'static str,
    &'static str,
    ChatKind,
    Option<&'static str>,
    i64,
    u32,
    bool,
    bool,
    bool,
);

fn specs() -> Vec<Spec> {
    let direct = ChatKind::Direct;
    let group = ChatKind::Group;
    vec![
        (
            GROUP,
            "Família Souza",
            group,
            None,
            0,
            3,
            true,
            false,
            false,
        ),
        (
            PEOPLE[0].jid,
            PEOPLE[0].name,
            direct,
            PEOPLE[0].avatar,
            1,
            1,
            true,
            false,
            false,
        ),
        (
            PEOPLE[1].jid,
            PEOPLE[1].name,
            direct,
            PEOPLE[1].avatar,
            3,
            0,
            false,
            false,
            false,
        ),
        (
            "120363025246125487@g.us",
            "Time de Produto",
            group,
            None,
            6,
            12,
            false,
            true,
            false,
        ),
        (
            PEOPLE[2].jid,
            PEOPLE[2].name,
            direct,
            PEOPLE[2].avatar,
            20,
            0,
            false,
            false,
            false,
        ),
        (
            PEOPLE[3].jid,
            PEOPLE[3].name,
            direct,
            PEOPLE[3].avatar,
            30,
            2,
            false,
            false,
            false,
        ),
        (
            "120363025246125488@g.us",
            "Churrasco de sábado",
            group,
            None,
            52,
            0,
            false,
            false,
            false,
        ),
        (
            PEOPLE[4].jid,
            PEOPLE[4].name,
            direct,
            PEOPLE[4].avatar,
            80,
            0,
            false,
            false,
            true,
        ),
        (
            PEOPLE[5].jid,
            PEOPLE[5].name,
            direct,
            PEOPLE[5].avatar,
            150,
            0,
            false,
            false,
            false,
        ),
        (
            "120363025246125489@g.us",
            "Condomínio Bloco B",
            group,
            None,
            400,
            0,
            false,
            true,
            false,
        ),
    ]
}

/// The chat list: two pinned chats, a muted group with a lot unread, one
/// marked unread, and pictures for most contacts.
pub fn chats() -> Vec<Chat> {
    let now = now();
    specs()
        .into_iter()
        .enumerate()
        .map(
            |(index, (id, name, kind, _, hours_ago, unread, pinned, muted, marked))| {
                let mut chat = blank(id, name, kind);
                chat.last_activity = now - hours_ago * 3600 - 120;
                chat.unread = unread;
                chat.marked_unread = marked;
                chat.pinned = pinned;
                chat.pinned_at = if pinned { 1_000 - index as i64 } else { 0 };
                chat.muted_until = muted.then_some(0);
                if kind == ChatKind::Group {
                    chat.participants = MEMBERS.iter().map(|&p| PEOPLE[p].jid.to_owned()).collect();
                }
                let latest = newest(id, 1).pop();
                chat.last = latest.map(|message| LastMessage {
                    from_me: message.from_me,
                    sender: message.sender.clone(),
                    sender_name: message.sender_name.clone(),
                    summary: message.content.summary(),
                    full: message.content.summary(),
                    labelled: message.content.labelled(),
                    status: message.status,
                });
                chat.last_activity = newest(id, 1)
                    .first()
                    .map_or(chat.last_activity, |m| m.timestamp);
                chat
            },
        )
        .collect()
}

/// The picture files of the chats that have one, as the backend's `Avatar`
/// events carry them.
pub fn avatar_events() -> Vec<Event> {
    let dir = avatar_dir();
    specs()
        .into_iter()
        .filter_map(|(id, _, _, avatar, ..)| {
            avatar.map(|file| Event::Avatar {
                id: id.to_owned(),
                full: false,
                path: Some(dir.join(file)),
            })
        })
        .collect()
}

fn avatar_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../assets/demo/avatars")
}

// ---------------------------------------------------------------------------
// Messages

const SENTENCES: &[&str] = &[
    "Bom dia, pessoal! Tudo bem com vocês?",
    "Não consegui terminar o relatório ontem, vou entregar hoje à tarde.",
    "Alguém pode confirmar a reunião de amanhã às 14h?",
    "Obrigado pela ajuda, foi muito útil.",
    "Esse açaí está incrível, vocês precisam provar!",
    "Estou chegando em dez minutos, não saiam sem mim.",
    "A previsão do tempo diz que vai chover o fim de semana inteiro.",
    "Já vi o documento, tem alguns ajustes de acentuação para fazer.",
    "Pode ser na quinta-feira? Na sexta eu estou viajando.",
    "Que ótima notícia! Parabéns pela promoção, mais que merecida.",
    "Ainda não recebi a confirmação do pagamento, será que deu algum problema?",
    "Vou ligar para o João e já te aviso o que ele disse.",
    "Lembrei que preciso comprar pão, leite e ovos antes de ir para casa.",
    "O ônibus atrasou de novo, o coração já está na mão.",
    "Compartilhei a pasta com todo mundo, qualquer coisa me avisem.",
    "Combinado então, nos vemos lá em frente ao cinema às sete e meia.",
    "Preciso de uma ajudinha com a planilha, as fórmulas não fecham.",
    "Feliz aniversário! Que seu dia seja cheio de alegria e muita festa.",
    "Segue a versão revisada da proposta, olha só o *item 3*.",
    "Eu avisei que ia dar certo, só precisava de _um pouco de paciência_.",
    "Veja o álbum: https://www.exemplo.com.br/fotos/viagem-2026",
];

const SHORT: &[&str] = &[
    "ok",
    "beleza",
    "👍",
    "kkkk",
    "sim",
    "não",
    "boa!",
    "valeu",
    "combinado",
    "tá bom",
    "😂😂",
    "show",
    "🇧🇷 ❤️",
];

const REACTIONS: &[&str] = &["👍", "❤️", "😂", "😮", "😢", "🙏"];

fn media(mime: &str) -> Media {
    Media {
        mime: mime.to_owned(),
        size: 120_000,
        width: Some(1280),
        height: Some(720),
        album: None,
        path: None,
        state: MediaState::Idle,
    }
}

fn content(rng: &mut Rng) -> Content {
    let text = |text: String| Content::Text {
        text,
        preview: None,
    };
    match rng.below(100) {
        0..=4 => Content::Image {
            caption: rng.chance(50).then(|| "olha que lugar bonito".to_owned()),
            media: media("image/jpeg"),
            motion: None,
        },
        5..=7 => Content::Audio {
            media: media("audio/ogg"),
            seconds: Some(rng.between(3, 95) as u32),
            voice_note: true,
            waveform: Vec::new(),
        },
        8..=9 => Content::Document {
            media: media("application/pdf"),
            file_name: "proposta-revisada.pdf".to_owned(),
            caption: None,
            pages: Some(4),
        },
        10 => Content::Video {
            caption: None,
            media: media("video/mp4"),
            seconds: Some(14),
            gif: false,
            note: false,
        },
        11 => Content::Sticker {
            media: media("image/webp"),
            animated: false,
        },
        12..=14 => Content::Location {
            latitude: -23.55,
            longitude: -46.63,
            name: Some("Praça da Sé".to_owned()),
            address: None,
        },
        15..=30 => text(rng.pick(SHORT).to_string()),
        31..=36 => text(format!("{}\n{}", rng.pick(SENTENCES), rng.pick(SENTENCES))),
        _ => text(rng.pick(SENTENCES).to_string()),
    }
}

/// The whole history of `chat`, oldest first. Ids and times are stable, so a
/// page cut from it is the same on every run.
pub fn history(chat: &str) -> Vec<Message> {
    let group = chat.ends_with("@g.us");
    let total = if chat == GROUP { 300 } else { 120 };
    let mut rng = Rng::new(SEED ^ hash(chat));
    let last_activity = specs()
        .into_iter()
        .find(|spec| spec.0 == chat)
        .map_or(0, |spec| now() - spec.4 * 3600 - 120);
    // Build backwards from the latest message so that it lands where the chat
    // list says it did.
    let mut stamps = vec![0i64; total];
    let mut at = last_activity;
    for slot in stamps.iter_mut().rev() {
        *slot = at;
        at -= match rng.below(100) {
            0..=3 => rng.between(8 * 3600, 20 * 3600) as i64,
            4..=15 => rng.between(20 * 60, 3 * 3600) as i64,
            _ => rng.between(20, 12 * 60) as i64,
        };
    }
    let peer = PEOPLE.iter().find(|p| p.jid == chat);
    let mut messages: Vec<Message> = Vec::with_capacity(total);
    for (index, timestamp) in stamps.into_iter().enumerate() {
        let from_me = rng.chance(38);
        let (sender, sender_name) = if from_me {
            (ME.to_owned(), None)
        } else if group {
            let person = &PEOPLE[*rng.pick(&MEMBERS)];
            (person.jid.to_owned(), Some(person.name.to_owned()))
        } else {
            let person = peer.unwrap_or(&PEOPLE[0]);
            (person.jid.to_owned(), Some(person.name.to_owned()))
        };
        let mut message = Message {
            id: format!("D{:08X}{index:04}", hash(chat) as u32),
            chat: chat.to_owned(),
            sender,
            sender_name,
            from_me,
            timestamp,
            history_order: None,
            content: content(&mut rng),
            status: if from_me {
                Delivery::Read
            } else {
                Delivery::None
            },
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        };
        if index > 3 && rng.chance(12) {
            let target = &messages[index - rng.between(1, index.min(30))];
            if let Content::Text { text, .. } = &target.content {
                message.quoted = Some(Quoted {
                    chat: None,
                    id: target.id.clone(),
                    sender: target.sender.clone(),
                    sender_name: target.sender_name.clone(),
                    summary: text.lines().next().unwrap_or_default().to_owned(),
                    labelled: Some(false),
                    mentions: Vec::new(),
                });
            }
        }
        if rng.chance(13) {
            for _ in 0..rng.between(1, 3) {
                let emoji = (*rng.pick(REACTIONS)).to_owned();
                if message.reactions.iter().all(|r| r.emoji != emoji) {
                    let person = &PEOPLE[*rng.pick(&MEMBERS)];
                    message.reactions.push(Reaction {
                        sender: person.jid.to_owned(),
                        from_me: false,
                        emoji,
                    });
                }
            }
            if rng.chance(25) && message.reactions.iter().all(|r| !r.from_me) {
                message.reactions.push(Reaction {
                    sender: ME.to_owned(),
                    from_me: true,
                    emoji: "👍".to_owned(),
                });
            }
        }
        messages.push(message);
    }
    // The newest outgoing messages have not been read yet.
    for (pending, message) in messages.iter_mut().rev().filter(|m| m.from_me).enumerate() {
        message.status = match pending {
            0 => Delivery::Delivered,
            1 => Delivery::Sent,
            _ => break,
        };
    }
    messages
}

/// The newest `count` messages of `chat`, oldest first.
pub fn newest(chat: &str, count: usize) -> Vec<Message> {
    let all = history(chat);
    all[all.len().saturating_sub(count)..].to_vec()
}

/// The `count` messages just before the one with id `before`, oldest first,
/// and whether that is the start of the chat.
pub fn page_before(chat: &str, before: &str, count: usize) -> (Vec<Message>, bool) {
    let all = history(chat);
    let end = all.iter().position(|m| m.id == before).unwrap_or(0);
    let start = end.saturating_sub(count);
    (all[start..end].to_vec(), start == 0)
}

/// The first `count` messages of `chat` (tests that need a conversation).
pub fn messages(chat: &str, count: usize) -> Vec<Message> {
    history(chat).into_iter().take(count).collect()
}

// ---------------------------------------------------------------------------
// The stand-in backend

/// How `--demo` starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Start {
    /// Linked, with the chat list.
    #[default]
    Chats,
    /// Waiting for a QR scan.
    Login,
}

/// Answers the reader's actions as a backend would, from the synthetic data.
/// Latency is simulated by one-shot timers that exist only while something is
/// in flight, so an idle demo has none.
pub struct DemoBackend {
    state: Entity<UiState>,
    /// Messages sent here and changed since, by chat (the synthetic history
    /// does not know them).
    local: HashMap<ChatId, Vec<Message>>,
    sent: u32,
    _actions: Subscription,
}

/// Latencies of the simulated receipts.
const STEP: Duration = Duration::from_millis(400);

impl DemoBackend {
    pub fn start(state: &Entity<UiState>, start: Start, cx: &mut gpui::App) -> Entity<Self> {
        let backend = cx.new(|cx| {
            let subscription = cx.subscribe(state, |this: &mut Self, _, event: &StateEvent, cx| {
                if let StateEvent::Action(action) = event {
                    this.handle(action.clone(), cx);
                }
            });
            Self {
                state: state.clone(),
                local: HashMap::new(),
                sent: 0,
                _actions: subscription,
            }
        });
        match start {
            Start::Login => state.update(cx, |state, cx| {
                state.apply_event(
                    Event::Link(LinkStatus::Unlinked {
                        qr: Some(DEMO_QR.to_owned()),
                        pair_code: None,
                        pairing_phone: None,
                    }),
                    cx,
                )
            }),
            Start::Chats => backend.update(cx, |backend, cx| backend.connect(cx)),
        }
        backend
    }

    /// The phone accepted the link: the chat list arrives.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.emit(Event::Link(LinkStatus::Connected), cx);
        self.emit(Event::Chats(chats()), cx);
        for event in avatar_events() {
            self.emit(event, cx);
        }
    }

    fn emit(&self, event: Event, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.apply_event(event, cx));
    }

    fn handle(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::OpenChat(chat) => {
                let loaded = self
                    .state
                    .read(cx)
                    .conversation(&chat)
                    .is_some_and(|c| c.loaded);
                if !loaded {
                    let messages = newest(&chat, PAGE);
                    self.emit(
                        Event::Messages {
                            chat,
                            complete: messages.len() >= history_len(&messages),
                            messages,
                            older: false,
                        },
                        cx,
                    );
                }
            }
            Action::LoadOlder { chat, .. } => {
                let first = self
                    .state
                    .read(cx)
                    .conversation(&chat)
                    .and_then(|c| c.messages.first().map(|m| m.id.clone()));
                let Some(first) = first else { return };
                let (messages, complete) = page_before(&chat, &first, PAGE);
                self.emit(
                    Event::Messages {
                        chat,
                        messages,
                        older: true,
                        complete,
                    },
                    cx,
                );
            }
            Action::MarkRead(chat) => {
                if let Some(mut updated) = self.state.read(cx).chat(&chat).cloned() {
                    updated.unread = 0;
                    updated.marked_unread = false;
                    self.emit(Event::ChatUpdated(Box::new(updated)), cx);
                }
            }
            Action::SendText {
                chat,
                text,
                quoting,
            } => self.send(chat, text, quoting.map(|target| target.id), cx),
            Action::React {
                chat,
                message,
                emoji,
            } => {
                let found = self
                    .state
                    .read(cx)
                    .conversation(&chat)
                    .and_then(|c| c.messages.iter().find(|m| m.id == message))
                    .cloned();
                if let Some(mut updated) = found {
                    updated.reactions.retain(|r| !r.from_me);
                    if !emoji.is_empty() {
                        updated.reactions.push(Reaction {
                            sender: ME.to_owned(),
                            from_me: true,
                            emoji,
                        });
                    }
                    self.emit(Event::MessageUpdated(Box::new(updated)), cx);
                }
            }
            _ => {}
        }
    }

    fn send(
        &mut self,
        chat: ChatId,
        text: String,
        quoting: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.sent += 1;
        let state = self.state.read(cx);
        let conversation = state.conversation(&chat);
        let timestamp = conversation
            .and_then(|c| c.messages.last())
            .map_or(now(), |last| last.timestamp + 60)
            .max(now());
        let quoted = quoting.and_then(|id| {
            conversation
                .and_then(|c| c.messages.iter().find(|m| m.id == id))
                .map(|target| Quoted {
                    chat: None,
                    id: target.id.clone(),
                    sender: target.sender.clone(),
                    sender_name: target.sender_name.clone(),
                    summary: target.content.summary(),
                    labelled: Some(target.content.labelled()),
                    mentions: Vec::new(),
                })
        });
        let message = Message {
            id: format!("S{:04}", self.sent),
            chat: chat.clone(),
            sender: ME.to_owned(),
            sender_name: None,
            from_me: true,
            timestamp,
            history_order: None,
            content: Content::Text {
                text,
                preview: None,
            },
            status: Delivery::Pending,
            delivered_at: None,
            read_at: None,
            quoted,
            reactions: Vec::new(),
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        };
        self.local
            .entry(chat.clone())
            .or_default()
            .push(message.clone());
        self.emit(Event::MessageUpdated(Box::new(message.clone())), cx);
        // The server's acknowledgement, then the receipts, one timer each.
        let id = message.id.clone();
        cx.spawn(async move |this, cx| {
            for status in [Delivery::Sent, Delivery::Delivered, Delivery::Read] {
                cx.background_executor().timer(STEP).await;
                let done = this.update(cx, |this, cx| {
                    let mut updated = message.clone();
                    updated.id = id.clone();
                    updated.status = status;
                    this.emit(Event::MessageUpdated(Box::new(updated)), cx);
                });
                if done.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Whether a first page is already the whole chat (it never is here).
fn history_len(page: &[Message]) -> usize {
    page.first().map_or(0, |first| history(&first.chat).len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_is_deterministic() {
        assert_eq!(history(GROUP).len(), 300);
        assert_eq!(history(GROUP)[17].id, history(GROUP)[17].id);
        let a: Vec<_> = history(GROUP).iter().map(|m| m.timestamp).collect();
        let b: Vec<_> = history(GROUP).iter().map(|m| m.timestamp).collect();
        assert_eq!(a, b);
        assert!(a.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(chats().len(), 10);
        assert_eq!(chats()[0].name, "Família Souza");
    }

    #[test]
    fn a_chat_row_says_what_its_last_message_was() {
        for chat in chats() {
            let last = chat.last.expect("every demo chat has a last message");
            let newest = newest(&chat.id, 1).pop().unwrap();
            assert_eq!(last.summary, newest.content.summary());
            assert_eq!(chat.last_activity, newest.timestamp);
        }
    }

    #[test]
    fn pages_are_contiguous() {
        let all = history(GROUP);
        let first_page = newest(GROUP, PAGE);
        assert_eq!(first_page[0].id, all[all.len() - PAGE].id);
        let (page, start) = page_before(GROUP, &first_page[0].id, PAGE);
        assert_eq!(page.len(), PAGE);
        assert!(!start);
        assert_eq!(page.last().unwrap().id, all[all.len() - PAGE - 1].id);
        let (last_page, start) = page_before(GROUP, &all[10].id, PAGE);
        assert_eq!(last_page.len(), 10);
        assert!(start);
    }

    #[test]
    fn the_history_has_text_quotes_reactions_and_chips() {
        let all = history(GROUP);
        assert!(all.iter().any(|m| m.quoted.is_some()));
        assert!(all.iter().any(|m| !m.reactions.is_empty()));
        assert!(
            all.iter()
                .any(|m| matches!(m.content, Content::Image { .. }))
        );
        assert!(
            all.iter()
                .any(|m| matches!(m.content, Content::Audio { .. }))
        );
        assert!(
            all.iter()
                .filter(|m| matches!(m.content, Content::Text { .. }))
                .count()
                > 150
        );
    }

    #[test]
    fn avatar_files_exist() {
        let events = avatar_events();
        assert!(events.len() >= 5);
        for event in events {
            let Event::Avatar {
                path: Some(path), ..
            } = event
            else {
                panic!("an avatar event")
            };
            assert!(path.exists(), "{}", path.display());
        }
    }
}
