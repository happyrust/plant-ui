use super::*;
use plant_ui::measurement::dimensions::{Document, Local};

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Draft {
    pub base_version: u64,
    pub local: Local,
}
pub(super) fn local_id(scope: &str) -> String {
    format!("dimension-document:local:{scope}")
}
pub(super) fn save_draft(editor: &mut dimensions::Editor, scope: &str) -> Result<(), String> {
    if scope.is_empty() || editor.blocked || !editor.dirty || !editor.journal_pending {
        return Ok(());
    }
    let raw = serde_json::to_string(&Draft {
        base_version: editor.local.base_version,
        local: editor.local.clone(),
    })
    .map_err(|e| e.to_string())?;
    update(editor, scope, Some(raw))?;
    editor.journal_pending = false;
    Ok(())
}
pub(super) fn recover(raw: &str, saved: &Local) -> Result<Option<Local>, String> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let value: Draft = serde_json::from_str(raw).map_err(|_| "草稿格式无效，未覆盖")?;
    let local = value.local;
    if local.document.document_id != saved.document.document_id
        || local.base_version != value.base_version
    {
        return Err("草稿与项目不匹配".into());
    }
    Document::parse(serde_json::to_value(&local.document).map_err(|e| e.to_string())?)?;
    if local.document == saved.document && local.links == saved.links {
        return Ok(None);
    }
    Ok(Some(local))
}
fn compare(current: Option<&str>, expected: Option<&str>) -> Result<(), String> {
    if current.filter(|s| !s.is_empty()) != expected.filter(|s| !s.is_empty()) {
        return Err("另一个窗口已更改草稿，未覆盖。请先复制文档。".into());
    }
    Ok(())
}
pub(super) fn update(
    ed: &mut dimensions::Editor,
    scope: &str,
    raw: Option<String>,
) -> Result<(), String> {
    let key = format!("{scope}-dimensions-pending");
    compare(
        spatial_actions::store(&key, None)?.as_deref(),
        ed.journal_base.as_deref(),
    )?;
    spatial_actions::store(&key, Some(raw.as_deref().unwrap_or_default()))?;
    ed.journal_base = raw;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_updates_cannot_destroy_newer_content() {
        assert!(compare(Some("edits"), None).is_err());
        assert!(compare(Some("edits"), Some("old")).is_err());
        assert!(compare(None, Some("old")).is_err());
        assert!(compare(Some(""), None).is_ok());
        assert!(compare(Some("edits"), Some("edits")).is_ok());
    }
    #[test]
    fn interrupted_save_retains_unsaved_document_only() {
        let base = Local::new("scope".into());
        let raw = serde_json::to_string(&Draft {
            base_version: 0,
            local: base.clone(),
        })
        .unwrap();
        assert!(recover(&raw, &base).unwrap().is_none());
        assert!(recover(&raw, &Local::new("other".into())).is_err());
        assert!(recover("bad", &base).is_err());
    }
}
