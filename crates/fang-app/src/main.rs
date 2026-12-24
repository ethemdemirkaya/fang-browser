#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Fang web browser.
//!
//! `fang [address]` opens a window, `fang --screenshot file.png address` saves an image.

mod loader;
mod page;
mod pictures;
mod strings;
mod tabs;
mod window;

use fang_css::Viewport;
use fang_net::{Url, parse_address};
use fang_paint::{Canvas, paint};
use fang_text::Fonts;
use std::error::Error;
use std::fs::File;
use std::process::ExitCode;

const USAGE: &str = "usage: fang [address]\n       fang --screenshot <file.png> <address>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        [] => window::run(None),
        ["--screenshot", file, address] => parse_address(address)
            .map_err(Into::into)
            .and_then(|url| screenshot(&url, file)),
        [address] if !address.starts_with('-') => open(address),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn open(address: &str) -> Result<(), Box<dyn Error>> {
    window::run(Some(parse_address(address)?))
}

fn screenshot(url: &Url, file: &str) -> Result<(), Box<dyn Error>> {
    let (width, height) = (1000, 700);
    let fonts = Fonts::new();
    let viewport = Viewport {
        width: width as f32,
        height: height as f32,
    };
    let mut loaded = page::load(url, None, page::Reload::Nothing, &mut |_| {});
    let mut page = loaded.layout(&fonts, viewport);
    // New pictures can move others into view, so look twice.
    for _ in 0..2 {
        let wanted = loaded.pictures.wanted(&page, 0.0, viewport.height);
        let mut files = Vec::new();
        let (loader, cancel) = (loader::Loader::shared(), loaded.cancel());
        pictures::download(loader, wanted, &loaded.url, cancel, loaded.files, |group| {
            files.extend(group);
        });
        loaded.pictures.add(files);
        page = loaded.layout(&fonts, viewport);
    }
    let mut pixels = vec![0; width * height];
    let mut canvas = Canvas {
        pixels: &mut pixels,
        width,
        height,
    };
    paint(&page, &fonts, &loaded.pictures, 0.0, 1.0, &mut canvas);
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8])
        .collect();
    let mut encoder = png::Encoder::new(File::create(file)?, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.write_header()?.write_image_data(&bytes)?;
    Ok(())
}
