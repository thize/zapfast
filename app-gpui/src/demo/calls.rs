//! The demo's calls: what the worker would answer to a call's commands, and the
//! call history, with nothing random and no timer. A call placed here is
//! picked up at once, so the screens built on it show a call that is up; a
//! call to us is brought by [`incoming_call`], which a test or a snapshot
//! calls when it wants one to ring.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use zapfast::backend::{Command, Event};
use zapfast::calls::{CallOutcome, CallPhase, CallUpdate, GroupCall, Participant};
use zapfast::model::{CallDirection, CallStatus, ChatKind, Content, Delivery, Message};
use zapfast::pixels::{Pixel, PixelImage};

use super::{ANA, BRUNO, CAMILA, FAMILY, NOW};
use crate::bridge::Injector;

thread_local! {
    /// The call to us that rings, until it is answered or refused: the
    /// responder lives behind the store's sink, out of reach of
    /// [`incoming_call`], so the ringing call is handed over here.
    static RINGING: RefCell<Option<CallUpdate>> = const { RefCell::new(None) };
}

/// The call the responder is in, if any.
#[derive(Default)]
pub struct Script {
    call: RefCell<Option<CallUpdate>>,
}

impl Script {
    /// Answers `command` if it is about calls, as the worker would.
    pub fn respond(&self, injector: &Injector, command: Command) {
        match command {
            Command::StartCall {
                chat,
                video,
                generation,
                ..
            } => {
                let mut call = CallUpdate::placing(generation, chat.clone(), video);
                if ChatKind::from_id(&chat) == ChatKind::Group {
                    call.group = Some(roster());
                }
                for phase in [CallPhase::Dialing, CallPhase::Ringing] {
                    call.phase = phase;
                    injector.send(Event::Call(Box::new(call.clone())));
                }
                self.connect(injector, call);
            }
            Command::AnswerCall => {
                let call = self.current();
                if let Some(call) = call {
                    self.connect(injector, call);
                }
            }
            Command::DeclineCall => self.end(injector, CallOutcome::Declined),
            Command::HangupCall => {
                let outcome = match self.current() {
                    Some(call) if call.phase == CallPhase::Active => CallOutcome::Answered,
                    Some(call) if call.direction == CallDirection::Incoming => {
                        CallOutcome::Declined
                    }
                    _ => CallOutcome::NoAnswer,
                };
                self.end(injector, outcome);
            }
            Command::SetCallMuted(muted) => self.change(injector, |call| call.muted = muted),
            Command::SetCallCamera(on) => {
                self.change(injector, |call| call.camera_on = on);
                if on {
                    injector.send(Event::CallVideo {
                        local: Some(frame(40)),
                        remote: None,
                        from: None,
                    });
                }
            }
            Command::LoadCallLog => injector.send(Event::CallLog(log())),
            _ => {}
        }
    }

    /// The call the commands are about: the one up, or the one that rings.
    fn current(&self) -> Option<CallUpdate> {
        self.call
            .borrow()
            .clone()
            .or_else(|| RINGING.with(|ringing| ringing.borrow().clone()))
    }

    /// The call is up: the media is flowing, and a video call has pictures.
    fn connect(&self, injector: &Injector, mut call: CallUpdate) {
        call.phase = CallPhase::Active;
        call.started = Some(Instant::now());
        if call.video {
            call.camera_on = true;
            call.remote_video = true;
        }
        let video = call.video;
        RINGING.with(|ringing| ringing.borrow_mut().take());
        *self.call.borrow_mut() = Some(call.clone());
        injector.send(Event::Call(Box::new(call)));
        if video {
            injector.send(Event::CallVideo {
                local: Some(frame(40)),
                remote: Some(frame(120)),
                from: None,
            });
        }
    }

    fn change(&self, injector: &Injector, change: impl FnOnce(&mut CallUpdate)) {
        let mut slot = self.call.borrow_mut();
        if let Some(call) = slot.as_mut() {
            change(call);
            injector.send(Event::Call(Box::new(call.clone())));
        }
    }

