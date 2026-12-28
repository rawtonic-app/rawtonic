use crate::state::ai::AiState;
use crate::state::lock::lock_recover;
use anyhow::Result;
use futures::stream::{self, StreamExt};
use image::{DynamicImage, imageops::FilterType};
use ndarray::Array;
use ort::value::Tensor;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::task::JoinHandle;
use walkdir::WalkDir;

use crate::app_state::AppState;
use crate::file_management::{self, KeywordChange, SaveFailure, parse_virtual_path};
use crate::formats::is_supported_image_file;
use crate::image_processing::ImageMetadata;
use crate::ipc::CommandError;
use crate::tagging_utils::candidates::TAG_CANDIDATES;
use crate::tagging_utils::hierarchy::TAG_HIERARCHY;
use rawtonic_metadata::labels;
use rawtonic_metadata::photo_ref;

pub const USER_TAG_PREFIX: &str = "user:";

/// SigLIP 2 input: the photo squashed to 224 x 224, `(v / 255 - 0.5) / 0.5`.
fn preprocess_siglip_image(image: &DynamicImage) -> Array<f32, ndarray::Dim<[usize; 4]>> {
    let input_size = 224;
    let resized = image.resize_exact(input_size, input_size, FilterType::Triangle);
    let rgb_image = resized.to_rgb8();
    let mut array = Array::zeros((1, 3, input_size as usize, input_size as usize));
    for (x, y, pixel) in rgb_image.enumerate_pixels() {
        for c in 0..3 {
            array[[0, c, y as usize, x as usize]] = pixel[c] as f32 / 127.5 - 1.0;
        }
    }
    array
}

/// SigLIP 2's learned calibration: score = sigmoid(scale * cosine + bias).
pub(crate) const SIGLIP_LOGIT_SCALE: f32 = 112.668_9;
pub(crate) const SIGLIP_LOGIT_BIAS: f32 = -16.771_725;
/// A tag is kept when its score reaches this share of the best tag's.
const RELATIVE_TAG_SCORE: f32 = 0.1;
const MIN_TAG_SCORE: f32 = 0.0005;
/// The prompt the built-in tag embeddings were computed with.
const TAG_PROMPT: &str = "a photo of ";

fn tag_score(cosine: f32) -> f32 {
    1.0 / (1.0 + (-(SIGLIP_LOGIT_SCALE * cosine + SIGLIP_LOGIT_BIAS)).exp())
}

/// The tags of `tags` whose scores are near the best one, best first.
fn select_tags(scores: &[f32], tags: &[String], max_tags: usize) -> Vec<String> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    let best = order.first().map(|&i| scores[i]).unwrap_or(0.0);
    let floor = MIN_TAG_SCORE.max(best * RELATIVE_TAG_SCORE);
    order
        .into_iter()
        .take(max_tags)
        .filter(|&i| scores[i] >= floor)
        .map(|i| tags[i].clone())
        .collect()
}

fn rgb_to_hsv((r, g, b): (u8, u8, u8)) -> (f32, f32, f32) {
    let r = r as f32 / 255.0;
    let g = g as f32 / 255.0;
    let b = b as f32 / 255.0;

    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let h = if delta.abs() < f32::EPSILON {
        0.0
    } else if (max - r).abs() < f32::EPSILON {
        60.0 * (((g - b) / delta) % 6.0)
    } else if (max - g).abs() < f32::EPSILON {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };

    let s = if max.abs() < f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    let v = max;

    (h, s, v)
}

pub fn extract_color_tags(image: &DynamicImage) -> Vec<String> {
    let resized = image.resize(100, 100, FilterType::Triangle);
    let rgb_image = resized.to_rgb8();
    let mut color_counts: HashMap<String, u32> = HashMap::new();

    for pixel in rgb_image.pixels() {
        let rgb = (pixel[0], pixel[1], pixel[2]);
        let (h, s, v) = rgb_to_hsv(rgb);

        let color_name = if v < 0.2 {
            "black".to_string()
        } else if s < 0.1 {
            if v > 0.8 {
                "white".to_string()
            } else {
                "gray".to_string()
            }
        } else {
            match h {
                _ if !(20.0..340.0).contains(&h) => "red".to_string(),
                _ if (20.0..45.0).contains(&h) => "orange".to_string(),
                _ if (45.0..70.0).contains(&h) => "yellow".to_string(),
                _ if (70.0..160.0).contains(&h) => "green".to_string(),
                _ if (160.0..260.0).contains(&h) => "blue".to_string(),
                _ if (260.0..340.0).contains(&h) => "purple".to_string(),
                _ => "unknown".to_string(),
            }
        };

        if (color_name == "orange" || color_name == "red") && v < 0.6 && s < 0.7 {
            *color_counts.entry("brown".to_string()).or_insert(0) += 1;
        } else {
            *color_counts.entry(color_name).or_insert(0) += 1;
        }
    }

    let mut colorful_tags: Vec<(String, u32)> = color_counts
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "black" | "white" | "gray"))
        .map(|(name, &count)| (name.clone(), count))
        .collect();

    colorful_tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    if !colorful_tags.is_empty() {
        colorful_tags
            .into_iter()
            .take(2)
            .map(|(name, _)| name)
            .collect()
    } else {
        color_counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
            .map(|(name, _)| vec![name])
            .unwrap_or_default()
    }
}

/// Embeddings of the user's own tags ("a photo of <tag>", lower case), one
/// row of `SIGLIP_EMBED_DIM` per tag.
pub fn embed_custom_tags(
    text: &crate::ai_processing::TextEncoder,
    tags: &[String],
) -> Result<Vec<f32>> {
    let prompts: Vec<String> = tags
        .iter()
        .map(|t| format!("{TAG_PROMPT}{}", t.to_lowercase()))
        .collect();
    embed_texts(text, prompts)
}

/// SigLIP 2 text embeddings of `prompts` as given, one row of
/// `SIGLIP_EMBED_DIM` per prompt (unit length).
pub fn embed_texts(
    text: &crate::ai_processing::TextEncoder,
    prompts: Vec<String>,
) -> Result<Vec<f32>> {
    let count = prompts.len();
    let encodings = text
        .tokenizer
        .encode_batch(prompts, true)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let len = encodings.first().map(|e| e.get_ids().len()).unwrap_or(0);
    let ids: Vec<i64> = encodings
        .iter()
        .flat_map(|e| e.get_ids().iter().map(|&i| i as i64))
        .collect();
    let ids = Array::from_shape_vec((count, len), ids)?;
    text.session.run(|session| {
        let outputs = session.run(ort::inputs![Tensor::from_array(ids.clone())?])?;
        let embeds: Vec<f32> = outputs[0]
            .try_extract_array::<f32>()?
            .iter()
            .copied()
            .collect();
        rawtonic_onnx::ensure_finite(&embeds)?;
        Ok(embeds)
    })
}

