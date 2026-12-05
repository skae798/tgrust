use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use tgrust::model;
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, PartialEq, Eq, PartialOrd, Ord)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
#[serde(rename_all = "snake_case")]
pub enum TextStyle {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Spoiler,
}

impl From<model::TextStyle> for TextStyle {
    fn from(style: model::TextStyle) -> Self {
        match style {
            model::TextStyle::Bold => Self::Bold,
            model::TextStyle::Italic => Self::Italic,
            model::TextStyle::Underline => Self::Underline,
            model::TextStyle::Strike => Self::Strike,
            model::TextStyle::Code => Self::Code,
            model::TextStyle::Spoiler => Self::Spoiler,
        }
    }
}
impl From<TextStyle> for model::TextStyle {
    fn from(style: TextStyle) -> Self {
        match style {
            TextStyle::Bold => Self::Bold,
            TextStyle::Italic => Self::Italic,
            TextStyle::Underline => Self::Underline,
            TextStyle::Strike => Self::Strike,
            TextStyle::Code => Self::Code,
            TextStyle::Spoiler => Self::Spoiler,
        }
    }
}

/// JavaScript/Telegram UTF-16 offsets, never byte indices into Rust strings.
#[derive(Clone, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct TextSpan {
    pub start: u32,
    pub end: u32,
    pub style: TextStyle,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct TextLink {
    pub start: u32,
    pub end: u32,
    pub uri: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct FormattedText {
    pub text: String,
    pub spans: Vec<TextSpan>,
}

impl TryFrom<FormattedText> for model::FormattedText {
    type Error = anyhow::Error;
    fn try_from(body: FormattedText) -> Result<Self> {
        let units = body.text.encode_utf16().count();
        ensure!(units <= 4096, "Сообщение длиннее 4096 символов");
        ensure!(
            body.spans.len() <= 512,
            "Слишком много фрагментов форматирования"
        );
        let mut boundaries = vec![None; units + 1];
        let mut position = 0;
        for (byte, ch) in body.text.char_indices() {
            boundaries[position] = Some(byte);
            position += ch.len_utf16();
        }
        boundaries[units] = Some(body.text.len());
        let mut spans = Vec::with_capacity(body.spans.len());
        for span in body.spans {
            let start = boundaries.get(span.start as usize).copied().flatten();
            let end = boundaries.get(span.end as usize).copied().flatten();
            let (Some(start), Some(end)) = (start, end) else {
                anyhow::bail!("Некорректная граница форматирования");
            };
            ensure!(start < end, "Пустой фрагмент форматирования");
            spans.push(model::TextSpan {
                range: start..end,
                style: span.style.into(),
            });
        }
        spans.sort_by_key(|span| (span.range.start, span.range.end, span.style));
        spans.dedup();
        Ok(Self {
            text: body.text,
            spans,
        })
    }
}

fn utf16_range(text: &str, range: std::ops::Range<usize>) -> Option<(u32, u32)> {
    text.get(range.clone()).filter(|text| !text.is_empty())?;
    Some((
        u32::try_from(text.get(..range.start)?.encode_utf16().count()).ok()?,
        u32::try_from(text.get(..range.end)?.encode_utf16().count()).ok()?,
    ))
}

pub fn spans(text: &str, styles: &[model::TextSpan]) -> Vec<TextSpan> {
    styles
        .iter()
        .filter_map(|span| {
            let (start, end) = utf16_range(text, span.range.clone())?;
            Some(TextSpan {
                start,
                end,
                style: span.style.into(),
            })
        })
        .collect()
}

pub fn links(
    text: &str,
    explicit: &[model::TextLink],
    styles: &[model::TextSpan],
) -> Vec<TextLink> {
    let overlaps =
        |a: &std::ops::Range<usize>, b: &std::ops::Range<usize>| a.start < b.end && b.start < a.end;
    let automatic = tgrust::links::in_text(text).into_iter().filter(|link| {
        !explicit
            .iter()
            .any(|item| overlaps(&link.range, &item.range))
    });
    explicit
        .iter()
        .cloned()
        .chain(automatic)
        .filter(|link| {
            !styles.iter().any(|span| {
                span.style == model::TextStyle::Code && overlaps(&link.range, &span.range)
            })
        })
        .filter_map(|link| {
            let (start, end) = utf16_range(text, link.range)?;
            Some(TextLink {
                start,
                end,
                uri: tgrust::links::normalize(&link.uri)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_offsets_roundtrip_and_reject_split_surrogates_or_out_of_bounds() {
        let text = "😀Привет e\u{301}";
        let original = vec![model::TextSpan {
            range: 4..16,
            style: model::TextStyle::Bold,
        }];
        let encoded = spans(text, &original);
        assert_eq!((encoded[0].start, encoded[0].end), (2, 8));
        let decoded = model::FormattedText::try_from(FormattedText {
            text: text.into(),
            spans: encoded,
        })
        .unwrap();
        assert_eq!(decoded.spans, original);
        for (start, end) in [(1, 2), (0, 1), (4, 99), (3, 3), (5, 2)] {
            assert!(
                model::FormattedText::try_from(FormattedText {
                    text: text.into(),
                    spans: vec![TextSpan {
                        start,
                        end,
                        style: TextStyle::Bold
                    }]
                })
                .is_err()
            );
        }
        assert!(
            spans(
                text,
                &[model::TextSpan {
                    range: 1..4,
                    style: model::TextStyle::Bold
                }]
            )
            .is_empty()
        );
    }

    #[test]
    fn links_reuse_safe_core_normalization_and_exclude_code() {
        let text = "https://example.org click";
        let explicit = vec![model::TextLink {
            range: 20..25,
            uri: "javascript:alert(1)".into(),
        }];
        let visible = links(text, &explicit, &[]);
        assert_eq!(visible.len(), 1);
        assert!(visible[0].uri.starts_with("https://example.org"));
        assert!(
            links(
                text,
                &explicit,
                &[model::TextSpan {
                    range: 0..19,
                    style: model::TextStyle::Code
                }]
            )
            .is_empty()
        );
    }
}
