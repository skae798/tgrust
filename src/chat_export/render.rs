use std::io::{self, Write};

use anyhow::Result;

use super::{Entry, Metadata, Page, page_name};
use crate::model::{ChatExportCounts, ChatExportOptions, ChatExportScope};

const STYLE: &str = "body{font:16px system-ui,sans-serif;max-width:58rem;margin:2rem auto;padding:0 1rem;background:#f7f7f7;color:#202124}article{background:white;border:1px solid #ddd;border-radius:12px;padding:1rem;margin:1rem 0}header,nav,summary,.meta{color:#555}nav a{margin-right:1rem}pre,.text{white-space:pre-wrap;overflow-wrap:anywhere;font-family:inherit}details pre{font:12px monospace;max-height:30rem;overflow:auto}img,video{display:block;max-width:100%;max-height:32rem;margin:.7rem 0}audio{max-width:100%}a{color:#145cb5}.media{margin:.5rem 0}.notice{padding:.7rem;border-left:3px solid #aaa}h1{overflow-wrap:anywhere}@media(prefers-color-scheme:dark){body{background:#202124;color:#eee}article{background:#292a2d;border-color:#555}header,nav,summary,.meta{color:#bbb}a{color:#8ab4f8}}";

fn escape(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        let replacement: &[u8] = match byte {
            b'&' => b"&amp;",
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'\"' => b"&quot;",
            b'\'' => b"&#39;",
            _ => continue,
        };
        output.write_all(&bytes[start..index])?;
        output.write_all(replacement)?;
        start = index + 1;
    }
    output.write_all(&bytes[start..])
}

struct Escaped<'a, W>(&'a mut W);

impl<W: Write> Write for Escaped<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        escape(self.0, bytes)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn text(output: &mut impl Write, value: &str) -> Result<()> {
    Ok(escape(output, value.as_bytes())?)
}

fn document(output: &mut impl Write, metadata: &Metadata) -> Result<()> {
    output.write_all(b"<!doctype html><html lang=\"ru\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src &#39;none&#39;; img-src &#39;self&#39; data:; media-src &#39;self&#39;; style-src &#39;unsafe-inline&#39;; base-uri &#39;none&#39;; form-action &#39;none&#39;\"><title>")?;
    text(output, &metadata.title)?;
    write!(output, "</title><style>{STYLE}</style><body><h1>")?;
    text(output, &metadata.title)?;
    output.write_all(b"</h1>")?;
    Ok(())
}

pub(super) fn header(
    output: &mut impl Write,
    metadata: &Metadata,
    page: u64,
    pages: u64,
) -> Result<()> {
    document(output, metadata)?;
    output.write_all("<nav><a href=\"index.html\">К архиву</a>".as_bytes())?;
    if page < pages {
        write!(output, "<a href=\"{}\">Старее</a>", page_name(page + 1))?;
    }
    if page > 1 {
        write!(output, "<a href=\"{}\">Новее</a>", page_name(page - 1))?;
    }
    write!(
        output,
        "</nav><p class=\"meta\">Часть {} из {pages} · от старых сообщений к новым</p>",
        pages - page + 1
    )?;
    Ok(())
}

pub(super) fn footer(output: &mut impl Write) -> Result<()> {
    Ok(output.write_all(b"</body></html>\n")?)
}

