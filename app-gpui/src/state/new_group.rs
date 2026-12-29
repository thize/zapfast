//! A group being put together: who is picked, its name and its photo, and the
//! one request in flight. The steps and the rules (who may be offered, when
//! Next and Create are possible, what the name may be) are the core's own
//! [`Draft`], the same the egui app draws; this entity adds what only a window
//! needs, the request that an answer is matched to and the page that closes
//! when the draft is over.

use std::path::PathBuf;

use gpui::{Context, EventEmitter};
use zapfast::model::ChatId;
use zapfast::new_group::{CreateFailure, Created, Draft, Step};

/// What the page around the draft needs to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewGroupEvent {
    /// The draft is over (left, or the group was made): the page goes.
    Closed,
}

impl EventEmitter<NewGroupEvent> for NewGroup {}

/// What a group to create is made of, to hand to the backend.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: u64,
    pub subject: String,
    pub members: Vec<ChatId>,
    pub picture: Option<PathBuf>,
}

#[derive(Default)]
pub struct NewGroup {
    draft: Option<Draft>,
    /// The request WhatsApp has not answered yet.
    request: Option<u64>,
    sequence: u64,
}

impl NewGroup {
    /// The draft, while a group is being put together.
    pub fn draft(&self) -> Option<&Draft> {
        self.draft.as_ref()
    }

    /// Starts an empty draft.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.draft = Some(Draft::default());
        self.request = None;
        cx.notify();
    }

    /// Throws the draft away. An answer to a request still in flight opens
    /// nothing: its group is filed all the same.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.draft.take().is_some() {
            self.request = None;
            cx.emit(NewGroupEvent::Closed);
            cx.notify();
        }
    }

    /// Picks someone, or lets them go; letting the last one go leaves.
    pub fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        if draft.toggle(id) == Step::Leave {
            self.close(cx);
        } else {
            cx.notify();
        }
    }

    /// Goes on to the name once someone is picked.
    pub fn advance(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            draft.advance();
            cx.notify();
        }
    }

    /// One step back; from the first, out.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        if draft.back() == Step::Leave {
            self.close(cx);
        } else {
            cx.notify();
        }
    }

    pub fn set_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut()
            && draft.name != name
        {
            draft.name = name.to_owned();
            cx.notify();
        }
    }

    pub fn set_picture(&mut self, picture: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            draft.picture = picture;
            cx.notify();
        }
    }

    /// Takes the draft as a request to send, or says what stops it.
    pub fn create(&mut self, cx: &mut Context<Self>) -> Result<Request, CreateFailure> {
        let Some(draft) = self.draft.as_mut() else {
            return Err(CreateFailure::NoMembers);
        };
        if draft.creating {
            return Err(CreateFailure::Failed);
        }
        if let Some(problem) = draft.problem() {
            return Err(problem);
        }
        draft.creating = true;
        self.sequence = self.sequence.wrapping_add(1);
        self.request = Some(self.sequence);
        let request = Request {
            id: self.sequence,
            subject: draft.subject().to_owned(),
            members: draft.members.clone(),
            picture: draft.picture.clone(),
        };
        cx.notify();
        Ok(request)
    }

    /// WhatsApp answered `request`: the group (the page goes), or why not (the
    /// draft stays for another try). `None` for an answer nobody waits for.
    pub fn created(
        &mut self,
        request: u64,
        result: Result<Created, CreateFailure>,
        cx: &mut Context<Self>,
    ) -> Option<Result<Created, CreateFailure>> {
        if self.request != Some(request) {
            return None;
        }
        self.request = None;
        match &result {
            Ok(_) => self.close(cx),
            Err(_) => {
                if let Some(draft) = self.draft.as_mut() {
                    draft.creating = false;
                }
                cx.notify();
            }
        }
        Some(result)
    }
}

