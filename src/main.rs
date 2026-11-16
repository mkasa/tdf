use core::{
	error::Error,
	num::{NonZeroU32, NonZeroUsize}
};
use std::{
	borrow::Cow,
	ffi::OsString,
	io::{BufReader, IsTerminal as _, Read as _, Stdout, Write as _, stdout},
	mem,
	path::PathBuf,
	sync::{Arc, Mutex},
	time::Duration
};

use crossterm::{
	event::{DisableFocusChange, EnableFocusChange, EventStream},
	execute,
	terminal::{
		BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
		disable_raw_mode, enable_raw_mode, window_size
	}
};
use debounce::EventDebouncer;
use flexi_logger::FileSpec;
use flume::{Sender, r#async::RecvStream};
use futures_util::{FutureExt as _, stream::StreamExt as _};
use kittage::{
	action::Action,
	delete::{ClearOrDelete, DeleteConfig, WhichToDelete},
	error::{TerminalError, TransmitError}
};
use notify::{Event, EventKind, RecursiveMode, Watcher as _};
use ratatui::{Terminal, backend::CrosstermBackend};
use ratatui_image::{
	FontSize,
	picker::{Picker, ProtocolType}
};
use tdf::{
	PrerenderLimit,
	converter::{ConvertedPage, ConverterMsg, run_conversion_loop},
	kitty::{DisplayErr, DisplayErrSource, display_kitty_images, do_shms_work, run_action},
	renderer::{self, MUPDF_BLACK, MUPDF_WHITE, RenderError, RenderInfo, RenderNotif},
	tui::{BottomMessage, InputAction, MessageSetting, Tui}
};

// Dummy struct for easy errors in main
struct WrappedErr(Cow<'static, str>);

impl std::fmt::Display for WrappedErr {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", self.0)
	}
}

impl std::fmt::Debug for WrappedErr {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		std::fmt::Display::fmt(self, f)
	}
}

impl std::error::Error for WrappedErr {}

fn reset_term() {
	_ = disable_raw_mode();
	_ = execute!(
		std::io::stdout(),
		LeaveAlternateScreen,
		crossterm::cursor::Show,
		crossterm::event::DisableMouseCapture,
		DisableFocusChange
	);
}

async fn clear_kitty_images(
	ev_stream: &mut EventStream,
	tmux_offset: Option<(u16, u16)>
) -> Result<(), TransmitError<<&mut EventStream as kittage::AsyncInputReader>::Error>> {
	run_action(
		Action::Delete(DeleteConfig {
			effect: ClearOrDelete::Clear,
			which: WhichToDelete::All
		}),
		ev_stream,
		tmux_offset
	)
	.await
	.map(|_| ())
}

async fn delete_kitty_images(
	ev_stream: &mut EventStream,
	tmux_offset: Option<(u16, u16)>
) -> Result<(), TransmitError<<&mut EventStream as kittage::AsyncInputReader>::Error>> {
	run_action(
		Action::Delete(DeleteConfig {
			effect: ClearOrDelete::Delete,
			which: WhichToDelete::All
		}),
		ev_stream,
		tmux_offset
	)
	.await
	.map(|_| ())
}

fn main() -> Result<(), WrappedErr> {
	let rt = tokio::runtime::Builder::new_multi_thread()
		.worker_threads(3)
		.enable_time()
		.build()
		.unwrap();

	rt.block_on(async move {
		let result = inner_main().await;
		reset_term();
		result
	})
}

