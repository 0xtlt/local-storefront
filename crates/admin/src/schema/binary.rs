//! Compact, string-interned binary codec for [`Schema`].
//!
//! Shared between `build.rs` (which encodes each embedded schema at compile time) and the runtime
//! `schema` module (which decodes it on first use without running `graphql-parser`).
//!
//! Supports both standalone schemas (`encode` / `decode`) and cross-version delta schemas
//! (`encode_delta` / `decode_delta`), where a later API version reuses unchanged types and
//! unchanged members (fields, enum values, input fields) from a base version while preserving
//! exact `IndexMap` insertion order.

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{Map, Number, Value};

use super::model::{
    DirectiveDef, DirectiveLocation, EnumValue, Field, InputValue, Kind, Schema, TypeDef, TypeRef,
    meta_fields,
};

const MAGIC_FULL: [u8; 4] = *b"LSFS";
const MAGIC_DELTA: [u8; 4] = *b"LSFD";
const FORMAT_VERSION: u8 = 1;

// TypeRef compact tags.
const TY_NAMED: u8 = 0;
const TY_NON_NULL_NAMED: u8 = 1;
const TY_LIST_NAMED: u8 = 2;
const TY_NON_NULL_LIST_NAMED: u8 = 3;
const TY_LIST_NON_NULL_NAMED: u8 = 4;
const TY_NON_NULL_LIST_NON_NULL_NAMED: u8 = 5;
const TY_LIST: u8 = 6;
const TY_NON_NULL: u8 = 7;

// serde_json::Value tags.
const VAL_NULL: u8 = 0;
const VAL_FALSE: u8 = 1;
const VAL_TRUE: u8 = 2;
const VAL_I64: u8 = 3;
const VAL_U64: u8 = 4;
const VAL_F64: u8 = 5;
const VAL_STRING: u8 = 6;
const VAL_ARRAY: u8 = 7;
const VAL_OBJECT: u8 = 8;

// Description encoding in 2-bit flag fields.
const DESC_NONE: u8 = 0;
const DESC_INLINE: u8 = 1;
const DESC_INTERNED: u8 = 2;

// Delta order commands.
const ORD_OVERRIDE: u8 = 0;
const ORD_BASE_RUN: u8 = 1;
const ORD_BASE_ONE: u8 = 2;

// Delta override kinds.
const OVERRIDE_FULL: u8 = 0;
const OVERRIDE_PATCH: u8 = 1;

/// Encodes `schema` into a deterministic, compact binary buffer tagged with `version_id`
/// (for example `"admin-2026-10"`).
///
/// Repeated strings (occurring >= 2 times) are placed in a compact interned table (with the 64
/// most frequent assigned 1-byte tagged varint indices); strings occurring only once (most
/// GraphQL descriptions) are written inline so no table index is needed and related names and
/// descriptions stay adjacent inside compression windows.
#[allow(dead_code)]
pub(super) fn encode(version_id: &str, schema: &Schema) -> Vec<u8> {
    let mut counts: HashMap<&str, u32> = HashMap::new();
    collect_schema_strings(schema, &mut counts);
    let (intern_list, intern) = build_intern_table(counts);

    let mut out = Vec::with_capacity(2 * 1024 * 1024);
    out.extend_from_slice(&MAGIC_FULL);
    out.push(FORMAT_VERSION);
    write_inline_str(&mut out, version_id);
    let fp_offset = out.len();
    out.extend_from_slice(&0u64.to_le_bytes());
    let payload_start = out.len();

    write_intern_table(&mut out, &intern_list);

    write_opt_str_field(&mut out, schema.description.as_deref(), &intern);
    write_str_field(&mut out, &schema.query_type, &intern);
    write_opt_str_field(&mut out, schema.mutation_type.as_deref(), &intern);
    write_opt_str_field(&mut out, schema.subscription_type.as_deref(), &intern);

    // Types in exact IndexMap insertion order, split into up to 4 independent byte chunks when
    // large so decode can construct TypeDefs and their inner IndexMaps in parallel.
    encode_type_chunks(&mut out, &schema.types, &intern);

    write_varint(&mut out, schema.directives.len() as u32);
    for dir in schema.directives.values() {
        encode_directive(&mut out, dir, &intern);
    }

    encode_connections(&mut out, &schema.connections, &intern);

    let fingerprint = fnv1a_64(&out[payload_start..]);
    out[fp_offset..fp_offset + 8].copy_from_slice(&fingerprint.to_le_bytes());

    out
}

