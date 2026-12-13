// SPDX-License-Identifier: AGPL-3.0-or-later
//! Photo gate protocol (scripts/photo-gate/series.py). One GPU context for
//! all anchors. JSON lines in both directions, then packed native RGBA16 out.
//! Nothing written to disk, no recipe or application override.
use anyhow::{Context, Result, ensure};
use image::DynamicImage;
use rawtonic_engine::{
    baseline_exposure::apply_base_look,
    image_loader::{BaseImageOptions, DecodeMeasures, load_base_image_measured},
    image_processing::{get_all_adjustments_from_json, resample_f32_image},
};
use rawtonic_gpu::gpu_processing::{
    GpuContext, GpuProcessorSlot, ReadbackShader, RenderOutputPrecision, RenderRequest,
    RenderSource, process_and_get_dynamic_image_inner,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs,
    io::{self, BufRead, Write},
    sync::Mutex,
};

#[derive(Deserialize)]
struct Group {
    anchor: String,
    neighbours: [String; 2],
    recipe: Value,
}

#[derive(Deserialize)]
struct Swaps {
    edits: Vec<Value>,
    measures: Vec<DecodeMeasures>,
}

fn decode(path: &str, recipe: &Value) -> Result<(DynamicImage, DecodeMeasures)> {
    let mut options = BaseImageOptions::default().for_recipe(recipe, path);
    options.sharpening_amount = 0.;
    options.color_nr_amount = 0.;
    let (image, measures) =
        load_base_image_measured(&fs::read(path)?, path, false, &options, None)?;
    Ok((
        image,
        measures.context("series requires a full RAW decode")?,
    ))
}

fn probes(image: &DynamicImage, own: DecodeMeasures) -> Result<Vec<DecodeMeasures>> {
    let (w, h) = (image.width(), image.height());
    let mut probes = vec![own];
    for (x, y, width, height) in [
        (w / 10, 0, w - w / 10, h),
        (0, 0, w - w / 10, h),
        (0, h / 10, w, h - h / 10),
        (0, 0, w, h - h / 10),
    ] {
        probes.push(DecodeMeasures::of(&image.crop_imm(x, y, width, height)));
    }
    for ev in [-1f32, -0.3, 0.3, 1.] {
        let mut shifted = image.clone();
        let factor = ev.exp2();
        for x in shifted
            .as_mut_rgb32f()
            .context("expected linear RGB")?
            .as_mut()
        {
            *x *= factor;
        }
        probes.push(DecodeMeasures::of(&shifted));
    }
    Ok(probes)
}

/// The fixed preview the series renders: Develop's resampling, which keeps
/// values above white and negative wide-gamut channels.
fn preview_of(image: &DynamicImage) -> DynamicImage {
    resample_f32_image(image, 768, 768)
}

pub(super) fn run() -> Result<()> {
    let gpu = GpuContext::headless().map_err(anyhow::Error::msg)?;
    let slot = GpuProcessorSlot::new(None);
    let cache = Mutex::new(None);
    let mut input = io::stdin().lock().lines();
    let mut output = io::stdout().lock();
    let mut id = 0;
    while let Some(line) = input.next() {
        let Group {
            anchor,
            neighbours,
            recipe,
        } = serde_json::from_str(&line?)?;
        let (image, own) = decode(&anchor, &recipe)?;
        let mut values = probes(&image, own)?;
        // `DynamicImage::resize` would clamp float channels to 0..1.
        let preview = preview_of(&image);
        drop(image);
        for path in neighbours {
            values.push(decode(&path, &recipe)?.1);
        }
        ensure!(
            values.iter().all(|v| v.image_key.is_some()),
            "missing image key"
        );
        serde_json::to_writer(&mut output, &(preview.width(), preview.height(), values))?;
        writeln!(output)?;
        output.flush()?;

        let swaps: Swaps = serde_json::from_str(&input.next().context("missing swaps")??)?;
        ensure!(
            swaps.measures.first() == Some(&own),
            "own measures changed in transit"
        );
        for edit in swaps.edits {
            // First render directly, then with the round-tripped measures
            // (byte equality checked by the gate), then with the neighbours.
            for measures in std::iter::once(&own).chain(&swaps.measures) {
                id += 1;
                let mut a = get_all_adjustments_from_json(&edit, true, None);
                apply_base_look(&mut a.uniforms.global, &anchor, Some(measures), None);
                let frame = process_and_get_dynamic_image_inner(
                    &gpu,
                    &slot,
                    &cache,
                    RenderSource::Image {
                        image: &preview,
                        transform_hash: id,
                    },
                    RenderRequest {
                        adjustments: a,
                        mask_bitmaps: &[],
                        lut: None,
                        roi: None,
                    },
                    "series",
                    RenderOutputPrecision::SixteenBit,
                    false,
                    None,
                    None,
                    ReadbackShader::Export,
                )
                .map_err(anyhow::Error::msg)?;
                ensure!(
                    frame.as_rgba16().is_some()
                        && frame.width() == preview.width()
                        && frame.height() == preview.height(),
                    "unexpected series frame"
                );
                output.write_all(frame.as_bytes())?;
            }
        }
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb32FImage;

    #[test]
    fn the_series_preview_keeps_values_beyond_white_and_below_black() {
        // SERGATE1 review: highlight detail above white must reach the shader.
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            1536,
            1024,
            image::Rgb([2.5, -0.25, 0.5]),
        ));
        let preview = preview_of(&image).to_rgb32f();
        assert_eq!(preview.dimensions(), (768, 512));
        let p = preview.get_pixel(300, 200);
        assert!(p[0] > 2.4 && p[1] < -0.2, "{p:?}");
    }
}
