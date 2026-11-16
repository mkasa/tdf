use core::fmt::Display;
use std::{
	cell::RefCell,
	fmt::Write as _,
	io::{Cursor, Write},
	num::NonZeroU32,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH}
};

use crossterm::{
	cursor::MoveTo,
	event::{Event, EventStream, KeyModifiers},
	execute,
	terminal::{disable_raw_mode, enable_raw_mode}
};
use futures_util::stream::StreamExt as _;
use image::DynamicImage;
use kittage::{
	AsyncInputReader, ImageDimensions, ImageId, NumberOrId, PixelFormat, Verbosity,
	action::Action,
	delete::{ClearOrDelete, DeleteConfig, WhichToDelete},
	display::{CursorMovementPolicy, DisplayConfig, DisplayLocation},
	error::TransmitError,
	event_stream::InputErr,
	image::Image,
	medium::Medium
};
use ratatui::layout::Position;
use smallvec::SmallVec;

use crate::converter::MaybeTransferred;

/// Diacritical marks for row/column encoding in Kitty unicode placeholders.
/// From Kitty's gen/rowcolumn-diacritics.txt (256 combining marks, class 230).
#[rustfmt::skip]
static DIACRITICS: [char; 256] = [
	'\u{0305}', '\u{030D}', '\u{030E}', '\u{0310}', '\u{0312}', '\u{033D}', '\u{033E}', '\u{033F}',
	'\u{0346}', '\u{034A}', '\u{034B}', '\u{034C}', '\u{0350}', '\u{0351}', '\u{0352}', '\u{0357}',
	'\u{035B}', '\u{0363}', '\u{0364}', '\u{0365}', '\u{0366}', '\u{0367}', '\u{0368}', '\u{0369}',
	'\u{036A}', '\u{036B}', '\u{036C}', '\u{036D}', '\u{036E}', '\u{036F}', '\u{0483}', '\u{0484}',
	'\u{0485}', '\u{0486}', '\u{0487}', '\u{0592}', '\u{0593}', '\u{0594}', '\u{0595}', '\u{0597}',
	'\u{0598}', '\u{0599}', '\u{059C}', '\u{059D}', '\u{059E}', '\u{059F}', '\u{05A0}', '\u{05A1}',
	'\u{05A8}', '\u{05A9}', '\u{05AB}', '\u{05AC}', '\u{05AF}', '\u{05C4}', '\u{0610}', '\u{0611}',
	'\u{0612}', '\u{0613}', '\u{0614}', '\u{0615}', '\u{0616}', '\u{0617}', '\u{0657}', '\u{0658}',
	'\u{0659}', '\u{065A}', '\u{065B}', '\u{065D}', '\u{065E}', '\u{06D6}', '\u{06D7}', '\u{06D8}',
	'\u{06D9}', '\u{06DA}', '\u{06DB}', '\u{06DC}', '\u{06DF}', '\u{06E0}', '\u{06E1}', '\u{06E2}',
	'\u{06E4}', '\u{06E7}', '\u{06E8}', '\u{06EB}', '\u{06EC}', '\u{0730}', '\u{0732}', '\u{0733}',
	'\u{0735}', '\u{0736}', '\u{073A}', '\u{073D}', '\u{073F}', '\u{0740}', '\u{0741}', '\u{0743}',
	'\u{0745}', '\u{0747}', '\u{0749}', '\u{074A}', '\u{07EB}', '\u{07EC}', '\u{07ED}', '\u{07EE}',
	'\u{07EF}', '\u{07F0}', '\u{07F1}', '\u{07F3}', '\u{0816}', '\u{0817}', '\u{0818}', '\u{0819}',
	'\u{081B}', '\u{081C}', '\u{081D}', '\u{081E}', '\u{081F}', '\u{0820}', '\u{0821}', '\u{0822}',
	'\u{0823}', '\u{0825}', '\u{0826}', '\u{0827}', '\u{0829}', '\u{082A}', '\u{082B}', '\u{082C}',
	'\u{082D}', '\u{0951}', '\u{0953}', '\u{0954}', '\u{0F82}', '\u{0F83}', '\u{0F86}', '\u{0F87}',
	'\u{135D}', '\u{135E}', '\u{135F}', '\u{17DD}', '\u{193A}', '\u{1A17}', '\u{1A75}', '\u{1A76}',
	'\u{1A77}', '\u{1A78}', '\u{1A79}', '\u{1A7A}', '\u{1A7B}', '\u{1A7C}', '\u{1B6B}', '\u{1B6D}',
	'\u{1B6E}', '\u{1B6F}', '\u{1B70}', '\u{1B71}', '\u{1B72}', '\u{1B73}', '\u{1CD0}', '\u{1CD1}',
	'\u{1CD2}', '\u{1CDA}', '\u{1CDB}', '\u{1CE0}', '\u{1DC0}', '\u{1DC1}', '\u{1DC3}', '\u{1DC4}',
	'\u{1DC5}', '\u{1DC6}', '\u{1DC7}', '\u{1DC8}', '\u{1DC9}', '\u{1DCB}', '\u{1DCC}', '\u{1DD1}',
	'\u{1DD2}', '\u{1DD3}', '\u{1DD4}', '\u{1DD5}', '\u{1DD6}', '\u{1DD7}', '\u{1DD8}', '\u{1DD9}',
	'\u{1DDA}', '\u{1DDB}', '\u{1DDC}', '\u{1DDD}', '\u{1DDE}', '\u{1DDF}', '\u{1DE0}', '\u{1DE1}',
	'\u{1DE2}', '\u{1DE3}', '\u{1DE4}', '\u{1DE5}', '\u{1DE6}', '\u{1DFE}', '\u{20D0}', '\u{20D1}',
	'\u{20D4}', '\u{20D5}', '\u{20D6}', '\u{20D7}', '\u{20DB}', '\u{20DC}', '\u{20E1}', '\u{20E7}',
	'\u{20E9}', '\u{20F0}', '\u{2CEF}', '\u{2CF0}', '\u{2CF1}', '\u{2DE0}', '\u{2DE1}', '\u{2DE2}',
	'\u{2DE3}', '\u{2DE4}', '\u{2DE5}', '\u{2DE6}', '\u{2DE7}', '\u{2DE8}', '\u{2DE9}', '\u{2DEA}',
	'\u{2DEB}', '\u{2DEC}', '\u{2DED}', '\u{2DEE}', '\u{2DEF}', '\u{2DF0}', '\u{2DF1}', '\u{2DF2}',
	'\u{2DF3}', '\u{2DF4}', '\u{2DF5}', '\u{2DF6}', '\u{2DF7}', '\u{2DF8}', '\u{2DF9}', '\u{2DFA}',
	'\u{2DFB}', '\u{2DFC}', '\u{2DFD}', '\u{2DFE}', '\u{2DFF}', '\u{A66F}', '\u{A67C}', '\u{A67D}',
	'\u{A6F0}', '\u{A6F1}', '\u{A8E0}', '\u{A8E1}', '\u{A8E2}', '\u{A8E3}', '\u{A8E4}', '\u{A8E5}',
];