/// Encodes `target` as a field-granular delta against `base`, recording the base schema's
/// version identifier and payload fingerprint from `base_bytes` in the `LSFD` header.
///
/// Unchanged types are referenced by their index in `base.types`; modified Object, Interface,
/// Enum, and InputObject types reuse unchanged fields / enum values / input fields from `base`
/// by index and serialize only their modified or added members. Order-sensitive equality is
/// checked at every `IndexMap` and JSON object level so reordering never silently reuses a
/// differently ordered base copy.
#[allow(dead_code)]
pub(super) fn encode_delta(base: &Schema, base_bytes: &[u8], target: &Schema) -> Vec<u8> {
    let mut base_reader = Reader::new(base_bytes);
    let (base_version_id, base_fingerprint) = read_full_header(&mut base_reader, "base schema")
        .expect("encode_delta requires a valid LSFS base binary");

    enum DeltaOverride<'a> {
        Full(&'a TypeDef),
        Patch {
            base_idx: u32,
            base_def: &'a TypeDef,
            target_def: &'a TypeDef,
            member_order: Vec<Option<u32>>,
            override_indices: Vec<usize>,
        },
    }

    let base_indices: HashMap<&str, u32> = base
        .types
        .keys()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i as u32))
        .collect();

    let mut overrides: Vec<DeltaOverride<'_>> = Vec::new();
    let mut type_order: Vec<Option<u32>> = Vec::with_capacity(target.types.len());

    for (name, target_def) in &target.types {
        let Some(&base_idx) = base_indices.get(name.as_str()) else {
            type_order.push(None);
            overrides.push(DeltaOverride::Full(target_def));
            continue;
        };
        let (_, base_def) = base.types.get_index(base_idx as usize).unwrap();
        if type_def_order_eq(base_def, target_def) {
            type_order.push(Some(base_idx));
            continue;
        }
        if base_def.kind == target_def.kind
            && matches!(
                target_def.kind,
                Kind::Object | Kind::Interface | Kind::Enum | Kind::InputObject
            )
        {
            let (member_order, override_indices) = match target_def.kind {
                Kind::Object | Kind::Interface => {
                    diff_map(&base_def.fields, &target_def.fields, field_def_order_eq)
                }
                Kind::Enum => diff_map(
                    &base_def.enum_values,
                    &target_def.enum_values,
                    enum_value_order_eq,
                ),
                Kind::InputObject => diff_map(
                    &base_def.input_fields,
                    &target_def.input_fields,
                    input_value_order_eq,
                ),
                _ => unreachable!(),
            };
            type_order.push(None);
            overrides.push(DeltaOverride::Patch {
                base_idx,
                base_def,
                target_def,
                member_order,
                override_indices,
            });
        } else {
            type_order.push(None);
            overrides.push(DeltaOverride::Full(target_def));
        }
    }

    // Pass 1: collect strings used by the delta.
    let mut counts: HashMap<&str, u32> = HashMap::new();
    count_opt_str(&target.description, &mut counts);
    count_str(&target.query_type, &mut counts);
    count_opt_str(&target.mutation_type, &mut counts);
    count_opt_str(&target.subscription_type, &mut counts);

    for item in &overrides {
        match item {
            DeltaOverride::Full(def) => collect_type_def_strings(def, &mut counts),
            DeltaOverride::Patch {
                base_def,
                target_def,
                override_indices,
                ..
            } => {
                if base_def.description != target_def.description {
                    count_opt_str(&target_def.description, &mut counts);
                }
                if base_def.interfaces != target_def.interfaces {
                    for iface in &target_def.interfaces {
                        count_str(iface, &mut counts);
                    }
                }
                if base_def.possible_types != target_def.possible_types {
                    for pt in &target_def.possible_types {
                        count_str(pt, &mut counts);
                    }
                }
                match target_def.kind {
                    Kind::Object | Kind::Interface => {
                        for &idx in override_indices {
                            let (_, field) = target_def.fields.get_index(idx).unwrap();
                            collect_field_strings(field, &mut counts);
                        }
                    }
                    Kind::Enum => {
                        for &idx in override_indices {
                            let (_, ev) = target_def.enum_values.get_index(idx).unwrap();
                            collect_enum_value_strings(ev, &mut counts);
                        }
                    }
                    Kind::InputObject => {
                        for &idx in override_indices {
                            let (_, iv) = target_def.input_fields.get_index(idx).unwrap();
                            collect_input_value_strings(iv, &mut counts);
                        }
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    for dir in target.directives.values() {
        collect_directive_strings(dir, &mut counts);
    }
    for (conn, node) in &target.connections {
        count_str(conn, &mut counts);
        count_str(node, &mut counts);
    }

    let (intern_list, intern) = build_intern_table(counts);

    let mut out = Vec::with_capacity(64 * 1024);
    out.extend_from_slice(&MAGIC_DELTA);
    out.push(FORMAT_VERSION);
    write_inline_str(&mut out, base_version_id);
    out.extend_from_slice(&base_fingerprint.to_le_bytes());

    write_intern_table(&mut out, &intern_list);

    write_opt_str_field(&mut out, target.description.as_deref(), &intern);
    write_str_field(&mut out, &target.query_type, &intern);
    write_opt_str_field(&mut out, target.mutation_type.as_deref(), &intern);
    write_opt_str_field(&mut out, target.subscription_type.as_deref(), &intern);

    write_varint(&mut out, overrides.len() as u32);
    for item in &overrides {
        match item {
            DeltaOverride::Full(def) => {
                out.push(OVERRIDE_FULL);
                encode_type_def(&mut out, def, &intern);
            }
            DeltaOverride::Patch {
                base_idx,
                base_def,
                target_def,
                member_order,
                override_indices,
            } => {
                out.push(OVERRIDE_PATCH);
                write_varint(&mut out, *base_idx);
                let mut flags = 0u8;
                let desc_changed = base_def.description != target_def.description;
                let ifaces_changed = base_def.interfaces != target_def.interfaces;
                let pt_changed = base_def.possible_types != target_def.possible_types;
                if desc_changed {
                    flags |= 1 << 0;
                }
                if ifaces_changed {
                    flags |= 1 << 1;
                }
                if pt_changed {
                    flags |= 1 << 2;
                }
                if target_def.one_of {
                    flags |= 1 << 3;
                }
                out.push(flags);
                if desc_changed {
                    write_opt_str_field(&mut out, target_def.description.as_deref(), &intern);
                }
                if ifaces_changed {
                    encode_str_vec(&mut out, &target_def.interfaces, &intern);
                }
                if pt_changed {
                    encode_str_vec(&mut out, &target_def.possible_types, &intern);
                }
                write_varint(&mut out, override_indices.len() as u32);
                match target_def.kind {
                    Kind::Object | Kind::Interface => {
                        for &idx in override_indices {
                            let (_, field) = target_def.fields.get_index(idx).unwrap();
                            encode_field(&mut out, field, &intern);
                        }
                    }
                    Kind::Enum => {
                        for &idx in override_indices {
                            let (_, ev) = target_def.enum_values.get_index(idx).unwrap();
                            encode_enum_value(&mut out, ev, &intern);
                        }
                    }
                    Kind::InputObject => {
                        for &idx in override_indices {
                            let (_, iv) = target_def.input_fields.get_index(idx).unwrap();
                            encode_input_value(&mut out, iv, &intern);
                        }
                    }
                    _ => unreachable!(),
                }
                encode_order(&mut out, member_order);
            }
        }
    }

    encode_order(&mut out, &type_order);

    write_varint(&mut out, target.directives.len() as u32);
    for dir in target.directives.values() {
        encode_directive(&mut out, dir, &intern);
    }
    encode_connections(&mut out, &target.connections, &intern);

    out
}

/// Returns whether `bytes` carries a delta header (`MAGIC_DELTA`) rather than a full schema.
#[allow(dead_code)]
pub(super) fn is_delta(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC_DELTA)
}

/// Decodes a standalone [`Schema`] previously produced by [`encode`].
#[allow(dead_code)]
pub(super) fn decode(bytes: &[u8]) -> Result<Schema, String> {
    let mut reader = Reader::new(bytes);
    let _ = read_full_header(&mut reader, "schema")?;

    let strings = read_intern_table(&mut reader)?;

    let description = reader.read_opt_str_field(&strings)?;
    let query_type = reader.read_str_field(&strings)?.to_owned();
    let mutation_type = reader.read_opt_str_field(&strings)?;
    let subscription_type = reader.read_opt_str_field(&strings)?;

    let type_count = reader.read_varint()? as usize;
    let decoded_types = decode_type_chunks(&mut reader, &strings, type_count)?;
    let mut types = IndexMap::with_capacity(type_count);
    for def in decoded_types {
        types.insert(def.name.clone(), def);
    }

    let directives = decode_directives(&mut reader, &strings)?;
    let connections = decode_connections(&mut reader, &strings)?;

    if reader.remaining() != 0 {
        return Err(format!(
            "trailing bytes in schema binary: {}",
            reader.remaining()
        ));
    }

    Ok(Schema {
        description,
        query_type,
        mutation_type,
        subscription_type,
        types,
        directives,
        connections,
        meta: meta_fields(),
    })
}

/// Decodes a delta [`Schema`] produced by [`encode_delta`] on top of `base_bytes` (the
/// uncompressed binary of the base schema).
#[allow(dead_code)]
pub(super) fn decode_delta(base_bytes: &[u8], delta_bytes: &[u8]) -> Result<Schema, String> {
    let mut base_reader = Reader::new(base_bytes);
    let (base_version_id, base_fingerprint) = read_full_header(&mut base_reader, "base schema")?;

    let mut reader = Reader::new(delta_bytes);
    if reader.read_bytes(4)? != MAGIC_DELTA {
        return Err("invalid delta schema binary magic".into());
    }
    let version = reader.read_u8()?;
    if version != FORMAT_VERSION {
        return Err(format!("unsupported delta schema binary version {version}"));
    }
    let expected_base_id = reader.read_inline_str()?;
    let expected_base_fp = reader.read_u64_le()?;
    if base_version_id != expected_base_id || base_fingerprint != expected_base_fp {
        return Err(format!(
            "delta schema base mismatch: expected base '{expected_base_id}' ({expected_base_fp:#018x}), got '{base_version_id}' ({base_fingerprint:#018x})"
        ));
    }

    let base_strings = read_intern_table(&mut base_reader)?;
    let _ = base_reader.read_opt_str_field(&base_strings)?;
    let _ = base_reader.read_str_field(&base_strings)?;
    let _ = base_reader.read_opt_str_field(&base_strings)?;
    let _ = base_reader.read_opt_str_field(&base_strings)?;

    let base_type_count = base_reader.read_varint()? as usize;
    let mut base_types: Vec<Option<TypeDef>> =
        decode_type_chunks(&mut base_reader, &base_strings, base_type_count)?
            .into_iter()
            .map(Some)
            .collect();

    let strings = read_intern_table(&mut reader)?;

    let description = reader.read_opt_str_field(&strings)?;
    let query_type = reader.read_str_field(&strings)?.to_owned();
    let mutation_type = reader.read_opt_str_field(&strings)?;
    let subscription_type = reader.read_opt_str_field(&strings)?;

    let override_count = reader.read_varint()? as usize;
    let mut overrides: Vec<Option<TypeDef>> = Vec::with_capacity(override_count);
    for _ in 0..override_count {
        let def = match reader.read_u8()? {
            OVERRIDE_FULL => decode_type_def(&mut reader, &strings)?,
            OVERRIDE_PATCH => {
                let base_idx = reader.read_varint()? as usize;
                let mut def = base_types
                    .get_mut(base_idx)
                    .and_then(Option::take)
                    .ok_or_else(|| format!("base type {base_idx} missing for delta patch"))?;
                let flags = reader.read_u8()?;
                if flags & (1 << 0) != 0 {
                    def.description = reader.read_opt_str_field(&strings)?;
                }
                if flags & (1 << 1) != 0 {
                    def.interfaces = decode_str_vec(&mut reader, &strings)?;
                }
                if flags & (1 << 2) != 0 {
                    def.possible_types = decode_str_vec(&mut reader, &strings)?;
                }
                def.one_of = flags & (1 << 3) != 0;

                let ov_len = reader.read_varint()? as usize;
                match def.kind {
                    Kind::Object | Kind::Interface => {
                        let mut ov = Vec::with_capacity(ov_len);
                        for _ in 0..ov_len {
                            ov.push(Some(decode_field(&mut reader, &strings)?));
                        }
                        let base_vec: Vec<Option<Field>> =
                            def.fields.into_values().map(Some).collect();
                        def.fields = apply_order(&mut reader, base_vec, ov, |f| f.name.clone())?;
                    }
                    Kind::Enum => {
                        let mut ov = Vec::with_capacity(ov_len);
                        for _ in 0..ov_len {
                            ov.push(Some(decode_enum_value(&mut reader, &strings)?));
                        }
                        let base_vec: Vec<Option<EnumValue>> =
                            def.enum_values.into_values().map(Some).collect();
                        def.enum_values =
                            apply_order(&mut reader, base_vec, ov, |v| v.name.clone())?;
                    }
                    Kind::InputObject => {
                        let mut ov = Vec::with_capacity(ov_len);
                        for _ in 0..ov_len {
                            ov.push(Some(decode_input_value(&mut reader, &strings)?));
                        }
                        let base_vec: Vec<Option<InputValue>> =
                            def.input_fields.into_values().map(Some).collect();
                        def.input_fields =
                            apply_order(&mut reader, base_vec, ov, |v| v.name.clone())?;
                    }
                    kind => {
                        return Err(format!("cannot patch TypeDef of kind {kind:?}"));
                    }
                }
                def
            }
            tag => return Err(format!("invalid delta override tag {tag}")),
        };
        overrides.push(Some(def));
    }

    let types = apply_order(&mut reader, base_types, overrides, |d| d.name.clone())?;
    let directives = decode_directives(&mut reader, &strings)?;
    let connections = decode_connections(&mut reader, &strings)?;

    if reader.remaining() != 0 {
        return Err(format!(
            "trailing bytes in delta schema binary: {}",
            reader.remaining()
        ));
    }

    Ok(Schema {
        description,
        query_type,
        mutation_type,
        subscription_type,
        types,
        directives,
        connections,
        meta: meta_fields(),
    })
}

// ---------------------------------------------------------------------------
// Chunked type encoding/decoding for parallel multi-core startup
// ---------------------------------------------------------------------------

const PARALLEL_CHUNK_THRESHOLD: usize = 512;
const PARALLEL_CHUNKS: usize = 4;

#[allow(dead_code)]
fn encode_type_chunks(
    out: &mut Vec<u8>,
    types: &IndexMap<String, TypeDef>,
    intern: &HashMap<&str, u32>,
) {
    let total = types.len();
    write_varint(out, total as u32);

    let chunk_count = if total >= PARALLEL_CHUNK_THRESHOLD {
        PARALLEL_CHUNKS
    } else {
        1
    };

    // Encode each type into a contiguous buffer and record end offsets so we can partition
    // chunks by equal byte size (Mutation and QueryRoot are much larger than average types).
    let mut all_buf = Vec::with_capacity(total * 512);
    let mut ends: Vec<usize> = Vec::with_capacity(total);
    for def in types.values() {
        encode_type_def(&mut all_buf, def, intern);
        ends.push(all_buf.len());
    }

    let mut ranges: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(chunk_count);
    let mut start_idx = 0usize;
    let mut start_byte = 0usize;
    let total_bytes = all_buf.len();
    for chunk_idx in 0..chunk_count {
        if start_idx >= total {
            break;
        }
        let end_idx = if chunk_idx + 1 == chunk_count {
            total
        } else {
            let target_byte = total_bytes * (chunk_idx + 1) / chunk_count;
            let pos = ends[start_idx..].partition_point(|&e| e < target_byte);
            (start_idx + pos + 1).min(total)
        };
        let end_byte = ends[end_idx - 1];
        ranges.push((end_idx - start_idx, start_byte, end_byte, end_idx));
        start_idx = end_idx;
        start_byte = end_byte;
    }

    write_varint(out, ranges.len() as u32);
    for &(count, sb, eb, _) in &ranges {
        write_varint(out, count as u32);
        write_varint(out, (eb - sb) as u32);
    }
    out.extend_from_slice(&all_buf);
}

#[allow(dead_code)]
fn decode_type_chunks<'a>(
    reader: &mut Reader<'a>,
    strings: &[&'a str],
    total: usize,
) -> Result<Vec<TypeDef>, String> {
    let chunk_count = reader.read_varint()? as usize;
    let mut specs: Vec<(usize, usize)> = Vec::with_capacity(chunk_count);
    for _ in 0..chunk_count {
        let count = reader.read_varint()? as usize;
        let byte_len = reader.read_varint()? as usize;
        specs.push((count, byte_len));
    }

    let mut slices: Vec<(usize, &'a [u8])> = Vec::with_capacity(chunk_count);
    for (count, byte_len) in specs {
        slices.push((count, reader.read_bytes(byte_len)?));
    }

    let parallelism = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);

    if chunk_count <= 1 || parallelism <= 1 {
        let mut out = Vec::with_capacity(total);
        for (count, bytes) in slices {
            let mut r = Reader::new(bytes);
            for _ in 0..count {
                out.push(decode_type_def(&mut r, strings)?);
            }
            if r.remaining() != 0 {
                return Err("trailing bytes in schema type chunk".into());
            }
        }
        return Ok(out);
    }

    enum ChunkTask<'scope, 'a> {
        Spawned(std::thread::ScopedJoinHandle<'scope, Result<Vec<TypeDef>, String>>),
        Inline(usize, &'a [u8]),
    }

    let results: Vec<Result<Vec<TypeDef>, String>> = std::thread::scope(|scope| {
        let mut tasks = Vec::with_capacity(slices.len().saturating_sub(1));
        for &(count, bytes) in &slices[1..] {
            match std::thread::Builder::new()
                .spawn_scoped(scope, move || decode_type_chunk(bytes, count, strings))
            {
                Ok(handle) => tasks.push(ChunkTask::Spawned(handle)),
                Err(_) => tasks.push(ChunkTask::Inline(count, bytes)),
            }
        }
        let first = decode_type_chunk(slices[0].1, slices[0].0, strings);
        let mut all = Vec::with_capacity(slices.len());
        all.push(first);
        for task in tasks {
            let chunk = match task {
                ChunkTask::Spawned(handle) => handle
                    .join()
                    .map_err(|_| "schema decode worker panicked".to_string())?,
                ChunkTask::Inline(count, bytes) => decode_type_chunk(bytes, count, strings),
            };
            all.push(chunk);
        }
        Ok::<_, String>(all)
    })?;

    let mut out = Vec::with_capacity(total);
    for chunk in results {
        out.extend(chunk?);
    }
    Ok(out)
}

#[allow(dead_code)]
fn decode_type_chunk<'a>(
    bytes: &'a [u8],
    count: usize,
    strings: &[&'a str],
) -> Result<Vec<TypeDef>, String> {
    let mut r = Reader::new(bytes);
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(decode_type_def(&mut r, strings)?);
    }
    if r.remaining() != 0 {
        return Err("trailing bytes in schema type chunk".into());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Header validation, fingerprinting, and order-sensitive equality helpers
// ---------------------------------------------------------------------------

#[allow(dead_code)]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[allow(dead_code)]
fn read_full_header<'a>(reader: &mut Reader<'a>, label: &str) -> Result<(&'a str, u64), String> {
    if reader.read_bytes(4)? != MAGIC_FULL {
        return Err(format!("invalid {label} binary magic"));
    }
    let version = reader.read_u8()?;
    if version != FORMAT_VERSION {
        return Err(format!("unsupported {label} binary version {version}"));
    }
    let version_id = reader.read_inline_str()?;
    let fingerprint = reader.read_u64_le()?;
    Ok((version_id, fingerprint))
}

#[allow(dead_code)]
fn json_order_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys.iter()).all(|(x, y)| json_order_eq(x, y))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|((kx, vx), (ky, vy))| kx == ky && json_order_eq(vx, vy))
        }
        _ => false,
    }
}

