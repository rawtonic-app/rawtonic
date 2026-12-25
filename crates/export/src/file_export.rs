//! One source file exported without the desktop app. It follows the per-photo
//! path of the app's export queue (`export_images_impl`) for a recipe given
//! as JSON or none. It reads no editor sidecars; kept metadata and the
//! capture date come from the source file, catalog metadata from the caller.

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::exif_processing::{capture_date_with, read_exif_data_from_bytes};
use crate::export_processing::{
    EncodedExport, Enlarger, ExportOutput, ExportSettings, ExportSource, RenderEnv,
    prepare_export_source, process_image_for_export_pipeline, render_and_save,
    set_capture_file_times,
};
use crate::gpu_processing::{GpuContext, GpuImageCache, GpuProcessorSlot, RenderOutputPrecision};
use crate::original::Original;
use crate::render_inputs::RenderInputs;
use rawtonic_engine::ai_selections::{SelectionDetector, detect_missing};
use rawtonic_engine::file_io::read_file_mapped;
use rawtonic_engine::formats::{is_raw_file, is_tiff_extension};
use rawtonic_engine::image_loader::{
    BaseImageOptions, ai_denoise_settings, load_base_image_measured,
};
use rawtonic_engine::output_color_space::OutputColorSpace;
use rawtonic_engine::recipe_versions::RecipeVersions;
use rawtonic_fs::source_reads;
use rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser;

/// TIFF recipe defaults depend on the file contents. An evicted TIFF must
/// be downloaded before export can decide whether those defaults are RAW.
pub fn require_local_tiff(source: &Path) -> Result<(), String> {
    if source
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_tiff_extension)
        && rawtonic_fs::is_cloud_placeholder(source)
    {
        return Err(format!(
            "{} is offline: exporting needs the original file. Download it, then retry.",
            source.display()
        ));
    }
    Ok(())
}

/// One export: `output` must not exist (unless `publish` replaces it); its
/// extension, else `format`, chooses the encoder.
pub struct FileExport<'a> {
    pub source: &'a Path,
    pub output: &'a Path,
    pub format: &'a str,
    /// The editor's adjustments JSON; `None` exports the photo unedited.
    pub recipe: Option<Value>,
    pub settings: ExportSettings,
    pub base: BaseImageOptions,
    /// The session's metadata for the source (creator, copyright, keywords…),
    /// written with `settings.keep_metadata`; rights and creator contacts are
    /// retained when other metadata is stripped. Creator contacts require
    /// `settings.keep_creator_contact` in that mode.
    pub catalog: Option<rawtonic_metadata::Metadata>,
    /// The capture time the library corrected for the source (Shift Capture
    /// Time), which its EXIF and file times take over the file's.
    pub capture: Option<crate::exif_processing::CaptureFields>,
    /// The library folder the source belongs to, in which its recipe's
    /// camera profile (`profiles/…dcp`) is named; None for a photo of no
    /// library.
    pub library: Option<&'a Path>,
    /// How the file is published: new (`output` must not exist), or over
    /// the previous export of the photo (Replace if changed).
    pub publish: crate::output::Publish<'a>,
    /// Its library marked the source as rendered with generated areas
    /// (`Library::has_generated_provenance`): the export is marked so.
    pub source_generated: bool,
}

/// The capture time an app correction left in the source's `.rrdata` EXIF
/// map when it differs from the file's own: what an export of a photograph
/// outside any session folder carries (a catalog keeps its photographs
/// anywhere, so the CLI cannot find the catalog from the photograph).
pub fn sidecar_capture(source: &Path) -> Option<crate::exif_processing::CaptureFields> {
    let (state, own) = sidecar_exif_maps(source)?;
    let base = state.exif.unwrap_or_else(|| own.clone());
    let shown = match &state.exif_overrides {
        Some(overrides) => crate::exif_processing::with_exif_overrides(overrides, &base),
        None => base,
    };
    crate::exif_processing::capture_edit(&shown, &own)
}