pub struct KittyReadyToDisplay<'tui> {
	pub img: KittyImage<'tui>,
	pub page_num: usize,
	pub pos: Position,
	pub display_loc: DisplayLocation,
	pub cell_w: u16,
	pub cell_h: u16
}

pub enum KittyImage<'tui> {
	Cached(&'tui mut MaybeTransferred),
	Dynamic(DynamicImage)
}

pub enum KittyDisplay<'tui> {
	NoChange,
	ClearImages,
	DisplayImages(Vec<KittyReadyToDisplay<'tui>>)
}

/// Wraps a writer to send output through tmux DCS passthrough sequences.
/// Each write-to-flush cycle is wrapped in `\x1bPtmux;...\x1b\\` with ESC bytes doubled.
struct TmuxPassthroughWriter<W: Write> {
	w: W,
	active: bool
}

impl<W: Write> TmuxPassthroughWriter<W> {
	fn new(w: W) -> Self {
		Self { w, active: false }
	}
}

impl<W: Write> Write for TmuxPassthroughWriter<W> {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		if !self.active {
			self.w.write_all(b"\x1bPtmux;")?;
			self.active = true;
		}
		for &byte in buf {
			if byte == 0x1b {
				self.w.write_all(&[0x1b, 0x1b])?;
			} else {
				self.w.write_all(&[byte])?;
			}
		}
		Ok(buf.len())
	}

	fn flush(&mut self) -> std::io::Result<()> {
		if self.active {
			self.w.write_all(b"\x1b\\")?;
			self.active = false;
		}
		self.w.flush()
	}
}

