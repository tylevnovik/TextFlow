//! The library lens samples the **current** scene, including moving graph tiles.
//! The translucent mark adds TextFlow's three waves and a coloured rim. Its
//! resolution is independent of the hit target and logical desktop scaling.
use super::{placement::ORB, *};
use gpui_liquid_glass::{motion::Slide, surfaces::elevated_lens};
use std::sync::{Arc, LazyLock, OnceLock};

static RASTER: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();

static MARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../assets/assistant-orb.svg").to_vec(),
    ))
});

#[derive(Default)]
pub(super) struct Optics {
    pressure: Slide,
    hover: Slide,
    pub hot: bool,
}

impl Optics {
    pub fn lens(&mut self, pressed: bool, p: Palette, w: &Window, cx: &App) -> Div {
        // The small built-in emblem must be present on the first painted frame.
        let raster = RASTER.get_or_init(|| MARK.to_image_data(cx.svg_renderer()).ok());
        let hover = self.hover.level(self.hot, w, cx);
        let pressure = self.pressure.pressure(pressed, w, cx);
        let lift = (1. + hover * 2. - pressure).max(0.);
        let side = ORB - 1. + hover * 2. - pressure * 3.;
        let at = px((ORB - side) / 2.);
        div()
            .absolute()
            .top(at)
            .left(at)
            .size(px(side))
            .rounded_full()
            .when(!p.glass, |d| d.shadow(p.floating_shadow(true)))
            .child(elevated_lens(p, 1., 0.08, 2.0 + lift))
            .when_some(raster.as_ref(), |d, image| {
                d.child(img(image.clone()).absolute().inset_0().size_full())
            })
            .when(raster.is_none(), |d| {
                d.flex().items_center().justify_center().child(icon(
                    Icon::WandSparkles,
                    24.,
                    teal(p),
                ))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        // Keep the glint inside the upper rim, even when dragging by
                        // the very edge of the bubble. A resting ball has no timer.
                        let r = b.size.width / 2.;
                        let mouse = w.mouse_position() - b.center();
                        let x = (mouse.x / r).clamp(-1., 1.) * 0.16 * hover - 0.43;
                        let y = (mouse.y / r).clamp(-1., 1.) * 0.09 * hover - 0.66;
                        let origin = b.center() + point(r * x, r * y);
                        for (radius, alpha) in [(4.2, 44), (2.4, 88), (1.35, 230)] {
                            let radial = px(radius * (1. + 0.16 * hover));
                            let distance = point(radial, radial);
                            w.paint_quad(
                                fill(
                                    Bounds::from_corners(origin - distance, origin + distance),
                                    tint(0xffffff, alpha),
                                )
                                .corner_radii(radial),
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, ImageFormat, MARK};
    #[test]
    fn orb_asset_is_an_embedded_reusable_layer() {
        assert_eq!(MARK.format(), ImageFormat::Svg);
        assert!(Arc::ptr_eq(&MARK, &MARK.clone()));
    }
}