    fn end(&self, injector: &Injector, outcome: CallOutcome) {
        let ringing = RINGING.with(|ringing| ringing.borrow_mut().take());
        if let Some(mut call) = self.call.borrow_mut().take().or(ringing) {
            call.phase = CallPhase::Ended;
            call.outcome = Some(outcome);
            injector.send(Event::Call(Box::new(call)));
        }
    }
}

/// Who is on the family's group call.
fn roster() -> GroupCall {
    let person = |id: &str, joined: bool| Participant {
        id: id.to_owned(),
        joined,
        video: false,
    };
    GroupCall {
        caller: None,
        participants: vec![
            person(ANA, true),
            person(BRUNO, true),
            person(CAMILA, false),
        ],
        link: false,
    }
}

/// A call to us rings: `chat` is calling, with video when asked.
pub fn incoming_call(injector: &Injector, chat: &str, video: bool) -> u64 {
    let generation = zapfast::calls::next_generation();
    let mut call = CallUpdate::placing(generation, chat.to_owned(), video);
    call.direction = CallDirection::Incoming;
    call.phase = CallPhase::Incoming;
    if ChatKind::from_id(chat) == ChatKind::Group {
        let mut group = roster();
        group.caller = Some(ANA.to_owned());
        call.group = Some(group);
    }
    RINGING.with(|ringing| *ringing.borrow_mut() = Some(call.clone()));
    injector.send(Event::Call(Box::new(call)));
    generation
}

/// A picture of a video call: the same every time for the same shade.
pub fn frame(shade: u8) -> Arc<PixelImage> {
    let (width, height) = (64usize, 36usize);
    let pixels = (0..width * height)
        .map(|index| {
            let (x, y) = ((index % width) as u8, (index / width) as u8);
            Pixel::from_rgb(shade.wrapping_add(x), shade.wrapping_add(y), 160)
        })
        .collect();
    Arc::new(PixelImage::new([width, height], pixels))
}

struct Entry {
    number: u32,
    chat: &'static str,
    from_me: bool,
    ago: i64,
    video: bool,
    status: CallStatus,
    duration: u64,
    group: bool,
}

fn message(entry: &Entry) -> Message {
    Message {
        id: format!("zapfast-call-demo-{}", entry.number),
        chat: entry.chat.to_owned(),
        sender: String::new(),
        sender_name: None,
        from_me: entry.from_me,
        timestamp: NOW - entry.ago,
        history_order: None,
        content: Content::Call {
            video: entry.video,
            status: entry.status,
            duration: entry.duration,
            group: entry.group,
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

/// The account's call history, newest first.
pub fn log() -> Vec<Message> {
    let entry = |number, chat, from_me, ago, video, status, duration, group| {
        message(&Entry {
            number,
            chat,
            from_me,
            ago,
            video,
            status,
            duration,
            group,
        })
    };
    vec![
        entry(1, ANA, true, 600, false, CallStatus::Answered, 125, false),
        entry(2, BRUNO, false, 3_600, true, CallStatus::Missed, 0, false),
        entry(
            3,
            CAMILA,
            false,
            90_000,
            false,
            CallStatus::Answered,
            2_700,
            false,
        ),
        entry(
            4,
            FAMILY,
            false,
            100_000,
            false,
            CallStatus::Missed,
            0,
            true,
        ),
        entry(5, ANA, true, 180_000, true, CallStatus::NoAnswer, 0, false),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_history_is_newest_first_and_has_every_kind_of_row() {
        let log = log();
        assert!(log.windows(2).all(|w| w[0].timestamp > w[1].timestamp));
        let ids: std::collections::HashSet<_> = log.iter().map(|m| &m.id).collect();
        assert_eq!(ids.len(), log.len(), "unique ids");
        assert!(log.iter().any(|m| m.from_me));
        assert!(log.iter().any(|m| matches!(
            m.content,
            Content::Call {
                status: CallStatus::Missed,
                ..
            }
        )));
        assert!(
            log.iter()
                .any(|m| matches!(m.content, Content::Call { video: true, .. }))
        );
    }

    #[test]
    fn a_picture_is_the_same_every_time() {
        assert_eq!(*frame(40), *frame(40));
        assert_ne!(*frame(40), *frame(120));
    }
}
