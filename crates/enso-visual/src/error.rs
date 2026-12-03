use crate::params::ParamKind;

/// What can go wrong building a shader, checking a parameter or reading
/// pixels back.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("shader `{label}` failed to compile:\n{message}")]
    ShaderCompile { label: String, message: String },

    #[error("shader `{label}` has an unsupported parameter struct: {message}")]
    ShaderParams { label: String, message: String },

    #[error("no parameter `{name}`; available: {available}")]
    UnknownParam { name: String, available: String },

    #[error("parameter `{name}` is {found:?}, not {expected:?}")]
    ParamKindMismatch { name: String, expected: ParamKind, found: ParamKind },

    #[error("failed to read pixels back from the GPU: {0}")]
    Readback(String),
}