pub struct DbgWriter<W: Write> {
	w: W,
	#[cfg(debug_assertions)]
	buf: String
}

impl<W: Write> Write for DbgWriter<W> {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		#[cfg(debug_assertions)]
		{
			if let Ok(s) = std::str::from_utf8(buf) {
				self.buf.push_str(s);
			}
		}
		self.w.write(buf)
	}

	fn flush(&mut self) -> std::io::Result<()> {
		#[cfg(debug_assertions)]
		{
			log::debug!("Writing to kitty: {:?}", self.buf);
			self.buf.clear();
		}
		self.w.flush()
	}
}

/// The bytes that we most recently wrote to the terminal for some kitty graphics command, kept
/// around so that the command can be sent again if it seems to have gotten lost. See
/// [`ResponseReader`].
#[derive(Default)]
struct SentCommand {
	bytes: Vec<u8>,
	// Set if the command was too big to be worth keeping (and re-sending)
	too_big: bool,
	// Set if we did end up sending the command more than once
	resent: bool
}

impl SentCommand {
	// Anything bigger than this contains the image data itself, which is slow to send, so a slow
	// response doesn't mean it got lost. Commands that only refer to an image (by id or by the
	// name of the shared memory it lives in) are far smaller than this.
	const MAX_LEN: usize = 4096;
}

/// Passes everything through to `w`, and takes note of it in `sent`.
struct RecordingWriter<'sent, W: Write> {
	w: W,
	sent: &'sent RefCell<SentCommand>
}

impl<W: Write> Write for RecordingWriter<'_, W> {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		let written = self.w.write(buf)?;

		let mut sent = self.sent.borrow_mut();
		if !sent.too_big {
			if sent.bytes.len() + written > SentCommand::MAX_LEN {
				sent.too_big = true;
				sent.bytes = Vec::new();
			} else {
				sent.bytes.extend_from_slice(&buf[..written]);
			}
		}

		Ok(written)
	}

	fn flush(&mut self) -> std::io::Result<()> {
		self.w.flush()
	}
}

/// How long to wait for the response to a command sent through tmux before sending it again.
/// Responses normally show up within a few milliseconds.
const TMUX_RESEND_AFTER: Duration = Duration::from_millis(200);

/// Reads the terminal's responses to our kitty graphics commands out of the stream of input
/// events. This does the same thing as kittage's implementation of [`AsyncInputReader`] for
/// [`EventStream`], with a few differences:
///
/// - If given the command that the response is for (through `resend`), it sends that command
///   again whenever no response has started to show up for [`TMUX_RESEND_AFTER`]. This is for
///   tmux, which silently throws away the commands we pass through it while the outer terminal is
///   still busy catching up on a lot of output (such as right after we draw a whole page worth of
///   placeholders). Since the terminal never sees those, it never responds, and the only thing we
///   can do about it is to say it again.
/// - Keys that are pressed while we're waiting for a response to start aren't mixed into it.
/// - It logs what it saw, since this whole thing is otherwise very hard to debug.
struct ResponseReader<'a> {
	stream: &'a mut EventStream,
	resend: Option<&'a RefCell<SentCommand>>
}

