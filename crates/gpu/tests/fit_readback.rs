//! Use the GPU library as the app does. Its unit tests give intermediate
//! float textures COPY_SRC for inspection, masking missing readback usage.
use std::sync::Arc;

use image::{DynamicImage, Rgb, Rgb32FImage};
use rawtonic_engine::image_processing::get_all_adjustments_from_json;
use rawtonic_gpu::gpu_processing::{GpuContext, color_noise_view, gpu_scoped};
use serde_json::json;

#[test]
#[ignore = "requires a native GPU"]
fn fit_readback_validates_with_production_texture_usages() {
    let context = GpuContext::headless().unwrap();
    let source = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
        512,
        384,
        Rgb([0.25, 0.5, 0.75]),
    )));
    let recipe = json!({"colorNoiseReduction": 25, "colorNoiseVersion": 11});
    let global = get_all_adjustments_from_json(&recipe, true, Some(1)).global;
    // More than one stripe, a partial last stripe and padded readback rows.
    let fit = gpu_scoped(&context.device, || {
        color_noise_view::reduced_render_input(
            &context,
            &source,
            &recipe,
            &global,
            (201, 151),
            &|| false,
            &|work| work(),
            None,
        )
    })
    .expect("Fit reduction must pass wgpu validation")
    .expect("Fit reduction failed")
    .expect("missing Fit input");
    assert_eq!(fit.dimensions(), (201, 151));
    for pixel in fit.pixels() {
        for (channel, expected) in pixel.0.into_iter().zip([0.25, 0.5, 0.75]) {
            assert!(
                (channel - expected).abs() < 0.001,
                "unexpected Fit pixel {pixel:?}"
            );
        }
    }
}