/// What the notice says when a group could not be made.
pub fn failure_text(failure: CreateFailure) -> &'static str {
    match failure {
        CreateFailure::NoName => "Digite um nome para o grupo.",
        CreateFailure::NameTooLong => "O nome do grupo é longo demais.",
        CreateFailure::NoMembers => "Escolha pelo menos uma pessoa para o grupo.",
        CreateFailure::Offline => "Conecte-se ao WhatsApp para criar um grupo.",
        CreateFailure::Timeout => {
            "O WhatsApp não respondeu a tempo. Se o grupo não aparecer logo, tente de novo."
        }
        CreateFailure::Refused => "O WhatsApp não deixa esta conta criar grupos agora.",
        CreateFailure::RateLimited => "Você criou grupos demais há pouco. Tente mais tarde.",
        CreateFailure::NotAccepted => "O WhatsApp não aceitou o nome ou os participantes.",
        CreateFailure::Failed => "Não foi possível criar o grupo. Tente de novo.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};

    const ANA: &str = "5511911110001@s.whatsapp.net";
    const BRUNO: &str = "5511911110002@s.whatsapp.net";

    #[gpui::test]
    fn picking_everyone_and_letting_them_go_leaves(cx: &mut TestAppContext) {
        let group = cx.new(|_| NewGroup::default());
        let closed = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = closed.clone();
        cx.update(|cx| {
            cx.subscribe(&group, move |_, _: &NewGroupEvent, _| seen.set(seen.get() + 1))
                .detach()
        });
        group.update(cx, |g, cx| {
            g.open(cx);
            g.toggle(ANA, cx);
            g.toggle(BRUNO, cx);
        });
        group.read_with(cx, |g, _| {
            let draft = g.draft().unwrap();
            assert_eq!(draft.members, [ANA, BRUNO]);
            assert!(draft.can_advance());
        });
        group.update(cx, |g, cx| {
            g.toggle(ANA, cx);
            g.toggle(BRUNO, cx);
        });
        assert!(group.read_with(cx, |g, _| g.draft().is_none()));
        assert_eq!(closed.get(), 1);
    }

    #[gpui::test]
    fn the_name_decides_when_a_group_can_be_made_and_back_walks_out(cx: &mut TestAppContext) {
        let group = cx.new(|_| NewGroup::default());
        group.update(cx, |g, cx| {
            g.open(cx);
            g.toggle(ANA, cx);
            g.advance(cx);
            assert_eq!(g.create(cx), Err(CreateFailure::NoName));
            g.set_name("  Churrasco  ", cx);
        });
        let request = group
            .update(cx, |g, cx| g.create(cx))
            .expect("a name and a member are enough");
        assert_eq!(request.subject, "Churrasco", "sent trimmed");
        assert_eq!(request.members, [ANA]);
        // Nothing is sent twice while WhatsApp thinks.
        assert!(group.update(cx, |g, cx| g.create(cx)).is_err());
        group.update(cx, |g, cx| g.back(cx));
        assert!(
            group.read_with(cx, |g, _| g.draft().unwrap().creating),
            "back does nothing while creating"
        );
    }

    #[gpui::test]
    fn an_answer_opens_the_group_closes_the_page_and_a_refusal_keeps_the_draft(
        cx: &mut TestAppContext,
    ) {
        let group = cx.new(|_| NewGroup::default());
        let request = group.update(cx, |g, cx| {
            g.open(cx);
            g.toggle(ANA, cx);
            g.advance(cx);
            g.set_name("Time", cx);
            g.create(cx).unwrap()
        });

        // An answer to another request is nobody's.
        let stale = group.update(cx, |g, cx| {
            g.created(
                request.id + 1,
                Ok(Created {
                    chat: "x@g.us".into(),
                    unadded: Vec::new(),
                }),
                cx,
            )
        });
        assert!(stale.is_none());

        // A refusal says why and lets the reader try again.
        let refused = group.update(cx, |g, cx| {
            g.created(request.id, Err(CreateFailure::RateLimited), cx)
        });
        assert_eq!(refused, Some(Err(CreateFailure::RateLimited)));
        assert!(group.read_with(cx, |g, _| !g.draft().unwrap().creating));
        let again = group.update(cx, |g, cx| g.create(cx)).unwrap();
        assert_ne!(again.id, request.id);

        let created = Created {
            chat: "120363000000000099@g.us".into(),
            unadded: vec![BRUNO.into()],
        };
        let answered = group.update(cx, |g, cx| g.created(again.id, Ok(created.clone()), cx));
        assert_eq!(answered, Some(Ok(created)));
        assert!(group.read_with(cx, |g, _| g.draft().is_none()), "the page goes");
    }

    #[test]
    fn every_failure_has_its_own_words() {
        use CreateFailure::*;
        let all = [
            NoName,
            NameTooLong,
            NoMembers,
            Offline,
            Timeout,
            Refused,
            RateLimited,
            NotAccepted,
            Failed,
        ];
        let texts: std::collections::HashSet<_> = all.into_iter().map(failure_text).collect();
        assert_eq!(texts.len(), all.len());
    }
}
