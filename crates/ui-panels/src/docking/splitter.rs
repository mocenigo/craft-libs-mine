//! `Splitter`: the look of a split handle, a leaf the handles of a `SplitArea` wear as their face.

use crate::contract::{Common, Component, Cx, PaintUi, Role, Styled as _};
use crate::primitives::{DataWidth, PaintShape};
use crate::style::{ComponentStyle, Stateful, StyleColor, StyleCx, resize_line_look};
use craft_behavior::{Axis, Metrics, Sense};
use egui::{Response, Vec2};

/// The style of a splitter: a thin line that becomes a thick accent line under the pointer.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct SplitterStyle {
    /// Padding, the least size and the gap between parts.
    #[style(metrics)]
    #[style(closed = "a split area or a dock column draws it over the handle it lays out")]
    metrics: Metrics,
    /// The line between two panes: `line.border` at rest (none with [`SplitterRest::Clear`]), the accent under the pointer.
    pub line: Stateful<StyleColor>,
    /// The line of a column's inner edge: none at rest, as the column's frame already draws that edge, and the accent
    /// under the pointer.
    pub edge_line: Stateful<StyleColor>,
    /// The line's width: thin at rest, thick under the pointer.
    #[style(closed = "a column keeps the room beyond its edge for the line from the same token; a `TokenAdjust` changes both")]
    width: Stateful<f32>,
    /// The middle section between the two hairlines of a double rule, pickable on its own: `surface.panel`.
    pub bore: StyleColor,
    /// The bore's width across the line, the separation between the two hairlines: 1 pt. 0 keeps one line.
    pub bore_width: f32,
    /// The rule painted: one line, or two hairlines with the bore between them.
    pub rule: SplitterRule,
}

/// What a splitter between panes paints at rest. An app sets it once at its root (`RootEnv::values`); the default is
/// `Line`. Under the pointer and while dragged every splitter shows its accent line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, crate::runtime::env::EnvValue, crate::contract::MemoProps)]
#[env(style)]
#[non_exhaustive]
pub enum SplitterRest {
    /// A thin line in `line.border`.
    #[default]
    Line,
    /// Nothing: the gap between the panes shows its own fill. FilmCraft's.
    Clear,
}

/// The rule a splitter paints. An app sets it once at its root (`RootEnv::values`); the default is `Double`, the
/// utility docks' format: two hairlines with a filled bore between them, the bore's colour and width their own
/// style fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, crate::runtime::env::EnvValue, crate::contract::MemoProps)]
#[env(style)]
#[non_exhaustive]
pub enum SplitterRule {
    /// One line.
    Single,
    /// Two hairlines with the bore between them.
    #[default]
    Double,
}

/// A line between two panes, as thick across as the pointer's grab distance.
#[derive(crate::contract::Component, crate::contract::Props)]
pub struct Splitter {
    #[common]
    common: Common,
    /// The axis the panes it divides follow: `X` for panes side by side, so the line is vertical.
    #[style_key]
    axis: Axis,
    /// The boundary's coordinate across the line, where the handle's rect does not centre on it: a column's inner
    /// edge, whose handle stays inside the column. The line lies on the boundary, over the column's frame.
    #[prop(into, quantity = "coordinate")]
    boundary: Option<f32>,
    /// The side a boundary rule reaches towards, +1 or -1 across the line: the content side of a column's inner
    /// edge, where the bore and the second hairline lie. Ignored without a `boundary`.
    #[prop(quantity = "direction")]
    toward: f32,
}

impl Splitter {
    /// A splitter between panes that follow `axis`.
    pub fn new(axis: Axis) -> Self {
        Splitter { common: Common::new(), axis, boundary: None, toward: 1.0 }
    }
}

impl Component for Splitter {
    const ROLE: Role = Role::SPLITTER;
    const PARTS: bool = false;
    type Style = SplitterStyle;
    type Output = Response;

    fn style(cx: &StyleCx<'_>, key: SplitterStyleKey) -> SplitterStyle {
        let (across, along) = (cx.tokens.size.hit.target, cx.control().height);
        let least = match key.axis {
            Axis::X => Vec2::new(across, along),
            _ => Vec2::new(along, across),
        };
        let look = resize_line_look(cx.tokens);
        // At rest a clear splitter paints what a column's edge does: nothing, then the accent under the pointer.
        let line = match cx.env::<SplitterRest>() {
            SplitterRest::Clear => look.edge.clone(),
            _ => look.line,
        };
        SplitterStyle {
            metrics: Metrics::new().min_size(least),
            line,
            edge_line: look.edge,
            width: look.width,
            bore: look.bore,
            bore_width: look.bore_width,
            rule: cx.env::<SplitterRule>(),
        }
    }

    fn sense(&self) -> Sense {
        Sense::HOVER
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let rect = cx.rect;
        let width = cx.resolve(&cx.style.width);
        let c = match self.axis {
            Axis::X => self.boundary.unwrap_or(rect.center().x),
            _ => self.boundary.unwrap_or(rect.center().y),
        };
        let path = |at: f32| match self.axis {
            Axis::X => vec![egui::Pos2::new(at, rect.top()), egui::Pos2::new(at, rect.bottom())],
            _ => vec![egui::Pos2::new(rect.left(), at), egui::Pos2::new(rect.right(), at)],
        };
        let bore_rect = |lo: f32, hi: f32| match self.axis {
            Axis::X => egui::Rect::from_min_max(egui::Pos2::new(lo, rect.top()), egui::Pos2::new(hi, rect.bottom())),
            _ => egui::Rect::from_min_max(egui::Pos2::new(rect.left(), lo), egui::Pos2::new(rect.right(), hi)),
        };
        let bore_width = cx.style.bore_width;
        if cx.style.rule == SplitterRule::Single || bore_width <= 0.0 {
            let line = if self.boundary.is_some() { &cx.style.edge_line } else { &cx.style.line };
            ui.draw().stroke(&PaintShape::Path(path(c)), DataWidth::points(width), cx.resolve(line));
            return;
        }
        // A double rule: two hairlines with the bore between them. Between panes it centres on the boundary; on a
        // column's inner edge it reaches `toward` the content side, the hairline on the boundary reinforcing what
        // the column's frame draws there and the bore and second hairline lying beside it.
        let (first, second, bore_lo, bore_hi, first_line, second_line) = match self.boundary {
            Some(_) => {
                let t = if self.toward < 0.0 { -1.0 } else { 1.0 };
                (c, c + t * (width + bore_width), c + t * width / 2.0, c + t * (width / 2.0 + bore_width), &cx.style.edge_line, &cx.style.line)
            }
            None => {
                let half = (bore_width + width) / 2.0;
                (c - half, c + half, c - bore_width / 2.0, c + bore_width / 2.0, &cx.style.line, &cx.style.line)
            }
        };
        ui.draw().fill(&PaintShape::Rect(bore_rect(bore_lo.min(bore_hi), bore_lo.max(bore_hi)), Default::default()), cx.style.bore);
        ui.draw().stroke(&PaintShape::Path(path(first)), DataWidth::points(width), cx.resolve(first_line));
        ui.draw().stroke(&PaintShape::Path(path(second)), DataWidth::points(width), cx.resolve(second_line));
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}
