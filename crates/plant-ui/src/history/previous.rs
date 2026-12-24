use super::*;

#[derive(Default, Debug, Clone)]
pub enum OutlineState {
    #[default]
    None,
    Loading,
    Ready(PreviousOutline),
    MissingGeometry,
    NeedsConfirmation,
    Unavailable,
}

#[derive(Debug, Clone)]
pub struct PreviousOutline {
    scene: u64,
    selected: Id,
    frame: Arc<Frame>,
}

impl Change {
    pub fn removed(&self) -> bool {
        matches!(self.kind.as_str(), "deleted" | "tombstone" | "left")
    }
}

impl Frame {
    pub fn immediately_precedes(&self, current: &Frame) -> bool {
        current.tree.previous == Some(self.sesno())
            && self.manifest.root == current.manifest.root
            && self.scope == current.scope
            && self.manifest.pin.dbnum == current.manifest.pin.dbnum
            && self.manifest.pin.revision == current.manifest.pin.revision
    }

    pub fn geometry_for(&self, id: Id) -> impl Iterator<Item = &Primitive> {
        self.objects()
            .filter(move |p| p.id == id || p.unit == id || p.ancestors.contains(&id))
    }
}

impl PreviousOutline {
    pub fn key(&self) -> (u64, Id, u32) {
        (self.scene, self.selected, self.frame.sesno())
    }
    pub fn objects(&self) -> impl Iterator<Item = &Primitive> {
        self.frame.geometry_for(self.selected)
    }
}

impl OutlineState {
    pub fn resolve(scene: &Scene, selected: Id, previous: Arc<Frame>) -> Self {
        let Some(change) = scene
            .b
            .tree
            .changes
            .iter()
            .find(|c| c.refno == selected && c.removed())
        else {
            return Self::None;
        };
        if scene.a.is_some() {
            return Self::None;
        }
        if !previous.immediately_precedes(&scene.b) {
            return Self::Unavailable;
        }
        if let Some(db) = change
            .source_dbnum
            .filter(|db| *db != scene.b.manifest.pin.dbnum)
        {
            let Some(source) = scene.b.tree.previous_sources.get(&db) else {
                return Self::Unavailable;
            };
            let before = previous
                .tree
                .sources
                .get(&db)
                .or_else(|| previous.manifest.source(Some(db)));
            if before != Some(source) || source.dbnum != db {
                return Self::Unavailable;
            }
        }
        if previous.geometry_for(selected).next().is_none() {
            return Self::MissingGeometry;
        }
        Self::Ready(PreviousOutline {
            scene: scene.id,
            selected,
            frame: previous,
        })
    }

    pub fn ready(&self) -> Option<&PreviousOutline> {
        if let Self::Ready(outline) = self {
            Some(outline)
        } else {
            None
        }
    }
    pub fn message(&self) -> Option<&'static str> {
        match self {
            Self::None | Self::Ready(_) => None,
            Self::Loading => Some("正在读取删除前的几何…"),
            Self::MissingGeometry => Some("前次保存没有该构件的可显示几何。"),
            Self::NeedsConfirmation => Some("前次保存范围较大，请用「查看变更前」确认加载。"),
            Self::Unavailable => Some("变更前几何暂不可用，可打开前后对比重试。"),
        }
    }
}
