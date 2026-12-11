// ---- okami debug drawing (after GLOBALS_WGSL) ----
//
// Points and lines are quads in screen pixels around their points, drawn
// instanced (six vertices each); triangles are plain. Every fragment's
// alpha fades over the last pixel of a line's or point's edge.

struct DebugOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    // Pixels from the middle (x across a line; x, y from a point's centre).
    // Linear in screen space: perspective-correct, a line whose ends are at
    // very different depths would fade early at its near end.
    @location(1) @interpolate(linear) offset: vec2<f32>,
    // Half the width of a line, the radius of a point (pixels); < 0: a triangle.
    @location(2) @interpolate(flat) half: f32,
    @location(3) @interpolate(flat) round: u32,
};

// Clip space -> pixels from the target's centre, and back.
fn to_pixels(clip: vec4<f32>) -> vec2<f32> {
    return clip.xy / clip.w * 0.5 * globals.resolution;
}
fn from_pixels(pixels: vec2<f32>, clip: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(pixels / (0.5 * globals.resolution) * clip.w, clip.z, clip.w);
}

// What's behind the eye can't be drawn: a quad off the target.
const NOWHERE: vec4<f32> = vec4<f32>(2.0, 2.0, 2.0, 1.0);
const NEAR_W: f32 = 1e-4;

// The six corners of a quad: (0 or 1 along it, -1 or 1 across).
fn corner(vertex: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    return corners[vertex];
}

struct TriangleIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn triangle_vs(v: TriangleIn) -> DebugOut {
    var out: DebugOut;
    out.clip = globals.view_proj * vec4<f32>(v.position, 1.0);
    out.color = v.color;
    out.offset = vec2<f32>(0.0);
    out.half = -1.0;
    out.round = 0u;
    return out;
}

struct LineIn {
    @location(0) a: vec3<f32>,
    @location(1) width: f32,
    @location(2) b: vec3<f32>,
    @location(3) color: vec4<f32>,
};

@vertex
fn line_vs(@builtin(vertex_index) vertex: u32, line: LineIn) -> DebugOut {
    var out: DebugOut;
    out.color = line.color;
    out.half = line.width * 0.5;
    out.round = 0u;
    var a = globals.view_proj * vec4<f32>(line.a, 1.0);
    var b = globals.view_proj * vec4<f32>(line.b, 1.0);
    if a.w < NEAR_W && b.w < NEAR_W {
        out.clip = NOWHERE;
        return out;
    }
    // The part in front of the eye.
    if a.w < NEAR_W {
        a = mix(a, b, (NEAR_W - a.w) / (b.w - a.w));
    } else if b.w < NEAR_W {
        b = mix(b, a, (NEAR_W - b.w) / (a.w - b.w));
    }
    let pa = to_pixels(a);
    let pb = to_pixels(b);
    var along = pb - pa;
    along = select(vec2<f32>(1.0, 0.0), normalize(along), length(along) > 1e-6);
    let across = vec2<f32>(-along.y, along.x);
    let c = corner(vertex);
    // Out to the antialiased edge, and as far past each end (square caps).
    let reach = out.half + 1.0;
    let end = select(a, b, c.x > 0.5);
    let pixels = select(pa, pb, c.x > 0.5) + across * c.y * reach + along * (c.x * 2.0 - 1.0) * reach;
    out.clip = from_pixels(pixels, end);
    out.offset = vec2<f32>(c.y * reach, 0.0);
    return out;
}

struct PointIn {
    @location(0) position: vec3<f32>,
    @location(1) size: f32,
    @location(2) color: vec4<f32>,
};

@vertex
fn point_vs(@builtin(vertex_index) vertex: u32, point: PointIn) -> DebugOut {
    var out: DebugOut;
    out.color = point.color;
    // A negative size: a square (DebugLayer::square).
    out.half = abs(point.size) * 0.5;
    out.round = select(0u, 1u, point.size >= 0.0);
    let centre = globals.view_proj * vec4<f32>(point.position, 1.0);
    if centre.w < NEAR_W {
        out.clip = NOWHERE;
        return out;
    }
    let c = corner(vertex);
    let offset = vec2<f32>(c.x * 2.0 - 1.0, c.y) * (out.half + 1.0);
    out.clip = from_pixels(to_pixels(centre) + offset, centre);
    out.offset = offset;
    return out;
}

@fragment
fn debug_fs(in: DebugOut) -> @location(0) vec4<f32> {
    var color = in.color;
    if in.half >= 0.0 {
        // Round: from the centre; else the farther across (a line's y is 0).
        let distance = select(max(abs(in.offset.x), abs(in.offset.y)), length(in.offset), in.round == 1u);
        color.a *= clamp(in.half + 0.5 - distance, 0.0, 1.0);
    }
    return color;
}