impl AsyncInputReader for ResponseReader<'_> {
	type Error = InputErr;

	async fn read_esc_delimited_str_with_timeout(
		&mut self,
		buf: &mut String,
		timeout: Duration
	) -> Result<(), Self::Error> {
		let start = Instant::now();
		let deadline = start + timeout;
		let resend = self.resend.filter(|sent| !sent.borrow().too_big);
		let mut next_resend = start + TMUX_RESEND_AFTER;

		let mut seen = Vec::new();
		let mut found_one_esc = false;

		let res = loop {
			let now = Instant::now();
			// Once a response has started coming in, the command clearly made it through
			let wait_until = match resend {
				Some(_) if !found_one_esc => deadline.min(next_resend),
				_ => deadline
			};

			let ev = match tokio::time::timeout(
				wait_until.saturating_duration_since(now),
				self.stream.next()
			)
			.await
			{
				// we're done reading from input
				Ok(None) => break Ok(()),
				Ok(Some(Err(e))) => break Err(InputErr::IO(e)),
				Ok(Some(Ok(ev))) => ev,
				Err(elapsed) => match resend {
					Some(sent) if !found_one_esc && Instant::now() < deadline => {
						log::debug!(
							"no kitty response after {:?}; sending the command again",
							start.elapsed()
						);

						let mut sent = sent.borrow_mut();
						sent.resent = true;
						let mut stdout = std::io::stdout().lock();
						if let Err(e) = stdout.write_all(&sent.bytes).and_then(|()| stdout.flush())
						{
							break Err(InputErr::IO(e));
						}

						next_resend = Instant::now() + TMUX_RESEND_AFTER;
						continue;
					}
					_ => break Err(InputErr::Timeout(elapsed))
				}
			};

			if log::log_enabled!(log::Level::Debug) {
				seen.push(format!("{ev:?}"));
			}

			match ev {
				Event::Key(k) =>
					if let Some(c) = k.code.as_char() {
						let is_esc = k.modifiers.contains(KeyModifiers::ALT);
						if is_esc && found_one_esc {
							break Ok(());
						}
						found_one_esc |= is_esc;

						// Anything from before the response starts is just somebody typing
						if found_one_esc {
							buf.push(c);
						}
					},
				Event::Paste(s) => match s.split_once('\x1b') {
					Some((before, _)) => {
						buf.push_str(before);
						break Ok(());
					}
					None => buf.push_str(&s)
				},
				// Anything else isn't part of a response, so there's nothing to do with it
				_ => ()
			}
		};

		match &res {
			Ok(()) => log::debug!("got kitty response {buf:?} after {:?}", start.elapsed()),
			Err(e) => log::debug!(
				"failed to get kitty response ({e}); had {buf:?} so far, from events {seen:#?}"
			)
		}

		res
	}
}

pub async fn run_action<'es>(
	action: Action<'_, '_>,
	ev_stream: &'es mut EventStream,
	tmux_offset: Option<(u16, u16)>
) -> Result<Option<ImageId>, TransmitError<<&'es mut EventStream as AsyncInputReader>::Error>> {
	if tmux_offset.is_some() {
		let sent = RefCell::new(SentCommand::default());
		let writer = DbgWriter {
			w: TmuxPassthroughWriter::new(RecordingWriter {
				w: std::io::stdout().lock(),
				sent: &sent
			}),
			#[cfg(debug_assertions)]
			buf: String::new()
		};

		let res = action
			.execute_async(writer, ResponseReader {
				stream: &mut *ev_stream,
				resend: Some(&sent)
			})
			.await
			.map(|(_, i)| i);

		if sent.borrow().resent {
			// If the first one of these was only slow to be answered instead of lost, then
			// there's another response on its way. We can't let that be interpreted as a bunch
			// of key presses, so give it a moment to show up and throw it away.
			let mut late_response = String::new();
			_ = ResponseReader {
				stream: ev_stream,
				resend: None
			}
			.read_esc_delimited_str_with_timeout(&mut late_response, Duration::from_millis(50))
			.await;
		}

		res
	} else {
		let writer = DbgWriter {
			w: std::io::stdout().lock(),
			#[cfg(debug_assertions)]
			buf: String::new()
		};
		action
			.execute_async(writer, ResponseReader {
				stream: ev_stream,
				resend: None
			})
			.await
			.map(|(_, i)| i)
	}
}

fn write_action_without_response(
	action: &Action<'_, '_>,
	tmux_offset: Option<(u16, u16)>
) -> std::io::Result<()> {
	if tmux_offset.is_some() {
		let writer = DbgWriter {
			w: TmuxPassthroughWriter::new(std::io::stdout().lock()),
			#[cfg(debug_assertions)]
			buf: String::new()
		};
		action
			.write_transmit_to(writer, Verbosity::Silent)
			.map(|_| ())
	} else {
		let writer = DbgWriter {
			w: std::io::stdout().lock(),
			#[cfg(debug_assertions)]
			buf: String::new()
		};
		action
			.write_transmit_to(writer, Verbosity::Silent)
			.map(|_| ())
	}
}

