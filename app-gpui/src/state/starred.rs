//! The messages the reader starred, across every chat, newest star first: the
//! list the "Mensagens favoritas" page shows. Which messages of one chat are
//! starred lives in that chat's `Conversation`, for the mark in its bubbles.

use gpui::Context;
use zapfast::archive::Starred;

#[derive(Debug, Default)]
pub struct StarredMessages {
    items: Vec<Starred>,
    /// Whether the archive's list arrived since the page was asked for.
    loaded: bool,
}

impl StarredMessages {
    pub fn items(&self) -> &[Starred] {
        &self.items
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// The archive's list.
    pub fn set(&mut self, items: Vec<Starred>, cx: &mut Context<Self>) {
        self.items = items;
        self.loaded = true;
        cx.notify();
    }

    /// A message that lost its star leaves the list at once; one that gained
    /// it appears when the list is asked for again.
    pub fn remove(&mut self, chat: &str, message: &str, cx: &mut Context<Self>) {
        let before = self.items.len();
        self.items
            .retain(|item| !(item.message.chat == chat && item.message.id == message));
        if self.items.len() != before {
            cx.notify();
        }
    }

    /// The next answer is a new one: the page shows "carregando" until then.
    pub fn expect_reload(&mut self, cx: &mut Context<Self>) {
        self.loaded = false;
        cx.notify();
    }
}
