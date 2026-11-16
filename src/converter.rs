use std::{
	io::Cursor,
	num::NonZeroUsize,
	time::{SystemTime, UNIX_EPOCH}
};

use flume::{Receiver, SendError, Sender, TryRecvError};
use futures_util::stream::StreamExt as _;
use image::{DynamicImage, codecs::pnm::PnmDecoder};
use kittage::NumberOrId;
use ratatui::prelude::Size;
use ratatui_image::{
	Resize,
	picker::{Picker, ProtocolType},
	protocol::Protocol
};
use rayon::iter::ParallelIterator as _;

use crate::{
	renderer::{PageInfo, RenderError, fill_default},
	skip::InterleavedAroundWithMax
};

#[derive(Debug)]
pub enum MaybeTransferred {
	NotYet(kittage::image::Image<'static>),
	Transferred(kittage::ImageId)
}

// #[derive(Debug)]
pub enum ConvertedImage {
	Generic {
		protocol: Protocol,
		source: DynamicImage
	},
	Kitty {
		img: MaybeTransferred,
		source: DynamicImage,
		px_w: u32,
		px_h: u32,
		cell_w: u16,
		cell_h: u16
	}
}

impl ConvertedImage {
	#[must_use]
	pub fn w_h(&self) -> (u16, u16) {
		match self {
			Self::Generic {
				protocol: prot,
				source: _
			} => {
				let Size { width, height } = prot.size();
				(width, height)
			}
			Self::Kitty {
				img: _,
				source: _,
				px_w: _,
				px_h: _,
				cell_w,
				cell_h
			} => (*cell_w, *cell_h)
		}
	}
}

pub struct ConvertedPage {
	pub page: ConvertedImage,
	pub num: usize,
	pub generation: u64,
	pub num_results: usize
}

pub enum ConverterMsg {
	NumPages(usize),
	GoToPage(usize),
	AddImg(PageInfo)
}

pub async fn run_conversion_loop(
	sender: Sender<Result<ConvertedPage, RenderError>>,
	receiver: Receiver<ConverterMsg>,
	picker: Picker,
	prerender: usize,
	shms_work: bool
) -> Result<(), Box<SendError<Result<ConvertedPage, RenderError>>>> {
	let mut images = vec![];
	let mut page: usize = 0;
	let pid = std::process::id();

	fn next_page(
		images: &mut [Option<PageInfo>],
		picker: &Picker,
		page: usize,
		iteration: &mut usize,
		prerender: usize,
		pid: u32,
		shms_work: bool
	) -> Result<Option<ConvertedPage>, RenderError> {
		if images.is_empty() || *iteration >= prerender {
			return Ok(None);
		}

		// This kinda mimics the way the renderer alternates between going above and below the
		// current page (within the bounds of how many pages there are) until we've done 20
		let idx_start = page.saturating_sub(prerender / 2);
		let idx_end = idx_start.saturating_add(prerender).min(images.len());

		// If there's none to render, then why bother.
		let Some(idx_end) = NonZeroUsize::new(idx_end) else {
			return Ok(None);
		};

		// then we go through all the indices available to us and find the first one that has an
		// image available to steal
		let Some((page_info, new_iter, page_num)) =
			InterleavedAroundWithMax::new(page, idx_start, idx_end)
				.enumerate()
				.take(prerender)
				// .skip(*iteration)
				.find_map(|(i_idx, p_idx)| images[p_idx].take().map(|p| (p, i_idx, p_idx)))
		else {
			return Ok(None);
		};

		let decoder = PnmDecoder::new(Cursor::new(&page_info.img_data.pixels)).map_err(|e| {
			RenderError::Converting(format!(
				"The image data provided from mupdf was not in pnm format ({e}); don't know how to convert"
			))
		})?;

		// The image we get should always already be `ImageRgb8`, so this `into` shouldn't do any
		// conversions or anything, but just in case some underlying detail of mupdf or image
		// changes, we do the `into` instead of just `match + unreachable!()` to avoid panicking
		let mut dyn_img = DynamicImage::from_decoder(decoder)
			.map_err(|e| RenderError::Converting(format!("Can't load image: {e}")))?
			.into_rgb8();

		for quad in &*page_info.result_rects {
			dyn_img
				.par_enumerate_pixels_mut()
				.filter(|(x, y, _)| {
					*x > quad.ul_x && *x < quad.lr_x && *y > quad.ul_y && *y < quad.lr_y
				})
				.for_each(|(_, _, px)| px.0[2] = px.0[2].saturating_sub(u8::MAX / 2));
		}

		let img_size = Size {
			width: page_info.img_data.cell_w,
			height: page_info.img_data.cell_h
		};

		let dyn_img = DynamicImage::ImageRgb8(dyn_img);

		let txt_img = match picker.protocol_type() {
			ProtocolType::Kitty => {
				let source = dyn_img.clone();
				let rn = SystemTime::now()
					.duration_since(UNIX_EPOCH)
					.unwrap_or_default()
					.as_nanos() % 1_000_000;

				let mut img = if shms_work {
					#[cfg(unix)]
					let shm_name = format!("/tdf_{pid}_{rn}_{page_num}");
					#[cfg(windows)]
					let shm_name = format!("tdf_{pid}_{rn}_{page_num}");

					#[cfg(unix)]
					let shm_name = &*shm_name;

					kittage::image::Image::shm_from(dyn_img.clone(), shm_name).unwrap_or_else(|e| {
						log::debug!(
							"couldn't create shm image for page {page_num}, falling back to direct transfer: {e:?}"
						);
						kittage::image::Image::from(dyn_img)
					})
				} else {
					kittage::image::Image::from(dyn_img)
				};

				// if ur pdf has 4 billion pages then you deserve to suffer
				img.num_or_id =
					NumberOrId::Id(crate::image_id_base().saturating_add(page_num as u32));

				ConvertedImage::Kitty {
					img: MaybeTransferred::NotYet(img),
					source,
					px_w: page_info.img_data.px_w,
					px_h: page_info.img_data.px_h,
					cell_w: page_info.img_data.cell_w,
					cell_h: page_info.img_data.cell_h
				}
			}
			_ => {
				let protocol = picker
					.new_protocol(dyn_img.clone(), img_size, Resize::Crop(None))
					.map_err(|e| {
						RenderError::Converting(format!(
							"Couldn't convert DynamicImage to ratatui image: {e}"
						))
					})?;
				ConvertedImage::Generic {
					protocol,
					source: dyn_img
				}
			}
		};

		log::debug!(
			"got converted page for num {} with results {:?}",
			page_info.page_num,
			page_info.result_rects
		);

		// update the iteration to the iteration that we stole this image from
		*iteration = new_iter;

		Ok(Some(ConvertedPage {
			page: txt_img,
			num: page_info.page_num,
			generation: page_info.generation,
			num_results: page_info.result_rects.len()
		}))
	}

	fn handle_notif(msg: ConverterMsg, images: &mut Vec<Option<PageInfo>>, page: &mut usize) {
		match msg {
			ConverterMsg::AddImg(img) => {
				let page_num = img.page_num;
				images[page_num] = Some(img);
			}
			ConverterMsg::NumPages(n_pages) => {
				fill_default(images, n_pages);
				*page = (*page).min(n_pages - 1);
			}
			ConverterMsg::GoToPage(new_page) => *page = new_page
		}
	}

	'outer: loop {
		let mut iteration = 0;
		loop {
			match receiver.try_recv() {
				Ok(msg) => {
					handle_notif(msg, &mut images, &mut page);
					continue 'outer;
				}
				Err(TryRecvError::Empty) => (),
				// if it's disconnected, we're done. just return.
				Err(TryRecvError::Disconnected) => return Ok(())
			}

			match next_page(
				&mut images,
				&picker,
				page,
				&mut iteration,
				prerender,
				pid,
				shms_work
			) {
				Ok(None) => break,
				Ok(Some(img)) => sender.send(Ok(img))?,
				Err(e) => sender.send(Err(e))?
			}
		}

		let Some(msg) = receiver.stream().next().await else {
			break;
		};

		handle_notif(msg, &mut images, &mut page);
	}

	Ok(())
}
