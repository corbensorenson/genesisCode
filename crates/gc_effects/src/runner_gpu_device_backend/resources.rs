use super::*;

const DEVICE_BUFFER_MAX_BYTES: usize = 8 * 1024 * 1024;
const DEVICE_TEXTURE_MAX_BYTES: usize = 16 * 1024 * 1024;

pub(in crate::runner_gpu_device_backend) fn device_create_response(
    rt: &mut DeviceResourceRuntime,
    kind: DeviceResourceKind,
    op: &str,
    payload: &Term,
) -> Result<Term, DeviceBackendError> {
    let id = alloc_resource_id(rt, kind.id_prefix());
    match kind {
        DeviceResourceKind::Buffer => {
            let size = payload_desc_size(payload).unwrap_or(0);
            if size > DEVICE_BUFFER_MAX_BYTES {
                return Ok(device_error(op, "buffer-size-too-large"));
            }
            rt.resources
                .insert(id.clone(), DeviceResourceState::Buffer(vec![0_u8; size]));
            Ok(map_term(vec![
                (":ok", Term::Bool(true)),
                (
                    ":backend",
                    Term::Str(
                        crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL
                            .to_string(),
                    ),
                ),
                (":id", Term::Str(id)),
                (":kind", kind.kind_term()),
                (":size", Term::Int((size as i64).into())),
            ]))
        }
        DeviceResourceKind::Texture => {
            let size = payload_texture_byte_size(payload).unwrap_or(0);
            if size > DEVICE_TEXTURE_MAX_BYTES {
                return Ok(device_error(op, "texture-size-too-large"));
            }
            rt.resources
                .insert(id.clone(), DeviceResourceState::Texture(vec![0_u8; size]));
            Ok(map_term(vec![
                (":ok", Term::Bool(true)),
                (
                    ":backend",
                    Term::Str(
                        crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL
                            .to_string(),
                    ),
                ),
                (":id", Term::Str(id)),
                (":kind", kind.kind_term()),
                (":byte-size", Term::Int((size as i64).into())),
            ]))
        }
        _ => {
            let descriptor = payload_descriptor(payload);
            rt.resources.insert(
                id.clone(),
                DeviceResourceState::Opaque {
                    kind,
                    descriptor: descriptor.clone(),
                },
            );
            Ok(map_term(vec![
                (":ok", Term::Bool(true)),
                (
                    ":backend",
                    Term::Str(
                        crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL
                            .to_string(),
                    ),
                ),
                (":id", Term::Str(id)),
                (":kind", kind.kind_term()),
                (":descriptor", descriptor),
            ]))
        }
    }
}

pub(in crate::runner_gpu_device_backend) fn device_write_buffer_response(
    rt: &mut DeviceResourceRuntime,
    op: &str,
    payload: &Term,
) -> Result<Term, DeviceBackendError> {
    let Some(payload) = payload_map(payload) else {
        return Ok(device_error(op, "invalid-payload"));
    };
    let Some(id) = map_get_string(payload, ":id").or_else(|| map_get_string(payload, ":resource"))
    else {
        return Ok(device_error(op, "missing-resource-id"));
    };
    let offset = map_get_nonnegative_usize(payload, ":offset").unwrap_or(0);
    let write_bytes = payload
        .get(&TermOrdKey(Term::symbol(":data")))
        .and_then(term_to_bytes)
        .unwrap_or_default();

    let Some(resource) = rt.resources.get_mut(&id) else {
        return Ok(device_error(op, "resource-not-found"));
    };
    let DeviceResourceState::Buffer(buffer) = resource else {
        return Ok(device_error(op, "not-buffer"));
    };
    let end = offset.saturating_add(write_bytes.len());
    if offset > buffer.len() || end > buffer.len() {
        return Ok(device_error(op, "write-out-of-bounds"));
    }
    buffer[offset..end].copy_from_slice(&write_bytes);
    Ok(map_term(vec![
        (":ok", Term::Bool(true)),
        (
            ":backend",
            Term::Str(
                crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL.to_string(),
            ),
        ),
        (":id", Term::Str(id)),
        (":offset", Term::Int((offset as i64).into())),
        (":written", Term::Int((write_bytes.len() as i64).into())),
    ]))
}

