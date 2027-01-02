//! The error a converted Tauri command rejects with: a machine-readable
//! `code` the frontend branches on and the `message` it shows. The message
//! is the text the command returned as a plain `String` before (the
//! frontend's `errorMessage` shows it unchanged), so only branching moves
//! from English text to `code` (`src/shared/ipc/errors.ts`).
//!
//! Serialized as `{ "code": "cancelled", "message": "Task cancelled" }`;
//! a `SaveFailure` keeps its `failed` and `culling` fields beside them.
//!
//! The code set is closed and small: a code is added only when a frontend
//! branch needs to tell that failure apart from the others.

use serde::Serialize;
use std::fmt;

/// What kind of failure a command reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The user, or a newer request for the same thing, stopped the work.
    Cancelled,
    NotFound,
    AlreadyExists,
    PermissionDenied,
    Unsupported,
    UnsupportedNikonHighEfficiency,
    Invalid,
    /// Other work holds what the command needs; it may succeed later.
    Busy,
    /// Anything the frontend does not tell apart.
    Internal,
    /// The request was for a photograph that is no longer the open one.
    Stale,
    /// The ONNX Runtime library is missing or unusable
    /// (`rawtonic_onnx::RuntimeError`).
    AiRuntimeUnavailable,
    /// The models a tool needs are not installed.
    ModelsMissing,
    /// The preview worker no longer holds mask parameters the request
    /// refers to; the frontend sends them in full again.
    MaskParametersMissing,
    /// A live brush frame does not continue the stroke the backend holds;
    /// the frontend starts the stroke over.
    LiveStrokeResync,
    /// The preview could not be rendered at all (e.g. an invalid shader).
    RenderFailed,
    /// The graphics device was lost under the preview. The recovery
    /// (`gpu_recovery`) tells the user how it ended, and the window renders
    /// the newest state again on the new device.
    DeviceLost,
    /// A session cannot move while an export of it waits, runs or is
    /// paused (`session_move::EXPORTS_PENDING`); the Library offers the
    /// export queue.
    ExportsPending,
    /// A model file could not be downloaded (offline, server unreachable;
    /// `ai_processing::DownloadFailed`): the tool shows its own sentence and
    /// offers the download again.
    DownloadFailed,
    /// This build has no tether helper executable.
    #[serde(untagged, serialize_with = "serialize_tether_helper_unavailable")]
    TetherHelperUnavailable,
}

// The shared contract is a one-entry set so TypeScript can also use its key
// as a literal type.
fn serialize_tether_helper_unavailable<S: serde::Serializer>(
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let codes: std::collections::BTreeMap<&str, ()> =
        serde_json::from_str(include_str!("../../../src/contracts/tetherError.json"))
            .map_err(serde::ser::Error::custom)?;
    let code = codes
        .first_key_value()
        .filter(|_| codes.len() == 1)
        .ok_or_else(|| serde::ser::Error::custom("expected one tether error code"))?
        .0;
    serializer.serialize_str(code)
}

/// A command's failure: its `code` and the `message` the user sees.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommandError {
    pub code: ErrorCode,
    pub message: String,
    /// Fields of a structured error kept beside `code` and `message`
    /// (`SaveFailure`'s `failed` and `culling`).
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Map<String, serde_json::Value>>,
}

