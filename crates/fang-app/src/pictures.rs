//! The pictures of one page. Only those near the visible part are asked for, and only
//! visible ones are kept as pixels.

use crate::drawing::{self, Names};
use data_url::DataUrl;
use fang_css::{Picture, Styles};
use fang_dom::{Document, NodeId};
use fang_forms::Kind;
use fang_image::{Image, ImageCache, Limits};
use fang_layout::{Effect, Images, Item, Page, Paint, Rect, Tile};
use fang_net::Url;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

pub const MAX_PICTURES: usize = 1000;
/// Compressed files and visible pixels of one page together, in bytes.
const BUDGET: usize = 32 << 20;
/// Longer addresses with the picture inside are ignored.
const MAX_DATA_URL: usize = 4 << 20;

pub struct Pictures {
    urls: HashMap<NodeId, Url>,
    /// Pictures that a script loads without putting them on the page.
    loose: HashMap<NodeId, Url>,
    asked: HashSet<Url>,
    /// Those that arrived, and whether they are pictures.
    done: HashMap<Url, bool>,
    cache: RefCell<ImageCache>,
    /// Hashes of the names of all that were drawn since the last call of
    /// [`Pictures::release_hidden`].
    drawn: RefCell<HashSet<u64>>,
    /// The first row of the window when they were drawn last.
    shown: RefCell<HashMap<u64, f32>>,
    /// What addresses in the document are relative to.
    base: Option<Url>,
    /// Pictures inside addresses of style sheets that were already read.
    read: RefCell<HashSet<Box<str>>>,
    /// How many were asked for.
    count: usize,
    drawings: RefCell<Drawings>,
    /// A hash of the picture that each element showed when it was painted last.
    painted: RefCell<HashMap<NodeId, u64>>,
}

/// The `<svg>` elements as they look with the styles of now.
#[derive(Default)]
struct Drawings {
    /// Size, and the name in the cache. Equal drawings have the same name.
    known: HashMap<NodeId, ((u32, u32), Box<str>)>,
    names: Option<Names>,
}

impl Pictures {
    pub fn none() -> Self {
        Self {
            urls: HashMap::new(),
            loose: HashMap::new(),
            asked: HashSet::new(),
            done: HashMap::new(),
            cache: RefCell::new(ImageCache::new(BUDGET, Limits::default())),
            drawn: RefCell::default(),
            shown: RefCell::default(),
            base: None,
            read: RefCell::default(),
            count: 0,
            drawings: RefCell::default(),
            painted: RefCell::default(),
        }
    }

    #[cfg(test)]
    pub fn find(doc: &Document, base: &Url) -> Self {
        let mut found = Self::none();
        found.search(doc, base);
        found
    }

    /// Finds the pictures again after the page changed. Files stay. Gives back the elements
    /// whose picture is already here, and whether it can be shown.
    pub fn search(&mut self, doc: &Document, base: &Url) -> Vec<(NodeId, bool)> {
        let mut here = Vec::new();
        self.forget_drawings();
        let old = std::mem::take(&mut self.urls);
        self.base = Some(base.clone());
        for id in doc.ids() {
            let Some(url) = address(doc, base, id) else {
                continue;
            };
            self.read_inside(&url);
            if old.get(&id) != Some(&url)
                && let Some(worked) = self.done.get(&url)
            {
                here.push((id, *worked));
            }
            self.loose.remove(&id);
            self.urls.insert(id, url);
            if self.urls.len() == MAX_PICTURES {
                break;
            }
        }
        here
    }

    /// A picture that is written into its own address.
    fn read_inside(&mut self, url: &Url) {
        if url.scheme() == "data" && self.asked.insert(url.clone()) {
            self.add([(url.clone(), inside(url.as_str()))]);
        }
    }

    /// Loads the picture of an element outside of the page. Gives back the address if the file
    /// has to be asked for, and whether the picture works if it is already here.
    pub fn load(&mut self, doc: &Document, base: &Url, id: NodeId) -> (Option<Url>, Option<bool>) {
        self.loose.remove(&id);
        let Some(url) = address(doc, base, id) else {
            return (None, None);
        };
        if self.loose.len() >= MAX_PICTURES {
            return (None, Some(false));
        }
        self.read_inside(&url);
        self.loose.insert(id, url.clone());
        match self.done.get(&url) {
            Some(worked) => (None, Some(*worked)),
            None => (self.asked.insert(url.clone()).then_some(url), None),
        }
    }

