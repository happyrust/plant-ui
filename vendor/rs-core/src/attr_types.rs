use std::collections::HashMap;
use std::sync::OnceLock;

use e3d_attlib::{
    AttrSemantics, bundled_attr_semantics_entries, db1_dehash,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrSemanticType {
    Bool,
    BoolArray,
    Int,
    IntArray,
    Double,
    DoubleArray,
    String,
    StringArray,
    Word,
    WordArray,
    Vec3,
    Element,
    ElementArray,
}

impl AttrSemanticType {
    pub fn from_semantics(sem: AttrSemantics) -> Option<Self> {
        Some(match sem.logical_type {
            1 | 10 | 12 => {
                if sem.is_array() {
                    Self::IntArray
                } else {
                    Self::Int
                }
            }
            2 => {
                if sem.is_array() {
                    Self::DoubleArray
                } else {
                    Self::Double
                }
            }
            3 => {
                if sem.is_array() {
                    Self::BoolArray
                } else {
                    Self::Bool
                }
            }
            4 => {
                if sem.db_type == 1 && sem.is_angle() {
                    Self::Double
                } else {
                    Self::String
                }
            }
            5 => {
                if sem.is_array() {
                    Self::ElementArray
                } else {
                    Self::Element
                }
            }
            6 => {
                if sem.is_array() {
                    Self::WordArray
                } else {
                    Self::Word
                }
            }
            7 | 8 | 9 => {
                if sem.size == 3 {
                    Self::Vec3
                } else {
                    Self::DoubleArray
                }
            }
            11 => Self::StringArray,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "BoolType",
            Self::BoolArray => "BoolArrayType",
            Self::Int => "IntegerType",
            Self::IntArray => "IntArrayType",
            Self::Double => "DoubleType",
            Self::DoubleArray => "DoubleArrayType",
            Self::String => "StringType",
            Self::StringArray => "StringArrayType",
            Self::Word => "WordType",
            Self::WordArray => "WordArrayType",
            Self::Vec3 => "Vec3Type",
            Self::Element => "ElementType",
            Self::ElementArray => "RefU64Array",
        }
    }

    pub fn is_reference(self) -> bool {
        matches!(self, Self::Element | Self::ElementArray)
    }
}

static ATTR_SEMANTICS: OnceLock<HashMap<String, AttrSemantics>> = OnceLock::new();
static ATTR_TYPES: OnceLock<HashMap<String, AttrSemanticType>> = OnceLock::new();

fn lookup_in_map<T: Copy>(map: &'static HashMap<String, T>, name: &str) -> Option<T> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.bytes().all(|b| !b.is_ascii_lowercase()) {
        map.get(trimmed).copied()
    } else {
        map.get(&trimmed.to_ascii_uppercase()).copied()
    }
}

pub fn all_attr_semantics() -> &'static HashMap<String, AttrSemantics> {
    ATTR_SEMANTICS.get_or_init(|| {
        bundled_attr_semantics_entries()
            .iter()
            .filter_map(|sem| db1_dehash(sem.hash).map(|name| (name, *sem)))
            .collect()
    })
}

pub fn lookup_attr_semantics(name: &str) -> Option<AttrSemantics> {
    lookup_in_map(all_attr_semantics(), name)
}

pub fn all_attr_types() -> &'static HashMap<String, AttrSemanticType> {
    ATTR_TYPES.get_or_init(|| {
        all_attr_semantics()
            .iter()
            .filter_map(|(name, sem)| {
                AttrSemanticType::from_semantics(*sem).map(|ty| (name.clone(), ty))
            })
            .collect()
    })
}

pub fn lookup_attr_type(name: &str) -> Option<AttrSemanticType> {
    lookup_in_map(all_attr_types(), name)
}

pub fn is_reference_attr(name: &str) -> bool {
    lookup_attr_type(name).is_some_and(AttrSemanticType::is_reference)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn attlib_attr_types_covers_core_semantics_and_references() {
        let all = all_attr_types();
        assert!(all.len() > 4_000, "e3d-attlib 只解出 {} 条", all.len());

        assert_eq!(lookup_attr_type("POS"), Some(AttrSemanticType::Vec3));
        assert_eq!(lookup_attr_type(" pos "), Some(AttrSemanticType::Vec3));
        assert_eq!(lookup_attr_type("ORI"), Some(AttrSemanticType::Vec3));
        assert_eq!(lookup_attr_type("ITPS"), Some(AttrSemanticType::Vec3));
        assert_eq!(lookup_attr_type("XYPS"), Some(AttrSemanticType::DoubleArray));
        assert_eq!(lookup_attr_type("DESP"), Some(AttrSemanticType::DoubleArray));
        assert_eq!(lookup_attr_type("PARA"), Some(AttrSemanticType::DoubleArray));

        for name in ["CRFA", "CFRA", "ROUTND", "RAWREF"] {
            assert_eq!(lookup_attr_type(name), Some(AttrSemanticType::ElementArray), "{name}");
        }
        for name in ["SPRE", "CATR", "OWNER", "DETR"] {
            assert!(is_reference_attr(name), "{name} 应判定为引用属性");
        }
        for name in ["NAME", "DESC", "POS", "PURP", "CACHID"] {
            assert!(!is_reference_attr(name), "{name} 不应判定为引用属性");
        }
        assert_eq!(lookup_attr_type("PURP"), Some(AttrSemanticType::Word));
        assert_eq!(lookup_attr_type("JUSL"), Some(AttrSemanticType::Word));
        assert_eq!(lookup_attr_type("DTYP"), Some(AttrSemanticType::Word));
        assert_eq!(lookup_attr_type("BITE"), Some(AttrSemanticType::WordArray));
        assert_eq!(lookup_attr_type("ALIGN"), Some(AttrSemanticType::String));
        assert_eq!(lookup_attr_type("PXBS"), Some(AttrSemanticType::Double));
        assert_eq!(lookup_attr_type("CRCY"), Some(AttrSemanticType::Int));
        assert_eq!(lookup_attr_type("CACHID"), Some(AttrSemanticType::Int));
        assert_eq!(lookup_attr_type("CPSDAT"), Some(AttrSemanticType::IntArray));
        assert_eq!(lookup_attr_type("DIAM"), Some(AttrSemanticType::Double));
        assert_eq!(lookup_attr_type("LOCK"), Some(AttrSemanticType::Bool));
    }

    #[test]
    fn all_attr_info_is_retired() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(!manifest_dir.join(concat!("all_attr_info", ".json")).exists());
        assert!(!manifest_dir.join(concat!("all_attr_info", ".bin")).exists());
        assert!(!manifest_dir.join(concat!("resource/dict/", "attr_types", ".json")).exists());

        let forbidden = [
            concat!("all_attr_info", ".json"),
            concat!("all_attr_info", ".bin"),
            concat!("attr_types", ".json"),
            concat!("get_default_pdms_db_", "info"),
            concat!("ATTR_INFO_", "MAP"),
            concat!("AttInfo", "Map"),
            concat!("fill_explicit_default_", "values"),
            concat!("get_all_types_", "has"),
            concat!("get_all_types_as_sql_", "string"),
        ];
        let mut files = Vec::new();
        collect_rs_files(&manifest_dir.join("src"), &mut files);
        for file in files {
            let content = std::fs::read_to_string(&file).expect("read rs file");
            for needle in forbidden {
                assert!(
                    !content.contains(needle),
                    "{} still mentions {needle}",
                    file.display()
                );
            }
        }
    }
}
