//! Per-response evidence for support diagrams. Never restore as live data from history.
use super::{Method, P, Record, SUPPORT, Session};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportEvidence {
    pub relation: SupportRelation,
    pub partial: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SupportRelation {
    Anchor {
        anchor: String,
    },
    Axis {
        anchor: String,
        axis: usize,
    },
    Panel {
        section: String,
        center: P,
        contact: Option<P>,
    },
    Offset {
        section: String,
        anchor: String,
    },
    Clamp {
        segment: String,
    },
    Span {
        branch: String,
        left: bool,
    },
}

impl SupportRelation {
    pub(super) fn valid(&self) -> bool {
        use SupportRelation::*;
        let id = |v: &str| crate::room_range::parse_id(v).is_some_and(|r| r.get_0() > 0);
        match self {
            Anchor { anchor } => id(anchor),
            Axis { anchor, axis } => id(anchor) && *axis < 3,
            Panel {
                section,
                center,
                contact,
            } => id(section) && super::valid(*center) && contact.is_none_or(super::valid),
            Offset { section, anchor } => id(section) && id(anchor),
            Clamp { segment } => !segment.trim().is_empty(),
            Span { branch, .. } => id(branch),
        }
    }
}

impl Record {
    pub(crate) fn panel_location(&self) -> Option<Option<P>> {
        match self.support.as_ref().map(|v| &v.relation) {
            Some(SupportRelation::Panel { contact, .. }) => Some(*contact),
            // Old files have neither a relation nor proof of a plate witness.
            None if matches!(self.method, Method::Support | Method::Review)
                && self.group == SUPPORT[1].1 =>
            {
                Some(None)
            }
            _ => None,
        }
    }

    pub fn support_warning(&self) -> String {
        let Some(e) = &self.support else {
            return String::new();
        };
        let mut warnings = e.warnings.join("\n");
        if e.partial {
            warnings.insert_str(0, "覆盖不完整，可能存在遗漏。");
        }
        warnings
    }

    pub(super) fn same_preview(&self, other: &Self) -> bool {
        if self.tool != other.tool
            || self.method != other.method
            || !self
                .inputs
                .iter()
                .map(|a| (&a.refno, &a.segment))
                .eq(other.inputs.iter().map(|a| (&a.refno, &a.segment)))
        {
            return false;
        }
        match (&self.support, &other.support) {
            (None, None) => self.group == other.group && self.points == other.points,
            (Some(a), Some(b)) => {
                a.relation == b.relation
                    && self.versions == other.versions
                    && self.points == other.points
                    && self.value == other.value
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportLabel {
    Elevation,
    Axis(usize, i8),
    Gap,
    Delta(usize),
    Deviation,
    Diameter,
    Opening,
    Span(bool),
}

impl fmt::Display for SupportLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use SupportLabel::*;
        let xyz = |i: usize| ["X", "Y", "Z"].get(i).copied().unwrap_or("?");
        f.write_str(match *self {
            Elevation => "标高 Z",
            Gap => "表面间隙",
            Deviation => "轴线偏差",
            Diameter => "管外径",
            Opening => "估计开口",
            Span(true) => "左跨",
            Span(false) => "右跨",
            Delta(i) => return write!(f, "Δ{}", xyz(i)),
            Axis(i, d) => {
                return write!(
                    f,
                    "{}{}",
                    match d {
                        1 => "+",
                        -1 => "−",
                        _ => "",
                    },
                    xyz(i)
                );
            }
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupportFilter {
    pub text: String,
    pub pending: bool,
}

impl SupportFilter {
    pub fn matches(&self, data: &SupportResult, group: &SupportGroup) -> bool {
        if self.pending && !group.pending && !group.parts.iter().any(|p| p.pending) {
            return false;
        }
        let key = self.text.trim();
        if key.is_empty() {
            return true;
        }
        let key = key.to_lowercase();
        let includes = |s: &str| s.to_lowercase().contains(&key);
        includes(&data.source)
            || includes(&group.title)
            || includes(&group.basis)
            || group
                .parts
                .iter()
                .any(|p| includes(&format!("{} {} {}", p.label, p.reading(), p.reason)))
    }
}

impl Session {
    pub fn support_group(&self) -> Option<&SupportGroup> {
        let data = self.support.as_ref()?;
        data.groups
            .get(self.support_selection.group)
            .filter(|g| self.support_filter.matches(data, g))
    }
    pub fn filter_support(&mut self, filter: SupportFilter) {
        self.support_filter = filter;
        if self.support_group().is_none() {
            self.support_selection = SupportSelection {
                group: self
                    .support
                    .as_ref()
                    .and_then(|r| {
                        r.groups
                            .iter()
                            .position(|g| self.support_filter.matches(r, g))
                    })
                    .unwrap_or_default(),
                part: None,
            };
        }
    }
    pub fn support_rows(&self) -> Vec<usize> {
        let Some(data) = &self.support else {
            return vec![];
        };
        let mut rows = Vec::new();
        for g in data
            .groups
            .iter()
            .filter(|g| self.support_filter.matches(data, g))
        {
            for i in g.parts.iter().filter_map(|p| p.row) {
                if self.preview.get(i).is_some_and(|r| !r.hidden) {
                    rows.push(i)
                }
            }
        }
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}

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
    pub label: SupportLabel,
    pub value: Option<f64>,
    pub pending: bool,
    pub reason: String,
    pub points: Option<[P; 2]>,
}

impl SupportPart {
    pub fn reading(&self) -> String {
        match self.value {
            None => "—".into(),
            Some(v) if matches!(self.label, SupportLabel::Delta(_)) => format!("{v:+.3}"),
            Some(v) if v != 0. && v.abs() < 0.01 => format!("{v:.5}"),
            Some(v) => format!("{v:.3}"),
        }
    }

    pub fn status(&self) -> &'static str {
        if self.value.is_none() {
            if matches!(self.label, SupportLabel::Span(_)) {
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
