//! Charts (DESIGN.md §9.20): calories by day — neutral bars, colour only on the part above the bank-adjusted
//! target, a dashed step target, a dotted maintenance line, outlined partial and unfinished days — and the
//! weight estimate with its ±10 % band against the weigh-ins; plus the table twin of both. Drawn on a canvas
//! (gpui-component's charts have no step or dotted lines, no per-bar outlines).
//!
//! A chart fills the width its parent gives it (the inner width of a card on any phone) and lays out from the
//! bounds it is painted in: the 40 gutter (wider at large text), the plot, the gutter values, the x labels
//! (measured, and thinned so they never touch), the scrub tooltip (as wide as its text, kept inside the chart).
//! The labels are shaped and painted on the canvas for that reason; the chart is one image for screen readers,
//! its rows are the readable twin, and the scrubbed day is announced through a live region.

use gpui::{
    App, Bounds, Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _, PathBuilder,
    Pixels, Point, Role, ShapedLine, StatefulInteractiveElement as _, Styled as _, TextAlign,
    TextRun, Window, canvas, div, point, px, size,
};

use super::{row, text};
use crate::{
    design::{CAPTION, Look, Role as TextRole},
    fmt,
    model::charts::{BarState, CaloriesChart, DayBar, WeightChart},
};

/// The value gutter at the right of the plot at ×1,0 (§9.20: 326 = plot 286 + gutter 40).
const GUTTER: f32 = 40.;
/// The plot heights: calories 128 (of 176 with the tooltip row and the x labels), weight 118 (of 150).
const CALORIES_PLOT: f32 = 128.;
const WEIGHT_PLOT: f32 = 118.;
const WEIGHT_TOP: f32 = 10.;
/// Between two x labels at least this much air.
const TICK_GAP: f32 = 8.;

/// The board's canvas is 326 in the 328 inside of its card: a chart keeps that 2 of air at its right.
const RIGHT_AIR: f32 = 2.;

/// The gutter of a chart at the person's text size: the values «2 471» grow with it.
pub fn gutter(l: &Look) -> f32 {
    (GUTTER * l.text_scale.max(1.)).round()
}

/// The plot's width in a chart `width` wide (286 in the 328 of a card on a 390 phone).
pub fn plot_width(l: &Look, width: f32) -> f32 {
    (width - RIGHT_AIR - gutter(l)).max(1.)
}

/// The axis labels: 12 Rubik `ink3`, a 16 line at ×1,0.
fn label_role() -> TextRole {
    CAPTION.sized(12., 16.)
}

/// The scrub tooltip: 22 tall at ×1,0, 12 Medium.
fn tooltip_h(l: &Look) -> f32 {
    (22. * l.text_scale.max(1.)).round()
}

/// Above the calories plot: the tooltip and 4 to its stem; below: the x labels and 6 above them.
fn calories_top(l: &Look) -> f32 {
    tooltip_h(l) + 4.
}

fn axis_bottom(l: &Look) -> f32 {
    l.line(label_role()).as_f32() + 6.
}

/// The height of the calories chart (176 at ×1,0).
pub fn calories_height(l: &Look) -> f32 {
    calories_top(l) + CALORIES_PLOT + axis_bottom(l)
}

/// The height of the weight chart (150 at ×1,0).
pub fn weight_height(l: &Look) -> f32 {
    WEIGHT_TOP + WEIGHT_PLOT + axis_bottom(l)
}

/// The scrub tooltip of a day: «пт, 25 дек · 2 700 · +600»; a day without entries, a day not fully logged and
/// today say so instead of judging («пт, 4 дек · без записей», «ср, 9 дек · 820 · не всё записано»,
/// «сб, 26 дек · 1 067 · сегодня»).
pub fn tooltip_text(d: &DayBar) -> String {
    match d.state {
        BarState::Empty => format!("{} · без записей", d.label),
        BarState::Partial => format!("{} · {} · не всё записано", d.label, fmt::int(d.eaten)),
        BarState::Today => format!("{} · {} · сегодня", d.label, fmt::int(d.eaten)),
        BarState::Counted if d.eaten > d.target => format!(
            "{} · {} · {}",
            d.label,
            fmt::int(d.eaten),
            fmt::signed(d.eaten - d.target)
        ),
        BarState::Counted => format!("{} · {}", d.label, fmt::int(d.eaten)),
    }
}

