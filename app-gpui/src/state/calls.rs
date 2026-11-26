//! The call: the one the window shows (placing, ringing, up, or saying how it
//! ended), the pictures of a video call, the devices the call screen could
//! offer and the account's call history.
//!
//! The state follows the egui app's `handle_call_update` (`src/app/calls.rs`),
//! for one account: the worker's [`CallUpdate`] snapshots are the truth, and
//! what only this window knows is kept here: a call hung up or declined leaves
//! at once and its later snapshots are not drawn; a call that ended keeps the
//! surface for a moment to say how; a call that never heard back from its
//! worker gives up. Commands are the store's business: this entity only holds
//! state, so it can be driven by events alone in a test.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{Context, RenderImage, Task};
use zapfast::call_tones::{Tone, Tones};
use zapfast::calls::{CallPhase, CallUpdate, DeviceList};
use zapfast::model::{CallDirection, Message};
use zapfast::pixels::PixelImage;

use crate::views::avatar::from_pixels;

/// How long a finished call keeps its screen to say how it ended (the egui
/// app's `CALL_FAREWELL`).
pub const FAREWELL: Duration = Duration::from_millis(1500);

/// How long a call may stay placing with no word from its worker before the
/// screen gives up on it (the egui app's `PLACING_TIMEOUT`). Placing waits on
/// device checks and the peer's devices, so it is generous; it is only there
/// so a lost answer never leaves the screen stuck.
pub const PLACING_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Calls {
    call: Option<CallUpdate>,
    /// The call Accept was pressed on: asking twice sends one command.
    answering: Option<u64>,
    /// The call the reader hung up or declined here; whatever the worker still
    /// says about it is not drawn.
    dismissed: Option<u64>,
    /// Set to hang up a call still being placed, so its offer is never sent.
    cancel: Option<Arc<AtomicBool>>,
    devices: DeviceList,
    log: Vec<Message>,
    log_loaded: bool,
    tones: Tones,
    /// The one-shot timers: the farewell's end and the placing call's limit.
    farewell: Option<Task<()>>,
    placing: Option<Task<()>>,
}

impl Default for Calls {
    fn default() -> Self {
        Self {
            call: None,
            answering: None,
            dismissed: None,
            cancel: None,
            devices: DeviceList::default(),
            log: Vec::new(),
            log_loaded: false,
            // Silent until the real app asks for sound: a test or a demo
            // never opens the machine's speakers.
            tones: Tones::new(false),
            farewell: None,
            placing: None,
        }
    }
}

impl Calls {
    /// The real app plays the ringtone and the ringback.
    pub fn set_audible(&mut self, audible: bool) {
        self.tones = Tones::new(audible);
        let tone = self.tone_wanted();
        self.tones.set(tone);
    }

    /// The call on screen, if any.
    pub fn call(&self) -> Option<&CallUpdate> {
        self.call.as_ref()
    }

    /// Whether a call is up or ringing.
    pub fn live(&self) -> bool {
        self.call.as_ref().is_some_and(|call| call.phase.is_live())
    }

    /// Whether this chat has the live call (what a header's call button
    /// reflects).
    pub fn live_in(&self, chat: &str) -> bool {
        self.call
            .as_ref()
            .is_some_and(|call| call.chat == chat && call.phase.is_live())
    }

    /// Whether Accept was pressed on the call on screen.
    pub fn being_answered(&self) -> bool {
        match &self.call {
            Some(call) => self.answering == Some(call.generation),
            None => false,
        }
    }

    /// The tone playing now, or that would be in a silent run.
    pub fn tone(&self) -> Option<Tone> {
        self.tones.current()
    }

    pub fn devices(&self) -> &DeviceList {
        &self.devices
    }

    /// The account's call entries, newest first, once the worker read them.
    pub fn log(&self) -> &[Message] {
        &self.log
    }

    /// Whether the history was asked for already.
    pub fn log_loaded(&self) -> bool {
        self.log_loaded
    }

    pub fn set_devices(&mut self, devices: DeviceList, cx: &mut Context<Self>) {
        self.devices = devices;
        cx.notify();
    }

