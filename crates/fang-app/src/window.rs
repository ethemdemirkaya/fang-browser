use crate::page::{Loaded, load};
use fang_css::Viewport;
use fang_layout::Page;
use fang_net::Url;
use fang_paint::{Canvas, paint};
use fang_text::Fonts;
use std::error::Error;
use std::num::NonZeroU32;
use std::rc::Rc;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

/// CSS pixels per wheel step.
const WHEEL_STEP: f32 = 100.0;
const LINE_STEP: f32 = 40.0;

/// A finished download. The number tells old answers from the current one.
struct Finished(u64, Box<Loaded>);

type Surface = softbuffer::Surface<Rc<Window>, Rc<Window>>;

struct App {
    proxy: EventLoopProxy<Finished>,
    fonts: Fonts,
    window: Option<(Rc<Window>, Surface)>,
    history: Vec<Url>,
    at: usize,
    request: u64,
    loaded: Option<Box<Loaded>>,
    page: Option<Page>,
    scroll: f32,
    mouse: (f32, f32),
    pressed_link: Option<Box<str>>,
    modifiers: ModifiersState,
    error: Option<Box<dyn Error>>,
}

pub fn run(url: Url) -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Finished>::with_user_event().build()?;
    events.set_control_flow(ControlFlow::Wait);
    let mut app = App {
        proxy: events.create_proxy(),
        fonts: Fonts::new(),
        window: None,
        history: vec![url],
        at: 0,
        request: 0,
        loaded: None,
        page: None,
        scroll: 0.0,
        mouse: (0.0, 0.0),
        pressed_link: None,
        modifiers: ModifiersState::empty(),
        error: None,
    };
    events.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

impl App {
    fn open(&mut self) {
        self.request += 1;
        let (request, url, proxy) = (
            self.request,
            self.history[self.at].clone(),
            self.proxy.clone(),
        );
        if let Some((window, _)) = &self.window {
            window.set_title(&format!("Loading {url} - Fang"));
        }
        std::thread::spawn(move || {
            // Sending only fails when the window is already closed.
            let _ = proxy.send_event(Finished(request, Box::new(load(&url))));
        });
    }

    fn go(&mut self, url: Url) {
        self.history.truncate(self.at + 1);
        self.history.push(url);
        self.at += 1;
        self.open();
    }

    fn travel(&mut self, forward: bool) {
        let at = if forward {
            self.at + 1
        } else {
            self.at.wrapping_sub(1)
        };
        if at < self.history.len() {
            self.at = at;
            self.open();
        }
    }

    fn viewport(&self) -> Option<Viewport> {
        let (window, _) = self.window.as_ref()?;
        let size = window.inner_size().to_logical(window.scale_factor());
        Some(Viewport {
            width: size.width,
            height: size.height,
        })
    }

    fn relayout(&mut self) {
        if let (Some(viewport), Some(loaded)) = (self.viewport(), &self.loaded) {
            self.page = Some(loaded.layout(&self.fonts, viewport));
            self.scroll_to(self.scroll);
        }
        self.redraw();
    }

    fn redraw(&self) {
        if let Some((window, _)) = &self.window {
            window.request_redraw();
        }
    }

    fn scroll_to(&mut self, y: f32) {
        let height = self.viewport().map_or(0.0, |view| view.height);
        let end = self.page.as_ref().map_or(0.0, |page| page.height - height);
        self.scroll = y.min(end).max(0.0);
        self.redraw();
    }

    fn link(&self) -> Option<&str> {
        let (x, y) = (self.mouse.0, self.mouse.1 + self.scroll);
        let links = &self.page.as_ref()?.links;
        let (_, href) = links.iter().find(|(rect, _)| rect.contains(x, y))?;
        Some(href)
    }

