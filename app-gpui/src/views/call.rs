//! The call on screen, in WhatsApp's layout: a call to us is a card over the
//! top corner of the window (the picture, who calls, Decline and Answer);
//! every other call (placing, ringing at the other end, up, or saying how it
//! ended) is a dark screen over the whole window with the other side's
//! picture and name, the status or the running time, and the round controls
//! below. A video call fills the screen with the peer's picture and keeps our
//! own preview in its corner; a group call shows its people as tiles.
//!
//! The view draws what [`Calls`] holds and acts through [`Store`] intents. The
//! only timer is one second long and runs while a call is up, to move its
//! clock; a window with no call has none.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, CursorStyle, Entity, Hsla, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, Subscription, Task, Window, div, img, px, rgb,
};
use zapfast::calls::{CallOutcome, CallPhase, CallUpdate, Participant};
use zapfast::model::CallDirection;

use crate::state::{CallPictures, Calls, ChatList, Store};
use crate::ui::{avatar_picture, icon, palette};
use crate::views::avatar::Avatars;

/// The dark the call screen is drawn on in both themes, as WhatsApp's is.
const SCREEN: u32 = 0x0b141a;
const GREEN: u32 = 0x25d366;
const RED: u32 = 0xf15c6d;

/// The running time: `02:05`, and `1:02:05` past an hour.
pub fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// How a finished call is said on its screen.
pub fn outcome_text(outcome: Option<CallOutcome>) -> &'static str {
    match outcome {
        Some(CallOutcome::Answered) | None => "Chamada encerrada",
        Some(CallOutcome::AnsweredElsewhere) => "Atendida em outro aparelho",
        Some(CallOutcome::Missed) => "Chamada perdida",
        Some(CallOutcome::Declined) => "Chamada recusada",
        Some(CallOutcome::DeclinedElsewhere) => "Recusada em outro aparelho",
        Some(CallOutcome::Busy) => "Ocupado",
        Some(CallOutcome::Failed) => "Não foi possível ligar",
        Some(CallOutcome::NoAnswer) => "Sem resposta",
        Some(CallOutcome::ConnectionLost) => "Conexão perdida",
    }
}

/// The line under the name: where the call is, or how long it has been up.
pub fn status_text(call: &CallUpdate, elapsed: Option<u64>) -> String {
    match call.phase {
        CallPhase::Placing | CallPhase::Connecting | CallPhase::Accepted => "Conectando…".into(),
        CallPhase::Dialing => "Chamando…".into(),
        CallPhase::Ringing => "Tocando…".into(),
        CallPhase::Incoming => incoming_text(call.video, None),
        CallPhase::Active => clock(elapsed.unwrap_or(0)),
        CallPhase::Ended | CallPhase::Failed => outcome_text(call.outcome).into(),
    }
}

/// What a call that rings says: voice or video, and for a group who rang.
pub fn incoming_text(video: bool, caller: Option<&str>) -> String {
    let kind = if video { "vídeo" } else { "voz" };
    match caller {
        Some(caller) => format!("{caller} está ligando · chamada de {kind}"),
        None => format!("Chamada de {kind} recebida"),
    }
}

