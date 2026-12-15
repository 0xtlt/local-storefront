//! Pre-parses embedded Admin and Partner GraphQL schemas into a compact, string-interned,
//! LZ4-compressed binary format at compile time so process startup skips decompressing and
//! parsing the ~4 MB SDL.
//!
//! Reads `schemas/admin/<version>/admin.graphql.br` + `introspection.graphql` (both shipped in
//! the `.crate` package) and `schemas/partner/<version>/partner.graphql` + `introspection.graphql`.
//! The oldest version of each family is stored as a standalone binary; later versions are stored
//! as field-granular deltas against the oldest version to keep binary size compact.

#[allow(dead_code)]
#[path = "src/schema/model.rs"]
mod model;

#[allow(dead_code)]
#[path = "src/schema/sdl.rs"]
mod sdl;

#[allow(dead_code)]
#[path = "src/schema/binary.rs"]
mod binary;

use std::env;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::thread;

use model::Schema;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    // Watch the build script and shared schema parser/codec modules.
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_RC_VERSION");
    for rel in [
        "build.rs",
        "src/schema/model.rs",
        "src/schema/sdl.rs",
        "src/schema/binary.rs",
    ] {
        println!("cargo:rerun-if-changed={rel}");
    }

    let include_rc = env::var_os("CARGO_FEATURE_RC_VERSION").is_some();
    let mut admin_versions = discover_versions(&manifest_dir, "schemas/admin", "admin.graphql.br");
    let mut partner_versions =
        discover_versions(&manifest_dir, "schemas/partner", "partner.graphql");
    if !include_rc {
        admin_versions.retain(|v| v != "2027-01");
        partner_versions.retain(|v| v != "2027-01");
    }

    assert!(
        !admin_versions.is_empty(),
        "no Admin API schemas found under schemas/admin/"
    );
    assert!(
        !partner_versions.is_empty(),
        "no Partner API schemas found under schemas/partner/"
    );

    // Emit rerun-if-changed for every schema directory and input file.
    println!("cargo:rerun-if-changed=schemas/admin");
    println!("cargo:rerun-if-changed=schemas/partner");
    for version in &admin_versions {
        println!("cargo:rerun-if-changed=schemas/admin/{version}/admin.graphql.br");
        println!("cargo:rerun-if-changed=schemas/admin/{version}/introspection.graphql");
    }
    for version in &partner_versions {
        println!("cargo:rerun-if-changed=schemas/partner/{version}/partner.graphql");
        println!("cargo:rerun-if-changed=schemas/partner/{version}/introspection.graphql");
    }

    // Parse all Admin and Partner versions in parallel so build.rs finishes quickly.
    let (admin_schemas, partner_schemas) = thread::scope(|scope| {
        let admin_handles: Vec<_> = admin_versions
            .iter()
            .map(|version| {
                let dir = manifest_dir.join("schemas/admin").join(version);
                scope.spawn(move || parse_brotli_schema(&dir, "admin.graphql.br"))
            })
            .collect();

        let partner_handles: Vec<_> = partner_versions
            .iter()
            .map(|version| {
                let dir = manifest_dir.join("schemas/partner").join(version);
                scope.spawn(move || parse_plain_schema(&dir, "partner.graphql"))
            })
            .collect();

        let admin: Vec<Schema> = admin_handles
            .into_iter()
            .map(|h| h.join().expect("admin schema parser thread panicked"))
            .collect();
        let partner: Vec<Schema> = partner_handles
            .into_iter()
            .map(|h| h.join().expect("partner schema parser thread panicked"))
            .collect();

        (admin, partner)
    });

    write_family(&out_dir, "admin", &admin_versions, &admin_schemas);
    write_family(&out_dir, "partner", &partner_versions, &partner_schemas);
}

fn discover_versions(manifest_dir: &Path, rel_dir: &str, schema_file: &str) -> Vec<String> {
    let dir = manifest_dir.join(rel_dir);
    let mut versions = Vec::new();
    let entries =
        fs::read_dir(&dir).unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.expect("failed to read schema directory entry");
        let path = entry.path();
        if path.is_dir()
            && path.join(schema_file).is_file()
            && path.join("introspection.graphql").is_file()
            && let Some(name) = entry.file_name().to_str()
        {
            versions.push(name.to_owned());
        }
    }
    versions.sort_by(|a, b| (a == "unstable", a.as_str()).cmp(&(b == "unstable", b.as_str())));
    versions
}

fn parse_brotli_schema(dir: &Path, file: &str) -> Schema {
    let br_path = dir.join(file);
    let compressed =
        fs::read(&br_path).unwrap_or_else(|e| panic!("failed to read {}: {e}", br_path.display()));
    let mut raw = Vec::with_capacity(compressed.len() * 11);
    brotli_decompressor::BrotliDecompress(&mut Cursor::new(&compressed), &mut raw)
        .unwrap_or_else(|e| panic!("failed to decompress {}: {e}", br_path.display()));
    let sdl = String::from_utf8(raw)
        .unwrap_or_else(|e| panic!("{} is not valid UTF-8: {e}", br_path.display()));
    let intro_path = dir.join("introspection.graphql");
    let introspection = fs::read_to_string(&intro_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", intro_path.display()));
    sdl::build(&sdl, &introspection)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", br_path.display()))
}

fn parse_plain_schema(dir: &Path, file: &str) -> Schema {
    let sdl_path = dir.join(file);
    let sdl = fs::read_to_string(&sdl_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", sdl_path.display()));
    let intro_path = dir.join("introspection.graphql");
    let introspection = fs::read_to_string(&intro_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", intro_path.display()));
    sdl::build(&sdl, &introspection)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", sdl_path.display()))
}

fn write_family(out_dir: &Path, prefix: &str, versions: &[String], schemas: &[Schema]) {
    let base = &schemas[0];
    let base_id = format!("{prefix}-{}", versions[0]);
    let base_encoded = binary::encode(&base_id, base);
    thread::scope(|scope| {
        for (idx, (version, schema)) in versions.iter().zip(schemas.iter()).enumerate() {
            let out_path = out_dir.join(format!("{prefix}-{version}.schema.lz4"));
            let base_encoded = &base_encoded;
            scope.spawn(move || {
                let compressed = if idx == 0 {
                    lz4_flex::block::compress_prepend_size(base_encoded)
                } else {
                    let encoded = binary::encode_delta(base, base_encoded, schema);
                    lz4_flex::block::compress_prepend_size(&encoded)
                };
                fs::write(&out_path, &compressed)
                    .unwrap_or_else(|e| panic!("failed to write {}: {e}", out_path.display()));
            });
        }
    });
}
