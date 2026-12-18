//! The widest Blur adjustment layers at 4K, full quality and as drawn while a setting is dragged.
//! `cargo run --release -p photocraft-gpu --example bench_blur`
use std::time::Instant;

use photocraft_color::{ColorMode, SampleType};
use photocraft_doc::adjust::{Adjustment, Blur, BlurKind};
use photocraft_doc::{Document, Layer, LayerContent, LayerMask};
use photocraft_geom::{Rect, Size};
use photocraft_gpu::Compositor;
use photocraft_raster::Surface;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let adapter = pollster::block_on(
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env())
            .request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() }),
    )?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let format = Compositor::preferred_acc_format(&adapter);
    println!("{} ({:?})", adapter.get_info().name, adapter.get_info().backend);
    let mut doc = Document::new("blur", Size::new(3840, 2160), ColorMode::Rgb, SampleType::U8);
    let mut surface = Surface::new(doc.pixel_format());
    surface.fill_rect(doc.bounds(), &[0.6, 0.2, 0.4, 1.0]);
    for x in (0..3840).step_by(40) {
        surface.fill_rect(Rect::new(x, 0, x + 17, 2160), &[0.1, 0.7, 0.9, 1.0]);
    }
    doc.layers.push(Layer::new("art", LayerContent::Raster(surface)));
    let mut comp = Compositor::try_new_with_format(&device, format)?;
    let mut time = |doc: &Document| -> Result<(f64, u32), Box<dyn std::error::Error>> {
        let start = Instant::now();
        let stats = comp.render(&device, &queue, doc, doc.bounds(), |_, _| {})?;
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None })?;
        Ok((start.elapsed().as_secs_f64() * 1000.0, stats.flushes as u32))
    };
    time(&doc)?;
    for kind in [BlurKind::Gaussian, BlurKind::Lens, BlurKind::Surface, BlurKind::Motion, BlurKind::Spin, BlurKind::Zoom] {
        for (radius, distance) in [(10.0, 40.0), (100.0, 500.0)] {
            for amount in [false, true] {
                let mut ms = Vec::new();
                for draft in [false, false, true, true] {
                    let mut layer = Layer::new(
                        "blur",
                        LayerContent::Adjustment(Adjustment::Blur(Blur {
                            kind,
                            radius,
                            radius_y: radius,
                            distance,
                            second_mask_amount: amount,
                            draft,
                            ..Blur::default()
                        })),
                    );
                    if amount {
                        let mut mask = LayerMask::reveal_all();
                        mask.surface.fill_rect(Rect::new(0, 0, 1920, 2160), &[0.5]);
                        layer.second_mask = Some(mask);
                    }
                    doc.layers.truncate(1);
                    doc.layers.push(layer);
                    ms.push(time(&doc)?);
                }
                println!(
                    "{kind:?} radius {radius} distance {distance} strength mask {amount}: full {:.0} ms ({} submits), dragging {:.0} ms",
                    ms[1].0,
                    ms[1].1 + 1,
                    ms[3].0
                );
            }
        }
    }
    Ok(())
}