    /// Whether files are on their way.
    pub fn is_waiting(&self) -> bool {
        self.asked.len() > self.done.len()
    }

    /// Size of a picture, and whether nothing more will come for it.
    pub fn state(&self, id: NodeId) -> Option<(f32, f32, bool)> {
        let url = self.urls.get(&id).or_else(|| self.loose.get(&id))?;
        let info = self.cache.borrow().info(url.as_str());
        let (width, height) = info.map_or((0, 0), |info| (info.width, info.height));
        Some((width as f32, height as f32, self.done.contains_key(url)))
    }

    /// Elements outside of the page that wait for their picture.
    pub fn holds(&self) -> impl Iterator<Item = NodeId> + '_ {
        let waiting = self.loose.iter();
        let waiting = waiting.filter(|(_, url)| !self.done.contains_key(url));
        waiting.map(|(id, _)| *id)
    }

    /// Forgets nodes that do not exist any more.
    pub fn prune(&mut self, doc: &Document) {
        self.urls.retain(|id, _| doc.contains(*id));
        self.loose.retain(|id, _| doc.contains(*id));
        self.painted.get_mut().retain(|id, _| doc.contains(*id));
    }

    /// The address of the picture in this element.
    pub fn url(&self, node: NodeId) -> Option<&Url> {
        self.urls.get(&node)
    }

    /// Pictures that should be downloaded now. Each one is returned only once.
    pub fn wanted(&mut self, page: &Page, scroll: f32, view: f32) -> Vec<Url> {
        let (top, bottom) = (scroll - view, scroll + 2.0 * view);
        let is_far = |area: &Rect| area.y > bottom || area.y + area.height < top;
        let mut far = HashSet::new();
        let mut wanted = Vec::new();
        for item in &page.items {
            let tiles: &mut dyn Iterator<Item = &Tile> = match item {
                Item::Image { clip, node, .. } => {
                    if is_far(clip) {
                        far.insert(*node);
                    }
                    continue;
                }
                Item::Shape(shape) => match &shape.paint {
                    Paint::Picture { tile, .. } if tile.fixed || !is_far(&shape.clip) => {
                        &mut std::iter::once(tile)
                    }
                    _ => continue,
                },
                Item::Open(group) => match &group.effect {
                    Effect::Mix { masks, .. } => &mut masks.iter().map(|(_, tile)| tile),
                    Effect::Round(_) | Effect::None => continue,
                },
                _ => continue,
            };
            for tile in tiles {
                if let Picture::Url(address) = &tile.picture
                    && tile.rect.is_empty()
                    && let Some(url) = self.address(address)
                    && matches!(url.scheme(), "http" | "https")
                    && self.asked.insert(url.clone())
                {
                    wanted.push(url);
                }
            }
        }
        // A picture without a known size is not on the page yet, so its place is unknown.
        for (node, url) in &self.urls {
            if !far.contains(node) && self.asked.insert(url.clone()) {
                wanted.push(url.clone());
            }
        }
        // The browser process ends pages that ask for more.
        let rest = wanted.split_off(wanted.len().min(MAX_PICTURES - self.count));
        self.done.extend(rest.into_iter().map(|url| (url, false)));
        self.count += wanted.len();
        wanted
    }

    /// The whole address of a picture behind a box.
    fn address(&self, address: &str) -> Option<Url> {
        if address.len() > MAX_DATA_URL {
            return None;
        }
        self.base.as_ref()?.join(address).ok()
    }

    /// Calls `run` with the name of a picture behind a box in the cache. Pictures inside
    /// addresses are read when they are needed for the first time.
    fn behind<T>(
        &self,
        address: &str,
        run: impl FnOnce(&mut ImageCache, &str) -> Option<T>,
    ) -> Option<T> {
        if !address.get(..5)?.eq_ignore_ascii_case("data:") {
            let url = self.address(address)?;
            return run(&mut self.cache.borrow_mut(), url.as_str());
        }
        let cache = &mut *self.cache.borrow_mut();
        if address.len() <= MAX_DATA_URL
            && cache.info(address).is_none()
            && self.read.borrow_mut().insert(address.into())
            && let Some(bytes) = inside(address)
        {
            let _ = cache.insert(address, bytes);
        }
        run(cache, address)
    }

    /// To be called when styles or elements changed.
    pub fn forget_drawings(&mut self) {
        *self.drawings.get_mut() = Drawings::default();
    }

    /// The same for one drawing. Its pixels are not needed any more.
    pub fn forget_drawing(&mut self, node: NodeId) {
        let Some((_, name)) = self.drawings.get_mut().known.remove(&node) else {
            return;
        };
        let mut others = self.drawings.get_mut().known.values();
        if !others.any(|(_, other)| *other == name) {
            self.cache.get_mut().remove(&name);
            self.read.get_mut().remove(&name);
        }
    }

    /// A number for the picture that this element showed the last time.
    pub fn was_painted(&self, node: NodeId) -> Option<u64> {
        self.painted.borrow().get(&node).copied()
    }

    /// The same for the one that it is going to show, if that is no drawing.
    pub fn will_paint(&self, node: NodeId) -> Option<u64> {
        Some(hash(self.urls.get(&node)?.as_str()))
    }

    /// Writes an `<svg>` element as a file, if that did not happen before. Returns its name in
    /// the cache.
    pub fn write_drawing(
        &self,
        doc: &Document,
        styles: &Styles,
        node: NodeId,
        size: (u32, u32),
        scale: f32,
    ) -> Box<str> {
        let drawings = &mut *self.drawings.borrow_mut();
        let cache = &mut *self.cache.borrow_mut();
        let known = drawings.known.get(&node).filter(|(old, _)| *old == size);
        let is_ready = |name: &&(_, Box<str>)| name.1.is_empty() || cache.info(&name.1).is_some();
        if let Some((_, name)) = known.filter(is_ready) {
            return name.clone();
        }
        let names = drawings.names.get_or_insert_with(|| drawing::names(doc));
        let file = drawing::write(doc, styles, names, node, size, scale);
        let mut name = String::new();
        if let Some(file) = file {
            name = format!("svg:{:x}", hash(&file));
            if cache.info(&name).is_none() && cache.insert(&*name, file.into_bytes()).is_err() {
                name.clear();
            }
        }
        let name = name.into_boxed_str();
        drawings.known.insert(node, (size, name.clone()));
        name
    }

    /// The pixels of an `<svg>` element. `scale` is device pixels per CSS pixel.
    pub fn drawing(
        &self,
        doc: &Document,
        styles: &Styles,
        node: NodeId,
        size: (u32, u32),
        scale: f32,
    ) -> Option<Arc<Image>> {
        let name = self.write_drawing(doc, styles, node, size, scale);
        self.painted.borrow_mut().insert(node, hash(&name));
        if name.is_empty() {
            return None;
        }
        self.drawn.borrow_mut().insert(hash(&name));
        let image = self.cache.borrow_mut().get(&name, size)?.ok()?;
        if !self.read.borrow().contains(&name) {
            self.read.borrow_mut().insert(name);
        }
        Some(image)
    }

    /// Adds files, or notes that there are none. Gives back the elements that waited for them,
    /// and whether it is a picture.
    pub fn add(
        &mut self,
        files: impl IntoIterator<Item = (Url, Option<Vec<u8>>)>,
    ) -> Vec<(NodeId, bool)> {
        let cache = self.cache.get_mut();
        let mut told = Vec::new();
        for (url, bytes) in files {
            let worked = bytes.is_some_and(|bytes| cache.insert(url.as_str(), bytes).is_ok());
            let all = self.urls.iter().chain(&self.loose);
            told.extend(
                all.filter(|(_, own)| **own == url)
                    .map(|(id, _)| (*id, worked)),
            );
            self.done.insert(url, worked);
        }
        told
    }

    /// Forgets the pixels of everything.
    pub fn release_all(&self) {
        self.drawn.take();
        self.painted.take();
        self.release_hidden(0.0, 0.0, false);
    }

    /// Forgets the pixels of everything that is not visible any more. The window shows
    /// `height` rows from `first`, and everything drawn since the last call was drawn there.
    /// `moved` says that these were only the rows that came into view.
    pub fn release_hidden(&self, first: f32, height: f32, moved: bool) {
        let mut shown = self.shown.borrow_mut();
        if !moved {
            shown.clear();
        }
        shown.extend(self.drawn.take().into_iter().map(|name| (name, first)));
        // All rows that were visible then have left the window.
        shown.retain(|_, then| (*then - first).abs() < height);
        let mut cache = self.cache.borrow_mut();
        // Drawings are written again when they are needed.
        self.read.borrow_mut().retain(|name| {
            let stays = !name.starts_with("svg:") || shown.contains_key(&hash(name));
            if !stays {
                cache.remove(name);
            }
            stays
        });
        let read = self.read.borrow();
        let names = self.asked.iter().map(Url::as_str);
        for name in names.chain(read.iter().map(|name| &**name)) {
            if !shown.contains_key(&hash(name)) {
                cache.release(name);
            }
        }
    }
}

