use super::*;
use crate::scene::Camera;
use sf_gds::decode;
use std::time::Instant;

#[test]
fn panning_clips_overview_without_gaps_or_double_compositing() {
    use egui::pos2;
    let viewport = Rect::from_min_max(pos2(2., 3.), pos2(22., 17.));
    for fine in [
        viewport,
        Rect::from_min_max(pos2(4., 6.), pos2(11., 12.)),
        Rect::from_min_max(pos2(-1., 6.), pos2(19., 24.)),
        Rect::from_min_max(pos2(20., -9.), pos2(34., 16.)),
    ] {
        let detail = viewport.intersect(fine);
        let strips = uncovered(viewport, detail).collect::<Vec<_>>();
        for x in 2..22 {
            for y in 3..17 {
                let pixel = pos2(x as f32 + 0.5, y as f32 + 0.5);
                let count = strips.iter().filter(|r| r.contains(pixel)).count();
                assert_eq!(count + usize::from(detail.contains(pixel)), 1);
            }
        }
    }
}

#[test]
fn overview_follows_visibility_and_renders_both_extremes() {
    let doc = Arc::new(decode(crate::DEMO).unwrap());
    let id = doc
        .summaries()
        .iter()
        .find(|(_, v)| v.top)
        .unwrap()
        .0
        .clone();
    let app = crate::App::demo();
    let idx = Index::build(doc);
    let mut key = Key {
        cell: id.clone(),
        styles: app.layers,
    };
    let view = idx.trees[&id].bounds.unwrap();
    let render = |key: &Key| {
        raster::render(&idx, key, view, [300, 200], &AtomicBool::new(false))
            .unwrap()
            .0
            .into_color()
    };
    let image = render(&key);
    for (start, end) in [(0, 30), (270, 300)] {
        assert!(
            image
                .pixels
                .chunks_exact(300)
                .any(|row| row[start..end].iter().any(|p| p.a() > 0))
        );
    }
    for style in key.styles.values_mut() {
        style.visible = false;
    }
    assert!(render(&key).pixels.iter().all(|c| c.a() == 0));
}

#[test]
fn transformed_region_inverts_mirrors_and_rotation() {
    let tr = sf_core::Transform {
        reflected: true,
        angle: Some(sf_core::BinaryReal {
            significand: 90,
            exponent: 0,
        }),
        magnification: None,
    };
    let map = IDENTITY.child(tr, [10., -12.]);
    let region = Bounds {
        lo: [2., 5.],
        hi: [7., 20.],
    };
    let restored = region.mapped(map).mapped(map.inverse());
    for axis in 0..2 {
        assert!((restored.lo[axis] - region.lo[axis]).abs() < 1e-10);
        assert!((restored.hi[axis] - region.hi[axis]).abs() < 1e-10);
    }
}

#[test]
fn editor_snapshot_survives_replacement() {
    use sf_core::Point;
    let mut editor = sf_gds::Editor::blank();
    let id = CellId("TOP".into());
    let frozen = editor.snapshot();
    editor
        .apply(
            &id,
            sf_gds::Edit::Box {
                layer: 1,
                datatype: 0,
                rect: sf_core::Rect {
                    min: Point { x: 0, y: 0 },
                    max: Point { x: 1, y: 3 },
                },
            },
        )
        .unwrap();
    assert_eq!(frozen.summaries()[&id].occurrences, 0);
    assert_eq!(editor.document().summaries()[&id].occurrences, 1);
    let frozen = editor.snapshot();
    assert!(editor.into_document() == *frozen);
}

/// Optional local benchmark. Only aggregate timing/counters go to stdout.
/// Measures the CPU render pipeline through egui tessellation, excluding GPU/vsync.
#[test]
#[ignore = "supply a local layout in SF_BENCH_LAYOUT"]
fn benchmark_layout() {
    let path = std::env::var_os("SF_BENCH_LAYOUT").expect("supply input file");
    let start = Instant::now();
    let doc = decode(&std::fs::read(&path).unwrap()).unwrap();
    let decode_s = start.elapsed().as_secs_f64();
    let mut app = crate::App::from_doc(doc, "benchmark.gds".into());
    let load_s = start.elapsed().as_secs_f64();
    let ctx = egui::Context::default();
    let viewport = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1160., 810.));
    let doc = app.editor.document();
    let id = &app.cell;
    let mut camera = Camera::default();
    camera.fit(doc.summaries()[id].bbox, viewport.size());
    let base = camera;
    let mut rendered = 0;
    let frame = |cache: &mut Cache, cam: Camera, clicked: bool| {
        let input = egui::RawInput {
            screen_rect: Some(viewport),
            ..Default::default()
        };
        let now = Instant::now();
        let mut hit = None;
        let mut count = 0;
        let result = ctx.run(input, |ctx| {
            let mut scene = Scene {
                doc,
                styles: &app.layers,
                camera: cam,
                painter: ctx.debug_painter(),
                viewport,
                selected: None,
                cursor: Some(viewport.center()),
                hit: None,
                count: 0,
                remaining: 120_000,
                limited: false,
            };
            assert!(cache.draw(&mut scene, id, clicked));
            assert!(!scene.limited);
            hit = scene.hit;
            count = scene.count;
        });
        std::hint::black_box(ctx.tessellate(result.shapes, result.pixels_per_point));
        (now.elapsed().as_secs_f64() * 1000., count, hit)
    };
    let cache = &mut app.large;
    while cache.global.is_none() {
        frame(cache, camera, false);
        assert!(start.elapsed().as_secs() < 120, "renderer timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "decode_s={decode_s:.3} load_s={load_s:.3} overview_s={:.3}",
        start.elapsed().as_secs_f64()
    );
    for scale in [1., 4., 16., 64., 128., 512., 1024.] {
        camera = base;
        camera.zoom *= scale;
        let wait = Instant::now();
        loop {
            frame(cache, camera, false);
            if !cache.status().unwrap().contains("refining") {
                break;
            }
            assert!(wait.elapsed().as_secs() < 120, "refinement timed out");
            std::thread::sleep(Duration::from_millis(4));
        }
        let wait_ms = wait.elapsed().as_secs_f64() * 1000.;
        let mut times = vec![];
        let mut visible = 0;
        for _ in 0..40 {
            let (dt, n, _) = frame(cache, camera, false);
            visible = visible.max(n);
            times.push(dt);
            rendered += 1;
            camera.pan(egui::vec2(1., 0.5));
        }
        times.sort_by(f64::total_cmp);
        println!(
            "scale={scale} status={:?} settle_ms={wait_ms:.1} CPU_median_ms={:.2} CPU_p95_ms={:.2} vector_items={visible}",
            cache.status(),
            times[20],
            times[37]
        );
    }
    let rect = doc.layout().cells[id]
        .shapes
        .first()
        .expect("pick benchmark needs a top-level rectangle")
        .rect;
    camera.center = [
        (rect.min.x + rect.max.x) as f64 * 0.5,
        (rect.min.y + rect.max.y) as f64 * 0.5,
    ];
    camera.zoom = 2.;
    let (_, _, hit) = frame(cache, camera, true);
    assert!(hit.is_some(), "unable to pick a rectangle");
    println!("pan_frames={rendered} exact_pick=true");
}
