// A lamp's bulb: its draw colour, bright, unlit (it is the light).

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) world_position: vec3<f32>,
};

@vertex
fn vs_main(v: VertexIn, i: InstanceIn) -> VsOut {
    let model = instance_model(i);
    let world = model * vec4<f32>(v.position, 1.0);
    var out: VsOut;
    out.clip = globals.view_proj * world;
    out.color = i.color;
    out.normal = normalize((model * vec4<f32>(v.normal, 0.0)).xyz);
    out.world_position = world.xyz;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Its colour, whiter where it faces the camera.
    let facing = abs(dot(normalize(in.normal), normalize(globals.camera_position.xyz - in.world_position)));
    return vec4<f32>(mix(in.color.rgb, vec3<f32>(1.0), pow(facing, 6.0) * 0.6), 1.0);
}
