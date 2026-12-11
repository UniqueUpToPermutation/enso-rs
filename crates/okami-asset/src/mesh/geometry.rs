//! CPU-side mesh data and a few procedural primitives.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

/// One vertex of a static mesh. Matches `VertexIn` in `prelude.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// The direction `u` grows in, and the bitangent's handedness in `w`
    /// (see [`tangents`](super::tangents)).
    pub tangent: [f32; 4],
}

impl Vertex {
    /// A vertex with a placeholder tangent (perpendicular to `normal`):
    /// [`MeshData::compute_tangents`] gives the real ones.
    pub fn new(position: Vec3, normal: Vec3, uv: Vec2) -> Self {
        let t = normal.normalize_or(Vec3::Y).any_orthonormal_vector();
        Self {
            position: position.to_array(),
            normal: normal.to_array(),
            uv: uv.to_array(),
            tangent: [t.x, t.y, t.z, 1.0],
        }
    }
}

/// Geometry on the CPU, before upload. Triangles are counter-clockwise when
/// seen from the front.
#[derive(Debug, Clone, Default)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    /// Every vertex's tangent, from the triangles' UVs
    /// ([`tangents`](super::tangents)). The primitives do it; call it on
    /// geometry of your own once its UVs are set.
    pub fn compute_tangents(&mut self) {
        let (positions, normals, uvs) = split(self.vertices.iter().map(|v| (v.position, v.normal, v.uv)));
        for (v, t) in self.vertices.iter_mut().zip(super::tangents(&positions, &normals, &uvs, &self.indices)) {
            v.tangent = t;
        }
    }

    /// A unit quad in the XY plane, facing +Z.
    pub fn quad(size: f32) -> Self {
        let mut m = Self::default();
        m.push_face(Vec3::Z, Vec3::Y, size * 0.5, Vec3::ZERO);
        m.compute_tangents();
        m
    }

    /// An axis-aligned cube centred on the origin. 24 vertices so each face
    /// has its own flat normal and full 0..1 UVs.
    pub fn cube(size: f32) -> Self {
        let h = size * 0.5;
        let mut m = Self::default();
        // (face normal, face "up" direction)
        for (n, up) in [
            (Vec3::X, Vec3::Y),
            (Vec3::NEG_X, Vec3::Y),
            (Vec3::Z, Vec3::Y),
            (Vec3::NEG_Z, Vec3::Y),
            (Vec3::Y, Vec3::NEG_Z),
            (Vec3::NEG_Y, Vec3::Z),
        ] {
            m.push_face(n, up, h, n * h);
        }
        m.compute_tangents();
        m
    }

    /// A UV sphere. `segments` around the equator, `rings` from pole to pole.
    pub fn uv_sphere(radius: f32, segments: u32, rings: u32) -> Self {
        let segments = segments.max(3);
        let rings = rings.max(2);
        let mut m = Self::default();

        for r in 0..=rings {
            let v = r as f32 / rings as f32;
            let theta = v * PI;
            for s in 0..=segments {
                let u = s as f32 / segments as f32;
                let phi = u * TAU;
                let n = Vec3::new(theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin());
                m.vertices.push(Vertex::new(n * radius, n, Vec2::new(u, v)));
            }
        }

        let stride = segments + 1;
        for r in 0..rings {
            for s in 0..segments {
                let a = r * stride + s;
                let b = a + stride;
                m.indices.extend_from_slice(&[a, a + 1, b, a + 1, b + 1, b]);
            }
        }
        m.compute_tangents();
        m
    }

    /// Append a square face with the given outward normal, centred at `center`.
    /// `up` must be perpendicular to `normal`; `half` is half the edge length.
    fn push_face(&mut self, normal: Vec3, up: Vec3, half: f32, center: Vec3) {
        // right x up = normal, so the corners below wind counter-clockwise
        // when viewed from the side the normal points to.
        let right = up.cross(normal);
        let base = self.vertices.len() as u32;
        let corners = [
            (-right - up, Vec2::new(0.0, 1.0)),
            (right - up, Vec2::new(1.0, 1.0)),
            (right + up, Vec2::new(1.0, 0.0)),
            (-right + up, Vec2::new(0.0, 0.0)),
        ];
        for (offset, uv) in corners {
            self.vertices.push(Vertex::new(center + offset * half, normal, uv));
        }
        self.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Positions, normals and UVs, apart (what [`tangents`](super::tangents) takes).
pub(super) fn split(
    vertices: impl Iterator<Item = ([f32; 3], [f32; 3], [f32; 2])>,
) -> (Vec<Vec3>, Vec<Vec3>, Vec<Vec2>) {
    let mut out = (Vec::new(), Vec::new(), Vec::new());
    for (p, n, uv) in vertices {
        out.0.push(Vec3::from(p));
        out.1.push(Vec3::from(n));
        out.2.push(Vec2::from(uv));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every triangle's winding should agree with its vertex normals,
    /// otherwise back-face culling would hide it.
    fn assert_outward_winding(mesh: &MeshData) {
        for tri in mesh.indices.chunks(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices[i as usize]);
            let (pa, pb, pc) = (Vec3::from(a.position), Vec3::from(b.position), Vec3::from(c.position));
            let face_normal = (pb - pa).cross(pc - pa);
            if face_normal.length_squared() < 1e-12 {
                continue; // degenerate triangle at a sphere pole
            }
            let vertex_normal = Vec3::from(a.normal) + Vec3::from(b.normal) + Vec3::from(c.normal);
            assert!(face_normal.dot(vertex_normal) > 0.0, "inward-facing triangle {tri:?}");
        }
    }

    #[test]
    fn cube_faces_point_outward() {
        let cube = MeshData::cube(1.0);
        assert_eq!(cube.vertices.len(), 24);
        assert_eq!(cube.indices.len(), 36);
        assert_outward_winding(&cube);
    }

    #[test]
    fn sphere_faces_point_outward() {
        assert_outward_winding(&MeshData::uv_sphere(1.0, 16, 8));
    }

    /// Every primitive's tangents: length 1, perpendicular to the normal,
    /// and along the direction u grows in (checked per triangle).
    #[test]
    fn primitives_have_tangents_along_u() {
        for mesh in [MeshData::quad(1.0), MeshData::cube(2.0), MeshData::uv_sphere(1.0, 16, 8)] {
            for v in &mesh.vertices {
                let (t, n) = (Vec3::from_slice(&v.tangent[..3]), Vec3::from(v.normal));
                assert!((t.length() - 1.0).abs() < 1e-4 && t.dot(n).abs() < 1e-4, "{v:?}");
                assert!(v.tangent[3].abs() == 1.0);
            }
            for tri in mesh.indices.chunks(3) {
                let [a, b] = [tri[0], tri[1]].map(|i| mesh.vertices[i as usize]);
                let (dp, du) = (Vec3::from(b.position) - Vec3::from(a.position), b.uv[0] - a.uv[0]);
                if du.abs() > 1e-4 && dp.length() > 1e-4 {
                    let t = Vec3::from_slice(&a.tangent[..3]);
                    assert!(t.dot(dp) * du > 0.0, "{tri:?}: u grows along the tangent");
                }
            }
        }
    }

    #[test]
    fn quad_faces_plus_z() {
        assert_outward_winding(&MeshData::quad(1.0));
    }
}
