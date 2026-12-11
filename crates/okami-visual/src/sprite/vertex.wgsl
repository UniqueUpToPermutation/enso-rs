// The default vertex stage of sprites: what a material without a vertex
// graph (no `offset`, `normal` or `interpolate`) draws with. The material
// compiler writes only its `fs_main`, which reads this `VsOut`; a material
// with a vertex graph gets a generated `vs_main` writing the same fields
// first (okami-asset graph/wgsl.rs), then its own.

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) @interpolate(flat) param_slot: u32,
    @location(5) @interpolate(flat) entity: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, sprite: SpriteIn) -> VsOut {
    let corner = sprite_corner(vertex, sprite);
    var out: VsOut;
    out.clip = globals.view_proj * vec4<f32>(corner.world_position, 1.0);
    out.world_position = corner.world_position;
    out.world_normal = corner.normal;
    out.uv = corner.uv;
    out.color = sprite.color;
    out.param_slot = sprite.param_slot;
    out.entity = sprite.entity;
    return out;
}
