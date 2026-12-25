//! The small pictures of sites in tabs and lists.
//!
//! The icon of a page is loaded with the page and kept in the profile. The process of the page
//! decodes it, so only files that were written here are decoded here. Lists only show what is
//! in the profile, so looking at the history or typing an address loads nothing. As pixels, only
//! the icons of open tabs, the bookmark bar and the visible list are kept.

use super::{App, Inner};
use crate::tabs::Tab;
use fang_image::{Image, Limits, decode};
use fang_net::Url;
use fang_sandbox::message::{ICON_SIDE, Icon};
use fang_store::{Store, icon_site, now};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Width and height in logical pixels.
const SIDE: f32 = 16.0;
/// The files in the profile are never larger. That is enough for screens with a scale of 200 %.
const LIMITS: Limits = Limits {
    max_width: ICON_SIDE,
    max_height: ICON_SIDE,
    max_pixels: (ICON_SIDE * ICON_SIDE) as _,
    max_bytes: 1 << 20,
};

/// Icons from the profile, by [`icon_site`]. `None` if the profile has none.
pub struct Icons {
    /// Width and height in pixels of the screen.
    side: u32,
    known: HashMap<String, Option<Rc<Image>>>,
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            side: SIDE as u32,
            known: HashMap::new(),
        }
    }
}

/// The icon that the page in a tab has loaded.
pub struct TabIcon {
    site: String,
    /// `None` if it was in the page itself.
    url: Option<Url>,
    /// Missing if it cannot be shown.
    image: Option<Rc<Image>>,
}

impl TabIcon {
    /// The site, and where its icon came from.
    pub fn source(&self) -> Option<(String, Url)> {
        Some((self.site.clone(), self.url.clone()?))
    }
}

/// Reads the icons of these sites from the profile, for one size.
pub fn read(
    store: &Store,
    sites: Vec<String>,
    side: u32,
) -> fang_store::Result<Vec<(String, Option<Image>)>> {
    let icons = sites.into_iter().map(|site| {
        let bytes = store.icon(&site)?;
        let image = bytes.and_then(|bytes| decode(&bytes, Some((side, side)), &LIMITS).ok());
        Ok((site, image))
    });
    icons.collect()
}

fn to_png(image: &Icon) -> Option<Vec<u8>> {
    // Files keep the colours without the transparency in them.
    let (pixels, _) = image.pixels.as_chunks::<4>();
    let plain = pixels.iter().flat_map(|&[r, g, b, a]| {
        let full = |c: u8| match a {
            0 => 0,
            a => ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
        };
        [full(r), full(g), full(b), a]
    });
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&plain.collect::<Vec<_>>()).ok()?;
    writer.finish().ok()?;
    Some(file)
}

