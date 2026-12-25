#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Fang web browser.
//!
//! `fang [address]` opens a window, `fang --screenshot file.png address` saves an image
//! of its start, in another size with `width height` behind the address.
//! `fang --private [address]` opens a private window, which forgets everything at the end.
//! `--profile-dir folder` in front of them keeps bookmarks, history and settings there, and
//! `--no-sandbox` before that turns the protection off, for developers. With `FANG_CONSOLE` in the
//! environment, what scripts write for developers is printed.
//!
//! The same program also runs as a page process, see `renderer`, and as a filter process, see
//! `compile`.

mod app;
mod asks;
mod backdrop;
mod compile;
mod content;
mod decode;
mod downloads;
mod drawing;
mod filters;
mod find;
mod fonts;
mod forms;
mod instance;
mod loader;
mod memory;
mod network;
mod notice;
mod page;
mod pictures;
mod place;
mod post;
mod private;
mod profile;
mod renderer;
mod select;
mod stage;
mod storage;
mod strings;
mod tabs;
#[cfg(test)]
mod test;
mod window;
mod zone;

use fang_net::{Url, parse_address};
use fang_paint::Canvas;
use fang_sandbox::message::{Look, MAX_SIDE};
use fang_store::Store;
use fang_text::Fonts;
use instance::{Claim, Kind, claim};
use loader::{Loader, Start};
use network::{Choices, SystemProxy};
use page::{Event, Order, Problem, Reload};
use profile::{Profile, Trouble};
use std::error::Error;
use std::fs::File;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: fang [--no-sandbox] [--profile-dir <folder>] [--private] [address]
       fang [--no-sandbox] [--profile-dir <folder>] --screenshot <file.png> <address> [width height]";

