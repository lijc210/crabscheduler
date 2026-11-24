use chrono::{DateTime, Utc};
use cron::Schedule;
use std::str::FromStr;

use crate::error::{CsError, CsResult};
use crate::model::ScheduleKind;

/// Human readable format hint surfaced by the API and web UI.
pub const CRON_HINT: &str =
    "5-field cron (min hour day month weekday), e.g. `*/5 * * * *`, or 6-field with seconds";

/// The `cron` crate always requires a seconds field. Users may write regular
/// 5-field expressions, so a leading `0 ` is inserted when needed.
fn normalize_cron(expr: &str) -> String {
    let trimmed = expr.trim();
    if trimmed.split_whitespace().count() == 5 {
        format!("0 {trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Validate a schedule definition before persisting it.
pub fn validate(kind: ScheduleKind, expr: &str) -> CsResult<()> {
    match kind {
        ScheduleKind::Manual => {
            if !expr.trim().is_empty() {
                return Err(CsError::validation(
                    "manual schedules must not define a schedule expression",
                ));
            }
            Ok(())
        }
        ScheduleKind::Cron => {
            let normalized = normalize_cron(expr);
            if normalized.is_empty() {
                return Err(CsError::validation(format!(
                    "cron expression is empty, {CRON_HINT}"
                )));
            }
            Schedule::from_str(&normalized).map(|_| ()).map_err(|err| {
                CsError::validation(format!(
                    "invalid cron expression `{expr}`: {err}; {CRON_HINT}"
                ))
            })
        }
        ScheduleKind::Interval => parse_interval_secs(expr).map(|_| ()),
    }
}

/// Next occurrence strictly after `after`.
pub fn next_after(
    kind: ScheduleKind,
    expr: &str,
    after: DateTime<Utc>,
) -> CsResult<Option<DateTime<Utc>>> {
    match kind {
        ScheduleKind::Manual => Ok(None),
        ScheduleKind::Cron => {
            let normalized = normalize_cron(expr);
            let schedule = Schedule::from_str(&normalized).map_err(|err| {
                CsError::validation(format!("invalid cron expression `{expr}`: {err}"))
            })?;
            Ok(schedule.after(&after).next())
        }
        ScheduleKind::Interval => {
            let interval = interval_duration(expr)?;
            after
                .checked_add_signed(interval)
                .map(Some)
                .ok_or_else(interval_overflow)
        }
    }
}

/// Up to `limit` theoretical occurrences strictly after `after`, based on UTC.
pub fn upcoming(
    kind: ScheduleKind,
    expr: &str,
    mut after: DateTime<Utc>,
    limit: usize,
) -> CsResult<Vec<DateTime<Utc>>> {
    match kind {
        ScheduleKind::Manual => Ok(Vec::new()),
        ScheduleKind::Cron => {
            let schedule = Schedule::from_str(&normalize_cron(expr)).map_err(|err| {
                CsError::validation(format!("invalid cron expression `{expr}`: {err}"))
            })?;
            Ok(schedule.after(&after).take(limit).collect())
        }
        ScheduleKind::Interval => {
            let interval = interval_duration(expr)?;
            let mut times = Vec::new();
            for _ in 0..limit {
                let Some(next) = after.checked_add_signed(interval) else {
                    break;
                };
                times.push(next);
                after = next;
            }
            Ok(times)
        }
    }
}

fn interval_duration(expr: &str) -> CsResult<chrono::Duration> {
    chrono::Duration::try_seconds(parse_interval_secs(expr)?).ok_or_else(interval_overflow)
}

fn interval_overflow() -> CsError {
    CsError::validation("interval is too large")
}

/// Parse an interval expression such as `30`, `30s`, `5m`, `2h`, `1d`.
pub fn parse_interval_secs(expr: &str) -> CsResult<i64> {
    let trimmed = expr.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Err(CsError::validation(
            "interval expression is empty, e.g. `30s`, `5m`, `2h`",
        ));
    }

    let (number, unit) = match trimmed.char_indices().find(|(_, ch)| !ch.is_ascii_digit()) {
        Some((idx, _)) => trimmed.split_at(idx),
        None => (trimmed.as_str(), ""),
    };

    let value: i64 = number.parse().map_err(|_| {
        CsError::validation(format!(
            "invalid interval `{expr}`, expected `<number>[s|m|h|d]`"
        ))
    })?;
    if value <= 0 {
        return Err(CsError::validation("interval must be greater than zero"));
    }

    let multiplier = match unit.trim() {
        "" | "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
        "d" | "day" | "days" => 86_400,
        other => {
            return Err(CsError::validation(format!(
                "unsupported interval unit `{other}`, expected s/m/h/d"
            )))
        }
    };

    value
        .checked_mul(multiplier)
        .ok_or_else(|| CsError::validation("interval is too large"))
}

/// Returns true when every `required` label is present with the same value in
/// `agent_labels`.
pub fn labels_match(required: &crate::model::Labels, agent_labels: &crate::model::Labels) -> bool {
    required
        .iter()
        .all(|(key, value)| agent_labels.get(key) == Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_human_intervals() {
        assert_eq!(parse_interval_secs("30").unwrap(), 30);
        assert_eq!(parse_interval_secs("30s").unwrap(), 30);
        assert_eq!(parse_interval_secs("5m").unwrap(), 300);
        assert_eq!(parse_interval_secs("2h").unwrap(), 7_200);
        assert_eq!(parse_interval_secs("1d").unwrap(), 86_400);
        assert!(parse_interval_secs("0s").is_err());
        assert!(parse_interval_secs("5w").is_err());
    }

    #[test]
    fn accepts_five_field_cron() {
        let after = Utc.with_ymd_and_hms(2024, 1, 1, 10, 0, 0).unwrap();
        let next = next_after(ScheduleKind::Cron, "*/5 * * * *", after).unwrap();
        assert_eq!(
            next.unwrap(),
            Utc.with_ymd_and_hms(2024, 1, 1, 10, 5, 0).unwrap()
        );
    }

    #[test]
    fn accepts_six_field_cron() {
        let after = Utc.with_ymd_and_hms(2024, 1, 1, 10, 0, 0).unwrap();
        let next = next_after(ScheduleKind::Cron, "*/10 * * * * *", after).unwrap();
        assert_eq!(
            next.unwrap(),
            Utc.with_ymd_and_hms(2024, 1, 1, 10, 0, 10).unwrap()
        );
    }

    #[test]
    fn manual_has_no_next_run() {
        assert!(next_after(ScheduleKind::Manual, "", Utc::now())
            .unwrap()
            .is_none());
    }

    #[test]
    fn previews_cron_and_interval_occurrences() {
        let after = Utc.with_ymd_and_hms(2024, 1, 1, 10, 0, 0).unwrap();
        for (kind, expr, secs) in [
            (ScheduleKind::Cron, "*/10 * * * * *", 10),
            (ScheduleKind::Cron, "*/5 * * * *", 300),
            (ScheduleKind::Interval, "30s", 30),
        ] {
            let expected: Vec<_> = (1..=3)
                .map(|i| after + chrono::Duration::seconds(i * secs))
                .collect();
            assert_eq!(upcoming(kind, expr, after, 3).unwrap(), expected);
        }
        assert!(upcoming(ScheduleKind::Manual, "", after, 3)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn label_matching_is_subset_based() {
        let required = [("env".to_string(), "prod".to_string())]
            .into_iter()
            .collect();
        let matching = [
            ("env".to_string(), "prod".to_string()),
            ("zone".to_string(), "a".to_string()),
        ]
        .into_iter()
        .collect();
        let mismatching = [("env".to_string(), "dev".to_string())]
            .into_iter()
            .collect();
        assert!(labels_match(&required, &matching));
        assert!(!labels_match(&required, &mismatching));
    }
}
