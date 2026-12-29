//! Screen images from PipeWire. The stream runs on its own thread and keeps
//! only the newest frame of each screen.

use super::system;
use crate::{Error, Frame, Result, Size};
use pipewire as pw;
use pw::{
    properties::properties,
    spa::{
        self,
        param::{
            format::{FormatProperties, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{Pod, property},
        utils::{Direction, Fraction, Rectangle},
    },
};
use std::{
    os::fd::OwnedFd,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::JoinHandle,
    time::Duration,
};

#[derive(Default)]
struct Raw {
    size: Option<Size>,
    /// Four bytes per pixel, in the stream's own colour order.
    pixels: Vec<u8>,
    blue_first: bool,
    sequence: u64,
    ended: bool,
}

#[derive(Default)]
struct Slot {
    raw: Mutex<Raw>,
    changed: Condvar,
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, Raw> {
        self.raw.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self) {
        self.lock().ended = true;
        self.changed.notify_all();
    }
}

pub struct Capture {
    slots: Vec<Arc<Slot>>,
    stop: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// Starts one stream per PipeWire node.
    pub fn start(remote: OwnedFd, nodes: Vec<u32>) -> Result<Self> {
        let slots: Vec<Arc<Slot>> = nodes.iter().map(|_| Arc::default()).collect();
        let (stop, stopped) = pw::channel::channel();
        let targets: Vec<_> = nodes.into_iter().zip(slots.iter().cloned()).collect();
        let thread = std::thread::Builder::new()
            .name("handfast-capture".into())
            .spawn(move || {
                let slots: Vec<_> = targets.iter().map(|(_, slot)| slot.clone()).collect();
                // Waiting callers see the end of the stream as `SessionClosed`.
                let _ = run(remote, targets, stopped);
                slots.iter().for_each(|slot| slot.end());
            })
            .map_err(|error| system("could not start the capture thread", error))?;
        Ok(Self {
            slots,
            stop,
            thread: Some(thread),
        })
    }

    pub fn frame(&self, screen: usize, after: Option<u64>, timeout: Duration) -> Result<Frame> {
        let slot = self
            .slots
            .get(screen)
            .ok_or(Error::Missing("that screen"))?;
        let after = after.unwrap_or(0);
        let (raw, _) = slot
            .changed
            .wait_timeout_while(slot.lock(), timeout, |raw| {
                !raw.ended && raw.sequence <= after
            })
            .unwrap_or_else(PoisonError::into_inner);
        if raw.ended {
            return Err(Error::SessionClosed);
        }
        let size = raw.size.filter(|_| raw.sequence > after);
        let size = size.ok_or(Error::NoFrame)?;
        let mut rgba = raw.pixels.clone();
        let (blue_first, sequence) = (raw.blue_first, raw.sequence);
        drop(raw);
        for pixel in rgba.as_chunks_mut::<4>().0 {
            if blue_first {
                pixel.swap(0, 2);
            }
            pixel[3] = 255;
        }
        Ok(Frame {
            size,
            rgba,
            sequence,
        })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    remote: OwnedFd,
    targets: Vec<(u32, Arc<Slot>)>,
    stopped: pw::channel::Receiver<()>,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(remote, None)?;
    let quit = main_loop.clone();
    let _stop = stopped.attach(main_loop.loop_(), move |()| quit.quit());
    let format = wanted_format()?;

    let mut streams = Vec::new();
    for (node, slot) in targets {
        let stream = pw::stream::StreamBox::new(
            &core,
            "handfast",
            properties! {
                *pw::keys::MEDIA_TYPE => "Video",
                *pw::keys::MEDIA_CATEGORY => "Capture",
                *pw::keys::MEDIA_ROLE => "Screen",
            },
        )?;
        let ended = slot.clone();
        let listener = stream
            .add_local_listener_with_user_data(VideoInfoRaw::default())
            .state_changed(move |_, _, _, state| {
                use pw::stream::StreamState;
                if matches!(state, StreamState::Error(_) | StreamState::Unconnected) {
                    ended.end();
                }
            })
            .param_changed(|_, info, id, param| {
                if let Some(param) = param
                    && id == spa::param::ParamType::Format.as_raw()
                {
                    // A format that does not parse leaves no usable size, and
                    // `store` then skips the frames.
                    let _ = info.parse(param);
                }
            })
            .process(move |stream, info| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let (offset, stride) = (data.chunk().offset(), data.chunk().stride());
                // Empty buffers only carry cursor updates.
                if data.chunk().size() == 0 {
                    return;
                }
                if let Some(bytes) = data.data() {
                    store(&slot, info, bytes, offset as usize, stride);
                }
            })
            .register()?;
        let mut params = [Pod::from_bytes(&format).ok_or("invalid format")?];
        stream.connect(
            Direction::Input,
            Some(node),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )?;
        streams.push((stream, listener));
    }
    main_loop.run();
    Ok(())
}

fn store(slot: &Slot, info: &VideoInfoRaw, bytes: &[u8], offset: usize, stride: i32) {
    let size = Size {
        width: info.size().width,
        height: info.size().height,
    };
    let row = size.width as usize * 4;
    let Ok(stride) = usize::try_from(stride) else {
        return;
    };
    if row == 0 || size.height == 0 || stride < row {
        return;
    }
    let needed = stride * (size.height as usize - 1) + row;
    let Some(bytes) = bytes.get(offset..).and_then(|bytes| bytes.get(..needed)) else {
        return;
    };
    let mut raw = slot.lock();
    raw.pixels.clear();
    for line in bytes.chunks(stride) {
        raw.pixels.extend_from_slice(&line[..row]);
    }
    raw.size = Some(size);
    raw.blue_first = matches!(info.format(), VideoFormat::BGRx | VideoFormat::BGRA);
    raw.sequence += 1;
    drop(raw);
    slot.changed.notify_all();
}

/// Asks for 32-bit colour in shared memory at up to 30 frames a second.
fn wanted_format() -> std::result::Result<Vec<u8>, Box<dyn std::error::Error>> {
    let size = |width, height| Rectangle { width, height };
    let rate = |num| Fraction { num, denom: 1 };
    let object = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        property!(FormatProperties::MediaType, Id, MediaType::Video),
        property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            size(1920, 1080),
            size(1, 1),
            size(16384, 16384)
        ),
        property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            rate(30),
            rate(0),
            rate(30)
        ),
    );
    let (cursor, _) = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(object),
    )?;
    Ok(cursor.into_inner())
}