async fn inner_main() -> Result<(), WrappedErr> {
	let hook = std::panic::take_hook();
	std::panic::set_hook(Box::new(move |info| {
		reset_term();
		hook(info);
	}));

	#[cfg(feature = "tracing")]
	console_subscriber::init();

	const DEFAULT_DEBOUNCE_DELAY: Duration = Duration::from_millis(50);

	let flags = xflags::parse_or_exit! {
		/// Display the pdf with the pages starting at the right hand size and moving left and
		/// adjust input keys to match
		optional -r,--r-to-l
		/// The maximum number of pages to display together, horizontally, at a time
		optional -m,--max-wide max_wide: NonZeroUsize
		/// Fullscreen the pdf (hide document name, page count, etc)
		optional -f,--fullscreen
		/// The time to wait for the file to stop changing before reloading, in milliseconds.
		/// Defaults to 50ms.
		optional --reload-delay reload_delay: u64
		/// The number of pages to prerender surrounding the currently-shown page; 0 means no
		/// limit. By default, there is no limit.
		optional -p,--prerender prerender: usize
		/// Custom white color, specified in css format (e.g. "FFFFFF" or "rgb(255, 255, 255)")
		optional -w,--white-color white: String
		/// Custom black color, specified in css format (e.g "000000" or "rgb(0, 0, 0)")
		optional -b,--black-color black: String
		/// The page number to open the document on (1-indexed)
		optional --page page: usize
		/// Use terminal foreground/background colors for the PDF
		optional -t,--terminal-colors
		/// Print the version and exit
		optional --version
		/// PDF file to read
		optional file: PathBuf
	};

	if flags.version {
		println!("{}", env!("CARGO_PKG_VERSION"));
		return Ok(());
	}

	let Some(file) = flags.file else {
		return Err(WrappedErr(
			"Please specify the file to open, e.g. `tdf ./my_example_pdf.pdf`".into()
		));
	};

	let path = file
		.canonicalize()
		.map_err(|e| WrappedErr(format!("Cannot canonicalize provided file: {e}").into()))?;

	if flags.terminal_colors && (flags.black_color.is_some() || flags.white_color.is_some()) {
		return Err(WrappedErr(
			"--terminal-colors cannot be combined with --black-color or --white-color".into()
		));
	}

	let (black, white) = if flags.terminal_colors {
		query_terminal_colors()
	} else {
		let black = flags
			.black_color
			.as_deref()
			.map(|color| {
				parse_color_to_i32(color).map_err(|e| {
					WrappedErr(
						format!(
							"Couldn't parse black color {color:?}: {e} - is it formatted like a CSS color?"
						)
						.into()
					)
				})
			})
			.transpose()?
			.unwrap_or(MUPDF_BLACK);

		let white = flags
			.white_color
			.as_deref()
			.map(|color| {
				parse_color_to_i32(color).map_err(|e| {
					WrappedErr(
						format!(
							"Couldn't parse white color {color:?}: {e} - is it formatted like a CSS color?"
						)
						.into()
					)
				})
			})
			.transpose()?
			.unwrap_or(MUPDF_WHITE);

		(black, white)
	};

	// need to keep it around throughout the lifetime of the program, but don't rly need to use it.
	// Just need to make sure it doesn't get dropped yet.
	let maybe_logger = std::env::var("RUST_LOG")
		.is_ok()
		.then(|| {
			flexi_logger::Logger::try_with_env()
				.map_err(|e| WrappedErr(format!("Couldn't create initial logger: {e}").into()))?
				.format(flexi_logger::detailed_format)
				.log_to_file(FileSpec::try_from("./debug.log").map_err(|e| {
					WrappedErr(format!("Couldn't create FileSpec for logger: {e}").into())
				})?)
				.start()
				.map_err(|e| WrappedErr(format!("Can't start logger: {e}").into()))
		})
		.transpose()?;

	let (watch_to_render_tx, render_rx) = flume::unbounded();
	let to_renderer = watch_to_render_tx.clone();

	let (render_tx, tui_rx) = flume::unbounded();
	let watch_to_tui_tx = render_tx.clone();

	let mut watcher = notify::recommended_watcher(on_notify_ev(
		watch_to_tui_tx,
		watch_to_render_tx,
		path.file_name()
			.ok_or_else(|| WrappedErr("Path does not have a last component??".into()))?
			.to_owned(),
		flags
			.reload_delay
			.map_or(DEFAULT_DEBOUNCE_DELAY, Duration::from_millis)
	))
	.map_err(|e| WrappedErr(format!("Couldn't start watching the provided file: {e}").into()))?;

	// So we have to watch the parent directory of the file that we are interested in because the
	// `notify` library works on inodes, and if the file is deleted, that inode is gone as well,
	// and then the notify library just gives up on trying to watch for the file reappearing. Imo
	// they should start watching the parent directory if the file is deleted, and then wait for it
	// to reappear and then begin watching it again, but whatever. It seems they've made their
	// opinion on this clear
	// (https://github.com/notify-rs/notify/issues/113#issuecomment-281836995) so whatever, guess
	// we have to do this annoying workaround.
	watcher
		.watch(
			path.parent().expect("The root directory is not a PDF"),
			RecursiveMode::NonRecursive
		)
		.map_err(|e| WrappedErr(format!("Can't watch the provided file: {e}").into()))?;

	let mut window_size = window_size().map_err(|e| {
		WrappedErr(format!("Can't get your current terminal window size: {e}").into())
	})?;

	if window_size.width == 0 || window_size.height == 0 {
		let (w, h) = get_font_size_through_stdio()?;

		window_size.width = w;
		window_size.height = h;
	}

	let cell_height_px = window_size.height / window_size.rows;
	let cell_width_px = window_size.width / window_size.columns;

	execute!(
		std::io::stdout(),
		EnterAlternateScreen,
		crossterm::cursor::Hide,
		crossterm::event::EnableMouseCapture,
		EnableFocusChange
	)
	.map_err(|e| {
		WrappedErr(
			format!(
				"Couldn't enter the alternate screen and hide the cursor for proper presentation: {e}"
			)
			.into()
		)
	})?;

	// We need to create `picker` on this thread because if we create it on the `renderer` thread,
	// it messes up something with user input. Input never makes it to the crossterm thing
	let picker = Picker::from_query_stdio()
		.or_else(|e| match e {
			ratatui_image::errors::Errors::NoFontSize if
				window_size.width != 0
				&& window_size.height != 0
				&& window_size.columns != 0
				&& window_size.rows != 0 =>
			{
				// the 'equivalent' that is suggested instead is not the same. We need to keep
				// calling this.
				#[expect(deprecated)]
				Ok(Picker::from_fontsize(FontSize { width: cell_width_px, height: cell_height_px }))
			},
			ratatui_image::errors::Errors::NoFontSize => Err(WrappedErr(
				"Unable to detect your terminal's font size; this is an issue with your terminal emulator.\nPlease use a different terminal emulator or report this bug to tdf.".into()
			)),
			e => Err(WrappedErr(format!("Couldn't get the necessary information to set up images: {e}").into()))
		})?;
	let mut picker = picker;
	let in_tmux = std::env::var_os("TMUX").is_some();
	let is_iterm2 = std::env::var("TERM_PROGRAM").is_ok_and(|value| value == "iTerm.app");
	if is_iterm2 && !in_tmux {
		picker.set_protocol_type(ProtocolType::Iterm2);
	}

	// then we want to spawn off the rendering task
	// We need to use the thread::spawn API so that this exists in a thread not owned by tokio,
	// since the methods we call in `start_rendering` will panic if called in an async context
	let prerender = flags
		.prerender
		.and_then(NonZeroUsize::new)
		.map_or(PrerenderLimit::All, PrerenderLimit::Limited);

	let file_path = path.clone();
	std::thread::spawn(move || {
		renderer::start_rendering(
			&file_path,
			render_tx,
			render_rx,
			cell_height_px,
			cell_width_px,
			prerender,
			black,
			white
		)
	});

	let font_size = picker.font_size();

	let mut ev_stream = crossterm::event::EventStream::new();

	let (to_converter, from_main) = flume::unbounded();
	let (to_main, from_converter) = flume::unbounded();

	let is_kitty = picker.protocol_type() == ProtocolType::Kitty;
	let tmux_offset = (is_kitty && in_tmux).then(|| get_tmux_pane_offset().unwrap_or((0, 0)));

	// WezTerm's kitty graphics implementation never acknowledges `i=` transmissions or
	// placements (it only responds to queries and `I=` transmissions), so waiting for a
	// response would stall every redraw until kittage's 60s read timeout. Fire-and-forget
	// there instead; we assign our own image ids anyway. WEZTERM_PANE also catches running
	// inside tmux, where TERM_PROGRAM is overwritten.
	let is_wezterm = std::env::var("TERM_PROGRAM").is_ok_and(|v| v == "WezTerm")
		|| std::env::var_os("WEZTERM_PANE").is_some();
	let expect_responses = !is_wezterm;

	let shms_work = is_kitty && do_shms_work(&mut ev_stream, tmux_offset).await;

	tokio::spawn(run_conversion_loop(
		to_main, from_main, picker, 20, shms_work
	));

	let file_name = path.file_name().map_or_else(
		|| "Unknown file".into(),
		|n| n.to_string_lossy().to_string()
	);
	let initial_page = flags.page.unwrap_or(1).saturating_sub(1);
	let mut tui = Tui::new(
		file_name,
		flags.max_wide,
		flags.r_to_l,
		is_kitty,
		tmux_offset.is_some()
	);
	if initial_page > 0 {
		tui.page = initial_page;
	}

	let backend = CrosstermBackend::new(std::io::stdout());
	let mut term = Terminal::new(backend).map_err(|e| {
		WrappedErr(format!("Couldn't set up crossterm's terminal backend: {e}").into())
	})?;

	enable_raw_mode().map_err(|e| {
		WrappedErr(
			format!("Can't enable raw mode, which is necessary to receive input: {e}").into()
		)
	})?;

	if is_kitty {
		run_action(
			Action::Delete(DeleteConfig {
				effect: ClearOrDelete::Delete,
				which: WhichToDelete::IdRange(NonZeroU32::new(1).unwrap()..=NonZeroU32::MAX)
			}),
			&mut ev_stream,
			tmux_offset
		)
		.await
		.map_err(|e| {
			WrappedErr(format!("Couldn't delete all previous images from memory: {e}").into())
		})?;
	}

	let fullscreen = flags.fullscreen;
	let main_area = Tui::main_layout(&term.get_frame(), fullscreen);
	to_renderer
		.send(RenderNotif::Area(main_area.page_area))
		.map_err(|e| {
			WrappedErr(
				format!("Couldn't inform the rendering thread of the available area: {e}").into()
			)
		})?;

	if initial_page > 0 {
		to_renderer
			.send(RenderNotif::JumpToPage(initial_page))
			.map_err(|e| {
				WrappedErr(
					format!("Couldn't inform the rendering thread of the initial page: {e}").into()
				)
			})?;
		to_converter
			.send(ConverterMsg::GoToPage(initial_page))
			.map_err(|e| {
				WrappedErr(format!("Couldn't inform the converter of the initial page: {e}").into())
			})?;
	}

	let tui_rx = tui_rx.into_stream();
	let from_converter = from_converter.into_stream();

	enter_redraw_loop(
		&mut ev_stream,
		to_renderer,
		tui_rx,
		to_converter,
		from_converter,
		fullscreen,
		tui,
		&mut term,
		main_area,
		font_size,
		tmux_offset,
		shms_work,
		expect_responses
	)
	.await
	.map_err(|e| {
		WrappedErr(
			format!(
				"An unexpected error occurred while communicating between different parts of tdf: {e}"
			)
			.into()
		)
	})?;

	if is_kitty {
		delete_kitty_images(&mut ev_stream, tmux_offset)
			.await
			.map_err(|e| {
				WrappedErr(format!("Couldn't delete Kitty images while exiting: {e}").into())
			})?;
	}

	drop(maybe_logger);
	Ok(())
}

