//! Shader descriptions, composition and error-tolerant compilation.
//!
//! A user shader (an [`enso_asset::Shader`], its kind saying which pass it
//! is for) is never compiled on its own. It is glued together as:
//!
//! ```text
//!   GLOBALS_WGSL           (shared by every kind: group 0)
//! + MATERIAL_WGSL          (the material: group 1)
//! + <the kind's prelude>   (its pass's contract: vertex inputs, helpers)
//! + <its default vertex>   (`VsOut`, `vs_main`: if the source has no vs_main)
//! + <user source>          (vs_main / fs_main, generated from a material)
//! ```
//!
//! Compilation errors are *returned*, not panicked on: GpuUploader logs them
//! and a shader replaced by a broken one keeps its previous backend.

use std::sync::Arc;

use enso_asset::{BlendMode, ShaderKind};

use crate::{
    RenderContext, RenderError,
    backend::ShaderBackend,
    params::{ParamLayout, declares_struct},
    skinned_mesh, sky, sprite, static_mesh, text,
};

/// Frame-wide uniforms, bound at `@group(0)` for every kind of shader.
/// Must match `GlobalsUniform` in `context.rs` byte for byte.
pub const GLOBALS_WGSL: &str = r#"
// ---- enso globals (group 0) ----
struct Globals {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,  // clip space -> world space
    view: mat4x4<f32>,           // world space -> view space; its rows are the camera's right/up/back
    camera_position: vec4<f32>,  // xyz = eye position
    resolution: vec2<f32>,       // render target size in pixels
    time: f32,                   // simulation time, seconds
    delta_time: f32,             // time since the previous rendered frame
};
@group(0) @binding(0) var<uniform> globals: Globals;

// The scene's lights (`Light` components): the first 16, directional first.
struct EnsoLight {
    position: vec3<f32>,   // a point light's
    kind: u32,             // 0: directional, 1: point
    color: vec3<f32>,      // linear RGB
    intensity: f32,
    direction: vec3<f32>,  // where a directional light shines, length 1
    range: f32,            // a point light's reach
};
struct EnsoLights {
    count: u32,
    lights: array<EnsoLight, 16>,
};
@group(0) @binding(1) var<uniform> enso_lights: EnsoLights;

fn enso_light_count() -> u32 {
    return min(enso_lights.count, 16u);
}

fn enso_light(i: u32) -> EnsoLight {
    return enso_lights.lights[i];
}
"#;

/// The material WGSL contract, included in every shader (`@group(1)`).
pub(crate) const MATERIAL_WGSL: &str = include_str!("material.wgsl");

/// `GLOBALS_WGSL` + each of `parts` + the user's source.
pub(crate) fn compose(parts: &[&str], user_source: &str) -> String {
    let mut out = String::from(GLOBALS_WGSL);
    for part in parts {
        out.push_str(part);
    }
    out.push_str("\n// ---- user shader ----\n");
    out.push_str(user_source);
    out
}

/// [`compose`], plus an empty placeholder for each struct in `structs` the
/// user's shader doesn't declare (preludes refer to them).
pub(crate) fn compose_with_structs(parts: &[&str], user_source: &str, structs: &[&str]) -> String {
    let mut out = compose(parts, user_source);
    for &name in structs {
        if !declares_struct(user_source, name) {
            out.push_str(&format!(
                "\n// (no `struct {name}` declared: empty placeholder)\nstruct {name} {{ _unused: vec4<f32> }};\n"
            ));
        }
    }
    out
}

/// Whether `source` uses the identifier `word` outside `//` comments.
/// Errs towards `true` (e.g. inside `/* */` comments), so it is safe for
/// "is this feature *not* used?" checks.
pub(crate) fn mentions(source: &str, word: &str) -> bool {
    source.lines().any(|line| {
        let code = line.split("//").next().unwrap_or("");
        code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == word)
    })
}

/// Read the parameter struct bound at `@group(group) @binding(0)` from a
/// composed shader source.
pub(crate) fn reflect_params(label: &str, source: &str, group: u32) -> Result<ParamLayout, RenderError> {
    ParamLayout::reflect(source, group, 0).map_err(|message| RenderError::ShaderParams { label: label.to_owned(), message })
}

/// Run `build` while capturing wgpu validation errors, returning them as a
/// [`RenderError::ShaderCompile`] instead of letting wgpu's default handler
/// panic.
pub(crate) fn capture_errors<T>(device: &wgpu::Device, label: &str, build: impl FnOnce() -> T) -> Result<T, RenderError> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = build();
    match pollster::block_on(scope.pop()) {
        None => Ok(value),
        Some(err) => Err(RenderError::ShaderCompile { label: label.to_owned(), message: err.to_string() }),
    }
}

/// The bind group of `struct Instance` blocks for `kind` (none for the sky).
pub(crate) fn instance_group(kind: ShaderKind) -> Option<u32> {
    match kind {
        ShaderKind::Sky => None,
        ShaderKind::Mesh | ShaderKind::Sprite => Some(2),
        ShaderKind::Skinned | ShaderKind::Text => Some(3),
    }
}