pub(super) fn entry(output: &mut impl Write, entry: &Entry, pages: &[Page]) -> Result<()> {
    write!(
        output,
        "<article id=\"message-{}\"><header><strong><bdi>",
        entry.id
    )?;
    text(output, &entry.sender)?;
    output.write_all("</bdi></strong> · <time>".as_bytes())?;
    text(output, &entry.date_utc)?;
    write!(output, "</time> · #{}", entry.id)?;
    if entry.edited {
        output.write_all(" · изменено".as_bytes())?;
    }
    output.write_all(b"</header>")?;
    if let Some(reply) = entry.reply_to {
        let page = pages.partition_point(|page| page.oldest > reply);
        if pages.get(page).is_some_and(|page| reply <= page.newest) {
            write!(
                output,
                "<p class=\"meta\">Ответ на <a href=\"{}#message-{reply}\">#{reply}</a></p>",
                page_name(page as u64 + 1)
            )?;
        } else {
            write!(
                output,
                "<p class=\"meta\">Ответ на #{reply} (вне экспорта)</p>"
            )?;
        }
    }
    if entry.omitted.is_some() {
        output.write_all(
            "<p class=\"notice\">Самоуничтожающееся содержимое не сохраняется в архив.</p>"
                .as_bytes(),
        )?;
    } else {
        output.write_all(b"<div class=\"text\" dir=\"auto\">")?;
        text(output, &entry.text)?;
        output.write_all(b"</div>")?;
        for summary in &entry.summary {
            output.write_all(b"<p class=\"meta\">")?;
            text(output, summary)?;
            output.write_all(b"</p>")?;
        }
    }
    for media in &entry.media {
        output.write_all(b"<div class=\"media\">")?;
        if let Some(path) = &media.path {
            if matches!(
                media.mime_type.as_str(),
                "image/jpeg" | "image/png" | "image/webp" | "image/gif" | "image/avif"
            ) {
                output.write_all("<img loading=\"lazy\" alt=\"Вложение\" src=\"".as_bytes())?;
                text(output, path)?;
                output.write_all(b"\">")?;
            } else if media.mime_type.starts_with("video/") || media.mime_type.starts_with("audio/")
            {
                let element = if media.mime_type.starts_with("video/") {
                    "video"
                } else {
                    "audio"
                };
                write!(output, "<{element} controls preload=\"none\" src=\"")?;
                text(output, path)?;
                write!(output, "\"></{element}>")?;
            }
            output.write_all(b"<a download href=\"")?;
            text(output, path)?;
            output.write_all(b"\">")?;
            text(output, &media.original_name)?;
            output.write_all(b"</a>")?;
        } else {
            text(output, &media.original_name)?;
            text(
                output,
                if media.error.is_some() {
                    " — файл недоступен"
                } else {
                    " — медиа не скачано"
                },
            )?;
        }
        if let Some(error) = &media.error {
            output.write_all(b"<p>")?;
            text(output, error)?;
            output.write_all(b"</p>")?;
        }
        output.write_all(b"</div>")?;
    }
    if let Some(raw) = &entry.telegram {
        output.write_all("<details><summary>Данные Telegram</summary><pre>".as_bytes())?;
        serde_json::to_writer_pretty(Escaped(&mut *output), raw)?;
        output.write_all(b"</pre></details>")?;
    }
    output.write_all(b"</article>\n")?;
    Ok(())
}

pub(super) fn index(
    output: &mut impl Write,
    metadata: &Metadata,
    options: ChatExportOptions,
    counts: ChatExportCounts,
    pages: u64,
) -> Result<()> {
    document(output, metadata)?;
    let range = match options.scope {
        ChatExportScope::All => "Вся доступная история".to_owned(),
        ChatExportScope::LastDays { days } => format!("За последние {days} суток"),
        ChatExportScope::LastMessages { count } => format!("Последние {count} сообщений"),
    };
    output.write_all(b"<p>")?;
    text(output, &range)?;
    write!(
        output,
        "</p><p>Сообщений: {} · файлов: {} · байт: {} · недоступных файлов: {} · записей с самоуничтожением: {}</p>",
        counts.messages,
        counts.media_files,
        counts.media_bytes,
        counts.unavailable_media,
        counts.omitted_timed_messages
    )?;
    output.write_all("<p>Время сообщений — UTC. Архив содержит доступные текущие версии: удалённые сообщения и прежние правки Telegram не возвращает. Ссылка на ответ может вести к удалённой записи или за пределы выбранного объёма.</p><p><a href=\"messages.json\" download>Полные данные JSON</a></p><ol>".as_bytes())?;
    for page in (1..=pages).rev() {
        write!(
            output,
            "<li><a href=\"{}\">Часть {}</a></li>",
            page_name(page),
            pages - page + 1
        )?;
    }
    output.write_all(b"</ol>")?;
    if pages == 0 {
        output.write_all("<p>В выбранном объёме сообщений нет.</p>".as_bytes())?;
    }
    footer(output)
}
