// Included only in a disposable GPU test build, single test per process.
static CLOCK: std::sync::OnceLock<wgpu::QuerySet> = std::sync::OnceLock::new();
static SLOT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(super) fn timed_pass() -> wgpu::ComputePassDescriptor<'static> {
    let i = SLOT.fetch_add(2, std::sync::atomic::Ordering::Relaxed);
    wgpu::ComputePassDescriptor {
        timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
            query_set: CLOCK.get().unwrap(),
            beginning_of_pass_write_index: Some(i),
            end_of_pass_write_index: Some(i + 1),
        }),
        ..Default::default()
    }
}

#[test]
#[ignore]
fn study_lumanr_clock() {
    let context = context();
    let device = &context.device;
    let queue = &context.queue;
    let q = CLOCK.get_or_init(|| {
        device.create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: wgpu::QueryType::Timestamp,
            count: 512,
        })
    });
    let buffer = |usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4096,
            usage,
            mapped_at_creation: false,
        })
    };
    use wgpu::BufferUsages as U;
    let dst = buffer(U::QUERY_RESOLVE | U::COPY_SRC);
    let cpu = buffer(U::COPY_DST | U::MAP_READ);
    let recipe =
        serde_json::from_str(&std::fs::read_to_string(std::env::var("RECIPE").unwrap()).unwrap())
            .unwrap();
    for (w, h) in [(6000, 4000), (2400, 1600)] {
        let view = input(&context, w, h, 17);
        let processor = GpuProcessor::new(context.clone(), w, h).unwrap();
        let mut adj = raw_look_adjustments(&recipe, (3, 2.0));
        adj.global.noise_level = 0.015;
        adj.global.detail_scale = w as f32 / 6000.;
        prepare_preview_pipeline(&processor, preview_features(&adj));
        for step in 0..12 {
            SLOT.store(0, std::sync::atomic::Ordering::Relaxed);
            let _ = readback_pixels(
                &processor,
                &view,
                (w, h),
                *adj,
                &[],
                RenderOutputPrecision::EightBit,
                ReadbackShader::Preview,
            );
            let n = SLOT.load(std::sync::atomic::Ordering::Relaxed);
            assert!(n > 0);
            let mut cmd = device.create_command_encoder(&Default::default());
            cmd.resolve_query_set(q, 0..n, &dst, 0);
            cmd.copy_buffer_to_buffer(&dst, 0, &cpu, 0, n as u64 * 8);
            queue.submit([cmd.finish()]);
            let slice = cpu.slice(..n as u64 * 8);
            slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let times: Vec<f64> =
                bytemuck::cast_slice::<_, u64>(&slice.get_mapped_range().unwrap())
                    .chunks_exact(2)
                    .map(|a| (a[1] - a[0]) as f64 * queue.get_timestamp_period() as f64 * 1e-6)
                    .collect();
            eprintln!(
                "STUDY {w} {step} {:.4} {:?}",
                times.iter().sum::<f64>(),
                times
            );
            cpu.unmap();
        }
    }
}
