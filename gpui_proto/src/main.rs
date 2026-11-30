//! Minimal window exercising gpui-component Input, Textarea, Switch, and Tooltip.
//! Compare with Celer's hand-rolled `text_input` on gpui 0.2.2.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::base::StyledExt;
use gpui_kit::*;

struct ProtoApp {
    line: Entity<InputState>,
    area: Entity<TextareaState>,
    airplane: bool,
}

impl ProtoApp {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let line = cx.new(|cx| InputState::new(window, cx).placeholder("Single-line search…"));
        let area = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Multi-line message composer…")
                .default_value("Hello from gpui-component")
        });
        Self {
            line,
            area,
            airplane: false,
        }
    }
}

impl Render for ProtoApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .gap_4()
            .p_4()
            .size_full()
            .bg(cx.theme().background)
            .child(Label::new("GPUI Component prototype").text_xl())
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(Input::new(&self.line).w(px(320.)))
                    .child(
                        Button::new("send")
                            .primary()
                            .label("Send")
                            .tooltip("Send message")
                            .on_click(|_, window, _| {
                                window.activate_window();
                            }),
                    ),
            )
            .child(Textarea::new(&self.area).h(px(120.)).w_full())
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Switch::new("airplane")
                            .label("Airplane mode")
                            .checked(self.airplane)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.airplane = *checked;
                                cx.notify();
                            })),
                    ),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| ProtoApp::new(window, cx))
            })
            .expect("open window");
        });
}