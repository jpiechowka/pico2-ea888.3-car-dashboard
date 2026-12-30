//! Real encoder/decoder round trips and failure paths without hardware or pre-generated fixtures.
use core::slice;
use std::fs;
use std::path::Path;

use dashboard_config::startup::StartupTheme;
use dashboard_config_tools::sha256_hex;
use gif::{ColorOutput, DecodeOptions, Repeat};
use serde_json::Value;
use tempfile::tempdir;

use super::{Batch, Image, ROOT, animation, check_stem, probe, run, startup};
use crate::checks::{Checked as _, check, check_eq};

/// Return a solid 12 by 8 RGB frame containing only `colour`.
fn solid(colour: [u8; 3]) -> Image {
    Image {
        width: 12,
        height: 8,
        pixels: vec![colour; 96],
    }
}

/// Refuse the 257th distinct colour, including when it occurs only in a later frame.
///
/// # Errors
/// Return the failed palette comparison or any encoder error for exactly 256 colours.
#[test]
fn lossless_palette_overflow() -> Result<(), String> {
    let gradient = Image {
        width: 257,
        height: 1,
        pixels: (0_u8..=255).map(|red| [red, 0, 0]).chain([[0, 1, 0]]).collect(),
    };
    check!(
        matches!(animation::encode(&[gradient]), Err(error) if error.contains("257 colours")),
        "lossy conversion must fail"
    );
    let full = Image {
        width: 256,
        height: 1,
        pixels: (0_u8..=255).map(|red| [red, 0, 0]).collect(),
    };
    let mut extra = full.clone();
    *extra.pixels.last_mut().checked()? = [0, 0, 1];
    check!(
        !animation::encode(slice::from_ref(&full))?.is_empty(),
        "256 colours fit"
    );
    check!(matches!(animation::encode(&[full, extra]), Err(error) if error.contains("257 colours")));
    Ok(())
}

/// Refuse empty and inconsistent RGB frame sets before writing output.
///
/// # Errors
/// Return a comparison error if geometry, row size or empty input escapes the checks.
#[test]
fn malformed_frame_sets() -> Result<(), String> {
    let mut invalid = solid([0, 0, 0]);
    invalid.width = 3;
    check!(animation::encode(&[]).is_err(), "empty timeline");
    check!(animation::encode(slice::from_ref(&invalid)).is_err(), "bad RGB length");
    invalid.pixels.truncate(24);
    check!(
        animation::encode(&[solid([255, 0, 0]), invalid]).is_err(),
        "wrong frame size"
    );
    Ok(())
}

/// Check the exact native P6 header and RGB byte count, including whitespace as a pixel component.
///
/// # Errors
/// Return a fixture error or an unexpected acceptance of grayscale, RGBA, truncated or malformed input.
#[test]
fn p6_requires_exact_rgb_and_dimensions() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let path = folder.path().join("input.ppm");
    for data in [
        b"P5\n1 1\n255\nX".as_slice(),
        b"P6\n1 1\n255\nRGBA",
        b"P6\n1 1\n255\nRG",
        b"P6\n2 1\n255\nRGB",
        b"P6\n1 1\n256\nRGB",
        b"P3\n1 1\n255\nRGB",
    ] {
        fs::write(&path, data).checked()?;
        check!(Image::read(&path, 1, 1).is_err(), "reject malformed P6");
    }
    fs::write(&path, b"P6\n1 1\n255\n\n #").checked()?;
    check_eq!(Image::read(&path, 1, 1)?.pixels, vec![[10_u8, 32, 35]]);
    check!(Image::read(folder.path(), 1, 1).is_err(), "directory is not a frame");
    check!(Image::read(&path, 0, 1).is_err(), "zero width");
    Ok(())
}

/// Check the GIF loop, merged 1-second holds and exact decoded RGBA values independently.
///
/// # Errors
/// Return codec, timing, pixel or corruption-detection failures.
#[test]
fn gif_merges_identical_intervals_without_losing_time() -> Result<(), String> {
    let mut samples = vec![solid([255, 0, 0]); 20];
    samples.extend(vec![solid([0, 0, 255]); 20]);
    let gif = animation::encode(&samples)?;
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    let mut decoded = options.read_info(gif.as_slice()).checked()?;
    check_eq!((decoded.width(), decoded.height()), (12_u16, 8_u16));
    check_eq!(decoded.repeat(), Repeat::Infinite);
    for pixel in [[255_u8, 0, 0, 255], [0, 0, 255, 255]] {
        let frame = decoded.read_next_frame().checked()?.checked()?;
        check_eq!(frame.delay, 100_u16);
        check!(frame.buffer.as_ref() == pixel.repeat(96), "coalesced pixels");
    }
    check!(decoded.read_next_frame().checked()?.is_none(), "exactly two frames");
    check!(
        animation::verify(&gif, samples.get(..39).checked()?).is_err(),
        "excess time"
    );
    samples.push(solid([0, 0, 255]));
    check!(animation::verify(&gif, &samples).is_err(), "missing time");
    samples.truncate(40);
    samples.get_mut(19).checked()?.pixels.fill([1, 2, 3]);
    check!(animation::verify(&gif, &samples).is_err(), "compare every held sample");
    Ok(())
}

