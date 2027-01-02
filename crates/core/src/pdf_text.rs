//! Current-page selection geometry. Only the resource-limited helper parses PDFs.
//! Normalized coordinates refer to the visible (cropped, rotated) page.
use pdf_extract::{Document, MediaBox, OutputDev, OutputError, Transform};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

#[derive(Default, Serialize, Deserialize)]
pub struct Page {
    pub text: String,
    pub aspect: f32,
    pub glyphs: Vec<Glyph>,
}

#[derive(Serialize, Deserialize)]
pub struct Glyph {
    pub rect: [f32; 4],
    pub start: usize,
    pub end: usize,
}

#[derive(Default)]
struct Collector {
    page: Page,
    crop: Option<[f64; 4]>,
    rotation: i64,
    last: Option<(f64, f64)>,
}

impl Collector {
    fn point(&self, x: f64, y: f64) -> (f32, f32) {
        let [l, b, r, t] = self.crop.unwrap();
        let x = ((x - l) / (r - l)) as f32;
        let y = ((t - y) / (t - b)) as f32;
        match self.rotation {
            90 => (1. - y, x),
            180 => (1. - x, 1. - y),
            270 => (y, 1. - x),
            _ => (x, y),
        }
    }
}

impl OutputDev for Collector {
    fn begin_page(
        &mut self,
        _: u32,
        m: &MediaBox,
        _: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), OutputError> {
        let [l, b, r, t] = self.crop.unwrap_or([m.llx, m.lly, m.urx, m.ury]);
        let (l, b, r, t) = (l.max(m.llx), b.max(m.lly), r.min(m.urx), t.min(m.ury));
        if !l.is_finite() || !b.is_finite() || !r.is_finite() || !t.is_finite() || r <= l || t <= b {
            return Err(io::Error::other("Invalid page bounds").into());
        }
        self.crop = Some([l, b, r, t]);
        let ratio = ((r - l) / (t - b)) as f32;
        let aspect = if self.rotation % 180 == 0 {
            ratio
        } else {
            1. / ratio
        };
        if !aspect.is_finite() || aspect <= 0. {
            return Err(io::Error::other("Invalid page aspect").into());
        }
        self.page.aspect = aspect;
        Ok(())
    }
    fn begin_word(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
    fn end_word(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
    fn end_page(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
    fn end_line(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
    fn output_character(
        &mut self,
        m: &Transform,
        width: f64,
        _: f64,
        size: f64,
        text: &str,
    ) -> Result<(), OutputError> {
        if self.page.glyphs.len() >= 32000 || self.page.text.len() + text.len() > 256 * 1024 {
            return Err(io::Error::other("Page text exceeds preview limit").into());
        }
        if text.is_empty() || text.contains('\0') {
            return Ok(());
        }
        let (x, y) = (m.m31, m.m32);
        let w = width * size;
        let h = size.abs() * m.m21.hypot(m.m22);
        let mut rect = [1f32, 1., 0., 0.];
        for u in [0., w] {
            for v in [-0.2 * size, 0.8 * size] {
                let (a, b) = self.point(x + u * m.m11 + v * m.m21, y + u * m.m12 + v * m.m22);
                rect = [
                    rect[0].min(a),
                    rect[1].min(b),
                    rect[2].max(a),
                    rect[3].max(b),
                ];
            }
        }
        if rect[0] >= rect[2] || rect[1] >= rect[3] {
            return Ok(());
        }
        if let Some((end, baseline)) = self.last {
            if (baseline - y).abs() > 0.6 * h && m.m11.abs() >= m.m12.abs() {
                self.page.text.push('\n');
            } else if x - end > 0.16 * h && !self.page.text.ends_with(' ') && !text.starts_with(' ')
            {
                self.page.text.push(' ');
            }
        }
        self.last = Some((x + w * m.m11, y));
        let start = self.page.text.len();
        self.page.text.push_str(text);
        self.page.glyphs.push(Glyph {
            rect: rect.map(|v| v.clamp(0., 1.)),
            start,
            end: self.page.text.len(),
        });
        Ok(())
    }
}

fn extract(doc: &Document, number: u32) -> Option<Page> {
    let mut id = *doc.get_pages().get(&number)?;
    let mut out = Collector::default();
    let mut rotation = None;
    for _ in 0..32 {
        let dict = doc.get_object(id).ok()?.as_dict().ok()?;
        if rotation.is_none() {
            rotation = dict
                .get_deref(b"Rotate", doc)
                .ok()
                .and_then(|v| v.as_i64().ok());
        }
        if out.crop.is_none() {
            if let Ok(v) = dict.get_deref(b"CropBox", doc) {
                let a = v.as_array().ok()?;
                out.crop = Some(
                    a.iter()
                        .map(|n| n.as_float().ok().map(f64::from))
                        .collect::<Option<Vec<_>>>()?
                        .try_into()
                        .ok()?,
                );
            }
        }
        let Ok(parent) = dict.get(b"Parent") else {
            break;
        };
        id = parent.as_reference().ok()?;
    }
    out.rotation = rotation.unwrap_or(0).rem_euclid(360);
    pdf_extract::output_doc_page(doc, &mut out, number).ok()?;
    (!out.page.text.trim().is_empty()).then_some(out.page)
}

pub(crate) fn helper(path: &Path, index: u32) -> Option<()> {
    if !path.extension()?.eq_ignore_ascii_case("pdf") {
        return None;
    }
    let path = crate::preview_host::validate_document(path).ok()?;
    let doc = Document::load(path).ok()?;
    if doc.is_encrypted() {
        return None;
    }
    let page = extract(&doc, index.checked_add(1)?)?;
    serde_json::to_writer(io::stdout().lock(), &page).ok()
}

#[test]
fn extracts_only_requested_page_and_maps_cropped_rotated_text() {
    use pdf_extract::{Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 20 80 Td (Hello) Tj ET".to_vec(),
    ));
    let page = doc.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>content,
        "Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>font}}},
    );
    doc.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![page.into()],
        "MediaBox"=>vec![0.into(),0.into(),200.into(),100.into()],
        "CropBox"=>vec![10.into(),0.into(),190.into(),100.into()],"Rotate"=>90}
        .into(),
    );
    let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", root);
    let result = extract(&doc, 1).unwrap();
    assert_eq!(result.text, "Hello");
    assert_eq!(result.glyphs.len(), 5);
    assert!((result.aspect - 100. / 180.).abs() < 0.001);
    let r = result.glyphs[0].rect;
    assert!((r[1] - 10. / 180.).abs() < 0.001 && r[0] < 0.8 && r[2] > 0.8);
    assert!(extract(&doc, 2).is_none());
}
