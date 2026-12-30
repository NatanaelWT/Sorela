//! Word-like rich block document model stored as JSON in `entries.doc_json`.
//! Mirrors plain text back to `entries.body` so Agenda search & task counters work seamlessly.

use serde::{Deserialize, Serialize};

pub const FONTS: &[&str] = &[
    "Segoe UI Variable Text",
    "Calibri",
    "Georgia",
    "Times New Roman",
    "Cascadia Mono",
];

pub const SIZES: &[i32] = &[11, 12, 13, 14, 16, 18, 20, 24, 28];

pub const KIND_PARAGRAPH: i32 = 0;
pub const KIND_HEADING: i32 = 1;
pub const KIND_SUBHEADING: i32 = 2;
pub const KIND_BULLET: i32 = 3;
pub const KIND_CHECK: i32 = 4;
pub const KIND_IMAGE: i32 = 5;
pub const KIND_FILE: i32 = 6;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DocBlock {
    pub kind: i32,
    pub text: String,
    pub checked: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub font_family: String,
    pub font_size: i32,
    pub align: i32, // 0=left, 1=center, 2=right
    pub att_id: i32,
    pub caption: String,
}

impl Default for DocBlock {
    fn default() -> Self {
        Self {
            kind: KIND_PARAGRAPH,
            text: String::new(),
            checked: false,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            font_family: FONTS[0].to_string(),
            font_size: 13,
            align: 0,
            att_id: 0,
            caption: String::new(),
        }
    }
}

impl DocBlock {
    pub fn paragraph(text: &str) -> Self {
        Self {
            text: text.to_string(),
            ..Self::default()
        }
    }

    pub fn heading(text: &str) -> Self {
        Self {
            kind: KIND_HEADING,
            text: text.to_string(),
            bold: true,
            font_size: 20,
            ..Self::default()
        }
    }

    pub fn subheading(text: &str) -> Self {
        Self {
            kind: KIND_SUBHEADING,
            text: text.to_string(),
            bold: true,
            font_size: 16,
            ..Self::default()
        }
    }

    pub fn bullet(text: &str) -> Self {
        Self {
            kind: KIND_BULLET,
            text: text.to_string(),
            ..Self::default()
        }
    }

    pub fn check(text: &str, checked: bool) -> Self {
        Self {
            kind: KIND_CHECK,
            text: text.to_string(),
            checked,
            ..Self::default()
        }
    }

    pub fn image(att_id: i32, caption: &str) -> Self {
        Self {
            kind: KIND_IMAGE,
            att_id,
            caption: caption.to_string(),
            ..Self::default()
        }
    }

