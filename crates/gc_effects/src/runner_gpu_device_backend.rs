use gc_coreform::Term;

#[cfg(all(not(target_os = "wasi"), feature = "gpu-device-backend"))]
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub(crate) struct DeviceBackendError {
    pub code: String,
    pub message: String,
}

pub(crate) fn call_device_backend(
    runtime: &mut DeviceResourceRuntime,
    op: &str,
    payload: &Term,
) -> Result<Term, DeviceBackendError> {
    match canonical_device_op(op) {
        Some(DeviceOp::Submit(kind)) => device_submit_response(runtime, kind, op, payload),
        Some(DeviceOp::Create(kind)) => device_create_response(runtime, kind, op, payload),
        Some(DeviceOp::WriteBuffer) => device_write_buffer_response(runtime, op, payload),
        Some(DeviceOp::ReadBuffer) => device_read_buffer_response(runtime, op, payload),
        Some(DeviceOp::WriteTexture) => device_write_texture_response(runtime, op, payload),
        Some(DeviceOp::ReadTexture) => device_read_texture_response(runtime, op, payload),
        Some(DeviceOp::DestroyResource) => device_destroy_resource_response(runtime, op, payload),
        Some(DeviceOp::Limits) => device_limits_response(op),
        Some(DeviceOp::Features) => device_features_response(op),
        None => Err(DeviceBackendError {
            code: "gpu/device-backend-unsupported-op".to_string(),
            message: format!("device backend does not support op `{op}`"),
        }),
    }
}

#[cfg(all(not(target_os = "wasi"), feature = "gpu-device-backend"))]
#[derive(Debug, Clone)]
enum DeviceResourceState {
    Buffer(Vec<u8>),
    Texture(Vec<u8>),
    Opaque {
        kind: DeviceResourceKind,
        descriptor: Term,
    },
}

#[cfg(all(not(target_os = "wasi"), feature = "gpu-device-backend"))]
#[derive(Debug, Default)]
pub(crate) struct DeviceResourceRuntime {
    next_id: u64,
    resources: BTreeMap<String, DeviceResourceState>,
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
#[derive(Debug, Default)]
pub(crate) struct DeviceResourceRuntime;

#[derive(Debug, Clone, Copy)]
enum DeviceOp {
    Submit(&'static str),
    Create(DeviceResourceKind),
    WriteBuffer,
    ReadBuffer,
    WriteTexture,
    ReadTexture,
    DestroyResource,
    Limits,
    Features,
}

#[derive(Debug, Clone, Copy)]
enum DeviceResourceKind {
    Buffer,
    Texture,
    Sampler,
    ShaderModule,
    BindGroupLayout,
    BindGroup,
    PipelineLayout,
    ComputePipeline,
    RenderPipeline,
}

#[cfg(all(not(target_os = "wasi"), feature = "gpu-device-backend"))]
impl DeviceResourceKind {
    fn id_prefix(self) -> &'static str {
        match self {
            DeviceResourceKind::Buffer => "buffer",
            DeviceResourceKind::Texture => "texture",
            DeviceResourceKind::Sampler => "sampler",
            DeviceResourceKind::ShaderModule => "shader-module",
            DeviceResourceKind::BindGroupLayout => "bind-group-layout",
            DeviceResourceKind::BindGroup => "bind-group",
            DeviceResourceKind::PipelineLayout => "pipeline-layout",
            DeviceResourceKind::ComputePipeline => "compute-pipeline",
            DeviceResourceKind::RenderPipeline => "render-pipeline",
        }
    }

