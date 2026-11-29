use std::collections::HashMap;

use crate::model::{Conversation, FormattedText};

#[derive(Default)]
pub(super) struct Attempts(HashMap<Conversation, Attempt>);

struct Attempt {
    text: FormattedText,
    reply: Option<i32>,
    id: i64,
}

impl Attempts {
    pub(super) fn begin(
        &mut self,
        target: Conversation,
        text: &FormattedText,
        reply: Option<i32>,
        new_id: impl FnOnce() -> i64,
    ) -> i64 {
        if let Some(previous) = self.0.get(&target)
            && previous.text == *text
            && previous.reply == reply
        {
            return previous.id;
        }
        let id = new_id();
        self.0.insert(
            target,
            Attempt {
                text: text.clone(),
                reply,
                id,
            },
        );
        id
    }

    pub(super) fn delivered(&mut self, target: Conversation, id: Option<i64>) {
        if self
            .0
            .get(&target)
            .is_some_and(|attempt| Some(attempt.id) == id)
        {
            self.0.remove(&target);
        }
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
    fn retry_identity_includes_text_format_reply_chat_and_topic() {
        let mut attempts = Attempts::default();
        let target = Conversation::from(1);
        let text = FormattedText {
            text: "Synthetic".into(),
            spans: Vec::new(),
        };
        assert_eq!(attempts.begin(target, &text, None, || 10), 10);
        assert_eq!(
            attempts.begin(target, &text, None, || panic!("retry regenerated ID")),
            10
        );
        let other = Conversation::from(2);
        assert_eq!(attempts.begin(other, &text, None, || 20), 20);
        let topic = Conversation {
            chat: 1,
            topic: Some(3),
        };
        assert_eq!(attempts.begin(topic, &text, None, || 30), 30);
        assert_eq!(attempts.begin(target, &text, None, || 99), 10);
        assert_eq!(attempts.begin(target, &text, Some(7), || 40), 40);
        let formatted = FormattedText {
            spans: vec![TextSpan {
                range: 0..9,
                style: TextStyle::Bold,
            }],
            ..text.clone()
        };
        assert_eq!(attempts.begin(target, &formatted, Some(7), || 50), 50);
        let changed = FormattedText {
            text: "Changed".into(),
            ..formatted
        };
        assert_eq!(attempts.begin(target, &changed, Some(7), || 60), 60);
        // A stale completion cannot consume the current draft's attempt.
        attempts.delivered(target, Some(50));
        assert_eq!(attempts.begin(target, &changed, Some(7), || 99), 60);
        attempts.delivered(target, Some(60));
        assert_eq!(attempts.begin(target, &changed, Some(7), || 70), 70);
        attempts.forget(target);
        assert_eq!(attempts.begin(target, &changed, Some(7), || 80), 80);
        assert_eq!(attempts.begin(other, &text, None, || 99), 20);
    }
}
