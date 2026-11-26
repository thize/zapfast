//! What takes the composer's place while a voice message is recorded: a button
//! to throw the take away, a red dot with the time, the loudness heard so far
//! as bars, and the send button. It is an entity shown through `cached`, so its
//! twenty redraws a second never touch the conversation above it.

use gpui::{
    Context, CursorStyle, Entity, EventEmitter, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, hsla, px,
};

use crate::state::Recording;
use crate::ui::{icon, palette};

/// The height of the bar: the composer's.
pub const HEIGHT: f32 = 61.0;
/// How many bars of loudness are drawn, the newest on the right.
const BARS: usize = 48;
const BAR_WIDTH: f32 = 3.0;
const BAR_GAP: f32 = 2.0;
const BAR_MAX: f32 = 30.0;
const BAR_MIN: f32 = 3.0;

/// What the bar asks of the pane around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingBarEvent {
    /// Throw the take away.
    Cancel,
    /// Send what was recorded.
    Send,
}

impl EventEmitter<RecordingBarEvent> for RecordingBar {}

pub struct RecordingBar {
    recording: Entity<Recording>,
    _subscription: Subscription,
}

/// `seconds` as a take's clock: `0:07`.
pub fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The last `BARS` levels as heights, silence short and speech tall; fewer
/// levels than bars leave the left of the strip empty.
pub fn heights(levels: &[f32]) -> Vec<f32> {
    let from = levels.len().saturating_sub(BARS);
    levels[from..]
        .iter()
        .map(|level| BAR_MIN + (BAR_MAX - BAR_MIN) * (level * 3.0).clamp(0.0, 1.0))
        .collect()
}

impl RecordingBar {
    pub fn new(recording: Entity<Recording>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&recording, |_, _, cx| cx.notify());
        Self {
            recording,
            _subscription: subscription,
        }
    }
}

impl Render for RecordingBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let (levels, elapsed, listening) = {
            let recording = self.recording.read(cx);
            (
                recording.levels(),
                recording.elapsed(),
                recording.listening(),
            )
        };
        let button = |id: &'static str, label: &'static str, path: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded_full()
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(p.surface_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(path, 24., p.secondary))
        };
        let red = hsla(0., 0.75, 0.55, 1.);
        div()
            .id("recording")
            .role(Role::Group)
            .aria_label(if listening {
                format!("Gravando mensagem de voz, {}", clock(elapsed.as_secs()))
            } else {
                "Preparando o microfone".to_owned()
            })
            .w_full()
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .bg(p.panel)
            .border_t_1()
            .border_color(p.outline)
            .child(
                button("recording-cancel", "Descartar a gravação", "icons/x.svg")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RecordingBarEvent::Cancel))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .w(px(64.))
                    .child(div().size(px(10.)).rounded_full().bg(if listening {
                        red
                    } else {
                        p.secondary
                    }))
                    .child(
                        div()
                            .text_size(px(15.))
                            .text_color(p.text)
                            .child(SharedString::from(clock(elapsed.as_secs()))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(BAR_MAX))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(BAR_GAP))
                    .overflow_hidden()
                    .children(heights(&levels).into_iter().map(|height| {
                        div()
                            .w(px(BAR_WIDTH))
                            .h(px(height))
                            .flex_none()
                            .rounded_full()
                            .bg(p.secondary)
                    })),
            )
            .child(
                button(
                    "recording-send",
                    "Enviar a mensagem de voz",
                    "icons/send.svg",
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(RecordingBarEvent::Send))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_reads_minutes_and_seconds() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(7), "0:07");
        assert_eq!(clock(75), "1:15");
    }

    #[test]
    fn the_newest_levels_are_drawn_and_loudness_sets_the_height() {
        assert!(heights(&[]).is_empty());
        let quiet_then_loud = heights(&[0.0, 1.0]);
        assert_eq!(quiet_then_loud, [BAR_MIN, BAR_MAX]);
        let many: Vec<f32> = (0..200).map(|i| i as f32 / 200.0).collect();
        let drawn = heights(&many);
        assert_eq!(drawn.len(), BARS);
        assert!(drawn.windows(2).all(|w| w[0] <= w[1]), "the newest last");
        assert!(heights(&[5.0])[0] <= BAR_MAX);
    }
}