    fn kind_term(self) -> Term {
        match self {
            DeviceResourceKind::Buffer => Term::symbol(":buffer"),
            DeviceResourceKind::Texture => Term::symbol(":texture"),
            _ => Term::Str(self.id_prefix().to_string()),
        }
    }
}

fn canonical_device_op(op: &str) -> Option<DeviceOp> {
    match op {
        "gpu/compute::submit" => Some(DeviceOp::Submit("gpu-compute-submit")),
        "gfx/gpu::submit-frame-graph" => Some(DeviceOp::Submit("gfx-frame-submit")),
        "gpu/compute::create-buffer" | "gfx/gpu::create-buffer" => {
            Some(DeviceOp::Create(DeviceResourceKind::Buffer))
        }
        "gfx/gpu::create-texture" => Some(DeviceOp::Create(DeviceResourceKind::Texture)),
        "gfx/gpu::create-sampler" => Some(DeviceOp::Create(DeviceResourceKind::Sampler)),
        "gpu/compute::create-shader-module" | "gfx/gpu::create-shader-module" => {
            Some(DeviceOp::Create(DeviceResourceKind::ShaderModule))
        }
        "gpu/compute::create-bind-group-layout" | "gfx/gpu::create-bind-group-layout" => {
            Some(DeviceOp::Create(DeviceResourceKind::BindGroupLayout))
        }
        "gpu/compute::create-bind-group" | "gfx/gpu::create-bind-group" => {
            Some(DeviceOp::Create(DeviceResourceKind::BindGroup))
        }
        "gpu/compute::create-pipeline-layout" | "gfx/gpu::create-pipeline-layout" => {
            Some(DeviceOp::Create(DeviceResourceKind::PipelineLayout))
        }
        "gpu/compute::create-compute-pipeline" | "gpu/compute::create-kernel" => {
            Some(DeviceOp::Create(DeviceResourceKind::ComputePipeline))
        }
        "gfx/gpu::create-render-pipeline" => {
            Some(DeviceOp::Create(DeviceResourceKind::RenderPipeline))
        }
        "gpu/compute::write-buffer" | "gfx/gpu::write-buffer" => Some(DeviceOp::WriteBuffer),
        "gpu/compute::read-buffer" | "gfx/gpu::read-buffer" => Some(DeviceOp::ReadBuffer),
        "gfx/gpu::write-texture" => Some(DeviceOp::WriteTexture),
        "gfx/gpu::read-texture" => Some(DeviceOp::ReadTexture),
        "gpu/compute::destroy-resource" | "gfx/gpu::destroy-resource" => {
            Some(DeviceOp::DestroyResource)
        }
        "gpu/compute::limits" | "gfx/gpu::limits" => Some(DeviceOp::Limits),
        "gpu/compute::features" | "gfx/gpu::features" => Some(DeviceOp::Features),
        _ => None,
    }
}

#[cfg(all(not(target_os = "wasi"), feature = "gpu-device-backend"))]
#[path = "runner_gpu_device_backend/device.rs"]
mod imp;

#[cfg(all(not(target_os = "wasi"), feature = "gpu-device-backend"))]
use imp::{
    device_create_response, device_destroy_resource_response, device_features_response,
    device_limits_response, device_read_buffer_response, device_read_texture_response,
    device_submit_response, device_write_buffer_response, device_write_texture_response,
};

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_submit_response(
    _runtime: &mut DeviceResourceRuntime,
    _kind: &str,
    _op: &str,
    _payload: &Term,
) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_limits_response(_op: &str) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_features_response(_op: &str) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_create_response(
    _runtime: &mut DeviceResourceRuntime,
    _kind: DeviceResourceKind,
    _op: &str,
    _payload: &Term,
) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_write_buffer_response(
    _runtime: &mut DeviceResourceRuntime,
    _op: &str,
    _payload: &Term,
) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_read_buffer_response(
    _runtime: &mut DeviceResourceRuntime,
    _op: &str,
    _payload: &Term,
) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_write_texture_response(
    _runtime: &mut DeviceResourceRuntime,
    _op: &str,
    _payload: &Term,
) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_read_texture_response(
    _runtime: &mut DeviceResourceRuntime,
    _op: &str,
    _payload: &Term,
) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}

#[cfg(any(target_os = "wasi", not(feature = "gpu-device-backend")))]
fn device_destroy_resource_response(
    _runtime: &mut DeviceResourceRuntime,
    _op: &str,
    _payload: &Term,
) -> Result<Term, DeviceBackendError> {
    Err(DeviceBackendError {
        code: "gpu/device-backend-unavailable".to_string(),
        message: "gc_effects built without `gpu-device-backend` feature".to_string(),
    })
}
