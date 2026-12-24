//! The pictures of one page. Only those near the visible part are downloaded, and only
//! visible ones are kept as pixels.

use crate::loader::Loader;
use data_url::DataUrl;
use fang_dom::{Document, NodeId};
use fang_image::{Image, ImageCache, Limits};
use fang_layout::{Images, Item, Page};
use fang_net::{CacheMode, Cancel, Kind, Url};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

const MAX_PICTURES: usize = 1000;
/// Compressed files and visible pixels of one page together, in bytes.
const BUDGET: usize = 32 << 20;
/// Longer addresses with the picture inside are ignored.
const MAX_DATA_URL: usize = 4 << 20;
const DOWNLOADS: usize = 6;
/// Pictures that arrive within this time are shown together, because each new size can
/// move the whole page.
const GATHER: Duration = Duration::from_millis(200);

pub type Files = Vec<(Url, Vec<u8>)>;

pub struct Pictures {
    urls: HashMap<NodeId, Url>,
    asked: HashSet<Url>,
    cache: RefCell<ImageCache>,
    /// Drawn since the last call of [`Pictures::release_hidden`].
    drawn: RefCell<HashSet<Url>>,
}

impl Pictures {
    pub fn none() -> Self {
        Self {
            urls: HashMap::new(),
            asked: HashSet::new(),
            cache: RefCell::new(ImageCache::new(BUDGET, Limits::default())),
            drawn: RefCell::default(),
        }
    }

    pub fn find(doc: &Document, base: &Url) -> Self {
        let mut found = Self::none();
        found.search(doc, base);
        found
    }

    /// Finds the pictures again after more of the page arrived. Files stay.
    pub fn search(&mut self, doc: &Document, base: &Url) {
        self.urls.clear();
        for id in doc.ids() {
            let address = doc
                .element(id)
                .filter(|element| &*element.name == "img")
                .and_then(|element| {
                    let first = |list: &'static str| {
                        let candidate = element.attr(list)?.split_ascii_whitespace().next()?;
                        Some(candidate.trim_end_matches(','))
                    };
                    let src = element.attr("src").map(str::trim);
                    src.filter(|src| !src.is_empty())
                        .or_else(|| first("srcset"))
                });
            let Some(address) = address.filter(|address| address.len() <= MAX_DATA_URL) else {
                continue;
            };
            let Ok(url) = base.join(address) else {
                continue;
            };
            match url.scheme() {
                "http" | "https" => {}
                "data" if self.asked.contains(&url) => {}
                "data" => {
                    let file = DataUrl::process(url.as_str()).ok();
                    let bytes = file.and_then(|file| Some(file.decode_to_vec().ok()?.0));
                    self.asked.insert(url.clone());
                    self.add(bytes.map(|bytes| (url.clone(), bytes)));
                }
                _ => continue,
            }
            self.urls.insert(id, url);
            if self.urls.len() == MAX_PICTURES {
                break;
            }
        }
    }

    /// Pictures that should be downloaded now. Each one is returned only once.
    pub fn wanted(&mut self, page: &Page, scroll: f32, view: f32) -> Vec<Url> {
        if self.urls.values().all(|url| self.asked.contains(url)) {
            return Vec::new();
        }
        let (top, bottom) = (scroll - view, scroll + 2.0 * view);
        let mut far = HashSet::new();
        for item in &page.items {
            if let Item::Image { clip, node, .. } = item
                && (clip.y > bottom || clip.y + clip.height < top)
            {
                far.insert(*node);
            }
        }
        // A picture without a known size is not on the page yet, so its place is unknown.
        let mut wanted = Vec::new();
        for (node, url) in &self.urls {
            if !far.contains(node) && self.asked.insert(url.clone()) {
                wanted.push(url.clone());
            }
        }
        wanted
    }

    /// Adds downloaded files. Those that are not pictures are ignored.
    pub fn add(&mut self, files: impl IntoIterator<Item = (Url, Vec<u8>)>) {
        let cache = self.cache.get_mut();
        for (url, bytes) in files {
            let _ = cache.insert(url, bytes);
        }
    }

    /// Forgets the pixels of everything that was not drawn since the last call.
    pub fn release_hidden(&self) {
        let drawn = self.drawn.take();
        let mut cache = self.cache.borrow_mut();
        for url in &self.asked {
            if !drawn.contains(url) {
                cache.release(url.as_str());
            }
        }
    }
}

