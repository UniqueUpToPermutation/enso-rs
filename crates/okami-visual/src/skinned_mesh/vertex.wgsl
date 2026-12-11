// The default vertex stage of skinned meshes: what a material without a vertex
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
    @location(5) position: vec3<f32>,
    @location(6) normal: vec3<f32>,
    @location(7) world_tangent: vec4<f32>,
    @location(8) @interpolate(flat) entity: u32,
};

@vertex
fn vs_main(v: SkinnedVertexIn, i: InstanceIn) -> VsOut {
    let model = instance_model(i) * skin_matrix(v, i);
    let world = model * vec4<f32>(v.position, 1.0);
    var out: VsOut;
    out.clip = globals.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = normalize((model * vec4<f32>(v.normal, 0.0)).xyz);
    out.uv = v.uv;
    out.color = i.color;
    out.param_slot = i.param_slot;
    out.entity = i.entity;
    out.position = v.position;
    out.normal = v.normal;
    out.world_tangent = vec4<f32>((model * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);
    return out;
}