/// The SigLIP 2 image embedding of `image` (`SIGLIP_EMBED_DIM` values, unit
/// length), as automatic tags and content search read it: the photo
/// squashed to 224 × 224.
pub fn image_embedding(image: &DynamicImage, vision: &rawtonic_onnx::Model) -> Result<Vec<f32>> {
    let input = preprocess_siglip_image(image);
    vision.run(|session| {
        let outputs = session.run(ort::inputs![Tensor::from_array(input.clone())?])?;
        let embedding: Vec<f32> = outputs[0]
            .try_extract_array::<f32>()?
            .iter()
            .copied()
            .collect();
        rawtonic_onnx::ensure_finite(&embedding)?;
        Ok(embedding)
    })
}

/// Tags for `image` among `tags`, whose embeddings are `tag_embeddings`
/// (`SIGLIP_EMBED_DIM` per tag), from its embedding `image_embedding`.
/// Built-in tags also get colour tags and their parents in the hierarchy.
pub fn generate_tags(
    image: &DynamicImage,
    image_embedding: &[f32],
    tags: &[String],
    tag_embeddings: &[f32],
    is_custom: bool,
    max_tags: usize,
) -> Result<Vec<String>> {
    let dim = crate::ai_processing::SIGLIP_EMBED_DIM;
    let scores: Vec<f32> = tag_embeddings
        .chunks_exact(dim)
        .map(|row| tag_score(row.iter().zip(image_embedding).map(|(a, b)| a * b).sum()))
        .collect();
    let initial_tags = select_tags(&scores, tags, max_tags);

    let color_tags = if is_custom {
        Vec::new()
    } else {
        extract_color_tags(image)
    };
    Ok(limit_tags(&initial_tags, !is_custom, color_tags, max_tags))
}

// Adapted from CyberTimon/RapidRAW 367145a1, AGPL-3.0.
fn limit_tags(
    ranked_tags: &[String],
    add_parents: bool,
    color_tags: Vec<String>,
    max_tags: usize,
) -> Vec<String> {
    let mut final_tags: Vec<String> = Vec::new();
    let mut add_tag = |tag: &str| {
        if final_tags.len() < max_tags && !final_tags.iter().any(|t| t == tag) {
            final_tags.push(tag.to_string());
        }
    };
    for tag in ranked_tags {
        add_tag(tag);
        if add_parents && let Some(parents) = TAG_HIERARCHY.get(tag.as_str()) {
            for parent in parents {
                add_tag(parent);
            }
        }
    }
    for color_tag in &color_tags {
        add_tag(color_tag);
    }
    final_tags
}

#[tauri::command]
pub async fn start_background_indexing(
    folder_path: String,
    app_handle: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), CommandError> {
    // The AI state is its own (`state::ai`); `state` stays in the
    // signature the typed-error contract pins (commandErrors.test.ts).
    let _ = state;
    let ai_app = app_handle.clone();
    let ai_state = ai_app.state::<AiState>();
    if let Some(handle) = lock_recover(&ai_state.indexing_task).take() {
        println!("Cancelling previous indexing task.");
        handle.abort();
    }

    let settings = crate::state::settings::try_current(&app_handle)?;
    if !settings.enable_ai_tagging.unwrap_or(false) {
        return Ok(());
    }

    let max_concurrent_tasks = settings.tagging_thread_count.unwrap_or(3).max(1) as usize;
    let custom_ai_tags: Vec<String> = settings
        .custom_ai_tags
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    let is_custom = !custom_ai_tags.is_empty();
    let ai_tag_count = settings.ai_tag_count.unwrap_or(10) as usize;

    let tag_models =
        crate::ai_processing::get_or_init_tag_models(&app_handle, &ai_state, is_custom)
            .await
            .map_err(CommandError::from)?;
    // The tag list and its embeddings, once for the whole folder.
    let (tag_names, tag_embeddings) = match &tag_models.text {
        Some(text) if is_custom => {
            let embeddings = embed_custom_tags(text, &custom_ai_tags).map_err(|e| e.to_string())?;
            (custom_ai_tags, embeddings)
        }
        _ => (
            TAG_CANDIDATES.iter().map(|&s| s.to_string()).collect(),
            tag_models.tag_embeddings.clone(),
        ),
    };

    let app_handle_clone = app_handle.clone();

    let task: JoinHandle<()> = tokio::spawn(async move {
        let _ = app_handle_clone.emit("indexing-started", ());
        println!("Starting background indexing for: {}", folder_path);
        println!(
            "Using {} concurrent threads for AI tagging.",
            max_concurrent_tasks
        );

        let gpu_context = crate::gpu_processing::get_or_init_gpu_context(
            &app_handle.state::<crate::state::gpu::GpuState>(),
            &app_handle,
        )
        .ok();

        let image_paths: Vec<PathBuf> = match fs::read_dir(&folder_path) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file() && is_supported_image_file(path.to_string_lossy().as_ref())
                })
                .collect(),
            Err(e) => {
                eprintln!("Failed to read directory '{}': {}", folder_path, e);
                let _ = app_handle_clone
                    .emit("indexing-error", format!("Failed to read directory: {}", e));
                *lock_recover(&app_handle_clone.state::<AiState>().indexing_task) = None;
                return;
            }
        };

        println!(
            "Found {} images to process in {}",
            image_paths.len(),
            folder_path
        );
        let total_images = image_paths.len();
        let processed_count = Mutex::new(0);
        let tag_set = (tag_names, tag_embeddings);
        let app_handle_inner = app_handle_clone.clone();

        for_each_blocking(image_paths, max_concurrent_tasks, move |path| {
            let path_str = path.to_string_lossy().to_string();
            let (_, sidecar_path) = parse_virtual_path(&path_str);

            let metadata = crate::exif_processing::load_sidecar(&sidecar_path);

            let should_generate_tags = match &metadata.tags {
                None => true,
                Some(tags) => !tags
                    .iter()
                    .any(|tag| !labels::is_editor_tag(tag) && !tag.starts_with(USER_TAG_PREFIX)),
            };

            if should_generate_tags {
                match file_management::get_cached_or_generate_thumbnail_image(
                    &path_str,
                    &app_handle_inner,
                    gpu_context.as_ref(),
                ) {
                    Ok(image) => {
                        let embedding = image_embedding(&image, &tag_models.vision);
                        if let Ok(embedding) = &embedding {
                            // One vision pass for both: content search
                            // keeps this photograph's embedding.
                            crate::content_search::share_embedding(
                                &app_handle_inner,
                                &path_str,
                                embedding,
                            );
                        }
                        if let Ok(ai_tags) = embedding.and_then(|embedding| {
                            generate_tags(
                                &image,
                                &embedding,
                                &tag_set.0,
                                &tag_set.1,
                                is_custom,
                                ai_tag_count,
                            )
                        }) {
                            println!("Found AI tags for {}: {:?}", path_str, ai_tags);
                            if let Err(e) = store_ai_tags(&sidecar_path, ai_tags) {
                                eprintln!("Could not save AI tags for {}: {}", path_str, e);
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "Could not get or generate image for tagging {}: {}",
                            path_str, e
                        );
                    }
                }
            }

            let mut count = processed_count.lock().unwrap();
            *count += 1;
            let _ = app_handle_inner.emit(
                "indexing-progress",
                serde_json::json!({
                    "current": *count,
                    "total": total_images
                }),
            );
        })
        .await;

        println!("Background indexing finished for: {}", folder_path);
        let _ = app_handle_clone.emit("indexing-finished", ());

        *lock_recover(&app_handle_clone.state::<AiState>().indexing_task) = None;
    });

    *lock_recover(&ai_state.indexing_task) = Some(task);

    Ok(())
}

