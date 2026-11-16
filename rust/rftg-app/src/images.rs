//! Reader for the `images.data` bundle shipped with the GTK client.
//!
//! Layout: the magic `RFTG`, then records until a zero type byte:
//!
//! ```text
//!   type: u8          1 card, 2 card back, 3 goal, 4 icon, 5 action card
//!   id:   ASCII, NUL-terminated ("000\0" for cards, "00\0" for goal/icon/action, absent for the card back)
//!   size: 8 bytes of ASCII digits, NUL-terminated
//!   data: `size` bytes of JPEG or PNG
//! ```

use std::collections::HashMap;
use std::path::Path;

/// Images keyed by the path they are served under: `card/012`, `cardback`,
/// `goal/03`, `icon/07`, `action/05`.
pub struct ImageBundle {
    images: HashMap<String, Vec<u8>>,
}

impl ImageBundle {
    pub fn empty() -> Self {
        ImageBundle { images: HashMap::new() }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let data = std::fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
        Self::parse(&data).map_err(|err| format!("{}: {err}", path.display()))
    }

    pub fn parse(data: &[u8]) -> Result<Self, String> {
        if data.get(..4) != Some(b"RFTG") {
            return Err("not an image bundle (missing RFTG header)".into());
        }

        let mut images = HashMap::new();
        let mut pos = 4;
        let mut take = |len: usize| -> Result<&[u8], String> {
            let chunk = data
                .get(pos..pos + len)
                .ok_or_else(|| "image bundle is truncated".to_string())?;
            pos += len;
            Ok(chunk)
        };
        let number = |field: &[u8]| -> Result<usize, String> {
            std::str::from_utf8(field)
                .ok()
                .map(|s| s.trim_end_matches('\0'))
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| "bad number in image bundle".to_string())
        };

        loop {
            let key = match take(1)?[0] {
                0 => break,
                1 => format!("card/{:03}", number(take(4)?)?),
                2 => "cardback".to_string(),
                3 => format!("goal/{:02}", number(take(3)?)?),
                4 => format!("icon/{:02}", number(take(3)?)?),
                5 => format!("action/{:02}", number(take(3)?)?),
                other => return Err(format!("unknown image type {other} in bundle")),
            };
            let size = number(take(8)?)?;
            let bytes = take(size)?.to_vec();
            // The GTK client keeps the first image it sees for a slot.
            images.entry(key).or_insert(bytes);
        }

        Ok(ImageBundle { images })
    }

    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.images.get(key).map(Vec::as_slice)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.images.len()
    }
}

/// MIME type of an image in the bundle, from its magic bytes.
pub fn mime_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

/// URL the webview can load a bundled image from (see the `rftg` protocol
/// registered in `main`).
pub fn url(key: &str) -> String {
    // WebView2 and Android expose custom schemes as http://<scheme>.<path>.
    if cfg!(any(target_os = "windows", target_os = "android")) {
        format!("http://rftg.localhost/{key}")
    } else {
        format!("rftg://localhost/{key}")
    }
}

/// URL of a card's face, by card design index.
pub fn card_url(design: i32) -> String {
    url(&format!("card/{design:03}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: u8, id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend_from_slice(id);
        out.extend_from_slice(format!("{:07}\0", body.len()).as_bytes());
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn parses_records() {
        let mut data = b"RFTG".to_vec();
        data.extend(record(1, b"012\0", b"\xff\xd8card"));
        data.extend(record(2, b"", b"\xff\xd8back"));
        data.extend(record(4, b"07\0", b"\x89PNGicon"));
        data.extend(record(1, b"012\0", b"duplicate"));
        data.push(0);

        let bundle = ImageBundle::parse(&data).unwrap();
        assert_eq!(bundle.len(), 3);
        assert_eq!(bundle.get("card/012"), Some(&b"\xff\xd8card"[..]));
        assert_eq!(bundle.get("cardback"), Some(&b"\xff\xd8back"[..]));
        assert_eq!(mime_type(bundle.get("icon/07").unwrap()), "image/png");
        assert_eq!(mime_type(bundle.get("card/012").unwrap()), "image/jpeg");
    }

    #[test]
    fn rejects_garbage() {
        assert!(ImageBundle::parse(b"nope").is_err());
        assert!(ImageBundle::parse(b"RFTG\x01000\x000000099\x00short").is_err());
        assert!(ImageBundle::parse(b"RFTG\x09").is_err());
    }

    #[test]
    fn reads_the_real_bundle() {
        let path = rftg_engine::default_data_dir().join("images.data");
        let bundle = ImageBundle::load(&path).unwrap();
        assert!(bundle.get("cardback").is_some());
        assert!(bundle.get("card/000").is_some());
        assert!(bundle.len() > 300);
    }
}