/// A page that is not ready after this time is saved as it is.
const SCREENSHOT_TIME: Duration = Duration::from_secs(90);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut args: &[&str] = &args.iter().map(String::as_str).collect::<Vec<_>>();
    // Before everything else: a page process must not even look for the profile.
    let helper = page::page_process(args).or_else(|| compile::filter_process(args));
    if let Some(result) = helper {
        // There is nobody to tell why. The browser process sees that the pipe is closed.
        return result.map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS);
    }
    if let ["--no-sandbox", rest @ ..] = args {
        page::turn_sandbox_off();
        args = rest;
    }
    let (dir, args) = match args {
        ["--profile-dir", dir, rest @ ..] => (Some(dir.into()), rest),
        rest => (fang_store::profile_dir("Default"), rest),
    };
    let result = match args {
        ["--screenshot", file, address, size @ ..] => parse_address(address)
            .map_err(Into::into)
            .and_then(|url| screenshot(dir, url, file, size)),
        ["--private", rest @ ..] => open_private(dir, rest),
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

fn wanted_address(address: &str) -> Result<Option<Url>, Box<dyn Error>> {
    Ok(match address {
        "" => None,
        address => Some(instance::web_address(address).ok_or("not a web address")?),
    })
}

/// A second browser process next to the one that has the profile, see `private`.
fn open_private(dir: Option<PathBuf>, args: &[&str]) -> Result<(), Box<dyn Error>> {
    private::avoid_crash_reports();
    let address = match args {
        [] => String::new(),
        [private::HIDDEN] => private::hidden_address()?,
        [address] if !address.starts_with('-') => (*address).to_owned(),
        _ => return Err(USAGE.into()),
    };
    let url = wanted_address(&address)?;
    let events = window::Events::new()?;
    // Held until the window is closed, so that the next private start finds this one.
    let mut found = None;
    if let Some(dir) = &dir {
        // Any problem here only means that a second private window opens, apart from the first.
        match claim(dir, Kind::Private, &address) {
            Ok(Claim::HandedOver) => return Ok(()),
            Ok(Claim::Ours(lock)) => {
                let send = events.sender();
                let _ = lock.listen(move |url| send(app::Event::Open(url)));
                found = Some(lock);
            }
            Ok(Claim::Busy) | Err(_) => {}
        }
    }
    let profile = Profile::private(dir.as_deref())?;
    Start {
        folder: profile.dir.clone(),
        private: true,
        ..Start::default()
    }
    .set();
    events.run(profile, url)?;
    drop(found);
    Ok(())
}

fn open(dir: Option<PathBuf>, args: &[&str]) -> Result<(), Box<dyn Error>> {
    let address = match args {
        [] => "",
        [address] if !address.starts_with('-') => address,
        _ => return Err(USAGE.into()),
    };
    let url = wanted_address(address)?;
    let events = window::Events::new()?;
    let Some(dir) = dir else {
        let trouble = Trouble::Unavailable("%LOCALAPPDATA%".into());
        return events.run(Profile::temporary(trouble)?, url);
    };
    // The lock is held until the window is closed and everything is saved.
    match claim(&dir, Kind::Normal, address) {
        Ok(Claim::HandedOver) => Ok(()),
        Ok(Claim::Ours(lock)) => {
            let send = events.sender();
            // Without the pipe only a second start does not find this window.
            let _ = lock.listen(move |url| send(app::Event::Open(url)));
            let mut profile = Profile::open(&dir)?;
            // A profile that did not open is left alone completely.
            if matches!(profile.trouble, None | Some(Trouble::MovedAside)) {
                Start {
                    storage: true,
                    folder: Some(dir),
                    private: false,
                    cookies: std::mem::take(&mut profile.cookies),
                    secure_hosts: std::mem::take(&mut profile.secure_hosts),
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

fn screenshot(
    dir: Option<PathBuf>,
    url: Url,
    file: &str,
    size: &[&str],
) -> Result<(), Box<dyn Error>> {
    let store = dir.as_deref().and_then(|dir| Store::visit(dir).ok());
    let network = store.map(|store| Choices::read(&store)).transpose()?;
    // Only the filter rules are used, not the cookies.
    Start {
        folder: dir,
        ..Start::default()
    }
    .set();
    if let Some(network) = network {
        // Nothing may go past the proxy of the person.
        Loader::shared().set_network(network.network(&SystemProxy::read()));
    }
    let size = match size {
        [] => (1000, 700),
        [width, height] => {
            let side =
                |text: &str| Some(text.parse().ok()?).filter(|side| (1..=MAX_SIDE).contains(side));
            side(width).zip(side(height)).ok_or(USAGE)?
        }
        _ => return Err(USAGE.into()),
    };
    let look = Look {
        width: size.0 as f32,
        height: size.1 as f32,
        scroll: 0.0,
        scale: 1.0,
        pointer: None,
    };
    let (send, events) = mpsc::channel();
    let notify = Arc::new(move |event| {
        let _ = send.send(event);
    });
    let order = Order {
        url,
        from: None,
        post: None,
        secret: false,
        reload: Reload::Nothing,
        look,
        icon: None,
        starter: None,
        steps: 1,
        state: None,
        area: Arc::default(),
    };
    let _loading = page::load(1, order, notify);
    let end = Instant::now() + SCREENSHOT_TIME;
    let mut page = None;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(Event::Page(_, loaded)) => page = Some(loaded),
            Ok(Event::News(_)) => {}
            Err(_) => break,
        }
        let Some(page) = &mut page else { continue };
        page.update();
        if page.complete {
            page.show(look, size, left);
            if page.waiting == 0 {
                break;
            }
        }
    }
    let page = page.ok_or("the page did not answer in time")?;
    if let Some(problem @ (Problem::Crashed | Problem::Sandbox(_))) = &page.problem {
        return Err(format!("{problem:?}").into());
    }
    let (width, height) = (size.0 as usize, size.1 as usize);
    let mut pixels = vec![0; width * height];
    if let Some(notice) = notice::Notice::of(&page) {
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width,
            height,
        };
        notice.draw(&Fonts::new(), &mut canvas, 1.0);
    } else if !page.copy_to(&mut pixels, width) {
        return Err("the page was not painted in time".into());
    }
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8])
        .collect();
    let mut encoder = png::Encoder::new(File::create(file)?, size.0, size.1);
    encoder.set_color(png::ColorType::Rgb);
    encoder.write_header()?.write_image_data(&bytes)?;
    Ok(())
}