/// Runs `work` for each of `items` on blocking workers, at most `limit` at
/// a time. Decoding and inference block for seconds: on the async executor
/// they would run one by one and could not be stopped. Aborting the task
/// that awaits this starts no further items; running ones finish.
async fn for_each_blocking<T: Send + 'static>(
    items: Vec<T>,
    limit: usize,
    work: impl Fn(T) + Send + Sync + 'static,
) {
    let work = Arc::new(work);
    stream::iter(items)
        .for_each_concurrent(limit, |item| {
            let work = Arc::clone(&work);
            async move {
                if let Err(e) = tokio::task::spawn_blocking(move || work(item)).await {
                    eprintln!("AI tagging worker failed: {e}");
                }
            }
        })
        .await;
}

/// Adds `ai_tags` to the photo's saved tags. Inference takes seconds, and
/// the user may edit, rate or label the photo meanwhile: the sidecar is read
/// again here, under the same turn as those edits, and only its tags change.
pub(crate) fn store_ai_tags(sidecar_path: &Path, ai_tags: Vec<String>) -> Result<(), String> {
    let _turn = file_management::sidecar_field_edit();
    let (mut metadata, base) = crate::exif_processing::load_sidecar_to_change(sidecar_path)?;
    let mut tags: HashSet<String> = metadata.tags.unwrap_or_default().into_iter().collect();
    tags.extend(ai_tags);
    let mut tags: Vec<String> = tags.into_iter().collect();
    tags.sort_unstable();
    metadata.tags = Some(tags);
    let json_string = serde_json::to_string_pretty(&metadata).map_err(|e| e.to_string())?;
    crate::session_bridge::write_editor_sidecar_from(sidecar_path, json_string, &base)
        .map_err(|e| e.to_string())
}

fn modify_tags_for_path(
    path_str: &str,
    app_handle: &AppHandle,
    modify_fn: impl Fn(&mut Vec<String>),
) -> Result<KeywordChange, String> {
    let (source_path, sidecar_path) = parse_virtual_path(path_str);

    let (mut metadata, base) = crate::exif_processing::load_sidecar_to_change(&sidecar_path)?;
    let before = metadata.tags.clone();
    update_tags(&source_path, &mut metadata, modify_fn);
    let change = KeywordChange::between(path_str, before.as_deref(), metadata.tags.as_deref());
    crate::session_bridge::write_editor_sidecar_from(
        &sidecar_path,
        serde_json::to_string_pretty(&metadata).map_err(|e| e.to_string())?,
        &base,
    )
    .map_err(|e| e.to_string())?;

    if let Ok(settings) = crate::state::settings::try_current(app_handle)
        && settings.enable_xmp_sync.unwrap_or(false)
    {
        let create_if_missing = settings.create_xmp_if_missing.unwrap_or(false);
        file_management::sync_metadata_to_xmp(&source_path, &metadata, create_if_missing);
    }

    Ok(change)
}

/// The metadata of `sidecar_path` with `modify_fn` applied to its tags (sorted
/// and without doubles; empty tags are none), as a keyword write saves it.
#[cfg(test)]
fn change_tags(
    source_path: &Path,
    sidecar_path: &Path,
    modify_fn: impl Fn(&mut Vec<String>),
) -> Result<ImageMetadata, String> {
    let (mut metadata, _) = crate::exif_processing::load_sidecar_to_change(sidecar_path)?;
    update_tags(source_path, &mut metadata, modify_fn);
    Ok(metadata)
}

fn update_tags(
    source_path: &Path,
    metadata: &mut ImageMetadata,
    modify_fn: impl Fn(&mut Vec<String>),
) {
    let mut tags = metadata.tags.take().unwrap_or_default();
    modify_fn(&mut tags);
    tags.sort_unstable();
    tags.dedup();
    metadata.tags = (!tags.is_empty()).then_some(tags);
    crate::exif_processing::keep_own_exif(metadata, source_path);
}

/// Adds `tag` to each of `paths`. A batch save that failed for some
/// photographs rejects with a `SaveFailure` naming them (the others have the
/// tag), as every other batch write does; see `add_tag_for_paths_blocking`.
#[tauri::command]
pub async fn add_tag_for_paths(
    paths: Vec<String>,
    tag: String,
    app_handle: AppHandle,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let unsaved = paths.clone();
    crate::file_management::blocking(move || add_tag_for_paths_blocking(paths, tag, app_handle))
        .await
        .unwrap_or_else(|error| tag_failures_unsaved(&unsaved, &error))
}

/// Adds `tag` to each of `paths`; `Err` names the photographs whose sidecar
/// (or XMP) could not be written.
fn add_tag_for_paths_blocking(
    paths: Vec<String>,
    tag: String,
    app_handle: AppHandle,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let _job = crate::batch_journal::begin(
        &app_handle,
        crate::batch_journal::BatchKind::KeywordAdd { tag: tag.clone() },
        "add_tag_for_paths",
        serde_json::json!({ "tag": tag }),
        None,
        &paths,
        crate::batch_journal::current,
    );
    tag_paths(&paths, &app_handle, |tags| {
        if !tags.contains(&tag) {
            tags.push(tag.clone());
        }
    })
}

/// Removes `tag` from each of `paths`. A batch save that failed for some
/// photographs rejects with a `SaveFailure` naming them (the tag is gone from
/// the others), as every other batch write does.
#[tauri::command]
pub async fn remove_tag_for_paths(
    paths: Vec<String>,
    tag: String,
    app_handle: AppHandle,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let unsaved = paths.clone();
    crate::file_management::blocking(move || remove_tag_for_paths_blocking(paths, tag, app_handle))
        .await
        .unwrap_or_else(|error| tag_failures_unsaved(&unsaved, &error))
}

/// Removes `tag` from each of `paths`; `Err` names the photographs whose
/// sidecar (or XMP) could not be written.
fn remove_tag_for_paths_blocking(
    paths: Vec<String>,
    tag: String,
    app_handle: AppHandle,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let _job = crate::batch_journal::begin(
        &app_handle,
        crate::batch_journal::BatchKind::KeywordRemove { tag: tag.clone() },
        "remove_tag_for_paths",
        serde_json::json!({ "tag": tag }),
        None,
        &paths,
        crate::batch_journal::current,
    );
    tag_paths(&paths, &app_handle, |tags| {
        tags.retain(|t| t != &tag);
    })
}