#[allow(dead_code)]
fn opt_json_order_eq(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => json_order_eq(x, y),
        _ => false,
    }
}

#[allow(dead_code)]
fn indexmap_order_eq<V>(
    a: &IndexMap<String, V>,
    b: &IndexMap<String, V>,
    eq: impl Fn(&V, &V) -> bool,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|((ka, va), (kb, vb))| ka == kb && eq(va, vb))
}

#[allow(dead_code)]
fn input_value_order_eq(a: &InputValue, b: &InputValue) -> bool {
    a.name == b.name
        && a.description == b.description
        && a.ty == b.ty
        && opt_json_order_eq(a.default_value.as_ref(), b.default_value.as_ref())
        && a.default_literal == b.default_literal
        && a.deprecation == b.deprecation
}

#[allow(dead_code)]
fn field_def_order_eq(a: &Field, b: &Field) -> bool {
    a.name == b.name
        && a.description == b.description
        && indexmap_order_eq(&a.args, &b.args, input_value_order_eq)
        && a.ty == b.ty
        && a.deprecation == b.deprecation
}

#[allow(dead_code)]
fn enum_value_order_eq(a: &EnumValue, b: &EnumValue) -> bool {
    a == b
}

#[allow(dead_code)]
fn type_def_order_eq(a: &TypeDef, b: &TypeDef) -> bool {
    a.name == b.name
        && a.kind == b.kind
        && a.description == b.description
        && indexmap_order_eq(&a.fields, &b.fields, field_def_order_eq)
        && a.interfaces == b.interfaces
        && a.possible_types == b.possible_types
        && indexmap_order_eq(&a.enum_values, &b.enum_values, enum_value_order_eq)
        && indexmap_order_eq(&a.input_fields, &b.input_fields, input_value_order_eq)
        && a.one_of == b.one_of
        && a.specified_by_url == b.specified_by_url
}

