//! Settings and models are laid out in nested cards. Track the actual control
//! instead of estimating positions from tabs, plugins or wrapped hints.
use super::*;
use gpui_liquid_glass::components::focus_ring;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy)]
struct Request {
    target: &'static str,
    measured: Option<Measurement>,
}

#[derive(Clone, Copy)]
struct Measurement {
    viewport: Size<Pixels>,
    maximum: Pixels,
    top: Pixels,
    height: Pixels,
}

#[derive(Clone, Default)]
pub(super) struct Locator(Rc<Cell<Option<Request>>>);

impl Locator {
    fn request(&self, target: &'static str) {
        self.0.set(Some(Request {
            target,
            measured: None,
        }));
    }

    fn requested(&self, target: &str) -> bool {
        self.0.get().is_some_and(|request| request.target == target)
    }

    fn reveal(
        &self,
        id: &str,
        viewport: Bounds<Pixels>,
        row: Bounds<Pixels>,
        current: Pixels,
        maximum: Pixels,
    ) -> Option<Pixels> {
        let mut request = self.0.get()?;
        if request.target != id || viewport.size.height <= px(0.) || row.size.height <= px(0.) {
            return None;
        }
        // Model refreshes and plugin changes can reorder controls without
        // resizing the window. Compare positions in content coordinates so
        // scrolling by hand (including GPUI's pixel snapping) stays manual.
        let top = row.top() - viewport.top() - current;
        if request.measured.is_some_and(|last| {
            last.viewport == viewport.size
                && last.maximum == maximum
                && last.height == row.size.height
                && (last.top - top).abs() <= px(1.)
        }) {
            return None;
        }
        request.measured = Some(Measurement {
            viewport: viewport.size,
            maximum,
            top,
            height: row.size.height,
        });
        self.0.set(Some(request));
        if row.top() >= viewport.top() && row.bottom() <= viewport.bottom() {
            return None;
        }
        let inset = ((viewport.size.height - row.size.height) * 0.5).max(px(0.));
        let y = (inset - top).clamp(-maximum, px(0.));
        (y != current).then_some(y)
    }
}

impl Studio {
    pub(crate) fn guided_model_task(&self) -> Option<(tasks::Task, &'static str)> {
        let id = self.coach_target()?;
        let task = if let Some(Goal::Action(task)) = &self.coach.goal {
            *task
        } else if let Some(Stage::Workshop(route, index)) = self.coach.active_stage() {
            route.steps()[index].action(self)
        } else {
            return None;
        };
        Some((task, id))
    }

    pub(crate) fn locate_model(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Models
            && let Some((task, target)) = self.guided_model_task()
        {
            self.expose_model(task);
            self.coach.setting.request(target);
            w.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn refresh_model_target(&mut self) {
        // An inventory update can remove a missing model from “本机已有”.
        // Keep only an explicit location request active across this update.
        if self.page == Page::Models
            && let Some((task, target)) = self.guided_model_task()
            && self.coach.setting.requested(target)
        {
            self.expose_model(task);
            self.coach.setting.request(target);
        }
    }

    pub(crate) fn locate_setting(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Settings
            && let Some(target) = self.coach_target()
        {
            self.coach.setting.request(target);
            w.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn setting_control(
        &self,
        id: &'static str,
        control: impl IntoElement,
        p: Palette,
    ) -> Div {
        let container = self.orb_mark(
            col().relative().flex_shrink_0().child(control),
            Subject::Control(id.into()),
        );
        if self.coach_target() != Some(id) {
            return container;
        }
        let scroll = self.scroll.clone();
        let locator = self.coach.setting.clone();
        let models = self.page == Page::Models;
        let rim = px(4.);
        container
            .rounded(p.radius(8., 17.))
            .m(-rim)
            .p(rim)
            .bg(tint(teal(p), 16))
            .shadow(focus_ring(teal(p)))
            .on_children_prepainted(move |bounds, w, cx| {
                let Some(&row) = bounds.first() else { return };
                #[cfg(feature = "capture")]
                {
                    let page = if models { "model" } else { "setting" };
                    gpui_liquid_glass::capture::record(&format!("coach-{page}-{id}"), &[row], cx);
                }
                if models && id == "reload-models" {
                    // The refresh button belongs to the fixed page toolbar.
                    return;
                }
                let offset = scroll.offset();
                let viewport = scroll.bounds();
                let maximum = scroll.max_offset().y;
                if let Some(y) = locator.reveal(id, viewport, row.dilate(rim), offset.y, maximum) {
                    let scroll = scroll.clone();
                    let locator = locator.clone();
                    w.defer(cx, move |w, _| {
                        if locator.requested(id)
                            && scroll.bounds() == viewport
                            && scroll.max_offset().y == maximum
                            && scroll.offset() == offset
                        {
                            scroll.set_offset(point(offset.x, y));
                            w.refresh();
                        }
                    });
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Locator, Pixels, point, px, size};

    fn rect(top: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(12.), px(top)), size(px(560.), px(height)))
    }

    #[test]
    fn settings_scroll_once_then_follow_compact_reflow_and_explicit_requests() {
        let locator = Locator::default();
        locator.request("themes");
        let reveal = |id, height| {
            locator.reveal(
                id,
                rect(110., height),
                rect(-655., 35.),
                px(-800.),
                px(1200.),
            )
        };
        assert_eq!(reveal("motion", 440.), None);
        assert_eq!(reveal("themes", 0.), None);
        assert_eq!(reveal("themes", 440.), Some(px(0.)));
        assert_eq!(reveal("themes", 440.), None);
        assert_eq!(reveal("themes", 210.), Some(px(0.)));
        locator.request("themes");
        assert_eq!(reveal("themes", 210.), Some(px(0.)));
    }

    #[test]
    fn visible_settings_stay_put_and_deep_actions_respect_scroll_limits() {
        let locator = Locator::default();
        let reveal = |top| {
            locator.reveal(
                "folder",
                rect(120., 240.),
                rect(top, 40.),
                px(-100.),
                px(500.),
            )
        };
        assert_eq!(reveal(690.), None);
        locator.request("folder");
        assert_eq!(reveal(150.), None);
        locator.request("folder");
        assert_eq!(reveal(480.), Some(px(-360.)));
        locator.request("folder");
        assert_eq!(reveal(870.), Some(px(-500.)));
    }

    #[test]
    fn model_refresh_remeasures_a_moved_row_without_fighting_the_scroll_wheel() {
        let locator = Locator::default();
        locator.request("model-info");
        let reveal = |top, offset, maximum| {
            locator.reveal(
                "model-info",
                rect(120., 240.),
                rect(top, 40.),
                px(offset),
                px(maximum),
            )
        };
        assert_eq!(reveal(220., 0., 550.), None);
        // The same row was scrolled off the screen at fractional scaling.
        assert_eq!(reveal(-80., -300.25, 550.), None);
        // The model moved after the inventory was refreshed, then more
        // content became scrollable without any change in the viewport.
        assert_eq!(reveal(520., -300., 550.), Some(px(-550.)));
        assert_eq!(reveal(270., -550., 550.), None);
        assert_eq!(reveal(520., -300., 900.), Some(px(-600.)));
    }
}