/// A separate data sub-block can finish the end code after the pixel buffer fills.
/// The real portrait hot-rod export triggers this boundary with the pinned GIF decoder.
///
/// # Errors
/// Return unexpected rejection of a complete split end code or acceptance of a broken stream.
#[test]
fn gif_end_code_in_a_separate_sub_block() -> Result<(), String> {
    let mut header = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
    header.extend_from_slice(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
    header.extend_from_slice(b"\x21\xf9\x04\x08\x05\0\0\0");
    header.extend_from_slice(b"\x2c\0\0\0\0\x01\0\x01\0\0");
    let reference = [Image {
        width: 1,
        height: 1,
        pixels: vec![[0, 0, 0]],
    }];
    // Three-bit codes 4 (clear), 0 (black), 5 (end), packed least-significant bit first.
    let split = [header.as_slice(), b"\x02\x01\x44\x01\x01\0;"].concat();
    animation::verify(&split, &reference)?;
    let missing = [header.as_slice(), b"\x02\x01\x44\0;"].concat();
    check!(animation::verify(&missing, &reference).is_err(), "missing end code");
    let excess = [header.as_slice(), b"\x02\x02\x04\x0a\0;"].concat();
    check!(animation::verify(&excess, &reference).is_err(), "surplus pixel");
    Ok(())
}

/// Return an exact P6 fixture for a display with `width` by `height` pixels filled with `colour`.
fn ppm(
    width: u16,
    height: u16,
    colour: [u8; 3],
) -> Vec<u8> {
    let mut bytes = format!("P6\n{width} {height}\n255\n").into_bytes();
    for _row in 0..height {
        bytes.extend_from_slice(&colour.repeat(usize::from(width)));
    }
    bytes
}

/// Decode a real PNG from `path`, verifying `width`, `height` and every pixel against `colour`.
///
/// # Errors
/// Return any I/O, codec, geometry or comparison error.
fn check_png(
    path: &Path,
    width: u16,
    height: u16,
    colour: [u8; 3],
) -> Result<(), String> {
    let bytes = fs::read(path).checked()?;
    let mut decoder = png::Decoder::new(bytes.as_slice()).read_info().checked()?;
    let mut rgb = vec![0; decoder.output_buffer_size().checked()?];
    let frame = decoder.next_frame(&mut rgb).checked()?;
    check_eq!((frame.width, frame.height), (u32::from(width), u32::from(height)));
    check_eq!(frame.color_type, png::ColorType::Rgb);
    let (pixels, tail) = rgb.as_chunks::<3>();
    check!(
        tail.is_empty() && pixels.iter().all(|&pixel| pixel == colour),
        "wrong PNG pixels"
    );
    Ok(())
}

/// Generate all forty samples and the still in both shapes for each documentation theme in `source`.
///
/// # Errors
/// Return fixture creation failures. Each sample is a regular file, as in the actual host export.
fn startup_fixtures(source: &Path) -> Result<(), String> {
    let frames = source.join("animation");
    fs::create_dir_all(&frames).checked()?;
    for (shape, width, height) in [("Landscape", 320_u16, 240_u16), ("Portrait", 240, 320)] {
        let content = ppm(width, height, [32, 64, 128]);
        for theme in startup::THEMES {
            fs::write(source.join(format!("{theme}-{shape}-1200.ppm")), &content).checked()?;
            for time in (0_u16..2000).step_by(50) {
                fs::write(frames.join(format!("{theme}-{shape}-{time:04}.ppm")), &content).checked()?;
            }
        }
    }
    Ok(())
}

/// Reopen one recorded pair in `output` for `theme`, checking `capture` hashes and dimensions for `portrait`.
///
/// # Errors
/// Return incorrect metadata, bad hashes, pixel differences or codec failures.
fn check_pair(
    output: &Path,
    theme: &str,
    capture: &Value,
    portrait: bool,
) -> Result<(), String> {
    let (shape, width, height, suffix) = if portrait {
        ("Portrait", 240_u16, 320_u16, "-portrait")
    } else {
        ("Landscape", 320_u16, 240_u16, "")
    };
    check_eq!(capture.get("theme").and_then(Value::as_str), Some(theme));
    check_eq!(capture.get("geometry").and_then(Value::as_str), Some(shape));
    let png = output.join(format!("{theme}{suffix}.png"));
    let gif = fs::read(output.join(format!("{theme}{suffix}.gif"))).checked()?;
    check_eq!(
        capture.get("png_sha256").checked()?,
        &sha256_hex(&fs::read(&png).checked()?)
    );
    check_eq!(capture.get("gif_sha256").checked()?, &sha256_hex(&gif));
    check_png(&png, width, height, [32, 64, 128])?;
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    let mut decoder = options.read_info(gif.as_slice()).checked()?;
    check_eq!((decoder.width(), decoder.height()), (width, height));
    check_eq!(decoder.repeat(), Repeat::Infinite);
    let frame = decoder.read_next_frame().checked()?.checked()?;
    check_eq!(frame.delay, 200_u16);
    check!(
        frame.buffer.as_ref() == [32_u8, 64, 128, 255].repeat(76_800),
        "GIF pixels"
    );
    check!(decoder.read_next_frame().checked()?.is_none(), "single merged hold");
    Ok(())
}

/// Verify all native startup assets, their normalized source hashes and complete capture manifest.
///
/// # Errors
/// Return fixture, conversion, codec or evidence mismatches.
#[test]
fn complete_startup_export() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let source = folder.path().join("source");
    let output = folder.path().join("published");
    startup_fixtures(&source)?;
    run(&["startup".into(), source.into(), output.as_os_str().to_owned()])?;
    let manifest: Value = serde_json::from_slice(&fs::read(output.join("capture.json")).checked()?).checked()?;
    check_eq!(manifest.get("sample_ms").checked()?, &50_u16);
    check_eq!(manifest.get("cycle_ms").checked()?, &2000_u16);
    check_eq!(manifest.get("still_ms").checked()?, &1200_u16);
    check_eq!(manifest.get("lossless_rgb_verified").checked()?, &true);
    check_eq!(manifest.get("source_hash_line_endings").checked()?, &"LF");
    let hashes = manifest.get("source_sha256").and_then(Value::as_object).checked()?;
    check_eq!(hashes.len(), 4_usize);
    for name in [
        "crates/dashboard-core/src/boot_sequence/scene/art.rs",
        "crates/dashboard-core/src/boot_sequence/scene.rs",
        "crates/dashboard-config/src/startup.rs",
        "host/examples/startup_gallery.rs",
    ] {
        let text = fs::read_to_string(Path::new(ROOT).join(name)).checked()?;
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        check_eq!(hashes.get(name).checked()?, &sha256_hex(normalized.as_bytes()));
    }
    let captures = manifest.get("captures").and_then(Value::as_array).checked()?;
    let mut names = StartupTheme::ALL.map(StartupTheme::gallery_name);
    names.sort_unstable();
    check_eq!(names, startup::THEMES.map(Some));
    check_eq!(captures.len(), 10_usize);
    let mut records = captures.iter();
    for theme in startup::THEMES {
        check_pair(&output, theme, records.next().checked()?, false)?;
        check_pair(&output, theme, records.next().checked()?, true)?;
    }
    check!(records.next().is_none(), "no unverified captures");
    Ok(())
}