/// The EXIF maps of the `.rrdata` beside `source` (its older copy of the
/// read map, its own overrides) and the file's own EXIF; None without
/// either in the sidecar, or an unreadable file.
///
/// A sidecar or photo that cannot be read is noted (`source_reads`): the
/// export fails rather than losing the user's changes.
fn sidecar_exif_maps(
    source: &Path,
) -> Option<(
    rawtonic_engine::image_processing::ImageMetadata,
    crate::export_processing::ExifMap,
)> {
    let sidecar = crate::exif_processing::get_primary_sidecar_path(source);
    // Only its EXIF maps are read: no library resources to resolve.
    let state = crate::sidecars::read_sidecar_file(&sidecar, None).0;
    if state.exif.is_none() && state.exif_overrides.is_none() {
        return None;
    }
    let bytes = source_reads::read(source).ok()?;
    let own = read_exif_data_from_bytes(&source.to_string_lossy(), &bytes);
    Some((state, own))
}

/// What the user changed of the source's EXIF, as the app's export reads
/// it: the edits the sidecar beside it holds (`exif_edits_of` against the
/// file's own), with a corrected capture time marked on it. `None` without
/// either; the export reads every other field from the file.
fn source_exif(
    source: &Path,
    capture: Option<&crate::exif_processing::CaptureFields>,
) -> Option<crate::export_processing::ExifMap> {
    let mut map = match sidecar_exif_maps(source) {
        Some((state, own)) => crate::exif_processing::exif_edits_of(
            state.exif.as_ref(),
            state.exif_overrides.as_ref(),
            &own,
        ),
        None => Default::default(),
    };
    if let Some(fields) = capture {
        crate::exif_processing::mark_corrected_capture(&mut map, fields);
    }
    (!map.is_empty()).then_some(map)
}

/// A source decoded and prepared for its render ([`FileExporter::develop`]).
struct Developed {
    path: String,
    recipe: Value,
    versions: RecipeVersions,
    is_raw: bool,
    source: ExportSource,
}

/// A GPU context with the processor and source cache that consecutive
/// exports reuse, as the app keeps them in its state.
pub struct FileExporter {
    context: GpuContext,
    processor: GpuProcessorSlot,
    image_cache: Mutex<Option<GpuImageCache>>,
    /// For recipes with AI Denoise; without it such exports fail.
    /// AI Denoise's denoisers by model (`AiDenoiseSettings::model`).
    mosaic_denoisers:
        [Option<Arc<dyn MosaicDenoiser>>; rawtonic_engine::image_loader::AI_DENOISE_MODELS],
    /// Computes the Sky and Subject selections a recipe holds without their
    /// bitmap (a never-opened import); without it such exports fail.
    selections: Option<Arc<dyn SelectionDetector>>,
    /// Records each export's render inputs (QA, [`crate::render_inputs`]).
    render_inputs: Option<Arc<RenderInputs>>,
    /// Super Resolution's model; without it such exports fail.
    enlarger: Option<Arc<dyn Enlarger>>,
    provenance: Option<Arc<crate::c2pa::SigningIdentity>>,
}

impl FileExporter {
    /// `lensfun_db`: the Lensfun XML folder the app bundles (`lensfun_db`).
    /// Camera lens profiles and diffraction correction look lenses up there,
    /// so exports without it would differ from the app's.
    pub fn new(lensfun_db: &Path) -> Result<Self, String> {
        if !lensfun_db.is_dir() {
            return Err(format!(
                "Lensfun database folder not found: {}",
                lensfun_db.display()
            ));
        }
        rawtonic_engine::lens_correction::set_global_lens_db(Arc::new(
            rawtonic_engine::lens_correction::load_lensfun_dir(lensfun_db),
        ));
        Ok(Self {
            context: GpuContext::headless()?,
            processor: GpuProcessorSlot::background(None),
            image_cache: Mutex::new(None),
            mosaic_denoisers: Default::default(),
            selections: None,
            render_inputs: None,
            enlarger: None,
            provenance: None,
        })
    }