    pub fn file(att_id: i32, caption: &str) -> Self {
        Self {
            kind: KIND_FILE,
            att_id,
            caption: caption.to_string(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NoteDoc {
    pub blocks: Vec<DocBlock>,
}

impl NoteDoc {
    pub fn empty() -> Self {
        Self {
            blocks: vec![DocBlock::paragraph("")],
        }
    }

    pub fn ensure_non_empty(&mut self) {
        if self.blocks.is_empty() {
            self.blocks.push(DocBlock::paragraph(""));
        }
    }

    pub fn from_markdown_body(body: &str) -> Self {
        if body.trim().is_empty() {
            return Self::empty();
        }
        let mut blocks = Vec::new();
        for raw in body.lines() {
            let trimmed = raw.trim_start();
            if let Some(rest) = trimmed.strip_prefix("## ") {
                blocks.push(DocBlock::subheading(rest));
            } else if let Some(rest) = trimmed.strip_prefix("# ") {
                blocks.push(DocBlock::heading(rest));
            } else if let Some(rest) = trimmed
                .strip_prefix("- [x] ")
                .or_else(|| trimmed.strip_prefix("- [X] "))
            {
                blocks.push(DocBlock::check(rest, true));
            } else if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
                blocks.push(DocBlock::check(rest, false));
            } else if let Some(rest) = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
            {
                blocks.push(DocBlock::bullet(rest));
            } else {
                blocks.push(DocBlock::paragraph(raw));
            }
        }
        let mut doc = Self { blocks };
        doc.ensure_non_empty();
        doc
    }

    pub fn from_json_or_body(doc_json: &str, body: &str) -> Self {
        let trimmed = doc_json.trim();
        if !trimmed.is_empty()
            && let Ok(mut parsed) = serde_json::from_str::<NoteDoc>(trimmed)
        {
            parsed.ensure_non_empty();
            return parsed;
        }
        Self::from_markdown_body(body)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn to_plain_body(&self) -> String {
        let mut lines = Vec::with_capacity(self.blocks.len());
        for b in &self.blocks {
            match b.kind {
                KIND_HEADING => {
                    if !b.text.trim().is_empty() {
                        lines.push(format!("# {}", b.text.trim_end()));
                    }
                }
                KIND_SUBHEADING => {
                    if !b.text.trim().is_empty() {
                        lines.push(format!("## {}", b.text.trim_end()));
                    }
                }
                KIND_BULLET => {
                    if !b.text.trim().is_empty() {
                        lines.push(format!("- {}", b.text.trim_end()));
                    }
                }
                KIND_CHECK => {
                    let mark = if b.checked { "x" } else { " " };
                    lines.push(format!("- [{mark}] {}", b.text.trim_end()));
                }
                KIND_IMAGE => {
                    if !b.caption.trim().is_empty() {
                        lines.push(format!("[Gambar: {}]", b.caption.trim()));
                    }
                }
                KIND_FILE => {
                    if !b.caption.trim().is_empty() {
                        lines.push(format!("[File: {}]", b.caption.trim()));
                    }
                }
                _ => {
                    lines.push(b.text.clone());
                }
            }
        }
        lines.join("\n").trim().to_string()
    }

    /// Returns `(words, check_done, check_total, attachment_count)`.
    pub fn counts(&self) -> (i32, i32, i32, i32) {
        let mut words = 0i32;
        let mut done = 0i32;
        let mut total = 0i32;
        let mut atts = 0i32;
        for b in &self.blocks {
            match b.kind {
                KIND_IMAGE | KIND_FILE => {
                    if b.att_id > 0 {
                        atts += 1;
                    }
                }
                KIND_CHECK => {
                    words += b.text.split_whitespace().count() as i32;
                    if !b.text.trim().is_empty() {
                        total += 1;
                        if b.checked {
                            done += 1;
                        }
                    }
                }
                _ => {
                    words += b.text.split_whitespace().count() as i32;
                }
            }
        }
        (words, done, total, atts)
    }

    pub fn font_short_name(family: &str) -> &'static str {
        match family {
            "Calibri" => "Calibri",
            "Georgia" => "Georgia",
            "Times New Roman" => "Times",
            "Cascadia Mono" => "Mono",
            _ => "Segoe UI",
        }
    }

    pub fn next_font(family: &str) -> String {
        let idx = FONTS.iter().position(|f| *f == family).unwrap_or(0);
        FONTS[(idx + 1) % FONTS.len()].to_string()
    }

    pub fn step_size(size: i32, delta: i32) -> i32 {
        let idx = SIZES
            .iter()
            .position(|&s| s >= size)
            .unwrap_or(SIZES.len() - 1) as i32;
        let next = (idx + delta).clamp(0, SIZES.len() as i32 - 1) as usize;
        SIZES[next]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_and_json_roundtrip() {
        let src = "# Rencana\n## Sub\nParagraf biasa\n- Poin satu\n- [ ] Belum\n- [x] Sudah";
        let doc = NoteDoc::from_markdown_body(src);
        assert_eq!(doc.blocks.len(), 6);
        assert_eq!(doc.blocks[0].kind, KIND_HEADING);
        assert_eq!(doc.blocks[1].kind, KIND_SUBHEADING);
        assert_eq!(doc.blocks[3].kind, KIND_BULLET);
        assert_eq!(doc.blocks[4].kind, KIND_CHECK);
        assert!(!doc.blocks[4].checked);
        assert!(doc.blocks[5].checked);

        let json = doc.to_json();
        let back = NoteDoc::from_json_or_body(&json, "");
        assert_eq!(back, doc);
        assert_eq!(back.to_plain_body(), src);
        let (words, done, total, atts) = back.counts();
        assert_eq!(words, 8);
        assert_eq!((done, total, atts), (1, 2, 0));
    }

    #[test]
    fn font_and_size_helpers() {
        assert_eq!(NoteDoc::step_size(13, 1), 14);
        assert_eq!(NoteDoc::step_size(13, -1), 12);
        assert_eq!(NoteDoc::step_size(28, 1), 28);
        assert_eq!(NoteDoc::step_size(11, -1), 11);
        assert_eq!(NoteDoc::next_font(FONTS[0]), FONTS[1]);
        assert_eq!(NoteDoc::next_font(FONTS[FONTS.len() - 1]), FONTS[0]);
    }
}
