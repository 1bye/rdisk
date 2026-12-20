//! Bounded item lookup with shared small icon payloads and explicit GPU-asset eviction.

use rake::gpui::Image;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

const MAX_ENTRIES: usize = 512;
const MAX_ICON_BYTES: usize = 32 * 1024;

#[derive(Default)]
pub(crate) struct IconCache {
    entries: BTreeMap<String, Option<Arc<Image>>>,
    order: VecDeque<String>,
}

impl IconCache {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }
    pub fn get(&self, id: &str) -> Option<&Arc<Image>> {
        self.entries.get(id).and_then(Option::as_ref)
    }

    pub fn insert(&mut self, id: String, icon: Option<Arc<Image>>) -> Vec<Arc<Image>> {
        let mut removed = Vec::new();
        if let Some(Some(old)) = self.entries.remove(&id) {
            removed.push(old);
        }
        self.order.retain(|key| key != &id);
        // Cache misses too: inaccessible files must not trigger IO on every frame.
        let icon = icon
            .filter(|image| image.bytes.len() <= MAX_ICON_BYTES)
            .map(|image| {
                self.entries
                    .values()
                    .flatten()
                    .find(|cached| cached.id == image.id && cached.as_ref() == image.as_ref())
                    .cloned()
                    .unwrap_or(image)
            });
        self.order.push_back(id.clone());
        self.entries.insert(id, icon);
        while self.entries.len() > MAX_ENTRIES {
            if let Some(key) = self.order.pop_front()
                && let Some(Some(old)) = self.entries.remove(&key)
            {
                removed.push(old);
            }
        }
        self.unused(removed)
    }

    pub fn retain(&mut self, ids: &BTreeSet<&str>) -> Vec<Arc<Image>> {
        let mut removed = Vec::new();
        self.entries.retain(|id, icon| {
            if ids.contains(id.as_str()) {
                true
            } else {
                if let Some(icon) = icon {
                    removed.push(Arc::clone(icon));
                }
                false
            }
        });
        self.order.retain(|id| self.entries.contains_key(id));
        self.unused(removed)
    }

    fn unused(&self, removed: Vec<Arc<Image>>) -> Vec<Arc<Image>> {
        let live: BTreeSet<_> = self
            .entries
            .values()
            .flatten()
            .map(|image| image.id)
            .collect();
        removed
            .into_iter()
            .filter(|image| !live.contains(&image.id))
            .map(|image| (image.id, image))
            .collect::<BTreeMap<_, _>>()
            .into_values()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rake::gpui::ImageFormat;

    fn icon(bytes: Vec<u8>) -> Arc<Image> {
        Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
    }

    #[test]
    fn thousands_of_items_share_bounded_small_payloads() {
        let mut cache = IconCache::default();
        for index in 0..5000 {
            cache.insert(index.to_string(), Some(icon(vec![7; 1024])));
        }
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        assert!(!cache.contains("0"));
        assert!(Arc::ptr_eq(
            cache.get("4999").expect("latest"),
            cache.get("4998").expect("previous")
        ));
        cache.insert("oversized".into(), Some(icon(vec![0; MAX_ICON_BYTES + 1])));
        assert!(cache.contains("oversized"));
        assert!(
            cache.get("oversized").is_none(),
            "oversized or failed icons use the category fallback"
        );
    }

    #[test]
    fn assets_are_evicted_only_after_the_last_item_stops_using_them() {
        let mut cache = IconCache::default();
        let image = icon(vec![1; 32]);
        cache.insert("a".into(), Some(Arc::clone(&image)));
        cache.insert("b".into(), Some(Arc::clone(&image)));
        assert!(cache.retain(&BTreeSet::from(["b"])).is_empty());
        let removed = cache.retain(&BTreeSet::new());
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id, image.id);
    }
}
