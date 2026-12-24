use egui::{Context, Rect};
use std::collections::BTreeMap;

type Bounds = BTreeMap<String, [f32; 4]>;

fn key() -> egui::Id {
    egui::Id::unique("history-visible-controls")
}

pub fn begin(ctx: &Context) {
    ctx.data_mut(|data| data.insert_temp(key(), Bounds::new()));
}

pub fn take(ctx: &Context) -> Bounds {
    ctx.data_mut(|data| data.remove_temp::<Bounds>(key()))
        .unwrap_or_default()
}

pub(crate) fn mark(ctx: &Context, name: impl FnOnce() -> String, rect: Rect) {
    if !cfg!(any(test, target_arch = "wasm32")) || !rect.is_positive() {
        return;
    }
    ctx.data_mut(|data| {
        if let Some(mut bounds) = data.remove_temp::<Bounds>(key()) {
            bounds.insert(
                name(),
                [rect.left(), rect.top(), rect.width(), rect.height()],
            );
            data.insert_temp(key(), bounds);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_requires_explicit_activation_and_expires_each_frame() {
        let ctx = Context::default();
        let rect = Rect::from_min_size(egui::pos2(1., 3.), egui::vec2(5., 7.));
        mark(&ctx, || "hidden".into(), rect);
        assert!(take(&ctx).is_empty());
        begin(&ctx);
        mark(&ctx, || "menu".into(), rect);
        mark(&ctx, || "invisible".into(), Rect::NOTHING);
        let targets = take(&ctx);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets["menu"], [1., 3., 5., 7.]);
        assert!(take(&ctx).is_empty());
    }
}
