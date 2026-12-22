//! 書いた字数の記録と、本棚に出すヒートマップとグラフ。

use std::collections::BTreeMap;

use egpui::{
    ActiveTheme, ActivityHeatmap, BarChart, BarDatum, BarSeries, HeatDay, HeatmapMode,
    chart::SegmentedControl,
};
use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, Rgba, Styled, Window, div, prelude::*,
    px, rgb,
};
use jiff::{ToSpan, Zoned, civil::Date};

use crate::library::grouped;

/// ヒートマップとグラフの高さ。見る長さを替えても、札の高さを変えない。
const HEIGHT: f32 = 132.;
const WEEKDAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];

fn color() -> Rgba {
    rgb(0x34d399)
}

/// 1時間ごとの、書いた字数。消した分は引かない。
#[derive(Default)]
pub(crate) struct Record(BTreeMap<(Date, i8), usize>);

/// 見る長さ。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Span {
    Year,
    Month,
    Week,
    Day,
}

impl Record {
    pub fn add(&mut self, at: &Zoned, count: usize) {
        *self.0.entry((at.date(), at.hour())).or_default() += count;
    }

    fn days(&self, from: Date, to: Date) -> usize {
        self.0.range((from, 0)..=(to, 23)).map(|(_, n)| n).sum()
    }

    fn hour(&self, day: Date, hour: i8) -> usize {
        self.0.get(&(day, hour)).copied().unwrap_or_default()
    }

    /// 見る長さごとの、ヒートマップかグラフ。`cell` は、ヒートマップのマスの最小の幅。
    pub fn card(
        &self,
        span: Span,
        today: Date,
        cell: f32,
        on_change: impl Fn(&Span, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let ago = |days: i64| today.saturating_sub(days.days());
        let (caption, total) = match span {
            // ヒートマップの列は週ごとなので、いちばん左の列は途中から数える。
            Span::Year => ("この1年に書いた字数".into(), self.days(ago(364), today)),
            Span::Month => (
                format!("{}月に書いた字数", today.month()),
                self.days(today.first_of_month(), today.last_of_month()),
            ),
            Span::Week => ("この7日に書いた字数".into(), self.days(ago(6), today)),
            Span::Day => ("今日書いた字数".into(), self.days(today, today)),
        };
        let plot = match span {
            Span::Year | Span::Month => self.heatmap(span, today, cell),
            Span::Week => bars(
                "week",
                (0..7).rev().map(|days| {
                    let day = ago(days);
                    let label = format!("{}({})", day.day(), weekday(day));
                    (label, self.days(day, day))
                }),
            ),
            Span::Day => bars(
                "day",
                (0..24).map(|hour| (format!("{hour}時"), self.hour(today, hour))),
            ),
        };
        div()
            .size_full()
            .px(px(16.))
            .py(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_raised)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(theme.text_secondary)
                                    .child(caption),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("{}字", grouped(total))),
                            ),
                    )
                    .child(
                        SegmentedControl::new("span", span)
                            .option(Span::Year, "年")
                            .option(Span::Month, "月")
                            .option(Span::Week, "週")
                            .option(Span::Day, "日")
                            .on_change(on_change),
                    ),
            )
            .child(
                div()
                    .min_h(px(HEIGHT))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(plot),
            )
            .into_any_element()
    }

    fn heatmap(&self, span: Span, today: Date, cell: f32) -> AnyElement {
        let days = self
            .0
            .iter()
            .map(|((day, _), count)| HeatDay::new(day.to_string(), *count as f64))
            .collect();
        let (id, mode) = match span {
            Span::Month => ("month", HeatmapMode::Month),
            _ => ("year", HeatmapMode::Calendar),
        };
        ActivityHeatmap::new(id)
            .mode(mode)
            .data(days)
            .end_date(today.to_string())
            .min_cell(cell)
            .color(color())
            .unit("字")
            .month_names([
                "1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月",
                "12月",
            ])
            .weekday_names(WEEKDAYS)
            .day_title(|year, month, day, weekday| {
                format!("{year}/{month}/{day}（{}）", WEEKDAYS[weekday])
            })
            .skip_short_first_month(true)
            .when(span == Span::Year, |heatmap| heatmap.label_width(18.))
            .grid_only(true)
            .into_any_element()
    }
}

fn bars(id: &'static str, counts: impl Iterator<Item = (String, usize)>) -> AnyElement {
    let counts: Vec<_> = counts.collect();
    let empty = counts.iter().all(|(_, count)| *count == 0);
    let data = counts
        .into_iter()
        .filter(|_| !empty)
        .map(|(label, count)| BarDatum::new(label).value("count", count as f64))
        .collect();
    BarChart::new(id)
        .data(data)
        .series(vec![BarSeries::new("count", "書いた字数").color(color())])
        .height(HEIGHT)
        .format_value(|count| format!("{}字", grouped(count as usize)))
        // 数が小さいと目盛りが1字より細かくなる。その目盛りには数を書かない。
        .format_tick(|count| match count.fract() {
            0. => grouped(count as usize),
            _ => String::new(),
        })
        .labels(|labels| labels.empty = "まだ書いていません。".into())
        .into_any_element()
}

fn weekday(day: Date) -> &'static str {
    WEEKDAYS[day.weekday().to_sunday_zero_offset() as usize]
}

/// `before` を `after` に書き換えたときに、足した字数。前と後ろの同じ部分を除いて数える。
pub(crate) fn added(before: &str, after: &str) -> usize {
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| {
        pairs
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>()
    };
    let head = same(&mut before.chars().zip(after.chars()));
    let (before, after) = (&before[head..], &after[head..]);
    let tail = same(&mut before.chars().rev().zip(after.chars().rev()));
    after[..after.len() - tail]
        .chars()
        .filter(|c| !c.is_whitespace())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_put_in_is_counted() {
        assert_eq!(added("", "海だ。\n"), 3);
        assert_eq!(added("海だ。", "青い海だ。"), 2);
        assert_eq!(added("青い海だ。", "海だ。"), 0);
        assert_eq!(added("海が光る。", "海は光る。"), 1);
        // 同じ字が続くときも、前と後ろで二重に除かない。
        assert_eq!(added("ああ", "あああ"), 1);
    }
}