    pub fn set_log(&mut self, log: Vec<Message>, cx: &mut Context<Self>) {
        self.log = log;
        self.log_loaded = true;
        cx.notify();
    }

    fn tone_wanted(&self) -> Option<Tone> {
        match &self.call {
            Some(call)
                if call.phase == CallPhase::Ringing
                    && call.direction == CallDirection::Outgoing =>
            {
                Some(Tone::Ringback)
            }
            Some(call) if call.phase == CallPhase::Incoming => Some(Tone::Ringtone),
            _ => None,
        }
    }

    fn sync_tone(&mut self) {
        let tone = self.tone_wanted();
        self.tones.set(tone);
    }

    /// Shows a call whose button was just pressed, as placing, in this same
    /// frame: the worker's updates move it on once its offer is out.
    pub fn begin(&mut self, placing: CallUpdate, cancel: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let generation = placing.generation;
        self.apply_update(placing, cx);
        self.cancel = Some(cancel);
        self.placing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PLACING_TIMEOUT).await;
            this.update(cx, |this, cx| this.placing_lapsed(generation, cx))
                .ok();
        }));
    }

    fn placing_lapsed(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(call) = self
            .call
            .clone()
            .filter(|call| call.phase == CallPhase::Placing && call.generation == generation)
        else {
            return;
        };
        log::warn!("[CALL] the call was not placed in time");
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.apply_update(call.not_placed(), cx);
    }

    /// Applies one snapshot from the worker. True when it is a call to us
    /// that just started ringing (the notification's moment).
    pub fn apply_update(&mut self, update: CallUpdate, cx: &mut Context<Self>) -> bool {
        // The call the reader hung up or declined here already left the
        // screen; whatever the worker still says about it is not drawn.
        if self.dismissed == Some(update.generation) {
            return false;
        }
        if let Some(current) = &self.call {
            // An older call's update is stale, except that an incoming call
            // takes the place of one that is only being placed: the worker
            // refuses the placing one as busy.
            if current.generation > update.generation && current.phase != CallPhase::Placing {
                return false;
            }
            // The end of a call other than the one on screen, such as one
            // placed here and refused because a call to us came first, is not
            // drawn over the live one.
            if !update.phase.is_live()
                && current.generation != update.generation
                && current.phase.is_live()
            {
                return false;
            }
        }
        if update.phase != CallPhase::Placing {
            self.placing = None;
        }
        let ringing = update.phase == CallPhase::Incoming
            && self
                .call
                .as_ref()
                .is_none_or(|current| current.generation != update.generation);
        let finished = !update.phase.is_live();
        let was_live = self.live();
        if finished || update.direction == CallDirection::Incoming {
            self.cancel = None;
        }
        self.call = Some(update);
        if finished {
            if !was_live && self.farewell.is_none() {
                // Nothing was drawn for this call, so there is nothing to
                // take down or say farewell to.
                self.call = None;
            } else {
                self.farewell = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(FAREWELL).await;
                    this.update(cx, |this, cx| this.end_farewell(cx)).ok();
                }));
            }
        } else {
            self.farewell = None;
        }
        self.sync_tone();
        cx.notify();
        ringing
    }

    fn end_farewell(&mut self, cx: &mut Context<Self>) {
        self.farewell = None;
        if self.call.as_ref().is_some_and(|call| !call.phase.is_live()) {
            self.call = None;
            self.sync_tone();
            cx.notify();
        }
    }

    /// Marks the call as being answered. False when it already is (or there is
    /// no call), so the command goes out once.
    pub fn answer(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(call) = &self.call else {
            return false;
        };
        if self.answering == Some(call.generation) {
            return false;
        }
        self.answering = Some(call.generation);
        cx.notify();
        true
    }

    /// Takes down the call the reader hung up or declined here at once: they
    /// know how it ended, so there is no farewell to wait through. The worker's
    /// last snapshots about it are not drawn again.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            // A call still being placed is not offered at all.
            cancel.store(true, Ordering::Relaxed);
        }
        let Some(call) = self.call.take() else {
            return;
        };
        self.dismissed = Some(call.generation);
        self.farewell = None;
        self.placing = None;
        self.sync_tone();
        cx.notify();
    }

    /// Records that the call history was asked for.
    pub fn asked_log(&mut self) {
        self.log_loaded = true;
    }
}

