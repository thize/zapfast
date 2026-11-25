//! The screen of an account that is not linked yet: the pairing QR code with
//! the steps to scan it, or, by phone number, the pairing code to type on the
//! phone.

use crate::palette::Palette;
use crate::state::{StateEvent, UiState};
use crate::ui::{icon, palette};
use gpui::{
    AppContext as _, Bounds, Context, CursorStyle, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, canvas, div, fill, img, point, prelude::FluentBuilder, px, rgb, size,
};
use gpui_component::input::{Input, InputEvent, InputState};
use qrcode::{Color, EcLevel, QrCode};
use zapfast::backend::LinkStatus;
use zapfast::model::Action;

/// Quiet zone around the code, in modules (the QR standard asks for four).
const QUIET: usize = 4;
/// The code's side on screen, in points.
pub const QR_SIDE: f32 = 264.0;

/// The modules of the QR code for `payload`: its side and its dark squares,
/// row by row, `None` when the payload does not fit a code.
pub fn qr_modules(payload: &str) -> Option<(usize, Vec<bool>)> {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::L).ok()?;
    let width = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|color| color == Color::Dark)
        .collect();
    Some((width, dark))
}

/// The pairing code as it is typed on the phone: `ABCD-EFGH`.
pub fn group_code(code: &str) -> String {
    let code: String = code.chars().filter(|c| c.is_alphanumeric()).collect();
    match code.len() {
        8 => format!("{}-{}", &code[..4], &code[4..]),
        _ => code,
    }
}

/// Digits only, as the phone number is sent.
pub fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Qr,
    Phone,
}

pub struct LoginView {
    state: Entity<UiState>,
    mode: Mode,
    phone: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl LoginView {
    pub fn new(state: Entity<UiState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let phone = cx
            .new(|cx| InputState::new(window, cx).placeholder("Número com DDI e DDD, só dígitos"));
        let on_state = cx.subscribe(&state, |_, _, event: &StateEvent, cx| {
            if matches!(event, StateEvent::Link) {
                cx.notify();
            }
        });
        let on_phone =
            cx.subscribe_in(
                &phone,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } => this.request_code(cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            );
        Self {
            state,
            mode: Mode::Qr,
            phone,
            _subscriptions: vec![on_state, on_phone],
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        cx.notify();
    }

    pub fn phone_state(&self) -> &Entity<InputState> {
        &self.phone
    }

    /// Asks the backend for a pairing code for the number typed.
    pub fn request_code(&mut self, cx: &mut Context<Self>) {
        let phone = digits(self.phone.read(cx).value().as_ref());
        if phone.len() < 8 {
            return;
        }
        self.state.update(cx, |state, cx| {
            state.dispatch(Action::PairWithPhone(phone), cx)
        });
    }
}

fn qr_view(payload: &str, p: Palette) -> impl IntoElement {
    let modules = qr_modules(payload);
    div()
        .id("qr")
        .role(Role::Image)
        .aria_label("Código QR para conectar o ZapFast ao WhatsApp do celular")
        .flex_none()
        .size(px(QR_SIDE))
        .p(px(12.))
        .rounded(px(12.))
        // The code stays black on white in both themes: scanners need it.
        .bg(rgb(0xffffff))
        .border_1()
        .border_color(p.outline)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let Some((width, dark)) = &modules else {
                        return;
                    };
                    let total = (*width + 2 * QUIET) as f32;
                    let cell = (bounds.size.width.as_f32().min(bounds.size.height.as_f32())
                        / total)
                        .floor()
                        .max(1.0);
                    let extent = cell * total;
                    let origin = point(
                        bounds.origin.x + (bounds.size.width - px(extent)) / 2.,
                        bounds.origin.y + (bounds.size.height - px(extent)) / 2.,
                    );
                    for (index, is_dark) in dark.iter().enumerate() {
                        if !is_dark {
                            continue;
                        }
                        let (row, col) = (index / width, index % width);
                        let square = Bounds::new(
                            point(
                                origin.x + px((col + QUIET) as f32 * cell),
                                origin.y + px((row + QUIET) as f32 * cell),
                            ),
                            size(px(cell), px(cell)),
                        );
                        window.paint_quad(fill(square, rgb(0x000000)));
                    }
                },
            )
            .size_full(),
        )
}

