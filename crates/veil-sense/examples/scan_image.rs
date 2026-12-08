//! OCR a PNG and run the detectors on it, the same way live sensing does.
//! For tuning detection against **fake** test images (the practice sheet,
//! synthetic fixtures). Prints categories, rects and timings; `--show-text`
//! also prints the recognized lines, so never point it at real screenshots.
//!
//! ```text
//! cargo run --release -p veil-sense --example scan_image -- sheet.png
//!     [--show-text [--boxes]] [--scale=N] [--no-refine] [--crops]
//! ```
//!
//! `--scale=N` forces the first-pass upscale factor; `--no-refine` skips the
//! second look at damaged or dropped text (to compare before and after);
//! `--crops` lists the areas that second look read; `--boxes` adds each
//! word's rect under its line.

fn main() {
    #[cfg(windows)]
    scan::main();
    #[cfg(not(windows))]
    eprintln!("needs Windows");
}

#[cfg(windows)]
mod scan {
    use veil_core::Rect;
    use veil_core::config::Config;
    use veil_core::detect::{DetectorSet, TextContext, TextOrigin};
    use veil_core::frame::CpuImage;
    use veil_sense::synthetic::{OneShot, ocr_image_with};

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let Some(path) = args.iter().find(|a| !a.starts_with("--")) else {
            eprintln!(
                "usage: scan_image <file.png> [--show-text [--boxes]] [--scale=N] [--no-refine] [--crops]"
            );
            std::process::exit(2);
        };
        let show_text = args.iter().any(|a| a == "--show-text");
        let opts = OneShot {
            scale: args.iter().find_map(|a| {
                a.strip_prefix("--scale=")
                    .and_then(|s| s.parse::<f32>().ok())
            }),
            refine: !args.iter().any(|a| a == "--no-refine"),
        };
        let image = load_png(path);
        let started = std::time::Instant::now();
        let (layout, stats) = ocr_image_with(&image, (0, 0), opts).expect("OCR");
        let ocr_ms = started.elapsed().as_millis();
        let detectors = DetectorSet::new(&Config::default());
        let ctx = TextContext {
            origin: TextOrigin::Ocr,
            app: None,
            code_like: false,
        };
        let detect_started = std::time::Instant::now();
        let found = detectors.scan_layout(&layout, &ctx);
        let detect_ms = detect_started.elapsed().as_secs_f32() * 1000.0;
        // Again, with the detectors' patterns already built (as in a live
        // session after the first round).
        let warm_started = std::time::Instant::now();
        detectors.scan_layout(&layout, &ctx);
        let warm_ms = warm_started.elapsed().as_secs_f32() * 1000.0;
        println!(
            "{}x{}: {} lines, OCR {ocr_ms} ms (first pass {} ms at {}x, refine {} ms, {} crops, {:.2} Mpx read), detect {detect_ms:.1} ms ({warm_ms:.1} ms warm), {} detections",
            image.width,
            image.height,
            layout.lines.len(),
            stats.first_pass_ms,
            stats.first_pass_scale,
            stats.refine_ms,
            stats.crops,
            stats.engine_mpx,
            found.len()
        );
        if args.iter().any(|a| a == "--crops") {
            for (core, src, scale, priority, binary) in &stats.crop_areas {
                let how = if *binary { ", black and white" } else { "" };
                println!("  crop p{priority} {core:?} read {src:?} at {scale}x{how}");
            }
        }
        let mut rects: Vec<Rect> = Vec::new();
        for d in &found {
            println!(
                "  {:?} {:.2} {} {:?}",
                d.category, d.confidence, d.detector, d.rects
            );
            rects.extend(d.rects.iter().copied());
        }
        if show_text {
            println!("lines ([word] = covered):");
            for line in &layout.lines {
                let text: Vec<String> = line
                    .words
                    .iter()
                    .map(|w| {
                        if rects.iter().any(|r| r.intersects(&w.rect)) {
                            format!("[{}]", w.text)
                        } else {
                            w.text.clone()
                        }
                    })
                    .collect();
                let y = line.words.first().map_or(0, |w| w.rect.y);
                println!("  y={y:>5}  {}", text.join(" "));
                if args.iter().any(|a| a == "--boxes") {
                    let boxes: Vec<String> = line
                        .words
                        .iter()
                        .map(|w| format!("{},{} {}x{}", w.rect.x, w.rect.y, w.rect.w, w.rect.h))
                        .collect();
                    println!("           {}", boxes.join(" | "));
                }
            }
        }
    }

    fn load_png(path: &str) -> CpuImage {
        let file = std::fs::File::open(path).expect("open png");
        let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().expect("png header");
        let mut buf = vec![0; reader.output_buffer_size().expect("png size")];
        let info = reader.next_frame(&mut buf).expect("png frame");
        let (w, h) = (info.width, info.height);
        let channels = info.color_type.samples();
        let mut img = CpuImage::new(w, h);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let s = &buf[y * info.line_size + x * channels..];
                let (r, g, b) = match channels {
                    1 | 2 => (s[0], s[0], s[0]),
                    _ => (s[0], s[1], s[2]),
                };
                let d = y * img.stride as usize + x * 4;
                img.data[d..d + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        img
    }
}