#[allow(dead_code)]
fn directive_def_order_eq(a: &DirectiveDef, b: &DirectiveDef) -> bool {
    a.name == b.name
        && a.description == b.description
        && a.locations == b.locations
        && indexmap_order_eq(&a.args, &b.args, input_value_order_eq)
        && a.repeatable == b.repeatable
}

#[allow(dead_code)]
pub(super) fn schema_order_eq(a: &Schema, b: &Schema) -> bool {
    a.description == b.description
        && a.query_type == b.query_type
        && a.mutation_type == b.mutation_type
        && a.subscription_type == b.subscription_type
        && indexmap_order_eq(&a.types, &b.types, type_def_order_eq)
        && indexmap_order_eq(&a.directives, &b.directives, directive_def_order_eq)
        && a.connections == b.connections
        && a.meta
            .iter()
            .zip(b.meta.iter())
            .all(|(ma, mb)| field_def_order_eq(ma, mb))
}

// ---------------------------------------------------------------------------
// Delta order helpers
// ---------------------------------------------------------------------------

#[allow(dead_code)]
fn diff_map<V>(
    base: &IndexMap<String, V>,
    target: &IndexMap<String, V>,
    eq: impl Fn(&V, &V) -> bool,
) -> (Vec<Option<u32>>, Vec<usize>) {
    let base_idx: HashMap<&str, u32> = base
        .keys()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i as u32))
        .collect();
    let mut order = Vec::with_capacity(target.len());
    let mut overrides = Vec::new();
    for (target_i, (k, v)) in target.iter().enumerate() {
        if let Some(&bi) = base_idx.get(k.as_str())
            && base.get_index(bi as usize).is_some_and(|(_, bv)| eq(bv, v))
        {
            order.push(Some(bi));
        } else {
            order.push(None);
            overrides.push(target_i);
        }
    }
    (order, overrides)
}

#[allow(dead_code)]
fn encode_order(out: &mut Vec<u8>, order: &[Option<u32>]) {
    write_varint(out, order.len() as u32);
    let mut i = 0usize;
    while i < order.len() {
        match order[i] {
            None => {
                out.push(ORD_OVERRIDE);
                i += 1;
            }
            Some(start) => {
                let mut run = 1u32;
                while i + (run as usize) < order.len()
                    && order[i + (run as usize)] == Some(start + run)
                {
                    run += 1;
                }
                if run > 1 {
                    out.push(ORD_BASE_RUN);
                    write_varint(out, start);
                    write_varint(out, run);
                } else {
                    out.push(ORD_BASE_ONE);
                    write_varint(out, start);
                }
                i += run as usize;
            }
        }
    }
}

#[allow(dead_code)]
fn apply_order<V>(
    reader: &mut Reader<'_>,
    mut base: Vec<Option<V>>,
    mut overrides: Vec<Option<V>>,
    key_of: impl Fn(&V) -> String,
) -> Result<IndexMap<String, V>, String> {
    let total = reader.read_varint()? as usize;
    let mut map = IndexMap::with_capacity(total);
    let mut next_override = 0usize;
    while map.len() < total {
        match reader.read_u8()? {
            ORD_OVERRIDE => {
                let item = overrides
                    .get_mut(next_override)
                    .and_then(Option::take)
                    .ok_or_else(|| "delta override index out of bounds".to_string())?;
                next_override += 1;
                map.insert(key_of(&item), item);
            }
            ORD_BASE_RUN => {
                let start = reader.read_varint()? as usize;
                let run = reader.read_varint()? as usize;
                let end = start
                    .checked_add(run)
                    .ok_or_else(|| "delta base run overflow".to_string())?;
                for idx in start..end {
                    let item = base
                        .get_mut(idx)
                        .and_then(Option::take)
                        .ok_or_else(|| format!("delta base item {idx} missing or reused"))?;
                    map.insert(key_of(&item), item);
                }
            }
            ORD_BASE_ONE => {
                let idx = reader.read_varint()? as usize;
                let item = base
                    .get_mut(idx)
                    .and_then(Option::take)
                    .ok_or_else(|| format!("delta base item {idx} missing or reused"))?;
                map.insert(key_of(&item), item);
            }
            cmd => return Err(format!("invalid delta order command {cmd}")),
        }
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// String interning (only strings occurring >= 2 times)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
fn build_intern_table<'a>(counts: HashMap<&'a str, u32>) -> (Vec<&'a str>, HashMap<&'a str, u32>) {
    let mut repeated: Vec<(&'a str, u32)> =
        counts.into_iter().filter(|&(_, cnt)| cnt >= 2).collect();
    repeated.sort_unstable_by(|(a_str, a_cnt), (b_str, b_cnt)| {
        b_cnt.cmp(a_cnt).then_with(|| a_str.cmp(b_str))
    });
    // First 64 indices fit in 1 byte even when shifted left by 1 for the inline tag bit.
    let hot = repeated.len().min(64);
    repeated[hot..].sort_unstable_by_key(|(a_str, _)| *a_str);

    let mut list = Vec::with_capacity(repeated.len());
    let mut map = HashMap::with_capacity(repeated.len());
    for (idx, (text, _)) in repeated.into_iter().enumerate() {
        list.push(text);
        map.insert(text, idx as u32);
    }
    (list, map)
}

#[allow(dead_code)]
fn write_intern_table(out: &mut Vec<u8>, list: &[&str]) {
    let mut lens_buf = Vec::with_capacity(list.len() * 2);
    let mut total_bytes = 0usize;
    for text in list {
        write_varint(&mut lens_buf, text.len() as u32);
        total_bytes += text.len();
    }
    write_varint(out, list.len() as u32);
    write_varint(out, lens_buf.len() as u32);
    write_varint(out, total_bytes as u32);
    out.extend_from_slice(&lens_buf);
    for text in list {
        out.extend_from_slice(text.as_bytes());
    }
}

#[allow(dead_code)]
fn read_intern_table<'a>(reader: &mut Reader<'a>) -> Result<Vec<&'a str>, String> {
    let count = reader.read_varint()? as usize;
    let lens_bytes_len = reader.read_varint()? as usize;
    let bytes_len = reader.read_varint()? as usize;

    let mut lens_reader = Reader::new(reader.read_bytes(lens_bytes_len)?);
    let raw = reader.read_bytes(bytes_len)?;
    let all = std::str::from_utf8(raw).map_err(|e| format!("invalid UTF-8 string table: {e}"))?;

    let mut strings = Vec::with_capacity(count);
    let mut offset = 0usize;
    for _ in 0..count {
        let len = lens_reader.read_varint()? as usize;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| "string table offset overflow".to_string())?;
        let slice = all
            .get(offset..end)
            .ok_or_else(|| "string table slice out of bounds".to_string())?;
        strings.push(slice);
        offset = end;
    }
    if lens_reader.remaining() != 0 || offset != bytes_len {
        return Err("string table length mismatch".into());
    }
    Ok(strings)
}

