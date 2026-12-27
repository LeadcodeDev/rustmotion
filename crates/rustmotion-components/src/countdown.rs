use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use skia_safe::{Canvas, PaintStyle, RRect, Rect};

use rustmotion_core::css::style::Size as CSize;
use rustmotion_core::css::{CssStyle, LengthPercentage as CLP};
use rustmotion_core::engine::animator::AnimatedProperties;
use rustmotion_core::engine::layout_pass::BoxLayout;
use rustmotion_core::engine::renderer::{
    draw_text_with_fallback, emoji_typeface, measure_text_with_fallback, paint_from_hex,
    parse_hex_color, subpixel_font, typeface_with_fallback,
};
use rustmotion_core::schema::TimelineStep;
use rustmotion_core::traits::{PaintCtx, Painter, TimingConfig};

fn default_seconds() -> f64 {
    3600.0
}

fn default_true() -> bool {
    true
}

fn default_digit_size() -> f32 {
    64.0
}

fn default_digit_color() -> String {
    "#FFFFFF".to_string()
}

fn default_digit_background() -> String {
    "#1E293B".to_string()
}

fn default_separator_color() -> String {
    "#6B7280".to_string()
}

fn default_gap() -> f32 {
    12.0
}

fn default_border_radius() -> f32 {
    12.0
}

/// `#[serde(from = "CountdownRaw")]`: `box_builder.rs`'s width formula for
/// this component (`visible * 2*box_w + (visible-1)*gap`) doesn't include
/// the small inner gap (`gap*0.3`) `paint()` actually inserts *within*
/// each digit pair — only the gap *between* pairs (the separator). That
/// mismatch compounds with every extra group and is exactly what #127
/// measured (153×67 assigned vs. 187×68 painted). Since `paint()` draws
/// from `self.digit_size`/`self.gap`, not `layout.width` (same pattern as
/// `switch`/`slider`), the fix is to fold the *exact* formula `paint()`
/// uses into `style.width` here, so `box_builder.rs`'s `if
/// css.width.is_none()` never gets a chance to apply its slightly-off one.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(from = "CountdownRaw")]
#[deprecated(
    since = "0.7.1",
    note = "`countdown` is a frozen composition (issue #333). Compose digit tiles from a \
            `card` + `text` per unit instead of the dedicated flip-clock — see \
            crates/rustmotion/skills/rules/composition-recipes.md. Kept for compatibility; \
            scheduled for removal in a future major version via `rustmotion migrate` \
            (#335)."
)]
pub struct Countdown {
    #[serde(default = "default_seconds")]
    pub seconds: f64,
    #[serde(default = "default_true")]
    pub show_hours: bool,
    #[serde(default = "default_true")]
    pub show_minutes: bool,
    #[serde(default = "default_true")]
    pub show_seconds: bool,
    #[serde(default = "default_digit_size")]
    pub digit_size: f32,
    #[serde(default = "default_digit_color")]
    pub digit_color: String,
    #[serde(default = "default_digit_background")]
    pub digit_background: String,
    #[serde(default = "default_separator_color")]
    pub separator_color: String,
    #[serde(default = "default_gap")]
    pub gap: f32,
    #[serde(default = "default_border_radius")]
    pub border_radius: f32,
    #[serde(default)]
    pub timing: TimingConfig,
    #[serde(default)]
    pub style: CssStyle,
    #[serde(default)]
    pub timeline: Vec<TimelineStep>,
    #[serde(default)]
    pub stagger: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct CountdownRaw {
    #[serde(default = "default_seconds")]
    seconds: f64,
    #[serde(default = "default_true")]
    show_hours: bool,
    #[serde(default = "default_true")]
    show_minutes: bool,
    #[serde(default = "default_true")]
    show_seconds: bool,
    #[serde(default = "default_digit_size")]
    digit_size: f32,
    #[serde(default = "default_digit_color")]
    digit_color: String,
    #[serde(default = "default_digit_background")]
    digit_background: String,
    #[serde(default = "default_separator_color")]
    separator_color: String,
    #[serde(default = "default_gap")]
    gap: f32,
    #[serde(default = "default_border_radius")]
    border_radius: f32,
    #[serde(flatten)]
    timing: TimingConfig,
    #[serde(default)]
    style: CssStyle,
    #[serde(default)]
    timeline: Vec<TimelineStep>,
    #[serde(default)]
    stagger: Option<f32>,
}

impl From<CountdownRaw> for Countdown {
    fn from(raw: CountdownRaw) -> Self {
        let mut style = raw.style;
        let box_w = raw.digit_size * 0.75;
        let box_h = raw.digit_size * 1.2;
        if style.width.is_none() {
            let units = VisibleUnits {
                hours: raw.show_hours,
                minutes: raw.show_minutes,
                seconds: raw.show_seconds,
            };
            let w = countdown_total_width(box_w, raw.gap, &units.digit_counts(raw.seconds));
            style.width = Some(CSize::Length(CLP::Px(w)));
        }
        if style.height.is_none() {
            style.height = Some(CSize::Length(CLP::Px(box_h)));
        }
        Countdown {
            seconds: raw.seconds,
            show_hours: raw.show_hours,
            show_minutes: raw.show_minutes,
            show_seconds: raw.show_seconds,
            digit_size: raw.digit_size,
            digit_color: raw.digit_color,
            digit_background: raw.digit_background,
            separator_color: raw.separator_color,
            gap: raw.gap,
            border_radius: raw.border_radius,
            timing: raw.timing,
            style,
            timeline: raw.timeline,
            stagger: raw.stagger,
        }
    }
}

const SECONDS_PER_HOUR: u64 = 3600;
const SECONDS_PER_MINUTE: u64 = 60;
const MIN_DIGITS_PER_UNIT: usize = 2;

struct VisibleUnits {
    hours: bool,
    minutes: bool,
    seconds: bool,
}

impl VisibleUnits {
    fn split_carrying_hidden_units_down(&self, total_seconds: u64) -> Vec<u64> {
        let mut rest = total_seconds;
        let mut values = Vec::with_capacity(3);
        if self.hours {
            values.push(rest / SECONDS_PER_HOUR);
            rest %= SECONDS_PER_HOUR;
        }
        if self.minutes {
            values.push(rest / SECONDS_PER_MINUTE);
            rest %= SECONDS_PER_MINUTE;
        }
        if self.seconds {
            values.push(rest);
        }
        values
    }