    /// The denoiser for recipes with AI Denoise (`aiDenoise` > 0) whose
    /// version runs `model` (`AiDenoiseSettings::model`).
    pub fn with_mosaic_denoiser(mut self, model: usize, denoiser: Arc<dyn MosaicDenoiser>) -> Self {
        if let Some(slot) = self.mosaic_denoisers.get_mut(model) {
            *slot = Some(denoiser);
        }
        self
    }

    /// The networks for Sky and Subject selections still to compute.
    pub fn with_selection_detector(mut self, detector: Arc<dyn SelectionDetector>) -> Self {
        self.selections = Some(detector);
        self
    }

    /// The model for exports with Super Resolution (`superResolution`).
    /// Signs provenance manifests with `identity` for recipes that ask
    /// for them (`ExportSettings::provenance`).
    pub fn with_provenance(mut self, identity: Arc<crate::c2pa::SigningIdentity>) -> Self {
        self.provenance = Some(identity);
        self
    }

    pub fn with_enlarger(mut self, enlarger: Arc<dyn Enlarger>) -> Self {
        self.enlarger = Some(enlarger);
        self
    }

    /// Records the render inputs of the exports into `inputs` (QA): each
    /// export replaces the previous one's entries.
    pub fn with_render_inputs(mut self, inputs: Arc<RenderInputs>) -> Self {
        self.render_inputs = Some(inputs);
        self
    }

    /// `job`'s source decoded and prepared for its render, with its recipe
    /// normalized: what [`Self::export`] and [`Self::render_reference`] render.
    fn develop(&self, job: &FileExport, original: &Arc<Original>) -> Result<Developed, String> {
        let source_path_str = job.source.to_string_lossy().to_string();

        let mut js_adjustments = job.recipe.clone().unwrap_or(Value::Null);
        let normalized = original.read(|| {
            crate::normalize::normalize(
                &mut js_adjustments,
                &crate::normalize::RecipeSource::file(job.source),
                crate::normalize::Bitmaps::Own,
                crate::normalize::Defaults::Render,
            )
        })?;
        let versions = normalized.file_versions();
        normalized.lens?;
        let is_raw = is_raw_file(&source_path_str);

        // The recipe's colour noise filter decides the decode-time chroma
        // clean-up (skipped for the multi-scale filter).
        let mut base = original.read(|| {
            job.base
                .clone()
                .for_recipe(&js_adjustments, &source_path_str)
        })?;
        if let Some(ai) = ai_denoise_settings(&js_adjustments).filter(|_| is_raw) {
            let sensor = original.read(|| ai.sensor_for_source(job.source))?;
            base.mosaic_denoise = Some(
                ai.mosaic_denoise_for(sensor, |model| self.mosaic_denoisers[model].clone())
                    .ok_or_else(|| {
                        format!(
                            "{} uses AI Denoise, but the denoising model is not available",
                            job.source.display()
                        )
                    })?,
            );
        }
        if let Some(inputs) = &self.render_inputs {
            inputs.decode(
                is_raw,
                &base,
                ai_denoise_settings(&js_adjustments).filter(|_| is_raw),
            );
        }
        let (pristine_source, measures) = original.read(|| {
            rawtonic_engine::image_loader::require_raw_development(&source_path_str, || {
                match read_file_mapped(job.source) {
                    Ok(mmap) => {
                        load_base_image_measured(&mmap, &source_path_str, false, &base, None)
                            .map_err(|e| format!("Failed to load from mmap: {e}"))
                    }
                    Err(_) => {
                        let bytes = source_reads::read(job.source).map_err(|e| e.to_string())?;
                        load_base_image_measured(&bytes, &source_path_str, false, &base, None)
                            .map_err(|e| format!("Failed to load from bytes: {e}"))
                    }
                }
            })
        })??;
        #[cfg(test)]
        crate::original::points::reach(crate::original::points::Point::Decoded);
        let pristine_source = Arc::new(pristine_source);
        // As the editor computes them when the photo opens (nothing is
        // written back: the CLI never changes a recipe).
        detect_missing(
            &mut js_adjustments,
            &pristine_source,
            is_raw,
            self.selections.as_deref(),
            &mut || {},
        )
        .map_err(|e| format!("{}: not exported, {e}", job.source.display()))?;
        let source =
            prepare_export_source(&source_path_str, pristine_source, measures, &js_adjustments)?
                .in_library(job.library.map(Path::to_path_buf))
                .of_original(Arc::clone(original));
        if let Some(inputs) = &self.render_inputs {
            inputs.source(&source);
        }
        Ok(Developed {
            path: source_path_str,
            recipe: js_adjustments,
            versions,
            is_raw,
            source,
        })
    }

