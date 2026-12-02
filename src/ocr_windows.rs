use anyhow::{Context, Result, bail, ensure};
use std::sync::Once;
use windows::{
    Globalization::Language,
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    },
    Media::Ocr::OcrEngine,
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
    Win32::{
        Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK},
        System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx, CoUninitialize},
    },
};

const MAX_INPUT_PIXELS: u64 = 32_000_000;

static MTA_INIT: Once = Once::new();

fn pin_process_mta() {
    MTA_INIT.call_once(|| {
        // Keep the process MTA alive across ComGuard teardowns so windows-rs's
        // static WinRT FactoryCache never points at an unloaded COM apartment.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
}

enum ComGuard {
    OwnedMta,
    ExistingMta,
    ForeignSta,
}

impl ComGuard {
    fn init() -> Result<Self> {
        pin_process_mta();
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK {
            Ok(Self::OwnedMta)
        } else if hr == S_FALSE {
            Ok(Self::ExistingMta)
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self::ForeignSta)
        } else {
            Err(windows::core::Error::from(hr)).context("CoInitializeEx failed")
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if matches!(self, Self::OwnedMta | Self::ExistingMta) {
            unsafe { CoUninitialize() };
        }
    }
}

pub(crate) fn available_languages() -> Vec<String> {
    let Ok(_com) = ComGuard::init() else {
        return Vec::new();
    };
    available_language_entries()
        .into_iter()
        .map(|(_, tag)| tag)
        .collect()
}

fn available_language_entries() -> Vec<(Language, String)> {
    let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() else {
        return Vec::new();
    };
    let count = langs.Size().unwrap_or(0);
    let mut out = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if let Ok(lang) = langs.GetAt(idx)
            && let Ok(tag) = lang.LanguageTag()
        {
            out.push((lang, tag.to_string_lossy()));
        }
    }
    out
}

fn find_zh_hans_language(entries: &[(Language, String)]) -> Option<&Language> {
    entries
        .iter()
        .find(|(_, tag)| tag.eq_ignore_ascii_case("zh-hans-cn"))
        .or_else(|| {
            entries.iter().find(|(_, tag)| {
                let lower = tag.to_ascii_lowercase();
                lower.starts_with("zh-hans") || lower == "zh-cn"
            })
        })
        .map(|(lang, _)| lang)
}

fn choose_ocr_engine() -> Result<OcrEngine> {
    let entries = available_language_entries();
    let zh_hans = find_zh_hans_language(&entries);

    if let Ok(profile_engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        let profile_is_en = profile_engine
            .RecognizerLanguage()
            .and_then(|lang| lang.LanguageTag())
            .is_ok_and(|tag| tag.to_string_lossy().to_ascii_lowercase().starts_with("en"));
        if profile_is_en
            && let Some(zh) = zh_hans
            && let Ok(zh_engine) = OcrEngine::TryCreateFromLanguage(zh)
        {
            return Ok(zh_engine);
        }
        return Ok(profile_engine);
    }

    if let Some(zh) = zh_hans
        && let Ok(zh_engine) = OcrEngine::TryCreateFromLanguage(zh)
    {
        return Ok(zh_engine);
    }

    for (lang, _) in &entries {
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(lang) {
            return Ok(engine);
        }
    }

    bail!("image OCR requires a Windows OCR language pack")
}

fn scaled_dimensions(width: u32, height: u32, max_dim: u32) -> (u32, u32) {
    if width >= height {
        let scaled_h =
            (u64::from(height) * u64::from(max_dim) + u64::from(width) / 2) / u64::from(width);
        (max_dim, scaled_h.clamp(1, u64::from(max_dim)) as u32)
    } else {
        let scaled_w =
            (u64::from(width) * u64::from(max_dim) + u64::from(height) / 2) / u64::from(height);
        (scaled_w.clamp(1, u64::from(max_dim)) as u32, max_dim)
    }
}

fn push_capped_utf8(out: &mut String, chunk: &str, limit: usize) {
    let remaining = limit.saturating_sub(out.len());
    if remaining == 0 {
        return;
    }
    if chunk.len() <= remaining {
        out.push_str(chunk);
    } else {
        let mut end = remaining;
        while end > 0 && !chunk.is_char_boundary(end) {
            end -= 1;
        }
        out.push_str(&chunk[..end]);
    }
}

pub(crate) fn extract_text_from_bytes(bytes: &[u8]) -> Result<String> {
    ensure!(!bytes.is_empty(), "empty image input for OCR");
    ensure!(
        bytes.len() as u64 <= crate::image_decode::MAX_FILE_BYTES,
        "image exceeds OCR input size limit"
    );
    let com = ComGuard::init()?;
    if matches!(com, ComGuard::ForeignSta) {
        // Blocking WinRT IAsyncOperation::join on an STA thread risks deadlocking
        // message-pumped apartments; run on a scoped MTA worker thread instead.
        return std::thread::scope(|scope| {
            scope
                .spawn(|| -> Result<String> {
                    let _mta = ComGuard::init()?;
                    extract_text_inner(bytes)
                })
                .join()
                .map_err(|_| anyhow::anyhow!("Windows OCR worker thread panicked"))?
        });
    }
    extract_text_inner(bytes)
}

fn extract_text_inner(bytes: &[u8]) -> Result<String> {
    let stream = InMemoryRandomAccessStream::new().context("create in-memory OCR stream")?;
    let writer = DataWriter::CreateDataWriter(&stream).context("create OCR stream writer")?;
    writer
        .WriteBytes(bytes)
        .context("buffer image bytes for OCR")?;
    writer
        .StoreAsync()
        .context("start OCR stream write")?
        .join()
        .context("commit OCR stream bytes")?;
    let _ = writer.DetachStream();
    stream.Seek(0).context("rewind OCR image stream")?;

    let decoder = BitmapDecoder::CreateAsync(&stream)
        .context("create Windows BitmapDecoder")?
        .join()
        .context("decode image for OCR")?;
    let width = decoder
        .OrientedPixelWidth()
        .context("read oriented image width")?;
    let height = decoder
        .OrientedPixelHeight()
        .context("read oriented image height")?;
    ensure!(width > 0 && height > 0, "image has zero dimensions");
    ensure!(
        u64::from(width)
            .checked_mul(u64::from(height))
            .is_some_and(|px| px <= MAX_INPUT_PIXELS),
        "image exceeds OCR pixel limit"
    );

    let max_dim = OcrEngine::MaxImageDimension().context("query OcrEngine max dimension")?;
    let transform = BitmapTransform::new().context("create BitmapTransform")?;
    if max_dim > 0 && (width > max_dim || height > max_dim) {
        let (sw, sh) = scaled_dimensions(width, height, max_dim);
        transform.SetScaledWidth(sw)?;
        transform.SetScaledHeight(sh)?;
        transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    }

    let bitmap = decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .context("start SoftwareBitmap conversion")?
        .join()
        .context("decode SoftwareBitmap for OCR")?;

    let engine = choose_ocr_engine()?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .context("start Windows OCR recognition")?
        .join()
        .context("run Windows OCR recognition")?;
    let _ = bitmap.Close();

    let lines = result.Lines().context("read OCR result lines")?;
    let line_count = lines.Size().context("count OCR result lines")?;
    let limit = crate::MAX_DOCUMENT as usize;
    let mut output = String::new();
    for idx in 0..line_count {
        let text = lines.GetAt(idx)?.Text()?.to_string_lossy();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let first_char_len = trimmed.chars().next().map_or(0, char::len_utf8);
        let sep = usize::from(!output.is_empty());
        if output.len() + sep + first_char_len > limit {
            break;
        }
        if sep == 1 {
            output.push('\n');
        }
        push_capped_utf8(&mut output, trimmed, limit);
        if output.len() >= limit {
            break;
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_rejects_empty_oversized_and_garbage_inputs() {
        assert!(extract_text_from_bytes(b"").is_err());
        assert!(extract_text_from_bytes(b"not an image").is_err());
        let oversized = vec![0_u8; crate::image_decode::MAX_FILE_BYTES as usize + 1];
        assert!(extract_text_from_bytes(&oversized).is_err());
        let _ = available_languages();
    }

    #[test]
    fn push_capped_utf8_respects_multibyte_boundaries() {
        let mut out = String::from("ab");
        push_capped_utf8(&mut out, "你好", 5);
        assert_eq!(out, "ab你");
    }
}
