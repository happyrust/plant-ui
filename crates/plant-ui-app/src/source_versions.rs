//! Detect source saves even when read-through refreshes do not create queue tasks.
use plant_ui::task_queue::DbnumStatus;
use std::collections::BTreeMap;

/// 按库记最后一次有效的 `file_latest_sesno`。
///
/// 某库首次出现只建基线；空回包、临时缺行或被过滤都不改基线，库以原版本恢复时
/// 不算保存，以不同版本恢复（包括真实回退）仍报变化。
#[derive(Default)]
pub(crate) struct SourceVersions {
    known: BTreeMap<u32, i32>,
}

impl SourceVersions {
    /// 返回版本相对基线确实变化的库号（升序）。
    pub(crate) fn observe(&mut self, rows: &[DbnumStatus]) -> Vec<u32> {
        let mut changed = Vec::new();
        for row in rows.iter().filter(|row| {
            !row.excluded
                && !row.not_in_project
                && !row.blocked
                && row.file_latest_sesno > 0
                && (row.db_type.eq_ignore_ascii_case("DESI")
                    || row.db_type.eq_ignore_ascii_case("ISOD"))
        }) {
            match self.known.insert(row.dbnum, row.file_latest_sesno) {
                Some(old) if old != row.file_latest_sesno => changed.push(row.dbnum),
                _ => {}
            }
        }
        changed.sort_unstable();
        changed.dedup();
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row_of(dbnum: u32, sesno: i32) -> DbnumStatus {
        DbnumStatus {
            dbnum,
            db_type: "DESI".into(),
            file_latest_sesno: sesno,
            ..Default::default()
        }
    }
    fn row(sesno: i32) -> DbnumStatus {
        row_of(8000, sesno)
    }
    #[test]
    fn read_through_save_is_detected_without_task_or_cache_epoch() {
        let mut versions = SourceVersions::default();
        assert!(versions.observe(&[row(288)]).is_empty());
        assert!(versions.observe(&[row(288)]).is_empty());
        assert_eq!(versions.observe(&[row(289)]), vec![8000]);
        assert!(versions.observe(&[row(289)]).is_empty());
    }
    #[test]
    fn failed_poll_does_not_swallow_saves_or_real_rollback() {
        let mut versions = SourceVersions::default();
        versions.observe(&[row(288)]);
        assert!(versions.observe(&[]).is_empty());
        assert_eq!(versions.observe(&[row(290)]), vec![8000]);
        assert_eq!(versions.observe(&[row(287)]), vec![8000]);
    }
    #[test]
    fn missing_row_that_returns_unchanged_is_not_a_save() {
        let mut versions = SourceVersions::default();
        versions.observe(&[row_of(7997, 10), row(288)]);
        for _ in 0..4 {
            assert!(versions.observe(&[row_of(7997, 10)]).is_empty());
            assert!(versions.observe(&[row_of(7997, 10), row(288)]).is_empty());
        }
    }
    #[test]
    fn first_sight_of_a_library_only_sets_its_baseline() {
        let mut versions = SourceVersions::default();
        versions.observe(&[row_of(7997, 10)]);
        assert!(versions.observe(&[row_of(7997, 10), row(288)]).is_empty());
        assert_eq!(versions.observe(&[row_of(7997, 11), row(288)]), vec![7997]);
    }
    #[test]
    fn filtered_row_keeps_baseline_until_it_returns() {
        let mut versions = SourceVersions::default();
        versions.observe(&[row(288)]);
        let mut blocked = row(300);
        blocked.blocked = true;
        assert!(versions.observe(&[blocked]).is_empty());
        assert!(versions.observe(&[row(288)]).is_empty());
    }
    #[test]
    fn catalogue_and_excluded_rows_do_not_trigger_scene_reload() {
        let mut versions = SourceVersions::default();
        versions.observe(&[row(288)]);
        let mut excluded = row_of(9000, 400);
        excluded.excluded = true;
        let mut catalogue = row_of(7000, 300);
        catalogue.db_type = "CATA".into();
        assert!(
            versions
                .observe(&[catalogue, excluded, row(288)])
                .is_empty()
        );
    }
}
