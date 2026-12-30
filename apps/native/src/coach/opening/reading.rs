//! Improve the last line of short paragraphs without inserting line breaks,
//! changing the font or asking the user to scroll through an extra line.
use super::*;

pub(super) struct Column<'a> {
    pub window: &'a Window,
    pub family: &'static str,
    pub width: f32,
}

fn candidate(width: f32, size: f32, rows: usize, total: f32, last: f32) -> Option<f32> {
    if !(2..=5).contains(&rows) || last >= width * 0.32 {
        return None;
    }
    // Leave room for a word that cannot be broken or closing punctuation.
    let target = (total / rows as f32 + size * 1.6).max(width * 0.73).ceil();
    (target + size < width).then_some(target)
}

impl Column<'_> {
    pub fn inset(&self, copy: &str, size: f32) -> Pixels {
        let width = self.width.floor();
        if width < size * 12. || copy.contains('\n') {
            return px(0.);
        }
        let mut style = self.window.text_style();
        style.font_family = self.family.into();
        style.font_weight = FontWeight::NORMAL;
        let run = [style.to_run(copy.len())];
        let source: SharedString = copy.to_owned().into();
        let layout = |limit| {
            let lines = self
                .window
                .text_system()
                .shape_text(source.clone(), px(size), &run, Some(px(limit)), None)
                .ok()?;
            let line = lines.first()?;
            let rows = line.wrap_boundaries().len() + 1;
            let last = line.position_for_index(line.len(), px(size))?.x.as_f32();
            Some((rows, line.unwrapped_layout.width.as_f32(), last))
        };
        if let Some((rows, total, last)) = layout(width)
            && let Some(target) = candidate(width, size, rows, total, last)
            && let Some((count, _, tail)) = layout(target)
            && count == rows
            && tail > last
        {
            return px(width - target);
        }
        px(0.)
    }
}

#[cfg(test)]
mod tests {
    use super::candidate;

    #[test]
    fn leave_long_text_and_balanced_paragraphs_alone() {
        assert_eq!(candidate(600., 20., 1, 548., 548.), None);
        assert_eq!(candidate(600., 20., 2, 900., 300.), None);
        assert_eq!(candidate(600., 20., 6, 3050., 50.), None);
        let preferred = candidate(600., 20., 3, 1240., 40.).unwrap();
        assert!((438.0..=460.).contains(&preferred));
    }
}