pub(in crate::runner_gpu_device_backend) fn device_read_buffer_response(
    rt: &mut DeviceResourceRuntime,
    op: &str,
    payload: &Term,
) -> Result<Term, DeviceBackendError> {
    let Some(payload) = payload_map(payload) else {
        return Ok(device_error(op, "invalid-payload"));
    };
    let Some(id) = map_get_string(payload, ":id").or_else(|| map_get_string(payload, ":resource"))
    else {
        return Ok(device_error(op, "missing-resource-id"));
    };
    let offset = map_get_nonnegative_usize(payload, ":offset").unwrap_or(0);

    let Some(resource) = rt.resources.get(&id) else {
        return Ok(device_error(op, "resource-not-found"));
    };
    let DeviceResourceState::Buffer(buffer) = resource else {
        return Ok(device_error(op, "not-buffer"));
    };
    if offset > buffer.len() {
        return Ok(device_error(op, "read-out-of-bounds"));
    }
    let requested_size =
        map_get_nonnegative_usize(payload, ":size").unwrap_or(buffer.len() - offset);
    let end = offset.saturating_add(requested_size);
    if end > buffer.len() {
        return Ok(device_error(op, "read-out-of-bounds"));
    }
    Ok(map_term(vec![
        (":ok", Term::Bool(true)),
        (
            ":backend",
            Term::Str(
                crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL.to_string(),
            ),
        ),
        (":id", Term::Str(id)),
        (":offset", Term::Int((offset as i64).into())),
        (":size", Term::Int((requested_size as i64).into())),
        (":data", Term::Bytes(buffer[offset..end].to_vec().into())),
    ]))
}

pub(in crate::runner_gpu_device_backend) fn device_write_texture_response(
    rt: &mut DeviceResourceRuntime,
    op: &str,
    payload: &Term,
) -> Result<Term, DeviceBackendError> {
    let Some(payload) = payload_map(payload) else {
        return Ok(device_error(op, "invalid-payload"));
    };
    let Some(id) = map_get_string(payload, ":id").or_else(|| map_get_string(payload, ":resource"))
    else {
        return Ok(device_error(op, "missing-resource-id"));
    };
    let offset = payload
        .get(&TermOrdKey(Term::symbol(":region")))
        .and_then(payload_map)
        .and_then(|region| map_get_nonnegative_usize(region, ":offset"))
        .or_else(|| map_get_nonnegative_usize(payload, ":offset"))
        .unwrap_or(0);
    let write_bytes = payload
        .get(&TermOrdKey(Term::symbol(":data")))
        .and_then(term_to_bytes)
        .unwrap_or_default();

    let Some(resource) = rt.resources.get_mut(&id) else {
        return Ok(device_error(op, "resource-not-found"));
    };
    let DeviceResourceState::Texture(texture) = resource else {
        return Ok(device_error(op, "not-texture"));
    };
    let end = offset.saturating_add(write_bytes.len());
    if offset > texture.len() || end > texture.len() {
        return Ok(device_error(op, "write-out-of-bounds"));
    }
    texture[offset..end].copy_from_slice(&write_bytes);
    Ok(map_term(vec![
        (":ok", Term::Bool(true)),
        (
            ":backend",
            Term::Str(
                crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL.to_string(),
            ),
        ),
        (":id", Term::Str(id)),
        (":offset", Term::Int((offset as i64).into())),
        (":written", Term::Int((write_bytes.len() as i64).into())),
    ]))
}

pub(in crate::runner_gpu_device_backend) fn device_read_texture_response(
    rt: &mut DeviceResourceRuntime,
    op: &str,
    payload: &Term,
) -> Result<Term, DeviceBackendError> {
    let Some(payload) = payload_map(payload) else {
        return Ok(device_error(op, "invalid-payload"));
    };
    let Some(id) = map_get_string(payload, ":id").or_else(|| map_get_string(payload, ":resource"))
    else {
        return Ok(device_error(op, "missing-resource-id"));
    };
    let offset = payload
        .get(&TermOrdKey(Term::symbol(":region")))
        .and_then(payload_map)
        .and_then(|region| map_get_nonnegative_usize(region, ":offset"))
        .or_else(|| map_get_nonnegative_usize(payload, ":offset"))
        .unwrap_or(0);

    let Some(resource) = rt.resources.get(&id) else {
        return Ok(device_error(op, "resource-not-found"));
    };
    let DeviceResourceState::Texture(texture) = resource else {
        return Ok(device_error(op, "not-texture"));
    };
    if offset > texture.len() {
        return Ok(device_error(op, "read-out-of-bounds"));
    }
    let requested_size = payload
        .get(&TermOrdKey(Term::symbol(":region")))
        .and_then(payload_map)
        .and_then(|region| map_get_nonnegative_usize(region, ":size"))
        .or_else(|| map_get_nonnegative_usize(payload, ":size"))
        .unwrap_or(texture.len() - offset);
    let end = offset.saturating_add(requested_size);
    if end > texture.len() {
        return Ok(device_error(op, "read-out-of-bounds"));
    }
    Ok(map_term(vec![
        (":ok", Term::Bool(true)),
        (
            ":backend",
            Term::Str(
                crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL.to_string(),
            ),
        ),
        (":id", Term::Str(id)),
        (":offset", Term::Int((offset as i64).into())),
        (":size", Term::Int((requested_size as i64).into())),
        (":data", Term::Bytes(texture[offset..end].to_vec().into())),
    ]))
}

