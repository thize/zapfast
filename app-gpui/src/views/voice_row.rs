//! The play control of a voice message or an audio file inside its bubble: a
//! round button, the waveform filling as it plays, the time and the speed
//! chip. It is an entity shown through `cached`, so its ten redraws a second
//! while a clip plays never touch the message list around it.
//!
//! A click on a file that is not there asks for it and plays it once it
//! arrives. Voice messages sent to us are reported as played the first time.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Bounds, Context, CursorStyle, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, canvas, div, hsla, px,
};
use zapfast::audio::{State, speed_label};
use zapfast::model::{ChatId, Content, MediaState};

use crate::state::{Conversation, Store, Voice};
use crate::ui::{icon, palette};

/// The size of the control inside the bubble.
pub const SIZE: (f32, f32) = (268.0, 44.0);
/// How many bars the waveform is drawn with.
const BARS: usize = 36;
const BAR_WIDTH: f32 = 3.0;
const BAR_GAP: f32 = 2.0;
const BAR_MAX: f32 = 26.0;
const BAR_MIN: f32 = 3.0;

pub struct VoiceRow {
    store: Entity<Store>,
    conversation: Entity<Conversation>,
    voice: Entity<Voice>,
    chat: ChatId,
    id: String,
    /// A click asked for a file that is not there: it plays when it comes.
    play_when_here: bool,
    /// Where the waveform was painted, to turn a click into a place in the clip.
    bars_at: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

/// Where a click at `x` falls along a strip that starts at `left` and is
/// `width` wide, from 0 to 1 (a click beside the strip lands on its end).
pub fn fraction_at(x: f32, left: f32, width: f32) -> f32 {
    if width <= 0.0 {
        return 0.0;
    }
    ((x - left) / width).clamp(0.0, 1.0)
}

/// `seconds` as the phone writes a clip's length: `0:37`.
pub fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The bars to draw out of the clip's own waveform (0 to 100 per bar, of any
/// length), or flat ones when it has none.
pub fn bars_for(waveform: &[u8]) -> Vec<f32> {
    (0..BARS)
        .map(|index| {
            let level = if waveform.is_empty() {
                18.0
            } else {
                f32::from(waveform[index * waveform.len() / BARS].min(100))
            };
            BAR_MIN + (BAR_MAX - BAR_MIN) * level / 100.0
        })
        .collect()
}

impl VoiceRow {
    pub fn new(
        store: Entity<Store>,
        conversation: Entity<Conversation>,
        voice: Entity<Voice>,
        id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let chat = conversation.read(cx).chat.clone();
        let on_voice = cx.observe(&voice, |_, _, cx| cx.notify());
        let on_conversation = cx.observe(&conversation, |this, _, cx| {
            this.play_if_it_arrived(cx);
            cx.notify();
        });
        Self {
            store,
            conversation,
            voice,
            chat,
            id,
            play_when_here: false,
            bars_at: Rc::new(Cell::new(Bounds::default())),
            _subscriptions: vec![on_voice, on_conversation],
        }
    }

    /// The file of the message, once downloaded.
    fn path(&self, cx: &gpui::App) -> Option<std::path::PathBuf> {
        self.conversation
            .read(cx)
            .message(&self.id)?
            .content
            .media()?
            .path
            .clone()
    }

    fn play_if_it_arrived(&mut self, cx: &mut Context<Self>) {
        if !self.play_when_here {
            return;
        }
        if let Some(path) = self.path(cx) {
            self.play_when_here = false;
            self.play(&path, cx);
        } else if matches!(
            self.state_of_file(cx),
            Some(MediaState::Failed(_) | MediaState::Idle)
        ) {
            // The download ended without a file: nothing to wait for.
            self.play_when_here = false;
        }
    }

    fn state_of_file(&self, cx: &gpui::App) -> Option<MediaState> {
        Some(
            self.conversation
                .read(cx)
                .message(&self.id)?
                .content
                .media()?
                .state
                .clone(),
        )
    }

    fn play(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.voice
            .update(cx, |voice, cx| voice.toggle(&id, path, cx));
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.mark_played(&chat, &id, cx));
    }

    /// The button: plays or pauses, or asks for the file first.
    pub fn click(&mut self, cx: &mut Context<Self>) {
        match self.path(cx) {
            Some(path) => self.play(&path, cx),
            None => {
                if !matches!(self.state_of_file(cx), Some(MediaState::Downloading)) {
                    let (chat, id) = (self.chat.clone(), self.id.clone());
                    self.store
                        .update(cx, |store, cx| store.download(&chat, &id, true, cx));
                }
                self.play_when_here = true;
            }
        }
        cx.notify();
    }

    /// Plays the clip from `fraction` of its length (a click on the waveform).
    /// Without the file there is no place to go to: it is asked for, as the
    /// button does.
    pub fn seek_to(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(path) = self.path(cx) else {
            return self.click(cx);
        };
        let id = self.id.clone();
        self.voice
            .update(cx, |voice, cx| voice.seek(&id, &path, fraction, cx));
        let chat = self.chat.clone();
        self.store
            .update(cx, |store, cx| store.mark_played(&chat, &id, cx));
    }

    /// Where the waveform was painted (tests).
    #[cfg(test)]
    pub fn bars_bounds(&self) -> Bounds<Pixels> {
        self.bars_at.get()
    }

    /// Whether a click is waiting for the file (tests).
    pub fn waiting_for_file(&self) -> bool {
        self.play_when_here
    }
}