impl Images for Pictures {
    fn size(&self, node: NodeId) -> Option<(f32, f32)> {
        let info = self.cache.borrow().info(self.urls.get(&node)?.as_str())?;
        Some((info.width as f32, info.height as f32))
    }
}

impl fang_paint::Pictures for Pictures {
    fn get(&self, node: NodeId, size: (u32, u32)) -> Option<Arc<Image>> {
        let url = self.urls.get(&node)?;
        let image = self.cache.borrow_mut().get(url.as_str(), size)?.ok()?;
        self.drawn.borrow_mut().insert(url.clone());
        Some(image)
    }
}

/// Downloads pictures for the page `top` and gives them out in groups.
pub fn download(
    loader: &Loader,
    urls: Vec<Url>,
    top: &Url,
    cancel: &Cancel,
    cache: CacheMode,
    mut ready: impl FnMut(Files),
) {
    let threads = urls.len().min(DOWNLOADS);
    let queue = Mutex::new(urls.into_iter());
    let next = || queue.lock().unwrap_or_else(PoisonError::into_inner).next();
    let (send, files) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let send = send.clone();
            scope.spawn(move || {
                while !cancel.is_cancelled()
                    && let Some(url) = next()
                {
                    let response = loader.resource(Kind::Image, url.clone(), top, cancel, cache);
                    if let Ok(response) = response
                        && response.status == 200
                    {
                        let _ = send.send((url, response.body));
                    }
                }
            });
        }
        drop(send);
        while let Ok(first) = files.recv() {
            let end = Instant::now() + GATHER;
            let mut group = vec![first];
            while let Ok(file) = files.recv_timeout(end.saturating_duration_since(Instant::now())) {
                group.push(file);
            }
            ready(group);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_layout::Rect;

    /// One red pixel.
    const GIF: &str = "data:image/gif;base64,R0lGODdhAQABAIAAAP8AAAAAACwAAAAAAQABAAACAkQBADs=";

    fn find(html: &str) -> (Document, Pictures) {
        let doc = fang_html::parse(html);
        let pictures = Pictures::find(&doc, &Url::parse("https://a.test/b/").unwrap());
        (doc, pictures)
    }

    fn page(images: &[(NodeId, f32)]) -> Page {
        let items = images.iter().map(|(node, y)| {
            let rect = Rect {
                x: 0.0,
                y: *y,
                width: 10.0,
                height: 10.0,
            };
            Item::Image {
                rect,
                clip: rect,
                node: *node,
            }
        });
        Page {
            height: 1e4,
            background: fang_css::Color::WHITE,
            items: items.collect(),
            links: Vec::new(),
        }
    }

    #[test]
    fn asks_only_for_near_pictures_and_only_once() {
        let html = "<img src=near><img src=far><img src=unknown><img src='file:///C:/x'>\
                    <img src='javascript:x'><img src><img srcset='set.png 1x, b 2x'>";
        let (doc, mut pictures) = find(html);
        let nodes: Vec<_> = doc
            .ids()
            .filter(|id| doc.element(*id).is_some_and(|e| &*e.name == "img"))
            .collect();
        let page = page(&[(nodes[0], 150.0), (nodes[1], 5000.0)]);
        let mut wanted = |scroll| {
            let mut found: Vec<_> = pictures
                .wanted(&page, scroll, 100.0)
                .iter()
                .map(|url| url.path().to_owned())
                .collect();
            found.sort();
            found
        };
        assert_eq!(wanted(0.0), ["/b/near", "/b/set.png", "/b/unknown"]);
        assert!(wanted(0.0).is_empty());
        assert_eq!(wanted(4900.0), ["/b/far"]);
    }

    #[test]
    fn reads_pictures_inside_addresses() {
        let (doc, mut pictures) = find(&format!("<img src='{GIF}'><img src='data:,x'>"));
        let node = doc.find("img").unwrap();
        assert_eq!(pictures.size(node), Some((1.0, 1.0)));
        assert!(pictures.wanted(&page(&[]), 0.0, 100.0).is_empty());
        let image = fang_paint::Pictures::get(&pictures, node, (5, 5)).unwrap();
        assert_eq!(image.pixels, [255, 0, 0, 255]);

        let with_pixels = pictures.cache.borrow().used();
        pictures.release_hidden();
        assert_eq!(pictures.cache.borrow().used(), with_pixels);
        pictures.release_hidden();
        assert_eq!(pictures.cache.borrow().used(), with_pixels - 4);
    }
}
