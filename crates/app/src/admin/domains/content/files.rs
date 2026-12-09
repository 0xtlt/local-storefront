//! Files: `fileCreate`, `fileUpdate`, `fileDelete`, `fileByIdentifier`, `filesCount`,
//! `Directory.files`, and the search and sort of `files`.
//!
//! As shopify.dev's reference of 2026-10 and 2027-01 describes them:
//!
//! - `fileCreate` takes up to 250 files, each from an external URL ("for images, generic files, or
//!   external videos") or a staged upload URL ("Videos and 3D models require" one), or in 2027-01
//!   a `Directory` (`contentType: DIRECTORY`, without `originalSource`, named by `filename`). Its
//!   type is `contentType`, else the source's extension (`.jpg` an image, `.mp4` a video, `.glb` a
//!   3D model, YouTube and Vimeo an external video, anything else a generic file).
//! - Top-level files and directories live under the default `'public'` path (`parentDirectoryId`
//!   is `null`, `path` is `public/<name>`). Nested entries take `parentDirectoryId` or
//!   `parentDirectoryPath` (under `public/...`, mutually exclusive).
//! - The filename is `filename`, else the last segment of the source; one already in use in the
//!   same parent directory is handled by `duplicateResolutionMode`: `APPEND_UUID` (the default)
//!   appends a UUID, `RAISE_ERROR` refuses (`FILENAME_ALREADY_EXISTS`), `REPLACE` replaces that
//!   file, keeping its id (it needs a `filename`: `MISSING_FILENAME_FOR_DUPLICATE_MODE_REPLACE`,
//!   and is not supported for directories: `INVALID_DUPLICATE_MODE_FOR_TYPE`). A `filename` on a
//!   non-directory file must keep the source's extension (`MISMATCHED_FILENAME_AND_ORIGINAL_SOURCE`).
//! - "Files are processed asynchronously": lsf has nothing to process, so a file is `READY` at
//!   once (`fileStatus`, and `status` of a medium), which the polling of a backend sees on its
//!   first read. Its URL is the source's: where the bytes are (Shopify's would be on its CDN).
//!   A source that is no staged upload is not downloaded: the file is `READY` whatever the URL
//!   answers (Shopify's would be `FAILED`, with its `fileErrors`, for a URL that answers no
//!   file), its image's `width` and `height` are `null`, and `extensions.lsf.notes` says so. A
//!   staged upload's image has the width and height of its header (PNG, JPEG, GIF, WebP;
//!   `uploads::image_size`). A video's are 1920×1080, the seed's choice.
//! - `fileUpdate` identifies a file by `id` or (in 2027-01) `path`, and changes `alt`, `filename`,
//!   the content (`originalSource`), the parent directory (`parentDirectoryId` or
//!   `parentDirectoryPath`), and the products a file is the medium of (`referencesToAdd`,
//!   `referencesToRemove`; `products/update` for each). Renaming or moving a `Directory` must be
//!   submitted alone (`BATCH_DIRECTORY_MUTATION_NOT_ALLOWED`), refuses cycles
//!   (`INVALID_DIRECTORY_MOVE`), and updates descendant paths.
//! - `fileDelete` removes files by `fileIds` and/or (in 2027-01) `paths`, refusing non-empty
//!   directories (`DIRECTORY_NOT_EMPTY`), and removes deleted files from the media of products
//!   that reference them.
//! - `fileByIdentifier` (2027-01) looks up any `File` (including `Directory`) by `id` or `path`;
//!   `filesCount` (2027-01) counts matching files generically via `ShopResolver`.
//!
//! Staged uploads (`stagedUploadsCreate` and lsf's upload endpoint) are the app family's. When a
//! source is the `resourceUrl` of a staged target that received a file, the bytes the shop keeps
//! for it ([`crate::admin::domains::app::uploads::bytes`]) give the file its name (the last segment of
//! the key, the `filename` the target was made for), its MIME type (the one it was uploaded with)
//! and its size ([`staged_upload`]). Before anything was uploaded there, the URL is read like any
//! other.
//!
//! Messages: the descriptions of the codes where Shopify does not publish them.
//!
//! Events: Shopify has no webhook topic for files in 2026-10: their changes are the events
//! `files/create`, `files/update`, `files/delete`, which no subscription can name.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use crate::admin::domains::app::uploads;
use crate::admin::domains::catalog::{gids, mime_type};
use crate::admin::graphql::{FieldContext, FieldError, Output};
use crate::admin::resolve::sort::SortValue;
use crate::admin::resolve::{Mutation, Obj, Registry, ShopResolver, UserError, payload};
use crate::admin::schema::Schema;
use crate::admin::search::SearchValue;
use crate::admin::state::{Record, ShopState, gid_type, value};

pub fn register(registry: &mut Registry) {
    registry
        .query("fileByIdentifier", file_by_identifier)
        .field(DIRECTORY_TYPE, "files", directory_files)
        .mutation("fileCreate", file_create)
        .mutation("fileUpdate", file_update)
        .mutation("fileDelete", file_delete)
        .default_text("File", |_r, record| {
            let mut texts = vec![filename_of(record)];
            texts.extend(
                record
                    .get("alt")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            );
            texts
        })
        .search_field("File", "filename", |_r, _item, record| {
            Some(vec![SearchValue::Keyword(filename_of(record))])
        })
        .search_field("File", "parent_directory_id", |_r, _item, record| {
            Some(
                record
                    .get("parentDirectoryId")
                    .and_then(Value::as_str)
                    .and_then(SearchValue::id)
                    .into_iter()
                    .collect(),
            )
        })
        .search_field("File", "parent_directory_path", |r, _item, record| {
            Some(vec![SearchValue::Keyword(parent_directory_path_of(
                r.state(),
                record,
            ))])
        })
        .search_field("File", "media_type", |_r, _item, record| {
            Some(vec![SearchValue::Keyword(
                media_type_of(record).to_string(),
            )])
        })
        .search_field("File", "status", |_r, _item, record| {
            Some(
                record
                    .get("fileStatus")
                    .or_else(|| record.get("status"))
                    .and_then(Value::as_str)
                    .map(|status| SearchValue::Keyword(status.to_string()))
                    .into_iter()
                    .collect(),
            )
        })
        .sort_key("File", "FILENAME", |r, item| {
            SortValue::of(
                r.item_map(item)
                    .map(|record| json!(filename_of(record)))
                    .as_ref(),
            )
        })
        .sort_key("File", "ORIGINAL_UPLOAD_SIZE", |r, item| {
            SortValue::of(
                r.item_map(item)
                    .and_then(file_size)
                    .map(|size| json!(size))
                    .as_ref(),
            )
        });
    for type_name in ALL_FILE_TYPES {
        registry
            .field(type_name, "name", file_name_field)
            .field(type_name, "path", file_path_field)
            .field(
                type_name,
                "parentDirectoryId",
                file_parent_directory_id_field,
            );
    }
}

/// The most files one `fileCreate` creates.
const MAX_FILES: usize = 250;

/// Maximum alt text length in characters (`FilesErrorCode::ALT_VALUE_LIMIT_EXCEEDED`).
const MAX_ALT_CHARS: usize = 512;