pub fn hash(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

/// The bytes of a picture inside its address.
fn inside(address: &str) -> Option<Vec<u8>> {
    Some(DataUrl::process(address).ok()?.decode_to_vec().ok()?.0)
}

/// Where the picture of an element is.
fn address(doc: &Document, base: &Url, id: NodeId) -> Option<Url> {
    let element = doc.element(id)?;
    let is_picture = match &*element.name {
        "img" => true,
        "video" => element.attr("poster").is_some(),
        "input" => Kind::of(element) == Some(Kind::Image),
        _ => false,
    };
    if !is_picture {
        return None;
    }
    let first = |list: &'static str| {
        let candidate = element.attr(list)?.split_ascii_whitespace().next()?;
        Some(candidate.trim_end_matches(','))
    };
    let film = &*element.name == "video";
    let src = element.attr(if film { "poster" } else { "src" });
    let address = src
        .map(str::trim)
        .filter(|src| !src.is_empty())
        .or_else(|| first("srcset"));
    let address = address.filter(|address| address.len() <= MAX_DATA_URL)?;
    let url = base.join(address).ok()?;
    matches!(url.scheme(), "http" | "https" | "data").then_some(url)
}

impl Images for Pictures {
    fn background(&self, url: &str) -> Option<(f32, f32)> {
        let info = self.behind(url, |cache, name| cache.info(name))?;
        Some((info.width as f32, info.height as f32))
    }