pub(in crate::runner_gpu_device_backend) fn device_destroy_resource_response(
    rt: &mut DeviceResourceRuntime,
    op: &str,
    payload: &Term,
) -> Result<Term, DeviceBackendError> {
    let Some(payload) = payload_map(payload) else {
        return Ok(device_error(op, "invalid-payload"));
    };
    let Some(id) = map_get_string(payload, ":id").or_else(|| map_get_string(payload, ":resource"))
    else {
        return Ok(device_error(op, "missing-resource-id"));
    };
    let Some(resource) = rt.resources.remove(&id) else {
        return Ok(device_error(op, "resource-not-found"));
    };
    match resource {
        DeviceResourceState::Buffer(_) => Ok(map_term(vec![
            (":ok", Term::Bool(true)),
            (
                ":backend",
                Term::Str(
                    crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL.to_string(),
                ),
            ),
            (":id", Term::Str(id)),
            (":kind", Term::symbol(":buffer")),
            (":destroyed", Term::Bool(true)),
        ])),
        DeviceResourceState::Texture(_) => Ok(map_term(vec![
            (":ok", Term::Bool(true)),
            (
                ":backend",
                Term::Str(
                    crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL.to_string(),
                ),
            ),
            (":id", Term::Str(id)),
            (":kind", Term::symbol(":texture")),
            (":destroyed", Term::Bool(true)),
        ])),
        DeviceResourceState::Opaque { kind, descriptor } => Ok(map_term(vec![
            (":ok", Term::Bool(true)),
            (
                ":backend",
                Term::Str(
                    crate::runner_gpu_backend_policy::GPU_BACKEND_DEVICE_RUNTIME_FULL.to_string(),
                ),
            ),
            (":id", Term::Str(id)),
            (":kind", kind.kind_term()),
            (":descriptor", descriptor),
            (":destroyed", Term::Bool(true)),
        ])),
    }
}

fn alloc_resource_id(runtime: &mut DeviceResourceRuntime, prefix: &str) -> String {
    runtime.next_id = runtime.next_id.saturating_add(1);
    format!("gpu-device-{prefix}-{}", runtime.next_id)
}

fn payload_desc_size(payload: &Term) -> Option<usize> {
    let payload = payload_map(payload)?;
    payload
        .get(&TermOrdKey(Term::symbol(":desc")))
        .and_then(payload_map)
        .and_then(|desc| map_get_nonnegative_usize(desc, ":size"))
        .or_else(|| map_get_nonnegative_usize(payload, ":size"))
}

fn payload_texture_byte_size(payload: &Term) -> Option<usize> {
    let payload = payload_map(payload)?;
    payload
        .get(&TermOrdKey(Term::symbol(":desc")))
        .and_then(payload_map)
        .and_then(|desc| map_get_nonnegative_usize(desc, ":byte-size"))
        .or_else(|| {
            payload
                .get(&TermOrdKey(Term::symbol(":desc")))
                .and_then(payload_map)
                .and_then(|desc| map_get_nonnegative_usize(desc, ":size"))
        })
        .or_else(|| map_get_nonnegative_usize(payload, ":byte-size"))
        .or_else(|| map_get_nonnegative_usize(payload, ":size"))
}

fn term_to_bytes(term: &Term) -> Option<Vec<u8>> {
    match term {
        Term::Bytes(bytes) => Some(bytes.to_vec()),
        Term::Str(text) => Some(text.as_bytes().to_vec()),
        Term::Vector(values) => {
            let mut out = Vec::with_capacity(values.len());
            for value in values {
                let Term::Int(n) = value else {
                    return None;
                };
                let byte = n.to_u8()?;
                out.push(byte);
            }
            Some(out)
        }
        _ => None,
    }
}

fn payload_descriptor(payload: &Term) -> Term {
    let Some(payload_map) = payload_map(payload) else {
        return payload.clone();
    };
    payload_map
        .get(&TermOrdKey(Term::symbol(":desc")))
        .cloned()
        .unwrap_or_else(|| payload.clone())
}
