use std::error::Error;

use super::{float, invalid, put_float, put_word, PATCH_STRIDE, TERRAIN_STRIDE};

pub(super) const AREA_STRIDE: usize = 8;

#[derive(Default)]
pub(super) struct Patches {
    pub(super) vertices: Vec<u8>,
    pub(super) indices: Vec<u8>,
    pub(super) records: Vec<u8>,
    pub(super) areas: Vec<u8>,
}

impl Patches {
    pub(super) fn build(
        mesh: (&[u8], &[u32]),
        vertex_start: usize,
        index_start: usize,
        area_start: usize,
    ) -> Result<Self, Box<dyn Error>> {
        let (vertices, triangles) = mesh;
        let mut patches = Self::default();
        let mut remap = vec![u8::MAX; vertices.len() / TERRAIN_STRIDE];
        let mut source_ids = Vec::new();
        let mut local = Vec::new();
        let mut triangles = triangles.chunks_exact(3).peekable();
        while let Some(triangle) = triangles.next() {
            for &id in triangle {
                let slot = &mut remap[id as usize];
                if *slot == u8::MAX {
                    *slot = u8::try_from(source_ids.len())?;
                    source_ids.push(id);
                }
                local.push(*slot);
            }
            // Stock Steam terrain uses at most 252 triangles per patch, with byte-sized local indices.
            if local.len() < 252 * 3 && triangles.peek().is_some_and(|next| {
                source_ids.len() + next.iter().filter(|&&id| remap[id as usize] == u8::MAX).count() <= 255
            }) {
                continue;
            }
            let mut record = [0; PATCH_STRIDE];
            put_word(&mut record, 0, index_start + patches.indices.len())?;
            put_word(&mut record, 4, vertex_start + patches.vertices.len() / TERRAIN_STRIDE)?;
            put_word(&mut record, 8, area_start + patches.areas.len() / AREA_STRIDE)?;
            record[12..14].copy_from_slice(&u16::try_from(local.len())?.to_le_bytes());
            record[14] = u8::try_from(source_ids.len())?;
            let start = patches.vertices.len();
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for id in source_ids.drain(..) {
                remap[id as usize] = u8::MAX;
                let offset = id as usize * TERRAIN_STRIDE;
                let vertex = &vertices[offset..offset + TERRAIN_STRIDE];
                for axis in 0..3 {
                    let value = float(vertex, 4 * axis);
                    if !value.is_finite() {
                        return Err(invalid("non-finite clay vertex position").into());
                    }
                    min[axis] = min[axis].min(value);
                    max[axis] = max[axis].max(value);
                }
                patches.vertices.extend_from_slice(vertex);
            }
            for axis in 0..3 {
                put_float(&mut record, 16 + axis * 4, min[axis]);
                put_float(&mut record, 28 + axis * 4, max[axis]);
            }
            let areas = material_areas(&patches.vertices[start..], &local);
            record[15] = u8::try_from(areas.len())?;
            patches.areas.extend(areas.into_iter().flatten());
            patches.indices.append(&mut local);
            patches.records.extend(record);
        }
        Ok(patches)
    }
}

pub(super) fn material_areas(vertices: &[u8], indices: &[u8]) -> Vec<[u8; AREA_STRIDE]> {
    // An area covers every triangle having nonzero weight for its material, including overlaps.
    let mut areas = Vec::new();
    let mut by_material = [None; 256];
    for (triangle, local) in indices.chunks_exact(3).enumerate() {
        let triangle = triangle as u8;
        for &id in local {
            let vertex = &vertices[id as usize * TERRAIN_STRIDE..];
            for slot in 0..4 {
                if vertex[20 + slot] == 0 { continue; }
                let material = vertex[16 + slot];
                let index = by_material[material as usize].get_or_insert_with(|| {
                    let index = areas.len();
                    areas.push(([material, 0, 0, triangle, triangle, u8::MAX, 0, 0], [false; 255]));
                    index
                });
                let (area, seen) = &mut areas[*index];
                if area[1] == 0 || area[4] != triangle {
                    area[1] += 1;
                    area[4] = triangle;
                }
                // Count all vertices in contributing triangles, but bound only weighted vertices.
                area[5] = area[5].min(id);
                area[6] = area[6].max(id);
                for &vertex in local {
                    if !std::mem::replace(&mut seen[vertex as usize], true) {
                        area[2] += 1;
                    }
                }
            }
        }
    }
    let mut areas: Vec<_> = areas.into_iter().map(|(area, _)| area).collect();
    areas.sort_by_key(|area| (area[1], area[0]));
    areas
}