pub async fn do_shms_work(ev_stream: &mut EventStream, tmux_offset: Option<(u16, u16)>) -> bool {
	let img = DynamicImage::new_rgb8(1, 1);
	let pid = std::process::id();

	#[cfg(unix)]
	let shm_name = format!("/tdf_test_{pid}");
	#[cfg(windows)]
	let shm_name = format!("tdf_test_{pid}");

	#[cfg(unix)]
	let shm_name = &*shm_name;

	let Ok(mut k_img) = kittage::image::Image::shm_from(img, shm_name) else {
		return false;
	};

	// apparently the terminal won't respond to queries unless they have an Id instead of a number
	k_img.num_or_id = NumberOrId::Id(NonZeroU32::new(u32::MAX).unwrap());

	enable_raw_mode().unwrap();

	let res = run_action(Action::Query(&k_img), ev_stream, tmux_offset).await;

	disable_raw_mode().unwrap();

	res.is_ok()
}

/// Like `run_action`, but first positions the cursor. When in tmux, the MoveTo and the Kitty
/// command share a single DCS passthrough sequence so tmux can't reset the cursor in between.
async fn run_action_at<'es>(
	action: Action<'_, '_>,
	ev_stream: &'es mut EventStream,
	tmux_offset: Option<(u16, u16)>,
	pos: Position
) -> Result<Option<ImageId>, TransmitError<<&'es mut EventStream as AsyncInputReader>::Error>> {
	if let Some((col_off, row_off)) = tmux_offset {
		let mut writer = DbgWriter {
			w: TmuxPassthroughWriter::new(std::io::stdout().lock()),
			#[cfg(debug_assertions)]
			buf: String::new()
		};
		// Write the cursor position into the same DCS passthrough as the Kitty command
		write!(
			writer,
			"\x1b[{};{}H",
			u32::from(pos.y) + u32::from(row_off) + 1,
			u32::from(pos.x) + u32::from(col_off) + 1
		)
		.unwrap();
		action
			.execute_async(writer, ResponseReader {
				stream: ev_stream,
				resend: None
			})
			.await
			.map(|(_, i)| i)
	} else {
		execute!(std::io::stdout(), MoveTo(pos.x, pos.y)).unwrap();
		run_action(action, ev_stream, None).await
	}
}

/// Like [`write_action_without_response`], but first positions the cursor. The non-tmux
/// counterpart of [`run_action_at`] for terminals which never acknowledge these actions.
fn write_action_without_response_at(action: &Action<'_, '_>, pos: Position) -> std::io::Result<()> {
	execute!(std::io::stdout(), MoveTo(pos.x, pos.y))?;
	write_action_without_response(action, None)
}

/// Write unicode placeholder characters for a Kitty image to stdout (tmux's virtual terminal).
/// The image ID is encoded in the 24-bit foreground color; row/column indices are 1:1 with
/// display cells.
fn write_unicode_placeholders(
	stdout: &mut impl Write,
	image_id: u32,
	pos: Position,
	cell_w: u16,
	cell_h: u16
) -> std::io::Result<()> {
	let r = ((image_id >> 16) & 0xFF) as u8;
	let g = ((image_id >> 8) & 0xFF) as u8;
	let b = (image_id & 0xFF) as u8;

	let mut buf = String::new();
	for row in 0..cell_h {
		write!(
			&mut buf,
			"\x1b[{};{}H",
			u32::from(pos.y) + u32::from(row) + 1,
			u32::from(pos.x) + 1
		)
		.expect("writing to String cannot fail");
		write!(&mut buf, "\x1b[38;2;{r};{g};{b}m").expect("writing to String cannot fail");
		let row_diac = DIACRITICS[usize::from(row) % 256];
		for col in 0..cell_w {
			let col_diac = DIACRITICS[usize::from(col) % 256];
			buf.push('\u{10EEEE}');
			buf.push(row_diac);
			buf.push(col_diac);
		}
	}
	buf.push_str("\x1b[0m");
	stdout.write_all(buf.as_bytes())?;
	stdout.flush()
}

