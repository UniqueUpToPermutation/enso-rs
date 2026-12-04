// Lit by the scene's lights (`Light` components), with bumps along the
// mesh's tangents. Uses the contract every shader gets: `enso_light_count()`,
// `enso_light(i)` (an `EnsoLight`), and `VertexIn.tangent`.
// (enso-visual's `lights` example has the same shader.)

struct Material {
    bumps: f32,  // how many ridges across u's 0..1
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) color: vec4<f32>,
};

@vertex
fn vs_main(v: VertexIn, i: InstanceIn) -> VsOut {
    let model = instance_model(i);
    let world = model * vec4<f32>(v.position, 1.0);
    var out: VsOut;
    out.clip = globals.view_proj * world;
    out.world_position = world.xyz;
    out.normal = normalize((model * vec4<f32>(v.normal, 0.0)).xyz);
    out.tangent = vec4<f32>(normalize((model * vec4<f32>(v.tangent.xyz, 0.0)).xyz), v.tangent.w);
    out.uv = v.uv;
    out.color = i.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // The tangent frame: tangent along u, bitangent along v.
    let n = normalize(in.normal);
    let t = normalize(in.tangent.xyz - n * dot(n, in.tangent.xyz));
    let b = cross(n, t) * select(-1.0, 1.0, in.tangent.w >= 0.0);

    // Ridges across u (a height of sin(u)): the normal tilts along the
    // tangent only, so wrong tangents would light the ridges wrongly.
    let k = material.bumps * 6.2831853;
    let slope = cos(in.uv.x * k) * 0.6;
    let normal = normalize(n - t * slope);

    let to_eye = normalize(globals.camera_position.xyz - in.world_position);
    var light = vec3<f32>(0.02);
    for (var i = 0u; i < enso_light_count(); i += 1u) {
        let l = enso_light(i);
        var dir = -l.direction;
        var fade = 1.0;
        if l.kind == 1u {
            let to_light = l.position - in.world_position;
            let d = length(to_light);
            dir = to_light / d;
            let edge = saturate(1.0 - pow(d / l.range, 4.0));
            fade = edge * edge / (d * d + 1.0);
        }
        let diffuse = max(dot(normal, dir), 0.0);
        let specular = pow(max(dot(normal, normalize(dir + to_eye)), 0.0), 48.0) * 0.5;
        light += l.color * l.intensity * fade * (diffuse + specular);
    }
    return vec4<f32>(in.color.rgb * light, 1.0);
}
