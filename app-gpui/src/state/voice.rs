//! Playing voice messages and audio: the core's one-clip-at-a-time player
//! (OGG/Opus, MP3, M4A, WAV; the 1.5x and 2x speeds keep the pitch) as an
//! entity, so a bubble's play button and its progress follow it.
//!
//! The player reports through a waker; here that is a message on a channel
//! that a foreground task awaits, so a paused or idle player costs nothing.
//! While a clip plays, one timer at a time redraws the bubble that shows it
//! ten times a second, and nothing else.

use std::path::Path;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui::{Context, EventEmitter, Task};
use zapfast::audio::{Player, State, Status, next_cycled_speed};

/// How often a playing clip's position is drawn again.
pub const TICK: Duration = Duration::from_millis(100);

/// What the player says beyond a repaint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceEvent {
    /// The clip of this message played to its end.
    Finished(String),
    /// The clip could not be decoded or played.
    Error(String),
}

impl EventEmitter<VoiceEvent> for Voice {}

pub struct Voice {
    player: Player,
    /// The timer that draws the position again while a clip plays.
    tick: Option<Task<()>>,
    /// Tests: what was asked to play, while the player is left alone (a
    /// test must not open the sound device of the machine it runs on).
    #[cfg(test)]
    silenced: Option<Vec<String>>,
    /// Tests: the places asked for, `(message, fraction)`.
    #[cfg(test)]
    seeks: Vec<(String, f32)>,
    _wakes: Task<()>,
}

impl Voice {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (wake, mut wakes) = unbounded::<()>();
        let waker = crate::bridge::waker(wake);
        let task = cx.spawn(async move |this, cx| {
            while wakes.next().await.is_some() {
                // Several wake-ups for one change are one poll.
                while wakes.try_recv().is_ok() {}
                if this.update(cx, |voice, cx| voice.poll(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            player: Player::new(waker),
            tick: None,
            #[cfg(test)]
            silenced: None,
            #[cfg(test)]
            seeks: Vec::new(),
            _wakes: task,
        }
    }

    /// From now on a request to play is only written down (tests).
    #[cfg(test)]
    pub fn silence(&mut self) {
        self.silenced = Some(Vec::new());
    }

    /// The places asked for since [`Voice::silence`] (tests).
    #[cfg(test)]
    pub fn seeks(&self) -> Vec<(String, f32)> {
        self.seeks.clone()
    }

    /// The messages asked to play since [`Voice::silence`] (tests).
    #[cfg(test)]
    pub fn requests(&self) -> Vec<String> {
        self.silenced.clone().unwrap_or_default()
    }

    /// Takes what the player finished (a clip decoded, one that ended) and
    /// keeps the clock going while one plays.
    fn poll(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.player.poll() {
            self.player.stop();
            cx.emit(VoiceEvent::Error(error));
        }
        if let Some(message) = self.player.take_finished() {
            cx.emit(VoiceEvent::Finished(message));
        }
        self.keep_time(cx);
        cx.notify();
    }

    /// While a clip plays, draws again in a tenth of a second; otherwise no
    /// timer runs.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        self.tick = self.player.is_playing().then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TICK).await;
                this.update(cx, |voice, cx| voice.poll(cx)).ok();
            })
        });
    }

    /// Plays or pauses the clip of `message`, starting it from `path` when it
    /// is not the one in the player.
    pub fn toggle(&mut self, message: &str, path: &Path, cx: &mut Context<Self>) {
        #[cfg(test)]
        if let Some(requests) = self.silenced.as_mut() {
            requests.push(message.to_owned());
            cx.notify();
            return;
        }
        if let Err(error) = self.player.toggle(message, path) {
            self.player.stop();
            cx.emit(VoiceEvent::Error(error));
        }
        self.keep_time(cx);
        cx.notify();
    }

    /// Plays the clip of `message` from `fraction` (0 to 1) of its length,
    /// starting it from `path` when it is not the one in the player.
    pub fn seek(&mut self, message: &str, path: &Path, fraction: f32, cx: &mut Context<Self>) {
        #[cfg(test)]
        if let Some(requests) = self.silenced.as_mut() {
            requests.push(message.to_owned());
            self.seeks.push((message.to_owned(), fraction));
            cx.notify();
            return;
        }
        if let Err(error) = self.player.seek(message, path, fraction) {
            self.player.stop();
            cx.emit(VoiceEvent::Error(error));
        }
        self.keep_time(cx);
        cx.notify();
    }

    /// Stops what plays and lets the sound device go.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.player.stop();
        self.keep_time(cx);
        cx.notify();
    }

    /// The speed after the current one, as the chip cycles it: 1x, 1.5x, 2x.
    pub fn cycle_speed(&mut self, cx: &mut Context<Self>) -> f32 {
        let speed = self
            .player
            .set_speed(next_cycled_speed(self.player.speed()));
        cx.notify();
        speed
    }

    pub fn speed(&self) -> f32 {
        self.player.speed()
    }

    pub fn status(&self, message: &str) -> Status {
        self.player.status(message)
    }

    /// Whether `message` is the clip in the player (playing, paused or loading).
    pub fn is_current(&self, message: &str) -> bool {
        self.player.status(message).state != State::Idle
    }

    /// The waveform the player worked out for a decoded clip.
    pub fn bars(&self, message: &str) -> Option<Vec<u8>> {
        self.player.bars(message).map(<[u8]>::to_vec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};

    // The player decodes on threads of its own, which GPUI's test scheduler
    // does not allow, and plays on the machine's sound device: what is
    // tested here is what a click asks of it, with the player left alone.
    #[gpui::test]
    fn a_silenced_player_only_writes_down_what_it_is_asked(cx: &mut TestAppContext) {
        let voice = cx.new(Voice::new);
        voice.update(cx, |voice, _| voice.silence());
        let path = std::path::Path::new("clip.ogg");
        voice.update(cx, |voice, cx| {
            voice.toggle("m1", path, cx);
            voice.toggle("m2", path, cx);
        });
        assert_eq!(
            voice.read_with(cx, |voice, _| voice.requests()),
            ["m1", "m2"]
        );
        assert!(!voice.read_with(cx, |voice, _| voice.is_current("m1")));
    }

    #[gpui::test]
    fn the_speed_chip_cycles_one_two_and_back(cx: &mut TestAppContext) {
        let voice = cx.new(Voice::new);
        let speeds: Vec<f32> = (0..4)
            .map(|_| voice.update(cx, |voice, cx| voice.cycle_speed(cx)))
            .collect();
        assert_eq!(speeds, [1.5, 2.0, 1.0, 1.5]);
        assert_eq!(voice.read_with(cx, |voice, _| voice.speed()), 1.5);
    }
}
