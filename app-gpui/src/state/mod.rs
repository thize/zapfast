//! The app's state, as GPUI entities. See [`store`] for how events and
//! commands move through it.

pub mod calls;
pub mod chats;
pub mod contacts;
pub mod conversation;
pub mod qr;
pub mod recording;
pub mod session;
pub mod settings;
pub mod store;
pub mod voice;

pub use calls::{CallPictures, Calls};
pub use chats::{ChatFilter, ChatList, ChatListEvent};
pub use contacts::{Contacts, Person};
pub use conversation::{ChatSearch, Conversation, ConversationEvent};
pub use qr::QrModules;
pub use recording::{Recording, RecordingEvent, Take};
pub use session::{Me, PairingMethod, Session, SessionEvent};
pub use settings::{AppSettings, SettingsEvent};
pub use store::{CommandSink, RecordingSink, Store, StoreEvent};
pub use voice::{Voice, VoiceEvent};