pub struct CallScreen {
    store: Entity<Store>,
    calls: Entity<Calls>,
    pictures: Entity<CallPictures>,
    chats: Entity<ChatList>,
    avatars: Entity<Avatars>,
    /// Moves the clock once a second while a call is up.
    clock: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl CallScreen {
    pub fn new(store: Entity<Store>, avatars: Entity<Avatars>, cx: &mut Context<Self>) -> Self {
        let (calls, pictures, chats) = {
            let state = store.read(cx);
            (
                state.calls.clone(),
                state.call_pictures.clone(),
                state.chats.clone(),
            )
        };
        let subscriptions = vec![
            cx.observe(&calls, |this, _, cx| {
                this.sync_clock(cx);
                cx.notify();
            }),
            cx.observe(&pictures, |_, _, cx| cx.notify()),
            cx.observe(&chats, |_, _, cx| cx.notify()),
            cx.observe(&avatars, |_, _, cx| cx.notify()),
        ];
        Self {
            store,
            calls,
            pictures,
            chats,
            avatars,
            clock: None,
            _subscriptions: subscriptions,
        }
    }

    /// Runs the one-second timer while a call is up, and only then.
    fn sync_clock(&mut self, cx: &mut Context<Self>) {
        let running = self
            .calls
            .read(cx)
            .call()
            .is_some_and(|call| call.phase == CallPhase::Active);
        if !running {
            self.clock = None;
        } else if self.clock.is_none() {
            self.clock = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    /// Whether the clock's timer runs (tests: an idle window has none).
    pub fn clock_running(&self) -> bool {
        self.clock.is_some()
    }

    fn name_of(&self, call: &CallUpdate, cx: &App) -> String {
        if call.group.as_ref().is_some_and(|group| group.link) {
            return "Link de chamada".to_owned();
        }
        self.store.read(cx).person_name(&call.chat, cx)
    }

    fn picture_of(
        &self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let path = self.chats.read(cx).avatar(id).cloned().flatten()?;
        self.avatars
            .update(cx, |avatars, cx| avatars.get(&path, cx))
    }

    fn round_button(
        id: &'static str,
        label: &'static str,
        glyph: &'static str,
        background: Hsla,
        color: Hsla,
        size: f32,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded_full()
            .bg(background)
            .cursor(CursorStyle::PointingHand)
            .child(icon(glyph, size * 0.42, color))
    }

    /// The card of a call that rings.
    fn card(&mut self, call: &CallUpdate, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let name = self.name_of(call, cx);
        let caller = call
            .group
            .as_ref()
            .and_then(|group| group.caller.clone())
            .map(|id| self.store.read(cx).person_name(&id, cx));
        let text = incoming_text(call.video, caller.as_deref());
        let picture = self.picture_of(&call.chat, cx);
        let answering = self.calls.read(cx).being_answered();
        let answer_icon = if call.video {
            "icons/video.svg"
        } else {
            "icons/phone.svg"
        };
        let pill = |id: &'static str, label: &'static str, glyph: &'static str, color: u32| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .h(px(40.))
                .rounded_full()
                .bg(Hsla::from(rgb(color)))
                .text_color(gpui::white())
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor(CursorStyle::PointingHand)
                .child(icon(glyph, 18., gpui::white()))
                .child(label)
        };
        div()
            .id("call-card")
            .role(Role::Dialog)
            .aria_label(format!("Chamada recebida de {name}"))
            .absolute()
            .top(px(16.))
            .right(px(16.))
            .w(px(340.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(16.))
            .rounded(px(14.))
            .bg(p.panel)
            .border_1()
            .border_color(p.outline)
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(avatar_picture(&name, picture, 52., p.dark))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(17.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(SharedString::from(name)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(p.secondary)
                                    .child(SharedString::from(text)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        pill("call-decline", "Recusar", "icons/phone-off.svg", RED).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.store.update(cx, |store, cx| store.decline_call(cx))
                            }),
                        ),
                    )
                    .child(if answering {
                        div()
                            .id("call-answering")
                            .role(Role::Status)
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(40.))
                            .text_size(px(14.))
                            .text_color(p.secondary)
                            .child("Atendendo…")
                            .into_any_element()
                    } else {
                        pill("call-answer", "Atender", answer_icon, GREEN)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.store.update(cx, |store, cx| store.answer_call(cx))
                            }))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    /// One person of a group call, as a tile.
    fn tile(
        &mut self,
        id: &str,
        name: String,
        joined: bool,
        video: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let picture = self.picture_of(id, cx);
        let frame = if video {
            self.pictures.read(cx).member(id).cloned()
        } else {
            None
        };
        let body = match frame {
            Some(frame) => img(frame)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => avatar_picture(&name, picture, 56., true),
        };
        div()
            .id(SharedString::from(format!("tile-{id}")))
            .role(Role::ListItem)
            .aria_label(name.clone())
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .w(px(168.))
            .h(px(126.))
            .rounded(px(12.))
            .bg(Hsla::from(rgb(0x1f2c34)))
            .opacity(if joined { 1.0 } else { 0.5 })
            .child(body)
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .bottom(px(6.))
                    .max_w(px(150.))
                    .truncate()
                    .text_size(px(12.))
                    .text_color(if p.dark { p.text } else { gpui::white() })
                    .child(SharedString::from(name)),
            )
            .into_any_element()
    }