// oh shut up clippy who cares
#[expect(clippy::too_many_arguments)]
async fn enter_redraw_loop(
	ev_stream: &mut EventStream,
	to_renderer: Sender<RenderNotif>,
	mut tui_rx: RecvStream<'_, Result<RenderInfo, RenderError>>,
	to_converter: Sender<ConverterMsg>,
	mut from_converter: RecvStream<'_, Result<ConvertedPage, RenderError>>,
	mut fullscreen: bool,
	mut tui: Tui,
	term: &mut Terminal<CrosstermBackend<Stdout>>,
	mut main_area: tdf::tui::RenderLayout,
	font_size: FontSize,
	tmux_offset: Option<(u16, u16)>,
	shms_work: bool,
	expect_responses: bool
) -> Result<(), Box<dyn Error>> {
	let mut app_focused = true;
	// Each redraw places its images one z-index above the previous ones (so that we can show the
	// new ones before removing the old ones, to avoid flashing). We start just above `i32::MIN /
	// 2` because, per the kitty graphics protocol, anything below that is drawn *underneath* cell
	// backgrounds, and some terminals (e.g. cmux's embedded ghostty) paint an opaque background
	// over the whole grid, which hides the pages entirely. Anything in `i32::MIN / 2..0` is still
	// drawn underneath text, which is what we want.
	let mut kitty_z_idx = i32::MIN / 2;

	loop {
		let mut needs_redraw = true;
		let next_ev = ev_stream.next().fuse();
		tokio::select! {
			// First we check if we have any keystrokes
			Some(ev) = next_ev => {
				// If we can't get user input, just crash.
				let ev = ev.expect("Couldn't get any user input");

				match tui.handle_event(&ev) {
					None => needs_redraw = false,
						Some(action) => match action {
							InputAction::Redraw => (),
							InputAction::RedrawFromScratch => term.clear()?,
							InputAction::QuitApp => return Ok(()),
							InputAction::JumpingToPage(page) => {
								to_renderer.send(RenderNotif::JumpToPage(page))?;
								to_converter.send(ConverterMsg::GoToPage(page))?;
							},
							InputAction::Search(term) => to_renderer.send(RenderNotif::Search(term))?,
							InputAction::Password(password) =>
								to_renderer.send(RenderNotif::Password(password))?,
							InputAction::Invert => {
								tui.advance_render_generation();
								to_renderer.send(RenderNotif::Invert)?;
							}
							InputAction::Rotate => {
								tui.advance_render_generation();
								to_renderer.send(RenderNotif::Rotate)?;
							}
							InputAction::Fullscreen => fullscreen = !fullscreen,
							InputAction::SwitchRenderZoom(f_or_f) => {
								tui.advance_render_generation();
								to_renderer.send(RenderNotif::SwitchFitOrFill(f_or_f)).unwrap();
							}
							InputAction::SetRenderScale(scale) => {
								tui.advance_render_generation();
								to_renderer.send(RenderNotif::SetRenderScale(scale))?;
							}
						}
					}

				if ev.is_focus_lost() {
					app_focused = false;
					needs_redraw = false;
					if tmux_offset.is_some() {
						clear_kitty_images(ev_stream, tmux_offset).await?;
					}
				} else if ev.is_focus_gained() {
					app_focused = true;
					needs_redraw = true;
				}
			},
			Some(renderer_msg) = tui_rx.next() => {
				match renderer_msg {
					Ok(render_info) => match render_info {
						RenderInfo::NumPages(num) => {
							tui.set_n_pages(num);
							to_converter.send(ConverterMsg::NumPages(num))?;
						},
						RenderInfo::Page(info) => {
							tui.got_num_results_on_page(info.page_num, info.result_rects.len());
							to_converter.send(ConverterMsg::AddImg(info))?;
						},
						RenderInfo::PasswordRequired { retry } => tui.prompt_for_password(retry),
						RenderInfo::Reloaded => tui.set_msg(MessageSetting::Some(BottomMessage::Reloaded)),
						RenderInfo::SearchResults { page_num, num_results } =>
							tui.got_num_results_on_page(page_num, num_results),
					},
					Err(e) => tui.show_error(e),
				}
			}
			Some(img_res) = from_converter.next() => {
				match img_res {
					Ok(ConvertedPage {
						page,
						num,
						generation,
						num_results
					}) => {
						tui.page_ready(page, num, generation, num_results);
						if num == tui.page {
							needs_redraw = true;
						}
					},
					Err(e) => tui.show_error(e),
				}
			},
		};

		let new_area = Tui::main_layout(&term.get_frame(), fullscreen);
		if new_area != main_area {
			main_area = new_area;
			tui.advance_render_generation();
			to_renderer.send(RenderNotif::Area(main_area.page_area))?;
			needs_redraw = true;
		}

		if needs_redraw {
			execute!(stdout().lock(), BeginSynchronizedUpdate)?;

			// This is `Terminal::draw`, taken apart: we render the frame here, but leave it up to
			// `display_kitty_images` to decide when it actually gets written to the terminal (see
			// its `flush_frame` parameter for why).
			if let Err(e) = term.autoresize() {
				execute!(stdout().lock(), EndSynchronizedUpdate)?;
				return Err(e.into());
			}
			let to_display = {
				let mut frame = term.get_frame();
				tui.render(&mut frame, &main_area, font_size)
			};

			let mut frame_flushed = false;
			let mut flush_frame = || {
				if frame_flushed {
					return Ok(());
				}
				frame_flushed = true;
				term.flush()
			};

			let mut pages_to_rerender = Vec::new();
			if app_focused {
				let maybe_err = display_kitty_images(
					to_display,
					ev_stream,
					tmux_offset,
					shms_work,
					expect_responses,
					&mut kitty_z_idx,
					&mut flush_frame
				)
				.await;

				if let Err(DisplayErr {
					failed_pages,
					user_facing_err,
					source
				}) = maybe_err
				{
					match source {
						// This is the error that kitty & ghostty provide us when they delete
						// an image due to memory constraints, so if we get it, we just fix
						// it by re-rendering so it don't display it to the user
						DisplayErrSource::Transmission(TransmitError::Terminal(
							TerminalError::NoEntity(_)
						)) => (),
						_ => tui.set_msg(MessageSetting::Some(BottomMessage::Error(format!(
							"{user_facing_err}: {source}"
						))))
					}

					for page_num in failed_pages {
						tui.page_failed_display(page_num);
						pages_to_rerender.push(page_num);
					}
				}
			}

			// If nothing above ended up writing the frame, then we still need to. And then we finish
			// up the rest of what `Terminal::draw` does.
			let finished = flush_frame().and_then(|()| {
				term.hide_cursor()?;
				term.swap_buffers();
				std::io::Write::flush(term.backend_mut())
			});

			execute!(stdout().lock(), EndSynchronizedUpdate)?;
			finished?;

			for page_num in pages_to_rerender {
				to_renderer.send(RenderNotif::PageNeedsReRender(page_num))?;
			}
		}
	}
}

