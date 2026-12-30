use super::*;
use plant_ui::measurement::dimensions::{Command, Editor, Local};
use std::time::Duration;

pub(super) fn open(ed: &mut Editor, scope: &str, actor: String) {
    let id = journal::local_id(scope);
    ed.actor = actor;
    ed.local = Local::new(id.clone());
    match spatial_actions::store(&format!("{scope}-dimensions"), None)
        .and_then(|s| s.as_deref().map(|raw| Local::read(raw, &id)).transpose())
    {
        Ok(Some(saved)) => ed.local = saved,
        Ok(None) => {}
        Err(message) => {
            ed.blocked = true;
            ed.warning = message
        }
    }
    if !ed.blocked {
        match spatial_actions::store(&format!("{scope}-dimensions-pending"), None).and_then(|v| {
            match v {
                Some(text) => {
                    let pending = journal::recover(&text, &ed.local)?;
                    ed.journal_base = Some(text);
                    Ok(pending)
                }
                None => Ok(None),
            }
        }) {
            Ok(pending) => ed.recovery = pending,
            Err(e) => {
                ed.warning = e;
                ed.blocked = true;
            }
        }
    }
}

pub(super) fn save(ed: &mut Editor, scope: &str, force: bool) -> Result<(), String> {
    if !ed.dirty || ed.blocked || ed.recovery.is_some() || scope.is_empty() {
        return Ok(());
    }
    if !force
        && ed
            .since
            .is_none_or(|at| at.elapsed() < Duration::from_millis(400))
    {
        return Ok(());
    }
    ed.since = None;
    journal::save_draft(ed, scope)?;
    let key = format!("{scope}-dimensions");
    let current = spatial_actions::store(&key, None)?
        .as_deref()
        .map(|raw| Local::read(raw, &ed.local.document.document_id))
        .transpose()?;
    if current.map_or(0, |v| v.base_version) != ed.local.base_version {
        return Err("本机尺寸版本冲突，未覆盖。请先复制保留本次文档。".into());
    }
    let mut next = ed.local.clone();
    next.base_version = next.base_version.checked_add(1).ok_or("版本超出范围")?;
    let raw = serde_json::to_string(&next).map_err(|e| e.to_string())?;
    spatial_actions::store(&key, Some(&raw))?;
    ed.local.base_version = next.base_version;
    ed.dirty = false;
    journal::update(ed, scope, None)?;
    ed.warning.clear();
    Ok(())
}

pub(super) fn export(name: &str, ext: &str, mime: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("没有可导出的内容".into());
    }
    let filename = format!("{name}.{ext}");
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = mime;
        let Some(path) = rfd::FileDialog::new()
            .set_title("保存文件")
            .add_filter(ext, &[ext])
            .set_file_name(&filename)
            .save_file()
        else {
            return Ok("取消保存".into());
        };
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|e| format!("请使用新的文件名，未覆盖原文件：{e}"))?;
        use std::io::Write;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("文件未完整写入：{e}"))?;
        Ok(format!("已保存 {}", path.display()))
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::room_export::download(&filename, bytes, mime).map_err(|e| e.to_string())?;
        Ok(format!("已请求下载 {filename}"))
    }
}

pub(super) fn dispatch(s: &mut Session, cmd: Command, store: bool) {
    if let Command::Export(svg) = cmd {
        match export("dimensions", "svg", "image/svg+xml", svg.as_bytes()) {
            Ok(msg) => s.info = msg,
            Err(e) => s.error = e,
        }
        return;
    }
    let starting = matches!(
        cmd,
        Command::Start(_)
            | Command::Append(_)
            | Command::Rebind(..)
            | Command::Open
            | Command::Convert(_)
    );
    if starting {
        s.enter(None, false, store)
    }
    s.panel = Some(Panel::Dimensions);
    s.error.clear();
    if let Err(e) = s.dimensions.command(cmd, &s.saved.records, &s.frame) {
        s.error = e;
    }
    sync(s);
}
pub(super) fn sync(s: &mut Session) {
    if s.panel == Some(Panel::Dimensions) {
        s.tool = s.dimensions.edit.as_ref().map(|_| Tool::Distance);
        s.quick = false;
        if s.dimensions.edit.is_none() {
            s.invalidate_rays();
        }
    }
}
