//! Events that repeat: when each one of a series is, which were moved or
//! called off, and what you answered to each. Discord names one by the time it
//! was planned for, written as a snowflake.

use crate::store::ScheduledEvent;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use discord::model::Id;
use serde_json::{json, Value};

/// How far ahead the web client looks for more of a series.
const YEARS_AHEAD: i32 = 4;

/// One of a series that was moved or called off.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exception {
    pub id: Id,
    pub start: Option<DateTime<Utc>>,
    pub end: Option<DateTime<Utc>>,
    pub canceled: bool,
}

impl Exception {
    /// It, from Discord's object.
    pub fn parse(v: &Value) -> Option<Exception> {
        let time = |k: &str| v[k].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|t| t.to_utc());
        Some(Exception { id: Id::from_value(&v["event_exception_id"])?, start: time("scheduled_start_time"), end: time("scheduled_end_time"), canceled: v["is_canceled"].as_bool() == Some(true) })
    }
}

/// When one of a series takes place.
#[derive(Clone, Debug, PartialEq)]
pub struct Occurrence {
    pub id: Id,
    /// The time it was planned for.
    pub planned: DateTime<Utc>,
    pub start: DateTime<Utc>,
    pub end: Option<DateTime<Utc>>,
    pub canceled: bool,
}

pub fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn occurrence_id(t: DateTime<Utc>) -> Id {
    Id::from_timestamp_ms(t.timestamp().max(0) as u64 * 1000)
}

/// The one of `e`'s series planned for `at`.
fn occurrence(e: &ScheduledEvent, at: DateTime<Utc>) -> Occurrence {
    let id = occurrence_id(at);
    let planned = DateTime::from_timestamp(at.timestamp(), 0).unwrap_or(at);
    let length = e.start.zip(e.end).map(|(s, end)| end - s);
    let moved = e.exceptions.iter().find(|x| x.id == id);
    Occurrence {
        id,
        planned,
        start: moved.and_then(|x| x.start).unwrap_or(planned),
        end: moved.and_then(|x| x.end).or_else(|| length.map(|l| planned + l)),
        canceled: moved.is_some_and(|x| x.canceled),
    }
}

/// The one of a series Discord shows for it (None for a one-off): its next.
pub fn next(e: &ScheduledEvent) -> Option<Occurrence> {
    e.recurrence.as_ref()?;
    Some(occurrence(e, e.start?))
}

/// The next `n` of a series from `now` on, without the one shown for it.
pub fn upcoming(e: &ScheduledEvent, now: DateTime<Utc>, n: usize) -> Vec<Occurrence> {
    let (Some(rule), Some(first)) = (&e.recurrence, e.start) else { return Vec::new() };
    dates(rule, first.max(now), n + 1).into_iter().filter(|d| occurrence_id(*d) != occurrence_id(first)).take(n).map(|d| occurrence(e, d)).collect()
}

/// The first `n` dates of a `recurrence_rule` from `from` on, counted in UTC
/// days as Discord counts them.
fn dates(rule: &Value, from: DateTime<Utc>, n: usize) -> Vec<DateTime<Utc>> {
    let time = |k: &str| rule[k].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|t| t.to_utc());
    let list = |k: &str| -> Vec<u32> { rule[k].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|v| v as u32).collect() };
    let Some(start) = time("start").and_then(|s| DateTime::from_timestamp(s.timestamp(), 0)) else { return Vec::new() };
    let first = start.date_naive();
    let every = rule["interval"].as_i64().unwrap_or(1).max(1);
    let (weekdays, months, month_days, year_days) = (list("by_weekday"), list("by_month"), list("by_month_day"), list("by_year_day"));
    let nth: Vec<(u32, u32)> = rule["by_n_weekday"].as_array().into_iter().flatten().filter_map(|w| Some((w["n"].as_u64()? as u32, w["day"].as_u64()? as u32))).collect();
    let weekday = |d: NaiveDate| d.weekday().num_days_from_monday();
    let monday = |d: NaiveDate| d - Duration::days(weekday(d).into());
    let month = |d: NaiveDate| i64::from(d.year()) * 12 + i64::from(d.month0());
    let takes_place = |d: NaiveDate| match rule["frequency"].as_u64() {
        Some(0) => {
            let day = if !year_days.is_empty() {
                year_days.contains(&d.ordinal())
            } else {
                (if months.is_empty() { d.month() == first.month() } else { months.contains(&d.month()) }) && (if month_days.is_empty() { d.day() == first.day() } else { month_days.contains(&d.day()) })
            };
            i64::from(d.year() - first.year()) % every == 0 && day
        }
        Some(1) => {
            let day = if nth.is_empty() { if month_days.is_empty() { d.day() == first.day() } else { month_days.contains(&d.day()) } } else { nth.iter().any(|(n, w)| *w == weekday(d) && *n == d.day().div_ceil(7)) };
            (month(d) - month(first)) % every == 0 && day
        }
        Some(2) => (monday(d) - monday(first)).num_weeks() % every == 0 && (if weekdays.is_empty() { weekday(d) == weekday(first) } else { weekdays.contains(&weekday(d)) }),
        Some(3) => (d - first).num_days() % every == 0 && (weekdays.is_empty() || weekdays.contains(&weekday(d))),
        _ => false,
    };
    let last = from.date_naive().with_day(1).and_then(|d| d.with_year(d.year() + YEARS_AHEAD)).unwrap_or(first);
    let (until, count) = (time("end"), rule["count"].as_u64().unwrap_or(u64::MAX));
    let (mut out, mut held) = (Vec::new(), 0);
    // (Where every one counts, they are counted from the first; else the days before `from` are skipped.)
    let mut day = if count == u64::MAX { first.max(from.date_naive() - Duration::days(1)) } else { first };
    while day <= last && out.len() < n && held < count {
        if takes_place(day) {
            held += 1;
            let at = day.and_time(start.time()).and_utc();
            if until.is_some_and(|u| at > u) {
                break;
            }
            if at >= from {
                out.push(at);
            }
        }
        day += Duration::days(1);
    }
    out
}