fn on_notify_ev(
	to_tui_tx: flume::Sender<Result<RenderInfo, RenderError>>,
	to_render_tx: flume::Sender<RenderNotif>,
	file_name: OsString,
	debounce_delay: Duration
) -> impl Fn(notify::Result<Event>) {
	let last_event: Mutex<Result<(), RenderError>> = Mutex::new(Ok(()));
	let last_event = Arc::new(last_event);

	let debouncer = EventDebouncer::new(debounce_delay, {
		let last_event = last_event.clone();
		move |()| {
			let event = mem::replace(&mut *last_event.lock().unwrap(), Ok(()));
			match event {
				// This shouldn't fail to send unless the receiver gets disconnected. If that's
				// happened, then like the main thread has panicked or something, so it doesn't matter
				// we don't handle the error here.
				Ok(()) => to_render_tx.send(RenderNotif::Reload).unwrap(),
				// If we get an error here, and then an error sending, everything's going wrong. Just give
				// up lol.
				Err(e) => to_tui_tx.send(Err(e)).unwrap()
			}
		}
	});

	move |res| {
		let event = match res {
			Err(e) => Err(RenderError::Notify(e)),

			// TODO: Should we match EventKind::Rename and propogate that so that the other parts of the
			// process know that too? Or should that be
			Ok(ev) => {
				// We only watch the parent directory (see the comment above `watcher.watch` in `fn
				// main`) so we need to filter out events to only ones that pertain to the single file
				// we care about
				if !ev
					.paths
					.iter()
					.any(|path| path.file_name().is_some_and(|f| f == file_name))
				{
					return;
				}

				match ev.kind {
					EventKind::Access(_) => return,
					EventKind::Remove(_) => Err(RenderError::Converting("File was deleted".into())),
					EventKind::Other
					| EventKind::Any
					| EventKind::Create(_)
					| EventKind::Modify(_) => Ok(())
				}
			}
		};
		*last_event.lock().unwrap() = event;
		debouncer.put(());
	}
}