// ---------------------------------------------------------------------------
// String collection (Pass 1 of encode)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
fn count_str<'a>(s: &'a str, counts: &mut HashMap<&'a str, u32>) {
    *counts.entry(s).or_insert(0) += 1;
}

#[allow(dead_code)]
fn count_opt_str<'a>(s: &'a Option<String>, counts: &mut HashMap<&'a str, u32>) {
    if let Some(text) = s {
        count_str(text, counts);
    }
}

#[allow(dead_code)]
fn collect_type_ref<'a>(ty: &'a TypeRef, counts: &mut HashMap<&'a str, u32>) {
    match ty {
        TypeRef::Named(name) => count_str(name, counts),
        TypeRef::List(inner) | TypeRef::NonNull(inner) => collect_type_ref(inner, counts),
    }
}

#[allow(dead_code)]
fn collect_json<'a>(val: &'a Value, counts: &mut HashMap<&'a str, u32>) {
    match val {
        Value::String(s) => count_str(s, counts),
        Value::Array(items) => {
            for item in items {
                collect_json(item, counts);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                count_str(k, counts);
                collect_json(v, counts);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[allow(dead_code)]
fn collect_input_value_strings<'a>(v: &'a InputValue, counts: &mut HashMap<&'a str, u32>) {
    count_str(&v.name, counts);
    collect_type_ref(&v.ty, counts);
    count_opt_str(&v.description, counts);
    count_opt_str(&v.deprecation, counts);
    if let Some(default) = &v.default_value {
        collect_json(default, counts);
    }
    count_opt_str(&v.default_literal, counts);
}

#[allow(dead_code)]
fn collect_field_strings<'a>(field: &'a Field, counts: &mut HashMap<&'a str, u32>) {
    count_str(&field.name, counts);
    collect_type_ref(&field.ty, counts);
    count_opt_str(&field.description, counts);
    count_opt_str(&field.deprecation, counts);
    for arg in field.args.values() {
        collect_input_value_strings(arg, counts);
    }
}

#[allow(dead_code)]
fn collect_enum_value_strings<'a>(ev: &'a EnumValue, counts: &mut HashMap<&'a str, u32>) {
    count_str(&ev.name, counts);
    count_opt_str(&ev.description, counts);
    count_opt_str(&ev.deprecation, counts);
}

#[allow(dead_code)]
fn collect_type_def_strings<'a>(def: &'a TypeDef, counts: &mut HashMap<&'a str, u32>) {
    count_str(&def.name, counts);
    count_opt_str(&def.description, counts);
    count_opt_str(&def.specified_by_url, counts);
    for iface in &def.interfaces {
        count_str(iface, counts);
    }
    for pt in &def.possible_types {
        count_str(pt, counts);
    }
    for field in def.fields.values() {
        collect_field_strings(field, counts);
    }
    for ev in def.enum_values.values() {
        collect_enum_value_strings(ev, counts);
    }
    for input in def.input_fields.values() {
        collect_input_value_strings(input, counts);
    }
}

#[allow(dead_code)]
fn collect_directive_strings<'a>(dir: &'a DirectiveDef, counts: &mut HashMap<&'a str, u32>) {
    count_str(&dir.name, counts);
    count_opt_str(&dir.description, counts);
    for arg in dir.args.values() {
        collect_input_value_strings(arg, counts);
    }
}

#[allow(dead_code)]
fn collect_schema_strings<'a>(schema: &'a Schema, counts: &mut HashMap<&'a str, u32>) {
    count_opt_str(&schema.description, counts);
    count_str(&schema.query_type, counts);
    count_opt_str(&schema.mutation_type, counts);
    count_opt_str(&schema.subscription_type, counts);
    for def in schema.types.values() {
        collect_type_def_strings(def, counts);
    }
    for dir in schema.directives.values() {
        collect_directive_strings(dir, counts);
    }
    for (conn, node) in &schema.connections {
        count_str(conn, counts);
        count_str(node, counts);
    }
}

// ---------------------------------------------------------------------------
// Encoding helpers
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[inline]
fn write_varint(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7F) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[allow(dead_code)]
#[inline]
fn write_inline_str(out: &mut Vec<u8>, s: &str) {
    write_varint(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

#[allow(dead_code)]
#[inline]
fn write_str_field(out: &mut Vec<u8>, s: &str, intern: &HashMap<&str, u32>) {
    if let Some(&idx) = intern.get(s) {
        write_varint(out, idx << 1);
    } else {
        write_varint(out, ((s.len() as u32) << 1) | 1);
        out.extend_from_slice(s.as_bytes());
    }
}

#[allow(dead_code)]
#[inline]
fn write_opt_str_field(out: &mut Vec<u8>, s: Option<&str>, intern: &HashMap<&str, u32>) {
    match s {
        None => out.push(DESC_NONE),
        Some(text) => {
            if let Some(&idx) = intern.get(text) {
                out.push(DESC_INTERNED);
                write_varint(out, idx);
            } else {
                out.push(DESC_INLINE);
                write_inline_str(out, text);
            }
        }
    }
}

#[allow(dead_code)]
#[inline]
fn desc_mode(s: Option<&str>, intern: &HashMap<&str, u32>) -> u8 {
    match s {
        None => DESC_NONE,
        Some(text) => {
            if intern.contains_key(text) {
                DESC_INTERNED
            } else {
                DESC_INLINE
            }
        }
    }
}

#[allow(dead_code)]
#[inline]
fn write_desc_body(out: &mut Vec<u8>, s: Option<&str>, intern: &HashMap<&str, u32>) {
    if let Some(text) = s {
        if let Some(&idx) = intern.get(text) {
            write_varint(out, idx);
        } else {
            write_inline_str(out, text);
        }
    }
}

#[allow(dead_code)]
fn encode_str_vec(out: &mut Vec<u8>, list: &[String], intern: &HashMap<&str, u32>) {
    write_varint(out, list.len() as u32);
    for item in list {
        write_str_field(out, item, intern);
    }
}

#[allow(dead_code)]
fn encode_connections(
    out: &mut Vec<u8>,
    connections: &HashMap<String, String>,
    intern: &HashMap<&str, u32>,
) {
    let mut pairs: Vec<(&str, &str)> = connections
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    pairs.sort_unstable_by_key(|a| a.0);
    write_varint(out, pairs.len() as u32);
    for (conn, node) in pairs {
        write_str_field(out, conn, intern);
        write_str_field(out, node, intern);
    }
}

#[allow(dead_code)]
fn encode_type_ref(out: &mut Vec<u8>, ty: &TypeRef, intern: &HashMap<&str, u32>) {
    match ty {
        TypeRef::Named(name) => {
            out.push(TY_NAMED);
            write_str_field(out, name, intern);
        }
        TypeRef::NonNull(inner) => match inner.as_ref() {
            TypeRef::Named(name) => {
                out.push(TY_NON_NULL_NAMED);
                write_str_field(out, name, intern);
            }
            TypeRef::List(item) => match item.as_ref() {
                TypeRef::Named(name) => {
                    out.push(TY_NON_NULL_LIST_NAMED);
                    write_str_field(out, name, intern);
                }
                TypeRef::NonNull(leaf) => {
                    if let TypeRef::Named(name) = leaf.as_ref() {
                        out.push(TY_NON_NULL_LIST_NON_NULL_NAMED);
                        write_str_field(out, name, intern);
                    } else {
                        out.push(TY_NON_NULL);
                        encode_type_ref(out, inner, intern);
                    }
                }
                TypeRef::List(_) => {
                    out.push(TY_NON_NULL);
                    encode_type_ref(out, inner, intern);
                }
            },
            TypeRef::NonNull(_) => {
                out.push(TY_NON_NULL);
                encode_type_ref(out, inner, intern);
            }
        },
        TypeRef::List(inner) => match inner.as_ref() {
            TypeRef::Named(name) => {
                out.push(TY_LIST_NAMED);
                write_str_field(out, name, intern);
            }
            TypeRef::NonNull(leaf) => {
                if let TypeRef::Named(name) = leaf.as_ref() {
                    out.push(TY_LIST_NON_NULL_NAMED);
                    write_str_field(out, name, intern);
                } else {
                    out.push(TY_LIST);
                    encode_type_ref(out, inner, intern);
                }
            }
            TypeRef::List(_) => {
                out.push(TY_LIST);
                encode_type_ref(out, inner, intern);
            }
        },
    }
}

#[allow(dead_code)]
fn encode_json(out: &mut Vec<u8>, val: &Value, intern: &HashMap<&str, u32>) {
    match val {
        Value::Null => out.push(VAL_NULL),
        Value::Bool(false) => out.push(VAL_FALSE),
        Value::Bool(true) => out.push(VAL_TRUE),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push(VAL_I64);
                out.extend_from_slice(&i.to_le_bytes());
            } else if let Some(u) = n.as_u64() {
                out.push(VAL_U64);
                out.extend_from_slice(&u.to_le_bytes());
            } else if let Some(f) = n.as_f64() {
                out.push(VAL_F64);
                out.extend_from_slice(&f.to_le_bytes());
            } else {
                out.push(VAL_NULL);
            }
        }
        Value::String(s) => {
            out.push(VAL_STRING);
            write_str_field(out, s, intern);
        }
        Value::Array(items) => {
            out.push(VAL_ARRAY);
            write_varint(out, items.len() as u32);
            for item in items {
                encode_json(out, item, intern);
            }
        }
        Value::Object(map) => {
            out.push(VAL_OBJECT);
            write_varint(out, map.len() as u32);
            for (k, v) in map {
                write_str_field(out, k, intern);
                encode_json(out, v, intern);
            }
        }
    }
}