    /// The dark screen of every other call.
    fn surface(&mut self, call: &CallUpdate, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let name = self.name_of(call, cx);
        let elapsed = call.started.map(|since| since.elapsed().as_secs());
        let status = status_text(call, elapsed);
        let remote = if call.remote_video {
            self.pictures.read(cx).remote().cloned()
        } else {
            None
        };
        let local = if call.camera_on {
            self.pictures.read(cx).local().cloned()
        } else {
            None
        };
        let white = gpui::white();
        let veil = Hsla::from(rgb(0xffffff)).opacity(0.14);
        let group = call.group.clone();
        let connected = call.phase.is_connected();
        let live = call.phase.is_live();

        // The middle: the peer's picture, or their photo and name, or the
        // group's tiles.
        let middle: AnyElement = if let Some(frame) = remote.clone() {
            div()
                .absolute()
                .inset_0()
                .child(img(frame).size_full().object_fit(ObjectFit::Cover))
                .into_any_element()
        } else if let Some(group) = group.as_ref().filter(|group| !group.link) {
            let mut tiles = Vec::new();
            let me = self
                .store
                .read(cx)
                .session
                .read(cx)
                .me
                .as_ref()
                .map(|me| me.id.clone());
            if let Some(me) = me {
                tiles.push(self.tile(&me, "Você".to_owned(), true, false, cx));
            }
            for Participant { id, joined, video } in group.participants.clone() {
                let name = self.store.read(cx).person_name(&id, cx);
                tiles.push(self.tile(&id, name, joined, video, cx));
            }
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_center()
                .content_center()
                .gap(px(12.))
                .px(px(40.))
                .pt(px(110.))
                .pb(px(130.))
                .children(tiles)
                .into_any_element()
        } else {
            let picture = self.picture_of(&call.chat, cx);
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(avatar_picture(&name, picture, 140., true))
                .into_any_element()
        };

        let header = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .pt(px(28.))
            .pb(px(16.))
            .child(
                div()
                    .id("call-name")
                    .role(Role::Heading)
                    .max_w(px(640.))
                    .truncate()
                    .text_size(px(26.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(white)
                    .child(SharedString::from(name.clone())),
            )
            .child(
                div()
                    .id("call-status")
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .text_size(px(16.))
                    .text_color(Hsla::from(rgb(0xd1d7db)))
                    .child(SharedString::from(status.clone())),
            )
            .children(call.peer_audio.map(|_| {
                div()
                    .text_size(px(13.))
                    .text_color(Hsla::from(rgb(0xf5c26b)))
                    .child("Sem áudio do outro lado")
            }));

        let preview = local.map(|frame| {
            div()
                .absolute()
                .right(px(24.))
                .bottom(px(120.))
                .w(px(180.))
                .h(px(135.))
                .rounded(px(12.))
                .overflow_hidden()
                .border_1()
                .border_color(veil)
                .child(img(frame).size_full().object_fit(ObjectFit::Cover))
        });

        let mut controls = div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(20.))
            .pb(px(36.))
            .pt(px(16.));
        if connected {
            let muted = call.muted;
            controls = controls.child(
                Self::round_button(
                    "call-mute",
                    if muted {
                        "Ativar o microfone"
                    } else {
                        "Silenciar"
                    },
                    if muted {
                        "icons/mic-off.svg"
                    } else {
                        "icons/mic.svg"
                    },
                    if muted { white } else { veil },
                    if muted {
                        Hsla::from(rgb(SCREEN))
                    } else {
                        white
                    },
                    56.,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store
                        .update(cx, |store, _| store.set_call_muted(!muted));
                })),
            );
            if call.video {
                let on = call.camera_on;
                controls = controls.child(
                    Self::round_button(
                        "call-camera",
                        if on {
                            "Desligar a câmera"
                        } else {
                            "Ligar a câmera"
                        },
                        if on {
                            "icons/video.svg"
                        } else {
                            "icons/video-off.svg"
                        },
                        if on { veil } else { white },
                        if on { white } else { Hsla::from(rgb(SCREEN)) },
                        56.,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |store, _| store.set_call_camera(!on));
                    })),
                );
            }
        }
        if live {
            controls = controls.child(
                Self::round_button(
                    "call-hangup",
                    if call.direction == CallDirection::Outgoing && !connected {
                        "Cancelar a chamada"
                    } else {
                        "Encerrar a chamada"
                    },
                    "icons/phone-off.svg",
                    Hsla::from(rgb(RED)),
                    white,
                    56.,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.store.update(cx, |store, cx| store.hang_up(cx));
                })),
            );
        }

        let _ = p;
        div()
            .id("call-screen")
            .role(Role::Dialog)
            .aria_label(format!("Chamada com {name}: {status}"))
            .absolute()
            .inset_0()
            .bg(Hsla::from(rgb(SCREEN)))
            .occlude()
            .child(middle)
            .child(header)
            .children(preview)
            .child(controls)
            .into_any_element()
    }
}

