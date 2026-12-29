//! One settings store per desktop process or browser tab. Compare the exact
//! value last read/written; a fallback is never a new install or a saved copy.
use super::{Settings, decode_settings, save_pre_engineering_copy};
use anyhow::{Context, Result, bail, ensure};
use std::{io::Write, path::Path, sync::Mutex};

pub(super) const DAMAGED: &str =
    "原设置损坏或配色版本不兼容，已保护原件。请导出当前方案，修复或备份移走原件后重新打开。";
const CONFLICT: &str = "其他窗口已更改设置，未覆盖。请先导出当前方案，重新打开后再导入。";
pub(super) static REVISION: Mutex<Revision> = Mutex::new(Revision {
    raw: None,
    damaged: false,
});

#[derive(Default)]
pub(super) struct Revision {
    raw: Option<String>,
    pub(super) damaged: bool,
}
impl Revision {
    pub(super) fn restore<T>(
        &mut self,
        raw: Option<String>,
        decode: impl Fn(&str) -> Result<T>,
        recover: impl Fn(&str) -> Option<T>,
    ) -> Result<Option<T>> {
        self.raw = raw;
        self.damaged = false;
        let Some(s) = self.raw.as_deref() else {
            return Ok(None);
        };
        match decode(s) {
            Ok(data) => Ok(Some(data)),
            Err(error) => {
                self.damaged = true;
                recover(s).map(Some).ok_or(error)
            }
        }
    }

    pub(super) fn check(&self, current: Option<&str>) -> Result<()> {
        ensure!(!self.damaged, "{DAMAGED}");
        ensure!(self.raw.as_deref() == current, "{CONFLICT}");
        Ok(())
    }

    pub(super) fn written(&mut self, text: String) {
        self.raw = Some(text);
    }
}

// Borrow the exact RON field, rather than applying a regex to user strings,
// comments or nested rule lists. Only a syntactically intact file is salvageable.
fn recover_desktop(text: &str) -> Option<Settings> {
    #[derive(serde::Deserialize)]
    struct Envelope<'a> {
        #[serde(borrow)]
        profiles: &'a ron::value::RawValue,
    }
    let envelope: Envelope<'_> = ron::from_str(text).ok()?;
    let raw = envelope.profiles.get_ron();
    let from = (raw.as_ptr() as usize).checked_sub(text.as_ptr() as usize)?;
    let to = from.checked_add(raw.len())?;
    if text.get(from..to)? != raw {
        return None;
    }
    let mut copy = text.to_owned();
    copy.replace_range(from..to, "()");
    decode_settings(&copy).ok()
}

fn read(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("读取设置失败：{}", path.display())),
    }
}

pub(super) fn load_file(path: &Path, revision: &mut Revision) -> Result<Option<Settings>> {
    revision
        .restore(read(path)?, decode_settings, recover_desktop)
        .with_context(|| format!("设置文件解析失败：{}", path.display()))
}