fn tmux_display_config(display_loc: DisplayLocation, cell_w: u16, cell_h: u16) -> DisplayConfig {
	let mut config = DisplayConfig {
		location: display_loc,
		cursor_movement: CursorMovementPolicy::DontMove,
		create_virtual_placement: true,
		..DisplayConfig::default()
	};

	if config.location.columns == 0 {
		config.location.columns = cell_w;
	}
	if config.location.rows == 0 {
		config.location.rows = cell_h;
	}

	config
}

type ESTransErr<'es> = TransmitError<<&'es mut EventStream as AsyncInputReader>::Error>;

pub struct DisplayErr<'es> {
	pub failed_pages: SmallVec<[usize; 2]>,
	pub user_facing_err: &'static str,
	pub source: DisplayErrSource<'es>
}

impl<'es> DisplayErr<'es> {
	fn empty(user_facing_err: &'static str, source: ESTransErr<'es>) -> Self {
		Self {
			failed_pages: SmallVec::new(),
			user_facing_err,
			source: DisplayErrSource::Transmission(source)
		}
	}
}

#[derive(Debug)]
pub enum DisplayErrSource<'es> {
	KittageReturnedNoId,
	Transmission(ESTransErr<'es>)
}

impl Display for DisplayErrSource<'_> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::KittageReturnedNoId => write!(
				f,
				"Kittage returned no ID when we asked it to display an image. This is a bug in kittage, please report it."
			),
			Self::Transmission(t) => write!(f, "Error with talking to the terminal: {t}")
		}
	}
}