impl Render for VoiceRow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let Some(message) = self.conversation.read(cx).message(&self.id).cloned() else {
            return div().into_any_element();
        };
        let Content::Audio {
            media,
            seconds,
            waveform,
            ..
        } = &message.content
        else {
            return div().into_any_element();
        };
        let status = self.voice.read(cx).status(&self.id);
        let played = self.voice.read(cx).bars(&self.id);
        let speed = self.voice.read(cx).speed();
        let downloading = matches!(media.state, MediaState::Downloading) || self.play_when_here;
        let failed = matches!(media.state, MediaState::Failed(_));
        let total = if status.total > Duration::ZERO {
            status.total.as_secs()
        } else {
            u64::from(seconds.unwrap_or(0))
        };
        let active = matches!(status.state, State::Playing | State::Paused);
        let fraction = if status.total > Duration::ZERO {
            (status.position.as_secs_f32() / status.total.as_secs_f32()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bars = bars_for(if waveform.is_empty() {
            played.as_deref().unwrap_or(&[])
        } else {
            waveform
        });
        let filled = (fraction * BARS as f32).round() as usize;
        let (glyph, label) = match status.state {
            State::Playing => ("icons/pause.svg", "Pausar"),
            State::Loading => ("icons/clock.svg", "Carregando"),
            _ if failed => ("icons/rotate-ccw.svg", "Tentar de novo"),
            _ if downloading => ("icons/clock.svg", "Baixando"),
            _ => ("icons/play.svg", "Tocar"),
        };
        let time = if active {
            format!("{} / {}", clock(status.position.as_secs()), clock(total))
        } else {
            clock(total)
        };
        let accent = if message.from_me {
            p.on_accent
        } else {
            p.accent
        };
        div()
            .id("voice")
            .role(Role::Group)
            .aria_label(format!("Mensagem de voz, {}", clock(total)))
            .w(px(SIZE.0))
            .h(px(SIZE.1))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .id("voice-play")
                    .role(Role::Button)
                    .aria_label(label)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(40.))
                    .rounded_full()
                    .bg(hsla(0., 0., if p.dark { 1. } else { 0. }, 0.1))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| this.click(cx)))
                    .child(icon(glyph, 22., p.text)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .id("voice-bars")
                            .role(Role::Slider)
                            .aria_label("Posição do áudio")
                            .relative()
                            .h(px(BAR_MAX))
                            .flex()
                            .items_center()
                            .gap(px(BAR_GAP))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                let bounds = this.bars_at.get();
                                let fraction = fraction_at(
                                    f32::from(event.position().x),
                                    f32::from(bounds.left()),
                                    f32::from(bounds.size.width),
                                );
                                this.seek_to(fraction, cx);
                            }))
                            .children(bars.into_iter().enumerate().map(|(index, height)| {
                                div()
                                    .w(px(BAR_WIDTH))
                                    .h(px(height))
                                    .rounded_full()
                                    .bg(if index < filled { accent } else { p.secondary })
                            }))
                            .child({
                                let at = self.bars_at.clone();
                                canvas(|_, _, _| (), move |bounds, _, _, _| at.set(bounds))
                                    .absolute()
                                    .inset_0()
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.secondary)
                            .child(SharedString::from(time)),
                    ),
            )
            .children(active.then(|| {
                div()
                    .id("voice-speed")
                    .role(Role::Button)
                    .aria_label(format!("Velocidade {}", speed_label(speed)))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .h(px(24.))
                    .px(px(8.))
                    .rounded_full()
                    .bg(hsla(0., 0., if p.dark { 1. } else { 0. }, 0.1))
                    .text_size(px(11.5))
                    .text_color(p.text)
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.voice.update(cx, |voice, cx| {
                            voice.cycle_speed(cx);
                        })
                    }))
                    .child(SharedString::from(speed_label(speed)))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_along_the_waveform_is_a_place_in_the_clip() {
        assert_eq!(fraction_at(150., 100., 200.), 0.25);
        assert_eq!(fraction_at(100., 100., 200.), 0.0);
        assert_eq!(fraction_at(300., 100., 200.), 1.0);
        // Beside the strip it lands on the nearer end; a strip never painted
        // (no width) asks for the start.
        assert_eq!(fraction_at(10., 100., 200.), 0.0);
        assert_eq!(fraction_at(900., 100., 200.), 1.0);
        assert_eq!(fraction_at(150., 100., 0.), 0.0);
    }

    #[test]
    fn a_clip_length_reads_as_the_phone_writes_it() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(37), "0:37");
        assert_eq!(clock(60), "1:00");
        assert_eq!(clock(754), "12:34");
    }

    #[test]
    fn the_waveform_is_drawn_with_a_fixed_number_of_bars() {
        let flat = bars_for(&[]);
        assert_eq!(flat.len(), BARS);
        assert!(flat.iter().all(|h| (*h - flat[0]).abs() < f32::EPSILON));
        // 64 bars from the phone, ramping up: the drawn ones follow.
        let ramp: Vec<u8> = (0..64).map(|i| (i * 100 / 63) as u8).collect();
        let drawn = bars_for(&ramp);
        assert_eq!(drawn.len(), BARS);
        assert!(drawn.windows(2).all(|w| w[0] <= w[1]));
        assert!(drawn[0] >= BAR_MIN && drawn[BARS - 1] <= BAR_MAX);
        // A value over 100 does not draw taller than the box.
        assert!(bars_for(&[250; 8]).iter().all(|h| *h <= BAR_MAX));
    }
}
