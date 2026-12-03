// See-through lit surfaces: the instance colour's alpha is the opacity.
// Use with BlendMode::Alpha (and double-sided, to see the far side).
// Edit and save this file while the example runs.

struct Material {
    rim: f32,  // extra opacity where the surface is seen edge-on
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) world: vec3<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vs_main(v: VertexIn, i: InstanceIn) -> VsOut {
    let model = instance_model(i);
    let world = model * vec4<f32>(v.position, 1.0);
    var out: VsOut;
    out.clip = globals.view_proj * world;
    out.normal = normalize((model * vec4<f32>(v.normal, 0.0)).xyz);
    out.world = world.xyz;
    out.color = i.color;
    return out;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let n = select(-in.normal, in.normal, front);
    let to_eye = normalize(globals.camera_position.xyz - in.world);
    let light_dir = normalize(vec3<f32>(0.4, 1.0, 0.3));
    let diffuse = max(dot(n, light_dir), 0.0) * 0.6 + 0.4;
    let edge = 1.0 - abs(dot(n, to_eye));
    let alpha = clamp(in.color.a + material.rim * edge * edge, 0.0, 1.0);
    return vec4<f32>(in.color.rgb * diffuse, alpha);
}