/// Exercise the published probe subset, including both identity aliases and a direct scene.
///
/// # Errors
/// Return a fixture or conversion failure, incorrect alias, surplus output or unexpected mutation.
#[test]
fn probe_aliases_and_selection() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let source = folder.path().join("source");
    let published = folder.path().join("published");
    fs::create_dir_all(&source).checked()?;
    fs::create_dir_all(&published).checked()?;
    let cases = [
        ("ngm-identity-success", "ngm-success-live-05", [0_u8, 255, 0]),
        ("ngm-identity-failure", "ngm-refused-live-01", [255, 0, 0]),
        ("scan", "scan", [0, 0, 255]),
    ];
    for (name, fixture, colour) in cases {
        fs::write(published.join(format!("{name}-synthetic.png")), b"old").checked()?;
        fs::write(source.join(format!("{fixture}-synthetic.ppm")), ppm(320, 240, colour)).checked()?;
    }
    fs::write(published.join("other.png"), b"keep").checked()?;
    fs::write(source.join("private-synthetic.ppm"), b"unused").checked()?;
    let mut batch = Batch {
        staging: tempdir().checked()?,
        files: Vec::new(),
    };
    probe(&source, &published, &mut batch)?;
    check_eq!(batch.files.len(), 3_usize);
    batch.publish(&published)?;
    for (name, _fixture, colour) in cases {
        check_png(&published.join(format!("{name}-synthetic.png")), 320, 240, colour)?;
    }
    check_eq!(fs::read(published.join("other.png")).checked()?, b"keep");
    check!(!published.join("private-synthetic.png").try_exists().checked()?);
    Ok(())
}