/// The pictures of a video call: our own preview, the peer's picture, and on
/// a group call one per member. A separate entity from [`Calls`]: frames come
/// many times a second and only the call screen draws them.
#[derive(Default)]
pub struct CallPictures {
    local: Option<Arc<RenderImage>>,
    remote: Option<Arc<RenderImage>>,
    members: HashMap<String, Arc<RenderImage>>,
    /// Pictures replaced or dropped, for the window to let go of: GPUI keeps a
    /// texture per image until it is told to drop it.
    retired: Vec<Arc<RenderImage>>,
}

impl CallPictures {
    pub fn local(&self) -> Option<&Arc<RenderImage>> {
        self.local.as_ref()
    }

    pub fn remote(&self) -> Option<&Arc<RenderImage>> {
        self.remote.as_ref()
    }

    pub fn member(&self, id: &str) -> Option<&Arc<RenderImage>> {
        self.members.get(id)
    }

    /// The pictures the window should let go of; empty once taken.
    pub fn take_retired(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.retired)
    }

    /// One frame: our own preview, the peer's picture, or both; on a group
    /// call `from` names whose picture `remote` is.
    pub fn set(
        &mut self,
        local: Option<Arc<PixelImage>>,
        remote: Option<Arc<PixelImage>>,
        from: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(image) = local.as_deref().and_then(from_pixels) {
            self.retired.extend(self.local.replace(image));
        }
        if let Some(image) = remote.as_deref().and_then(from_pixels) {
            match from {
                Some(member) => self.retired.extend(self.members.insert(member, image)),
                None => self.retired.extend(self.remote.replace(image)),
            }
        }
        cx.notify();
    }

    /// Forgets the pictures a call no longer carries: a peer who stopped
    /// sending video leaves no picture (the last frame is not a live one), nor
    /// does a member whose video stopped or who left. `None` forgets all.
    pub fn follow(&mut self, call: Option<&CallUpdate>, cx: &mut Context<Self>) {
        let live = call.filter(|call| call.phase.is_live());
        let mut changed = false;
        if live.is_none_or(|call| !call.camera_on) {
            changed |= self.retired_local();
        }
        if live.is_none_or(|call| !call.remote_video) {
            changed |= self.retired_remote();
        }
        let sending: Vec<&str> = live
            .and_then(|call| call.group.as_ref())
            .into_iter()
            .flat_map(|group| &group.participants)
            .filter(|person| person.video)
            .map(|person| person.id.as_str())
            .collect();
        let gone: Vec<String> = self
            .members
            .keys()
            .filter(|member| !sending.contains(&member.as_str()))
            .cloned()
            .collect();
        for member in gone {
            self.retired.extend(self.members.remove(&member));
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn retired_local(&mut self) -> bool {
        self.local
            .take()
            .map(|image| self.retired.push(image))
            .is_some()
    }

    fn retired_remote(&mut self) -> bool {
        self.remote
            .take()
            .map(|image| self.retired.push(image))
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};
    use zapfast::calls::{GroupCall, Participant};

    const ANA: &str = "5511900000001@s.whatsapp.net";

    fn update(generation: u64, phase: CallPhase, direction: CallDirection) -> CallUpdate {
        let mut update = CallUpdate::placing(generation, ANA.to_owned(), false);
        update.phase = phase;
        update.direction = direction;
        update
    }

    #[gpui::test]
    fn a_placed_call_is_drawn_at_once_and_a_hang_up_takes_it_down_without_a_farewell(
        cx: &mut TestAppContext,
    ) {
        let calls = cx.new(|_| Calls::default());
        let cancel = Arc::new(AtomicBool::new(false));
        calls.update(cx, |calls, cx| {
            calls.begin(
                CallUpdate::placing(7, ANA.to_owned(), true),
                cancel.clone(),
                cx,
            )
        });
        calls.read_with(cx, |calls, _| {
            let call = calls.call().expect("the call is on screen");
            assert_eq!(call.phase, CallPhase::Placing);
            assert!(call.video);
            assert!(calls.live_in(ANA));
        });

        // The reader hangs up while it is still being placed: the offer is
        // cancelled, and the worker's later snapshots are not drawn.
        calls.update(cx, |calls, cx| calls.dismiss(cx));
        assert!(cancel.load(Ordering::Relaxed));
        calls.update(cx, |calls, cx| {
            calls.apply_update(update(7, CallPhase::Dialing, CallDirection::Outgoing), cx);
            calls.apply_update(update(7, CallPhase::Failed, CallDirection::Outgoing), cx);
        });
        calls.read_with(cx, |calls, _| assert!(calls.call().is_none()));
    }

    #[gpui::test]
    fn the_phases_move_on_and_the_ringback_plays_while_the_peer_rings(cx: &mut TestAppContext) {
        let calls = cx.new(|_| Calls::default());
        calls.update(cx, |calls, cx| {
            calls.begin(
                CallUpdate::placing(1, ANA.to_owned(), false),
                Arc::default(),
                cx,
            );
            assert!(
                !calls.apply_update(update(1, CallPhase::Dialing, CallDirection::Outgoing), cx)
            );
            assert_eq!(calls.tone(), None);
            calls.apply_update(update(1, CallPhase::Ringing, CallDirection::Outgoing), cx);
            assert_eq!(calls.tone(), Some(Tone::Ringback));
            calls.apply_update(update(1, CallPhase::Active, CallDirection::Outgoing), cx);
            assert_eq!(calls.tone(), None);
        });
        calls.read_with(cx, |calls, _| {
            assert_eq!(calls.call().unwrap().phase, CallPhase::Active);
        });
    }

    #[gpui::test]
    fn a_call_to_us_rings_once_and_is_answered_once(cx: &mut TestAppContext) {
        let calls = cx.new(|_| Calls::default());
        calls.update(cx, |calls, cx| {
            let ring = update(4, CallPhase::Incoming, CallDirection::Incoming);
            assert!(
                calls.apply_update(ring.clone(), cx),
                "the first snapshot rings"
            );
            assert!(
                !calls.apply_update(ring, cx),
                "a repeat does not ring again"
            );
            assert_eq!(calls.tone(), Some(Tone::Ringtone));
            assert!(!calls.being_answered());
            assert!(calls.answer(cx));
            assert!(calls.being_answered());
            assert!(!calls.answer(cx), "Accept pressed twice sends one command");
            calls.apply_update(update(4, CallPhase::Accepted, CallDirection::Incoming), cx);
            assert_eq!(calls.tone(), None);
        });
    }

    #[gpui::test]
    fn a_finished_call_says_how_it_ended_for_a_moment_and_then_goes(cx: &mut TestAppContext) {
        let calls = cx.new(|_| Calls::default());
        calls.update(cx, |calls, cx| {
            calls.apply_update(update(2, CallPhase::Active, CallDirection::Outgoing), cx);
            let mut ended = update(2, CallPhase::Ended, CallDirection::Outgoing);
            ended.outcome = Some(zapfast::calls::CallOutcome::Answered);
            calls.apply_update(ended, cx);
        });
        calls.read_with(cx, |calls, _| {
            let call = calls.call().expect("the farewell is drawn");
            assert_eq!(call.phase, CallPhase::Ended);
            assert!(!calls.live());
        });
        cx.executor()
            .advance_clock(FAREWELL + Duration::from_millis(1));
        cx.run_until_parked();
        calls.read_with(cx, |calls, _| assert!(calls.call().is_none()));
    }

    #[gpui::test]
    fn a_call_that_was_never_drawn_has_no_farewell(cx: &mut TestAppContext) {
        let calls = cx.new(|_| Calls::default());
        calls.update(cx, |calls, cx| {
            calls.apply_update(update(3, CallPhase::Failed, CallDirection::Outgoing), cx);
        });
        calls.read_with(cx, |calls, _| assert!(calls.call().is_none()));
    }

    #[gpui::test]
    fn an_older_call_or_the_end_of_another_one_is_not_drawn_over_the_live_call(
        cx: &mut TestAppContext,
    ) {
        let calls = cx.new(|_| Calls::default());
        calls.update(cx, |calls, cx| {
            calls.apply_update(update(10, CallPhase::Active, CallDirection::Incoming), cx);
            calls.apply_update(update(9, CallPhase::Dialing, CallDirection::Outgoing), cx);
            calls.apply_update(update(11, CallPhase::Failed, CallDirection::Outgoing), cx);
        });
        calls.read_with(cx, |calls, _| {
            let call = calls.call().unwrap();
            assert_eq!((call.generation, call.phase), (10, CallPhase::Active));
        });

        // A call to us takes the place of one that is only being placed.
        let calls = cx.new(|_| Calls::default());
        calls.update(cx, |calls, cx| {
            calls.begin(
                CallUpdate::placing(20, ANA.to_owned(), false),
                Arc::default(),
                cx,
            );
            assert!(
                calls.apply_update(update(5, CallPhase::Incoming, CallDirection::Incoming), cx)
            );
        });
        calls.read_with(cx, |calls, _| {
            assert_eq!(calls.call().unwrap().phase, CallPhase::Incoming);
        });
    }

    #[gpui::test]
    fn a_placing_call_the_worker_never_answers_gives_up(cx: &mut TestAppContext) {
        let calls = cx.new(|_| Calls::default());
        let cancel = Arc::new(AtomicBool::new(false));
        calls.update(cx, |calls, cx| {
            calls.begin(
                CallUpdate::placing(6, ANA.to_owned(), false),
                cancel.clone(),
                cx,
            )
        });
        cx.executor()
            .advance_clock(PLACING_TIMEOUT + Duration::from_millis(1));
        cx.run_until_parked();
        assert!(cancel.load(Ordering::Relaxed), "the offer is never sent");
        calls.read_with(cx, |calls, _| {
            let call = calls.call().expect("the failure is said");
            assert_eq!(call.phase, CallPhase::Failed);
        });
        cx.executor()
            .advance_clock(FAREWELL + Duration::from_millis(1));
        cx.run_until_parked();
        calls.read_with(cx, |calls, _| assert!(calls.call().is_none()));
    }

    #[gpui::test]
    fn pictures_follow_what_the_call_still_carries(cx: &mut TestAppContext) {
        use zapfast::pixels::Pixel;
        let pictures = cx.new(|_| CallPictures::default());
        let frame = || {
            Some(Arc::new(PixelImage::filled(
                [2, 2],
                Pixel::from_rgb(1, 2, 3),
            )))
        };
        pictures.update(cx, |p, cx| {
            p.set(frame(), frame(), None, cx);
            p.set(None, frame(), Some("m1".into()), cx);
        });
        pictures.read_with(cx, |p, _| {
            assert!(p.local().is_some() && p.remote().is_some() && p.member("m1").is_some());
        });

        // The peer stopped sending video; our camera and the member's go on.
        let mut call = update(1, CallPhase::Active, CallDirection::Outgoing);
        call.camera_on = true;
        call.remote_video = false;
        call.group = Some(GroupCall {
            participants: vec![Participant {
                id: "m1".into(),
                joined: true,
                video: true,
            }],
            ..GroupCall::default()
        });
        pictures.update(cx, |p, cx| p.follow(Some(&call), cx));
        pictures.update(cx, |p, _| {
            assert!(p.local().is_some() && p.remote().is_none() && p.member("m1").is_some());
            assert_eq!(
                p.take_retired().len(),
                1,
                "the dropped texture is handed back"
            );
        });

        // The call is over: nothing lingers as if it were live.
        pictures.update(cx, |p, cx| p.follow(None, cx));
        pictures.read_with(cx, |p, _| {
            assert!(p.local().is_none() && p.member("m1").is_none());
        });
    }
}
