//! Recording a voice message: the core's microphone recorder as an entity.
//!
//! The recorder reads the default microphone on a thread of its own and calls
//! a waker after each 50 ms of sound; here that is a message on a channel that
//! a foreground task awaits, so the bar that shows the take redraws about
//! twenty times a second while one runs, and nothing runs otherwise. One take
//! at a time, tied to the chat it started in.

use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui::{Context, EventEmitter, Task};
use zapfast::audio::Recorder;
use zapfast::backend::Waker;
use zapfast::model::ChatId;

/// The shortest take that is sent: a tap on the microphone is not a message.
pub const SHORTEST: Duration = Duration::from_millis(600);

/// What the recording says beyond a repaint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingEvent {
    /// A take began: the pane swaps its composer for the recording bar.
    Started,
    /// The take is over, sent or thrown away: the composer comes back.
    Stopped,
    /// The microphone could not be read, or the take ended on its own.
    Error(String),
}

impl EventEmitter<RecordingEvent> for Recording {}

/// A finished take.
#[derive(Debug, PartialEq)]
pub struct Take {
    pub chat: ChatId,
    /// Mono 48 kHz samples.
    pub samples: Vec<f32>,
}

pub struct Recording {
    waker: Waker,
    recorder: Option<Recorder>,
    chat: Option<ChatId>,
    /// Tests: a take with no microphone behind it, `(levels, elapsed)`.
    #[cfg(test)]
    rehearsal: Option<(Vec<f32>, Duration)>,
    _wakes: Task<()>,
}

impl Recording {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (wake, mut wakes) = unbounded::<()>();
        let waker = crate::bridge::waker(wake);
        let task = cx.spawn(async move |this, cx| {
            while wakes.next().await.is_some() {
                // Several levels for one look are one look.
                while wakes.try_recv().is_ok() {}
                if this
                    .update(cx, |recording, cx| recording.heard(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            waker,
            recorder: None,
            chat: None,
            #[cfg(test)]
            rehearsal: None,
            _wakes: task,
        }
    }

    /// Something changed in the take (a level came, the device failed).
    fn heard(&mut self, cx: &mut Context<Self>) {
        if let Some(error) = self.recorder.as_ref().and_then(Recorder::failure) {
            self.recorder = None;
            self.chat = None;
            cx.emit(RecordingEvent::Error(error));
            cx.emit(RecordingEvent::Stopped);
        }
        cx.notify();
    }

    /// Starts a take in `chat`. False when one is already running.
    pub fn start(&mut self, chat: &str, cx: &mut Context<Self>) -> bool {
        if self.is_recording() {
            return false;
        }
        self.chat = Some(chat.to_owned());
        #[cfg(test)]
        if self.rehearsal.is_some() {
            cx.emit(RecordingEvent::Started);
            cx.notify();
            return true;
        }
        self.recorder = Some(Recorder::start(self.waker.clone()));
        cx.emit(RecordingEvent::Started);
        cx.notify();
        true
    }

    pub fn is_recording(&self) -> bool {
        self.chat.is_some()
    }

    /// The chat the take belongs to.
    pub fn chat(&self) -> Option<&str> {
        self.chat.as_deref()
    }

    /// The loudness of each 50 ms heard, for the bars.
    pub fn levels(&self) -> Vec<f32> {
        #[cfg(test)]
        if let Some((levels, _)) = &self.rehearsal {
            return levels.clone();
        }
        self.recorder
            .as_ref()
            .map(Recorder::levels)
            .unwrap_or_default()
    }

    /// How long sound has been coming in (zero while the device wakes).
    pub fn elapsed(&self) -> Duration {
        #[cfg(test)]
        if let Some((_, elapsed)) = &self.rehearsal {
            return *elapsed;
        }
        self.recorder
            .as_ref()
            .map_or(Duration::ZERO, Recorder::elapsed)
    }

    /// Whether the microphone has started to deliver sound.
    pub fn listening(&self) -> bool {
        #[cfg(test)]
        if self.rehearsal.is_some() {
            return true;
        }
        self.recorder.as_ref().is_some_and(Recorder::listening)
    }

    /// Ends the take and gives back what it heard, unless it was too short or
    /// failed (a failure says so, a short take is just dropped).
    pub fn finish(&mut self, cx: &mut Context<Self>) -> Option<Take> {
        let elapsed = self.elapsed();
        let chat = self.chat.take()?;
        cx.emit(RecordingEvent::Stopped);
        cx.notify();
        #[cfg(test)]
        if self.rehearsal.is_some() {
            return (elapsed >= SHORTEST).then(|| Take {
                chat,
                samples: vec![0.1; 48_000],
            });
        }
        let recorder = self.recorder.take()?;
        match recorder.finish() {
            Ok(samples) if elapsed >= SHORTEST && !samples.is_empty() => {
                Some(Take { chat, samples })
            }
            Ok(_) => None,
            Err(error) => {
                cx.emit(RecordingEvent::Error(error));
                None
            }
        }
    }

    /// Throws the take away.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.chat.take().is_none() {
            return;
        }
        // Dropping the recorder tells its thread to stop.
        self.recorder = None;
        cx.emit(RecordingEvent::Stopped);
        cx.notify();
    }

    /// From now on every take has no microphone behind it, `levels` and
    /// `elapsed` as given (tests): a test never opens the machine's microphone.
    #[cfg(test)]
    pub fn rehearse(&mut self, levels: Vec<f32>, elapsed: Duration) {
        self.rehearsal = Some((levels, elapsed));
    }
}