    fn key(&mut self, key: Key) {
        let view = self.viewport().map_or(0.0, |view| view.height);
        match key.as_ref() {
            Key::Named(NamedKey::ArrowLeft) if self.modifiers.alt_key() => self.travel(false),
            Key::Named(NamedKey::ArrowRight) if self.modifiers.alt_key() => self.travel(true),
            Key::Named(NamedKey::F5) => self.open(),
            Key::Character("r") if self.modifiers.control_key() => self.open(),
            Key::Named(NamedKey::ArrowDown) => self.scroll_to(self.scroll + LINE_STEP),
            Key::Named(NamedKey::ArrowUp) => self.scroll_to(self.scroll - LINE_STEP),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => {
                self.scroll_to(self.scroll + view * 0.9);
            }
            Key::Named(NamedKey::PageUp) => self.scroll_to(self.scroll - view * 0.9),
            Key::Named(NamedKey::Home) => self.scroll_to(0.0),
            Key::Named(NamedKey::End) => self.scroll_to(f32::MAX),
            _ => {}
        }
    }

    fn mouse_button(&mut self, state: ElementState, button: MouseButton) {
        match (state, button) {
            (ElementState::Pressed, MouseButton::Left) => {
                self.pressed_link = self.link().map(Into::into);
            }
            (ElementState::Released, MouseButton::Left) => {
                let pressed = self.pressed_link.take();
                let href = self.link().filter(|href| pressed.as_deref() == Some(*href));
                let loaded = self.loaded.as_ref();
                if let Some(url) = href.and_then(|href| loaded?.resolve(href)) {
                    self.go(url);
                }
            }
            (ElementState::Pressed, MouseButton::Back) => self.travel(false),
            (ElementState::Pressed, MouseButton::Forward) => self.travel(true),
            _ => {}
        }
    }

    fn draw(&mut self) -> Result<(), softbuffer::SoftBufferError> {
        let Some((window, surface)) = &mut self.window else {
            return Ok(());
        };
        let size = window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        surface.resize(width, height)?;
        let mut buffer = surface.buffer_mut()?;
        match &self.page {
            Some(page) => {
                let mut canvas = Canvas {
                    pixels: &mut buffer,
                    width: size.width as usize,
                    height: size.height as usize,
                };
                let scale = window.scale_factor() as f32;
                paint(page, &self.fonts, self.scroll, scale, &mut canvas);
            }
            None => buffer.fill(0x00ff_ffff),
        }
        buffer.present()
    }

    fn create(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title("Fang")
            .with_inner_size(LogicalSize::new(1000.0, 700.0));
        let window = Rc::new(events.create_window(attributes)?);
        let context = softbuffer::Context::new(window.clone())?;
        let surface = Surface::new(&context, window.clone())?;
        self.window = Some((window, surface));
        self.open();
        Ok(())
    }
}

impl ApplicationHandler<Finished> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(error) = self.create(events)
        {
            self.error = Some(error);
            events.exit();
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, Finished(request, loaded): Finished) {
        if request != self.request {
            return;
        }
        if let Some((window, _)) = &self.window {
            let title = match loaded.title.as_str() {
                "" => loaded.url.as_str(),
                title => title,
            };
            window.set_title(&format!("{title} - Fang"));
        }
        // Redirects should not come back when going back in the history.
        self.history[self.at] = loaded.url.clone();
        self.loaded = Some(loaded);
        self.scroll = 0.0;
        self.relayout();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.relayout(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                self.key(event.logical_key);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let step = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * WHEEL_STEP,
                    MouseScrollDelta::PixelDelta(PhysicalPosition { y, .. }) => y as f32,
                };
                self.scroll_to(self.scroll - step);
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some((window, _)) = &self.window {
                    let position = position.to_logical(window.scale_factor());
                    self.mouse = (position.x, position.y);
                    let cursor = match self.link() {
                        Some(_) => CursorIcon::Pointer,
                        None => CursorIcon::Default,
                    };
                    window.set_cursor(cursor);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse_button(state, button),
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error.into());
                    events.exit();
                }
            }
            _ => {}
        }
    }
}