/// The short form when the full one does not fit the chart: «ср, 9 дек · 820».
fn tooltip_short(d: &DayBar) -> String {
    match d.state {
        BarState::Empty => d.label.clone(),
        _ => format!("{} · {}", d.label, fmt::int(d.eaten)),
    }
}

/// One line of text shaped in `role` at the person's text size.
fn shape(window: &mut Window, l: &Look, role: TextRole, color: Hsla, s: &str) -> ShapedLine {
    let r = l.resolve(role);
    let mut font = gpui::font(r.family);
    font.weight = r.weight;
    font.style = r.style;
    font.features = r.features.clone();
    let run = TextRun {
        len: s.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(s.to_string().into(), r.size, &[run], None)
}

fn paint_line(line: &ShapedLine, at: Point<Pixels>, lh: Pixels, window: &mut Window, cx: &mut App) {
    if let Err(e) = line.paint(at, lh, TextAlign::Left, None, window, cx) {
        log::debug!("chart label: {e:#}");
    }
}

/// Where the x labels go, from their widths: (index into `widths`, x of the left edge) of the ones that fit. The
/// last label («сегодня») ends at the plot's right edge and always stays; the first starts at its left edge;
/// the others are centred under their bar (`centre`) and dropped when they would come closer than 8 to the
/// label before them or to the last one.
fn fit_labels(
    widths: &[(usize, f32)],
    n: usize,
    plot_x: f32,
    plot_w: f32,
    centre: impl Fn(usize) -> f32,
) -> Vec<(usize, f32)> {
    let x_of = |i: usize, w: f32| {
        if i == 0 {
            plot_x
        } else if i + 1 >= n {
            plot_x + plot_w - w
        } else {
            (centre(i) - w / 2.).clamp(plot_x, (plot_x + plot_w - w).max(plot_x))
        }
    };
    let last = widths.iter().position(|(i, _)| i + 1 >= n);
    let last_left = last.map(|k| x_of(widths[k].0, widths[k].1));
    let mut out = vec![];
    let mut right: Option<f32> = None;
    for (k, &(i, w)) in widths.iter().enumerate() {
        let x = x_of(i, w);
        if Some(k) == last {
            out.push((k, x));
            continue;
        }
        let clear_before = right.is_none_or(|r| x >= r + TICK_GAP);
        let clear_last = last_left.is_none_or(|ll| x + w + TICK_GAP <= ll);
        if clear_before && clear_last {
            out.push((k, x));
            right = Some(x + w);
        }
    }
    out
}

/// The shaped x labels placed by [`fit_labels`].
fn place_labels(
    labels: Vec<(usize, ShapedLine)>,
    n: usize,
    plot_x: f32,
    plot_w: f32,
    centre: impl Fn(usize) -> f32,
) -> Vec<(f32, ShapedLine)> {
    let widths: Vec<(usize, f32)> = labels
        .iter()
        .map(|(i, l)| (*i, l.width().as_f32()))
        .collect();
    let mut lines: Vec<Option<ShapedLine>> = labels.into_iter().map(|(_, l)| Some(l)).collect();
    fit_labels(&widths, n, plot_x, plot_w, centre)
        .into_iter()
        .filter_map(|(k, x)| lines[k].take().map(|l| (x, l)))
        .collect()
}

fn stroke_path(
    points: &[Point<Pixels>],
    width: f32,
    dash: Option<&[f32]>,
) -> Option<gpui::Path<Pixels>> {
    if points.len() < 2 {
        return None;
    }
    let mut b = PathBuilder::stroke(px(width));
    if let Some(d) = dash {
        let d: Vec<Pixels> = d.iter().map(|v| px(*v)).collect();
        b = b.dash_array(&d);
    }
    b.move_to(points[0]);
    for p in &points[1..] {
        b.line_to(*p);
    }
    b.build().ok()
}

fn rect_outline(b: Bounds<Pixels>, width: f32, dash: Option<&[f32]>) -> Option<gpui::Path<Pixels>> {
    let (x0, y0, x1, y1) = (
        b.origin.x,
        b.origin.y,
        b.origin.x + b.size.width,
        b.origin.y + b.size.height,
    );
    stroke_path(
        &[point(x0, y1), point(x0, y0), point(x1, y0), point(x1, y1)],
        width,
        dash,
    )
}

/// The calories chart's lines, shaped before painting.
struct CaloriesLabels {
    gutter: Vec<(i64, f32, ShapedLine)>,
    ticks: Vec<(usize, ShapedLine)>,
    tooltip: Option<(ShapedLine, Option<ShapedLine>)>,
}

#[allow(clippy::too_many_arguments)]
fn paint_calories(
    bounds: Bounds<Pixels>,
    chart: &CaloriesChart,
    selected: Option<usize>,
    l: Look,
    labels: CaloriesLabels,
    window: &mut Window,
    cx: &mut App,
) {
    let p = l.p;
    let top = calories_top(&l);
    let lh = l.line(label_role());
    let w = plot_width(&l, bounds.size.width.as_f32());
    let h = CALORIES_PLOT;
    let (ox, oy) = (bounds.origin.x, bounds.origin.y + px(top));
    let max = chart.y_max() as f32;
    let y = |v: f32| oy + px(h - h * (v / max));
    window.paint_quad(gpui::fill(
        Bounds::new(point(ox, y(0.)), size(px(w), px(1.))),
        p.line_strong,
    ));
    let n = chart.days.len().max(1);
    let slot = w / n as f32;
    let bar_w = (slot - 2.4).max(1.);
    // The scrubbed column: an `ink` 6 % ground.
    if let Some(i) = selected.filter(|i| *i < n) {
        let b = Bounds::new(
            point(ox + px(i as f32 * slot), oy - px(4.)),
            size(px(slot), px(h + 4.)),
        );
        window.paint_quad(gpui::fill(b, p.ink.opacity(0.06)).corner_radii(px(2.)));
    }
    // Grid at 1 000 and 2 000.
    for g in [1000., 2000.] {
        if g < max {
            window.paint_quad(gpui::fill(
                Bounds::new(point(ox, y(g)), size(px(w), px(1.))),
                p.grid,
            ));
        }
    }
    for (i, d) in chart.days.iter().enumerate() {
        let x = ox + px(i as f32 * slot + 1.2);
        match d.state {
            BarState::Empty => {
                let b = Bounds::new(point(x, y(0.) - px(3.)), size(px(bar_w), px(2.)));
                window.paint_quad(gpui::fill(b, p.line_strong).corner_radii(px(1.)));
            }
            BarState::Partial | BarState::Today => {
                let top = y(d.eaten as f32);
                let b = Bounds::new(point(x + px(0.75), top), size(px(bar_w - 1.5), y(0.) - top));
                let dash: Option<&[f32]> = if d.state == BarState::Today {
                    Some(&[3., 2.])
                } else {
                    None
                };
                if let Some(path) = rect_outline(b, 1.5, dash) {
                    window.paint_path(path, p.ink3);
                }
            }
            BarState::Counted => {
                let within = d.eaten.min(d.target) as f32;
                let top = y(within);
                let r = gpui::Corners::all(px(1.5));
                window.paint_quad(
                    gpui::fill(
                        Bounds::new(point(x, top), size(px(bar_w), y(0.) - top)),
                        p.chart_bar,
                    )
                    .corner_radii(r),
                );
                if d.eaten > d.target {
                    let over_top = y(d.eaten as f32);
                    let b = Bounds::new(
                        point(x, over_top),
                        size(px(bar_w), (top - px(2.)) - over_top),
                    );
                    window.paint_quad(gpui::fill(b, p.chart_over).corner_radii(r));
                }
            }
        }
    }
    // The target with the bank: a dashed step line.
    let mut steps = Vec::new();
    for (i, d) in chart.days.iter().enumerate() {
        let ty = y(d.target as f32);
        steps.push(point(ox + px(i as f32 * slot), ty));
        steps.push(point(ox + px((i + 1) as f32 * slot), ty));
    }
    if let Some(path) = stroke_path(&steps, 1.5, Some(&[5., 3.])) {
        window.paint_path(path, p.chart_target);
    }
    // Maintenance: dotted.
    let my = y(chart.maintenance as f32);
    if let Some(path) = stroke_path(
        &[point(ox, my), point(ox + px(w), my)],
        1.5,
        Some(&[1.5, 3.5]),
    ) {
        window.paint_path(path, p.chart_maint);
    }
    // The gutter: maintenance sits above its line, the norm below it (the two never overlap), 1 000 on it.
    for (v, dy, line) in &labels.gutter {
        let at = point(ox + px(w + 6.), y(*v as f32) + px(*dy));
        paint_line(line, at, lh, window, cx);
    }
    // The x labels on the bottom line.
    let label_y = bounds.origin.y + bounds.size.height - lh;
    let plot_x = ox.as_f32();
    for (x, line) in place_labels(labels.ticks, n, plot_x, w, |i| {
        plot_x + (i as f32 + 0.5) * slot
    }) {
        paint_line(&line, point(px(x), label_y), lh, window, cx);
    }
    // The scrub tooltip: as wide as its text (10 each side), kept inside the chart, its stem down to 2 above
    // the bar.
    if let (Some((i, d)), Some((full, short))) = (
        selected.and_then(|i| chart.days.get(i).map(|d| (i, d))),
        labels.tooltip,
    ) {
        let total_w = bounds.size.width.as_f32() - RIGHT_AIR;
        let line = match short {
            Some(s) if full.width().as_f32() + 20. > total_w => s,
            _ => full,
        };
        let th = tooltip_h(&l);
        let tw = (line.width().as_f32() + 20.).min(total_w);
        let centre = (i as f32 + 0.5) * slot;
        let tx = (centre - tw / 2.).clamp(0., (total_w - tw).max(0.));
        let tb = Bounds::new(point(ox + px(tx), bounds.origin.y), size(px(tw), px(th)));
        window.paint_quad(gpui::fill(tb, p.toast_bg).corner_radii(px(7.)));
        let tlh = l.line(label_role().medium());
        let at = point(
            ox + px(tx + (tw - line.width().as_f32()) / 2.),
            bounds.origin.y + px((th - tlh.as_f32()) / 2.),
        );
        paint_line(&line, at, tlh, window, cx);
        let stem_top = bounds.origin.y + px(th);
        let bottom = y(d.eaten.max(0) as f32) - px(2.);
        if bottom > stem_top {
            let sx = ox + px(centre - 0.75);
            window.paint_quad(gpui::fill(
                Bounds::new(point(sx, stem_top), size(px(1.5), bottom - stem_top)),
                p.toast_bg,
            ));
        }
    }
}

/// The calories chart, as wide as its parent and [`calories_height`] tall: the bars, the gutter values
/// («2 471», «2 100», «1 000»), the x labels; `selected` is the scrubbed day with its tooltip
/// «пт, 25 дек · 2 700 · +600». A screen reader gets one summary, the table twin, and the scrubbed day.
pub fn calories_chart(
    l: &Look,
    chart: &CaloriesChart,
    selected: Option<usize>,
    a11y: String,
) -> gpui::Stateful<Div> {
    let height = calories_height(l);
    let chart_c = chart.clone();
    let look = *l;
    let tooltip = selected
        .and_then(|i| chart.days.get(i))
        .map(|d| (tooltip_text(d), tooltip_short(d)));
    let announced = tooltip.as_ref().map(|t| t.0.clone());
    let lh = l.line(label_role()).as_f32();
    div()
        .id("chart-kcal")
        .relative()
        .w_full()
        .h(px(height))
        .child(
            div()
                .id("chart-kcal-image")
                .absolute()
                .inset_0()
                .role(Role::Image)
                .aria_label(a11y)
                .child(
                    canvas(
                        move |_, window, _| {
                            let p = look.p;
                            let role = label_role();
                            let gutter = [
                                (chart_c.maintenance, 3. - lh),
                                (chart_c.norm, -3.),
                                (1000, -lh / 2.),
                            ]
                            .into_iter()
                            .map(|(v, dy)| {
                                (v, dy, shape(window, &look, role, p.ink3, &fmt::int(v)))
                            })
                            .collect();
                            let ticks = chart_c
                                .ticks
                                .iter()
                                .map(|(i, s)| (*i, shape(window, &look, role, p.ink3, s)))
                                .collect();
                            let tooltip = tooltip.map(|(full, short)| {
                                let tip = role.medium();
                                let f = shape(window, &look, tip, p.toast_fg, &full);
                                let s = (short != full)
                                    .then(|| shape(window, &look, tip, p.toast_fg, &short));
                                (f, s)
                            });
                            (
                                chart_c,
                                CaloriesLabels {
                                    gutter,
                                    ticks,
                                    tooltip,
                                },
                            )
                        },
                        move |b, (chart, labels), window, cx| {
                            paint_calories(b, &chart, selected, look, labels, window, cx)
                        },
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
        .children(announced.map(|t| {
            div()
                .id("chart-kcal-scrubbed")
                .absolute()
                .top_0()
                .left_0()
                .size(px(1.))
                .role(Role::Status)
                .aria_label(t)
        }))
}

/// The weight chart's lines, shaped before painting.
struct WeightLabels {
    values: Vec<(f64, ShapedLine)>,
    ticks: Vec<(usize, ShapedLine)>,
}

fn paint_weight(
    bounds: Bounds<Pixels>,
    chart: &WeightChart,
    l: Look,
    labels: WeightLabels,
    window: &mut Window,
    cx: &mut App,
) {
    let p = l.p;
    let lh = l.line(label_role());
    let w = plot_width(&l, bounds.size.width.as_f32());
    let h = WEIGHT_PLOT;
    let (ox, oy) = (bounds.origin.x, bounds.origin.y + px(WEIGHT_TOP));
    let (lo, hi) = chart.y_range();
    let n = chart.estimate.len().max(2) - 1;
    let x = |i: usize| ox + px(w * i as f32 / n as f32);
    let y = |v: f64| oy + px(h - h * ((v - lo) / (hi - lo)) as f32);
    for t in &chart.y_ticks {
        window.paint_quad(gpui::fill(
            Bounds::new(point(ox, y(*t)), size(px(w), px(1.))),
            p.grid,
        ));
    }
    // The ±10 % band: a closed polygon above and below the estimate.
    if chart.estimate.len() >= 2 {
        let mut b = PathBuilder::fill();
        b.move_to(point(x(0), y(chart.estimate[0] + chart.spread[0])));
        for i in 1..chart.estimate.len() {
            b.line_to(point(x(i), y(chart.estimate[i] + chart.spread[i])));
        }
        for i in (0..chart.estimate.len()).rev() {
            b.line_to(point(x(i), y(chart.estimate[i] - chart.spread[i])));
        }
        b.close();
        if let Ok(path) = b.build() {
            window.paint_path(path, p.chart_band.opacity(0.9));
        }
        let pts: Vec<_> = chart
            .estimate
            .iter()
            .enumerate()
            .map(|(i, v)| point(x(i), y(*v)))
            .collect();
        if let Some(path) = stroke_path(&pts, 2., None) {
            window.paint_path(path, p.chart_est);
        }
    }
    // Weigh-ins: the board's r 4,5 circle with a centred 2 pt `surface` stroke, i.e. a 7 fill in an 11 ring.
    for &(i, kg) in &chart.weigh_ins {
        let c = point(x(i), y(kg));
        let ring = Bounds::new(point(c.x - px(5.5), c.y - px(5.5)), size(px(11.), px(11.)));
        window.paint_quad(gpui::fill(ring, p.surface).corner_radii(px(5.5)));
        let dot = Bounds::new(point(c.x - px(3.5), c.y - px(3.5)), size(px(7.), px(7.)));
        window.paint_quad(gpui::fill(dot, p.chart_scale).corner_radii(px(3.5)));
    }
    for (v, line) in &labels.values {
        let at = point(ox + px(w + 6.), y(*v) - lh / 2.);
        paint_line(line, at, lh, window, cx);
    }
    let label_y = bounds.origin.y + bounds.size.height - lh;
    let plot_x = ox.as_f32();
    for (lx, line) in place_labels(labels.ticks, n + 1, plot_x, w, |i| {
        plot_x + w * i as f32 / n as f32
    }) {
        paint_line(&line, point(px(lx), label_y), lh, window, cx);
    }
}

/// The weight chart, as wide as its parent and [`weight_height`] tall, with «86 кг · 85 кг · 84 кг» in the
/// gutter and the x labels under the plot.
pub fn weight_chart(l: &Look, chart: &WeightChart, a11y: String) -> gpui::Stateful<Div> {
    let c = chart.clone();
    let look = *l;
    div()
        .id("chart-weight")
        .relative()
        .w_full()
        .h(px(weight_height(l)))
        .role(Role::Image)
        .aria_label(a11y)
        .child(
            canvas(
                move |_, window, _| {
                    let p = look.p;
                    let role = label_role();
                    let values = c
                        .y_ticks
                        .iter()
                        .map(|v| (*v, shape(window, &look, role, p.ink3, &fmt::kg(*v))))
                        .collect();
                    let ticks = c
                        .ticks
                        .iter()
                        .map(|(i, s)| (*i, shape(window, &look, role, p.ink3, s)))
                        .collect();
                    (c, WeightLabels { values, ticks })
                },
                move |b, (chart, labels), window, cx| {
                    paint_weight(b, &chart, look, labels, window, cx)
                },
            )
            .absolute()
            .inset_0(),
        )
}

/// The table twin of the calories chart: «пт, 25 дек · перебор 600 · 2 700».
pub fn calories_table(l: &Look, days: &[DayBar]) -> Div {
    let p = l.p;
    let rows = days.iter().rev().enumerate().map(|(i, d)| {
        let (word, light) = d.verdict();
        let (_, _, ink) = super::meters::light_colours(l, light);
        row()
            .id(ElementId::Name(format!("table-{i}").into()))
            .min_h(px(44.))
            .px(px(16.))
            .gap(px(8.))
            .when_first(i, p.line)
            .child(text(l, crate::design::BODY, p.ink, d.label.clone()).flex_1())
            .child(text(l, CAPTION, ink, word))
            .child(
                text(l, crate::design::LABEL, p.ink, fmt::int(d.eaten))
                    .min_w(px(48.))
                    .text_right(),
            )
    });
    super::surface::group(l).children(rows)
}

trait FirstRow {
    fn when_first(self, i: usize, line: gpui::Hsla) -> Self;
}

impl<E: gpui::Styled> FirstRow for E {
    fn when_first(self, i: usize, line: gpui::Hsla) -> Self {
        if i == 0 {
            self
        } else {
            self.border_t_1().border_color(line)
        }
    }
}

/// A 16 × 10 swatch of a dashed line (`dash`) for the legend.
fn line_swatch(color: gpui::Hsla, dash: &'static [f32]) -> Div {
    div().w(px(16.)).h(px(10.)).child(
        canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                let y = b.center().y;
                if let Some(path) = stroke_path(
                    &[point(b.origin.x, y), point(b.origin.x + b.size.width, y)],
                    1.5,
                    Some(dash),
                ) {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full(),
    )
}

/// The legend under the calories chart: a word for every mark.
pub fn calories_legend(l: &Look) -> Div {
    let p = l.p;
    let item = |swatch: Div, s: &str| {
        row()
            .gap(px(5.))
            .child(swatch.flex_none())
            .child(text(l, CAPTION, p.ink2, s.to_string()).whitespace_nowrap())
    };
    // One wrapping row as on the board: 12 between the words, 10 between the lines.
    row()
        .flex_wrap()
        .gap_x(px(12.))
        .gap_y(px(10.))
        .child(item(
            div().size(px(10.)).rounded(px(2.)).bg(p.chart_bar),
            "съедено",
        ))
        .child(item(
            div().size(px(10.)).rounded(px(2.)).bg(p.chart_over),
            "сверх нормы",
        ))
        .child(item(
            line_swatch(p.chart_target, &[5., 3.]),
            "норма с банком",
        ))
        .child(item(line_swatch(p.chart_maint, &[1.5, 3.5]), "расход"))
        .child(item(
            div()
                .size(px(10.))
                .rounded(px(2.))
                .border(px(1.5))
                .border_color(p.ink3),
            "не всё / сегодня",
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(eaten: i64, target: i64, state: BarState, label: &str) -> DayBar {
        DayBar {
            label: label.into(),
            eaten,
            target,
            state,
        }
    }

    #[test]
    fn the_tooltip_never_judges_an_unfinished_day() {
        assert_eq!(
            tooltip_text(&bar(2700, 2100, BarState::Counted, "пт, 25\u{00A0}дек")),
            "пт, 25\u{00A0}дек · 2\u{202F}700 · +600"
        );
        assert_eq!(
            tooltip_text(&bar(1960, 2100, BarState::Counted, "чт, 24\u{00A0}дек")),
            "чт, 24\u{00A0}дек · 1\u{202F}960"
        );
        assert_eq!(
            tooltip_text(&bar(0, 2100, BarState::Empty, "пт, 4\u{00A0}дек")),
            "пт, 4\u{00A0}дек · без записей"
        );
        assert_eq!(
            tooltip_text(&bar(820, 2100, BarState::Partial, "ср, 9\u{00A0}дек")),
            "ср, 9\u{00A0}дек · 820 · не всё записано"
        );
        assert_eq!(
            tooltip_text(&bar(1067, 1972, BarState::Today, "сб, 26\u{00A0}дек")),
            "сб, 26\u{00A0}дек · 1\u{202F}067 · сегодня"
        );
        assert_eq!(
            tooltip_short(&bar(820, 2100, BarState::Partial, "ср, 9\u{00A0}дек")),
            "ср, 9\u{00A0}дек · 820"
        );
    }

    #[test]
    fn x_labels_never_touch() {
        // The month of the board at ×1,0: 286 of plot, 30 bars, «27 ноя · 4 дек · 11 дек · 18 дек · сегодня».
        let slot = 286. / 30.;
        let centre = |i: usize| (i as f32 + 0.5) * slot;
        let month = [(0, 38.), (7, 32.), (14, 37.), (21, 37.), (29, 46.)];
        let kept: Vec<usize> = fit_labels(&month, 30, 0., 286., centre)
            .into_iter()
            .map(|k| month[k.0].0)
            .collect();
        assert_eq!(kept, vec![0, 7, 14, 21, 29], "all five fit at ×1,0");
        // ×1,3 on a 360 phone: wider labels on 260 of plot; «18 дек» would run into «сегодня».
        let slot = 260. / 30.;
        let centre = |i: usize| (i as f32 + 0.5) * slot;
        let big = [(0, 50.), (7, 42.), (14, 48.), (21, 48.), (29, 60.)];
        let placed = fit_labels(&big, 30, 0., 260., centre);
        let kept: Vec<usize> = placed.iter().map(|k| big[k.0].0).collect();
        assert_eq!(kept.last(), Some(&29), "«сегодня» stays");
        assert!(!kept.contains(&21));
        for pair in placed.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert!(a.1 + big[a.0].1 + TICK_GAP <= b.1, "{kept:?}");
        }
    }

    #[test]
    fn the_axis_grows_with_the_text() {
        let mut l = crate::design::Look {
            p: crate::design::light(),
            text_scale: 1.,
            reduce_motion: true,
            small_caps: true,
        };
        assert_eq!(gutter(&l), 40.);
        assert_eq!(
            plot_width(&l, 328.),
            286.,
            "the board's plot in a card on a 390 phone"
        );
        assert_eq!(calories_height(&l), 176.);
        assert_eq!(weight_height(&l), 150.);
        l.text_scale = 1.3;
        assert_eq!(gutter(&l), 52.);
        assert!(calories_height(&l) > 176.);
    }
}