/// Renames, moves or merges the keyword `from` (with every keyword under it)
/// to `to` on each of `paths`: `Animals|Dogs` renamed `Animals` → `Fauna`
/// is `Fauna|Dogs`. A batch save that failed for some photographs rejects
/// with a `SaveFailure` naming them (the others are renamed).
#[tauri::command]
pub async fn rename_keyword_for_paths(
    paths: Vec<String>,
    from: String,
    to: String,
    app_handle: AppHandle,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let unsaved = paths.clone();
    let from = rawtonic_metadata::keywords::normalize(&from);
    let to = rawtonic_metadata::keywords::normalize(&to);
    if from.is_empty() || to.is_empty() {
        return tag_failures_unsaved(&unsaved, "A keyword needs a name");
    }
    crate::file_management::blocking(move || {
        let _job = crate::batch_journal::begin(
            &app_handle,
            crate::batch_journal::BatchKind::KeywordRename {
                from: from.clone(),
                to: to.clone(),
            },
            "rename_keyword_for_paths",
            serde_json::json!({ "from": from, "to": to }),
            None,
            &paths,
            crate::batch_journal::current,
        );
        tag_paths(&paths, &app_handle, |tags| {
            rename_keyword_tags(tags, &from, &to)
        })
    })
    .await
    .unwrap_or_else(|error| tag_failures_unsaved(&unsaved, &error))
}

/// Deletes the keyword `path` from each of `paths`: the photographs lose it
/// and its children move up one level (Lightroom keeps a deleted keyword's
/// children). A batch save that failed for some photographs rejects with a
/// `SaveFailure` naming them (the others are changed).
#[tauri::command]
pub async fn delete_keyword_for_paths(
    paths: Vec<String>,
    path: String,
    app_handle: AppHandle,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let unsaved = paths.clone();
    let keyword = rawtonic_metadata::keywords::normalize(&path);
    if keyword.is_empty() {
        return tag_failures_unsaved(&unsaved, "A keyword needs a name");
    }
    crate::file_management::blocking(move || {
        let _job = crate::batch_journal::begin(
            &app_handle,
            crate::batch_journal::BatchKind::KeywordDelete {
                path: keyword.clone(),
            },
            "delete_keyword_for_paths",
            serde_json::json!({ "path": keyword }),
            None,
            &paths,
            crate::batch_journal::current,
        );
        tag_paths(&paths, &app_handle, |tags| {
            delete_keyword_tags(tags, &keyword)
        })
    })
    .await
    .unwrap_or_else(|error| tag_failures_unsaved(&unsaved, &error))
}

/// `tags` after Undo (or Redo) of `change`: the tags it added go and the tags
/// it removed come back (the other way for Redo). Tags the photograph gained
/// or lost since are not touched.
pub(crate) fn travel_keyword_change(tags: &mut Vec<String>, change: &KeywordChange, undo: bool) {
    let (gone, back) = if undo {
        (&change.added, &change.removed)
    } else {
        (&change.removed, &change.added)
    };
    tags.retain(|tag| !gone.contains(tag));
    for tag in back {
        if !tags.contains(tag) {
            tags.push(tag.clone());
        }
    }
}

/// Undo or Redo of a keyword write: each photograph loses what the write
/// added and gets back what it removed (`undo`), or the other way round.
/// Keywords the photograph gained or lost meanwhile stay as they are. Returns
/// what each photograph changed by, and a `SaveFailure` naming those not
/// saved.
#[tauri::command]
pub async fn restore_keywords(
    changes: Vec<KeywordChange>,
    undo: bool,
    app_handle: AppHandle,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let unsaved: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
    crate::file_management::blocking(move || {
        let results: Vec<(String, Result<KeywordChange, String>)> = changes
            .par_iter()
            .map(|change| {
                let _turn = file_management::sidecar_field_edit();
                (
                    change.path.clone(),
                    modify_tags_for_path(&change.path, &app_handle, |tags| {
                        travel_keyword_change(tags, change, undo)
                    }),
                )
            })
            .collect();
        let mut done = Vec::new();
        let mut failures = Vec::new();
        for (path, result) in results {
            match result {
                Ok(change) if !change.is_empty() => done.push(change),
                Ok(_) => {}
                Err(e) => failures.push((path, e)),
            }
        }
        match tag_failures(changes.len(), failures) {
            Ok(()) => Ok(done),
            Err(mut failure) => {
                failure.keywords = done;
                Err(failure)
            }
        }
    })
    .await
    .unwrap_or_else(|error| tag_failures_unsaved(&unsaved, &error))
}

/// The keyword a tag names (without the editor's `user:` marker), or None
/// for a colour label.
fn tag_keyword(tag: &str) -> Option<&str> {
    if labels::is_editor_tag(tag) {
        return None;
    }
    Some(tag.strip_prefix(USER_TAG_PREFIX).unwrap_or(tag))
}

/// `tag` with its keyword renamed from `from` to `to` (a keyword under
/// `from` keeps its levels below it); None when it is not within `from`.
pub(crate) fn renamed_tag(tag: &str, from: &str, to: &str) -> Option<String> {
    use rawtonic_metadata::keywords::{is_within, levels, normalize};
    let keyword = tag_keyword(tag)?;
    if !is_within(keyword, from) {
        return None;
    }
    let rest: Vec<&str> = levels(keyword).skip(levels(from).count()).collect();
    let path = normalize(
        &std::iter::once(to)
            .chain(rest)
            .collect::<Vec<_>>()
            .join("|"),
    );
    let marker = if tag.starts_with(USER_TAG_PREFIX) {
        USER_TAG_PREFIX
    } else {
        ""
    };
    Some(format!("{marker}{path}"))
}

/// Renames every keyword tag within `from` to `to`. A renamed keyword the
/// photograph has already (ignoring case, as the library compares them: a
/// merge) is kept once, in the spelling it had; the user's marker wins over
/// an automatic tag of the same keyword.
pub(crate) fn rename_keyword_tags(tags: &mut Vec<String>, from: &str, to: &str) {
    replace_keyword_tags(tags, |tag| renamed_tag(tag, from, to).map(Some));
}

/// Deletes the keyword `path` from the tags: its own tag goes, a tag under
/// it moves up one level (`rawtonic_metadata::keywords::without`).
pub(crate) fn delete_keyword_tags(tags: &mut Vec<String>, path: &str) {
    replace_keyword_tags(tags, |tag| {
        let keyword = tag_keyword(tag)?;
        if !rawtonic_metadata::keywords::is_within(keyword, path) {
            return None;
        }
        Some(
            rawtonic_metadata::keywords::without(keyword, path).map(|kept| {
                let marker = if tag.starts_with(USER_TAG_PREFIX) {
                    USER_TAG_PREFIX
                } else {
                    ""
                };
                format!("{marker}{kept}")
            }),
        )
    });
}

