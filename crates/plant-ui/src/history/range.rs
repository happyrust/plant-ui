//! Inclusive bounds use save numbers so that duplicate timestamps remain individually selectable.
use super::{Save, Studio, Timeline};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};

pub type SaveRange = (u32, u32);

impl Timeline {
    pub fn window(&self, range: Option<SaveRange>) -> &[Save] {
        let Some((start, end)) = range else {
            return &self.saves;
        };
        let lo = self.saves.partition_point(|row| row.sesno < start);
        let hi = self.saves.partition_point(|row| row.sesno <= end);
        self.saves.get(lo..hi).unwrap_or_default()
    }
}

impl Studio {
    pub fn saves(&self) -> &[Save] {
        self.timeline
            .as_ref()
            .map_or(&[], |t| t.window(self.pos.range))
    }
}

fn utc_time(raw: &str) -> Option<NaiveDateTime> {
    DateTime::parse_from_rfc3339(raw.trim())
        .map(|dt| dt.with_timezone(&Utc).naive_utc())
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S%.f").ok())
        .or_else(|| NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%dT%H:%M:%S%.f").ok())
}

pub(super) fn clock_text(raw: Option<&str>) -> String {
    raw.and_then(utc_time)
        .map(|v| v.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "时间未知".into())
}

fn boundary(raw: &str, end: bool) -> Result<Option<NaiveDateTime>, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return Ok(if end {
            date.and_hms_nano_opt(23, 59, 59, 999_999_999)
        } else {
            date.and_hms_opt(0, 0, 0)
        });
    }
    if let Ok(t) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M") {
        return Ok(Some(if end {
            t + chrono::Duration::nanoseconds(59_999_999_999)
        } else {
            t
        }));
    }
    let t = utc_time(raw).ok_or("请输入有效日期或时间，如 2026-09-18 11:30:00")?;
    Ok(Some(if end && !raw.contains('.') {
        t + chrono::Duration::nanoseconds(999_999_999)
    } else {
        t
    }))
}

#[derive(Clone, Debug)]
pub struct RangePicker {
    pub first: usize,
    pub last: usize,
    pub start: String,
    pub end: String,
    pub by_date: bool,
}
impl RangePicker {
    pub fn new(t: &Timeline, range: Option<SaveRange>) -> Self {
        let len = t.saves.len();
        let (first, last) = match range {
            Some((a, b)) if !t.window(range).is_empty() => (
                t.saves.partition_point(|x| x.sesno < a),
                t.saves.partition_point(|x| x.sesno <= b).saturating_sub(1),
            ),
            _ => (0, len.saturating_sub(1)),
        };
        let mut picker = Self {
            first,
            last,
            start: String::new(),
            end: String::new(),
            by_date: false,
        };
        picker.refresh_dates(t);
        picker
    }
    pub fn refresh_dates(&mut self, t: &Timeline) {
        let stamp = |i: usize| {
            t.saves
                .get(i)
                .and_then(|s| s.session_time.as_deref())
                .and_then(utc_time)
                .map(|v| v.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_default()
        };
        self.start = stamp(self.first);
        self.end = stamp(self.last);
    }
    /// Date filtering is expressed as a contiguous interval of real saves.
    /// If the source clock is ambiguous, never silently include out-of-range records.
    pub fn resolve(&self, t: &Timeline) -> Result<SaveRange, &'static str> {
        if t.saves.is_empty() {
            return Err("没有可播放的保存记录");
        }
        if !self.by_date {
            if self.first > self.last {
                return Err("开始帧不能晚于结束帧");
            }
            let first = t.saves.get(self.first).ok_or("开始帧无效")?;
            let last = t.saves.get(self.last).ok_or("结束帧无效")?;
            return Ok((first.sesno, last.sesno));
        }
        let lo = boundary(&self.start, false)?;
        let hi = boundary(&self.end, true)?;
        if matches!((lo,hi),(Some(a),Some(b)) if a>b) {
            return Err("开始时间不能晚于结束时间");
        }
        let mut first = None;
        let mut last = 0;
        let mut gap = false;
        for row in &t.saves {
            let value = row.session_time.as_deref().and_then(utc_time);
            let inside = match value {
                Some(v) => lo.is_none_or(|x| v >= x) && hi.is_none_or(|x| v <= x),
                None if lo.is_none() && hi.is_none() => true,
                None => return Err("有保存缺少有效时间，请按保存点选择"),
            };
            if inside {
                if gap {
                    return Err("保存时间存在倒序，请按保存点选择");
                }
                first.get_or_insert(row.sesno);
                last = row.sesno;
            } else if first.is_some() {
                gap = true
            }
        }
        first.map(|a| (a, last)).ok_or("该时间范围内没有保存记录")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Id, Scope};
    fn sample() -> Timeline {
        let times = [
            "2026-09-17T23:59:59Z",
            "2026-09-18T08:00:00+08:00",
            "2026-09-18T00:00:00Z",
            "2026-09-18T23:59:59.432Z",
            "2026-09-19T00:00:00Z",
        ];
        Timeline {
            root: Id(2),
            db: 8000,
            noun: "SITE".into(),
            scope: Scope::Subtree,
            unit: None,
            warnings: vec![],
            saves: times
                .into_iter()
                .zip([5, 7, 10, 15, 19])
                .map(|(v, sesno)| Save {
                    sesno,
                    session_time: Some(v.into()),
                    ..Default::default()
                })
                .collect(),
        }
    }
    #[test]
    fn dates_include_end_of_day_and_normalize_offsets() {
        let t = sample();
        let mut p = RangePicker::new(&t, None);
        p.start = "2026-09-18".into();
        p.end = p.start.clone();
        p.by_date = true;
        assert_eq!(p.resolve(&t), Ok((7, 15)));
        p.end = "2026-09-18 00:00:00".into();
        assert_eq!(p.resolve(&t), Ok((7, 10)));
        p.end = "2026-09-18 23:59".into();
        assert_eq!(p.resolve(&t), Ok((7, 15)));
        p.start = "2026-09-20".into();
        assert!(p.resolve(&t).is_err());
        p.end.clear();
        assert!(p.resolve(&t).is_err());
        p.start = "2026-02-30".into();
        assert!(p.resolve(&t).is_err());
    }
    #[test]
    fn single_and_sparse_saves_and_invalid_clocks_do_not_widen_a_window() {
        let mut t = sample();
        assert_eq!(t.window(Some((6, 14))).len(), 2);
        assert!(t.window(Some((10, 7))).is_empty());
        let mut p = RangePicker::new(&t, Some((10, 10)));
        assert_eq!(p.resolve(&t), Ok((10, 10)));
        t.saves[2].session_time = None;
        assert_eq!(p.resolve(&t), Ok((10, 10)));
        p.by_date = true;
        assert!(p.resolve(&t).is_err());
        t.saves[2].session_time = Some("2026-09-21T00:00:00Z".into());
        p.start = "2026-09-18".into();
        p.end = p.start.clone();
        assert!(p.resolve(&t).is_err());
    }
}
