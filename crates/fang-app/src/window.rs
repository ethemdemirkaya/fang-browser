//! The window: passes on what Windows says to the app, and puts its picture on the screen.

use crate::app::{App, Bounds, Button, Event, Part, SendEvent, wait_for_screen};

use crate::profile::Profile;
use fang_net::Url;
use fang_paint::Canvas;
use std::error::Error;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::platform::windows::WindowAttributesExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowId};

/// Logical pixels per wheel step, for touchpads that report pixels.
const WHEEL_STEP: f32 = 100.0;
/// Time between two pictures of the turning sign of loading tabs.
const SPIN_STEP: Duration = Duration::from_millis(33);

/// The window waits this long for new pixels, so that scrolling is smooth. After that it shows
/// the old ones and goes on.
const PAINT_TIME: Duration = Duration::from_millis(50);

type Surface = softbuffer::Surface<Rc<Window>, Rc<Window>>;

struct Shell {
    app: App,
    surface: Option<Surface>,
    next_spin: Instant,
    error: Option<Box<dyn Error>>,
}

/// The event loop, which has to exist before anything can send events to it.
pub struct Events(EventLoop<Event>);

impl Events {
    pub fn new() -> Result<Self, Box<dyn Error>> {
        Ok(Self(EventLoop::with_user_event().build()?))
    }

    pub fn sender(&self) -> SendEvent {
        // The proxy can move to other threads, but only one at a time may use it.
        let proxy = Mutex::new(self.0.create_proxy());
        Arc::new(move |event| {
            if let Ok(proxy) = proxy.lock() {
                // Sending only fails when the window is already closed.
                let _ = proxy.send_event(event);
            }
        })
    }

    /// Opens the window and runs until it is closed.
    pub fn run(self, profile: Profile, url: Option<Url>) -> Result<(), Box<dyn Error>> {
        let mut shell = Shell {
            app: App::new(profile, url, self.sender()),
            surface: None,
            next_spin: Instant::now(),
            error: None,
        };
        shell.app.renew_filters();
        self.0.run_app(&mut shell)?;
        shell.error.map_or(Ok(()), Err)
    }
}

/// Whether enough of a window can be seen to move it with the mouse.
fn is_visible(bounds: Bounds, events: &ActiveEventLoop) -> bool {
    events.available_monitors().any(|monitor| {
        let (at, size) = (monitor.position(), monitor.size());
        let right = (bounds.x + bounds.width as i32).min(at.x + size.width as i32);
        let left = bounds.x.max(at.x);
        right - left >= 100 && bounds.y >= at.y - 10 && bounds.y < at.y + size.height as i32 - 50
    })
}