    /// The render environment of this exporter's GPU state, with the app's
    /// default preferences (no forced tone mapper).
    fn with_env<R>(&self, render: impl FnOnce(&RenderEnv) -> R) -> R {
        let tonemapper_override = |_is_raw: bool| None;
        let load_lut = |path: &str| {
            rawtonic_engine::lut::parse_lut_file(path)
                .ok()
                .map(Arc::new)
        };
        render(&RenderEnv {
            context: &self.context,
            processor: &self.processor,
            image_cache: &self.image_cache,
            tonemapper_override: &tonemapper_override,
            load_lut: &load_lut,
            render_inputs: self.render_inputs.as_deref(),
        })
    }

    /// The export render of `job`'s source and recipe, 16-bit sRGB, before
    /// any output step (resize, output sharpening, borders, encoding): the
    /// reference measurement harnesses compare reduced views with, on the
    /// export's own path (decode, lens defaults, warp, edge-fringe pass,
    /// GPU render) — a reference rendered from the bare decode left out
    /// the warp, automatic CA and edge-fringe pass (notes:
    /// benchmark-results/tpx7-2026-11-17/REPORT.md). Equals a 16-bit sRGB
    /// TIFF export of `job` without output steps (`crates/cli/tests/reference_render.rs`).
    pub fn render_reference(&self, job: &FileExport) -> Result<image::DynamicImage, String> {
        require_local_tiff(job.source)?;
        let developed = self.develop(job, &Arc::new(Original::begin(job.source)?))?;
        self.with_env(|env| {
            process_image_for_export_pipeline(
                &developed.path,
                developed.source,
                &developed.recipe,
                &developed.versions,
                env,
                developed.is_raw,
                "reference",
                RenderOutputPrecision::SixteenBit,
                OutputColorSpace::Srgb,
            )
        })
    }

    pub fn export(&self, job: &FileExport) -> Result<(), String> {
        self.export_written(job).map(drop)
    }