    fn size(&self, node: NodeId) -> Option<(f32, f32)> {
        let info = self.cache.borrow().info(self.urls.get(&node)?.as_str())?;
        Some((info.width as f32, info.height as f32))
    }
}

impl fang_paint::Pictures for Pictures {
    fn get(&self, node: NodeId, size: (u32, u32)) -> Option<Arc<Image>> {
        let url = self.urls.get(&node)?;
        let image = self.cache.borrow_mut().get(url.as_str(), size)?.ok()?;
        self.drawn.borrow_mut().insert(hash(url.as_str()));
        self.painted.borrow_mut().insert(node, hash(url.as_str()));
        Some(image)
    }

    fn background(&self, url: &str, size: (u32, u32)) -> Option<Arc<Image>> {
        self.behind(url, |cache, name| {
            self.drawn.borrow_mut().insert(hash(name));
            cache.get(name, size)?.ok()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_text::Fonts;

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
            boxes: Vec::new(),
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
        let used = || pictures.cache.borrow().used();
        pictures.release_hidden(500.0, 100.0, false);
        assert_eq!(used(), with_pixels);
        // It stays while a row of the old picture can be visible.
        for first in [560.0, 401.0] {
            pictures.release_hidden(first, 100.0, true);
            assert_eq!(used(), with_pixels);
        }
        pictures.release_hidden(400.0, 100.0, true);
        assert_eq!(pictures.cache.borrow().used(), with_pixels - 4);
    }
    #[test]
    fn asks_for_pictures_behind_near_boxes() {
        let doc = fang_html::parse("<div></div><i></i><p><b>");
        let css = format!(
            "div,p,b{{display:block; height:1000px; background:url(near.png)}} \
             p{{background:url(//b.test/far.png)}} b{{background:url({GIF})}} \
             i{{display:block; height:9px; background:url(file:///C:/x), url(javascript:x)}}"
        );
        let view = fang_css::Viewport {
            width: 100.0,
            height: 100.0,
        };
        let sheet = fang_css::Stylesheet::parse(&css, view);
        let styles = fang_css::compute(&doc, &[sheet], view);
        let base = Url::parse("https://a.test/b/").unwrap();
        let mut pictures = Pictures::find(&doc, &base);
        let page = fang_layout::layout_with_images(&doc, &styles, &Fonts::new(), view, &pictures);
        assert_eq!(pictures.wanted(&page, 0.0, 100.0).len(), 1);
        assert_eq!(pictures.wanted(&page, 0.0, 100.0).len(), 0);
        assert_eq!(
            fang_layout::Images::background(&pictures, GIF),
            Some((1.0, 1.0))
        );
        assert!(fang_paint::Pictures::background(&pictures, GIF, (2, 2)).is_some());

        let url = base.join("near.png").unwrap();
        assert_eq!(
            fang_layout::Images::background(&pictures, url.as_str()),
            None
        );
        let bytes = inside(GIF).unwrap();
        pictures.add([(url.clone(), Some(bytes))]);
        assert!(fang_layout::Images::background(&pictures, url.as_str()).is_some());
    }

    #[test]
    fn one_page_cannot_ask_for_pictures_forever() {
        let (_, mut pictures) = find("");
        for round in 0..3 {
            let html: String = (0..MAX_PICTURES)
                .map(|i| format!("<img src={round}-{i}>"))
                .collect();
            pictures.search(
                &fang_html::parse(&html),
                &Url::parse("https://a.test").unwrap(),
            );
            let count = pictures.wanted(&page(&[]), 0.0, 100.0).len();
            assert_eq!(count, if round == 0 { MAX_PICTURES } else { 0 });
        }
    }

    #[test]
    fn shows_the_pictures_of_films() {
        let (doc, pictures) = find(&format!(
            "<video src=x poster='{GIF}'></video><video src=x>"
        ));
        let film = doc.find("video").unwrap();
        assert_eq!(pictures.urls.len(), 1);
        assert_eq!(Images::size(&pictures, film), Some((1.0, 1.0)));
    }

    #[test]
    fn draws_svg_elements_with_the_colors_of_the_page() {
        let html = "<style>.a{color:#0f0} .a path{fill:currentColor} symbol path{fill:var(--b)}\
             svg{--b:#00f}</style>\
             <div class=a><svg id=x viewBox='0 0 4 4'><path d='M0 0h4v4H0z' fill=red \
             o:x='&amp;\u{1}<'/></svg><svg id=y width=8 height=8><use xlink:href='#s'/>\
             <use href='#gone'/></svg><svg id=z><title>x</title><path fill='url(#g)'/></div>\
             <svg style='display:none'><symbol id=s viewBox='0 0 4 4'><path d='M0 0h4v4H0z'/>\
             </symbol>";
        let doc = fang_html::parse(html);
        let view = fang_css::Viewport {
            width: 100.0,
            height: 100.0,
        };
        let css = html.split_once("<style>").unwrap().1;
        let sheet = fang_css::Stylesheet::parse(css.split_once("</style>").unwrap().0, view);
        let styles = fang_css::compute(&doc, &[sheet], view);
        let pictures = Pictures::find(&doc, &Url::parse("https://a.test/").unwrap());
        let draw = |name: &str| {
            let is = |id: &NodeId| doc.element(*id).is_some_and(|e| e.attr("id") == Some(name));
            let node = doc.ids().find(is).unwrap();
            pictures.drawing(&doc, &styles, node, (8, 8), 1.0)
        };
        let middle = |image: Arc<Image>| image.pixels[4 * 36..][..4].to_vec();
        assert_eq!(draw("x").map(middle), Some(vec![0, 255, 0, 255]));
        assert_eq!(draw("y").map(middle), Some(vec![0, 0, 255, 255]));
        // Broken drawings do no harm.
        draw("z");

        let page = fang_layout::layout_with_images(&doc, &styles, &Fonts::new(), view, &pictures);
        let sizes = page.items.iter().filter_map(|item| match item {
            Item::Image { rect, .. } => Some((rect.width, rect.height)),
            _ => None,
        });
        let sizes: Vec<_> = sizes.collect();
        assert_eq!(sizes[1..], [(8.0, 8.0), (300.0, 150.0)]);
        assert_eq!(sizes[0].0, sizes[0].1);
        let used = pictures.cache.borrow().used();
        pictures.release_all();
        assert!(used > 0 && pictures.cache.borrow().used() == 0);
    }
}
