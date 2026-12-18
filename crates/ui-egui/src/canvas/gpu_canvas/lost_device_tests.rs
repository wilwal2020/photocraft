//! A device lost between two polls (a DirectX 12 device removal, #13529) makes wgpu panic inside
//! `Queue::write_*` before its lost callback has run. The canvas must turn that into a recorded
//! panic (and, once the device reports the loss, a loss), not a panic that closes the app.

use super::*;

#[test]
fn a_panicking_queue_write_is_recorded_and_the_gpu_is_left_alone() {
    let _gpu = photocraft_testkit::gpu_lock();
    let rs = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| egui_kittest::wgpu::create_render_state(wgpu_setup(), Default::default())));
    let Ok(rs) = rs else {
        eprintln!("skipping lost-device test: no GPU adapter");
        return;
    };
    let gpu = GpuCanvas::new(&rs);
    let rgba = vec![255u8; 8 * 8 * 4];
    gpu.upload_full(1, [8, 8], &rgba);
    assert!(gpu.health.is_ok());
    // wgpu's `Device::destroy` leaves later queue writes quiet (they are accepted), so the panic of a
    // device removed by the driver is injected: a write that panics like wgpu does.
    let panicked = gpu.health.guard(Some(&rs.device), || -> () { std::panic::panic_any("Error in Queue::write_texture: Parent device is lost".to_string()) });
    assert_eq!(panicked, None);
    let wrote = gpu.upload_rect(1, [0, 0], [8, 8], &rgba);
    assert!(!wrote, "a write after the panic must not report success");
    // The device itself answers, so this is a panic and not a loss, whatever its text says.
    assert!(gpu.fault().is_some_and(|f| f.is_panic()), "{:?}", gpu.fault());
    assert!(!gpu.health.device_lost());
    // And never touched again: every upload path now skips quietly.
    gpu.upload_full(1, [8, 8], &rgba);
    assert!(!gpu.upload_rect(1, [0, 0], [8, 8], &rgba));
}

/// The guard itself: a panic inside GPU work is recorded, the work is skipped afterwards, and no
/// panic escapes. A loss the device reports later still takes over.
#[test]
fn a_panicking_gpu_frame_stops_the_gpu_until_the_device_decides() {
    let health = photocraft_gpu::DeviceHealth::new();
    let ran = health.guard(None, || -> u32 { std::panic::panic_any("Error in Queue::write_texture: Parent device is lost".to_string()) });
    assert_eq!(ran, None);
    assert!(!health.device_lost());
    assert!(health.fault().is_some_and(|f| f.is_panic()));
    assert_eq!(health.guard(None, || 1), None, "no GPU work after a panic");
    health.mark(photocraft_gpu::Fault::Error("validation".into()));
    assert!(health.fault().is_some_and(|f| f.is_panic()), "an error does not hide the panic");
    health.mark(photocraft_gpu::Fault::Lost("removed".into()));
    assert!(health.fault().is_some_and(|f| f.is_lost()), "a loss does");
    let ok = photocraft_gpu::DeviceHealth::new();
    assert_eq!(ok.guard(None, || 7), Some(7));
}