    fn digit_counts(&self, initial_seconds: f64) -> Vec<usize> {
        let mut highest_rest = initial_seconds.max(0.0) as u64;
        let mut highest_values = Vec::with_capacity(3);
        if self.hours {
            highest_values.push(highest_rest / SECONDS_PER_HOUR);
            highest_rest = highest_rest.min(SECONDS_PER_HOUR - 1);
        }
        if self.minutes {
            highest_values.push(highest_rest / SECONDS_PER_MINUTE);
            highest_rest = highest_rest.min(SECONDS_PER_MINUTE - 1);
        }
        if self.seconds {
            highest_values.push(highest_rest);
        }
        highest_values
            .iter()
            .map(|value| value.to_string().len().max(MIN_DIGITS_PER_UNIT))
            .collect()
    }
}

fn countdown_total_width(box_w: f32, gap: f32, digit_counts: &[usize]) -> f32 {
    let inner_gap = gap * 0.3;
    let groups: f32 = digit_counts
        .iter()
        .map(|&digits| box_w * digits as f32 + inner_gap * digits.saturating_sub(1) as f32)
        .sum();
    groups + gap * digit_counts.len().saturating_sub(1) as f32
}

rustmotion_core::impl_traits!(Countdown {
    Animatable => animation,
    Timed => timing,
    Styled => style,
});

impl Countdown {
    fn visible_units(&self) -> VisibleUnits {
        VisibleUnits {
            hours: self.show_hours,
            minutes: self.show_minutes,
            seconds: self.show_seconds,
        }
    }

    pub(crate) fn natural_width(&self) -> f32 {
        let (box_w, _) = self.digit_box_size();
        countdown_total_width(
            box_w,
            self.gap,
            &self.visible_units().digit_counts(self.seconds),
        )
    }

