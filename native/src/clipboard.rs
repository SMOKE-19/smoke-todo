use smoke_todo_core::image::{DynamicImage, RgbaImage};

pub enum Clipboard {
    Text(String),
    Image(DynamicImage),
}

pub fn read(kind: &str) -> Result<Clipboard, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    match kind {
        "text" => Ok(Clipboard::Text(
            clipboard.get_text().map_err(|e| e.to_string())?,
        )),
        "image" => {
            let data = clipboard.get_image().map_err(|e| e.to_string())?;
            if data.width.saturating_mul(data.height) > 32_000_000 {
                return Err("이미지 해상도 한도를 넘었습니다".into());
            }
            let rgba = RgbaImage::from_raw(
                data.width as u32,
                data.height as u32,
                data.bytes.into_owned(),
            )
            .ok_or("Invalid clipboard pixels")?;
            Ok(Clipboard::Image(DynamicImage::ImageRgba8(rgba)))
        }
        _ => Err("Unknown clipboard type".into()),
    }
}

pub fn paste_excel(
    store: &smoke_todo_core::Store,
    request: smoke_todo_core::excel::Paste,
) -> Result<serde_json::Value, String> {
    use smoke_todo_core::excel::clipboard;
    let (html, sequence) = clipboard::read().map_err(|e| e.to_string())?;
    let image = match read("image") {
        Ok(Clipboard::Image(image)) => Some(image),
        _ => None,
    };
    if clipboard::sequence() != sequence {
        return Err("복사된 표가 바뀌었습니다. 다시 붙여넣으세요".into());
    }
    store
        .save_excel(request, &html, image.as_ref())
        .map_err(|e| e.to_string())
}
