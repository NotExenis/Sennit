//! Small styled building blocks shared by the workbench views. Colors come only
//! from the active theme; nothing here owns state.
use crate::shape::Corners as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// A borderless icon-only button with a tooltip.
pub fn icon_button(id: impl Into<ElementId>, icon: IconName, tip: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(Icon::new(icon))
        .tooltip(tip)
}

/// A muted icon at a fixed small size.
pub fn glyph(icon: IconName, theme: &Theme) -> Icon {
    Icon::new(icon)
        .with_size(Size::Small)
        .text_color(theme.muted_foreground)
}

/// The small uppercase heading at the top of a sidebar section.
pub fn section_label(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .child(text.into().to_uppercase())
}

/// A selectable pill (account pickers, retry targets).
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .h(px(26.))
        .px_2p5()
        .corners_pill()
        .border_1()
        .text_xs()
        .cursor_pointer()
        .when(selected, |d| {
            d.border_color(theme.primary.opacity(0.55))
                .bg(theme.primary.opacity(0.14))
                .text_color(theme.foreground)
        })
        .when(!selected, |d| {
            d.border_color(theme.border)
                .text_color(theme.muted_foreground)
                .hover(|d| d.bg(theme.list_hover).text_color(theme.foreground))
        })
        .on_click(on_click)
        .max_w_full()
        .child(div().min_w_0().truncate().child(label.into()))
}

/// How far the pointer sits inside a drag label, from its top-left corner.
const GHOST_NUDGE: f32 = 10.;

/// Where a drag label goes inside its drag view so that it shows at the pointer.
/// gpui draws a drag view at the pointer minus the spot where the element was grabbed
/// (`grab`), so a bare label would sit at the dragged element's left edge.
pub fn ghost_inset(grab: Point<Pixels>) -> Point<Pixels> {
    point(
        (grab.x - px(GHOST_NUDGE)).max(px(0.)),
        (grab.y - px(GHOST_NUDGE)).max(px(0.)),
    )
}

/// Wraps a drag label so it follows the pointer where the user grabbed, not the
/// dragged element's left edge. `grab` is the offset gpui passes to `on_drag`.
pub fn at_pointer(grab: Point<Pixels>, label: impl IntoElement) -> Div {
    let inset = ghost_inset(grab);
    div().pl(inset.x).pt(inset.y).child(label)
}

/// A small colored dot.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(color)
}

/// A tinted inline message (errors, warnings).
pub fn banner(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .px_3()
        .py_2()
        .corners_lg()
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.1))
        .text_sm()
        .text_color(color)
        // Its own box with no minimum width, so the text wraps in narrow panels.
        .child(div().min_w_0().child(text.into()))
}

/// Centered placeholder for an empty pane.
pub fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    theme: &Theme,
) -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .p_8()
        .child(
            div()
                .size(px(52.))
                .flex()
                .items_center()
                .justify_center()
                .corners_xl()
                .bg(theme.muted)
                .child(
                    Icon::new(icon)
                        .with_size(Size::Large)
                        .text_color(theme.muted_foreground),
                ),
        )
        .child(
            div()
                .text_color(theme.foreground)
                .font_weight(FontWeight::MEDIUM)
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(320.))
                .text_sm()
                .text_center()
                .text_color(theme.muted_foreground)
                .child(hint.into()),
        )
}

/// A bordered surface for grouped content on the full-page screens.
pub fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .corners_xl()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
}

/// Heading block for the full-page screens: title, subtitle, back button slot.
pub fn page_header(
    title: &'static str,
    subtitle: &'static str,
    actions: impl IntoElement,
    theme: &Theme,
) -> Div {
    div()
        .flex()
        .items_start()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(subtitle),
                ),
        )
        .child(actions)
}

/// File-type icon for tree rows and tabs.
pub fn file_icon(name: &str) -> IconName {
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "go" | "c" | "h" | "cpp" | "hpp" | "java"
        | "cs" | "sh" | "html" | "css" | "sql" | "php" | "phtml" | "rt" | "antt" | "blood" => {
            IconName::FileCode
        }
        "md" | "txt" => IconName::FileText,
        "toml" | "json" | "yaml" | "yml" | "lock" => IconName::FileCog,
        _ => IconName::File,
    }
}

/// The color that goes with a kind of file; none for kinds that nobody looks for.
pub fn file_icon_color(name: &str, theme: &Theme) -> Option<Hsla> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    Some(match ext.as_deref()? {
        "rs" | "java" | "html" | "htm" | "rb" | "swift" | "blood" => theme.red,
        "js" | "jsx" | "mjs" | "cjs" | "py" | "sql" => theme.yellow,
        "ts" | "tsx" | "c" | "h" | "cpp" | "hpp" | "cc" | "go" | "md" => theme.blue,
        "css" | "scss" | "cs" | "kt" | "php" | "phtml" | "lua" | "rt" | "antt" => theme.magenta,
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "vue" | "csv" => theme.green,
        "toml" | "json" | "yaml" | "yml" | "xml" | "ini" | "png" | "jpg" | "jpeg" | "gif"
        | "webp" | "svg" => theme.cyan,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn drag_label_lands_at_the_grab_point() {
        // Grabbed far right on a wide bar: the label moves right with it.
        assert_eq!(
            ghost_inset(point(px(400.), px(11.))),
            point(px(390.), px(1.))
        );
        // Grabbed at the very edge: never a negative inset.
        assert_eq!(ghost_inset(point(px(3.), px(0.))), point(px(0.), px(0.)));
    }
}