    fn displayed_groups(&self, time: f64) -> Vec<String> {
        let elapsed = (time - self.timing.start_at.unwrap_or(0.0)).max(0.0);
        let remaining = (self.seconds - elapsed).max(0.0) as u64;
        let units = self.visible_units();
        units
            .split_carrying_hidden_units_down(remaining)
            .into_iter()
            .zip(units.digit_counts(self.seconds))
            .map(|(value, digits)| format!("{value:0digits$}"))
            .collect()
    }

    fn digit_box_size(&self) -> (f32, f32) {
        let box_w = self.digit_size * 0.75;
        let box_h = self.digit_size * 1.2;
        (box_w, box_h)
    }

    fn draw_digit_box(
        &self,
        canvas: &Canvas,
        x: f32,
        y: f32,
        digit: char,
        font: &skia_safe::Font,
        emoji_font: &Option<skia_safe::Font>,
    ) {
        let (box_w, box_h) = self.digit_box_size();

        let mut bg_paint = paint_from_hex(&self.digit_background);
        bg_paint.set_style(PaintStyle::Fill);
        bg_paint.set_anti_alias(true);
        let rect = Rect::from_xywh(x, y, box_w, box_h);
        let rrect = RRect::new_rect_xy(rect, self.border_radius, self.border_radius);
        canvas.draw_rrect(rrect, &bg_paint);

        let (r, g, b, _) = parse_hex_color(&self.digit_background);
        let mut line_paint = skia_safe::Paint::default();
        line_paint.set_style(PaintStyle::Stroke);
        line_paint.set_stroke_width(1.0);
        line_paint.set_anti_alias(true);
        line_paint.set_color(skia_safe::Color::from_argb(76, r, g, b));
        let mid_y = y + box_h / 2.0;
        canvas.draw_line(
            skia_safe::Point::new(x, mid_y),
            skia_safe::Point::new(x + box_w, mid_y),
            &line_paint,
        );

        let digit_str = digit.to_string();
        let mut text_paint = paint_from_hex(&self.digit_color);
        text_paint.set_anti_alias(true);

        let text_w = measure_text_with_fallback(&digit_str, font, emoji_font, 0.0);
        let (_, metrics) = font.metrics();
        let text_x = x + (box_w - text_w) / 2.0;
        let text_y = y + (box_h + (-metrics.ascent)) / 2.0;

        draw_text_with_fallback(
            canvas,
            &digit_str,
            font,
            emoji_font,
            0.0,
            text_x,
            text_y,
            &text_paint,
        );
    }

