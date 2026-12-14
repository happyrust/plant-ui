use dashmap::DashMap;
use dashmap::mapref::one::Ref;
use parry3d::bounding_volume::Aabb;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::types::*;

pub const CACHE_SLED_NAME: &'static str = "cache.rdb";

pub trait BytesTrait: Sized + Serialize + DeserializeOwned {
    fn to_bytes(&self) -> anyhow::Result<Vec<u8>> {
        Ok(bincode::serialize(&self)?)
    }
    fn from_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        Ok(bincode::deserialize(bytes)?)
    }
}

impl BytesTrait for Aabb {}

#[derive(Clone, Debug)]
pub struct CacheMgr<T: Clone + Serialize + DeserializeOwned> {
    name: String,
    map: DashMap<RefU64, T>,
}

impl<T: Clone + Serialize + DeserializeOwned> CacheMgr<T> {
    pub fn new(name: &str, _save_to_redb: bool) -> Self {
        Self {
            name: name.to_string(),
            map: Default::default(),
        }
    }

    pub fn save_to_file(&self, _path: &str) -> anyhow::Result<bool> {
        Ok(true)
    }

    pub fn load_map_from_file(&self, _path: &str) -> anyhow::Result<bool> {
        Ok(true)
    }

    pub fn use_redb(&self) -> bool {
        false
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[inline]
    pub fn get(&self, k: &RefU64) -> Option<Ref<'_, RefU64, T>> {
        self.map.get(k)
    }

    #[inline]
    pub fn insert(&self, k: RefU64, value: &T) -> anyhow::Result<()> {
        self.map.insert(k, value.clone());
        Ok(())
    }

    #[inline]
    pub fn contains_key(&self, k: &RefU64) -> bool {
        self.map.contains_key(k)
    }
}