impl Shell {
    fn create(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let mut attributes = Window::default_attributes()
            .with_title("Fang")
            .with_inner_size(LogicalSize::new(1100.0, 750.0))
            .with_min_inner_size(LogicalSize::new(400.0, 200.0))
            .with_decorations(false)
            .with_undecorated_shadow(true)
            .with_window_icon(icon());
        if let Some(bounds) = self.app.bounds
            && bounds.width > 0
            && is_visible(bounds, events)
        {
            attributes = attributes
                .with_position(PhysicalPosition::new(bounds.x, bounds.y))
                .with_inner_size(PhysicalSize::new(bounds.width, bounds.height))
                .with_maximized(bounds.maximized);
        }
        let window = Rc::new(events.create_window(attributes)?);
        let context = softbuffer::Context::new(window.clone())?;
        self.surface = Some(Surface::new(&context, window.clone())?);
        window.set_ime_allowed(true);
        if self.app.is_private()
            && let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw())
        {
            crate::private::mark(handle.hwnd.get() as _);
        }
        self.app.window = Some(window);
        self.app.read_animations();
        self.app.name_window();
        self.app.window_changed();
        Ok(())
    }

    /// Draws what is due, and asks for the next picture while something moves.
    fn draw(&mut self) -> Result<(), softbuffer::SoftBufferError> {
        // Windows can also ask on its own, and then for everything.
        let due = self.app.take_due().unwrap_or(Part::All);
        let now = Instant::now();
        let again = self.app.animate(now);
        // Going on with a movement can ask for more, but this picture shows that already.
        let due = due.and(self.app.take_due());
        if due != Part::Top {
            self.app.prepare(PAINT_TIME);
        }
        if !self.draw_part(due)? {
            if due == Part::Top {
                self.app.prepare(PAINT_TIME);
            }
            self.draw_all(now)?;
        }
        if let Some(part) = again {
            wait_for_screen();
            self.app.ask_again(part);
        }
        Ok(())
    }

    fn draw_all(&mut self, now: Instant) -> Result<(), softbuffer::SoftBufferError> {
        let (Some(window), Some(surface)) = (self.app.window.clone(), &mut self.surface) else {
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
        let scale = window.scale_factor() as f32;
        let gone = self.app.wants_old_window();
        if self.app.wants_old_page() && buffer.age() == 1 {
            let top = (self.app.top() * scale).round() as usize * size.width as usize;
            let old = buffer.get(top..).unwrap_or_default().to_vec();
            self.app.keep_page(old, now);
            self.app.ask_again(Part::All);
        } else if gone && buffer.age() == 1 {
            self.app.keep_window(buffer.to_vec(), now);
            self.app.ask_again(Part::All);
        }
        let mut canvas = Canvas {
            pixels: &mut buffer,
            width: width.get() as usize,
            height: height.get() as usize,
        };
        self.app.take_fresh();
        self.app.draw(&mut canvas, scale);
        window.pre_present_notify();
        buffer.present()
    }

    /// Draws only the tabs and the toolbar, or only the page, so turning signs and scrolling
    /// cost less. Returns `false` if everything has to be drawn.
    fn draw_part(&mut self, part: Part) -> Result<bool, softbuffer::SoftBufferError> {
        let (Some(window), Some(surface)) = (&self.app.window, &mut self.surface) else {
            return Ok(true);
        };
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let top = ((self.app.chrome_height() * scale).round() as u32).min(size.height);
        let (start, height) = match part {
            Part::Top => (0, top),
            Part::Page | Part::Pixels => (top, size.height - top),
            Part::All => return Ok(false),
        };
        let (Some(columns), Some(rows), Some(all)) = (
            NonZeroU32::new(size.width),
            NonZeroU32::new(height),
            NonZeroU32::new(size.height),
        ) else {
            return Ok(part == Part::Top);
        };
        // Before the first picture, the surface has no size yet.
        surface.resize(columns, all)?;
        let mut buffer = surface.buffer_mut()?;
        let width = size.width as usize;
        // Without the last picture, everything is needed.
        if !self.app.chrome_shown()
            || self.app.is_covered()
            || (part != Part::Top && !self.app.shows_same_page())
            || buffer.age() != 1
            || buffer.len() != width * size.height as usize
        {
            return Ok(false);
        }
        // The rest of the page stays as it is.
        let fresh = match part {
            Part::Top => None,
            _ => self.app.take_fresh(),
        };
        if part == Part::Pixels {
            let Some(area) = fresh else {
                return Ok(true);
            };
            let columns = area.x.min(size.width)..(area.x + area.width).min(size.width);
            let rows = area.y.min(height)..(area.y + area.height).min(height);
            let (width, height) = (columns.len() as u32, rows.len() as u32);
            let (Some(part_width), Some(part_height)) =
                (NonZeroU32::new(width), NonZeroU32::new(height))
            else {
                return Ok(true);
            };
            let mut pixels = vec![0; columns.len() * rows.len()];
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width: columns.len(),
                height: rows.len(),
            };
            let corner = (columns.start, rows.start);
            let page = (size.width as usize, scale);
            if !self.app.draw_pixels(&mut canvas, corner, page) {
                return Ok(false);
            }
            let first = (start + rows.start) as usize * size.width as usize;
            let lines = buffer[first..].chunks_mut(size.width as usize);
            for (line, part) in lines.zip(pixels.chunks(columns.len())) {
                line[columns.start as usize..columns.end as usize].copy_from_slice(part);
            }
            buffer.present_with_damage(&[softbuffer::Rect {
                x: columns.start,
                y: start + rows.start,
                width: part_width,
                height: part_height,
            }])?;
            return Ok(true);
        }
        let start_pixel = start as usize * width;
        let mut canvas = Canvas {
            pixels: &mut buffer[start_pixel..start_pixel + height as usize * width],
            width,
            height: height as usize,
        };
        if part == Part::Page {
            self.app.draw_page(&mut canvas, scale);
        } else {
            self.app.draw_top(&mut canvas, scale);
        }
        buffer.present_with_damage(&[softbuffer::Rect {
            x: 0,
            y: start,
            width: columns,
            height: rows,
        }])?;
        Ok(true)
    }

    /// Has to follow every event: an exit from `about_to_wait` only works after the next one.
    fn quit_if_wanted(&self, events: &ActiveEventLoop) {
        if self.app.wants_to_quit() {
            events.exit();
        }
    }

    /// Turns the sign of loading tabs. Returns when to do it again, if one is visible.
    fn spin(&mut self) -> Option<Instant> {
        if !self.app.shows_loading() {
            return None;
        }
        let now = Instant::now();
        if now >= self.next_spin {
            self.next_spin = now + SPIN_STEP;
            self.app.ask_again(Part::Top);
        }
        Some(self.next_spin)
    }
}