impl Render for CallScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The pictures a frame replaced: GPUI keeps a texture for each until
        // it is told to let go.
        for image in self
            .pictures
            .update(cx, |pictures, _| pictures.take_retired())
        {
            window.drop_image(image).ok();
        }
        let Some(call) = self.calls.read(cx).call().cloned() else {
            return div().into_any_element();
        };
        if call.phase == CallPhase::Incoming {
            self.card(&call, cx)
        } else {
            self.surface(&call, cx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(phase: CallPhase) -> CallUpdate {
        let mut call = CallUpdate::placing(1, "5511900000001@s.whatsapp.net".into(), false);
        call.phase = phase;
        call
    }

    #[test]
    fn the_clock_reads_minutes_and_seconds_and_hours_past_the_first() {
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(5), "00:05");
        assert_eq!(clock(125), "02:05");
        assert_eq!(clock(3600 + 125), "1:02:05");
    }

    #[test]
    fn every_phase_says_where_the_call_is() {
        assert_eq!(status_text(&call(CallPhase::Placing), None), "Conectando…");
        assert_eq!(status_text(&call(CallPhase::Dialing), None), "Chamando…");
        assert_eq!(status_text(&call(CallPhase::Ringing), None), "Tocando…");
        assert_eq!(status_text(&call(CallPhase::Active), Some(65)), "01:05");
        let mut ended = call(CallPhase::Ended);
        ended.outcome = Some(CallOutcome::Declined);
        assert_eq!(status_text(&ended, None), "Chamada recusada");
        ended.phase = CallPhase::Failed;
        ended.outcome = Some(CallOutcome::Failed);
        assert_eq!(status_text(&ended, None), "Não foi possível ligar");
    }

    #[test]
    fn a_call_that_rings_says_voice_or_video_and_who_rang_a_group() {
        assert_eq!(incoming_text(false, None), "Chamada de voz recebida");
        assert_eq!(incoming_text(true, None), "Chamada de vídeo recebida");
        assert_eq!(
            incoming_text(true, Some("Ana")),
            "Ana está ligando · chamada de vídeo"
        );
    }

    #[test]
    fn every_outcome_has_its_own_words() {
        use CallOutcome::*;
        let all = [
            Answered,
            AnsweredElsewhere,
            Missed,
            Declined,
            DeclinedElsewhere,
            Busy,
            Failed,
            NoAnswer,
            ConnectionLost,
        ];
        let texts: std::collections::HashSet<_> =
            all.into_iter().map(|o| outcome_text(Some(o))).collect();
        assert_eq!(texts.len(), all.len());
    }
}