    fn draw_separator(
        &self,
        canvas: &Canvas,
        x: f32,
        y: f32,
        font: &skia_safe::Font,
        emoji_font: &Option<skia_safe::Font>,
    ) -> f32 {
        let (_, box_h) = self.digit_box_size();
        let sep = ":";

        let mut sep_paint = paint_from_hex(&self.separator_color);
        sep_paint.set_anti_alias(true);

        let sep_w = measure_text_with_fallback(sep, font, emoji_font, 0.0);
        let (_, metrics) = font.metrics();
        let sep_x = x + (self.gap - sep_w) / 2.0;
        let sep_y = y + (box_h + (-metrics.ascent)) / 2.0;

        draw_text_with_fallback(canvas, sep, font, emoji_font, 0.0, sep_x, sep_y, &sep_paint);

        self.gap
    }
}

impl Countdown {
    fn paint(&self, canvas: &Canvas, layout: &BoxLayout, time: f64) {
        let font_size = self.digit_size * 0.6;
        let font_style = skia_safe::FontStyle::bold();
        let Ok(typeface) = typeface_with_fallback("Inter", font_style) else {
            return;
        };
        let font = subpixel_font(typeface, font_size);
        let emoji_font = emoji_typeface().map(|tf| subpixel_font(tf, font_size));

        let (box_w, _box_h) = self.digit_box_size();

        canvas.save();
        if layout.width > 0.0 && layout.height > 0.0 {
            canvas.clip_rect(
                Rect::from_xywh(0.0, 0.0, layout.width, layout.height),
                skia_safe::ClipOp::Intersect,
                true,
            );
        }

        let mut cursor_x = 0.0_f32;
        let cursor_y = 0.0_f32;

        let inner_gap = self.gap * 0.3;
        for (index, group) in self.displayed_groups(time).iter().enumerate() {
            if index > 0 {
                cursor_x += self.draw_separator(canvas, cursor_x, cursor_y, &font, &emoji_font);
            }
            for (position, digit) in group.chars().enumerate() {
                if position > 0 {
                    cursor_x += inner_gap;
                }
                self.draw_digit_box(canvas, cursor_x, cursor_y, digit, &font, &emoji_font);
                cursor_x += box_w;
            }
        }

        canvas.restore();
    }
}

impl Painter for Countdown {
    fn paint_content(
        &self,
        canvas: &Canvas,
        layout: &BoxLayout,
        _props: &AnimatedProperties,
        ctx: &PaintCtx,
    ) {
        self.paint(canvas, layout, ctx.time);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Countdown {
        serde_json::from_str(json).expect("countdown should deserialize")
    }

    fn px_width(c: &Countdown) -> f32 {
        let CSize::Length(CLP::Px(w)) = c.style.width.clone().expect("style.width should be set")
        else {
            panic!("expected an explicit px width");
        };
        w
    }

    #[test]
    fn countdown_total_width_matches_paints_own_cursor_walk() {
        let box_w = 42.0_f32;
        let gap = default_gap();
        let inner_gap = gap * 0.3;
        let by_hand = (box_w * 2.0 + inner_gap) * 2.0 + gap;
        let got = countdown_total_width(box_w, gap, &[2, 2]);
        assert!(
            (got - by_hand).abs() < 0.001,
            "formula drift: got {got}, hand-computed {by_hand}"
        );
    }

    #[test]
    fn style_width_matches_the_shared_formula() {
        let c = parse(r#"{"type":"countdown","show_hours":false,"digit_size":56}"#);
        let expected = countdown_total_width(56.0 * 0.75, c.gap, &[2, 2]);
        assert!((px_width(&c) - expected).abs() < 0.001);
    }

    #[test]
    fn explicit_style_width_is_never_overridden() {
        let c = parse(r#"{"type":"countdown","style":{"width":900}}"#);
        assert_eq!(px_width(&c), 900.0);
    }

    #[test]
    fn no_visible_groups_is_zero_not_negative() {
        assert_eq!(countdown_total_width(42.0, 12.0, &[]), 0.0);
    }

    #[test]
    fn a_hidden_unit_is_carried_into_the_next_visible_one() {
        let c = parse(r#"{"type":"countdown","seconds":5400,"show_hours":false}"#);
        assert_eq!(c.displayed_groups(0.0), ["90", "00"]);
        let c =
            parse(r#"{"type":"countdown","seconds":5400,"show_hours":false,"show_minutes":false}"#);
        assert_eq!(c.displayed_groups(1.0), ["5399"]);
        let c = parse(r#"{"type":"countdown","seconds":5400,"show_minutes":false}"#);
        assert_eq!(c.displayed_groups(0.0), ["01", "1800"]);
    }

    #[test]
    fn more_than_99_hours_keep_every_digit_and_the_box_makes_room() {
        let c = parse(r#"{"type":"countdown","seconds":360000}"#);
        assert_eq!(c.displayed_groups(0.0), ["100", "00", "00"]);
        assert_eq!(c.displayed_groups(1.0), ["099", "59", "59"]);
        let two_digits = parse(r#"{"type":"countdown","seconds":3600}"#);
        assert!(px_width(&c) > px_width(&two_digits));
    }

    #[test]
    fn the_count_starts_at_start_at_not_at_the_scene_start() {
        let c = parse(r#"{"type":"countdown","seconds":10,"start_at":2.0}"#);
        assert_eq!(c.displayed_groups(1.0), ["00", "00", "10"]);
        assert_eq!(c.displayed_groups(2.0), ["00", "00", "10"]);
        assert_eq!(c.displayed_groups(5.0), ["00", "00", "07"]);
    }
}
