//! The sample files of `tests/samples/`, built from text written here (no outside content).
//! The build is deterministic, so a test checks the committed copies are current, and
//! `MANTHAN_MEDIA_WRITE_SAMPLES=1 cargo test -p manthan-media --test samples` rewrites them.
//!
//! `table.xls`, `speech.mp3` and `clip.mp4` need outside programs; `make-samples.sh` beside
//! them builds those.

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipWriter};

/// Every sample built here: file name and bytes.
#[must_use]
pub fn all() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("picture.png", picture(ImageFormat::Png)),
        ("picture.jpg", picture(ImageFormat::Jpeg)),
        ("picture.gif", small_picture(ImageFormat::Gif)),
        ("picture.webp", small_picture(ImageFormat::WebP)),
        ("report.docx", docx()),
        ("deck.pptx", pptx()),
        ("table.xlsx", xlsx()),
        ("table.ods", ods()),
        ("table.csv", CSV.as_bytes().to_vec()),
        ("pages.pdf", pdf()),
        ("notebook.ipynb", notebook()),
    ]
}

/// The rows of every table sample.
pub const CSV: &str = "crop,kg,planted,organic\nTomatoes,42,2026-04-01,true\nBeans,17,2026-05-10,false\nPeas,8.5,2026-03-20,true\n";

/// A 320×240 test pattern: colour bars over a gradient.
#[must_use]
pub fn pattern(width: u32, height: u32) -> RgbImage {
    let bars = [
        [230, 230, 230],
        [230, 230, 20],
        [20, 230, 230],
        [20, 230, 20],
        [230, 20, 230],
        [230, 20, 20],
        [20, 20, 230],
    ];
    RgbImage::from_fn(width, height, |x, y| {
        if y < height * 2 / 3 {
            let i = (x * 7 / width.max(1)) as usize;
            Rgb(bars[i.min(6)])
        } else {
            let v = u8::try_from(x * 255 / width.max(1)).unwrap_or(255);
            Rgb([v, v, v])
        }
    })
}

fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    // Encoding an in-memory image to a Vec does not fail for these formats.
    image.write_to(&mut out, format).unwrap_or_default();
    out.into_inner()
}

fn picture(format: ImageFormat) -> Vec<u8> {
    encode(&DynamicImage::ImageRgb8(pattern(320, 240)), format)
}

fn small_picture(format: ImageFormat) -> Vec<u8> {
    let img = RgbaImage::from_fn(64, 48, |x, y| {
        Rgba([
            u8::try_from(x * 4).unwrap_or(0),
            u8::try_from(y * 5).unwrap_or(0),
            120,
            255,
        ])
    });
    encode(&DynamicImage::ImageRgba8(img), format)
}

/// A 96×64 navy picture (the figure inside the documents).
#[must_use]
pub fn figure() -> Vec<u8> {
    encode(
        &DynamicImage::ImageRgb8(RgbImage::from_pixel(96, 64, Rgb([20, 30, 110]))),
        ImageFormat::Png,
    )
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        let method = if *name == "mimetype" {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        // The same bytes on every platform: the zip crate marks entries as made on DOS when
        // it runs on Windows unless told otherwise.
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(DateTime::default())
            .system(System::Unix);
        // Writing to memory does not fail.
        let _ = zip.start_file(*name, options);
        let _ = zip.write_all(data);
    }
    zip.finish().map(Cursor::into_inner).unwrap_or_default()
}

const RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const DOC_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn docx() -> Vec<u8> {
    let types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}"><Relationship Id="rId1" Type="{DOC_REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}"><Relationship Id="rId5" Type="{DOC_REL}/image" Target="media/image1.png"/><Relationship Id="rId9" Type="{DOC_REL}/hyperlink" Target="https://example.org/" TargetMode="External"/></Relationships>"#
    );
    let p = |style: &str, text: &str| {
        let style = if style.is_empty() {
            String::new()
        } else {
            format!(r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>"#)
        };
        format!(r#"<w:p>{style}<w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
    };
    let item = |text: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let cell = |text: &str| format!(r"<w:tc>{}</w:tc>", p("", text));
    let row = |a: &str, b: &str| format!(r"<w:tr>{}{}</w:tr>", cell(a), cell(b));
    let picture = r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let body = [
        p("Title", "Quarterly Garden Report"),
        p("Heading1", "Harvest"),
        p(
            "",
            "The tomato beds produced more than last year &amp; the beans held steady.",
        ),
        item("Tomatoes: 42 kg"),
        item("Beans: 17 kg"),
        format!(
            "<w:tbl>{}{}{}</w:tbl>",
            row("Crop", "Weight"),
            row("Tomatoes", "42"),
            row("Beans", "17")
        ),
        picture.to_owned(),
        p("Heading2", "Watering"),
        r"<w:p><w:r><w:t>Every Tuesday</w:t><w:tab/><w:t>and Friday.</w:t></w:r></w:p>".to_owned(),
    ]
    .concat();
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="{DOC_REL}"><w:body>{body}</w:body></w:document>"#
    );
    let figure = figure();
    zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", doc_rels.as_bytes()),
        ("word/media/image1.png", &figure),
    ])
}

