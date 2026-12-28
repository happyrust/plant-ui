//! Per-response evidence for support diagrams. Never restore as live data from history.
use super::P;

#[derive(Debug, Clone, PartialEq)]
pub struct SupportResult {
    pub source: String,
    pub versions: Vec<(u32, i64)>,
    pub partial: bool,
    pub groups: Vec<SupportGroup>,
}

/// Keep the service grouping, even when a direction has no measurement.
#[derive(Debug, Clone, PartialEq)]
pub struct SupportGroup {
    pub title: String,
    pub basis: String,
    pub pending: bool,
    pub kind: SupportKind,
    pub parts: Vec<SupportPart>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SupportKind {
    Anchor {
        point: P,
        fallback: bool,
    },
    Axes {
        point: P,
    },
    Plate {
        center: P,
        contact: Option<P>,
        intersects: bool,
    },
    Offset {
        start: P,
        center: P,
        delta: P,
    },
    Clamp {
        segment: String,
        implicit: bool,
        fit: Option<SupportFit>,
    },
    Span {
        point: P,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SupportFit {
    pub diameter: f64,
    pub opening: f64,
    pub overlap: bool,
    pub matched: bool,
    pub ends: [P; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SupportPart {
    /// Stable index into the unfiltered preview, not the filtered list position.
    pub row: Option<usize>,
    pub label: String,
    pub value: Option<f64>,
    pub pending: bool,
    pub reason: String,
    pub points: Option<[P; 2]>,
}

impl SupportPart {
    pub fn reading(&self) -> String {
        match self.value {
            None => "—".into(),
            Some(v) if self.label.starts_with('Δ') => format!("{v:+.3}"),
            Some(v) if v != 0. && v.abs() < 0.01 => format!("{v:.5}"),
            Some(v) => format!("{v:.3}"),
        }
    }

    pub fn status(&self) -> &'static str {
        if self.value.is_none() {
            if matches!(self.label.as_str(), "左跨" | "右跨") {
                "无邻架"
            } else {
                "未命中"
            }
        } else if self.pending {
            "待复核"
        } else {
            "已确认"
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SupportSelection {
    pub group: usize,
    pub part: Option<usize>,
}
