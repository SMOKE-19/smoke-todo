use super::*;
use crate::model::{Resource, id, now};
use anyhow::Context;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
};

const MAX_IMAGE: u64 = 64 * 1024 * 1024;

pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "File exceeded size limit");
    Ok(bytes)
}

impl Store {
    pub fn import_image(
        &self,
        key: &str,
        path: &Path,
        task: Option<&str>,
        index: bool,
    ) -> Result<Value> {
        let file = File::open(path)?;
        ensure!(
            file.metadata()?.len() <= MAX_IMAGE,
            "Image file exceeded size limit"
        );
        let mut reader = ImageReader::new(BufReader::new(file)).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("이미지");
        let decoder = reader.into_decoder()?;
        let (width, height) = decoder.dimensions();
        ensure!(
            u64::from(width) * u64::from(height) <= 32_000_000,
            "Image exceeded pixel limit"
        );
        self.save_image(
            key,
            &DynamicImage::from_decoder(decoder)?,
            title,
            task,
            index,
        )
    }

    pub fn save_image(
        &self,
        key: &str,
        image: &DynamicImage,
        title: &str,
        task: Option<&str>,
        index: bool,
    ) -> Result<Value> {
        checked_key(key)?;
        ensure!(
            u64::from(image.width()) * u64::from(image.height()) <= 32_000_000,
            "Image exceeded pixel limit"
        );
        // Encode outside the database lock. Staging files are unique for concurrent imports.
        let staging = self.root.join(format!("cache/staging/{}.part", id()));
        let staged_thumbnail = staging.with_extension("thumb");
        let result = (|| {
            write_png(image, &staging)?;
            let hash = png_hash(&staging)?;
            let request =
                json!({ "image": hash, "task": task, "title": title, "index": index }).to_string();
            let created = now();
            let path = format!(
                "assets/captures/{}/{}/{}.png",
                &created[..4],
                &created[5..7],
                hash
            );
            let full_path = self.root.join(&path);
            let thumbnail = self.root.join(format!("cache/thumbnails/{hash}.png"));
            write_png(&image.thumbnail(384, 384), &staged_thumbnail)?;
            let mut db = self.db()?;
            let tx = db.transaction()?;
            if let Some(result) = previous_result(&tx, key, &request)? {
                return Ok(result);
            }
            let existing: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM resources WHERE source_type='CAPTURE' AND source_key=?1)",
                [&hash], |r| r.get(0),
            )?;
            let resource = Resource {
                id: id(),
                resource_type: "IMAGE".into(),
                source_type: "CAPTURE".into(),
                source_key: hash.clone(),
                local_path: Some(path),
                content_hash: Some(hash),
                created_at: created.clone(),
                captured_at: Some(created),
                title: title.into(),
                description: String::new(),
                indexing_status: if index { "INDEXED" } else { "SKIPPED" }.into(),
            };
            let audit = Audit {
                key: Some(key),
                correlation: key,
                actor: "USER",
            };
            let value = commands::save_resource(&tx, &audit, resource, task)?;
            remember(&tx, key, &request, &value)?;
            if !existing {
                fs::create_dir_all(full_path.parent().context("Missing asset parent")?)?;
                fs::rename(&staging, &full_path)?;
                if let Err(error) = fs::rename(&staged_thumbnail, &thumbnail) {
                    let _ = fs::remove_file(&full_path);
                    return Err(error.into());
                }
            }
            let committed = tx.commit();
            if committed.is_err() && !existing {
                let _ = fs::remove_file(&full_path);
                let _ = fs::remove_file(&thumbnail);
            }
            committed?;
            drop(db);
            self.notify();
            Ok(value)
        })();
        let _ = fs::remove_file(staging);
        let _ = fs::remove_file(staged_thumbnail);
        result
    }

    pub fn asset(&self, resource: &str, thumb: bool) -> Result<Vec<u8>> {
        let asset: String =
            self.db()?
                .query_row("SELECT body FROM resources WHERE id=?1", [resource], |r| {
                    r.get(0)
                })?;
        let value: Resource = serde_json::from_str(&asset)?;
        let hash = value.content_hash.context("Resource has no image")?;
        let path = if thumb {
            format!("cache/thumbnails/{hash}.png")
        } else {
            value
                .local_path
                .as_ref()
                .context("Image is missing")?
                .clone()
        };
        if thumb && !self.root.join(&path).exists() {
            let original = self
                .root
                .join(value.local_path.context("Image is missing")?);
            let mut reader = ImageReader::open(original)?.with_guessed_format()?;
            let mut limits = Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(128 * 1024 * 1024);
            reader.limits(limits);
            let image = reader.decode()?.thumbnail(384, 384);
            let staging = self.root.join(format!("cache/staging/{}.thumb", id()));
            let result = (|| {
                write_png(&image, &staging)?;
                let bytes = read_bounded(&staging, MAX_IMAGE)?;
                // Another reader may already have rebuilt this disposable cache entry.
                let _ = fs::rename(&staging, self.root.join(&path));
                Ok(bytes)
            })();
            let _ = fs::remove_file(staging);
            return result;
        }
        read_bounded(&self.root.join(path), MAX_IMAGE)
    }
}

fn write_png(image: &DynamicImage, path: &Path) -> Result<()> {
    let mut file = BufWriter::new(File::create(path)?);
    image.write_to(&mut file, ImageFormat::Png)?;
    file.flush()?;
    ensure!(
        file.get_ref().metadata()?.len() <= MAX_IMAGE,
        "Encoded PNG exceeded size limit"
    );
    Ok(())
}

pub(crate) fn png_hash(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 32 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