#[allow(dead_code)]
fn encode_input_value(out: &mut Vec<u8>, v: &InputValue, intern: &HashMap<&str, u32>) {
    let mut flags = desc_mode(v.description.as_deref(), intern);
    if v.deprecation.is_some() {
        flags |= 1 << 2;
    }
    if v.default_value.is_some() {
        flags |= 1 << 3;
    }
    if v.default_literal.is_some() {
        flags |= 1 << 4;
    }
    out.push(flags);
    write_str_field(out, &v.name, intern);
    encode_type_ref(out, &v.ty, intern);
    write_desc_body(out, v.description.as_deref(), intern);
    if let Some(dep) = &v.deprecation {
        write_str_field(out, dep, intern);
    }
    if let Some(default) = &v.default_value {
        encode_json(out, default, intern);
    }
    if let Some(lit) = &v.default_literal {
        write_str_field(out, lit, intern);
    }
}

#[allow(dead_code)]
fn encode_field(out: &mut Vec<u8>, field: &Field, intern: &HashMap<&str, u32>) {
    let mut flags = desc_mode(field.description.as_deref(), intern);
    if field.deprecation.is_some() {
        flags |= 1 << 2;
    }
    if !field.args.is_empty() {
        flags |= 1 << 3;
    }
    out.push(flags);
    write_str_field(out, &field.name, intern);
    encode_type_ref(out, &field.ty, intern);
    write_desc_body(out, field.description.as_deref(), intern);
    if let Some(dep) = &field.deprecation {
        write_str_field(out, dep, intern);
    }
    if !field.args.is_empty() {
        write_varint(out, field.args.len() as u32);
        for arg in field.args.values() {
            encode_input_value(out, arg, intern);
        }
    }
}

#[allow(dead_code)]
fn encode_enum_value(out: &mut Vec<u8>, ev: &EnumValue, intern: &HashMap<&str, u32>) {
    let mut flags = desc_mode(ev.description.as_deref(), intern);
    if ev.deprecation.is_some() {
        flags |= 1 << 2;
    }
    out.push(flags);
    write_str_field(out, &ev.name, intern);
    write_desc_body(out, ev.description.as_deref(), intern);
    if let Some(dep) = &ev.deprecation {
        write_str_field(out, dep, intern);
    }
}

#[allow(dead_code)]
fn kind_to_u8(kind: Kind) -> u8 {
    match kind {
        Kind::Scalar => 0,
        Kind::Object => 1,
        Kind::Interface => 2,
        Kind::Union => 3,
        Kind::Enum => 4,
        Kind::InputObject => 5,
    }
}

#[allow(dead_code)]
fn encode_type_def(out: &mut Vec<u8>, def: &TypeDef, intern: &HashMap<&str, u32>) {
    let mut header = kind_to_u8(def.kind);
    header |= desc_mode(def.description.as_deref(), intern) << 3;
    if def.one_of {
        header |= 1 << 5;
    }
    if def.specified_by_url.is_some() {
        header |= 1 << 6;
    }
    out.push(header);
    write_str_field(out, &def.name, intern);
    write_desc_body(out, def.description.as_deref(), intern);
    if let Some(url) = &def.specified_by_url {
        write_str_field(out, url, intern);
    }
    match def.kind {
        Kind::Scalar => {}
        Kind::Object => {
            encode_str_vec(out, &def.interfaces, intern);
            write_varint(out, def.fields.len() as u32);
            for field in def.fields.values() {
                encode_field(out, field, intern);
            }
        }
        Kind::Interface => {
            encode_str_vec(out, &def.interfaces, intern);
            encode_str_vec(out, &def.possible_types, intern);
            write_varint(out, def.fields.len() as u32);
            for field in def.fields.values() {
                encode_field(out, field, intern);
            }
        }
        Kind::Union => {
            encode_str_vec(out, &def.possible_types, intern);
        }
        Kind::Enum => {
            write_varint(out, def.enum_values.len() as u32);
            for ev in def.enum_values.values() {
                encode_enum_value(out, ev, intern);
            }
        }
        Kind::InputObject => {
            write_varint(out, def.input_fields.len() as u32);
            for input in def.input_fields.values() {
                encode_input_value(out, input, intern);
            }
        }
    }
}

#[allow(dead_code)]
fn location_to_u8(loc: DirectiveLocation) -> u8 {
    match loc {
        DirectiveLocation::Query => 0,
        DirectiveLocation::Mutation => 1,
        DirectiveLocation::Subscription => 2,
        DirectiveLocation::Field => 3,
        DirectiveLocation::FragmentDefinition => 4,
        DirectiveLocation::FragmentSpread => 5,
        DirectiveLocation::InlineFragment => 6,
        DirectiveLocation::VariableDefinition => 7,
        DirectiveLocation::Schema => 8,
        DirectiveLocation::Scalar => 9,
        DirectiveLocation::Object => 10,
        DirectiveLocation::FieldDefinition => 11,
        DirectiveLocation::ArgumentDefinition => 12,
        DirectiveLocation::Interface => 13,
        DirectiveLocation::Union => 14,
        DirectiveLocation::Enum => 15,
        DirectiveLocation::EnumValue => 16,
        DirectiveLocation::InputObject => 17,
        DirectiveLocation::InputFieldDefinition => 18,
    }
}

