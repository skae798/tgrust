use url::Url;

use crate::model::TextLink;

pub fn normalize(target: &str) -> Option<String> {
    let target = target.trim();
    if target.is_empty()
        || target
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    let url = if !target.contains(':')
        || target
            .split_once(':')
            .is_some_and(|(host, _)| host.contains('.'))
    {
        Url::parse(&format!("https://{target}")).ok()?
    } else {
        Url::parse(target).ok()?
    };
    match url.scheme() {
        "http" | "https"
            if url.has_host() && url.username().is_empty() && url.password().is_none() => {}
        "mailto" if url.path().contains('@') => {}
        "tg" if url.has_host() => {}
        _ => return None,
    }
    Some(url.into())
}

// Internal targets are literal visible tokens. normalize() only emits absolute
// external URLs, so a TextUrl can never impersonate one of these actions.
pub fn is_action(token: &str) -> bool {
    fn identifier(s: &str) -> bool {
        (1..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    }
    fn username(s: &str) -> bool {
        identifier(s) && s.as_bytes()[0].is_ascii_alphabetic()
    }
    if let Some(tag) = token.strip_prefix('#') {
        return !tag.is_empty() && tag.chars().all(tag_char);
    }
    if let Some(name) = token.strip_prefix('@') {
        return username(name);
    }
    token.strip_prefix('/').is_some_and(|cmd| {
        cmd.split_once('@').map_or_else(
            || identifier(cmd),
            |(verb, bot)| identifier(verb) && username(bot),
        )
    })
}

fn tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '\u{0300}'..='\u{036f}')
}

fn actions(text: &str) -> impl Iterator<Item = TextLink> + '_ {
    text.char_indices().filter_map(|(start, marker)| {
        if !matches!(marker, '#' | '@' | '/')
            || text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| tag_char(c) || "/@#.:\\-".contains(c))
        {
            return None;
        }
        let tail = &text[start + 1..];
        let end = tail
            .find(|c: char| !(tag_char(c) || marker == '/' && c == '@'))
            .unwrap_or(tail.len());
        if tail[end..].starts_with(['/', '@', '\\']) {
            return None;
        }
        let range = start..start + 1 + end;
        let token = &text[range.clone()];
        is_action(token).then(|| TextLink {
            range,
            uri: token.into(),
        })
    })
}

pub fn in_text(text: &str) -> Vec<TextLink> {
    let mut links = Vec::new();
    let mut offset = 0;
    for token in text
        .split_inclusive(|ch: char| ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '«' | '»'))
    {
        let trimmed = token.trim_end_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '«' | '»')
        });
        let candidate = trimmed.trim_start_matches(['(', '[', '{', '\'']);
        let start = offset + trimmed.len() - candidate.len();
        offset += token.len();
        let lower = candidate.to_ascii_lowercase();
        if !["https://", "http://", "www.", "t.me/", "tg://"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        {
            continue;
        }
        let candidate = trim_end(candidate);
        if let Some(uri) = normalize(candidate) {
            links.push(TextLink {
                range: start..start + candidate.len(),
                uri,
            });
        }
    }
    let urls = links.len();
    for action in actions(text) {
        if !links[..urls]
            .iter()
            .any(|url| url.range.start < action.range.end && action.range.start < url.range.end)
        {
            links.push(action);
        }
    }
    links.sort_by_key(|link| link.range.start);
    links
}

fn trim_end(mut link: &str) -> &str {
    loop {
        let trimmed = link.trim_end_matches(['.', ',', ';', ':', '?', '!', '\'']);
        if let Some((_, close)) =
            [('(', ')'), ('[', ']'), ('{', '}')]
                .into_iter()
                .find(|&(open, close)| {
                    trimmed.ends_with(close)
                        && trimmed.matches(close).count() > trimmed.matches(open).count()
                })
        {
            link = trimmed.strip_suffix(close).unwrap_or(trimmed);
        } else {
            return trimmed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_keep_unicode_boundaries_and_ignore_addresses_and_paths() {
        let text = "😀(#е\u{301}ж_7), «@demo_anna» /help@DemoBot! me@example.org https://t.me/#tag /tmp/file /start";
        let links = in_text(text);
        assert_eq!(
            links
                .iter()
                .map(|l| &text[l.range.clone()])
                .collect::<Vec<_>>(),
            [
                "#е\u{301}ж_7",
                "@demo_anna",
                "/help@DemoBot",
                "https://t.me/#tag",
                "/start"
            ]
        );
        for bad in [
            "/",
            "@",
            "#",
            "/cmd@@bot",
            "file:///cmd",
            "@аnna",
            "/cmd?x",
            "tg://resolve",
        ] {
            assert!(!is_action(bad));
        }
    }

    #[test]
    fn plain_links_keep_unicode_offsets_and_balanced_punctuation() {
        let text = "😀 «https://example.org/Тест_(1)» и (t.me/test).";
        let found = in_text(text);
        assert_eq!(
            &text[found[0].range.clone()],
            "https://example.org/Тест_(1)"
        );
        assert_eq!(&text[found[1].range.clone()], "t.me/test");
        assert_eq!(found[1].uri, "https://t.me/test");
    }

    #[test]
    fn external_links_require_safe_schemes() {
        for uri in [
            "file:///tmp/test",
            "javascript:alert(1)",
            "data:text/plain,abc",
            "https://good.org@other.org",
        ] {
            assert!(normalize(uri).is_none());
        }
        assert_eq!(
            normalize("mailto:user@example.org").as_deref(),
            Some("mailto:user@example.org")
        );
    }
}