/// Reject incomplete collections and unsafe names without replacing existing output.
///
/// # Errors
/// Return a fixture, admission or preservation failure.
#[test]
fn missing_coverage_or_bad_destination_preserves_prior_results() -> Result<(), String> {
    for stem in ["", "a.b", "..", "aux", "com1", "extra/dir", "a\\b", "one\ntwo"] {
        check!(check_stem(stem).is_err());
    }
    check!(run(&[]).is_err());
    let folder = tempdir().checked()?;
    let source = folder.path().join("source");
    let published = folder.path().join("published");
    fs::create_dir_all(&source).checked()?;
    fs::create_dir_all(&published).checked()?;
    let sentinel = published.join("capture.json");
    fs::write(&sentinel, b"prior").checked()?;
    for shape in ["Landscape", "Portrait"] {
        fs::write(source.join(format!("aezakmi-{shape}-1200.ppm")), b"unused").checked()?;
    }
    let request = [
        "startup".into(),
        source.as_os_str().to_owned(),
        published.as_os_str().to_owned(),
    ];
    let incomplete = run(&request);
    check!(matches!(incomplete, Err(error) if error.contains("all 5 Landscape")));
    check_eq!(fs::read(&sentinel).checked()?, b"prior");
    // A folder of the expected size still fails if a stale capture displaces an active name.
    for stem in ["boost-bro", "sanic", "turbo", "obsolete"] {
        fs::write(source.join(format!("{stem}-Landscape-1200.ppm")), b"unused").checked()?;
    }
    check!(matches!(run(&request), Err(error) if error.contains("all 5 Landscape")));
    check_eq!(fs::read(&sentinel).checked()?, b"prior");
    let mut batch = Batch {
        staging: tempdir().checked()?,
        files: Vec::new(),
    };
    batch.stage("capture.json".into(), b"candidate")?;
    batch.stage("collision.png".into(), b"image")?;
    fs::create_dir_all(published.join("collision.png")).checked()?;
    check!(batch.publish(&published).is_err());
    check_eq!(fs::read(&sentinel).checked()?, b"prior");
    Ok(())
}

/// Stage a complete fixture set and require exact output pairs. A duplicate stem blocks the whole batch.
///
/// # Errors
/// Return fixture, coverage rejection, publication or pixel verification failures.
#[test]
fn widget_pairs_publish_together() -> Result<(), String> {
    use dashboard_config::{
        Channel,
        MAX_FILE_BYTES,
        Placement,
        Span,
        default_config,
        default_widget,
        encode,
        validate,
    };

    let folder = tempdir().checked()?;
    let source = folder.path().join("frames");
    let output = folder.path().join("output");
    let full = source.join("full");
    let configs = source.join("configs");
    fs::create_dir_all(&configs).checked()?;
    fs::create_dir_all(&full).checked()?;
    let mut raw = default_config();
    raw.widgets.clear();
    let placement = Placement {
        column: 0,
        row: 0,
        span: Span::TwoByOne,
    };
    raw.widgets
        .push(default_widget(Channel::Boost, 1, 1, placement))
        .checked()?;
    let accepted = validate(raw).checked()?;
    let mut bytes = vec![0; MAX_FILE_BYTES];
    let encoded = encode(&accepted, &mut bytes).checked()?;
    let mut lines = vec!["stem\tchannel\tstyle\tspan\tx\ty\twidth\theight\tcanonical_value".to_owned()];
    let colour = [4, 80, 155];
    let frame = ppm(320, 240, colour);
    let crop = ppm(160, 107, colour);
    for (id, prefix) in (0..48_u8).zip(["widget", "gauge", "ignition"].into_iter().cycle()) {
        let stem = format!("{prefix}-{id}");
        fs::write(configs.join(format!("{stem}.eav")), encoded).checked()?;
        fs::write(full.join(format!("{stem}.ppm")), &frame).checked()?;
        fs::write(source.join(format!("{stem}.ppm")), &crop).checked()?;
        lines.push(format!("{stem}\tBoost\tValue\tTwoByOne\t0\t26\t160\t107\t1"));
    }
    let table = source.join("coverage.tsv");
    let args = [
        "widgets".into(),
        source.as_os_str().to_owned(),
        output.as_os_str().to_owned(),
    ];
    let valid = lines.join("\n");
    fs::write(&table, valid.replacen("gauge-1\t", "widget-0\t", 1)).checked()?;
    check!(run(&args).is_err_and(|error| error.contains("duplicate")));
    check!(fs::read_dir(&output).checked()?.next().is_none());
    fs::write(&table, valid).checked()?;
    run(&args)?;
    for (group, stem) in [
        ("widgets", "widget-0"),
        ("widgets", "gauge-1"),
        ("ignition", "ignition-47"),
    ] {
        check_png(&output.join(group).join(format!("{stem}.png")), 160, 107, colour)?;
        check_png(
            &output.join(group).join("full").join(format!("{stem}.png")),
            320,
            240,
            colour,
        )?;
    }
    Ok(())
}