fn parse_color_to_i32(cs: &str) -> Result<i32, csscolorparser::ParseColorError> {
	let color = csscolorparser::parse(cs)?;
	let [r, g, b, _] = color.to_rgba8();
	Ok(i32::from_be_bytes([0, r, g, b]))
}

/// Query tmux for the current pane's position (col, row) within the underlying terminal.
fn get_tmux_pane_offset() -> Option<(u16, u16)> {
	let output = std::process::Command::new("tmux")
		.args(["display-message", "-p", "#{pane_left}:#{pane_top}"])
		.output()
		.ok()?;
	let s = std::str::from_utf8(&output.stdout).ok()?.trim();
	let (left, top) = s.split_once(':')?;
	Some((left.parse().ok()?, top.parse().ok()?))
}

fn query_terminal_colors() -> (i32, i32) {
	if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
		return (MUPDF_BLACK, MUPDF_WHITE);
	}

	let Ok(()) = enable_raw_mode() else {
		return (MUPDF_BLACK, MUPDF_WHITE);
	};

	struct RawModeGuard;
	impl Drop for RawModeGuard {
		fn drop(&mut self) {
			let _ = disable_raw_mode();
		}
	}
	let _guard = RawModeGuard;

	let stdin = std::io::stdin();
	let mut handle = stdin.lock();

	let fg = query_osc_color(10, &mut handle);
	let bg = query_osc_color(11, &mut handle);
	drop(handle);

	(fg.unwrap_or(MUPDF_BLACK), bg.unwrap_or(MUPDF_WHITE))
}