pub async fn display_kitty_images<'es>(
	display: KittyDisplay<'_>,
	ev_stream: &'es mut EventStream,
	tmux_offset: Option<(u16, u16)>,
	shms_work: bool,
	expect_responses: bool,
	last_z_index: &mut i32,
	// Writes the frame that ratatui has rendered (but not yet written) to the terminal. We take
	// this instead of having the caller do it before calling us because of tmux: there, the
	// placeholder cells *are* the image, so writing the frame erases whatever page is currently
	// shown. If we did that before talking to the terminal about the new images (which can take
	// a while), the page area would sit blank in the meantime and flicker on every page change.
	// So under tmux we only write the frame once the new images are ready to be shown.
	flush_frame: &mut dyn FnMut() -> std::io::Result<()>
) -> Result<(), DisplayErr<'es>> {
	let defer_frame = tmux_offset.is_some() && matches!(display, KittyDisplay::DisplayImages(_));
	if !defer_frame {
		flush_frame().map_err(|e| {
			DisplayErr::empty("Couldn't draw to the terminal", TransmitError::Writing(e))
		})?;
	}
	// Only used under tmux; see above
	let mut placeholders = Vec::new();

	let images = match display {
		KittyDisplay::NoChange => return Ok(()),
		KittyDisplay::ClearImages =>
			return run_action(
				Action::Delete(DeleteConfig {
					effect: ClearOrDelete::Clear,
					which: WhichToDelete::All
				}),
				ev_stream,
				tmux_offset
			)
			.await
			.map_err(|e| DisplayErr::empty("Couldn't clear previous images", e))
			.map(|_: Option<ImageId>| ()),
		KittyDisplay::DisplayImages(imgs) => imgs
	};

	let new_z_index = last_z_index.wrapping_add_unsigned(1);

	let mut err = Ok::<(), (SmallVec<[usize; 2]>, DisplayErrSource<'es>)>(());
	for KittyReadyToDisplay {
		img,
		page_num,
		pos,
		mut display_loc,
		cell_w,
		cell_h
	} in images
	{
		display_loc.z_index = new_z_index;

		let this_err = if tmux_offset.is_some() {
			let config = tmux_display_config(display_loc, cell_w, cell_h);
			match img {
				KittyImage::Cached(image_state) => {
					let image_id = match image_state {
						MaybeTransferred::NotYet(image) => {
							let mut fake_image = Image {
								num_or_id: image.num_or_id,
								format: PixelFormat::Rgb24(
									ImageDimensions {
										width: 0,
										height: 0
									},
									None
								),
								medium: Medium::Direct {
									chunk_size: None,
									data: (&[]).into()
								}
							};
							std::mem::swap(image, &mut fake_image);

							let pid = match fake_image.num_or_id {
								NumberOrId::Id(id) => id,
								NumberOrId::Number(n) => n
							};

							let action = Action::TransmitAndDisplay {
								image: fake_image,
								config,
								placement_id: Some(pid)
							};

							if expect_responses {
								run_action(action, ev_stream, tmux_offset)
									.await
									.map_err(DisplayErrSource::Transmission)
									.and_then(|img_id| {
										img_id
											.inspect(|&id| {
												*image_state = MaybeTransferred::Transferred(id);
											})
											.ok_or(DisplayErrSource::KittageReturnedNoId)
									})
							} else {
								write_action_without_response(&action, tmux_offset)
									.map(|()| {
										*image_state = MaybeTransferred::Transferred(pid);
										pid
									})
									.map_err(|e| {
										DisplayErrSource::Transmission(TransmitError::Writing(e))
									})
							}
						}
						MaybeTransferred::Transferred(image_id) => {
							let action = Action::Display {
								image_id: *image_id,
								placement_id: *image_id,
								config
							};

							if expect_responses {
								run_action(action, ev_stream, tmux_offset)
									.await
									.map(|_: Option<ImageId>| *image_id)
									.map_err(DisplayErrSource::Transmission)
							} else {
								write_action_without_response(&action, tmux_offset)
									.map(|()| *image_id)
									.map_err(|e| {
										DisplayErrSource::Transmission(TransmitError::Writing(e))
									})
							}
						}
					};

					image_id.and_then(|image_id| {
						write_unicode_placeholders(
							&mut placeholders,
							image_id.get(),
							pos,
							cell_w,
							cell_h
						)
						.map_err(|e| DisplayErrSource::Transmission(TransmitError::Writing(e)))
					})
				}
				KittyImage::Dynamic(dynamic) => {
					// Not the ID of the image that the last redraw put on screen, so that it stays
					// visible until the placeholders are switched over to this new one
					let image_id = crate::zoom_image_id(new_z_index & 1 == 1);
					let image = if shms_work {
						let pid = std::process::id();
						let rn = SystemTime::now()
							.duration_since(UNIX_EPOCH)
							.unwrap_or_default()
							.as_nanos() % 1_000_000;

						#[cfg(unix)]
						let shm_name = format!("/tdf_dynamic_{pid}_{rn}_{page_num}");
						#[cfg(windows)]
						let shm_name = format!("tdf_dynamic_{pid}_{rn}_{page_num}");

						#[cfg(unix)]
						let shm_name = &*shm_name;

						Ok(kittage::image::Image::shm_from(dynamic.clone(), shm_name).unwrap_or_else(
							|e| {
								log::debug!(
									"couldn't create shm zoom image for page {page_num}, falling back to direct transfer: {e:?}"
								);
								Image::from(dynamic)
							}
						))
					} else {
						let mut png = Vec::new();
						dynamic
							.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
							.map(|()| Image {
								num_or_id: NumberOrId::Id(image_id),
								format: PixelFormat::Png(None),
								medium: Medium::Direct {
									chunk_size: None,
									data: png.into()
								}
							})
							.map_err(|e| {
								DisplayErrSource::Transmission(TransmitError::Writing(
									std::io::Error::other(format!(
										"Couldn't encode zoom image to PNG: {e}"
									))
								))
							})
					};

					match image {
						Ok(mut image) => {
							image.num_or_id = NumberOrId::Id(image_id);
							let placement_id = match image.num_or_id {
								NumberOrId::Id(id) => id,
								NumberOrId::Number(n) => n
							};
							let action = Action::TransmitAndDisplay {
								image,
								config,
								placement_id: Some(placement_id)
							};

							// We do want to wait for the terminal to tell us that it got this, even
							// though we don't need anything out of the response: under tmux,
							// commands can get lost on the way (see `ResponseReader`), and if this
							// one does, the placeholders we're about to write would point at an
							// image that doesn't exist, and the page would just disappear.
							let transfer = if shms_work && expect_responses {
								run_action(action, ev_stream, tmux_offset).await
							} else {
								write_action_without_response(&action, tmux_offset)
									.map(|()| Some(placement_id))
									.map_err(TransmitError::Writing)
							};

							transfer
								.map_err(DisplayErrSource::Transmission)
								.and_then(|img_id| {
									img_id.ok_or(DisplayErrSource::KittageReturnedNoId)
								})
								.and_then(|_| {
									write_unicode_placeholders(
										&mut placeholders,
										placement_id.get(),
										pos,
										cell_w,
										cell_h
									)
									.map_err(|e| {
										DisplayErrSource::Transmission(TransmitError::Writing(e))
									})
								})
						}
						Err(e) => Err(e)
					}
				}
			}
		} else {
			let config = DisplayConfig {
				location: display_loc,
				cursor_movement: CursorMovementPolicy::DontMove,
				..DisplayConfig::default()
			};

			match img {
				KittyImage::Cached(image_state) => match image_state {
					MaybeTransferred::NotYet(image) => {
						let mut fake_image = Image {
							num_or_id: image.num_or_id,
							format: PixelFormat::Rgb24(
								ImageDimensions {
									width: 0,
									height: 0
								},
								None
							),
							medium: Medium::Direct {
								chunk_size: None,
								data: (&[]).into()
							}
						};
						std::mem::swap(image, &mut fake_image);

						let image_id = match fake_image.num_or_id {
							NumberOrId::Id(id) => id,
							NumberOrId::Number(n) => n
						};

						let action = Action::TransmitAndDisplay {
							image: fake_image,
							config,
							placement_id: None
						};

						if expect_responses {
							run_action_at(action, ev_stream, tmux_offset, pos)
								.await
								.map_err(DisplayErrSource::Transmission)
								.and_then(|img_id| {
									img_id
										.map(|id| {
											*image_state = MaybeTransferred::Transferred(id);
										})
										.ok_or(DisplayErrSource::KittageReturnedNoId)
								})
						} else {
							write_action_without_response_at(&action, pos)
								.map(|()| {
									*image_state = MaybeTransferred::Transferred(image_id);
								})
								.map_err(|e| {
									DisplayErrSource::Transmission(TransmitError::Writing(e))
								})
						}
					}
					MaybeTransferred::Transferred(image_id) => {
						let action = Action::Display {
							image_id: *image_id,
							placement_id: *image_id,
							config
						};

						if expect_responses {
							run_action_at(action, ev_stream, tmux_offset, pos)
								.await
								.map(|_: Option<ImageId>| ())
								.map_err(DisplayErrSource::Transmission)
						} else {
							write_action_without_response_at(&action, pos).map_err(|e| {
								DisplayErrSource::Transmission(TransmitError::Writing(e))
							})
						}
					}
				},
				KittyImage::Dynamic(_) =>
					unreachable!("dynamic kitty images are only used under tmux"),
			}
		};

		log::debug!("this_err is {this_err:#?}");

		if let Err(e) = this_err {
			match err.as_mut() {
				Ok(()) => err = Err((SmallVec::from([page_num].as_slice()), e)),
				Err((v, _)) => v.push(page_num)
			}
		}
	}

	if defer_frame {
		// Now that the terminal has all the images, replace what's on screen in one go.
		let written = flush_frame().and_then(|()| {
			let mut stdout = std::io::stdout().lock();
			stdout.write_all(&placeholders)?;
			stdout.flush()
		});

		if let Err(e) = written
			&& err.is_ok()
		{
			err = Err((
				SmallVec::new(),
				DisplayErrSource::Transmission(TransmitError::Writing(e))
			));
		}
	}

	let z_idxes_to_remove = *last_z_index;
	*last_z_index = new_z_index;

	match err {
		Err((failed_pages, source)) => Err(DisplayErr {
			failed_pages,
			user_facing_err: "Couldn't transfer image to the terminal",
			source
		}),
		Ok(()) => run_action(
			Action::Delete(DeleteConfig {
				effect: ClearOrDelete::Clear,
				which: WhichToDelete::PlacementsWithZIndex(z_idxes_to_remove)
			}),
			ev_stream,
			tmux_offset
		)
		.await
		.map_err(|e| DisplayErr::empty("Couldn't clear previously-sent images", e))
		.map(|_| ())
	}
}