/// The whole module a shader of `kind` with WGSL `source` compiles as: the
/// globals, the material contract, the kind's prelude, the source, and
/// placeholders for the `Material` / `Instance` structs it doesn't declare.
/// A source without a `vs_main` (a material without a vertex graph) gets
/// the kind's default vertex stage (`DEFAULT_VERTEX`: `struct VsOut` and
/// `vs_main`); the sky's vertex stage is always its prelude's.
pub fn compose_shader(kind: ShaderKind, source: &str) -> String {
    match kind {
        ShaderKind::Sky => compose_with_structs(&[MATERIAL_WGSL, sky::PRELUDE], source, &["Material"]),
        _ => {
            let (prelude, vertex) = match kind {
                ShaderKind::Mesh => (static_mesh::PRELUDE, static_mesh::DEFAULT_VERTEX),
                ShaderKind::Skinned => (skinned_mesh::PRELUDE, skinned_mesh::DEFAULT_VERTEX),
                ShaderKind::Sprite => (sprite::PRELUDE, sprite::DEFAULT_VERTEX),
                _ => (text::PRELUDE, text::DEFAULT_VERTEX),
            };
            let parts: &[&str] =
                if mentions(source, "vs_main") { &[MATERIAL_WGSL, prelude] } else { &[MATERIAL_WGSL, prelude, vertex] };
            compose_with_structs(parts, source, &["Material", "Instance"])
        }
    }
}

/// Compile the user's WGSL `source` as a shader of `kind`: glued to the
/// globals, the material contract and the kind's prelude, its parameter
/// structs reflected, its module made, and one pipeline built to check
/// it links (entry points, inputs). Errors are returned, never panicked on.
pub(crate) fn build_shader(
    ctx: &RenderContext,
    kind: ShaderKind,
    label: &str,
    source: &str,
) -> Result<ShaderBackend, RenderError> {
    let composed = compose_shader(kind, source);
    let material_layout = Arc::new(reflect_params(label, &composed, crate::context::MATERIAL_GROUP)?);
    let instance_layout = Arc::new(match instance_group(kind) {
        Some(group) => reflect_params(label, &composed, group)?,
        None => ParamLayout::empty(),
    });
    let device = &ctx.gpu.device;
    let module = capture_errors(device, label, || {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(composed.as_str().into()),
        })
    })?;
    let backend = ShaderBackend {
        kind,
        label: label.into(),
        module,
        material_layout,
        instance_layout,
        discards: mentions(source, "discard"),
    };
    pipeline(ctx, &backend, BlendMode::Opaque, false)?;
    Ok(backend)
}

/// The pipeline drawing `shader` with `blend` (and back faces too, if
/// `double_sided`; sprites and text always are, the sky ignores both).
pub(crate) fn pipeline(
    ctx: &RenderContext,
    shader: &ShaderBackend,
    blend: BlendMode,
    double_sided: bool,
) -> Result<wgpu::RenderPipeline, RenderError> {
    let device = &ctx.gpu.device;
    let layout = ctx.pipeline_layout(shader.kind);
    let label = &*shader.label;
    if shader.kind == ShaderKind::Sky {
        return capture_errors(device, label, || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader.module,
                    entry_point: Some("sky_vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[], // positions come from @builtin(vertex_index)
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                // The pass has a depth buffer, so the pipeline must declare
                // it, but the sky neither tests against nor writes depth:
                // it is drawn first and everything else lands on top.
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: ctx.depth_format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader.module,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: ctx.color_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
    }

    let (buffers, double_sided): (&[Option<wgpu::VertexBufferLayout<'static>>], bool) = match shader.kind {
        ShaderKind::Mesh => (&static_mesh::VERTEX_BUFFERS, double_sided),
        ShaderKind::Skinned => (&skinned_mesh::VERTEX_BUFFERS, double_sided),
        // Fixed sprites can be seen from behind; billboards never need culling.
        ShaderKind::Sprite => (&sprite::VERTEX_BUFFERS, true),
        // Glyph quads must be visible from behind too (text spinning in 3D).
        _ => (&text::VERTEX_BUFFERS, true),
    };
    let blend_state = match blend {
        BlendMode::Opaque => wgpu::BlendState::REPLACE,
        BlendMode::Alpha => wgpu::BlendState::ALPHA_BLENDING,
        BlendMode::Additive => {
            let add = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            wgpu::BlendState { color: add, alpha: add }
        }
    };
    capture_errors(device, label, || {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &shader.module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: (!double_sided).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: ctx.depth_format,
                depth_write_enabled: Some(blend == BlendMode::Opaque),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader.module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ctx.color_format,
                    blend: Some(blend_state),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::mentions;

    #[test]
    fn mentions_finds_words_outside_line_comments() {
        assert!(mentions("if x < 0.0 { discard; }", "discard"));
        assert!(!mentions("let y = 1.0; // we never discard", "discard"));
        assert!(!mentions("let discarded = 1.0;", "discard"));
        // Inside block comments it errs towards "yes", the safe answer.
        assert!(mentions("/* discard */", "discard"));
    }
}
