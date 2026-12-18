//! 桌面启动器可指定一次只读预览。未指定时沿用普通工作台行为。
use super::{RefU64, parse_url_refno};

pub(super) struct StartupScope {
    project: String,
    namespace: String,
    mdb: String,
    root: RefU64,
}

impl StartupScope {
    pub(super) fn from_env() -> Option<Self> {
        if crate::sim::enabled() {
            return None;
        }
        let value = std::env::var("PLANT_UI_INITIAL_SCOPE").ok()?;
        Self::parse(&value)
    }

    fn parse(value: &str) -> Option<Self> {
        let mut fields = value.split('|').map(str::trim);
        let project = fields.next()?;
        let namespace = fields.next()?;
        let mdb = fields.next()?;
        let reference = fields.next()?;
        if project.is_empty() || namespace.is_empty() || mdb.is_empty() || fields.next().is_some() {
            return None;
        }
        let root = parse_url_refno(reference)?;
        if root == RefU64(0) {
            return None;
        }
        Some(Self {
            project: project.into(),
            namespace: namespace.into(),
            mdb: mdb.into(),
            root,
        })
    }

    pub(super) fn target(self, project: &str, namespace: &str, mdb: &str) -> Option<RefU64> {
        (self.project == project && self.namespace == namespace && self.mdb == mdb)
            .then_some(self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_scope_needs_the_matching_project_namespace_and_mdb() {
        let scope = || StartupScope::parse("Plant|123|/A|=45/67").unwrap();
        assert_eq!(
            scope().target("Plant", "123", "/A"),
            Some(RefU64::from_two_nums(45, 67))
        );
        assert_eq!(scope().target("Other", "123", "/A"), None);
        assert_eq!(scope().target("Plant", "321", "/A"), None);
        assert_eq!(scope().target("Plant", "123", "/B"), None);
    }

    #[test]
    fn invalid_or_unscoped_startup_request_is_ignored() {
        for invalid in [
            "",
            "1/2",
            "|123|/A|1/2",
            "Plant||/A|1/2",
            "Plant|123||1/2",
            "Plant|123|/A|bad",
            "Plant|123|/A|0/0",
            "Plant|123|/A|1/2|3/4",
        ] {
            assert!(StartupScope::parse(invalid).is_none(), "{invalid}");
        }
    }
}