fn pptx() -> Vec<u8> {
    let types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/></Types>"#;
    // The slide list puts slide3.xml second, so the order must come from presentation.xml.
    let presentation = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="{DOC_REL}"><p:sldIdLst><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId4"/><p:sldId id="258" r:id="rId3"/></p:sldIdLst></p:presentation>"#
    );
    let pres_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}"><Relationship Id="rId2" Type="{DOC_REL}/slide" Target="slides/slide1.xml"/><Relationship Id="rId3" Type="{DOC_REL}/slide" Target="slides/slide2.xml"/><Relationship Id="rId4" Type="{DOC_REL}/slide" Target="slides/slide3.xml"/></Relationships>"#
    );
    let slide = |texts: &[&str], picture: bool| {
        let mut shapes = String::new();
        for t in texts {
            let _ = write!(
                shapes,
                r"<p:sp><p:txBody><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:txBody></p:sp>"
            );
        }
        if picture {
            shapes.push_str(r#"<p:pic><p:blipFill><a:blip r:embed="rId7"/></p:blipFill></p:pic>"#);
        }
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{DOC_REL}"><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>"#
        )
    };
    let slide1 = slide(&["Welcome to the garden plan", "Spring 2026"], true);
    let slide2 = slide(&["Harvest in September"], false);
    let slide3 = slide(&["Plant beans in May &amp; June"], false);
    let slide1_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}"><Relationship Id="rId7" Type="{DOC_REL}/image" Target="../media/image1.png"/><Relationship Id="rId8" Type="{DOC_REL}/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#
    );
    let notes = r#"<?xml version="1.0" encoding="UTF-8"?><p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Say hello to everyone.</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#;
    let figure = figure();
    zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("ppt/presentation.xml", presentation.as_bytes()),
        ("ppt/_rels/presentation.xml.rels", pres_rels.as_bytes()),
        ("ppt/slides/slide1.xml", slide1.as_bytes()),
        ("ppt/slides/slide2.xml", slide2.as_bytes()),
        ("ppt/slides/slide3.xml", slide3.as_bytes()),
        ("ppt/slides/_rels/slide1.xml.rels", slide1_rels.as_bytes()),
        ("ppt/notesSlides/notesSlide1.xml", notes.as_bytes()),
        ("ppt/media/image1.png", &figure),
    ])
}

fn xlsx() -> Vec<u8> {
    let types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#;
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}"><Relationship Id="rId1" Type="{DOC_REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let workbook = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{DOC_REL}"><sheets><sheet name="Crops" sheetId="1" r:id="rId1"/><sheet name="Notes" sheetId="2" r:id="rId2"/></sheets></workbook>"#
    );
    let wb_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}"><Relationship Id="rId1" Type="{DOC_REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{DOC_REL}/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="{DOC_REL}/styles" Target="styles.xml"/></Relationships>"#
    );
    // Style 1 is a date (number format 14).
    let styles = r#"<?xml version="1.0" encoding="UTF-8"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>"#;
    let s = |r: &str, t: &str| format!(r#"<c r="{r}" t="inlineStr"><is><t>{t}</t></is></c>"#);
    let n = |r: &str, v: &str| format!(r#"<c r="{r}"><v>{v}</v></c>"#);
    let d = |r: &str, v: &str| format!(r#"<c r="{r}" s="1"><v>{v}</v></c>"#);
    let b = |r: &str, v: &str| format!(r#"<c r="{r}" t="b"><v>{v}</v></c>"#);
    let rows = [
        format!(
            "{}{}{}{}",
            s("A1", "crop"),
            s("B1", "kg"),
            s("C1", "planted"),
            s("D1", "organic")
        ),
        format!(
            "{}{}{}{}",
            s("A2", "Tomatoes"),
            n("B2", "42"),
            d("C2", "46113"),
            b("D2", "1")
        ),
        format!(
            "{}{}{}{}",
            s("A3", "Beans"),
            n("B3", "17"),
            d("C3", "46152"),
            b("D3", "0")
        ),
        format!(
            "{}{}{}{}",
            s("A4", "Peas"),
            n("B4", "8.5"),
            d("C4", "46101"),
            b("D4", "1")
        ),
    ];
    let mut data = String::new();
    for (i, r) in rows.iter().enumerate() {
        let _ = write!(data, r#"<row r="{}">{r}</row>"#, i + 1);
    }
    let sheet1 = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{data}</sheetData></worksheet>"#
    );
    let sheet2 = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1">{}</row><row r="2">{}</row></sheetData></worksheet>"#,
        s("A1", "note"),
        s("A2", "Water | weekly")
    );
    zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/styles.xml", styles.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
    ])
}