#[allow(dead_code)]
fn encode_directive(out: &mut Vec<u8>, dir: &DirectiveDef, intern: &HashMap<&str, u32>) {
    let mut flags = desc_mode(dir.description.as_deref(), intern);
    if dir.repeatable {
        flags |= 1 << 2;
    }
    if !dir.args.is_empty() {
        flags |= 1 << 3;
    }
    out.push(flags);
    write_str_field(out, &dir.name, intern);
    write_desc_body(out, dir.description.as_deref(), intern);
    write_varint(out, dir.locations.len() as u32);
    for &loc in &dir.locations {
        out.push(location_to_u8(loc));
    }
    if !dir.args.is_empty() {
        write_varint(out, dir.args.len() as u32);
        for arg in dir.args.values() {
            encode_input_value(out, arg, intern);
        }
    }
}

// ---------------------------------------------------------------------------
// Decoding helpers
// ---------------------------------------------------------------------------

struct Reader<'a> {
    rest: &'a [u8],
}

#[allow(dead_code)]
impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    #[inline]
    fn remaining(&self) -> usize {
        self.rest.len()
    }

    #[inline]
    fn read_u8(&mut self) -> Result<u8, String> {
        let (&byte, tail) = self
            .rest
            .split_first()
            .ok_or_else(|| "unexpected end of schema binary".to_string())?;
        self.rest = tail;
        Ok(byte)
    }

    #[inline]
    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], String> {
        let (head, tail) = self
            .rest
            .split_at_checked(len)
            .ok_or_else(|| "unexpected end of schema binary".to_string())?;
        self.rest = tail;
        Ok(head)
    }

    #[inline]
    fn read_u64_le(&mut self) -> Result<u64, String> {
        let bytes: [u8; 8] = self
            .read_bytes(8)?
            .try_into()
            .map_err(|_| "unexpected end of schema binary".to_string())?;
        Ok(u64::from_le_bytes(bytes))
    }

    #[inline]
    fn read_varint(&mut self) -> Result<u32, String> {
        let b0 = self.read_u8()?;
        if b0 < 0x80 {
            return Ok(u32::from(b0));
        }
        let mut value = u32::from(b0 & 0x7F);
        let mut shift = 7u32;
        loop {
            let b = self.read_u8()?;
            if shift >= 32 {
                return Err("varint overflow in schema binary".into());
            }
            value |= u32::from(b & 0x7F) << shift;
            if b < 0x80 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    #[inline]
    fn read_inline_str(&mut self) -> Result<&'a str, String> {
        let len = self.read_varint()? as usize;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes).map_err(|e| format!("invalid inline UTF-8: {e}"))
    }

    #[inline]
    fn read_str_field<'s>(&mut self, strings: &[&'s str]) -> Result<&'s str, String>
    where
        'a: 's,
    {
        let tag = self.read_varint()?;
        if tag & 1 == 0 {
            let idx = (tag >> 1) as usize;
            strings
                .get(idx)
                .copied()
                .ok_or_else(|| format!("string index {idx} out of bounds"))
        } else {
            let len = (tag >> 1) as usize;
            let bytes = self.read_bytes(len)?;
            std::str::from_utf8(bytes).map_err(|e| format!("invalid inline UTF-8: {e}"))
        }
    }

    #[inline]
    fn read_desc(&mut self, mode: u8, strings: &[&'a str]) -> Result<Option<String>, String> {
        match mode {
            DESC_NONE => Ok(None),
            DESC_INLINE => Ok(Some(self.read_inline_str()?.to_owned())),
            DESC_INTERNED => {
                let idx = self.read_varint()? as usize;
                let s = strings
                    .get(idx)
                    .copied()
                    .ok_or_else(|| format!("description index {idx} out of bounds"))?;
                Ok(Some(s.to_owned()))
            }
            other => Err(format!("invalid description mode {other}")),
        }
    }

    #[inline]
    fn read_opt_str_field(&mut self, strings: &[&'a str]) -> Result<Option<String>, String> {
        let mode = self.read_u8()?;
        self.read_desc(mode, strings)
    }
}

#[allow(dead_code)]
fn decode_str_vec<'a>(reader: &mut Reader<'a>, strings: &[&'a str]) -> Result<Vec<String>, String> {
    let len = reader.read_varint()? as usize;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        out.push(reader.read_str_field(strings)?.to_owned());
    }
    Ok(out)
}

#[allow(dead_code)]
fn decode_directives<'a>(
    reader: &mut Reader<'a>,
    strings: &[&'a str],
) -> Result<IndexMap<String, DirectiveDef>, String> {
    let dir_count = reader.read_varint()? as usize;
    let mut directives = IndexMap::with_capacity(dir_count);
    for _ in 0..dir_count {
        let dir = decode_directive(reader, strings)?;
        directives.insert(dir.name.clone(), dir);
    }
    Ok(directives)
}

#[allow(dead_code)]
fn decode_connections<'a>(
    reader: &mut Reader<'a>,
    strings: &[&'a str],
) -> Result<HashMap<String, String>, String> {
    let conn_count = reader.read_varint()? as usize;
    let mut connections = HashMap::with_capacity(conn_count);
    for _ in 0..conn_count {
        let conn = reader.read_str_field(strings)?.to_owned();
        let node = reader.read_str_field(strings)?.to_owned();
        connections.insert(conn, node);
    }
    Ok(connections)
}

#[allow(dead_code)]
fn decode_type_ref<'a>(reader: &mut Reader<'a>, strings: &[&'a str]) -> Result<TypeRef, String> {
    match reader.read_u8()? {
        TY_NAMED => Ok(TypeRef::Named(reader.read_str_field(strings)?.to_owned())),
        TY_NON_NULL_NAMED => Ok(TypeRef::NonNull(Box::new(TypeRef::Named(
            reader.read_str_field(strings)?.to_owned(),
        )))),
        TY_LIST_NAMED => Ok(TypeRef::List(Box::new(TypeRef::Named(
            reader.read_str_field(strings)?.to_owned(),
        )))),
        TY_NON_NULL_LIST_NAMED => Ok(TypeRef::NonNull(Box::new(TypeRef::List(Box::new(
            TypeRef::Named(reader.read_str_field(strings)?.to_owned()),
        ))))),
        TY_LIST_NON_NULL_NAMED => Ok(TypeRef::List(Box::new(TypeRef::NonNull(Box::new(
            TypeRef::Named(reader.read_str_field(strings)?.to_owned()),
        ))))),
        TY_NON_NULL_LIST_NON_NULL_NAMED => Ok(TypeRef::NonNull(Box::new(TypeRef::List(Box::new(
            TypeRef::NonNull(Box::new(TypeRef::Named(
                reader.read_str_field(strings)?.to_owned(),
            ))),
        ))))),
        TY_LIST => Ok(TypeRef::List(Box::new(decode_type_ref(reader, strings)?))),
        TY_NON_NULL => Ok(TypeRef::NonNull(Box::new(decode_type_ref(
            reader, strings,
        )?))),
        tag => Err(format!("invalid TypeRef tag {tag}")),
    }
}

#[allow(dead_code)]
fn decode_json<'a>(reader: &mut Reader<'a>, strings: &[&'a str]) -> Result<Value, String> {
    match reader.read_u8()? {
        VAL_NULL => Ok(Value::Null),
        VAL_FALSE => Ok(Value::Bool(false)),
        VAL_TRUE => Ok(Value::Bool(true)),
        VAL_I64 => {
            let bytes: [u8; 8] = reader.read_bytes(8)?.try_into().unwrap();
            Ok(Value::from(i64::from_le_bytes(bytes)))
        }
        VAL_U64 => {
            let bytes: [u8; 8] = reader.read_bytes(8)?.try_into().unwrap();
            Ok(Value::from(u64::from_le_bytes(bytes)))
        }
        VAL_F64 => {
            let bytes: [u8; 8] = reader.read_bytes(8)?.try_into().unwrap();
            let f = f64::from_le_bytes(bytes);
            Ok(Number::from_f64(f).map_or(Value::Null, Value::Number))
        }
        VAL_STRING => Ok(Value::String(reader.read_str_field(strings)?.to_owned())),
        VAL_ARRAY => {
            let len = reader.read_varint()? as usize;
            let mut items = Vec::with_capacity(len);
            for _ in 0..len {
                items.push(decode_json(reader, strings)?);
            }
            Ok(Value::Array(items))
        }
        VAL_OBJECT => {
            let len = reader.read_varint()? as usize;
            let mut map = Map::with_capacity(len);
            for _ in 0..len {
                let k = reader.read_str_field(strings)?.to_owned();
                let v = decode_json(reader, strings)?;
                map.insert(k, v);
            }
            Ok(Value::Object(map))
        }
        tag => Err(format!("invalid JSON value tag {tag}")),
    }
}