pub(super) fn save_file(path: &Path, settings: &Settings, revision: &mut Revision) -> Result<()> {
    let text = ron::ser::to_string_pretty(settings, ron::ser::PrettyConfig::default())
        .context("设置序列化失败")?;
    ensure!(decode_settings(&text)? == *settings, "写入前的设置校验失败");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("创建设置目录失败：{}", dir.display()))?;
    }
    // All instances create the same sibling exclusively *before* checking
    // the revision. Never truncate or remove a competing writer's file.
    let tmp = path.with_extension("ron.writing");
    if tmp == path {
        bail!("设置文件不能使用 .ron.writing 扩展名");
    }
    let mut file = std::fs::File::create_new(&tmp)
        .with_context(|| format!("无法独占写入 {}，请检查其他窗口或目录权限", tmp.display()))?;
    let result = (|| -> Result<()> {
        let current = read(path)?;
        revision.check(current.as_deref())?;
        if let Some(prev) = current.as_ref()
            && !prev.contains("viewport_background:")
        {
            save_pre_engineering_copy(path, prev.as_bytes())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        let verified = std::fs::read_to_string(&tmp)?;
        ensure!(verified == text, "临时设置文件校验失败");
        revision.check(read(path)?.as_deref())?;
        std::fs::rename(&tmp, path).with_context(|| format!("写入设置失败：{}", path.display()))?;
        revision.written(text);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(any(target_arch = "wasm32", test))]
pub(super) fn decode_web(text: &str) -> Result<super::BrowserPreferences> {
    let pref: super::BrowserPreferences = serde_json::from_str(text)?;
    pref.profiles.validate().map_err(anyhow::Error::msg)?;
    Ok(pref)
}
#[cfg(any(target_arch = "wasm32", test))]
pub(super) fn recover_web(text: &str) -> Option<super::BrowserPreferences> {
    let mut value: serde_json::Value = serde_json::from_str(text).ok()?;
    value.as_object_mut()?.remove("profiles")?;
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damaged_profiles_do_not_discard_other_preferences_or_allow_writes() {
        let mut rev = Revision::default();
        for broken in [
            "(active:Some(99),items:[])",
            "(items:[(version:77,unknown:4)])",
        ] {
            let raw = format!(
                "(mesh_dir:\"do not change (profiles:())\",viewport_stats:true,e3d_background:false,profiles:{broken})"
            );
            let recovered = rev
                .restore(Some(raw.clone()), decode_settings, recover_desktop)
                .unwrap()
                .unwrap();
            assert!(rev.check(Some(&raw)).is_err());
            assert!(recovered.viewport_stats);
            assert_eq!(recovered.mesh_dir, "do not change (profiles:())");
            assert_eq!(
                recovered.viewport_background,
                plant_ui::ViewportBackground::Theme
            );
            assert_eq!(recovered.profiles, Default::default());
        }
        let mut preferences =
            serde_json::to_value(super::super::BrowserPreferences::from(&Settings::default()))
                .unwrap();
        preferences["follow_selection"] = false.into();
        preferences["profiles"] = serde_json::json!({"items":[{"version":999}]});
        let raw = preferences.to_string();
        let recovered = rev
            .restore(Some(raw.clone()), decode_web, recover_web)
            .unwrap()
            .unwrap();
        assert!(!recovered.follow_selection);
        assert!(rev.check(Some(&raw)).is_err());
        assert!(
            rev.restore(Some("{".into()), decode_web, recover_web)
                .is_err()
        );
        assert!(rev.check(Some("{")).is_err());
    }

    #[test]
    fn concurrent_tabs_and_storage_failures_do_not_advance_revision() {
        let mut rev = Revision::default();
        assert!(rev.check(None).is_ok());
        assert!(rev.check(Some("other tab")).is_err());
        rev.written("my save".into());
        assert!(rev.check(Some("my save")).is_ok());
        assert!(rev.check(Some("other save")).is_err());
        assert!(rev.check(None).is_err());
        assert!(rev.check(Some("my save")).is_ok());
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn desktop_roundtrip_detects_conflict_and_respects_busy_file() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("plant-colour-store-{}", std::process::id()));
        #[cfg(windows)]
        assert!(!dir.to_string_lossy().to_ascii_lowercase().starts_with("c:"));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.ron");
        let busy = path.with_extension("ron.writing");
        let backup = path.with_extension("pre-engineering.ron");
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for file in [
                    "settings.ron",
                    "settings.pre-engineering.ron",
                    "settings.ron.writing",
                ] {
                    let _ = fs::remove_file(self.0.join(file));
                }
                let _ = fs::remove_dir(&self.0);
            }
        }
        let _cleanup = Cleanup(dir);
        let mut a = Revision::default();
        let mut b = Revision::default();
        fs::write(&path, "(e3d_background:false)").unwrap();
        let mut s = load_file(&path, &mut a).unwrap().unwrap();
        load_file(&path, &mut b).unwrap();
        s.profiles.insert(plant_ui::colours::Profile::builtin(
            plant_ui::ColourScheme::Engineering,
        ));
        fs::write(&busy, b"writer").unwrap();
        assert!(save_file(&path, &s, &mut a).is_err());
        assert_eq!(fs::read(&busy).unwrap(), b"writer");
        fs::remove_file(&busy).unwrap();
        save_file(&path, &s, &mut a).unwrap();
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            "(e3d_background:false)"
        );
        assert!(
            save_file(&path, &Settings::default(), &mut b)
                .unwrap_err()
                .to_string()
                .contains("其他窗口")
        );
        assert_eq!(load_file(&path, &mut b).unwrap().unwrap(), s);
        s.viewport_stats = true;
        save_file(&path, &s, &mut a).unwrap();
        assert_eq!(load_file(&path, &mut b).unwrap().unwrap(), s);
        assert!(!busy.exists());
    }
}