/// What pressing Interested does for one of a series.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// The whole series: interested, or not any more.
    Series(bool),
    /// Take back what you said about this one.
    TakeBack,
    /// Asks which you mean: this one, or all.
    Ask,
}

/// `series`: you're interested in all; `one`: you said something about this
/// one; `canceled`: it doesn't take place, so only the series can be meant.
pub fn answer(series: bool, one: bool, canceled: bool) -> Answer {
    match (canceled, one) {
        (true, _) => Answer::Series(!series),
        (_, true) => Answer::TakeBack,
        _ => Answer::Ask,
    }
}

/// The request that moves, calls off or restores one of a series: its method
/// (`PATCH` when it was changed before), path after the event's, and body.
pub fn change(e: &ScheduledEvent, o: &Occurrence, to: Change) -> (reqwest::Method, String, Option<Value>) {
    use reqwest::Method;
    let known = e.exceptions.iter().find(|x| x.id == o.id);
    let one = format!("/exceptions/{}", o.id);
    let time = |t: Option<DateTime<Utc>>| t.map_or(Value::Null, |t| json!(iso(t)));
    match (to, known) {
        (Change::Move(start, end), Some(_)) => (Method::PATCH, one, Some(json!({ "scheduled_start_time": iso(start), "scheduled_end_time": time(end), "is_canceled": false }))),
        (Change::Move(start, end), None) => (Method::POST, "/exceptions".into(), Some(json!({ "original_scheduled_start_time": iso(o.planned), "scheduled_start_time": iso(start), "scheduled_end_time": time(end), "is_canceled": false }))),
        (Change::Cancel, Some(x)) => (Method::PATCH, one, Some(json!({ "scheduled_start_time": time(x.start), "scheduled_end_time": time(x.end), "is_canceled": true }))),
        (Change::Cancel, None) => (Method::POST, "/exceptions".into(), Some(json!({ "original_scheduled_start_time": iso(o.planned), "is_canceled": true }))),
        // (Moved before it was called off: it is on again at that time.)
        (Change::Restore, Some(x)) if x.start.is_some() => (Method::PATCH, one, Some(json!({ "scheduled_start_time": time(x.start), "scheduled_end_time": time(x.end), "is_canceled": false }))),
        (Change::Restore, _) => (Method::DELETE, one, None),
    }
}

pub enum Change {
    Move(DateTime<Utc>, Option<DateTime<Utc>>),
    Cancel,
    Restore,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    fn days(rule: Value, from: &str, n: usize) -> Vec<String> {
        dates(&rule, at(from), n).iter().map(|d| d.format("%m-%d").to_string()).collect()
    }