    /// [`Self::export`], returning what was written (size and SHA-256 of
    /// the published file, for the export records).
    pub fn export_written(&self, job: &FileExport) -> Result<crate::output::Written, String> {
        if let Some(inputs) = &self.render_inputs {
            inputs.clear();
        }
        // The user's EXIF changes, as the app's export takes them; read
        // once and before the develop (only with a sidecar map): the
        // extraction reads the whole source file (123 MB for an uncompressed
        // 60 MP RAW), which beside the render raised the export's peak
        // (notes: benchmark-results/mem14-2026-11-17).
        require_local_tiff(job.source)?;
        let original = Arc::new(Original::begin(job.source)?);
        let exif = original.read(|| source_exif(job.source, job.capture.as_ref()))?;
        let exif_sidecar = || exif.clone();
        // For the file's times once it is published: read before, so an
        // original gone by then changes nothing any more.
        let captured = job
            .settings
            .preserve_timestamps
            .then(|| original.read(|| capture_date_with(job.source, &exif_sidecar)))
            .transpose()?;
        let developed = self.develop(job, &original)?;
        let source_path_str = developed.path.as_str();
        let catalog = || job.catalog.clone();
        let written = std::sync::Mutex::new(None);
        let write = |path: &Path, _extension: &str, encoded: EncodedExport| {
            let miss = encoded.size_limit_miss();
            let file = job.publish.write_export(path, encoded)?;
            if let Some(miss) = miss {
                // The CLI's log is its result; the app queue shows it per photo.
                log::warn!("{}", miss.for_file(path).describe());
            }
            *written.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
            Ok(())
        };
        self.with_env(|env| {
            render_and_save(
                source_path_str,
                developed.source,
                &developed.recipe,
                &developed.versions,
                &job.settings,
                env,
                developed.is_raw,
                &ExportOutput {
                    path: job.output,
                    format: job.format,
                    exif_sidecar: &exif_sidecar,
                    catalog: &catalog,
                    write: &write,
                    enlarger: self.enlarger.as_deref(),
                    provenance: self.provenance.as_deref(),
                    source_generated: job.source_generated,
                    original: Some(&original),
                },
                &|| Ok(()),
            )
        })?;
        if let Some(captured) = captured {
            set_capture_file_times(job.output, captured);
        }
        written
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .ok_or_else(|| format!("{}: nothing was written", job.output.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use little_exif::{exif_tag::ExifTag, metadata::Metadata};
    use std::fs;

    #[test]
    fn the_cli_export_reads_a_corrected_capture_time_like_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("camera.jpg");
        image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4))
            .save(&source)
            .unwrap();
        let mut exif = Metadata::new();
        exif.set_tag(ExifTag::Make("Maker".into()));
        exif.set_tag(ExifTag::DateTimeOriginal("2026:10:30 23:30:00".into()));
        exif.set_tag(ExifTag::SubSecTimeOriginal("05".into()));
        exif.write_to_file(&source).unwrap();
        // Nothing changed: the export reads the file's own EXIF.
        assert_eq!(source_exif(&source, None), None);
        let fields = [
            ("DateTimeOriginal", Some("2026-10-31 00:30:00".to_string())),
            ("SubSecTimeOriginal", Some("05".to_string())),
            ("OffsetTimeOriginal", None),
        ];
        let corrected = source_exif(&source, Some(&fields)).unwrap();
        assert_eq!(corrected["DateTimeOriginal"], "2026-10-31 00:30:00");
        assert!(!corrected.contains_key("Make"), "the file's own");
        assert!(corrected.contains_key(crate::exif_processing::CAPTURE_CORRECTED));
        assert!(!corrected.contains_key("OffsetTimeOriginal"));
        // Outside a session: the correction the app left beside the photo.
        assert_eq!(sidecar_capture(&source), None, "no sidecar");
        let sidecar = crate::exif_processing::get_primary_sidecar_path(&source);
        let state = |date: &str| {
            serde_json::json!({"version": 1, "rating": 0, "adjustments": null,
                "exif": {"Make": "Maker", "DateTimeOriginal": date, "SubSecTimeOriginal": "05"}})
            .to_string()
        };
        fs::write(&sidecar, state("2026-10-30 23:30:00")).unwrap();
        assert_eq!(sidecar_capture(&source), None, "the file's own time");
        fs::write(&sidecar, state("2026-10-31 00:30:00")).unwrap();
        assert_eq!(
            sidecar_capture(&source).unwrap()[0].1.as_deref(),
            Some("2026-10-31 00:30:00")
        );
        // Its file times follow the corrected date.
        let date = crate::exif_processing::capture_date_with(&source, &|| Some(corrected.clone()));
        let local = date.to_zoned_datetime(rawtonic_runtime::local_time::zone());
        assert_eq!((local.day(), local.hour(), local.minute()), (31, 0, 30));
    }
}
