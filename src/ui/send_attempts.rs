use std::collections::HashMap;

use crate::model::{Conversation, FormattedText, Upload};

#[derive(Default)]
pub(super) struct Attempts(HashMap<Conversation, Attempt>);

struct Attempt {
    text: FormattedText,
    reply: Option<i32>,
    uploads: Vec<crate::uploads::Identity>,
    ids: Vec<i64>,
}

impl Attempts {
    pub(super) fn begin(
        &mut self,
        target: Conversation,
        text: &FormattedText,
        reply: Option<i32>,
        uploads: &[Upload],
        mut new_id: impl FnMut() -> i64,
    ) -> Vec<i64> {
        let identity = uploads.iter().map(Upload::identity).collect::<Vec<_>>();
        if let Some(previous) = self.0.get(&target)
            && previous.text == *text
            && previous.reply == reply
            && previous.uploads == identity
        {
            return previous.ids.clone();
        }
        let ids = (0..uploads.len().max(1))
            .map(|_| new_id())
            .collect::<Vec<_>>();
        self.0.insert(
            target,
            Attempt {
                text: text.clone(),
                reply,
                uploads: identity,
                ids: ids.clone(),
            },
        );
        ids
    }

    pub(super) fn delivered(&mut self, target: Conversation, ids: &[i64]) {
        if self
            .0
            .get(&target)
            .is_some_and(|attempt| attempt.ids == ids)
        {
            self.0.remove(&target);
        }
    }

    pub(super) fn forget_chat(&mut self, chat: i64) {
        self.0.retain(|target, _| target.chat != chat);
    }

    pub(super) fn forget(&mut self, target: Conversation) {
        self.0.remove(&target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TextSpan, TextStyle};

    #[test]
    fn upload_retry_identity_tracks_bytes_name_kind_order_and_caption() {
        use crate::model::UploadKind;
        let target = Conversation::from(1);
        let text = FormattedText {
            text: "Caption".into(),
            spans: Vec::new(),
        };
        let first = crate::uploads::fixture("a.txt", UploadKind::File, b"First");
        let second = crate::uploads::fixture("b.txt", UploadKind::File, b"Second");
        let mut attempts = Attempts::default();
        let mut next = 0;
        let mut allocate = || {
            next += 1;
            next
        };
        let original = attempts.begin(
            target,
            &text,
            None,
            &[first.clone(), second.clone()],
            &mut allocate,
        );
        assert_eq!(original, [1, 2]);
        let identical = crate::uploads::fixture("a.txt", UploadKind::File, b"First");
        assert_eq!(
            attempts.begin(
                target,
                &text,
                None,
                &[identical, second.clone()],
                &mut allocate
            ),
            original
        );
        let reversed = attempts.begin(
            target,
            &text,
            None,
            &[second.clone(), first.clone()],
            &mut allocate,
        );
        assert_eq!(reversed, [3, 4]);
        attempts.delivered(target, &original);
        assert_eq!(
            attempts.begin(
                target,
                &text,
                None,
                &[second.clone(), first.clone()],
                &mut allocate
            ),
            reversed
        );
        let changed = crate::uploads::fixture("a.txt", UploadKind::File, b"Other");
        assert_eq!(
            attempts.begin(target, &text, None, &[changed], &mut allocate),
            [5]
        );
        let renamed = crate::uploads::fixture("renamed.txt", UploadKind::File, b"Other");
        assert_eq!(
            attempts.begin(target, &text, None, &[renamed], &mut allocate),
            [6]
        );
        let photo = crate::uploads::fixture("renamed.txt", UploadKind::Photo, b"Other");
        assert_eq!(
            attempts.begin(
                target,
                &text,
                None,
                std::slice::from_ref(&photo),
                &mut allocate
            ),
            [7]
        );
        let new_caption = FormattedText {
            text: "Changed caption".into(),
            spans: Vec::new(),
        };
        let last = attempts.begin(
            target,
            &new_caption,
            None,
            std::slice::from_ref(&photo),
            &mut allocate,
        );
        assert_eq!(last, [8]);
        attempts.delivered(target, &last);
        assert_eq!(
            attempts.begin(target, &new_caption, None, &[photo], &mut allocate),
            [9]
        );
        assert_eq!(
            attempts.begin(target, &text, None, &[], &mut allocate),
            [10]
        );
    }

    fn begin(
        attempts: &mut Attempts,
        target: Conversation,
        text: &FormattedText,
        reply: Option<i32>,
        new_id: impl FnMut() -> i64,
    ) -> i64 {
        attempts.begin(target, text, reply, &[], new_id)[0]
    }

    #[test]
    fn retry_identity_includes_text_format_reply_chat_and_topic() {
        let mut attempts = Attempts::default();
        let target = Conversation::from(1);
        let text = FormattedText {
            text: "Synthetic".into(),
            spans: Vec::new(),
        };
        assert_eq!(begin(&mut attempts, target, &text, None, || 10), 10);
        assert_eq!(
            begin(&mut attempts, target, &text, None, || panic!(
                "retry regenerated ID"
            )),
            10
        );
        let other = Conversation::from(2);
        assert_eq!(begin(&mut attempts, other, &text, None, || 20), 20);
        let topic = Conversation {
            chat: 1,
            topic: Some(3),
        };
        assert_eq!(begin(&mut attempts, topic, &text, None, || 30), 30);
        assert_eq!(begin(&mut attempts, target, &text, None, || 99), 10);
        assert_eq!(begin(&mut attempts, target, &text, Some(7), || 40), 40);
        let formatted = FormattedText {
            spans: vec![TextSpan {
                range: 0..9,
                style: TextStyle::Bold,
            }],
            ..text.clone()
        };
        assert_eq!(begin(&mut attempts, target, &formatted, Some(7), || 50), 50);
        let changed = FormattedText {
            text: "Changed".into(),
            ..formatted
        };
        assert_eq!(begin(&mut attempts, target, &changed, Some(7), || 60), 60);
        // A stale completion cannot consume the current draft's attempt.
        attempts.delivered(target, &[50]);
        assert_eq!(begin(&mut attempts, target, &changed, Some(7), || 99), 60);
        attempts.delivered(target, &[60]);
        assert_eq!(begin(&mut attempts, target, &changed, Some(7), || 70), 70);
        attempts.forget(target);
        assert_eq!(begin(&mut attempts, target, &changed, Some(7), || 80), 80);
        assert_eq!(begin(&mut attempts, other, &text, None, || 99), 20);
    }
}