fn query_osc_color(osc: u8, handle: &mut std::io::StdinLock<'_>) -> Option<i32> {
	print!("\x1b]{osc};?\x1b\\");
	std::io::stdout().flush().ok()?;

	// response looks like "\u{1b}]10;rgb:rrrr/bbbb/gggg\u{1b}\\" or "\u{1b}]10;rgb:rr/bb/gg\u{1b}\\"
	// or if osc is 11, "\u{1b}]11;rgb:rrrr/bbbb/gggg\u{1b}\\" or "\u{1b}]11;rgb:rr/bb/gg\u{1b}\\"

	// We expect the response to be either 19 or 25 bytes.
	let mut response_buf = [0u8; 25];

	handle.read_exact(&mut response_buf[..19])
		.inspect_err(|e| eprintln!("Couldn't get a response from your terminal for querying OSC {osc}; please file a bug with tdf with your terminal emulator (underlying err: {e})"))
		.ok()?;

	let two_digit_colors = response_buf[11] == b'/';

	if !two_digit_colors {
		handle.read_exact(&mut response_buf[19..])
			.inspect_err(|e| eprintln!("Couldn't get a response from your terminal for querying OSC {osc}; please file a bug with tdf with your terminal emulator (underlying err: {e})"))
			.ok()?;
	}

	osc_response_buf_to_color(response_buf)
}