/// Replaces tags: `replace` says None to keep a tag, Some(None) to drop it
/// and Some(Some(new)) to change it. A changed keyword the photograph has
/// already (ignoring case) is kept once; see `rename_keyword_tags`.
fn replace_keyword_tags(tags: &mut Vec<String>, replace: impl Fn(&str) -> Option<Option<String>>) {
    let mut renamed: Vec<String> = Vec::new();
    tags.retain(|tag| match replace(tag) {
        Some(new) => {
            renamed.extend(new);
            false
        }
        None => true,
    });
    for tag in renamed {
        let Some(keyword) = tag_keyword(&tag).map(str::to_lowercase) else {
            continue;
        };
        let user = tag.starts_with(USER_TAG_PREFIX);
        match tags
            .iter()
            .position(|t| tag_keyword(t).is_some_and(|k| k.to_lowercase() == keyword))
        {
            Some(at) => {
                if user && !tags[at].starts_with(USER_TAG_PREFIX) {
                    let kept = tag_keyword(&tags[at]).unwrap_or_default().to_string();
                    tags[at] = format!("{USER_TAG_PREFIX}{kept}");
                }
            }
            None => tags.push(tag),
        }
    }
}

/// Changes the tags of each of `paths` with `modify_fn` and saves them. The
/// photographs that saved are not named: only those not saved are (`Err`),
/// so the frontend marks only those failed and the others as written. Both
/// the result and the failure carry what each saved photograph's keywords
/// gained and lost (`KeywordChange`), which Undo takes back.
fn tag_paths(
    paths: &[String],
    app_handle: &AppHandle,
    modify_fn: impl Fn(&mut Vec<String>) + Sync,
) -> Result<Vec<KeywordChange>, SaveFailure> {
    let results: Vec<(String, Result<KeywordChange, String>)> = paths
        .par_iter()
        .map(|path| {
            let _turn = file_management::sidecar_field_edit();
            (
                path.clone(),
                modify_tags_for_path(path, app_handle, &modify_fn),
            )
        })
        .collect();
    let mut changes = Vec::new();
    let mut failures = Vec::new();
    for (path, result) in results {
        match result {
            Ok(change) if !change.is_empty() => changes.push(change),
            Ok(_) => {}
            Err(e) => failures.push((path, e)),
        }
    }
    match tag_failures(paths.len(), failures) {
        Ok(()) => Ok(changes),
        Err(mut failure) => {
            failure.keywords = changes;
            Err(failure)
        }
    }
}

/// A keyword batch's report: `Ok` when every photograph saved, else the
/// photographs not saved (`SaveFailure.failed`, as given). The same shape the
/// other batch writes (`set_rating_for_paths`, `apply_adjustments_to_paths`)
/// report, which the frontend reads to mark only those failed.
fn tag_failures(total: usize, failures: Vec<(String, String)>) -> Result<(), SaveFailure> {
    SaveFailure::check(total, failures)
}

/// The keyword worker saving `paths` stopped (`error`): none of them saved.
fn tag_failures_unsaved(paths: &[String], error: &str) -> Result<Vec<KeywordChange>, SaveFailure> {
    tag_failures(
        paths.len(),
        paths
            .iter()
            .map(|path| (path.clone(), format!("Saving failed: {error}")))
            .collect(),
    )
    .map(|()| Vec::new())
}

fn sync_xmp_for_rrdata(
    rrdata_path: &Path,
    metadata: &ImageMetadata,
    enable_xmp_sync: bool,
    create_xmp_if_missing: bool,
) {
    if !enable_xmp_sync {
        return;
    }
    if let Some(source_path) = photo_ref::source_path_of_sidecar(rrdata_path) {
        file_management::sync_metadata_to_xmp(&source_path, metadata, create_xmp_if_missing);
    }
}

#[tauri::command]
pub async fn clear_ai_tags(root_path: String, app_handle: AppHandle) -> Result<usize, String> {
    crate::file_management::blocking(move || {
        // Keep color tags and user tags, remove others (AI tags)
        clear_tags_blocking(&root_path, &app_handle, |tag| {
            labels::is_editor_tag(tag) || tag.starts_with(USER_TAG_PREFIX)
        })
    })
    .await?
}

#[tauri::command]
pub async fn clear_all_tags(root_path: String, app_handle: AppHandle) -> Result<usize, String> {
    crate::file_management::blocking(move || {
        // Keep only color tags, remove AI and user tags
        clear_tags_blocking(&root_path, &app_handle, labels::is_editor_tag)
    })
    .await?
}

fn clear_tags_blocking(
    root_path: &str,
    app_handle: &AppHandle,
    keep: impl Fn(&str) -> bool,
) -> Result<usize, String> {
    let settings = crate::state::settings::current(app_handle);
    clear_tags_under(
        Path::new(root_path),
        keep,
        settings.enable_xmp_sync.unwrap_or(false),
        settings.create_xmp_if_missing.unwrap_or(false),
    )
}