fn ods() -> Vec<u8> {
    let manifest = r#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;
    let s = |t: &str| {
        format!(
            r#"<table:table-cell office:value-type="string"><text:p>{t}</text:p></table:table-cell>"#
        )
    };
    let f = |v: &str| {
        format!(
            r#"<table:table-cell office:value-type="float" office:value="{v}"><text:p>{v}</text:p></table:table-cell>"#
        )
    };
    let d = |v: &str| {
        format!(
            r#"<table:table-cell office:value-type="date" office:date-value="{v}"><text:p>{v}</text:p></table:table-cell>"#
        )
    };
    let b = |v: &str| {
        format!(
            r#"<table:table-cell office:value-type="boolean" office:boolean-value="{v}"><text:p>{v}</text:p></table:table-cell>"#
        )
    };
    let rows = [
        [s("crop"), s("kg"), s("planted"), s("organic")].concat(),
        [s("Tomatoes"), f("42"), d("2026-04-01"), b("true")].concat(),
        [s("Beans"), f("17"), d("2026-05-10"), b("false")].concat(),
        [s("Peas"), f("8.5"), d("2026-03-20"), b("true")].concat(),
    ];
    let mut body = String::new();
    for r in rows {
        let _ = write!(body, "<table:table-row>{r}</table:table-row>");
    }
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.3"><office:body><office:spreadsheet><table:table table:name="Crops">{body}</table:table></office:spreadsheet></office:body></office:document-content>"#
    );
    zip(&[
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.spreadsheet",
        ),
        ("META-INF/manifest.xml", manifest.as_bytes()),
        ("content.xml", content.as_bytes()),
    ])
}

/// A three-page PDF: text, a picture with no text, text.
#[must_use]
pub fn pdf() -> Vec<u8> {
    let text_page = |text: &str| format!("BT /F1 18 Tf 72 700 Td ({text}) Tj ET");
    let pixels: Vec<u8> = (0..=255u8)
        .flat_map(|i| [i.wrapping_mul(16), 255 - i, 128])
        .collect();
    let page1 = text_page("Page one says hello from the sample PDF.");
    let page2 = "q 300 0 0 200 150 400 cm /Im1 Do Q".to_owned();
    let page3 = text_page("Page three closes the sample.");
    let page = |contents: u32, resources: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources {resources} /Contents {contents} 0 R >>"
        )
    };
    let stream = |data: &[u8], dict: &str| {
        let mut out = format!("<< {dict}/Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    };
    let font = "<< /Font << /F1 9 0 R >> >>";
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 5 0 R 7 0 R] /Count 3 >>".to_vec(),
        page(4, font).into_bytes(),
        stream(page1.as_bytes(), ""),
        page(6, "<< /XObject << /Im1 10 0 R >> >>").into_bytes(),
        stream(page2.as_bytes(), ""),
        page(8, font).into_bytes(),
        stream(page3.as_bytes(), ""),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        stream(
            &pixels,
            "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceRGB /BitsPerComponent 8 ",
        ),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(obj);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for o in offsets {
        let _ = writeln!(table, "{o:010} 00000 n ");
    }
    let _ = write!(
        table,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    );
    out.extend_from_slice(table.as_bytes());
    out
}

fn notebook() -> Vec<u8> {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.encode(small_picture(ImageFormat::Png));
    let nb = serde_json::json!({
        "nbformat": 4,
        "nbformat_minor": 5,
        "metadata": {"kernelspec": {"name": "python3", "language": "python", "display_name": "Python 3"}},
        "cells": [
            {"cell_type": "markdown", "metadata": {}, "source": ["# Garden numbers\n", "Totals per crop."]},
            {"cell_type": "code", "metadata": {}, "execution_count": 1, "source": ["kg = {'tomatoes': 42, 'beans': 17}\n", "print(sum(kg.values()))"],
             "outputs": [{"output_type": "stream", "name": "stdout", "text": ["59\n"]}]},
            {"cell_type": "code", "metadata": {}, "execution_count": 2, "source": "plot(kg)",
             "outputs": [{"output_type": "display_data", "metadata": {}, "data": {"image/png": png, "text/plain": ["<Figure size 64x48>"]}}]},
            {"cell_type": "code", "metadata": {}, "execution_count": 3, "source": "kg['peas']",
             "outputs": [{"output_type": "error", "ename": "KeyError", "evalue": "'peas'",
                          "traceback": ["\u{1b}[0;31mKeyError\u{1b}[0m: 'peas'"]}]}
        ]
    });
    let mut out = serde_json::to_vec_pretty(&nb).unwrap_or_default();
    out.push(b'\n');
    out
}