fn osc_response_buf_to_color(response_buf: [u8; 25]) -> Option<i32> {
	fn parse(ascii_hex_bytes: &[u8]) -> Option<u8> {
		let mut color = 0;

		for byte in ascii_hex_bytes {
			color = (color << 4)
				+ (match byte {
					b'0'..=b'9' => byte - b'0',
					b'A'..=b'F' => byte - (b'A' - 10),
					b'a'..=b'f' => byte - (b'a' - 10),
					_ => return None
				});
		}

		Some(color)
	}

	let two_digit_colors = response_buf[11] == b'/';

	// this is minimimal validation.
	// the response either has `rrrr/gggg/bbbb` or `rr/gg/bb` starting at byte 9.
	// So we grab the first two digits out of the r, g, and b sections (since we can only support
	// 8-bit colors with mupdf; we can't do the 16-bits that the terminal might respond with), we
	// parse them, and we return it as an i32.
	let r = parse(&response_buf[9..11])?;
	let g = parse(&response_buf[if two_digit_colors { 12..14 } else { 14..16 }])?;
	let b = parse(&response_buf[if two_digit_colors { 15..17 } else { 19..21 }])?;

	Some(i32::from_be_bytes([0, r, g, b]))
}

fn get_font_size_through_stdio() -> Result<(u16, u16), WrappedErr> {
	// send the command code to get the terminal window size
	print!("\x1b[14t");
	std::io::stdout().flush().unwrap();

	// we need to enable raw mode here since this bit of output won't print a newline; it'll
	// just print the info it wants to tell us. So we want to get all characters as they come
	enable_raw_mode().map_err(|e| {
		WrappedErr(
			format!("Can't enable raw mode, which is necessary to receive input: {e}").into()
		)
	})?;

	// read in the returned size until we hit a 't' (which indicates to us it's done)
	let input_vec = BufReader::new(std::io::stdin())
		.bytes()
		.filter_map(Result::ok)
		.take_while(|b| *b != b't')
		.collect::<Vec<_>>();

	// and then disable raw mode again in case we return an error in this next section
	disable_raw_mode().map_err(|e| {
		WrappedErr(format!("Can't put the terminal back into a normal input state: {e}").into())
	})?;

	let input_line = String::from_utf8(input_vec).map_err(|e| {
		WrappedErr(
			format!(
				"The terminal responded to our request for its font size by providing non-utf8 data: {e}"
			)
			.into()
		)
	})?;
	let input_line = input_line
		.trim_start_matches("\x1b[4")
		.trim_start_matches(';');

	// it should input it to us as `\e[4;<height>;<width>t`, so we need to split to get the h/w
	// ignore the first val
	let mut splits = input_line.split([';', 't']);

	let (Some(h), Some(w)) = (splits.next(), splits.next()) else {
		return Err(WrappedErr(
			format!("Terminal responded with unparseable size response '{input_line}'").into()
		));
	};

	let h = h.parse::<u16>().map_err(|e| {
		WrappedErr(
			format!(
				"Your terminal said its height is {h}, but that is not a 16-bit unsigned integer: {e}"
			)
			.into()
		)
	})?;
	let w = w.parse::<u16>().map_err(|e| {
		WrappedErr(
			format!(
				"Your terminal said its width is {w}, but that is not a 16-bit unsigned integer: {e}"
			)
			.into()
		)
	})?;

	Ok((w, h))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn osc_response_parsing() {
		fn eq(bytes: [u8; 25], r: u8, g: u8, b: u8) {
			let resp = osc_response_buf_to_color(bytes);
			assert_eq!(resp, Some(i32::from_be_bytes([0, r, g, b])));
		}

		eq(*b"\x1b]10;rgb:11/22/33\x1b\\000000", 0x11, 0x22, 0x33);
		eq(*b"\x1b]11;rgb:aa11/23bf/fff0\x1b1", 0xaa, 0x23, 0xff);
	}
}
