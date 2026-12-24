#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Fang web browser.
//!
//! `fang [address]` opens a window, `fang --screenshot file.png address` saves an image.
//! `--profile-dir folder` in front of them keeps bookmarks, history and settings there.

mod app;
mod backdrop;
mod find;
mod instance;
mod loader;
mod memory;
mod page;
mod pictures;
mod place;
mod profile;
mod strings;
mod tabs;
#[cfg(test)]
mod test;
mod window;

use fang_css::Viewport;
use fang_net::{Url, parse_address};
use fang_paint::{Canvas, paint};
use fang_text::Fonts;
use instance::{Claim, claim};
use loader::{Loader, Start};
use page::Reload;
use profile::{Profile, Trouble};
use std::error::Error;
use std::fs::File;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: fang [--profile-dir <folder>] [address]
       fang [--profile-dir <folder>] --screenshot <file.png> <address>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (dir, args) = match args[..] {
        ["--profile-dir", dir, ref rest @ ..] => (Some(dir.into()), rest),
        ref rest => (fang_store::profile_dir("Default"), rest),
    };
    let result = match args {
        ["--screenshot", file, address] => parse_address(address)
            .map_err(Into::into)
            .and_then(|url| screenshot(dir, &url, file)),
        rest => open(dir, rest),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn open(dir: Option<PathBuf>, args: &[&str]) -> Result<(), Box<dyn Error>> {
    let address = match args {
        [] => "",
        [address] if !address.starts_with('-') => address,
        _ => return Err(USAGE.into()),
    };
    let url = match address {
        "" => None,
        address => Some(instance::web_address(address).ok_or("not a web address")?),
    };
    let events = window::Events::new()?;
    let Some(dir) = dir else {
        let trouble = Trouble::Unavailable("%LOCALAPPDATA%".into());
        return events.run(Profile::temporary(trouble)?, url);
    };
    // The lock is held until the window is closed and everything is saved.
    match claim(&dir, address) {
        Ok(Claim::HandedOver) => Ok(()),
        Ok(Claim::Ours(lock)) => {
            let send = events.sender();
            // Without the pipe only a second start does not find this window.
            let _ = lock.listen(move |url| send(app::Event::Open(url)));
            let mut profile = Profile::open(&dir)?;
            // A profile that did not open is left alone completely.
            if matches!(profile.trouble, None | Some(Trouble::MovedAside)) {
                let cookies = std::mem::take(&mut profile.cookies);
                Start {
                    folder: Some(dir),
                    cookies,
                }
                .set();
            }
            if profile.last.crashed && profile.settings.clear_on_exit {
                // The database is already cleared, but not the files.
                Loader::shared().forget(fang_store::Time::MIN);
            }
            events.run(profile, url)
        }
        Ok(Claim::Busy) => events.run(Profile::temporary(Trouble::InUse)?, url),
        Err(error) => {
            let trouble = Trouble::Unavailable(error.to_string());
            events.run(Profile::temporary(trouble)?, url)
        }
    }
}

fn screenshot(dir: Option<PathBuf>, url: &Url, file: &str) -> Result<(), Box<dyn Error>> {
    // Only the filter rules are used, not the cookies.
    Start {
        folder: dir,
        ..Start::default()
    }
    .set();
    let (width, height) = (1000, 700);
    let fonts = Fonts::new();
    let viewport = Viewport {
        width: width as f32,
        height: height as f32,
    };
    let mut loaded = page::load(url, None, Reload::Nothing, &mut |_| {});
    let mut page = loaded.layout(&fonts, viewport);
    // New pictures can move others into view, so look twice.
    for _ in 0..2 {
        let wanted = loaded.pictures.wanted(&page, 0.0, viewport.height);
        let mut files = Vec::new();
        let (loader, cancel) = (Loader::shared(), loaded.cancel());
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