/// The default root namespace for store files and directories.
const PUBLIC_ROOT: &str = "public";

/// Directory names reserved by Shopify (`FilesErrorCode::RESERVED_DIRECTORY_NAME`).
const RESERVED_DIRECTORY_NAMES: &[&str] = &["public", "private"];

/// The GraphQL type name for file directories (2027-01+).
const DIRECTORY_TYPE: &str = "Directory";

/// What the shop knows of a file uploaded to a staged target: its name, its MIME type, its size
/// in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedUpload {
    pub filename: String,
    pub mime_type: String,
    pub size: u64,
    /// An image's width and height, read from its header (`uploads::image_size`).
    pub dimensions: Option<(u32, u32)>,
}

/// The upload behind a staged target's `resourceUrl` (or its key), when a file was uploaded
/// there: the name is the last segment of the key (`tmp/<shop>/files/<uuid>/manual.pdf`), the
/// target's `filename`; the MIME type is the one the upload was sent with, without its
/// parameters (`text/plain; charset=utf-8` is `text/plain`).
pub fn staged_upload(state: &ShopState, url: &str) -> Option<StagedUpload> {
    let blob = uploads::bytes(state, url)?;
    let key = uploads::key_of(url)?;
    let mime_type = blob
        .content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    Some(StagedUpload {
        filename: last_segment(&key),
        mime_type: if mime_type.is_empty() {
            "application/octet-stream".to_string()
        } else {
            mime_type
        },
        size: blob.bytes.len() as u64,
        dimensions: uploads::image_size(&blob.bytes),
    })
}

/// The URL of a file's bytes.
fn url_of(record: &Record) -> String {
    let candidates = [
        record.get("url"),
        record
            .get("originalSource")
            .and_then(|source| source.get("url")),
        record.get("image").and_then(|image| image.get("url")),
        record.get("originUrl"),
    ];
    candidates
        .into_iter()
        .flatten()
        .find_map(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The last segment of a URL's path, without its query.
fn last_segment(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/').next().unwrap_or(path).to_string()
}

/// A file's name: its `name`, else its `filename`, else the last segment of its URL.
pub fn filename_of(record: &Record) -> String {
    record
        .get("name")
        .or_else(|| record.get("filename"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map_or_else(|| last_segment(&url_of(record)), str::to_string)
}

/// The `media_type` search value of a file record.
fn media_type_of(record: &Record) -> &'static str {
    match record.get("__typename").and_then(Value::as_str) {
        Some("MediaImage") => "IMAGE",
        Some("Video") => "VIDEO",
        Some("ExternalVideo") => "EXTERNAL_VIDEO",
        Some("Model3d") => "MODEL_3D",
        Some(DIRECTORY_TYPE) => "DIRECTORY",
        _ => "GENERIC_FILE",
    }
}

/// Normalizes and validates a file or directory path under the default `'public'` root.
///
/// Rejects blank paths, paths outside `'public'`, empty segments (`//`), traversal segments
/// (`.` / `..`), backslashes, and NUL bytes.
fn normalize_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let trimmed = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return None;
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.first().copied() != Some(PUBLIC_ROOT) {
        return None;
    }
    if segments.iter().any(|segment| {
        segment.is_empty() || *segment == "." || *segment == ".." || segment.contains(['\\', '\0'])
    }) {
        return None;
    }
    Some(segments.join("/"))
}

/// Whether `name` is a valid single path segment for a file or directory.
fn valid_entry_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// Whether `name` is a reserved directory name (`public`, `private`).
fn is_reserved_directory_name(name: &str) -> bool {
    RESERVED_DIRECTORY_NAMES
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

/// The full path of a file or directory from the `'public'` root.
fn path_of(state: &ShopState, record: &Record) -> String {
    path_of_depth(state, record, 0)
}

fn path_of_depth(state: &ShopState, record: &Record, depth: usize) -> String {
    if let Some(path) = record
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
    {
        return path.to_string();
    }
    format!(
        "{}/{}",
        parent_directory_path_depth(state, record, depth),
        filename_of(record)
    )
}

/// The parent directory path of a file or directory (`"public"` at the top level).
fn parent_directory_path_of(state: &ShopState, record: &Record) -> String {
    parent_directory_path_depth(state, record, 0)
}

fn parent_directory_path_depth(state: &ShopState, record: &Record, depth: usize) -> String {
    if depth < 64
        && let Some(parent_id) = record.get("parentDirectoryId").and_then(Value::as_str)
        && let Some(parent) = state.get(parent_id)
    {
        return path_of_depth(state, parent, depth + 1);
    }
    PUBLIC_ROOT.to_string()
}

fn file_name_field(
    r: &ShopResolver<'_>,
    _ctx: &FieldContext<'_>,
    object: &Obj,
) -> Result<Output<Obj>, FieldError> {
    Ok(match r.map_of(object) {
        Some(record) => Output::value(filename_of(record)),
        None => Output::value(""),
    })
}

fn file_path_field(
    r: &ShopResolver<'_>,
    _ctx: &FieldContext<'_>,
    object: &Obj,
) -> Result<Output<Obj>, FieldError> {
    Ok(match r.map_of(object) {
        Some(record) => Output::value(path_of(r.state(), record)),
        None => Output::value(""),
    })
}

fn file_parent_directory_id_field(
    r: &ShopResolver<'_>,
    _ctx: &FieldContext<'_>,
    object: &Obj,
) -> Result<Output<Obj>, FieldError> {
    Ok(
        match r
            .map_of(object)
            .and_then(|record| record.get("parentDirectoryId"))
            .and_then(Value::as_str)
        {
            Some(parent_id) => Output::value(parent_id.to_string()),
            None => Output::Null,
        },
    )
}

/// `QueryRoot.fileByIdentifier(identifier: FileIdentifierInput!): File` (2027-01).
fn file_by_identifier(
    r: &ShopResolver<'_>,
    ctx: &FieldContext<'_>,
    _object: &Obj,
) -> Result<Output<Obj>, FieldError> {
    let Some(identifier) = ctx.arg_object("identifier") else {
        return Ok(Output::Null);
    };
    if let Some(id) = identifier.get("id").and_then(Value::as_str) {
        return Ok(Output::object_or_null(r.reference(id, "File")));
    }
    if let Some(raw_path) = identifier.get("path").and_then(Value::as_str) {
        let Some(norm) = normalize_path(raw_path) else {
            return Ok(Output::Null);
        };
        let found = file_at_path(r.state(), ctx.schema(), &norm);
        return Ok(Output::object_or_null(found.map(|id| Obj::record(&id))));
    }
    Ok(Output::Null)
}

/// `Directory.files(...): FileConnection!` (2027-01): direct children of a directory.
fn directory_files(
    r: &ShopResolver<'_>,
    ctx: &FieldContext<'_>,
    object: &Obj,
) -> Result<Output<Obj>, FieldError> {
    let Some(dir_id) = object.key().or_else(|| {
        r.map_of(object)
            .and_then(|record| record.get("id"))
            .and_then(Value::as_str)
    }) else {
        return r.connection(ctx, Vec::new());
    };
    let children: Vec<Value> = r
        .records_of("File")
        .into_iter()
        .filter(|item| {
            r.item_map(item)
                .and_then(|record| record.get("parentDirectoryId"))
                .and_then(Value::as_str)
                == Some(dir_id)
        })
        .collect();
    r.connection(ctx, children)
}

/// A file's size in bytes, when lsf knows it.
fn file_size(record: &Record) -> Option<i64> {
    record
        .get("originalFileSize")
        .or_else(|| record.get("originalSource")?.get("fileSize"))
        .or_else(|| record.get("originalSource")?.get("filesize"))
        .and_then(Value::as_i64)
}

/// The extension of a name, lowercase.
fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The `FileContentType` of a source without one: by its host and its extension.
fn content_type_of(url: &str, name: &str) -> &'static str {
    let host = url
        .split("//")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ["youtube.com", "youtu.be", "vimeo.com"]
        .iter()
        .any(|known| host == *known || host.ends_with(&format!(".{known}")))
    {
        return "EXTERNAL_VIDEO";
    }
    match extension(name).as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "svg" | "bmp" | "heic" | "tif"
        | "tiff" => "IMAGE",
        "mp4" | "m4v" | "mov" | "webm" => "VIDEO",
        "glb" | "usdz" => "MODEL_3D",
        _ => "FILE",
    }
}

/// The record type of a `FileContentType`.
fn record_type(content_type: &str) -> &'static str {
    match content_type {
        "DIRECTORY" => DIRECTORY_TYPE,
        "IMAGE" => "MediaImage",
        "VIDEO" => "Video",
        "EXTERNAL_VIDEO" => "ExternalVideo",
        "MODEL_3D" => "Model3d",
        _ => "GenericFile",
    }
}

