// The default vertex stage of text: what a material without a vertex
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
    @location(5) @interpolate(flat) glyph: f32,
    @location(6) @interpolate(flat) entity: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, glyph: GlyphIn) -> VsOut {
    let corner = glyph_corner(vertex, glyph);
    let model = instance_model(glyph);
    let world = model * vec4<f32>(corner.position, 0.0, 1.0);
    var out: VsOut;
    out.clip = globals.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = normalize(model[2].xyz);
    out.uv = corner.uv;
    out.color = glyph.color;
    out.param_slot = glyph.param_slot;
    out.entity = glyph.entity;
    out.glyph = f32(glyph.index);
    return out;
}
