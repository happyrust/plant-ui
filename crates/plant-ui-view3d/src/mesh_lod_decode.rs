//! 浏览器精模与显示副本共用的受检三角网格读取，保持 PlantMesh 的原始坐标和拓扑。
//! 只读取索引、顶点、法线。截断文件或非有限数据返回 None。
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};

const ROOT_SIZE: usize = 60;

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

pub(super) fn decode(bytes: &[u8]) -> Option<Mesh> {
    let root = bytes.len().checked_sub(ROOT_SIZE)?;
    if !root.is_multiple_of(4) || bytes[root] > 1 {
        return None;
    }
    let section = |offset: usize, stride: usize| {
        let pos = root + offset;
        let start = pos.checked_add_signed(word(&bytes[pos..]) as i32 as isize)?;
        let len = word(&bytes[pos + 4..]) as usize;
        let end = start.checked_add(len.checked_mul(stride)?)?;
        (start.is_multiple_of(4) && len != 0 && end <= root).then(|| &bytes[start..end])
    };
    let indices = section(28, 4)?;
    let positions = section(36, 12)?;
    let normals = section(44, 12)?;
    if !indices.len().is_multiple_of(12) || normals.len() != positions.len() {
        return None;
    }
    let vec3s = |data: &[u8]| -> Option<Vec<[f32; 3]>> {
        data.as_chunks::<12>()
            .0
            .iter()
            .map(|v| {
                let xyz = [0, 4, 8].map(|i| f32::from_bits(word(&v[i..])));
                xyz.iter().all(|x| x.is_finite()).then_some(xyz)
            })
            .collect()
    };
    let count = positions.len() / 12;
    let indices = indices
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| word(v))
        .map(|index| ((index as usize) < count).then_some(index))
        .collect::<Option<Vec<_>>>()?;
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec3s(positions)?);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec3s(normals)?);
    mesh.insert_indices(Indices::U32(indices));
    Some(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aios_core::shape::pdms_shape::PlantMesh;
    use bevy::prelude::Vec3;

    #[test]
    fn published_layout_and_corrupt_copies() {
        let mut fine = PlantMesh {
            indices: vec![0, 1, 2],
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            normals: vec![Vec3::Z; 3],
            ..Default::default()
        };
        let archive = fine.ser_to_bytes();
        let mesh = decode(&archive).unwrap();
        assert_eq!(mesh.count_vertices(), 3);
        assert_eq!(mesh.indices().unwrap().len(), 3);
        for n in 0..archive.len() {
            assert!(decode(&archive[..n]).is_none());
        }
        fine.indices[2] = 3;
        assert!(decode(&fine.ser_to_bytes()).is_none());
        fine.indices[2] = 2;
        fine.normals[0].x = f32::NAN;
        assert!(decode(&fine.ser_to_bytes()).is_none());
        let mut broken = archive.clone();
        let root = broken.len() - ROOT_SIZE;
        broken[root + 36..root + 40].copy_from_slice(&i32::MIN.to_le_bytes());
        assert!(decode(&broken).is_none());
    }
}
