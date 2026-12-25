use anyhow::{Result, ensure};
use smoke_todo_core::{
    Store,
    excel::{Paste, clipboard},
    image::{DynamicImage, RgbaImage},
};

pub fn image(clipboard: &mut arboard::Clipboard) -> Result<Option<DynamicImage>> {
    let data = match clipboard.get_image() {
        Ok(data) => data,
        Err(arboard::Error::ContentNotAvailable) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        data.width.saturating_mul(data.height) <= 32_000_000,
        "이미지 해상도 한도를 넘었습니다"
    );
    let rgba = RgbaImage::from_raw(
        data.width as u32,
        data.height as u32,
        data.bytes.into_owned(),
    )
    .ok_or_else(|| anyhow::anyhow!("Invalid clipboard pixels"))?;
    Ok(Some(DynamicImage::ImageRgba8(rgba)))
}

pub struct ExcelClipboard {
    pub html: String,
    pub image: Option<DynamicImage>,
}

impl ExcelClipboard {
    pub fn read() -> Result<Self> {
        let (html, sequence) = clipboard::read()?;
        let image = image(&mut arboard::Clipboard::new()?)?;
        ensure!(
            clipboard::sequence() == sequence,
            "복사된 표가 바뀌었습니다. 다시 붙여넣으세요"
        );
        Ok(Self { html, image })
    }

    pub fn save(&self, store: &Store, request: Paste) -> Result<serde_json::Value> {
        store.save_excel(request, &self.html, self.image.as_ref())
    }
}