fn step(number: usize, text: &'static str, p: Palette) -> impl IntoElement {
    div()
        .flex()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_full()
                .bg(p.surface)
                .text_size(px(13.))
                .text_color(p.secondary)
                .child(SharedString::from(number.to_string())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pt(px(2.))
                .text_size(px(16.))
                .line_height(px(22.))
                .text_color(p.text)
                .child(text),
        )
}

impl Render for LoginView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let link = self.state.read(cx).link.clone();
        let (qr, pair_code, failed) = match &link {
            LinkStatus::Unlinked { qr, pair_code, .. } => (qr.clone(), pair_code.clone(), None),
            LinkStatus::Failed(reason) => (None, None, Some(reason.clone())),
            _ => (None, None, None),
        };
        let phone_ready = digits(self.phone.read(cx).value().as_ref()).len() >= 8;
        let mode = self.mode;

        let right: gpui::AnyElement = match mode {
            Mode::Qr => match qr {
                Some(payload) => qr_view(&payload, p).into_any_element(),
                None => div()
                    .id("qr-waiting")
                    .role(Role::Status)
                    .aria_label("Preparando o código QR")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(QR_SIDE + 24.))
                    .rounded(px(12.))
                    .bg(p.surface)
                    .text_size(px(14.))
                    .text_color(p.secondary)
                    .child(match &failed {
                        Some(reason) => SharedString::from(format!("Falhou: {reason}")),
                        None => SharedString::from("Preparando o código QR…"),
                    })
                    .into_any_element(),
            },
            Mode::Phone => div()
                .id("phone-pairing")
                .flex()
                .flex_col()
                .flex_none()
                .w(px(QR_SIDE + 24.))
                .gap(px(14.))
                .child(
                    div()
                        .text_size(px(15.))
                        .text_color(p.text)
                        .child("Digite o número do celular com o código do país e o DDD."),
                )
                .child(
                    div()
                        .h(px(40.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(10.))
                        .bg(p.surface)
                        .text_color(p.text)
                        .text_size(px(15.))
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.phone).appearance(false).bordered(false)),
                        ),
                )
                .child(
                    div()
                        .id("request-code")
                        .role(Role::Button)
                        .aria_label("Gerar código de pareamento")
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(40.))
                        .rounded_full()
                        .bg(if phone_ready { p.accent } else { p.surface })
                        .text_color(if phone_ready { p.on_accent } else { p.secondary })
                        .text_size(px(15.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .when(phone_ready, |b| b.cursor(CursorStyle::PointingHand))
                        .on_click(cx.listener(|this, _, _, cx| this.request_code(cx)))
                        .child("Gerar código"),
                )
                .children(pair_code.map(|code| {
                    div()
                        .id("pair-code")
                        .role(Role::Status)
                        .aria_label(format!("Código de pareamento {}", group_code(&code)))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .py(px(14.))
                        .rounded(px(12.))
                        .bg(p.surface)
                        .child(
                            div()
                                .text_size(px(30.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(SharedString::from(group_code(&code))),
                        )
                        .child(
                            div()
                                .px(px(14.))
                                .text_size(px(13.))
                                .text_color(p.secondary)
                                .child("No celular: Dispositivos conectados, Conectar dispositivo, Conectar com número de telefone."),
                        )
                }))
                .into_any_element(),
        };

        let toggle_label = match mode {
            Mode::Qr => "Conectar com número de telefone",
            Mode::Phone => "Conectar com código QR",
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.window)
            .child(
                div()
                    .id("login-card")
                    .role(Role::Main)
                    .aria_label("Conectar o ZapFast")
                    .flex()
                    .gap(px(56.))
                    .px(px(56.))
                    .py(px(48.))
                    .rounded(px(16.))
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.outline)
                    .child(
                        div()
                            .w(px(380.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(18.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(img("logo.svg").size(px(36.)))
                                    .child(
                                        div()
                                            .text_size(px(20.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child("ZapFast"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("login-title")
                                    .role(Role::Heading)
                                    .aria_level(1)
                                    .text_size(px(28.))
                                    .line_height(px(34.))
                                    .text_color(p.text)
                                    .child("Conecte o ZapFast ao seu WhatsApp"),
                            )
                            .child(step(1, "Abra o WhatsApp no seu celular.", p))
                            .child(step(
                                2,
                                "Toque em Configurações e escolha Dispositivos conectados.",
                                p,
                            ))
                            .child(step(3, "Toque em Conectar dispositivo.", p))
                            .child(step(
                                4,
                                match mode {
                                    Mode::Qr => "Aponte a câmera do celular para o código ao lado.",
                                    Mode::Phone => {
                                        "Escolha conectar com número e digite o código ao lado."
                                    }
                                },
                                p,
                            ))
                            .child(
                                div()
                                    .id("toggle-mode")
                                    .role(Role::Button)
                                    .aria_label(toggle_label)
                                    .mt(px(6.))
                                    .text_size(px(15.))
                                    .text_color(p.link)
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = match this.mode {
                                            Mode::Qr => Mode::Phone,
                                            Mode::Phone => Mode::Qr,
                                        };
                                        this.set_mode(next, cx)
                                    }))
                                    .child(toggle_label),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .text_size(px(13.))
                                    .text_color(p.secondary)
                                    .child(icon("icons/lock.svg", 14., p.secondary))
                                    .child("Suas mensagens ficam cifradas neste computador."),
                            ),
                    )
                    .child(right),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_becomes_a_square_of_modules() {
        let (width, dark) = qr_modules(crate::demo::DEMO_QR).expect("fits a code");
        assert_eq!(dark.len(), width * width);
        // Version 1 is 21 modules wide, every version adds 4.
        assert_eq!((width - 17) % 4, 0);
        // The three finder patterns: dark corners.
        assert!(dark[0] && dark[width - 1] && dark[width * (width - 1)]);
        assert!(dark.iter().filter(|d| **d).count() > width * 2);
        assert_eq!(
            qr_modules(crate::demo::DEMO_QR),
            qr_modules(crate::demo::DEMO_QR)
        );
    }

    #[test]
    fn a_payload_too_big_for_any_code_draws_nothing() {
        assert!(qr_modules(&"x".repeat(8000)).is_none());
    }

    #[test]
    fn the_pairing_code_is_grouped_like_the_phone_shows_it() {
        assert_eq!(group_code("ZAPF7K2Q"), "ZAPF-7K2Q");
        assert_eq!(group_code("ZAPF-7K2Q"), "ZAPF-7K2Q");
        assert_eq!(group_code("123"), "123");
        assert_eq!(digits("+55 (11) 91111-0001"), "5511911110001");
    }

    use crate::demo::{self, DemoBackend, Start};
    use crate::run::DemoHandle;
    use gpui::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;
    use zapfast::i18n::Locale;

    #[gpui::test]
    fn the_phone_number_asks_for_a_pairing_code(cx: &mut TestAppContext) {
        cx.update(|cx| crate::run::init(Some(true), cx));
        let state = cx.new(|_| UiState::new(Locale::PortugueseBrazil));
        let backend = cx.update(|cx| DemoBackend::start(&state, Start::Login, cx));
        cx.update(|cx| cx.set_global(DemoHandle(backend)));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(&state, move |_, event: &StateEvent, _| {
                if let StateEvent::Action(action) = event {
                    sink.borrow_mut().push(action.clone());
                }
            })
        });
        std::mem::forget(subscription);
        assert!(!state.read_with(cx, |s, _| s.is_linked()));
        let (login, cx) = cx.add_window_view({
            let state = state.clone();
            move |window, cx| LoginView::new(state, window, cx)
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // The QR is the default; the demo's payload is in the state.
        assert_eq!(login.read_with(cx, |l, _| l.mode()), Mode::Qr);
        assert!(matches!(
            state.read_with(cx, |s, _| s.link.clone()),
            LinkStatus::Unlinked { qr: Some(ref qr), .. } if qr == demo::DEMO_QR
        ));

        login.update(cx, |login, cx| login.set_mode(Mode::Phone, cx));
        // Too short a number asks for nothing.
        let phone = login.read_with(cx, |l, _| l.phone_state().clone());
        phone.update_in(cx, |state, window, cx| {
            state.set_value("+55 11", window, cx)
        });
        login.update(cx, |login, cx| login.request_code(cx));
        assert!(seen.borrow().is_empty());
        phone.update_in(cx, |state, window, cx| {
            state.set_value("+55 (11) 91111-0001", window, cx)
        });
        login.update(cx, |login, cx| login.request_code(cx));
        assert_eq!(
            *seen.borrow(),
            vec![Action::PairWithPhone("5511911110001".to_owned())]
        );
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
}