#[allow(dead_code)]
fn decode_input_value<'a>(
    reader: &mut Reader<'a>,
    strings: &[&'a str],
) -> Result<InputValue, String> {
    let flags = reader.read_u8()?;
    let name = reader.read_str_field(strings)?.to_owned();
    let ty = decode_type_ref(reader, strings)?;
    let description = reader.read_desc(flags & 0x03, strings)?;
    let deprecation = if flags & (1 << 2) != 0 {
        Some(reader.read_str_field(strings)?.to_owned())
    } else {
        None
    };
    let default_value = if flags & (1 << 3) != 0 {
        Some(decode_json(reader, strings)?)
    } else {
        None
    };
    let default_literal = if flags & (1 << 4) != 0 {
        Some(reader.read_str_field(strings)?.to_owned())
    } else {
        None
    };
    Ok(InputValue {
        name,
        description,
        ty,
        default_value,
        default_literal,
        deprecation,
    })
}

#[allow(dead_code)]
fn decode_field<'a>(reader: &mut Reader<'a>, strings: &[&'a str]) -> Result<Field, String> {
    let flags = reader.read_u8()?;
    let name = reader.read_str_field(strings)?.to_owned();
    let ty = decode_type_ref(reader, strings)?;
    let description = reader.read_desc(flags & 0x03, strings)?;
    let deprecation = if flags & (1 << 2) != 0 {
        Some(reader.read_str_field(strings)?.to_owned())
    } else {
        None
    };
    let args = if flags & (1 << 3) != 0 {
        let len = reader.read_varint()? as usize;
        let mut map = IndexMap::with_capacity(len);
        for _ in 0..len {
            let input = decode_input_value(reader, strings)?;
            map.insert(input.name.clone(), input);
        }
        map
    } else {
        IndexMap::new()
    };
    Ok(Field {
        name,
        description,
        args,
        ty,
        deprecation,
    })
}

#[allow(dead_code)]
fn decode_enum_value<'a>(
    reader: &mut Reader<'a>,
    strings: &[&'a str],
) -> Result<EnumValue, String> {
    let flags = reader.read_u8()?;
    let name = reader.read_str_field(strings)?.to_owned();
    let description = reader.read_desc(flags & 0x03, strings)?;
    let deprecation = if flags & (1 << 2) != 0 {
        Some(reader.read_str_field(strings)?.to_owned())
    } else {
        None
    };
    Ok(EnumValue {
        name,
        description,
        deprecation,
    })
}

#[allow(dead_code)]
fn kind_from_u8(byte: u8) -> Result<Kind, String> {
    match byte {
        0 => Ok(Kind::Scalar),
        1 => Ok(Kind::Object),
        2 => Ok(Kind::Interface),
        3 => Ok(Kind::Union),
        4 => Ok(Kind::Enum),
        5 => Ok(Kind::InputObject),
        other => Err(format!("invalid TypeDef kind {other}")),
    }
}

#[allow(dead_code)]
fn decode_type_def<'a>(reader: &mut Reader<'a>, strings: &[&'a str]) -> Result<TypeDef, String> {
    let header = reader.read_u8()?;
    let kind = kind_from_u8(header & 0x07)?;
    let desc_mode = (header >> 3) & 0x03;
    let one_of = header & (1 << 5) != 0;
    let has_specified_by_url = header & (1 << 6) != 0;

    let name = reader.read_str_field(strings)?.to_owned();
    let description = reader.read_desc(desc_mode, strings)?;
    let specified_by_url = if has_specified_by_url {
        Some(reader.read_str_field(strings)?.to_owned())
    } else {
        None
    };

    let mut fields = IndexMap::new();
    let mut interfaces = Vec::new();
    let mut possible_types = Vec::new();
    let mut enum_values = IndexMap::new();
    let mut input_fields = IndexMap::new();

    match kind {
        Kind::Scalar => {}
        Kind::Object => {
            interfaces = decode_str_vec(reader, strings)?;
            let len = reader.read_varint()? as usize;
            fields = IndexMap::with_capacity(len);
            for _ in 0..len {
                let field = decode_field(reader, strings)?;
                fields.insert(field.name.clone(), field);
            }
        }
        Kind::Interface => {
            interfaces = decode_str_vec(reader, strings)?;
            possible_types = decode_str_vec(reader, strings)?;
            let len = reader.read_varint()? as usize;
            fields = IndexMap::with_capacity(len);
            for _ in 0..len {
                let field = decode_field(reader, strings)?;
                fields.insert(field.name.clone(), field);
            }
        }
        Kind::Union => {
            possible_types = decode_str_vec(reader, strings)?;
        }
        Kind::Enum => {
            let len = reader.read_varint()? as usize;
            enum_values = IndexMap::with_capacity(len);
            for _ in 0..len {
                let ev = decode_enum_value(reader, strings)?;
                enum_values.insert(ev.name.clone(), ev);
            }
        }
        Kind::InputObject => {
            let len = reader.read_varint()? as usize;
            input_fields = IndexMap::with_capacity(len);
            for _ in 0..len {
                let input = decode_input_value(reader, strings)?;
                input_fields.insert(input.name.clone(), input);
            }
        }
    }

    Ok(TypeDef {
        name,
        kind,
        description,
        fields,
        interfaces,
        possible_types,
        enum_values,
        input_fields,
        one_of,
        specified_by_url,
    })
}

#[allow(dead_code)]
fn location_from_u8(byte: u8) -> Result<DirectiveLocation, String> {
    match byte {
        0 => Ok(DirectiveLocation::Query),
        1 => Ok(DirectiveLocation::Mutation),
        2 => Ok(DirectiveLocation::Subscription),
        3 => Ok(DirectiveLocation::Field),
        4 => Ok(DirectiveLocation::FragmentDefinition),
        5 => Ok(DirectiveLocation::FragmentSpread),
        6 => Ok(DirectiveLocation::InlineFragment),
        7 => Ok(DirectiveLocation::VariableDefinition),
        8 => Ok(DirectiveLocation::Schema),
        9 => Ok(DirectiveLocation::Scalar),
        10 => Ok(DirectiveLocation::Object),
        11 => Ok(DirectiveLocation::FieldDefinition),
        12 => Ok(DirectiveLocation::ArgumentDefinition),
        13 => Ok(DirectiveLocation::Interface),
        14 => Ok(DirectiveLocation::Union),
        15 => Ok(DirectiveLocation::Enum),
        16 => Ok(DirectiveLocation::EnumValue),
        17 => Ok(DirectiveLocation::InputObject),
        18 => Ok(DirectiveLocation::InputFieldDefinition),
        other => Err(format!("invalid DirectiveLocation tag {other}")),
    }
}

#[allow(dead_code)]
fn decode_directive<'a>(
    reader: &mut Reader<'a>,
    strings: &[&'a str],
) -> Result<DirectiveDef, String> {
    let flags = reader.read_u8()?;
    let name = reader.read_str_field(strings)?.to_owned();
    let description = reader.read_desc(flags & 0x03, strings)?;
    let repeatable = flags & (1 << 2) != 0;
    let loc_len = reader.read_varint()? as usize;
    let mut locations = Vec::with_capacity(loc_len);
    for _ in 0..loc_len {
        locations.push(location_from_u8(reader.read_u8()?)?);
    }
    let args = if flags & (1 << 3) != 0 {
        let len = reader.read_varint()? as usize;
        let mut map = IndexMap::with_capacity(len);
        for _ in 0..len {
            let input = decode_input_value(reader, strings)?;
            map.insert(input.name.clone(), input);
        }
        map
    } else {
        IndexMap::new()
    };
    Ok(DirectiveDef {
        name,
        description,
        locations,
        args,
        repeatable,
    })
}
