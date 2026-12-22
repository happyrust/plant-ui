//! 从渲染世界确认网格已准备好。只传递变化的资产 ID，不逐帧遍历整场。
use super::*;
use bevy::render::{
    mesh::RenderMesh,
    render_asset::{RenderAssetBytesPerFrameLimiter, RenderAssets},
};
use std::sync::{Arc, Mutex, atomic::Ordering};

#[derive(Default)]
struct Exchange {
    waiting: HashSet<AssetId<Mesh>>,
    arrived: Vec<AssetId<Mesh>>,
    bytes: usize,
}

#[derive(Resource, Default, Clone)]
struct Mailbox(Arc<Mutex<Exchange>>);

#[derive(Resource, Default)]
pub(super) struct Uploads {
    pub(super) prepared: HashSet<AssetId<Mesh>>,
    pub(super) arrived: Vec<AssetId<Mesh>>,
    pub(super) last_bytes: usize,
}
impl Uploads {
    pub(super) fn prepared(&self, id: AssetId<Mesh>) -> bool {
        self.prepared.contains(&id)
    }
}

pub(super) fn install(app: &mut App) {
    let mailbox = Mailbox::default();
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render.insert_resource(mailbox.clone()).add_systems(
        Render,
        publish.after(render_system).in_set(RenderSystems::Render),
    );
    app.insert_resource(mailbox)
        .init_resource::<Uploads>()
        .add_systems(Update, receive.before(load_models));
}

fn publish(
    meshes: Res<RenderAssets<RenderMesh>>,
    budget: Res<RenderAssetBytesPerFrameLimiter>,
    mailbox: Res<Mailbox>,
) {
    let mut exchange = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
    exchange.bytes = budget.bytes_written.load(Ordering::Relaxed);
    let Exchange {
        waiting, arrived, ..
    } = &mut *exchange;
    waiting.retain(|id| {
        if meshes.get(*id).is_some() {
            arrived.push(*id);
            false
        } else {
            true
        }
    });
}

fn receive(
    mut events: MessageReader<AssetEvent<Mesh>>,
    mailbox: Res<Mailbox>,
    mut uploads: ResMut<Uploads>,
) {
    let mut exchange = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
    uploads.last_bytes = exchange.bytes;
    let Uploads {
        prepared, arrived, ..
    } = &mut *uploads;
    arrived.clear();
    std::mem::swap(arrived, &mut exchange.arrived);
    #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
    if !arrived.is_empty() {
        cpu_probe::mark("uploadReceipt");
    }
    prepared.extend(arrived.iter().copied());
    for event in events.read() {
        match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                prepared.remove(id);
                exchange.waiting.insert(*id);
            }
            AssetEvent::Removed { id } => {
                prepared.remove(id);
                exchange.waiting.remove(id);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_receipts_wake_once_and_expire_when_modified_or_removed() {
        let id = AssetId::<Mesh>::default();
        let mut app = App::new();
        app.add_message::<AssetEvent<Mesh>>()
            .init_resource::<Mailbox>()
            .init_resource::<Uploads>()
            .add_systems(Update, receive);
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Added { id });
        app.update();
        assert!(!app.world().resource::<Uploads>().prepared(id));
        let mailbox = app.world().resource::<Mailbox>().clone();
        {
            let mut x = mailbox.0.lock().unwrap();
            assert!(x.waiting.remove(&id));
            x.arrived.push(id);
        }
        app.update();
        assert_eq!(app.world().resource::<Uploads>().arrived, vec![id]);
        app.update();
        assert!(app.world().resource::<Uploads>().arrived.is_empty());
        assert!(app.world().resource::<Uploads>().prepared(id));
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Modified { id });
        app.update();
        assert!(!app.world().resource::<Uploads>().prepared(id));
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Removed { id });
        app.update();
        assert!(mailbox.0.lock().unwrap().waiting.is_empty());
    }
}
