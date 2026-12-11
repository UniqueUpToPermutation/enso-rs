//! Tangents (docs/design/materials.md §8): the direction in which a
//! mesh's texture `u` grows, across its surface, so a normal map (whose
//! colours are directions in that frame) can be turned into world space.
//!
//! A tangent is a `vec4`: `xyz`, the tangent (length 1, perpendicular to
//! the normal), and `w`, ±1, the bitangent's handedness: the direction `v`
//! grows is `cross(normal, tangent.xyz) * w`. That's glTF's convention,
//! and MikkTSpace's frame per vertex.
//!
//! [`tangents`] computes them the classic way (Lengyel): each triangle's
//! `u` and `v` directions, from its edges and their UV differences, summed
//! per vertex (larger triangles count more), then made perpendicular to
//! the normal. That's what MikkTSpace does too, except where it splits
//! vertices that sit on a UV mirror seam; an importer reading baked normal
//! maps may want MikkTSpace itself later.

use glam::{Vec2, Vec3};

/// The tangent of each vertex, from its `positions`, `normals`, `uvs`
/// (one each per vertex) and triangles (`indices`, by threes). A vertex
/// whose triangles give no direction (no UV change, or none at all) gets
/// one perpendicular to its normal, with `w` = 1.
pub fn tangents(positions: &[Vec3], normals: &[Vec3], uvs: &[Vec2], indices: &[u32]) -> Vec<[f32; 4]> {
    let n = positions.len();
    let mut along_u = vec![Vec3::ZERO; n];
    let mut along_v = vec![Vec3::ZERO; n];
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|i| i as usize);
        if a >= n || b >= n || c >= n {
            continue;
        }
        let (e1, e2) = (positions[b] - positions[a], positions[c] - positions[a]);
        let (d1, d2) = (uvs[b] - uvs[a], uvs[c] - uvs[a]);
        // Solve e1 = d1.x U + d1.y V, e2 = d2.x U + d2.y V for U and V
        // (dP/du, dP/dv); `det` scales with the triangle's UV area.
        let det = d1.x * d2.y - d2.x * d1.y;
        if det.abs() < 1e-12 {
            continue;
        }
        // Not dividing by `det` keeps the area weighting but its sign
        // matters: multiply by it instead (same direction, area-weighted).
        let sign = det.signum();
        let u = (e1 * d2.y - e2 * d1.y) * sign;
        let v = (e2 * d1.x - e1 * d2.x) * sign;
        for i in [a, b, c] {
            along_u[i] += u;
            along_v[i] += v;
        }
    }
    (0..n)
        .map(|i| {
            let normal = normals[i].normalize_or(Vec3::Y);
            // Gram-Schmidt: the u direction, without its part along the normal.
            let t = along_u[i] - normal * normal.dot(along_u[i]);
            let t = if t.length_squared() > 1e-20 { t.normalize() } else { normal.any_orthonormal_vector() };
            let w = if normal.cross(t).dot(along_v[i]) < 0.0 { -1.0 } else { 1.0 };
            [t.x, t.y, t.z, w]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_quads_tangent_follows_u_and_its_bitangent_v() {
        // u grows along +X, v along -Y (texture rows run down), facing +Z.
        let positions =
            [Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 0.0), Vec3::new(0.0, 1.0, 0.0)];
        let uvs = [Vec2::new(0.0, 1.0), Vec2::new(1.0, 1.0), Vec2::new(1.0, 0.0), Vec2::new(0.0, 0.0)];
        let normals = [Vec3::Z; 4];
        for t in tangents(&positions, &normals, &uvs, &[0, 1, 2, 0, 2, 3]) {
            assert!((Vec3::from_slice(&t[..3]) - Vec3::X).length() < 1e-5, "{t:?}");
            let bitangent = Vec3::Z.cross(Vec3::X) * t[3];
            assert!((bitangent - Vec3::NEG_Y).length() < 1e-5, "v grows down: w = {}", t[3]);
        }
        // Mirrored in u: the tangent flips, the bitangent doesn't.
        let mirrored = uvs.map(|uv| Vec2::new(1.0 - uv.x, uv.y));
        let t = tangents(&positions, &normals, &mirrored, &[0, 1, 2, 0, 2, 3])[0];
        assert!((Vec3::from_slice(&t[..3]) - Vec3::NEG_X).length() < 1e-5);
        assert!((Vec3::Z.cross(Vec3::NEG_X) * t[3] - Vec3::NEG_Y).length() < 1e-5);
    }

    #[test]
    fn without_uvs_a_tangent_is_still_perpendicular() {
        let t = tangents(&[Vec3::ZERO; 3], &[Vec3::Y; 3], &[Vec2::ZERO; 3], &[0, 1, 2]);
        for t in t {
            let t3 = Vec3::from_slice(&t[..3]);
            assert!((t3.length() - 1.0).abs() < 1e-5 && t3.dot(Vec3::Y).abs() < 1e-5 && t[3] == 1.0);
        }
    }
}