/// The logo for the title bar and task switcher. The window also works without it.
fn icon() -> Option<Icon> {
    let bytes = include_bytes!("../../../assets/brand/icon.png");
    let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes[..]))
        .read_info()
        .ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    Icon::from_rgba(pixels, info.width, info.height).ok()
}

impl ApplicationHandler<Event> for Shell {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.app.window.is_none()
            && let Err(error) = self.create(events)
        {
            self.error = Some(error);
            events.exit();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        self.app.event(event);
        self.quit_if_wanted(events);
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        self.app.tick();
        // Without a loading tab or something to save, nothing wakes the browser up.
        let next = self.spin().into_iter().chain(self.app.next_tick());
        events.set_control_flow(match next.min() {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // Saving takes a moment, which nobody has to watch.
        if let Some(window) = &self.app.window {
            window.set_visible(false);
        }
        self.app.finish();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let app = &mut self.app;
        match event {
            WindowEvent::CloseRequested => app.ask_to_quit(),
            WindowEvent::Resized(size) if size.width > 0 => app.window_changed(),
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                app.window_changed();
            }
            WindowEvent::ModifiersChanged(modifiers) => app.modifiers_changed(modifiers.state()),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                app.key(&event.logical_key, event.text.as_deref());
            }
            WindowEvent::Ime(Ime::Commit(text)) => app.commit_text(&text),
            WindowEvent::MouseWheel { delta, .. } => app.wheel(match delta {
                MouseScrollDelta::LineDelta(_, y) => y,
                MouseScrollDelta::PixelDelta(PhysicalPosition { y, .. }) => y as f32 / WHEEL_STEP,
            }),
            WindowEvent::CursorMoved { position, .. } => {
                let scale = app.window.as_ref().map_or(1.0, |w| w.scale_factor());
                let position = position.to_logical(scale);
                app.mouse_moved(position.x, position.y);
            }
            WindowEvent::CursorLeft { .. } => app.mouse_left(),
            WindowEvent::Focused(true) => app.focused(),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Middle => Button::Middle,
                    MouseButton::Right => Button::Right,
                    MouseButton::Back => Button::Back,
                    MouseButton::Forward => Button::Forward,
                    MouseButton::Other(_) => return,
                };
                match state {
                    ElementState::Pressed => app.mouse_down(button),
                    ElementState::Released if button == Button::Left => app.mouse_up(),
                    ElementState::Released => {}
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error.into());
                    events.exit();
                }
            }
            _ => {}
        }
        self.quit_if_wanted(events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_an_icon() {
        assert!(icon().is_some());
    }
}
