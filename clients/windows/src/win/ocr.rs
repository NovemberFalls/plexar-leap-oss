//! The text in a picture, read by Windows itself on this computer.

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

/// The pieces of text in a packed BGRA picture with their `[x, y, w, h]` in its pixels, in reading order.
pub fn read(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<(String, [f64; 4])>, String> {
    let run = || -> windows::core::Result<_> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let writer = DataWriter::new()?;
        writer.WriteBytes(bgra)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Bgra8,
            width as i32,
            height as i32,
        )?;
        let mut out = Vec::new();
        for line in engine.RecognizeAsync(&bitmap)?.join()?.Lines()? {
            let mut words = Vec::new();
            for w in line.Words()? {
                let r = w.BoundingRect()?;
                words.push((w.Text()?.to_string(), [r.X, r.Y, r.Width, r.Height].map(f64::from)));
            }
            out.extend(pieces(words));
        }
        Ok(out)
    };
    run().map_err(|e| format!("reading the picture: {e}"))
}

/// Words with a wide gap between them are two things, such as a name and the button at the end of its row.
fn pieces(words: Vec<(String, [f64; 4])>) -> Vec<(String, [f64; 4])> {
    let mut out: Vec<(String, [f64; 4])> = Vec::new();
    for (text, [x, y, w, h]) in words {
        match out.last_mut() {
            Some((said, r)) if x - (r[0] + r[2]) < 1.2 * h.max(r[3]) => {
                said.push(' ');
                said.push_str(&text);
                let (right, bottom) = ((x + w).max(r[0] + r[2]), (y + h).max(r[1] + r[3]));
                r[1] = r[1].min(y);
                (r[2], r[3]) = (right - r[0], bottom - r[1]);
            }
            _ => out.push((text, [x, y, w, h])),
        }
    }
    out.retain(|(text, _)| text.chars().any(char::is_alphanumeric));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_gap_makes_two_pieces() {
        let word = |t: &str, x: f64| (t.to_string(), [x, 10.0, 40.0, 12.0]);
        let found = pieces(vec![
            word("Living", 0.0),
            word("room", 45.0),
            word("Connect", 300.0),
            word("|", 500.0),
        ]);
        assert_eq!(found[0], ("Living room".into(), [0.0, 10.0, 85.0, 12.0]));
        assert_eq!((found.len(), found[1].0.as_str()), (2, "Connect"));
    }

    /// Drawn with GDI, read back by Windows.
    #[test]
    fn words_in_a_picture_are_read() {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::*;
        use windows::core::w;
        super::super::init().unwrap();
        if OcrEngine::TryCreateFromUserProfileLanguages().is_err() {
            return; // no language with a reader on this computer
        }
        let (w, h) = (600, 120);
        // SAFETY: GDI objects of this test, used and freed on this thread; `bits` holds w*h pixels until the end.
        let data = unsafe {
            let dc = CreateCompatibleDC(None);
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            (info.bmiHeader.biWidth, info.bmiHeader.biHeight) = (w, -h);
            (info.bmiHeader.biPlanes, info.bmiHeader.biBitCount) = (1, 32);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            SelectObject(dc, bitmap.into());
            FillRect(
                dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
                HBRUSH(GetStockObject(WHITE_BRUSH).0),
            );
            let font = CreateFontW(
                28,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            );
            SelectObject(dc, font.into());
            let _ = TextOutW(dc, 20, 40, &"Living room".encode_utf16().collect::<Vec<_>>());
            let _ = TextOutW(dc, 420, 40, &"Connect".encode_utf16().collect::<Vec<_>>());
            let _ = GdiFlush();
            std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec()
        };
        let found = read(w as u32, h as u32, &data).unwrap();
        let connect = found
            .iter()
            .find(|f| f.0 == "Connect")
            .unwrap_or_else(|| panic!("{found:?}"));
        assert!((410.0..430.0).contains(&connect.1[0]), "{found:?}");
        assert!(found.iter().any(|f| f.0 == "Living room"), "{found:?}");
    }
}