impl CommandError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Cancelled, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    /// The same error with `key: value` beside code and message (data the
    /// frontend uses, such as the names of the photographs refused).
    pub fn with_detail(mut self, key: &str, value: serde_json::Value) -> Self {
        self.details
            .get_or_insert_with(Default::default)
            .insert(key.to_string(), value);
        self
    }

    /// `error` with its whole cause chain in the message (`{error:#}`), as
    /// commands that formatted it so before show it.
    pub fn chain(error: anyhow::Error) -> Self {
        Self::new(code_of(&error), format!("{error:#}"))
    }

    /// The same error with `code` when `cancelled` (the command's own
    /// cancel flag or token was set when it failed): a failure after the
    /// user asked to stop is the stop, whatever step noticed it.
    pub fn or_cancelled(self, cancelled: bool) -> Self {
        if cancelled {
            Self {
                code: ErrorCode::Cancelled,
                ..self
            }
        } else {
            self
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

fn io_code(kind: std::io::ErrorKind) -> ErrorCode {
    use std::io::ErrorKind as K;
    match kind {
        K::NotFound => ErrorCode::NotFound,
        K::AlreadyExists => ErrorCode::AlreadyExists,
        K::PermissionDenied | K::ReadOnlyFilesystem => ErrorCode::PermissionDenied,
        K::Unsupported => ErrorCode::Unsupported,
        K::InvalidInput | K::InvalidData | K::InvalidFilename => ErrorCode::Invalid,
        // fileops reports a stopped operation as `Interrupted`.
        K::Interrupted => ErrorCode::Cancelled,
        K::WouldBlock | K::ResourceBusy => ErrorCode::Busy,
        _ => ErrorCode::Internal,
    }
}

/// The code a typed cause in `error`'s chain implies; `Internal` without one.
fn code_of(error: &anyhow::Error) -> ErrorCode {
    if rawtonic_engine::image_loader::is_nikon_high_efficiency(error) {
        return ErrorCode::UnsupportedNikonHighEfficiency;
    }
    error
        .chain()
        .find_map(cause_code)
        .unwrap_or(ErrorCode::Internal)
}

/// The code one cause implies by its type, if any. A core crate's error
/// enum holds its cause (`Io`, `Other`) instead of chaining it, so it is
/// looked into.
fn cause_code(cause: &(dyn std::error::Error + 'static)) -> Option<ErrorCode> {
    if cause.is::<rawtonic_onnx::RuntimeError>() {
        return Some(ErrorCode::AiRuntimeUnavailable);
    }
    if cause.is::<rawtonic_runtime::Cancelled>() {
        return Some(ErrorCode::Cancelled);
    }
    if cause.is::<crate::ai_processing::DownloadFailed>() {
        return Some(ErrorCode::DownloadFailed);
    }
    if let Some(io) = cause.downcast_ref::<std::io::Error>() {
        return Some(io_code(io.kind()));
    }
    if let Some(error) = cause.downcast_ref::<rawtonic_metadata::MetadataError>() {
        return metadata_code(error);
    }
    if let Some(error) = cause.downcast_ref::<rawtonic_fileops::FileOpsError>() {
        return fileops_code(error);
    }
    if let Some(error) = cause.downcast_ref::<rawtonic_catalog::CatalogError>() {
        return catalog_code(error);
    }
    if let Some(error) = cause.downcast_ref::<rawtonic_ingest::IngestError>() {
        return ingest_code(error);
    }
    None
}

fn ingest_code(error: &rawtonic_ingest::IngestError) -> Option<ErrorCode> {
    use rawtonic_ingest::IngestError as E;
    match error {
        E::Cancelled(_) => Some(ErrorCode::Cancelled),
        E::Catalog(error) => catalog_code(error),
        E::Io(io) => Some(io_code(io.kind())),
        E::Other(cause) => cause.chain().find_map(cause_code),
    }
}

fn catalog_code(error: &rawtonic_catalog::CatalogError) -> Option<ErrorCode> {
    use rawtonic_catalog::CatalogError as E;
    match error {
        E::Cancelled(_) => Some(ErrorCode::Cancelled),
        E::UnknownAlbum => Some(ErrorCode::NotFound),
        E::XmpOffline | E::Sqlite(_) | E::DriveFull { .. } => None,
        E::Metadata(error) => metadata_code(error),
        E::Io(io) => Some(io_code(io.kind())),
        E::Other(cause) => cause.chain().find_map(cause_code),
    }
}

fn fileops_code(error: &rawtonic_fileops::FileOpsError) -> Option<ErrorCode> {
    use rawtonic_fileops::FileOpsError as E;
    match error {
        E::Cancelled(_) => Some(ErrorCode::Cancelled),
        E::Io(io) => Some(io_code(io.kind())),
        E::Sqlite(_) => None,
        E::Other(cause) => cause.chain().find_map(cause_code),
    }
}

fn metadata_code(error: &rawtonic_metadata::MetadataError) -> Option<ErrorCode> {
    use rawtonic_metadata::MetadataError as E;
    match error {
        E::XmpConflict => None,
        E::Io(io) => Some(io_code(io.kind())),
        E::Other(cause) => cause.chain().find_map(cause_code),
    }
}

impl From<std::io::Error> for CommandError {
    fn from(error: std::io::Error) -> Self {
        Self::new(io_code(error.kind()), error.to_string())
    }
}

/// The message is the error's own text (`to_string()`, without its
/// causes), as `.map_err(|e| e.to_string())` gave it.
impl From<anyhow::Error> for CommandError {
    fn from(error: anyhow::Error) -> Self {
        Self::new(code_of(&error), error.to_string())
    }
}

impl From<rawtonic_metadata::MetadataError> for CommandError {
    fn from(error: rawtonic_metadata::MetadataError) -> Self {
        let code = metadata_code(&error).unwrap_or(ErrorCode::Internal);
        Self::new(code, error.to_string())
    }
}

impl From<rawtonic_fileops::FileOpsError> for CommandError {
    fn from(error: rawtonic_fileops::FileOpsError) -> Self {
        let code = fileops_code(&error).unwrap_or(ErrorCode::Internal);
        Self::new(code, error.to_string())
    }
}

impl From<rawtonic_catalog::CatalogError> for CommandError {
    fn from(error: rawtonic_catalog::CatalogError) -> Self {
        let code = catalog_code(&error).unwrap_or(ErrorCode::Internal);
        Self::new(code, error.to_string())
    }
}

impl From<rawtonic_ingest::IngestError> for CommandError {
    fn from(error: rawtonic_ingest::IngestError) -> Self {
        let code = ingest_code(&error).unwrap_or(ErrorCode::Internal);
        Self::new(code, error.to_string())
    }
}

impl From<rawtonic_onnx::RuntimeError> for CommandError {
    fn from(error: rawtonic_onnx::RuntimeError) -> Self {
        Self::new(ErrorCode::AiRuntimeUnavailable, error.to_string())
    }
}

/// An error that is only text: `Internal`.
impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self::internal(message)
    }
}

impl From<&str> for CommandError {
    fn from(message: &str) -> Self {
        Self::internal(message)
    }
}

impl From<crate::file_management::SaveFailure> for CommandError {
    fn from(failure: crate::file_management::SaveFailure) -> Self {
        let details = match serde_json::to_value(&failure) {
            Ok(serde_json::Value::Object(mut fields)) => {
                fields.remove("message");
                Some(fields)
            }
            _ => None,
        };
        Self {
            details,
            ..Self::internal(failure.message)
        }
    }
}

/// Lets a command that still returns `String` errors call a helper that
/// returns `CommandError` with `?`: it keeps the message.
impl From<CommandError> for String {
    fn from(error: CommandError) -> Self {
        error.message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_code_and_the_unchanged_message() {
        let error = CommandError::cancelled("Task cancelled");
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            json!({ "code": "cancelled", "message": "Task cancelled" })
        );
        assert_eq!(error.to_string(), "Task cancelled");
        assert_eq!(String::from(error), "Task cancelled");
    }

    #[test]
    fn nikon_high_efficiency_rejection_has_the_develop_error_shape() {
        let error = CommandError::from(anyhow::Error::from(
            rawler::RawlerError::UnsupportedNikonHighEfficiency,
        ));
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            json!({
                "code": "unsupported_nikon_high_efficiency",
                "message": "This NEF uses Nikon's High Efficiency compression. Its codec (TicoRAW) is patent-protected, so Rawtonic cannot decode it. Convert the file to DNG with Adobe DNG Converter, or set the camera to Lossless compressed RAW."
            })
        );
    }

    #[test]
    fn every_code_has_its_snake_case_name() {
        let names = [
            (ErrorCode::Cancelled, "cancelled"),
            (ErrorCode::NotFound, "not_found"),
            (ErrorCode::AlreadyExists, "already_exists"),
            (ErrorCode::PermissionDenied, "permission_denied"),
            (ErrorCode::Unsupported, "unsupported"),
            (ErrorCode::Invalid, "invalid"),
            (ErrorCode::Busy, "busy"),
            (ErrorCode::Internal, "internal"),
            (ErrorCode::Stale, "stale"),
            (ErrorCode::AiRuntimeUnavailable, "ai_runtime_unavailable"),
            (ErrorCode::ModelsMissing, "models_missing"),
            (ErrorCode::MaskParametersMissing, "mask_parameters_missing"),
            (ErrorCode::LiveStrokeResync, "live_stroke_resync"),
            (ErrorCode::RenderFailed, "render_failed"),
            (ErrorCode::ExportsPending, "exports_pending"),
            (ErrorCode::DownloadFailed, "download_failed"),
            (
                ErrorCode::TetherHelperUnavailable,
                "tether_helper_unavailable",
            ),
        ];
        for (code, name) in names {
            assert_eq!(serde_json::to_value(code).unwrap(), json!(name));
        }
    }

    #[test]
    fn a_failed_model_download_has_its_code() {
        let error = CommandError::chain(
            anyhow::Error::new(crate::ai_processing::DownloadFailed(
                "connection refused".into(),
            ))
            .context("Eye and teeth model"),
        );
        assert_eq!(error.code, ErrorCode::DownloadFailed);
    }

    #[test]
    fn io_errors_keep_their_text_and_map_their_kind() {
        use std::io::{Error, ErrorKind};
        for (kind, code) in [
            (ErrorKind::NotFound, ErrorCode::NotFound),
            (ErrorKind::AlreadyExists, ErrorCode::AlreadyExists),
            (ErrorKind::PermissionDenied, ErrorCode::PermissionDenied),
            (ErrorKind::Unsupported, ErrorCode::Unsupported),
            (ErrorKind::InvalidInput, ErrorCode::Invalid),
            (ErrorKind::Interrupted, ErrorCode::Cancelled),
            (ErrorKind::WouldBlock, ErrorCode::Busy),
            (ErrorKind::Other, ErrorCode::Internal),
        ] {
            let io = Error::new(kind, "the text");
            let error = CommandError::from(io);
            assert_eq!((error.code, error.message.as_str()), (code, "the text"));
        }
    }

    #[test]
    fn anyhow_errors_keep_to_string_or_the_chain_and_find_a_typed_cause() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "no file");
        let error = anyhow::Error::new(io).context("Reading the photo");
        assert_eq!(
            CommandError::from(anyhow::anyhow!("plain")),
            CommandError::internal("plain")
        );
        let top = CommandError::from(anyhow::Error::new(std::io::Error::other("x")).context("top"));
        assert_eq!(
            (top.code, top.message.as_str()),
            (ErrorCode::Internal, "top")
        );
        let chained = CommandError::chain(error);
        assert_eq!(chained.code, ErrorCode::NotFound);
        assert_eq!(chained.message, "Reading the photo: no file");
    }

    #[test]
    fn metadata_errors_keep_their_text_and_the_code_of_their_cause() {
        use rawtonic_metadata::MetadataError;
        let conflict = CommandError::from(MetadataError::XmpConflict);
        assert_eq!(
            (conflict.code, conflict.message.as_str()),
            (
                ErrorCode::Internal,
                "XMP conflict: external changes must be reviewed"
            )
        );
        let missing = || std::io::Error::new(std::io::ErrorKind::NotFound, "no sidecar");
        let io = CommandError::from(MetadataError::from(missing()));
        assert_eq!(
            (io.code, io.message.as_str()),
            (ErrorCode::NotFound, "no sidecar")
        );
        let wrapped = anyhow::Error::from(MetadataError::from(missing())).context("Saving");
        assert_eq!(CommandError::chain(wrapped).code, ErrorCode::NotFound);
        let other = MetadataError::from(anyhow::Error::from(missing()).context("Reading"));
        assert_eq!(
            CommandError::from(anyhow::Error::from(other)),
            CommandError::new(ErrorCode::NotFound, "Reading")
        );
    }

    #[test]
    fn a_stopped_file_operation_is_cancelled_with_its_text_also_inside_context() {
        use rawtonic_fileops::FileOpsError;
        let stopped = || rawtonic_runtime::Cancelled::new("Stopped");
        let error = CommandError::from(FileOpsError::from(stopped()));
        assert_eq!(
            (error.code, error.message.as_str()),
            (ErrorCode::Cancelled, "Stopped")
        );
        let undone =
            FileOpsError::from(anyhow::Error::new(stopped()).context("Nothing was undone"));
        let error = CommandError::chain(anyhow::Error::from(undone));
        assert_eq!(
            (error.code, error.message.as_str()),
            (ErrorCode::Cancelled, "Nothing was undone: Stopped")
        );
        let io = std::io::Error::new(std::io::ErrorKind::AlreadyExists, "taken");
        assert_eq!(
            CommandError::from(FileOpsError::from(io)).code,
            ErrorCode::AlreadyExists
        );
        let sqlite = FileOpsError::from(rusqlite::Error::QueryReturnedNoRows);
        assert_eq!(CommandError::from(sqlite).code, ErrorCode::Internal);
    }

    #[test]
    fn catalog_errors_keep_their_text_and_map_their_condition() {
        use rawtonic_catalog::CatalogError;
        let cases = [
            (
                CatalogError::from(rawtonic_runtime::Cancelled::new(
                    "Synchronization cancelled",
                )),
                ErrorCode::Cancelled,
                "Synchronization cancelled",
            ),
            (
                CatalogError::UnknownAlbum,
                ErrorCode::NotFound,
                "Unknown album",
            ),
            (
                CatalogError::XmpOffline,
                ErrorCode::Internal,
                "The photograph is offline; its XMP is written when it is back",
            ),
            (
                CatalogError::from(rawtonic_metadata::MetadataError::XmpConflict),
                ErrorCode::Internal,
                "XMP conflict: external changes must be reviewed",
            ),
            (
                CatalogError::from(std::io::Error::new(std::io::ErrorKind::NotFound, "gone")),
                ErrorCode::NotFound,
                "gone",
            ),
        ];
        for (error, code, message) in cases {
            let error = CommandError::from(error);
            assert_eq!((error.code, error.message.as_str()), (code, message));
        }
        let stopped = anyhow::Error::new(rawtonic_runtime::Cancelled::new(
            "Synchronization cancelled",
        ))
        .context("Scanning");
        let error = CommandError::chain(anyhow::Error::from(CatalogError::from(stopped)));
        assert_eq!(
            (error.code, error.message.as_str()),
            (ErrorCode::Cancelled, "Scanning: Synchronization cancelled")
        );
    }

    #[test]
    fn ingest_errors_keep_their_text_and_map_their_condition() {
        use rawtonic_ingest::IngestError;
        let stopped = IngestError::from(rawtonic_runtime::Cancelled::new("Ingest cancelled"));
        let error = CommandError::from(stopped);
        assert_eq!(
            (error.code, error.message.as_str()),
            (ErrorCode::Cancelled, "Ingest cancelled")
        );
        let album = CommandError::from(IngestError::from(
            rawtonic_catalog::CatalogError::UnknownAlbum,
        ));
        assert_eq!(
            (album.code, album.message.as_str()),
            (ErrorCode::NotFound, "Unknown album")
        );
        let copy =
            anyhow::Error::new(rawtonic_runtime::Cancelled::new("Copy cancelled")).context("a.raf");
        let error = CommandError::chain(anyhow::Error::from(IngestError::from(copy)));
        assert_eq!(
            (error.code, error.message.as_str()),
            (ErrorCode::Cancelled, "a.raf: Copy cancelled")
        );
    }

    #[test]
    fn strings_are_internal_and_a_set_cancel_flag_makes_any_error_cancelled() {
        let error = CommandError::from("Disk full".to_string());
        assert_eq!(error.code, ErrorCode::Internal);
        assert_eq!(error.clone().or_cancelled(false).code, ErrorCode::Internal);
        let stopped = error.or_cancelled(true);
        assert_eq!(
            (stopped.code, stopped.message.as_str()),
            (ErrorCode::Cancelled, "Disk full")
        );
    }

    #[test]
    fn details_go_beside_code_and_message() {
        let error = CommandError::new(ErrorCode::ExportsPending, "exports pending: S")
            .with_detail("names", json!(["S"]));
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            json!({ "code": "exports_pending", "message": "exports pending: S", "names": ["S"] })
        );
    }

    #[test]
    fn a_save_failure_keeps_its_failed_paths_beside_code_and_message() {
        let failure = crate::file_management::SaveFailure {
            message: "Could not save 1 of 2 photos: a.raf: denied".into(),
            failed: vec!["a.raf".into()],
            culling: Vec::new(),
            keywords: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(CommandError::from(failure)).unwrap(),
            json!({
                "code": "internal",
                "message": "Could not save 1 of 2 photos: a.raf: denied",
                "failed": ["a.raf"]
            })
        );
    }
}
