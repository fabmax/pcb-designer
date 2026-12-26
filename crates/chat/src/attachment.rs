//! What a message has besides its text: images, sent along with it, and files, sent as
//! links the agent reads itself.

use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;

use agent_client_protocol::v1::schema as acp;
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};

/// Images are scaled down to this: models don't see more, and refuse much bigger ones.
const MAX_EDGE: u32 = 2000;
/// An image's file size (models take 5 MB of base64, which is a third longer).
const MAX_BYTES: usize = 3_500_000;
/// Image files above this are sent as links.
const MAX_FILE: u64 = 100_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub content: Content,
}

#[derive(Clone, PartialEq)]
pub enum Content {
    Image {
        mime: String,
        data: Arc<[u8]>,
        /// The file it is from, for agents that don't take images.
        uri: Option<String>,
    },
    /// The file's address.
    File(String),
}

impl std::fmt::Debug for Content {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Content::Image { mime, data, uri } => write!(f, "Image({mime}, {} bytes, {uri:?})", data.len()),
            Content::File(uri) => write!(f, "File({uri})"),
        }
    }
}

/// A message of the user's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    /// Markdown, like the agent's.
    pub text: String,
    pub attachments: Vec<Attachment>,
}

impl Attachment {
    /// The file (or folder) at `path`. Images are read and scaled, which takes a while: call it off the
    /// frame.
    pub fn open(path: &Path) -> Result<Attachment, String> {
        let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        let meta = std::fs::metadata(&path).map_err(|e| format!("Can't attach {name}: {e}"))?;
        let uri = file_uri(&path);
        let image = (meta.is_file() && meta.len() <= MAX_FILE).then(|| read_image(&path)).flatten();
        let content = match image {
            Some((mime, data)) => Content::Image { mime: mime.into(), data: data.into(), uri: Some(uri) },
            None => Content::File(uri),
        };
        Ok(Attachment { name, content })
    }

    /// An image from the clipboard, as RGBA (alpha not multiplied in). Slow like [`Self::open`].
    pub fn pasted(width: u32, height: u32, rgba: Vec<u8>) -> Result<Attachment, String> {
        let image = RgbaImage::from_raw(width, height, rgba).ok_or("The pasted image is damaged")?;
        let (mime, data) = encode(image.into()).ok_or("The pasted image can't be used")?;
        let content = Content::Image { mime: mime.into(), data: data.into(), uri: None };
        Ok(Attachment { name: "Pasted image".into(), content })
    }

    /// As the agent gets it; `None`: it can't.
    pub(crate) fn block(&self, takes_images: bool) -> Option<acp::ContentBlock> {
        let link = |uri: &String| acp::ContentBlock::ResourceLink(acp::ResourceLink::new(&*self.name, uri.as_str()));
        match &self.content {
            Content::Image { mime, data, .. } if takes_images => {
                Some(acp::ContentBlock::Image(acp::ImageContent::new(BASE64_STANDARD.encode(data), mime.as_str())))
            }
            Content::Image { uri, .. } => uri.as_ref().map(link),
            Content::File(uri) => Some(link(uri)),
        }
    }

    /// From a replayed message.
    pub(crate) fn from_block(block: &acp::ContentBlock) -> Option<Attachment> {
        match block {
            acp::ContentBlock::Image(i) => {
                let data = BASE64_STANDARD.decode(&i.data).ok().filter(|d| !d.is_empty())?;
                let content = Content::Image { mime: i.mime_type.clone(), data: data.into(), uri: i.uri.clone() };
                Some(Attachment { name: "Image".into(), content })
            }
            acp::ContentBlock::ResourceLink(l) => {
                Some(Attachment { name: l.name.clone(), content: Content::File(l.uri.clone()) })
            }
            _ => None,
        }
    }
}

/// An image file as models take it: as it is if that will do. `None`: not an image (of a
/// kind they know).
fn read_image(path: &Path) -> Option<(&'static str, Vec<u8>)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.by_ref().take(64).read_to_end(&mut data).ok()?;
    let mime = match image::guess_format(&data).ok()? {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        ImageFormat::WebP => "image/webp",
        _ => return None,
    };
    file.read_to_end(&mut data).ok()?;
    let (w, h) = ImageReader::new(Cursor::new(&data)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if w.max(h) <= MAX_EDGE && data.len() <= MAX_BYTES { Some((mime, data)) } else { encode(decode(&data)?) }
}

/// Reads an image, turned the way the camera was held.
fn decode(data: &[u8]) -> Option<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        image.apply_orientation(o);
    }
    Some(image)
}

fn encode(mut image: DynamicImage) -> Option<(&'static str, Vec<u8>)> {
    if image.width().max(image.height()) > MAX_EDGE {
        image = image.resize(MAX_EDGE, MAX_EDGE, image::imageops::FilterType::CatmullRom);
    }
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).ok()?;
    if out.get_ref().len() <= MAX_BYTES {
        return Some(("image/png", out.into_inner()));
    }
    // A photo.
    let mut out = Cursor::new(Vec::new());
    DynamicImage::from(image.to_rgb8()).write_to(&mut out, ImageFormat::Jpeg).ok()?;
    Some(("image/jpeg", out.into_inner()))
}

/// The image at most `edge` wide and high: its size and RGBA. Slow like [`Attachment::open`].
pub fn thumbnail(data: &[u8], edge: u32) -> Option<([usize; 2], Vec<u8>)> {
    let mut image = decode(data)?;
    if image.width().max(image.height()) > edge {
        image = image.thumbnail(edge, edge);
    }
    Some(([image.width() as usize, image.height() as usize], image.into_rgba8().into_raw()))
}

fn file_uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    // `C:/x` needs a slash before it.
    let mut uri = String::from(if path.starts_with('/') { "file://" } else { "file:///" });
    for b in path.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => uri.push(b as char),
            _ => uri.push_str(&format!("%{b:02X}")),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(data: &[u8]) -> (u32, u32) {
        let i = decode(data).unwrap();
        (i.width(), i.height())
    }

    #[test]
    fn images_go_along_scaled_and_files_as_links() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("a shot.png");
        RgbaImage::new(30, 20).save(&small).unwrap();
        let a = Attachment::open(&small).unwrap();
        let Content::Image { mime, data, uri } = &a.content else { panic!("{a:?}") };
        assert_eq!((a.name.as_str(), mime.as_str()), ("a shot.png", "image/png"));
        assert_eq!(data[..], std::fs::read(&small).unwrap()[..], "as it is");
        assert!(uri.as_ref().unwrap().starts_with("file:///") && uri.as_ref().unwrap().ends_with("/a%20shot.png"));
        assert!(matches!(a.block(true), Some(acp::ContentBlock::Image(_))));
        assert!(matches!(a.block(false), Some(acp::ContentBlock::ResourceLink(_))), "an agent without images");

        let big = Attachment::pasted(2500, 10, vec![200; 2500 * 10 * 4]).unwrap();
        let Content::Image { data, .. } = &big.content else { panic!("{big:?}") };
        assert_eq!(size(data), (2000, 8));
        assert_eq!(big.block(false), None);
        assert_eq!(thumbnail(data, 100).unwrap().0[0], 100);

        // Its name doesn't make it an image.
        let text = dir.path().join("notes.png");
        std::fs::write(&text, "R1 is hot").unwrap();
        assert!(matches!(Attachment::open(&text).unwrap().content, Content::File(_)));
        assert!(matches!(Attachment::open(dir.path()).unwrap().content, Content::File(_)));
        assert!(Attachment::open(&dir.path().join("gone")).unwrap_err().contains("gone"));
    }
}