/// Removes the tags `keep` refuses from every sidecar under `root`; returns
/// how many photos changed. Each photo is read and written like any other
/// tag edit (`load_sidecar`, `write_editor_sidecar`, one sidecar turn per
/// photo), so a library photo's catalog state changes with its sidecar file
/// and the tags do not come back from the catalog.
fn clear_tags_under(
    root: &Path,
    keep: impl Fn(&str) -> bool,
    enable_xmp_sync: bool,
    create_xmp_if_missing: bool,
) -> Result<usize, String> {
    if !root.exists() {
        return Err(format!("Root path does not exist: {}", root.display()));
    }
    let mut updated_count = 0;
    for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
        let path = entry.path();
        let sidecar = path
            .extension()
            .is_some_and(|e| e == photo_ref::SIDECAR_EXTENSION);
        if !(path.is_file() && sidecar) {
            continue;
        }
        let _turn = file_management::sidecar_field_edit();
        let Ok((mut metadata, base)) = crate::exif_processing::load_sidecar_to_change(path) else {
            continue;
        };
        let Some(tags) = &mut metadata.tags else {
            continue;
        };
        let original_len = tags.len();
        tags.retain(|tag| keep(tag));
        if tags.len() == original_len {
            continue;
        }
        if tags.is_empty() {
            metadata.tags = None;
        }
        if let Some(source) = photo_ref::source_path_of_sidecar(path) {
            crate::exif_processing::keep_own_exif(&mut metadata, &source);
        }
        if let Ok(json_string) = serde_json::to_string_pretty(&metadata)
            && crate::session_bridge::write_editor_sidecar_from(path, json_string, &base).is_ok()
        {
            updated_count += 1;
            sync_xmp_for_rrdata(path, &metadata, enable_xmp_sync, create_xmp_if_missing);
        }
    }
    Ok(updated_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_colour_counts_have_a_stable_tie_break() {
        for (left, right, expected) in [
            ([255, 0, 0], [0, 0, 255], vec!["blue", "red"]),
            ([0, 0, 0], [255, 255, 255], vec!["white"]),
        ] {
            let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(100, 100, |x, _| {
                image::Rgb(if x < 50 { left } else { right })
            }));
            for _ in 0..20 {
                assert_eq!(extract_color_tags(&image), expected);
            }
        }
    }

    #[test]
    fn generated_tag_budget_includes_parents_and_colours_in_rank_order() {
        let tags: Vec<String> = [
            "dog", "cat", "tree", "car", "bird", "flower", "house", "boat",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let dim = crate::ai_processing::SIGLIP_EMBED_DIM;
        let mut embeddings = vec![0.0; dim * tags.len()];
        for (i, row) in embeddings.chunks_exact_mut(dim).enumerate() {
            row[0] = 0.3 - i as f32 * 0.001;
        }
        let mut embedding = vec![0.0; dim];
        embedding[0] = 1.0;
        let image = DynamicImage::new_rgb8(2, 2);
        for limit in [0, 1, 8, 30] {
            let result =
                generate_tags(&image, &embedding, &tags, &embeddings, false, limit).unwrap();
            assert!(result.len() <= limit, "{result:?}");
            assert_eq!(
                result,
                generate_tags(&image, &embedding, &tags, &embeddings, false, limit).unwrap()
            );
            if limit > 0 {
                assert_eq!(result[0], "dog");
            }
            if limit == 8 {
                assert_eq!(&result[..4], ["dog", "animal", "pet", "cat"]);
            }
            if limit == 30 {
                assert_eq!(result.last().unwrap(), "black");
            }
            let custom =
                generate_tags(&image, &embedding, &tags, &embeddings, true, limit).unwrap();
            assert_eq!(custom, tags.iter().take(limit).cloned().collect::<Vec<_>>());
        }
    }

    /// Renaming a keyword renames the keywords under it, keeps others and
    /// colour labels, and merges into a keyword the photograph has.
    #[test]
    fn a_keyword_rename_moves_its_children_and_merges() {
        let mut tags: Vec<String> = [
            "user:Animals",
            "user:animals|Dogs|Beagle",
            "Animals|Cats",
            "user:Animalsx",
            "color:red",
            "user:Fauna|cats",
        ]
        .map(String::from)
        .to_vec();
        rename_keyword_tags(&mut tags, "Animals", "Fauna");
        assert_eq!(
            tags,
            [
                "user:Animalsx",
                "color:red",
                "user:Fauna|cats",
                "user:Fauna",
                "user:Fauna|Dogs|Beagle",
            ]
        );
        // A move under a new parent; a legacy flat `a > b` becomes a path.
        let mut tags = vec!["user:Dogs".to_string(), "user:places > asia".to_string()];
        rename_keyword_tags(&mut tags, "dogs", "Animals|Dogs");
        rename_keyword_tags(&mut tags, "places > asia", "places|asia");
        assert_eq!(tags, ["user:Animals|Dogs", "user:places|asia"]);
        // An automatic tag merged into the user's keyword keeps the user's marker.
        let mut tags = vec!["Fauna".to_string(), "user:Animals".to_string()];
        rename_keyword_tags(&mut tags, "Animals", "fauna");
        assert_eq!(tags, ["user:Fauna"]);
    }

    /// Deleting a keyword removes it and moves its children up one level,
    /// merging into a keyword the photograph has; colour labels stay.
    #[test]
    fn deleting_a_keyword_moves_its_children_up() {
        let mut tags: Vec<String> = [
            "user:Animals|Dogs",
            "user:Animals|Dogs|Beagle",
            "user:Animals|Beagle",
            "user:Animals|Cats",
            "color:red",
        ]
        .map(String::from)
        .to_vec();
        delete_keyword_tags(&mut tags, "animals|dogs");
        // `Animals|Dogs|Beagle` merges into the `Animals|Beagle` it has.
        assert_eq!(
            tags,
            ["user:Animals|Beagle", "user:Animals|Cats", "color:red"]
        );
        let mut tags = vec!["user:Animals".to_string(), "user:Animals|Dogs".to_string()];
        delete_keyword_tags(&mut tags, "Animals");
        assert_eq!(tags, ["user:Dogs"]);
    }

    /// What a write did is what Undo takes back: the stored keyword tags
    /// gained and lost, never a colour label.
    #[test]
    fn a_keyword_change_names_the_tags_gained_and_lost() {
        let before = ["user:Dogs".to_string(), "color:red".to_string()];
        let after = ["user:Pets|Dogs".to_string(), "color:blue".to_string()];
        let change = KeywordChange::between("a.raf", Some(&before), Some(&after));
        assert_eq!(change.added, ["user:Pets|Dogs"]);
        assert_eq!(change.removed, ["user:Dogs"]);
        assert!(KeywordChange::between("a.raf", Some(&before), Some(&before)).is_empty());
    }

    /// Undo and Redo of a keyword write change only the tags the write
    /// changed: a keyword added since, and a colour label, stay.
    #[test]
    fn undoing_a_keyword_write_keeps_what_changed_since() {
        let original = vec!["user:Dogs".to_string(), "color:red".to_string()];
        let mut tags = original.clone();
        // A rename `Dogs` → `Animals|Dogs` the photograph went through.
        rename_keyword_tags(&mut tags, "Dogs", "Animals|Dogs");
        let change = KeywordChange::between("a.raf", Some(&original), Some(&tags));
        // The photograph gained `beach` meanwhile.
        tags.push("user:beach".into());
        travel_keyword_change(&mut tags, &change, true);
        tags.sort();
        assert_eq!(tags, ["color:red", "user:Dogs", "user:beach"]);
        travel_keyword_change(&mut tags, &change, false);
        tags.sort();
        assert_eq!(tags, ["color:red", "user:Animals|Dogs", "user:beach"]);
    }

    #[test]
    fn a_keyword_write_reduces_a_legacy_exif_copy() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.tiff");
        // A little-endian TIFF with an ImageDescription set to "Original".
        let tiff = b"II*\0\x08\0\0\0\x01\0\x0e\x01\x02\0\x09\0\0\0\x1a\0\0\0\0\0\0\0Original\0";
        rawtonic_fs::atomic_write(&source, tiff).unwrap();
        let own = crate::exif_processing::original_exif(&source).unwrap();
        assert_eq!(
            own.get("ImageDescription").map(String::as_str),
            Some("Original")
        );

        let sidecar = crate::exif_processing::get_primary_sidecar_path(&source);
        crate::session_bridge::write_editor_sidecar(
            &sidecar,
            r#"{"version":1,"rating":3,"tags":["dog"],"adjustments":{},"exif":{"ImageDescription":"\"Original\"","Artist":"Ana"}}"#,
        )
        .unwrap();

        let changed =
            change_tags(&source, &sidecar, |tags| tags.push("user:beach".into())).unwrap();
        assert_eq!(changed.tags.unwrap(), ["dog", "user:beach"]);
        assert_eq!(changed.rating, 3);
        assert_eq!(changed.exif, None);
        assert_eq!(
            changed.exif_overrides.unwrap(),
            HashMap::from([("Artist".into(), "Ana".into())])
        );
    }

    #[test]
    fn clearing_folder_keywords_reduces_a_legacy_exif_copy() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.tiff");
        // A little-endian TIFF with an ImageDescription set to "Original".
        let tiff = b"II*\0\x08\0\0\0\x01\0\x0e\x01\x02\0\x09\0\0\0\x1a\0\0\0\0\0\0\0Original\0";
        rawtonic_fs::atomic_write(&source, tiff).unwrap();
        let own = crate::exif_processing::original_exif(&source).unwrap();
        assert_eq!(
            own.get("ImageDescription").map(String::as_str),
            Some("Original")
        );

        let sidecar = crate::exif_processing::get_primary_sidecar_path(&source);
        crate::session_bridge::write_editor_sidecar(
            &sidecar,
            r#"{"version":1,"rating":3,"tags":["dog"],"adjustments":{},"exif":{"ImageDescription":"\"Original\"","Artist":"Ana"}}"#,
        )
        .unwrap();

        assert_eq!(
            clear_tags_under(temp.path(), |_| false, false, false).unwrap(),
            1
        );
        let changed = crate::exif_processing::load_sidecar(&sidecar);
        assert_eq!(changed.tags, None);
        assert_eq!(changed.rating, 3);
        assert_eq!(changed.exif, None);
        assert_eq!(
            changed.exif_overrides.unwrap(),
            HashMap::from([("Artist".into(), "Ana".into())])
        );
    }

    /// A keyword batch whose save failed for some photographs reports exactly
    /// those paths (`SaveFailure.failed`), as the other batch writes do, so
    /// only they are marked failed; the others have the keyword.
    #[test]
    fn a_keyword_batch_reports_exactly_the_photos_not_saved() {
        use rawtonic_catalog::{Library, Mode};
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Keywords", Mode::Session).unwrap();
        let sidecar_of = |name: &str| lib.directory.join("Capture").join(format!("{name}.rrdata"));
        let save = |name: &str| {
            crate::session_bridge::write_editor_sidecar(
                sidecar_of(name),
                r#"{"version":1,"rating":3,"tags":["dog"],"adjustments":{}}"#,
            )
            .unwrap()
        };
        save("A.ARW");
        save("B.ARW");
        let a = lib.directory.join("Capture/A.ARW");
        let b = lib.directory.join("Capture/B.ARW");
        // B's sidecar cannot be replaced: a folder sits where the write goes.
        let blocked = sidecar_of("B.ARW");
        let kept = temp.path().join("kept.rrdata");
        fs::rename(&blocked, &kept).unwrap();
        fs::create_dir(&blocked).unwrap();

        // Each photograph's write as `modify_tags_for_path` does it (the XMP
        // sync after it needs an `AppHandle`; it is not part of this result).
        let add = |path: &str| {
            let (source, sidecar) = parse_virtual_path(path);
            change_tags(&source, &sidecar, |tags| tags.push("user:beach".into())).and_then(
                |changed| {
                    crate::session_bridge::write_editor_sidecar(
                        &sidecar,
                        serde_json::to_string_pretty(&changed).map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())
                },
            )
        };
        let paths: Vec<String> = [&a, &b]
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let failures = |paths: &[String]| -> Vec<(String, String)> {
            paths
                .iter()
                .filter_map(|path| add(path).err().map(|e| (path.clone(), e)))
                .collect()
        };

        let failure = tag_failures(paths.len(), failures(&paths)).unwrap_err();
        assert_eq!(failure.failed, [paths[1].clone()]);
        assert!(failure.message.contains("Could not save 1 of 2 photos"));
        // The photograph that saved has the keyword and keeps its own.
        let saved = crate::exif_processing::load_sidecar(&sidecar_of("A.ARW"));
        assert_eq!(saved.tags.unwrap(), ["dog", "user:beach"]);
        assert_eq!(saved.rating, 3);
        fs::remove_dir(&blocked).unwrap();
        fs::rename(&kept, &blocked).unwrap();
        let untouched = crate::exif_processing::load_sidecar(&sidecar_of("B.ARW"));
        assert_eq!(untouched.tags.unwrap(), ["dog"]);

        // Every photograph saved: no failure to report.
        save("B.ARW");
        assert!(tag_failures(paths.len(), failures(&paths)).is_ok());
        let both = crate::exif_processing::load_sidecar(&sidecar_of("B.ARW"));
        assert_eq!(both.tags.unwrap(), ["dog", "user:beach"]);
    }

    /// Background tagging must never lose an edit saved while its model ran:
    /// it re-reads the sidecar when it stores the tags, and waits while an
    /// edit holds the sidecar turn.
    #[test]
    fn ai_tags_keep_edits_saved_during_inference() {
        let tmp = tempfile::tempdir().unwrap();
        let sidecar = tmp.path().join("A.jpg.rrdata");
        let write = |json: &str| {
            crate::session_bridge::write_editor_sidecar(&sidecar, json).unwrap();
        };
        write(r#"{"version":1,"rating":0,"adjustments":{}}"#);

        // An edit saved after tagging read the photo for inference.
        write(r#"{"version":1,"rating":4,"tags":["user:trip"],"adjustments":{"exposure":1.5}}"#);
        store_ai_tags(&sidecar, vec!["dog".into()]).unwrap();
        let saved = crate::exif_processing::load_sidecar(&sidecar);
        assert_eq!(saved.rating, 4);
        assert_eq!(saved.adjustments["exposure"], 1.5);
        assert_eq!(saved.tags.unwrap(), ["dog", "user:trip"]);

        // An edit in progress (read, change, write) finishes first: the
        // tagger, started while the edit holds the turn, waits for it.
        let turn = file_management::sidecar_field_edit();
        let started = std::sync::Arc::new(std::sync::Barrier::new(2));
        let tagger = std::thread::spawn({
            let (sidecar, started) = (sidecar.clone(), started.clone());
            move || {
                started.wait();
                store_ai_tags(&sidecar, vec!["beach".into()]).unwrap()
            }
        });
        started.wait();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!tagger.is_finished(), "stored its tags during the edit");
        write(
            r#"{"version":1,"rating":5,"tags":["dog","user:trip"],"adjustments":{"exposure":2.0}}"#,
        );
        drop(turn);
        tagger.join().unwrap();
        let saved = crate::exif_processing::load_sidecar(&sidecar);
        assert_eq!(saved.rating, 5);
        assert_eq!(saved.adjustments["exposure"], 2.0);
        assert_eq!(saved.tags.unwrap(), ["beach", "dog", "user:trip"]);
    }

    /// Keywords, typed or found by AI tagging, never replace a sidecar that
    /// is there but cannot be read (BADSIDECAR1).
    #[test]
    fn keywords_leave_a_damaged_sidecar_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("A.jpg");
        let sidecar = tmp.path().join("A.jpg.rrdata");
        let damaged = r#"{"version":1,"rating":4,"adjustments":{"expos"#;
        fs::write(&sidecar, damaged).unwrap();
        for error in [
            store_ai_tags(&sidecar, vec!["dog".into()]).unwrap_err(),
            change_tags(&source, &sidecar, |tags| tags.push("sea".into())).unwrap_err(),
        ] {
            assert!(error.contains("A.jpg.rrdata"), "{error}");
        }
        assert_eq!(fs::read_to_string(&sidecar).unwrap(), damaged);
    }

    /// Clearing tags changes a session photo in its catalog too: the catalog
    /// is what the app reads, so a cleared tag must not come back from it.
    #[test]
    fn cleared_tags_stay_cleared_for_session_photos() {
        use rawtonic_catalog::{Library, Mode};
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Tags", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/A.ARW");
        fs::write(&source, b"tag fixture").unwrap();
        let sidecar = lib.directory.join("Capture/A.ARW.rrdata");
        crate::session_bridge::write_editor_sidecar(
            &sidecar,
            r#"{"version":1,"rating":3,"tags":["color:red","dog","user:trip"],"adjustments":{}}"#,
        )
        .unwrap();
        let ai_only = |tag: &str| labels::is_editor_tag(tag) || tag.starts_with(USER_TAG_PREFIX);
        assert_eq!(
            clear_tags_under(&lib.directory, ai_only, false, false),
            Ok(1)
        );
        let saved = crate::exif_processing::load_sidecar(&sidecar);
        let mut tags = saved.tags.unwrap();
        tags.sort();
        assert_eq!(tags, ["color:red", "user:trip"]);
        assert_eq!(saved.rating, 3);
        assert_eq!(
            clear_tags_under(&lib.directory, ai_only, false, false),
            Ok(0)
        );
        let colour_only = |tag: &str| labels::is_editor_tag(tag);
        assert_eq!(
            clear_tags_under(&lib.directory, colour_only, false, false),
            Ok(1)
        );
        let saved = crate::exif_processing::load_sidecar(&sidecar);
        assert_eq!(saved.tags.unwrap(), ["color:red"]);
        // The file beside the photo says the same.
        let file: serde_json::Value = serde_json::from_slice(&fs::read(&sidecar).unwrap()).unwrap();
        assert_eq!(file["tags"], serde_json::json!(["color:red"]));
    }

    /// Indexing runs its photos `limit` at a time beside the executor, and
    /// a cancelled run (a new folder, `abort`) starts no further photos.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn indexing_honours_the_thread_setting_and_stops_when_aborted() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let work = {
            let (running, most, started) = (running.clone(), most.clone(), started.clone());
            move |_: usize| {
                started.fetch_add(1, Ordering::SeqCst);
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(40));
                running.fetch_sub(1, Ordering::SeqCst);
            }
        };
        for_each_blocking((0..9).collect(), 3, work.clone()).await;
        assert_eq!(started.load(Ordering::SeqCst), 9);
        assert_eq!(most.load(Ordering::SeqCst), 3);

        started.store(0, Ordering::SeqCst);
        let task = tokio::spawn(for_each_blocking((0..100).collect(), 2, work));
        tokio::time::sleep(Duration::from_millis(100)).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let at_abort = started.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(at_abort < 100);
        assert_eq!(
            started.load(Ordering::SeqCst),
            at_abort,
            "started photos after abort"
        );
    }

    #[test]
    fn tags_near_the_best_score_are_kept_best_first() {
        let tags: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        // c is best; a reaches a tenth of it, d does not, b is under the floor.
        let scores = [0.012, 0.0001, 0.1, 0.009];
        assert_eq!(select_tags(&scores, &tags, 10), ["c", "a"]);
        assert_eq!(select_tags(&scores, &tags, 1), ["c"]);
        // Nothing above the absolute floor: no tags.
        assert!(select_tags(&[0.0002, 0.0001], &tags[..2], 10).is_empty());
    }

    #[test]
    fn scores_follow_siglips_calibration() {
        // sigmoid(scale * cos + bias) is one half where the cosine cancels the bias.
        let half = -SIGLIP_LOGIT_BIAS / SIGLIP_LOGIT_SCALE;
        assert!((tag_score(half) - 0.5).abs() < 1e-4);
        assert!(tag_score(0.05) < 0.001 && tag_score(0.25) > 0.99);
    }

    /// The text encoder gives the user's own tags the same embeddings the
    /// built-in list was exported with (same tokenizer, prompt and model).
    #[test]
    #[ignore = "needs AI_MODELS (pack incl. siglip2_text.onnx) and ORT_DYLIB_PATH"]
    fn own_tags_embed_like_the_built_in_list() {
        let models = std::path::PathBuf::from(std::env::var("AI_MODELS").unwrap());
        let text = crate::ai_processing::TextEncoder {
            session: rawtonic_onnx::Model::load_file(&models.join("siglip2_text.onnx")).unwrap(),
            tokenizer: tokenizers::Tokenizer::from_file(models.join("siglip2_tokenizer.json"))
                .unwrap(),
        };
        let built_in = crate::ai_processing::read_tag_embeddings(
            &std::fs::read(models.join("siglip2_tags.bin")).unwrap(),
            TAG_CANDIDATES.len(),
        )
        .unwrap();
        let dim = crate::ai_processing::SIGLIP_EMBED_DIM;
        let row = |i: usize| built_in[i * dim..(i + 1) * dim].to_vec();
        let picks = ["mountain", "golden hour", "dog"];
        let own: Vec<String> = picks.iter().map(|s| s.to_uppercase()).collect();
        let embedded = embed_custom_tags(&text, &own).unwrap();
        for (k, name) in picks.iter().enumerate() {
            let i = TAG_CANDIDATES.iter().position(|t| t == name).unwrap();
            let cosine: f32 = row(i)
                .iter()
                .zip(&embedded[k * dim..(k + 1) * dim])
                .map(|(a, b)| a * b)
                .sum();
            assert!(cosine > 0.9999, "{name}: cosine {cosine}");
        }
    }

    /// Tool: built-in tags for the images in `$AI_FILES` (`;`-separated).
    #[test]
    #[ignore = "tool: needs AI_FILES, AI_MODELS and ORT_DYLIB_PATH"]
    fn print_tags() {
        let models = std::path::PathBuf::from(std::env::var("AI_MODELS").unwrap());
        let vision = rawtonic_onnx::Model::load_file(&models.join("siglip2_vision.onnx")).unwrap();
        let embeddings = crate::ai_processing::read_tag_embeddings(
            &std::fs::read(models.join("siglip2_tags.bin")).unwrap(),
            TAG_CANDIDATES.len(),
        )
        .unwrap();
        let tags: Vec<String> = TAG_CANDIDATES.iter().map(|s| s.to_string()).collect();
        for path in std::env::var("AI_FILES").unwrap().split(';') {
            let image = image::open(path).unwrap();
            let embedding = image_embedding(&image, &vision).unwrap();
            let found = generate_tags(&image, &embedding, &tags, &embeddings, true, 10).unwrap();
            println!("{path}\t{}", found.join(", "));
        }
    }
}
