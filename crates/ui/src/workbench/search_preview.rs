//! The card shown when hovering a project-search result: where the hit is, and a few lines
//! of code around it with the search text marked.
use crate::widgets::file_icon;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Everything the card shows, copied from the hit when the hover starts.
pub(crate) struct SearchPreview {
    /// The file relative to the searched folder, e.g. `src/workbench/search.rs`.
    pub rel: String,
    /// 0-based line of the hit.
    pub line: usize,
    /// 0-based line of `lines[0]`.
    pub start: usize,
    pub lines: Vec<String>,
    /// What was searched for, to mark it.
    pub find: Option<crate::matcher::Matcher>,
}

impl SearchPreview {
    pub(crate) fn view(self, cx: &mut App) -> AnyView {
        cx.new(|_| self).into()
    }
}

/// How many leading spaces every non-blank line shares, so the snippet is not pushed right.
fn common_indent(lines: &[String]) -> usize {
    lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0)
}

impl Render for SearchPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (dir, name) = match self.rel.rsplit_once('/') {
            Some((d, n)) => (format!("{d}/"), n.to_string()),
            None => (String::new(), self.rel.clone()),
        };
        let indent = common_indent(&self.lines);
        let mark = HighlightStyle {
            color: Some(theme.foreground),
            background_color: Some(theme.primary.opacity(0.35)),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let last = self.start + self.lines.len();
        // Right-aligned numbers: about one mono character width per digit, plus air.
        let gutter = px(10. + 8.5 * last.to_string().len() as f32);

        let mut code = div()
            .flex()
            .flex_col()
            .py_1p5()
            .font_family(theme.mono_font_family.clone())
            .text_size(theme.mono_font_size * 0.92);
        for (i, raw) in self.lines.iter().enumerate() {
            let n = self.start + i;
            let hit = n == self.line;
            let text = raw.get(indent..).unwrap_or(raw.trim_start()).to_string();
            let ranges = self
                .find
                .as_ref()
                .map(|m| m.ranges(&text))
                .unwrap_or_default();
            let styled =
                StyledText::new(text).with_highlights(ranges.into_iter().map(|r| (r, mark)));
            code = code.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .gap_3()
                    .pl_1()
                    .pr_3()
                    .border_l_2()
                    .when(hit, |d| {
                        d.bg(theme.primary.opacity(0.08))
                            .border_color(theme.primary)
                    })
                    .when(!hit, |d| d.border_color(theme.popover.opacity(0.)))
                    .child(
                        div()
                            .flex_none()
                            .w(gutter)
                            .flex()
                            .justify_end()
                            .text_color(if hit {
                                theme.primary
                            } else {
                                theme.muted_foreground.opacity(0.7)
                            })
                            .child((n + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_color(if hit {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .child(styled),
                    ),
            );
        }

        div()
            .min_w(px(300.))
            .max_w(px(560.))
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.muted.opacity(0.35))
                    .text_xs()
                    .child(
                        Icon::new(file_icon(&name))
                            .with_size(Size::Small)
                            .text_color(theme.primary),
                    )
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(div().text_color(theme.muted_foreground).child(dir))
                            .child(
                                div()
                                    .text_color(theme.foreground)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_sm()
                            .bg(theme.primary.opacity(0.15))
                            .text_color(theme.primary)
                            .child(format!("Ln {}", self.line + 1)),
                    ),
            )
            .child(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn indent_ignores_blank_lines() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(common_indent(&l(&["    a", "", "        b"])), 4);
        assert_eq!(common_indent(&l(&["a", "  b"])), 0);
        assert_eq!(common_indent(&l(&["", "  "])), 0);
    }
}