    #[test]
    fn a_series_dates_are_discords() {
        // (2026-12-01 is a Tuesday.)
        let rule = |frequency: u8, interval: u8, more: Value| {
            let mut r = json!({ "start": "2026-12-01T18:00:00.250Z", "frequency": frequency, "interval": interval });
            r.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            r
        };
        let from = "2026-12-01T18:00:00Z";
        assert_eq!(days(rule(2, 1, json!({ "by_weekday": [1] })), from, 3), ["12-01", "12-08", "12-15"]);
        // Every other week counts from the first, wherever one looks from.
        assert_eq!(days(rule(2, 2, json!({ "by_weekday": [1] })), "2026-12-09T00:00:00Z", 2), ["12-15", "12-29"]);
        assert_eq!(days(rule(1, 1, json!({ "by_n_weekday": [{ "n": 5, "day": 1 }] })), from, 2), ["12-29", "03-30"]);
        assert_eq!(days(rule(0, 1, json!({ "by_month": [12], "by_month_day": [1] })), "2027-01-01T00:00:00Z", 2), ["12-01", "12-01"]);
        assert_eq!(days(rule(3, 1, json!({})), "2026-12-01T18:00:01Z", 2), ["12-02", "12-03"]);
        assert_eq!(days(rule(3, 1, json!({ "by_weekday": [0, 1, 2, 3, 4] })), "2026-12-04T00:00:00Z", 2), ["12-04", "12-07"]);
        // One that ends, by a date or a count.
        assert_eq!(days(rule(3, 1, json!({ "end": "2026-12-02T18:00:00Z" })), from, 9), ["12-01", "12-02"]);
        assert_eq!(days(rule(3, 1, json!({ "count": 3 })), "2026-12-03T00:00:00Z", 9), ["12-03"]);
        assert!(days(json!({}), from, 3).is_empty() && days(rule(9, 1, json!({})), from, 3).is_empty());
    }

    fn weekly() -> ScheduledEvent {
        let planned = at("2026-12-08T18:00:00Z");
        ScheduledEvent {
            start: Some(at("2026-12-01T18:00:00Z")),
            end: Some(at("2026-12-01T19:30:00Z")),
            recurrence: Some(json!({ "start": "2026-12-01T18:00:00Z", "frequency": 2, "interval": 1, "by_weekday": [1] })),
            exceptions: vec![Exception { id: occurrence_id(planned), start: Some(at("2026-12-09T20:00:00Z")), end: None, canceled: false }],
            ..Default::default()
        }
    }

    #[test]
    fn one_moved_or_called_off_keeps_its_place_in_the_series() {
        let mut e = weekly();
        let next = next(&e).unwrap();
        assert_eq!((next.start, next.end), (at("2026-12-01T18:00:00Z"), Some(at("2026-12-01T19:30:00Z"))));
        assert_eq!(next.id.timestamp_ms(), 1_796_148_000_000);
        let coming = upcoming(&e, at("2026-11-30T00:00:00Z"), 2);
        assert_eq!((coming[0].planned, coming[0].start), (at("2026-12-08T18:00:00Z"), at("2026-12-09T20:00:00Z")));
        assert_eq!(coming[1].start, at("2026-12-15T18:00:00Z"));
        e.exceptions[0].canceled = true;
        assert!(upcoming(&e, at("2026-11-30T00:00:00Z"), 1)[0].canceled);
        e.recurrence = None;
        assert!(super::next(&e).is_none() && upcoming(&e, at("2026-11-30T00:00:00Z"), 2).is_empty());
    }

    #[test]
    fn changing_one_is_asked_for_as_the_web_client_asks() {
        let e = weekly();
        let (known, new) = (&upcoming(&e, at("2026-11-30T00:00:00Z"), 1)[0], &next(&e).unwrap());
        let (m, path, body) = change(&e, new, Change::Cancel);
        assert_eq!((m.as_str(), path.as_str(), body.unwrap().to_string().as_str()), ("POST", "/exceptions", r#"{"original_scheduled_start_time":"2026-12-01T18:00:00.000Z","is_canceled":true}"#));
        let (m, path, body) = change(&e, known, Change::Cancel);
        assert_eq!((m.as_str(), path, body.unwrap().to_string().as_str()), ("PATCH", format!("/exceptions/{}", known.id), r#"{"scheduled_start_time":"2026-12-09T20:00:00.000Z","scheduled_end_time":null,"is_canceled":true}"#));
        let (m, _, body) = change(&e, new, Change::Move(at("2026-12-02T18:00:00Z"), None));
        assert_eq!((m.as_str(), body.unwrap().to_string().as_str()), ("POST", r#"{"original_scheduled_start_time":"2026-12-01T18:00:00.000Z","scheduled_start_time":"2026-12-02T18:00:00.000Z","scheduled_end_time":null,"is_canceled":false}"#));
        assert_eq!(change(&e, known, Change::Restore).0, reqwest::Method::PATCH);
        assert_eq!(change(&e, new, Change::Restore).0, reqwest::Method::DELETE);
    }

    #[test]
    fn interested_asks_only_where_both_can_be_meant() {
        assert_eq!(answer(false, false, false), Answer::Ask);
        assert_eq!(answer(true, true, false), Answer::TakeBack);
        assert_eq!(answer(true, false, true), Answer::Series(false));
        assert_eq!(answer(false, true, true), Answer::Series(true));
    }
}