impl App {
    /// Takes over the icon that the page process of a tab has decoded, if there is a new one.
    pub fn take_icon(&mut self, index: usize) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(loaded) = &mut tab.loaded else {
            return;
        };
        let Some(icon) = loaded.icon.take() else {
            return;
        };
        let page = loaded.url.to_string();
        let site = icon_site(&page);
        // From here on it is a file of our own, whatever the page process has sent.
        let file = icon.picture.and_then(|picture| to_png(&picture));
        let side = Some((self.icons.side, self.icons.side));
        let image = file
            .as_ref()
            .and_then(|file| decode(file, side, &LIMITS).ok())
            .map(Rc::new);
        tab.icon = Some(TabIcon {
            site: site.clone(),
            url: icon.url,
            image: image.clone(),
        });
        if let (Some(image), Some(file)) = (image, file) {
            self.icons.known.insert(site, Some(image));
            self.worker
                .run(move |store| store.set_icon(&page, &file, now()));
        }
        self.redraw();
    }

    /// Reads the icons of these pages from the profile, if they are not known yet.
    pub fn want_icons<'a>(&mut self, pages: impl IntoIterator<Item = &'a str>) {
        let sites: HashSet<_> = pages.into_iter().map(icon_site).collect();
        let missing = sites
            .into_iter()
            .filter(|site| !self.icons.known.contains_key(site));
        let missing: Vec<_> = missing.collect();
        if missing.is_empty() {
            return;
        }
        let side = self.icons.side;
        // Only bookmarks have icons there that a private window can show.
        self.worker.ask_kept(
            move |store| read(store, missing, side),
            |app, found| app.add_icons(found),
        );
    }

    pub fn add_icons(&mut self, found: Vec<(String, Option<Image>)>) {
        for (site, image) in found {
            // One that the page itself has just loaded is newer.
            let entry = self.icons.known.entry(site).or_default();
            if entry.is_none() {
                *entry = image.map(Rc::new);
            }
        }
    }

    fn tab_addresses(&self) -> Vec<String> {
        let tabs = self.tabs.list().iter().filter_map(Tab::url);
        tabs.map(|url| url.as_str().to_owned()).collect()
    }

    pub fn want_tab_icons(&mut self) {
        let pages = self.tab_addresses();
        self.want_icons(pages.iter().map(String::as_str));
    }

    pub fn want_bar_icons(&mut self) {
        let pages: Vec<_> = self
            .bar
            .iter()
            .filter_map(|mark| mark.url.clone())
            .collect();
        self.want_icons(pages.iter().map(String::as_str));
    }

    /// Icons in twice the size, for the squares of the new tab page.
    pub fn large_icon_side(&self) -> u32 {
        2 * self.icons.side
    }

    pub fn site_icon(&self, page: &str) -> Option<&Image> {
        self.icons.known.get(&icon_site(page))?.as_deref()
    }

    pub fn tab_icon<'a>(&'a self, tab: &'a Tab) -> Option<&'a Rc<Image>> {
        let site = icon_site(tab.url()?.as_str());
        let own = tab.icon.as_ref().filter(|icon| icon.site == site);
        let own = own.and_then(|icon| icon.image.as_ref());
        own.or_else(|| self.icons.known.get(&site)?.as_ref())
    }

    /// Frees the icons of a list that is gone.
    pub fn release_icons(&mut self) {
        if matches!(self.inner, Some(Inner::History(_) | Inner::Bookmarks(_))) {
            return;
        }
        let bar = self.bar.iter().filter_map(|mark| mark.url.as_deref());
        let tabs = self.tabs.list().iter().filter_map(Tab::url);
        let used = bar.chain(tabs.map(Url::as_str)).map(icon_site);
        let used: HashSet<_> = used.collect();
        self.icons.known.retain(|site, _| used.contains(site));
    }

    /// Reads everything again, after a delete or for another size.
    pub fn renew_icons(&mut self) {
        self.icons.known.clear();
        self.want_tab_icons();
        self.want_bar_icons();
        if matches!(self.inner, Some(Inner::Start(_))) {
            self.read_start();
        }
    }

    /// `scale` is pixels per logical pixel.
    pub fn scale_icons(&mut self, scale: f32) {
        let side = (SIDE * scale).round().max(1.0) as u32;
        if side != self.icons.side {
            self.icons.side = side;
            for index in 0..self.tabs.list().len() {
                if let Some(tab) = self.tabs.get_mut(index)
                    && let Some(icon) = &mut tab.icon
                {
                    icon.image = None;
                }
            }
            self.renew_icons();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_transparent_icons_without_loss() {
        let image = Icon {
            width: 2,
            height: 1,
            pixels: vec![128, 64, 0, 128, 0, 0, 0, 0],
        };
        let file = to_png(&image).unwrap();
        let back = decode(&file, None, &LIMITS).unwrap();
        let near = |a: &u8, b: &u8| a.abs_diff(*b) <= 1;
        assert!(
            back.pixels
                .iter()
                .zip(&image.pixels)
                .all(|(a, b)| near(a, b))
        );
    }
}