/// The types a `File` is, in the order the shop's files are listed.
pub const FILE_TYPES: [&str; 5] = [
    "MediaImage",
    "Video",
    "ExternalVideo",
    "Model3d",
    "GenericFile",
];

/// Every concrete type implementing `File`, including 2027-01 `Directory`.
const ALL_FILE_TYPES: [&str; 6] = [
    "MediaImage",
    "Video",
    "ExternalVideo",
    "Model3d",
    "GenericFile",
    DIRECTORY_TYPE,
];

/// Whether `kind` is a valid `File` record type in `schema`.
fn is_file_type(schema: &Schema, kind: &str) -> bool {
    FILE_TYPES.contains(&kind) || (kind == DIRECTORY_TYPE && schema.get(DIRECTORY_TYPE).is_some())
}

/// Returns `preferred` when the active schema's `FilesErrorCode` enum defines it, otherwise
/// `fallback`.
fn files_error_code(
    schema: &Schema,
    preferred: &'static str,
    fallback: &'static str,
) -> &'static str {
    if schema
        .get("FilesErrorCode")
        .is_some_and(|def| def.enum_values.contains_key(preferred))
    {
        preferred
    } else {
        fallback
    }
}

/// Every file and directory in the shop across all `ALL_FILE_TYPES`, regardless of API version.
fn all_files_in(state: &ShopState) -> Vec<String> {
    ALL_FILE_TYPES
        .iter()
        .flat_map(|type_name| {
            state
                .keys(type_name)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The files of the shop, of every `File` type supported by `schema`.
fn files_in(state: &ShopState, schema: &Schema) -> Vec<String> {
    ALL_FILE_TYPES
        .iter()
        .filter(|type_name| is_file_type(schema, type_name))
        .flat_map(|type_name| {
            state
                .keys(type_name)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Finds any file or directory in `state` by its normalized full path (`public/...`) across all
/// `ALL_FILE_TYPES`, regardless of API version. Used for path collision checks.
fn any_file_at_path(state: &ShopState, path: &str) -> Option<String> {
    all_files_in(state).into_iter().find(|id| {
        state
            .get(id)
            .is_some_and(|record| path_of(state, record) == path)
    })
}

/// Finds a file or directory in `state` by its normalized full path (`public/...`), restricted to
/// `File` types present in `schema`. Used for client-addressed identifier lookups.
fn file_at_path(state: &ShopState, schema: &Schema, path: &str) -> Option<String> {
    files_in(state, schema).into_iter().find(|id| {
        state
            .get(id)
            .is_some_and(|record| path_of(state, record) == path)
    })
}

/// The fields of a file of `type_name` from a source: what both a new file and a replaced one
/// take.
fn content(
    type_name: &str,
    url: &str,
    name: &str,
    alt: Option<&str>,
    staged: Option<&StagedUpload>,
    mime: &str,
) -> Map<String, Value> {
    let format = extension(name);
    let size = staged.map(|upload| upload.size);
    let (width, height) = staged
        .and_then(|upload| upload.dimensions)
        .map_or((Value::Null, Value::Null), |(width, height)| {
            (json!(width), json!(height))
        });
    let fields = match type_name {
        DIRECTORY_TYPE => json!({
            "preview": null,
        }),
        "MediaImage" => {
            let image = json!({"url": url, "altText": alt, "width": width, "height": height});
            json!({
                "mediaContentType": "IMAGE",
                "mimeType": mime,
                "image": image,
                "preview": {"image": image, "status": "READY"},
                "originalSource": {"url": url, "fileSize": size},
                "status": "READY",
                "mediaErrors": [],
                "mediaWarnings": [],
            })
        }
        "Video" => {
            let source = json!({
                "url": url, "mimeType": mime, "format": format, "width": 1920, "height": 1080,
                "fileSize": size,
            });
            json!({
                "mediaContentType": "VIDEO",
                "filename": name,
                "sources": [source],
                "originalSource": source,
                "preview": {"image": null, "status": "READY"},
                "status": "READY",
                "mediaErrors": [],
                "mediaWarnings": [],
            })
        }
        "Model3d" => {
            let source = json!({"url": url, "mimeType": mime, "format": format, "filesize": size.unwrap_or(0)});
            json!({
                "mediaContentType": "MODEL_3D",
                "filename": name,
                "sources": [source],
                "originalSource": source,
                "preview": {"image": null, "status": "READY"},
                "status": "READY",
                "mediaErrors": [],
                "mediaWarnings": [],
            })
        }
        "ExternalVideo" => {
            let host = if url.contains("vimeo") {
                "VIMEO"
            } else {
                "YOUTUBE"
            };
            json!({
                "mediaContentType": "EXTERNAL_VIDEO",
                "host": host,
                "originUrl": url,
                "embedUrl": url,
                "embeddedUrl": url,
                "preview": {"image": null, "status": "READY"},
                "status": "READY",
                "mediaErrors": [],
                "mediaWarnings": [],
            })
        }
        _ => json!({
            "url": url,
            "mimeType": mime,
            "originalFileSize": size,
        }),
    };
    let mut fields = value::object(fields);
    fields.insert("fileStatus".into(), json!("READY"));
    fields.insert("fileErrors".into(), json!([]));
    fields
}

/// What `extensions.lsf.notes` says of a source that is no staged upload: lsf does not download
/// it, so the file is `READY` whatever the URL answers (Shopify's would be `FAILED` with its
/// `fileErrors` when the URL does not answer an image), and an image's size is unknown.
fn not_fetched(mutation: &str, url: &str) -> String {
    format!(
        "{mutation}: lsf did not download {url}: the file is READY without checking that the URL answers, and an image's width and height are null. Upload the file through stagedUploadsCreate to give lsf its bytes."
    )
}

/// A source URL lsf takes: `http` or `https`, with a host.
fn valid_source(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        && rest.split('/').next().is_some_and(|host| !host.is_empty())
}

/// Where a planned `fileCreate` entry will live.
#[derive(Clone)]
enum ParentRef {
    Root,
    Existing(String),
    Planned(usize),
}

/// A file `fileCreate` checked, ready to write.
struct Planned {
    type_name: &'static str,
    url: String,
    name: String,
    path: String,
    parent: ParentRef,
    alt: Option<String>,
    staged: Option<StagedUpload>,
    mime: String,
    replaces: Option<String>,
}

/// Resolves `parentDirectoryId` or `parentDirectoryPath` on a `FileCreateInput`.
fn resolve_create_parent(
    state: &ShopState,
    schema: &Schema,
    planned: &[Planned],
    input: &Map<String, Value>,
    index: &str,
) -> Result<(ParentRef, String), UserError> {
    let parent_id_val = input.get("parentDirectoryId").filter(|v| !v.is_null());
    let parent_path_val = input.get("parentDirectoryPath").filter(|v| !v.is_null());
    if parent_id_val.is_some() && parent_path_val.is_some() {
        return Err(UserError::new(
            &["files", index, "parentDirectoryId"],
            "parentDirectoryId and parentDirectoryPath cannot be used together.",
        )
        .code("INVALID"));
    }
    if let Some(raw_id) = parent_id_val.and_then(Value::as_str) {
        let pid = raw_id.trim();
        if pid.is_empty() {
            return Err(UserError::new(
                &["files", index, "parentDirectoryId"],
                "Parent directory ID cannot be blank.",
            )
            .code("BLANK"));
        }
        let Some(dir_record) = state
            .get(pid)
            .filter(|_| state.type_of(pid) == Some(DIRECTORY_TYPE))
        else {
            return Err(UserError::new(
                &["files", index, "parentDirectoryId"],
                format!("Parent directory {pid} does not exist."),
            )
            .code("FILE_DOES_NOT_EXIST"));
        };
        return Ok((
            ParentRef::Existing(pid.to_string()),
            path_of(state, dir_record),
        ));
    }
    if let Some(raw_path) = parent_path_val.and_then(Value::as_str) {
        if raw_path.trim().is_empty() {
            return Err(UserError::new(
                &["files", index, "parentDirectoryPath"],
                "Parent directory path cannot be blank.",
            )
            .code("BLANK"));
        }
        let Some(norm) = normalize_path(raw_path) else {
            return Err(UserError::new(
                &["files", index, "parentDirectoryPath"],
                format!("Parent directory path '{raw_path}' is invalid."),
            )
            .code("INVALID"));
        };
        if norm == PUBLIC_ROOT {
            return Ok((ParentRef::Root, PUBLIC_ROOT.to_string()));
        }
        if let Some(existing_id) = file_at_path(state, schema, &norm) {
            if state.type_of(&existing_id) == Some(DIRECTORY_TYPE) {
                return Ok((ParentRef::Existing(existing_id), norm));
            }
            return Err(UserError::new(
                &["files", index, "parentDirectoryPath"],
                format!("Parent directory path '{norm}' is not a directory."),
            )
            .code("INVALID"));
        }
        if let Some((planned_idx, item)) = planned
            .iter()
            .enumerate()
            .find(|(_, item)| item.path == norm)
        {
            if item.type_name == DIRECTORY_TYPE {
                return Ok((ParentRef::Planned(planned_idx), norm));
            }
            return Err(UserError::new(
                &["files", index, "parentDirectoryPath"],
                format!("Parent directory path '{norm}' is not a directory."),
            )
            .code("INVALID"));
        }
        return Err(UserError::new(
            &["files", index, "parentDirectoryPath"],
            format!("Parent directory '{norm}' does not exist."),
        )
        .code("FILE_DOES_NOT_EXIST"));
    }
    Ok((ParentRef::Root, PUBLIC_ROOT.to_string()))
}

fn file_create(mutation: &mut Mutation<'_>, ctx: &FieldContext<'_>) -> Result<Value, FieldError> {
    let inputs: Vec<Map<String, Value>> = ctx
        .arg("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|input| input.as_object().cloned())
        .collect();
    if inputs.len() > MAX_FILES {
        let error = UserError::new(
            &["files"],
            format!(
                "The maximum number of files that can be created in a single batch is {MAX_FILES}."
            ),
        )
        .code("TOO_MANY_ARGUMENTS");
        return Ok(payload(json!({"files": null}), &[error]));
    }
    let state = mutation.state();
    let schema = ctx.schema();
    let mut errors = Vec::new();
    let mut planned: Vec<Planned> = Vec::new();
    let mut planned_paths: Vec<String> = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let index = index.to_string();
        let get = |name: &str| input.get(name).and_then(Value::as_str);
        if let Some(alt) = get("alt")
            && alt.chars().count() > MAX_ALT_CHARS
        {
            errors.push(
                UserError::new(
                    &["files", &index, "alt"],
                    format!("Alt text cannot exceed {MAX_ALT_CHARS} characters."),
                )
                .code("ALT_VALUE_LIMIT_EXCEEDED"),
            );
            continue;
        }
        let (parent, parent_path) =
            match resolve_create_parent(state, schema, &planned, input, &index) {
                Ok(resolved) => resolved,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
        let requested_type = get("contentType");
        let mode = get("duplicateResolutionMode").unwrap_or("APPEND_UUID");

        if requested_type == Some("DIRECTORY") {
            if let Some(source) = get("originalSource")
                && !source.trim().is_empty()
            {
                errors.push(
                    UserError::new(
                        &["files", &index, "originalSource"],
                        "originalSource is not supported for directories.",
                    )
                    .code("INVALID"),
                );
                continue;
            }
            if mode == "REPLACE" {
                errors.push(
                    UserError::new(
                        &["files", &index, "duplicateResolutionMode"],
                        "Duplicate resolution mode REPLACE is not supported for directories.",
                    )
                    .code("INVALID_DUPLICATE_MODE_FOR_TYPE"),
                );
                continue;
            }
            let Some(raw_name) = get("filename").map(str::trim).filter(|n| !n.is_empty()) else {
                errors.push(
                    UserError::new(
                        &["files", &index, "filename"],
                        "Directory filename cannot be blank.",
                    )
                    .code("BLANK"),
                );
                continue;
            };
            if !valid_entry_name(raw_name) {
                errors.push(
                    UserError::new(
                        &["files", &index, "filename"],
                        "The provided filename is invalid.",
                    )
                    .code("INVALID_FILENAME"),
                );
                continue;
            }
            if is_reserved_directory_name(raw_name) {
                errors.push(
                    UserError::new(
                        &["files", &index, "filename"],
                        "The directory name is reserved and cannot be used.",
                    )
                    .code("RESERVED_DIRECTORY_NAME"),
                );
                continue;
            }
            let mut name = raw_name.to_string();
            let mut full_path = format!("{parent_path}/{name}");
            let taken = any_file_at_path(state, &full_path)
                .or_else(|| planned_paths.contains(&full_path).then(String::new));
            if taken.is_some() {
                if mode == "RAISE_ERROR" {
                    errors.push(
                        UserError::new(&["files", &index, "filename"], "Filename already exists.")
                            .code("FILENAME_ALREADY_EXISTS"),
                    );
                    continue;
                }
                let uuid = value::uuid(&format!(
                    "dir/{parent_path}/{name}/{index}/{}",
                    state.timestamp()
                ));
                name = format!("{name}_{uuid}");
                full_path = format!("{parent_path}/{name}");
            }
            planned_paths.push(full_path.clone());
            planned.push(Planned {
                type_name: DIRECTORY_TYPE,
                url: String::new(),
                name,
                path: full_path,
                parent,
                alt: get("alt").map(str::to_string),
                staged: None,
                mime: String::new(),
                replaces: None,
            });
            continue;
        }

        let url = get("originalSource").unwrap_or_default().trim().to_string();
        if !valid_source(&url) {
            errors.push(
                UserError::new(
                    &["files", &index, "originalSource"],
                    "Image URL is invalid.",
                )
                .code("INVALID_IMAGE_SOURCE_URL"),
            );
            continue;
        }
        let staged = staged_upload(state, &url);
        let source_name = staged
            .as_ref()
            .map_or_else(|| last_segment(&url), |upload| upload.filename.clone());
        let given_name = get("filename")
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if let Some(name) = given_name {
            if !valid_entry_name(name) {
                errors.push(
                    UserError::new(
                        &["files", &index, "filename"],
                        "The provided filename is invalid.",
                    )
                    .code("INVALID_FILENAME"),
                );
                continue;
            }
            if !source_name.is_empty() && extension(name) != extension(&source_name) {
                errors.push(
                    UserError::new(
                        &["files", &index, "filename"],
                        "The filename extension does not match the original source's.",
                    )
                    .code("MISMATCHED_FILENAME_AND_ORIGINAL_SOURCE"),
                );
                continue;
            }
        }
        if mode == "REPLACE" && given_name.is_none() {
            errors.push(
                UserError::new(
                    &["files", &index, "filename"],
                    "A filename is required for the duplicate resolution mode REPLACE.",
                )
                .code("MISSING_FILENAME_FOR_DUPLICATE_MODE_REPLACE"),
            );
            continue;
        }
        let content_type = requested_type
            .map(|kind| match kind {
                "EXTERNAL_VIDEO" => "EXTERNAL_VIDEO",
                "IMAGE" => "IMAGE",
                "VIDEO" => "VIDEO",
                "MODEL_3D" => "MODEL_3D",
                _ => "FILE",
            })
            .unwrap_or_else(|| content_type_of(&url, &source_name));
        let type_name = record_type(content_type);
        let mut name = given_name.map_or(source_name, str::to_string);
        let mut full_path = format!("{parent_path}/{name}");
        let taken = if planned_paths.contains(&full_path) {
            Some(String::new())
        } else {
            any_file_at_path(state, &full_path)
        };
        let mut replaces = None;
        match (taken, mode) {
            (Some(_), "RAISE_ERROR") => {
                errors.push(
                    UserError::new(&["files", &index, "filename"], "Filename already exists.")
                        .code("FILENAME_ALREADY_EXISTS"),
                );
                continue;
            }
            (Some(existing), "REPLACE")
                if !existing.is_empty() && state.type_of(&existing) == Some(type_name) =>
            {
                replaces = Some(existing);
            }
            (Some(existing), "REPLACE") => {
                let message = if existing.is_empty() {
                    "Filename already exists."
                } else if state.type_of(&existing) == Some(DIRECTORY_TYPE) {
                    "Cannot replace a directory with a file."
                } else {
                    "Cannot replace an existing file of a different type."
                };
                errors.push(
                    UserError::new(&["files", &index, "filename"], message)
                        .code("FILENAME_ALREADY_EXISTS"),
                );
                continue;
            }
            (Some(_), _) => {
                let uuid = value::uuid(&format!("file/{url}/{index}/{}", state.timestamp()));
                name = match name.rsplit_once('.') {
                    Some((stem, extension)) => format!("{stem}_{uuid}.{extension}"),
                    None => format!("{name}_{uuid}"),
                };
                full_path = format!("{parent_path}/{name}");
            }
            (None, _) => {}
        }
        planned_paths.push(full_path.clone());
        let mime = staged
            .as_ref()
            .map_or_else(|| mime_type(&name), |upload| upload.mime_type.clone());
        planned.push(Planned {
            type_name,
            url,
            name,
            path: full_path,
            parent,
            alt: get("alt").map(str::to_string),
            staged,
            mime,
            replaces,
        });
    }
    if !errors.is_empty() {
        return Ok(payload(json!({"files": null}), &errors));
    }
    for plan in &planned {
        if plan.staged.is_none()
            && plan.type_name != "ExternalVideo"
            && plan.type_name != DIRECTORY_TYPE
        {
            mutation.note(not_fetched("fileCreate", &plan.url));
        }
    }
    let state = mutation.state_mut();
    let now = state.timestamp();
    let mut ids: Vec<String> = Vec::with_capacity(planned.len());
    for plan in planned {
        let parent_id: Option<String> = match &plan.parent {
            ParentRef::Root => None,
            ParentRef::Existing(pid) => Some(pid.clone()),
            ParentRef::Planned(idx) => ids.get(*idx).cloned(),
        };
        let fields = content(
            plan.type_name,
            &plan.url,
            &plan.name,
            plan.alt.as_deref(),
            plan.staged.as_ref(),
            &plan.mime,
        );
        if let Some(existing) = plan.replaces {
            if let Some(record) = state.get_mut(&existing) {
                record.extend(fields);
                record.insert("name".into(), json!(plan.name));
                record.insert("path".into(), json!(plan.path));
                record.insert("parentDirectoryId".into(), json!(parent_id));
                if let Some(alt) = &plan.alt {
                    record.insert("alt".into(), json!(alt));
                }
            }
            state.touch(&existing);
            state.emit("files/update", &existing);
            ids.push(existing);
            continue;
        }
        let id = state.new_gid(plan.type_name);
        let mut record = value::object(json!({
            "__typename": plan.type_name,
            "id": id,
            "name": plan.name,
            "path": plan.path,
            "parentDirectoryId": parent_id,
            "alt": plan.alt.clone().unwrap_or_default(),
            "createdAt": now,
            "updatedAt": now,
        }));
        record.extend(fields);
        if plan.type_name == "MediaImage" {
            record.insert("metafields".into(), json!([]));
        }
        state.insert(record);
        state.emit("files/create", &id);
        ids.push(id);
    }
    Ok(payload(json!({"files": ids}), &[]))
}

/// The products that have a file among their media.
fn products_with(state: &ShopState, file: &str) -> Vec<String> {
    state
        .keys("Product")
        .filter(|product| {
            state
                .get(product)
                .is_some_and(|record| gids(record.get("media")).iter().any(|media| media == file))
        })
        .map(str::to_string)
        .collect()
}

/// Adds a file to the media of a product, or takes it out.
fn set_reference(state: &mut ShopState, product: &str, file: &str, add: bool) -> bool {
    let Some(Value::Array(media)) = state
        .get_mut(product)
        .and_then(|record| record.get_mut("media"))
    else {
        return false;
    };
    let had = media.iter().any(|item| item.as_str() == Some(file));
    if add && !had {
        media.push(json!(file));
    } else if !add && had {
        media.retain(|item| item.as_str() != Some(file));
    } else {
        return false;
    }
    state.touch(product);
    crate::admin::domains::catalog::refresh_product(state, product);
    state.emit("products/update", product);
    true
}

/// A validated `fileUpdate` entry ready to apply.
struct PlannedUpdate {
    id: String,
    is_directory: bool,
    old_path: String,
    new_name: String,
    new_path: String,
    new_parent_id: Option<String>,
    location_changed: bool,
}

fn file_update(mutation: &mut Mutation<'_>, ctx: &FieldContext<'_>) -> Result<Value, FieldError> {
    let inputs: Vec<Map<String, Value>> = ctx
        .arg("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|input| input.as_object().cloned())
        .collect();
    let state = mutation.state();
    let schema = ctx.schema();
    let mut errors = Vec::new();
    let mut planned: Vec<PlannedUpdate> = Vec::new();
    let mut claimed_paths: Vec<(String, String)> = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let index = index.to_string();
        let id_val = input.get("id").filter(|v| !v.is_null());
        let path_val = input.get("path").filter(|v| !v.is_null());
        let target_id = match (
            id_val.and_then(Value::as_str),
            path_val.and_then(Value::as_str),
        ) {
            (Some(_), Some(_)) => {
                errors.push(
                    UserError::new(&["files", &index], "Specify either id or path, not both.")
                        .code("TOO_MANY_ARGUMENTS"),
                );
                continue;
            }
            (None, None) => {
                errors.push(
                    UserError::new(
                        &["files", &index],
                        "At least one of id or path is required.",
                    )
                    .code("MISSING_ARGUMENTS"),
                );
                continue;
            }
            (Some(id), None) => {
                if state
                    .get(id)
                    .filter(|_| gid_type(id).is_some_and(|kind| is_file_type(schema, kind)))
                    .is_some()
                {
                    id.to_string()
                } else {
                    errors.push(
                        UserError::new(
                            &["files", &index, "id"],
                            format!("File id {id} does not exist."),
                        )
                        .code("FILE_DOES_NOT_EXIST"),
                    );
                    continue;
                }
            }
            (None, Some(raw_path)) => {
                if raw_path.trim().is_empty() {
                    errors.push(
                        UserError::new(&["files", &index, "path"], "Path cannot be blank.")
                            .code("BLANK"),
                    );
                    continue;
                }
                let Some(norm) = normalize_path(raw_path) else {
                    errors.push(
                        UserError::new(
                            &["files", &index, "path"],
                            format!("Path '{raw_path}' is invalid."),
                        )
                        .code("INVALID"),
                    );
                    continue;
                };
                match file_at_path(state, schema, &norm) {
                    Some(found) => found,
                    None => {
                        errors.push(
                            UserError::new(
                                &["files", &index, "path"],
                                format!("File at path '{norm}' does not exist."),
                            )
                            .code("FILE_DOES_NOT_EXIST"),
                        );
                        continue;
                    }
                }
            }
        };
        let Some(record) = state.get(&target_id) else {
            continue;
        };
        let is_directory = state.type_of(&target_id) == Some(DIRECTORY_TYPE);
        let old_name = filename_of(record);
        let old_parent_id = record
            .get("parentDirectoryId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let old_parent_path = parent_directory_path_of(state, record);
        let old_path = path_of(state, record);

        let parent_id_arg = input.get("parentDirectoryId").filter(|v| !v.is_null());
        let parent_path_arg = input.get("parentDirectoryPath").filter(|v| !v.is_null());
        let filename_arg = input.get("filename").filter(|v| !v.is_null());
        let moves = parent_id_arg.is_some() || parent_path_arg.is_some();
        let renames = filename_arg.is_some();

        if is_directory && (moves || renames) && inputs.len() > 1 {
            errors.push(
                UserError::new(
                    &["files", &index],
                    "A directory rename or move must be submitted on its own.",
                )
                .code("BATCH_DIRECTORY_MUTATION_NOT_ALLOWED"),
            );
            continue;
        }

        if let Some(alt) = input.get("alt").and_then(Value::as_str)
            && alt.chars().count() > MAX_ALT_CHARS
        {
            errors.push(
                UserError::new(
                    &["files", &index, "alt"],
                    format!("Alt text cannot exceed {MAX_ALT_CHARS} characters."),
                )
                .code("ALT_VALUE_LIMIT_EXCEEDED"),
            );
        }

        if let Some(source) = input.get("originalSource").and_then(Value::as_str) {
            if is_directory {
                errors.push(
                    UserError::new(
                        &["files", &index, "originalSource"],
                        "originalSource is not supported for directories.",
                    )
                    .code("INVALID"),
                );
            } else if !valid_source(source) {
                errors.push(
                    UserError::new(
                        &["files", &index, "originalSource"],
                        "Image URL is invalid.",
                    )
                    .code("INVALID_IMAGE_SOURCE_URL"),
                );
            }
        }
        if is_directory
            && input
                .get("previewImageSource")
                .is_some_and(|v| !v.is_null())
        {
            errors.push(
                UserError::new(
                    &["files", &index, "previewImageSource"],
                    "previewImageSource is not supported for directories.",
                )
                .code("INVALID"),
            );
        }

        let mut new_name = old_name.clone();
        let mut name_valid = true;
        if let Some(raw_name) = filename_arg.and_then(Value::as_str) {
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                errors.push(
                    UserError::new(&["files", &index, "filename"], "Filename cannot be blank.")
                        .code(files_error_code(schema, "BLANK", "INVALID_FILENAME")),
                );
                name_valid = false;
            } else if !valid_entry_name(trimmed) {
                errors.push(
                    UserError::new(
                        &["files", &index, "filename"],
                        "The provided filename is invalid.",
                    )
                    .code("INVALID_FILENAME"),
                );
                name_valid = false;
            } else if is_directory {
                if is_reserved_directory_name(trimmed) {
                    errors.push(
                        UserError::new(
                            &["files", &index, "filename"],
                            "The directory name is reserved and cannot be used.",
                        )
                        .code("RESERVED_DIRECTORY_NAME"),
                    );
                    name_valid = false;
                } else {
                    new_name = trimmed.to_string();
                }
            } else if extension(trimmed) != extension(&old_name) {
                errors.push(
                    UserError::new(
                        &["files", &index, "filename"],
                        "The filename extension can't be changed.",
                    )
                    .code("INVALID_FILENAME_EXTENSION"),
                );
                name_valid = false;
            } else {
                new_name = trimmed.to_string();
            }
        }

        let mut new_parent_id = old_parent_id.clone();
        let mut new_parent_path = old_parent_path.clone();
        let mut parent_valid = true;
        let move_field = if parent_id_arg.is_some() {
            "parentDirectoryId"
        } else {
            "parentDirectoryPath"
        };
        if parent_id_arg.is_some() && parent_path_arg.is_some() {
            errors.push(
                UserError::new(
                    &["files", &index, "parentDirectoryId"],
                    "parentDirectoryId and parentDirectoryPath cannot be used together.",
                )
                .code("INVALID"),
            );
            parent_valid = false;
        } else if let Some(raw_pid) = parent_id_arg.and_then(Value::as_str) {
            let pid = raw_pid.trim();
            if pid.is_empty() {
                errors.push(
                    UserError::new(
                        &["files", &index, "parentDirectoryId"],
                        "Parent directory ID cannot be blank.",
                    )
                    .code("BLANK"),
                );
                parent_valid = false;
            } else if let Some(dir_record) = state
                .get(pid)
                .filter(|_| state.type_of(pid) == Some(DIRECTORY_TYPE))
            {
                new_parent_id = Some(pid.to_string());
                new_parent_path = path_of(state, dir_record);
            } else {
                errors.push(
                    UserError::new(
                        &["files", &index, "parentDirectoryId"],
                        format!("Parent directory {pid} does not exist."),
                    )
                    .code("FILE_DOES_NOT_EXIST"),
                );
                parent_valid = false;
            }
        } else if let Some(raw_ppath) = parent_path_arg.and_then(Value::as_str) {
            if raw_ppath.trim().is_empty() {
                errors.push(
                    UserError::new(
                        &["files", &index, "parentDirectoryPath"],
                        "Parent directory path cannot be blank.",
                    )
                    .code("BLANK"),
                );
                parent_valid = false;
            } else if let Some(norm) = normalize_path(raw_ppath) {
                if norm == PUBLIC_ROOT {
                    new_parent_id = None;
                    new_parent_path = PUBLIC_ROOT.to_string();
                } else if let Some(dir_id) = file_at_path(state, schema, &norm) {
                    if state.type_of(&dir_id) == Some(DIRECTORY_TYPE) {
                        new_parent_id = Some(dir_id);
                        new_parent_path = norm;
                    } else {
                        errors.push(
                            UserError::new(
                                &["files", &index, "parentDirectoryPath"],
                                format!("Parent directory path '{norm}' is not a directory."),
                            )
                            .code("INVALID"),
                        );
                        parent_valid = false;
                    }
                } else {
                    errors.push(
                        UserError::new(
                            &["files", &index, "parentDirectoryPath"],
                            format!("Parent directory '{norm}' does not exist."),
                        )
                        .code("FILE_DOES_NOT_EXIST"),
                    );
                    parent_valid = false;
                }
            } else {
                errors.push(
                    UserError::new(
                        &["files", &index, "parentDirectoryPath"],
                        format!("Parent directory path '{raw_ppath}' is invalid."),
                    )
                    .code("INVALID"),
                );
                parent_valid = false;
            }
        }

        if parent_valid && is_directory && moves {
            let into_self = new_parent_id.as_deref() == Some(target_id.as_str())
                || new_parent_path == old_path
                || new_parent_path.starts_with(&format!("{old_path}/"));
            if into_self {
                errors.push(
                    UserError::new(
                        &["files", &index, move_field],
                        "Cannot move a directory into itself or a directory nested within it.",
                    )
                    .code("INVALID_DIRECTORY_MOVE"),
                );
                parent_valid = false;
            }
        }

        let new_path = format!("{new_parent_path}/{new_name}");
        let location_changed =
            new_name != old_name || new_parent_id != old_parent_id || new_path != old_path;
        if name_valid && parent_valid && location_changed {
            let collides_state =
                any_file_at_path(state, &new_path).is_some_and(|other| other != target_id);
            let collides_batch = claimed_paths
                .iter()
                .any(|(other_id, path)| path == &new_path && other_id != &target_id);
            if collides_state || collides_batch {
                let field = if renames { "filename" } else { move_field };
                errors.push(
                    UserError::new(&["files", &index, field], "Filename already exists.")
                        .code("FILENAME_ALREADY_EXISTS"),
                );
            } else {
                claimed_paths.push((target_id.clone(), new_path.clone()));
            }
        }

        for field in ["referencesToAdd", "referencesToRemove"] {
            for reference in input
                .get(field)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if is_directory {
                    errors.push(
                        UserError::new(
                            &["files", &index, field],
                            "The file type is not supported for referencing.",
                        )
                        .code("UNSUPPORTED_FILE_REFERENCE"),
                    );
                } else if state.type_of(reference) != Some("Product") {
                    errors.push(
                        UserError::new(
                            &["files", &index, field],
                            "The target resource does not exist.",
                        )
                        .code("REFERENCE_TARGET_DOES_NOT_EXIST"),
                    );
                }
            }
        }

        planned.push(PlannedUpdate {
            id: target_id,
            is_directory,
            old_path,
            new_name,
            new_path,
            new_parent_id,
            location_changed,
        });
    }
    if !errors.is_empty() {
        return Ok(payload(json!({"files": null}), &errors));
    }
    let mut notes = Vec::new();
    let state = mutation.state_mut();
    let mut ids = Vec::new();
    for (input, plan) in inputs.iter().zip(planned) {
        let Some(record) = state.get(&plan.id).cloned() else {
            continue;
        };
        let type_name = state.type_of(&plan.id).unwrap_or("GenericFile").to_string();
        let mut updated = record.clone();
        if let Some(source) = input.get("originalSource").and_then(Value::as_str) {
            let staged = staged_upload(state, source);
            if staged.is_none() && type_name != "ExternalVideo" {
                notes.push(not_fetched("fileUpdate", source));
            }
            let mime = staged.as_ref().map_or_else(
                || mime_type(&plan.new_name),
                |upload| upload.mime_type.clone(),
            );
            let alt = record
                .get("alt")
                .and_then(Value::as_str)
                .map(str::to_string);
            let type_static = record_type(match type_name.as_str() {
                "MediaImage" => "IMAGE",
                "Video" => "VIDEO",
                "Model3d" => "MODEL_3D",
                "ExternalVideo" => "EXTERNAL_VIDEO",
                DIRECTORY_TYPE => "DIRECTORY",
                _ => "FILE",
            });
            updated.extend(content(
                type_static,
                source,
                &plan.new_name,
                alt.as_deref(),
                staged.as_ref(),
                &mime,
            ));
        }
        if plan.location_changed {
            updated.insert("name".into(), json!(plan.new_name));
            updated.insert("path".into(), json!(plan.new_path));
            updated.insert("parentDirectoryId".into(), json!(plan.new_parent_id));
            if input.contains_key("filename") && updated.contains_key("filename") {
                updated.insert("filename".into(), json!(plan.new_name));
            }
        }
        if let Some(alt) = input.get("alt") {
            updated.insert("alt".into(), alt.clone());
            if let Some(Value::Object(image)) = updated.get_mut("image") {
                image.insert("altText".into(), alt.clone());
            }
        }
        if updated != record {
            if let Some(slot) = state.get_mut(&plan.id) {
                *slot = updated;
            }
            state.touch(&plan.id);
            state.emit("files/update", &plan.id);
            if plan.is_directory && plan.old_path != plan.new_path {
                rewrite_descendant_paths(state, &plan.old_path, &plan.new_path);
            }
        }
        for (field, add) in [("referencesToAdd", true), ("referencesToRemove", false)] {
            for product in gids(input.get(field)) {
                set_reference(state, &product, &plan.id, add);
            }
        }
        ids.push(plan.id);
    }
    for note in notes {
        mutation.note(note);
    }
    Ok(payload(json!({"files": ids}), &[]))
}

/// Updates stored paths of all descendants after a directory is renamed or moved.
fn rewrite_descendant_paths(state: &mut ShopState, old_path: &str, new_path: &str) {
    let prefix = format!("{old_path}/");
    let updates: Vec<(String, String)> = all_files_in(state)
        .into_iter()
        .filter_map(|id| {
            let record = state.get(&id)?;
            let current = path_of(state, record);
            let rest = current.strip_prefix(&prefix)?;
            Some((id, format!("{new_path}/{rest}")))
        })
        .collect();
    for (id, updated_path) in updates {
        if let Some(record) = state.get_mut(&id) {
            record.insert("path".into(), json!(updated_path));
        }
    }
}

fn file_delete(mutation: &mut Mutation<'_>, ctx: &FieldContext<'_>) -> Result<Value, FieldError> {
    let file_ids_arg = ctx.arg("fileIds").filter(|v| !v.is_null());
    let paths_arg = ctx.arg("paths").filter(|v| !v.is_null());
    if file_ids_arg.is_none() && paths_arg.is_none() {
        let error = UserError::new(&[], "At least one of fileIds or paths is required.")
            .code("MISSING_ARGUMENTS");
        return Ok(payload(json!({"deletedFileIds": null}), &[error]));
    }
    let state = mutation.state();
    let schema = ctx.schema();
    let mut errors = Vec::new();
    // (resolved_id, arg_name, index_str)
    let mut targets: Vec<(String, &'static str, String)> = Vec::new();

    if let Some(raw_ids) = file_ids_arg.and_then(Value::as_array) {
        for (index, item) in raw_ids.iter().enumerate() {
            let index = index.to_string();
            let id = item.as_str().unwrap_or_default();
            if state
                .type_of(id)
                .is_some_and(|kind| is_file_type(schema, kind))
            {
                targets.push((id.to_string(), "fileIds", index));
            } else {
                errors.push(
                    UserError::new(
                        &["fileIds", &index],
                        format!("File id {id} does not exist."),
                    )
                    .code("FILE_DOES_NOT_EXIST"),
                );
            }
        }
    }

    if let Some(raw_paths) = paths_arg.and_then(Value::as_array) {
        for (index, item) in raw_paths.iter().enumerate() {
            let index = index.to_string();
            let raw_path = item.as_str().unwrap_or_default();
            if raw_path.trim().is_empty() {
                errors.push(
                    UserError::new(&["paths", &index], "Path cannot be blank.").code("BLANK"),
                );
                continue;
            }
            let Some(norm) = normalize_path(raw_path) else {
                errors.push(
                    UserError::new(&["paths", &index], format!("Path '{raw_path}' is invalid."))
                        .code("INVALID"),
                );
                continue;
            };
            match file_at_path(state, schema, &norm) {
                Some(id) => targets.push((id, "paths", index)),
                None => errors.push(
                    UserError::new(
                        &["paths", &index],
                        format!("File at path '{norm}' does not exist."),
                    )
                    .code("FILE_DOES_NOT_EXIST"),
                ),
            }
        }
    }

    let deleting: HashSet<&str> = targets.iter().map(|(id, _, _)| id.as_str()).collect();
    let all_files = all_files_in(state);
    for (id, arg_name, index) in &targets {
        if state.type_of(id) == Some(DIRECTORY_TYPE) {
            let has_remaining_child = all_files.iter().any(|child_id| {
                !deleting.contains(child_id.as_str())
                    && state
                        .get(child_id)
                        .and_then(|record| record.get("parentDirectoryId"))
                        .and_then(Value::as_str)
                        == Some(id.as_str())
            });
            if has_remaining_child {
                errors.push(
                    UserError::new(
                        &[arg_name, index],
                        "A directory must be empty before it can be deleted.",
                    )
                    .code("DIRECTORY_NOT_EMPTY"),
                );
            }
        }
    }

    if !errors.is_empty() {
        return Ok(payload(json!({"deletedFileIds": null}), &errors));
    }

    let mut unique_ids = Vec::new();
    let mut seen = HashSet::new();
    for (id, _, _) in targets {
        if seen.insert(id.clone()) {
            unique_ids.push(id);
        }
    }

    let state = mutation.state_mut();
    for id in &unique_ids {
        for product in products_with(state, id) {
            set_reference(state, &product, id, false);
        }
        state.delete(id, "files/delete");
    }
    Ok(payload(json!({"deletedFileIds": unique_ids}), &[]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_type_and_the_name_of_a_source() {
        assert_eq!(
            content_type_of("https://cdn.example/a/b.JPG?v=1", "b.JPG"),
            "IMAGE"
        );
        assert_eq!(
            content_type_of("https://www.youtube.com/watch?v=x", "watch"),
            "EXTERNAL_VIDEO"
        );
        assert_eq!(
            content_type_of("https://cdn.example/manual.pdf", "manual.pdf"),
            "FILE"
        );
        assert_eq!(last_segment("https://cdn.example/a/b.png?v=2"), "b.png");
        assert!(!valid_source("ftp://x/y") && !valid_source("not a url"));
    }

    #[test]
    fn normalizes_and_validates_directory_paths_and_names() {
        assert_eq!(normalize_path("public"), Some("public".into()));
        assert_eq!(
            normalize_path("public/assets/images"),
            Some("public/assets/images".into())
        );
        assert_eq!(
            normalize_path("/public/assets/"),
            Some("public/assets".into())
        );
        assert_eq!(normalize_path(""), None);
        assert_eq!(normalize_path("   "), None);
        assert_eq!(normalize_path("/"), None);
        assert_eq!(normalize_path("private/assets"), None);
        assert_eq!(normalize_path("assets/images"), None);
        assert_eq!(normalize_path("public//assets"), None);
        assert_eq!(normalize_path("public/./assets"), None);
        assert_eq!(normalize_path("public/../secret"), None);
        assert_eq!(normalize_path("public\\assets"), None);

        assert!(valid_entry_name("assets"));
        assert!(valid_entry_name("hero-2027.png"));
        assert!(!valid_entry_name(""));
        assert!(!valid_entry_name("."));
        assert!(!valid_entry_name(".."));
        assert!(!valid_entry_name("a/b"));
        assert!(!valid_entry_name("a\\b"));
        assert!(is_reserved_directory_name("public"));
        assert!(is_reserved_directory_name("PUBLIC"));
        assert!(is_reserved_directory_name("private"));
        assert!(!is_reserved_directory_name("assets"));
    }
}
