mod attachment;
mod countries;

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::model::{
    MAX_POLL_CHOICES, Poll, PollChoiceDraft, PollCreateOptions, PollDraft, PollQuizDraft,
};

use crate::model::{PollDeadline, unix_now};

type SendPoll = Pin<Box<dyn Future<Output = anyhow::Result<()>>>>;
type ChoiceRows = Rc<RefCell<Vec<(adw::EntryRow, gtk::CheckButton, attachment::Controls)>>>;

const LOCKED_VOTE_HINT: &str = "После отправки голос нельзя изменить или отозвать";
const SUBSCRIBER_VOTE_HINT: &str =
    "Только участники, вступившие в чат минимум за 24 часа до публикации опроса";

fn label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(32)
        .build()
}

#[cfg(test)]
pub fn card(poll: &Poll) -> gtk::Box {
    card_with_media(poll, |_, media| label(&media.name).upcast())
}

pub fn card_with_media(
    poll: &Poll,
    render: impl Fn(crate::model::PollMediaSlot, &crate::model::PollMedia) -> gtk::Widget,
) -> gtk::Box {
    let show_results = poll.results_visible();
    let masked = (!show_results).then(|| {
        let mut poll = poll.clone();
        poll.total = None;
        poll.solution = None;
        poll.solution_media = None;
        for choice in &mut poll.choices {
            choice.correct = false;
            choice.votes = None;
        }
        poll
    });
    let poll = masked.as_ref().unwrap_or(poll);
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let question = label(&poll.question);
    question.set_selectable(true);
    question.add_css_class("heading");
    card.append(&question);
    let kind = match (poll.quiz, poll.public) {
        (true, false) => "Анонимная викторина",
        (true, true) => "Публичная викторина",
        (false, false) => "Анонимный опрос",
        (false, true) => "Публичный опрос",
    };
    let kind = if poll.shuffle_answers {
        format!("{kind} · случайный порядок для участников")
    } else {
        kind.into()
    };
    let kind = label(&kind);
    kind.add_css_class("dim-label");
    card.append(&kind);
    if poll.revoting_disabled && !poll.closed {
        let hint = label(LOCKED_VOTE_HINT);
        hint.add_css_class("dim-label");
        card.append(&hint);
    }
    if poll.subscribers_only {
        let hint = label(SUBSCRIBER_VOTE_HINT);
        hint.add_css_class("dim-label");
        card.append(&hint);
    }
    if let Some(text) = countries::description(&poll.countries, 6) {
        let hint = label(&text);
        hint.add_css_class("dim-label");
        card.append(&hint);
    }
    let correct_known = poll.quiz && poll.choices.iter().any(|choice| choice.correct);
    for (index, choice) in poll.choices.iter().enumerate() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let caption = choice_caption(choice, index);
        let answer = label(&caption);
        answer.set_hexpand(true);
        if choice.chosen {
            answer.add_css_class("accent");
            answer.update_property(&[gtk::accessible::Property::Description("Ваш голос")]);
        }
        row.append(&answer);
        if choice.chosen || choice.correct {
            let (name, description, color) = if choice.correct {
                ("object-select-symbolic", "Правильный ответ", "success")
            } else if correct_known {
                ("window-close-symbolic", "Неправильный ответ", "error")
            } else {
                ("object-select-symbolic", "Ваш голос", "accent")
            };
            let icon = gtk::Image::from_icon_name(name);
            icon.add_css_class(color);
            icon.update_property(&[gtk::accessible::Property::Label(description)]);
            row.append(&icon);
        }
        if let Some(votes) = choice.votes {
            let count = label(&votes.to_string());
            count.add_css_class("dim-label");
            row.append(&count);
        }
        card.append(&row);
        if let Some(media) = &choice.media {
            card.append(&render(
                crate::model::PollMediaSlot::Choice(choice.option.clone()),
                media,
            ));
        }
        if let Some(votes) = choice.votes
            && let Some(total) = poll.total.filter(|total| *total > 0)
        {
            let bar = gtk::ProgressBar::new();
            bar.set_fraction((f64::from(votes) / f64::from(total)).min(1.0));
            bar.update_property(&[gtk::accessible::Property::Label(&choice.label)]);
            card.append(&bar);
        }
    }
    if let Some(solution) = &poll.solution {
        card.append(&label(solution));
    }
    if let Some(media) = &poll.solution_media {
        card.append(&label("Медиа к пояснению"));
        card.append(&render(crate::model::PollMediaSlot::Solution, media));
    }
    let closed = if poll.quiz {
        "Викторина завершена"
    } else {
        "Опрос закрыт"
    };
    let status = match (poll.closed, poll.total) {
        (true, Some(total)) => format!("{closed} · Всего проголосовало: {total}"),
        (true, None) => closed.to_owned(),
        (false, Some(total)) => format!("Всего проголосовало: {total}"),
        (false, None) => String::new(),
    };
    let mut elapsed = false;
    if !poll.closed
        && let Some(deadline) = poll.closes_at
    {
        elapsed = deadline <= unix_now();
        if !elapsed
            && let Ok(time) = glib::DateTime::from_unix_local(deadline)
            && let Ok(text) = time.format("%x %H:%M")
        {
            let deadline = label(&format!("До {text}"));
            deadline.add_css_class("dim-label");
            card.append(&deadline);
        }
    }
    let status = if elapsed {
        "Приём голосов завершён. Ожидаются итоги Telegram.".into()
    } else if !show_results {
        "Итоги появятся после завершения".into()
    } else {
        status
    };
    if !status.is_empty() {
        let status = label(&status);
        status.add_css_class("dim-label");
        card.append(&status);
    }
    card
}

#[cfg(test)]
pub fn vote(
    window: &adw::ApplicationWindow,
    poll: &Poll,
    submit: impl FnOnce(Vec<Vec<u8>>) + 'static,
) {
    vote_with_media(window, poll, submit, |_, media| label(&media.name).upcast());
}

fn choice_caption(choice: &crate::model::PollChoice, index: usize) -> String {
    if choice.label.trim().is_empty() {
        format!("Вариант {}", index + 1)
    } else {
        choice.label.clone()
    }
}

pub fn vote_with_media(
    window: &adw::ApplicationWindow,
    poll: &Poll,
    submit: impl FnOnce(Vec<Vec<u8>>) + 'static,
    render: impl Fn(crate::model::PollMediaSlot, &crate::model::PollMedia) -> gtk::Widget,
) {
    if !poll.can_vote() {
        return;
    }
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.append(&label(&poll.question));
    if poll.revoting_disabled {
        body.append(&label(LOCKED_VOTE_HINT));
    }
    if poll.subscribers_only {
        body.append(&label(SUBSCRIBER_VOTE_HINT));
    }
    if let Some(text) = countries::description(&poll.countries, usize::MAX) {
        body.append(&label(&text));
    }
    let mut controls: Vec<(gtk::CheckButton, Vec<u8>)> = Vec::new();
    for (index, choice) in poll.choices.iter().enumerate() {
        let option = gtk::CheckButton::new();
        let caption = choice_caption(choice, index);
        option.set_child(Some(&label(&caption)));
        option.update_property(&[gtk::accessible::Property::Label(&caption)]);
        if !poll.multiple
            && let Some((first, _)) = controls.first()
        {
            option.set_group(Some(first));
        }
        option.set_active(choice.chosen);
        body.append(&option);
        if let Some(media) = &choice.media {
            body.append(&render(
                crate::model::PollMediaSlot::Choice(choice.option.clone()),
                media,
            ));
        }
        controls.push((option, choice.option.clone()));
    }
    let scroll = gtk::ScrolledWindow::builder()
        .child(&body)
        .max_content_height(300)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading("Голосование")
        .extra_child(&scroll)
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", "Отмена");
    if poll.has_vote() {
        dialog.add_response("retract", "Отозвать голос");
    }
    dialog.add_response("vote", "Голосовать");
    dialog.set_response_appearance("vote", adw::ResponseAppearance::Suggested);
    let buttons: Vec<_> = controls
        .iter()
        .map(|(button, _)| button.downgrade())
        .collect();
    let update = Rc::new(glib::clone!(
        #[weak]
        dialog,
        move || {
            dialog.set_response_enabled(
                "vote",
                buttons
                    .iter()
                    .filter_map(glib::WeakRef::upgrade)
                    .any(|button| button.is_active()),
            );
        }
    ));
    update();
    for (button, _) in &controls {
        let update = update.clone();
        button.connect_toggled(move |_| update());
    }
    let response = dialog.choose_future(Some(window));
    glib::MainContext::default().spawn_local(async move {
        match response.await.as_str() {
            "vote" => submit(
                controls
                    .into_iter()
                    .filter_map(|(button, key)| button.is_active().then_some(key))
                    .collect(),
            ),
            "retract" => submit(Vec::new()),
            _ => {}
        }
    });
}

pub fn create(
    window: &adw::ApplicationWindow,
    options: PollCreateOptions,
    runtime: tokio::runtime::Handle,
    send: impl Fn(PollDraft, i64) -> SendPoll + 'static,
) -> adw::Dialog {
    build(window, options, runtime, send).0
}

fn build(
    window: &adw::ApplicationWindow,
    options: PollCreateOptions,
    runtime: tokio::runtime::Handle,
    send: impl Fn(PollDraft, i64) -> SendPoll + 'static,
) -> (
    adw::Dialog,
    attachment::Controls,
    attachment::Controls,
    ChoiceRows,
) {
    let dialog = adw::Dialog::builder()
        .title("Новый опрос")
        .content_width(430)
        .content_height(555)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let question = adw::EntryRow::builder().title("Вопрос").build();
    let question_group = adw::PreferencesGroup::new();
    question_group.add(&question);
    let quiz = adw::SwitchRow::builder().title("Викторина").build();
    question_group.add(&quiz);
    content.append(&question_group);
    let attachment = attachment::Controls::append(
        window,
        &dialog,
        &content,
        runtime.clone(),
        "Вложение к опросу",
        true,
    );
    let exposed_attachment = attachment.clone();
    let answers_title = label("Варианты ответа");
    answers_title.add_css_class("heading");
    content.append(&answers_title);
    let answers = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let correct_hint = label("Отметьте правильные варианты ответа");
    correct_hint.add_css_class("dim-label");
    quiz.bind_property("active", &correct_hint, "visible")
        .sync_create()
        .build();
    content.append(&correct_hint);
    let multiple = adw::SwitchRow::builder().title("Несколько ответов").build();
    let choices = ChoiceRows::default();
    let append = |rows: &ChoiceRows,
                  quiz: &adw::SwitchRow,
                  container: &gtk::Box,
                  multiple: &adw::SwitchRow,
                  window: &adw::ApplicationWindow,
                  dialog: &adw::Dialog,
                  runtime: tokio::runtime::Handle| {
        let number = rows.borrow().len() + 1;
        let group = adw::PreferencesGroup::new();
        let row = adw::EntryRow::builder()
            .title(format!("Вариант {number}"))
            .build();
        let correct = gtk::CheckButton::builder()
            .valign(gtk::Align::Center)
            .tooltip_text("Правильный ответ")
            .sensitive(false)
            .build();
        correct.update_property(&[gtk::accessible::Property::Label(&format!(
            "Правильный ответ, вариант {number}"
        ))]);
        quiz.bind_property("active", &correct, "visible")
            .sync_create()
            .build();
        row.connect_changed(glib::clone!(
            #[weak]
            correct,
            move |row| {
                let filled = !row.text().trim().is_empty();
                if !filled {
                    correct.set_active(false);
                }
                correct.set_sensitive(filled);
            }
        ));
        let other_rows = Rc::downgrade(rows);
        correct.connect_toggled(glib::clone!(
            #[weak]
            multiple,
            move |checked| {
                if checked.is_active()
                    && !multiple.is_active()
                    && let Some(rows) = other_rows.upgrade()
                {
                    for (_, other, _) in rows
                        .borrow()
                        .iter()
                        .filter(|(_, other, _)| other != checked)
                    {
                        other.set_active(false);
                    }
                }
            }
        ));
        row.add_suffix(&correct);
        group.add(&row);
        let media = attachment::Controls::add_to_group(
            window,
            dialog,
            &group,
            runtime,
            &format!("Фото или видео к варианту {number}"),
            false,
        );
        container.append(&group);
        rows.borrow_mut().push((row.clone(), correct, media));
        row
    };
    append(
        &choices,
        &quiz,
        &answers,
        &multiple,
        window,
        &dialog,
        runtime.clone(),
    );
    append(
        &choices,
        &quiz,
        &answers,
        &multiple,
        window,
        &dialog,
        runtime.clone(),
    );
    content.append(&answers);
    let add = gtk::Button::with_label("Добавить вариант");
    add.set_halign(gtk::Align::Start);
    content.append(&add);
    let settings = adw::PreferencesGroup::new();
    add.connect_clicked(glib::clone!(
        #[weak]
        answers,
        #[weak]
        quiz,
        #[weak]
        multiple,
        #[strong]
        choices,
        #[weak]
        window,
        #[weak]
        dialog,
        #[strong]
        runtime,
        move |add| {
            if dialog.root().is_none() {
                return;
            }
            append(
                &choices,
                &quiz,
                &answers,
                &multiple,
                &window,
                &dialog,
                runtime.clone(),
            )
            .grab_focus();
            add.set_sensitive(choices.borrow().len() < MAX_POLL_CHOICES);
        }
    ));
    multiple.connect_active_notify(glib::clone!(
        #[strong]
        choices,
        move |multiple| {
            if !multiple.is_active() {
                for (_, extra, _) in choices
                    .borrow()
                    .iter()
                    .filter(|(_, correct, _)| correct.is_active())
                    .skip(1)
                {
                    extra.set_active(false);
                }
            }
        }
    ));
    let public = adw::SwitchRow::builder()
        .title("Публичное голосование")
        .subtitle("Другие участники смогут видеть, кто за что проголосовал")
        .build();
    let vote_lock = adw::SwitchRow::builder()
        .title("Запретить переголосование")
        .subtitle("После отправки голос нельзя изменить или отозвать")
        .build();
    let ordinary_lock = Rc::new(Cell::new(false));
    vote_lock.connect_active_notify(glib::clone!(
        #[weak]
        quiz,
        #[strong]
        ordinary_lock,
        move |row| {
            if !quiz.is_active() {
                ordinary_lock.set(row.is_active());
            }
        }
    ));
    quiz.connect_active_notify(glib::clone!(
        #[weak]
        vote_lock,
        #[strong]
        ordinary_lock,
        move |quiz| {
            vote_lock.set_sensitive(!quiz.is_active());
            vote_lock.set_active(quiz.is_active() || ordinary_lock.get());
        }
    ));
    public.set_visible(options.public_voters);
    let subscribers = adw::SwitchRow::builder()
        .title("Только для подписчиков")
        .subtitle(SUBSCRIBER_VOTE_HINT)
        .visible(options.subscribers_only)
        .build();
    settings.add(&multiple);
    settings.add(&public);
    settings.add(&subscribers);
    settings.add(&vote_lock);
    let shuffle = adw::SwitchRow::builder()
        .title("Перемешать варианты")
        .subtitle("Участники увидят варианты в случайном порядке")
        .build();
    settings.add(&shuffle);
    let timing = TimingControls::append(&settings);
    let countries = countries::Controls::append(&settings);
    content.append(&settings);
    let open_answers = adw::SwitchRow::builder()
        .title("Участники могут добавлять варианты")
        .visible(false)
        .build();
    if options.open_answers {
        public.connect_active_notify(glib::clone!(
            #[weak]
            quiz,
            #[weak]
            open_answers,
            move |public| open_answers.set_visible(public.is_active() && !quiz.is_active())
        ));
        quiz.connect_active_notify(glib::clone!(
            #[weak]
            public,
            #[weak]
            open_answers,
            move |quiz| open_answers.set_visible(public.is_active() && !quiz.is_active())
        ));
        settings.add(&open_answers);
    }
    let explanation = gtk::Box::new(gtk::Orientation::Vertical, 6);
    explanation.append(&label("Пояснение к ответу (необязательно)"));
    let solution = gtk::TextView::builder()
        .height_request(64)
        .accepts_tab(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .css_classes(["card"])
        .build();
    solution.update_property(&[gtk::accessible::Property::Label("Пояснение к ответу")]);
    explanation.append(&solution);
    let solution_attachment = attachment::Controls::append(
        window,
        &dialog,
        &explanation,
        runtime,
        "Вложение к пояснению",
        true,
    );
    let exposed_solution = solution_attachment.clone();
    quiz.bind_property("active", &explanation, "visible")
        .sync_create()
        .build();
    content.append(&explanation);
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 6);
    actions.set_margin_top(8);
    actions.set_margin_bottom(12);
    actions.set_margin_start(12);
    actions.set_margin_end(12);
    let status = label("");
    status.add_css_class("dim-label");
    status.set_visible(false);
    actions.append(&status);
    let submit = gtk::Button::with_label("Создать опрос");
    submit.add_css_class("suggested-action");
    submit.set_halign(gtk::Align::End);
    actions.append(&submit);
    quiz.connect_active_notify(glib::clone!(
        #[weak]
        submit,
        #[weak]
        dialog,
        #[weak]
        status,
        move |quiz| {
            let (title, action) = if quiz.is_active() {
                ("Новая викторина", "Создать викторину")
            } else {
                ("Новый опрос", "Создать опрос")
            };
            dialog.set_title(title);
            submit.set_label(action);
            status.set_visible(false);
        }
    ));
    let attempt = RefCell::new(None::<(PollDraft, i64)>);
    let exposed_choices = choices.clone();
    let closed = Rc::new(Cell::new(false));
    dialog.connect_closed({
        let closed = closed.clone();
        move |_| closed.set(true)
    });
    if let Some(required) = options.requested_quiz {
        quiz.set_active(required);
        quiz.set_sensitive(false);
        quiz.set_subtitle(if required {
            "Бот запросил викторину"
        } else {
            "Бот запросил обычный опрос"
        });
    }
    submit.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        content,
        #[weak]
        status,
        move |submit| {
            let rows = choices.borrow();
            let draft = PollDraft {
                deadline: match timing.deadline() {
                    Ok(deadline) => deadline,
                    Err(error) => {
                        status.set_text(&error.to_string());
                        status.set_visible(true);
                        return;
                    }
                },
                hide_results_until_close: timing.mode.selected() != 0 && timing.hide.is_active(),
                question: question.text().into(),
                open_answers: options.open_answers
                    && options.public_voters
                    && public.is_active()
                    && !quiz.is_active()
                    && open_answers.is_active(),
                choices: match rows
                    .iter()
                    .map(|(row, _, media)| {
                        Ok(PollChoiceDraft {
                            label: row.text().to_string(),
                            media: media.selection()?,
                        })
                    })
                    .collect::<anyhow::Result<Vec<_>>>()
                {
                    Ok(choices) => choices,
                    Err(error) => {
                        status.set_text(&error.to_string());
                        status.set_visible(true);
                        return;
                    }
                },
                multiple: multiple.is_active(),
                revoting_disabled: vote_lock.is_active(),
                shuffle_answers: shuffle.is_active(),
                public: options.public_voters && public.is_active(),
                subscribers_only: options.subscribers_only && subscribers.is_active(),
                attached_media: match attachment.selection() {
                    Ok(attachment) => attachment,
                    Err(error) => {
                        status.set_text(&error.to_string());
                        status.set_visible(true);
                        return;
                    }
                },
                solution_media: if quiz.is_active() {
                    match solution_attachment.selection() {
                        Ok(attachment) => attachment,
                        Err(error) => {
                            status.set_text(&error.to_string());
                            status.set_visible(true);
                            return;
                        }
                    }
                } else {
                    None
                },
                countries: match countries.selection() {
                    Ok(codes) => codes,
                    Err(error) => {
                        status.set_text(&error.to_string());
                        status.set_visible(true);
                        return;
                    }
                },
                quiz: quiz.is_active().then(|| {
                    let buffer = solution.buffer();
                    PollQuizDraft {
                        correct: rows
                            .iter()
                            .enumerate()
                            .filter_map(|(index, (_, correct, _))| {
                                correct.is_active().then_some(index)
                            })
                            .collect(),
                        solution: buffer
                            .text(&buffer.start_iter(), &buffer.end_iter(), false)
                            .into(),
                    }
                }),
            };
            drop(rows);
            status.set_visible(true);
            if options
                .requested_quiz
                .is_some_and(|required| required != draft.quiz.is_some())
            {
                status.set_text("Бот запросил другой тип опроса");
                return;
            }
            let draft = match draft.validate() {
                Ok(draft) => draft,
                Err(error) => {
                    status.set_text(&error.to_string());
                    return;
                }
            };
            content.set_sensitive(false);
            submit.set_sensitive(false);
            status.set_text("Отправка…");
            let random_id = {
                let mut attempt = attempt.borrow_mut();
                if let Some((previous, id)) = attempt.as_ref()
                    && previous == &draft
                {
                    *id
                } else {
                    let id =
                        (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1;
                    *attempt = Some((draft.clone(), id));
                    id
                }
            };
            let result = send(draft, random_id);
            let complete = glib::clone!(
                #[weak]
                dialog,
                #[weak]
                content,
                #[weak]
                status,
                #[weak]
                submit,
                #[strong]
                closed,
                move |result| {
                    if closed.get() {
                        return;
                    }
                    match result {
                        Ok(()) => {
                            dialog.close();
                        }
                        Err(error) => {
                            status.set_text(&format!("Не удалось отправить. {error}"));
                            content.set_sensitive(true);
                            submit.set_sensitive(true);
                        }
                    }
                }
            );
            // Upgrade widget references only after the delivery future completes.
            glib::MainContext::default().spawn_local(async move {
                complete(result.await);
            });
        }
    ));
    let scroll = gtk::ScrolledWindow::builder()
        .child(&content)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    toolbar.set_content(Some(&scroll));
    toolbar.add_bottom_bar(&actions);
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(window));
    (
        dialog,
        exposed_attachment,
        exposed_solution,
        exposed_choices,
    )
}

const POLL_PERIODS: [(&str, i32); 6] = [
    ("Через минуту", 60),
    ("Через час", 3600),
    ("Через 3 часа", 3 * 3600),
    ("Через 8 часов", 8 * 3600),
    ("Через сутки", 24 * 3600),
    ("Через 3 дня", 72 * 3600),
];
const CUSTOM_TIME: u32 = POLL_PERIODS.len() as u32 + 1;

struct TimingControls {
    mode: adw::ComboRow,
    date: adw::EntryRow,
    hide: adw::SwitchRow,
}

impl TimingControls {
    fn append(settings: &adw::PreferencesGroup) -> Self {
        let choices: Vec<_> = std::iter::once("Без срока")
            .chain(POLL_PERIODS.map(|(label, _)| label))
            .chain(["Дата и время"])
            .collect();
        let mode = adw::ComboRow::builder()
            .title("Завершение опроса")
            .model(&gtk::StringList::new(&choices))
            .selected(0)
            .build();
        settings.add(&mode);
        let date = adw::EntryRow::builder()
            .title("Дата и время")
            .visible(false)
            .build();
        date.set_tooltip_text(Some("Местное время, ГГГГ-ММ-ДД ЧЧ:ММ"));
        if let Ok(tomorrow) = glib::DateTime::from_unix_local(unix_now() + 86_400)
            && let Ok(formatted) = tomorrow.format("%Y-%m-%d %H:%M")
        {
            date.set_text(&formatted);
        }
        settings.add(&date);
        let hide = adw::SwitchRow::builder()
            .title("Скрыть итоги до завершения")
            .visible(false)
            .build();
        settings.add(&hide);
        mode.connect_selected_notify(glib::clone!(
            #[weak]
            date,
            #[weak]
            hide,
            move |mode| {
                date.set_visible(mode.selected() == CUSTOM_TIME);
                hide.set_visible(mode.selected() != 0);
            }
        ));
        Self { mode, date, hide }
    }

    fn deadline(&self) -> anyhow::Result<Option<PollDeadline>> {
        match self.mode.selected() {
            0 => Ok(None),
            CUSTOM_TIME => Ok(Some(PollDeadline::At(local_deadline(&self.date.text())?))),
            index => Ok(POLL_PERIODS
                .get(index as usize - 1)
                .map(|(_, seconds)| PollDeadline::After(*seconds))),
        }
    }
}

fn local_deadline(text: &str) -> anyhow::Result<i64> {
    let text = text.trim();
    let iso = format!("{}:00", text.replace(' ', "T"));
    let date = glib::DateTime::from_iso8601(&iso, Some(&glib::TimeZone::local()))
        .map_err(|_| anyhow::anyhow!("Введите местное время в формате ГГГГ-ММ-ДД ЧЧ:ММ"))?;
    anyhow::ensure!(
        date.format("%Y-%m-%d %H:%M")?.as_str() == text,
        "Введите местное время в формате ГГГГ-ММ-ДД ЧЧ:ММ"
    );
    Ok(date.to_unix())
}

#[cfg(test)]
mod timing_tests {
    use super::*;

    #[test]
    fn custom_deadline_accepts_unambiguous_local_input_and_rejects_invalid_dates() {
        let time = glib::DateTime::from_unix_local(1_800_000_000).unwrap();
        let minute = time.format("%Y-%m-%d %H:%M").unwrap();
        let parsed = local_deadline(&minute).unwrap();
        assert!(parsed <= time.to_unix() && time.to_unix() - parsed < 60);
        assert!(local_deadline("2026-02-30 17:00").is_err());
        assert!(local_deadline("2026-02-28 17:00Z").is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn poll_files_are_available_for_question_and_explanation_only() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.PollDocumentEditor")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            struct Close(adw::ApplicationWindow);
            impl Drop for Close {
                fn drop(&mut self) {
                    crate::test_windows::close_application_window(&self.0);
                }
            }
            let _close = Close(window.clone());
            window.present();
            let sent = Rc::new(RefCell::new(Vec::<(PollDraft, i64)>::new()));
            let captured = sent.clone();
            let (dialog, question_media, explanation_media, rows) = build(
                &window,
                PollCreateOptions::default(),
                runtime.handle().clone(),
                move |draft, id| {
                    captured.borrow_mut().push((draft, id));
                    Box::pin(async { anyhow::bail!("Synthetic lost response") })
                },
            );
            settle(|| dialog.is_mapped());
            assert!(
                find(&dialog, &|button: &gtk::Button| button
                    .tooltip_text()
                    .as_deref()
                    == Some("Выбрать файл"))
                .is_some(),
                "Poll editor needs an explicit ordinary-file choice"
            );
            settle(|| question_media.document_button().unwrap().is_mapped());
            assert!(!explanation_media.document_button().unwrap().is_mapped());
            assert!(
                rows.borrow()
                    .iter()
                    .all(|(_, _, media)| media.document_button().is_none())
            );
            find(&dialog, &|row: &adw::EntryRow| row.title() == "Вопрос")
                .unwrap()
                .set_text("Выберите ответ");
            rows.borrow()[0].0.set_text("Первый");
            rows.borrow()[1].0.set_text("Второй");
            let quiz = find(&dialog, &|row: &adw::SwitchRow| row.title() == "Викторина").unwrap();
            quiz.set_active(true);
            rows.borrow()[1].1.set_active(true);
            settle(|| explanation_media.document_button().unwrap().is_mapped());
            let area = tempfile::tempdir().unwrap();
            let question_path = area
                .path()
                .join(format!("{}handout.txt", "fictional-poll-".repeat(8)));
            let explanation_path = area.path().join("explanation-as-file.webm");
            std::fs::write(&question_path, b"Fictional poll handout.\n").unwrap();
            std::fs::write(&explanation_path, include_bytes!("../data/demo-video.webm")).unwrap();
            assert!(question_media.document_button().unwrap().grab_focus());
            // Inject the selected local path at the chooser-return seam.
            question_media.load_document(question_path.clone());
            explanation_media.load_document(explanation_path.clone());
            assert!(!question_media.document_button().unwrap().is_sensitive());
            settle(|| {
                question_media
                    .selection()
                    .is_ok_and(|media| media.is_some())
                    && explanation_media
                        .selection()
                        .is_ok_and(|media| media.is_some())
            });
            let original_question = question_media.selection().unwrap().unwrap();
            let original_explanation = explanation_media.selection().unwrap().unwrap();
            assert!(
                original_question.as_document().is_some()
                    && original_explanation.as_document().is_some()
            );
            assert!(
                original_question.preview().is_none() && original_explanation.preview().is_none()
            );
            assert!(!original_question.spoiler() && !original_explanation.spoiler());
            let question_row = find(&dialog, &|row: &adw::ActionRow| {
                row.title() == "Вложение к опросу"
            })
            .unwrap();
            let explanation_row = find(&dialog, &|row: &adw::ActionRow| {
                row.title() == "Вложение к пояснению"
            })
            .unwrap();
            assert!(
                question_row
                    .subtitle()
                    .unwrap()
                    .contains(original_question.name())
            );
            assert!(
                explanation_row
                    .subtitle()
                    .unwrap()
                    .contains("explanation-as-file.webm")
            );
            settle(|| question_row.width() > 0 && explanation_row.width() > 0);
            for row in [&question_row, &explanation_row] {
                for tooltip in ["Выбрать файл", "Убрать вложение"] {
                    let button = find(row, &|button: &gtk::Button| {
                        button.tooltip_text().as_deref() == Some(tooltip)
                    })
                    .unwrap();
                    let bounds = button.compute_bounds(&dialog).unwrap();
                    assert!(
                        bounds.x() >= 0.0 && bounds.x() + bounds.width() <= dialog.width() as f32,
                        "Attachment control extends beyond the narrow dialog: {tooltip}"
                    );
                }
            }
            std::fs::write(&question_path, b"Changed original handout").unwrap();
            std::fs::write(explanation_path, b"Changed original video").unwrap();
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Создать викторину")
            })
            .unwrap();
            let send = |count| {
                assert!(submit.grab_focus());
                submit.emit_clicked();
                settle(|| sent.borrow().len() == count && submit.is_sensitive());
            };
            send(1);
            send(2);
            assert_eq!(sent.borrow()[0].1, sent.borrow()[1].1);
            assert!(sent.borrow()[0].0.attached_media.as_ref() == Some(&original_question));
            assert!(sent.borrow()[0].0.solution_media.as_ref() == Some(&original_explanation));
            assert_eq!(sent.borrow()[0].0.quiz.as_ref().unwrap().correct, vec![1]);
            assert!(
                sent.borrow()[0]
                    .0
                    .quiz
                    .as_ref()
                    .unwrap()
                    .solution
                    .is_empty()
            );
            assert_eq!(sent.borrow()[0].0.media_count(), 2);
            assert!(sent.borrow()[0].0.has_file_uploads() && !sent.borrow()[0].0.has_video());
            question_media.load_document(question_path.clone());
            settle(|| {
                question_media
                    .selection()
                    .is_ok_and(|media| media.is_some())
            });
            send(3);
            assert_ne!(sent.borrow()[1].1, sent.borrow()[2].1);
            assert!(sent.borrow()[2].0.attached_media.as_ref() != Some(&original_question));
            assert!(sent.borrow()[2].0.solution_media.as_ref() == Some(&original_explanation));
            question_media.load_document(area.path().join("missing.txt"));
            settle(|| question_media.selection().is_ok());
            send(4);
            assert_eq!(sent.borrow()[2].1, sent.borrow()[3].1);
            quiz.set_active(false);
            send(5);
            assert!(
                sent.borrow()[4].0.quiz.is_none() && sent.borrow()[4].0.solution_media.is_none()
            );
            quiz.set_active(true);
            send(6);
            assert!(sent.borrow()[5].0.solution_media.as_ref() == Some(&original_explanation));
            let remove = find(&question_row, &|button: &gtk::Button| {
                button.tooltip_text().as_deref() == Some("Убрать вложение")
            })
            .unwrap();
            remove.emit_clicked();
            send(7);
            assert!(sent.borrow()[6].0.attached_media.is_none());
            assert!(sent.borrow()[6].0.solution_media.as_ref() == Some(&original_explanation));
            question_media.load_document(question_path);
            dialog.force_close();
            settle(|| dialog.root().is_none());
            assert!(question_media.selection().is_err() && explanation_media.selection().is_err());
            assert!(window.width() <= 360);
        });
    }

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn poll_choices_offer_independent_media_without_losing_answer_identity() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.PollChoiceMediaTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            struct Close(adw::ApplicationWindow);
            impl Drop for Close {
                fn drop(&mut self) {
                    crate::test_windows::close_application_window(&self.0);
                }
            }
            let _close = Close(window.clone());
            window.present();
            let sent = Rc::new(RefCell::new(Vec::<(PollDraft, i64)>::new()));
            let captured = sent.clone();
            let (dialog, _, _, rows) = build(
                &window,
                PollCreateOptions::default(),
                runtime.handle().clone(),
                move |draft, id| {
                    captured.borrow_mut().push((draft, id));
                    Box::pin(async { anyhow::bail!("Synthetic lost response") })
                },
            );
            settle(|| dialog.is_mapped());
            for number in 1..=2 {
                let title = format!("Фото или видео к варианту {number}");
                assert!(
                    find(&dialog, &|row: &adw::ActionRow| row.title() == title).is_some(),
                    "Each answer needs its own media selection: {title}"
                );
            }
            find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Добавить вариант")
            })
            .unwrap()
            .emit_clicked();
            assert_eq!(rows.borrow().len(), 3);
            find(&dialog, &|row: &adw::EntryRow| row.title() == "Вопрос")
                .unwrap()
                .set_text("Выберите изображение");
            let quiz = find(&dialog, &|row: &adw::SwitchRow| row.title() == "Викторина").unwrap();
            quiz.set_active(true);
            rows.borrow()[0].0.set_text("Первый");
            rows.borrow()[2].0.set_text("Второй");
            rows.borrow()[2].1.set_active(true);
            let area = tempfile::tempdir().unwrap();
            let first_path = area.path().join("first.png");
            let second_path = area.path().join("second.png");
            image::RgbImage::from_pixel(96, 64, image::Rgb([210_u8, 30, 20]))
                .save(&first_path)
                .unwrap();
            image::RgbImage::from_pixel(80, 40, image::Rgb([20_u8, 40, 210]))
                .save(&second_path)
                .unwrap();
            let first = rows.borrow()[0].2.clone();
            let second = rows.borrow()[1].2.clone();
            let third = rows.borrow()[2].2.clone();
            first.load(first_path.clone());
            second.load(second_path);
            settle(|| {
                first.selection().is_ok_and(|media| media.is_some())
                    && second.selection().is_ok_and(|media| media.is_some())
            });
            let first_picture = first.picture();
            let second_row = rows.borrow()[1].0.clone();
            settle(|| first_picture.height() > 0 && second_row.height() > 0);
            let picture_bounds = first_picture.compute_bounds(&dialog).unwrap();
            let next_bounds = second_row.compute_bounds(&dialog).unwrap();
            assert!(
                picture_bounds.y() + picture_bounds.height() <= next_bounds.y() + 1.0,
                "The first preview must stay with its answer, before the next answer: {picture_bounds:?} / {next_bounds:?}"
            );
            let original_first = first.selection().unwrap().unwrap();
            std::fs::write(first_path, b"changed original image").unwrap();
            let video_path = area.path().join("third.webm");
            std::fs::write(&video_path, include_bytes!("../data/demo-video.webm")).unwrap();
            third.load(video_path);
            settle(|| {
                third
                    .selection()
                    .is_ok_and(|media| media.is_some_and(|media| media.as_video().is_some()))
            });
            let original_third = third.selection().unwrap().unwrap();
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Создать викторину")
            })
            .unwrap();
            let send = |count| {
                assert!(submit.grab_focus());
                submit.emit_clicked();
                settle(|| sent.borrow().len() == count && submit.is_sensitive());
            };
            send(1);
            send(2);
            assert_eq!(sent.borrow()[0].1, sent.borrow()[1].1);
            assert_eq!(sent.borrow()[0].0.choices.len(), 2);
            assert!(sent.borrow()[0].0.choices[0].media.as_ref() == Some(&original_first));
            assert!(sent.borrow()[0].0.choices[1].media.as_ref() == Some(&original_third));
            assert_eq!(sent.borrow()[0].0.quiz.as_ref().unwrap().correct, vec![1]);
            assert_eq!(sent.borrow()[0].0.media_count(), 2);
            assert!(sent.borrow()[0].0.has_video());
            rows.borrow()[1].0.set_text("Средний");
            send(3);
            assert_ne!(sent.borrow()[1].1, sent.borrow()[2].1);
            assert_eq!(sent.borrow()[2].0.choices.len(), 3);
            assert!(
                sent.borrow()[2].0.choices[1].media.as_ref()
                    == second.selection().unwrap().as_ref()
            );
            assert_eq!(sent.borrow()[2].0.quiz.as_ref().unwrap().correct, vec![2]);
            rows.borrow()[2].0.set_text("Первый");
            // Replacing the entry briefly clears it and its correct flag.
            rows.borrow()[2].1.set_active(true);
            send(4);
            assert_eq!(
                sent.borrow()[3].0.choices[0].label,
                sent.borrow()[3].0.choices[2].label
            );
            assert!(sent.borrow()[3].0.choices[0].media != sent.borrow()[3].0.choices[2].media);
            dialog.force_close();
            settle(|| dialog.root().is_none());
            assert!(
                first.selection().is_err()
                    && second.selection().is_err()
                    && third.selection().is_err()
            );
            assert!(window.width() <= 360);
        });
    }

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn quiz_explanation_offers_its_own_media_selection() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.QuizSolutionMediaTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            struct Close(adw::ApplicationWindow);
            impl Drop for Close {
                fn drop(&mut self) {
                    crate::test_windows::close_application_window(&self.0);
                }
            }
            let _close = Close(window.clone());
            window.present();
            let sent = Rc::new(RefCell::new(Vec::<(PollDraft, i64)>::new()));
            let captured = sent.clone();
            let (dialog, question_media, explanation_media, _) = build(
                &window,
                PollCreateOptions::default(),
                runtime.handle().clone(),
                move |draft, id| {
                    captured.borrow_mut().push((draft, id));
                    Box::pin(async { anyhow::bail!("Synthetic lost response") })
                },
            );
            settle(|| dialog.is_mapped());
            let quiz = find(&dialog, &|row: &adw::SwitchRow| row.title() == "Викторина").unwrap();
            quiz.set_active(true);
            assert!(
                find(&dialog, &|row: &adw::ActionRow| {
                    row.title() == "Вложение к пояснению"
                })
                .is_some_and(|row| row.is_visible()),
                "Quiz explanation needs its own media selection, separate from the question"
            );
            let explanation = find(&dialog, &|group: &adw::PreferencesGroup| {
                find(group, &|row: &adw::ActionRow| {
                    row.title() == "Вложение к пояснению"
                })
                .is_some()
            })
            .unwrap();
            for (title, text) in [
                ("Вопрос", "Какой цвет выбран?"),
                ("Вариант 1", "Красный"),
                ("Вариант 2", "Синий"),
            ] {
                find(&dialog, &|row: &adw::EntryRow| row.title() == title)
                    .unwrap()
                    .set_text(text);
            }
            let first = find(&dialog, &|row: &adw::EntryRow| row.title() == "Вариант 1").unwrap();
            find(&first, &|_: &gtk::CheckButton| true)
                .unwrap()
                .set_active(true);
            let area = tempfile::tempdir().unwrap();
            let question_path = area.path().join("question.png");
            let path = area.path().join("explanation.png");
            image::RgbImage::from_pixel(80, 40, image::Rgb([10_u8, 20, 200]))
                .save(&question_path)
                .unwrap();
            image::RgbImage::from_pixel(96, 64, image::Rgb([200_u8, 20, 10]))
                .save(&path)
                .unwrap();
            question_media.load(question_path);
            explanation_media.load(path.clone());
            settle(|| {
                question_media
                    .selection()
                    .is_ok_and(|media| media.is_some())
                    && explanation_media
                        .selection()
                        .is_ok_and(|media| media.is_some())
            });
            let question_snapshot = question_media.selection().unwrap().unwrap();
            let snapshot = explanation_media.selection().unwrap().unwrap();
            assert_eq!(snapshot.as_photo().unwrap().dimensions(), (96, 64));
            std::fs::write(&path, b"changed after selection").unwrap();
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Создать викторину")
            })
            .unwrap();
            let send = |count| {
                assert!(submit.grab_focus());
                submit.emit_clicked();
                settle(|| sent.borrow().len() == count && submit.is_sensitive());
            };
            send(1);
            send(2);
            assert_eq!(sent.borrow()[0].1, sent.borrow()[1].1);
            assert!(sent.borrow()[0].0.attached_media.as_ref() == Some(&question_snapshot));
            assert!(sent.borrow()[0].0.solution_media.as_ref() == Some(&snapshot));
            let spoiler = find(&explanation, &|row: &adw::SwitchRow| {
                row.title() == "Скрыть вложение спойлером"
            })
            .unwrap();
            spoiler.set_active(true);
            send(3);
            assert_ne!(sent.borrow()[1].1, sent.borrow()[2].1);
            assert!(
                sent.borrow()[2]
                    .0
                    .solution_media
                    .as_ref()
                    .unwrap()
                    .spoiler()
            );
            assert!(
                !sent.borrow()[2]
                    .0
                    .attached_media
                    .as_ref()
                    .unwrap()
                    .spoiler()
            );
            quiz.set_active(false);
            send(4);
            assert!(sent.borrow()[3].0.quiz.is_none());
            assert!(sent.borrow()[3].0.solution_media.is_none());
            assert!(sent.borrow()[3].0.attached_media.as_ref() == Some(&question_snapshot));
            quiz.set_active(true);
            send(5);
            assert!(
                sent.borrow()[4]
                    .0
                    .solution_media
                    .as_ref()
                    .unwrap()
                    .spoiler()
            );
            explanation_media.load(path);
            assert!(explanation_media.selection().is_err());
            submit.emit_clicked();
            assert_eq!(
                sent.borrow().len(),
                5,
                "A preparing attachment must not be submitted"
            );
            settle(|| explanation_media.selection().is_ok());
            assert_eq!(
                explanation_media
                    .selection()
                    .unwrap()
                    .unwrap()
                    .as_photo()
                    .unwrap()
                    .bytes(),
                snapshot.as_photo().unwrap().bytes()
            );
            send(6);
            assert_eq!(sent.borrow()[4].1, sent.borrow()[5].1);
            let video_path = area.path().join("explanation.webm");
            std::fs::write(&video_path, include_bytes!("../data/demo-video.webm")).unwrap();
            explanation_media.load(video_path.clone());
            settle(|| {
                explanation_media
                    .selection()
                    .is_ok_and(|media| media.is_some_and(|media| media.as_video().is_some()))
            });
            std::fs::write(video_path, b"changed video source").unwrap();
            send(7);
            assert!(sent.borrow()[6].0.has_video());
            assert!(sent.borrow()[6].0.attached_media.as_ref() == Some(&question_snapshot));
            assert_ne!(sent.borrow()[5].1, sent.borrow()[6].1);
            let remove = find(&explanation, &|button: &gtk::Button| {
                button.tooltip_text().as_deref() == Some("Убрать вложение")
            })
            .unwrap();
            remove.emit_clicked();
            send(8);
            assert!(sent.borrow()[7].0.quiz.is_some());
            assert!(sent.borrow()[7].0.solution_media.is_none());
            assert!(!sent.borrow()[7].0.has_video());
            assert_ne!(sent.borrow()[6].1, sent.borrow()[7].1);
            dialog.force_close();
            settle(|| dialog.root().is_none());
            assert!(question_media.selection().is_err());
            assert!(explanation_media.selection().is_err());
            assert!(window.width() <= 360);
        });
    }

    #[track_caller]
    fn settle(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !ready() && Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready(), "Quiz editor did not settle");
    }

    fn find<W: IsA<gtk::Widget> + Clone>(
        root: &impl IsA<gtk::Widget>,
        predicate: &impl Fn(&W) -> bool,
    ) -> Option<W> {
        if let Ok(widget) = root.as_ref().clone().downcast::<W>()
            && predicate(&widget)
        {
            return Some(widget);
        }
        let mut child = root.as_ref().first_child();
        while let Some(widget) = child {
            if let Some(found) = find(&widget, predicate) {
                return Some(found);
            }
            child = widget.next_sibling();
        }
        None
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn closed_poll_editor_is_released_while_delivery_is_pending() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.PendingPollTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let (reply, pending) = tokio::sync::oneshot::channel();
            let pending = RefCell::new(Some(pending));
            let started = Rc::new(Cell::new(false));
            let completed = Rc::new(Cell::new(false));
            let (begin, end) = (started.clone(), completed.clone());
            let dialog = create(
                &window,
                PollCreateOptions {
                    requested_quiz: None,
                    open_answers: true,
                    public_voters: true,
                    subscribers_only: false,
                },
                runtime.handle().clone(),
                move |_, _| {
                    let pending = pending.borrow_mut().take().unwrap();
                    let (begin, end) = (begin.clone(), end.clone());
                    Box::pin(async move {
                        begin.set(true);
                        let result = pending.await.unwrap();
                        end.set(true);
                        result
                    })
                },
            );
            settle(|| dialog.is_mapped());
            for (title, text) in [
                ("Вопрос", "Когда?"),
                ("Вариант 1", "Сейчас"),
                ("Вариант 2", "Завтра"),
            ] {
                find(&dialog, &|row: &adw::EntryRow| row.title() == title)
                    .unwrap()
                    .set_text(text);
            }
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Создать опрос")
            })
            .unwrap();
            submit.emit_clicked();
            drop(submit);
            settle(|| started.get());
            let weak = dialog.downgrade();
            dialog.force_close();
            drop(dialog);
            let deadline = Instant::now() + Duration::from_secs(2);
            while weak.upgrade().is_some() && Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            let released = weak.upgrade().is_none();
            // Closing the editor must not cancel a request already sent to Telegram.
            assert!(!completed.get());
            reply.send(Ok(())).unwrap();
            settle(|| completed.get());
            window.close();
            assert!(
                released,
                "Closed poll editor retained until delivery completed"
            );
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn locked_vote_explains_the_choice_and_cannot_be_opened_again() {
        gtk::test_synced(|| {
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.VoteLockTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(600)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let mut poll = PollDraft {
                question: "Когда?".into(),
                choices: vec!["Сейчас".into(), "Завтра".into()],
                revoting_disabled: true,
                ..PollDraft::default()
            }
            .into_poll(48);
            let captured = Rc::new(RefCell::new(None));
            let result = captured.clone();
            vote(&window, &poll, move |options| {
                result.replace(Some(options));
            });
            settle(|| window.visible_dialog().is_some());
            let dialog = window.visible_dialog().unwrap();
            assert!(
                find(&dialog, &|label: &gtk::Label| label.text()
                    == LOCKED_VOTE_HINT)
                .is_some()
            );
            let choice = find(&dialog, &|button: &gtk::CheckButton| {
                button
                    .child()
                    .and_downcast::<gtk::Label>()
                    .is_some_and(|label| label.text() == "Сейчас")
            })
            .unwrap();
            choice.set_active(true);
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Голосовать")
            })
            .unwrap();
            settle(|| submit.is_mapped());
            assert!(submit.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&submit));
            settle(|| captured.borrow().is_some() && window.visible_dialog().is_none());
            assert_eq!(captured.borrow().as_ref().unwrap(), &[vec![0]]);
            poll.choices[0].chosen = true;
            vote(&window, &poll, |_| panic!("Locked vote was changed"));
            assert!(window.visible_dialog().is_none());
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn subscriber_controls_respect_the_chat_and_explain_the_condition_before_voting() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.SubscriberPollTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            for channel in [false, true] {
                let sent = Rc::new(RefCell::new(None::<PollDraft>));
                let result = sent.clone();
                let dialog = create(
                    &window,
                    PollCreateOptions {
                        requested_quiz: None,
                        open_answers: !channel,
                        public_voters: !channel,
                        subscribers_only: channel,
                    },
                    runtime.handle().clone(),
                    move |draft, _| {
                        result.replace(Some(draft));
                        Box::pin(async { Ok(()) })
                    },
                );
                settle(|| dialog.is_mapped());
                for (title, text) in [
                    ("Вопрос", "Когда?"),
                    ("Вариант 1", "Сейчас"),
                    ("Вариант 2", "Завтра"),
                ] {
                    find(&dialog, &|row: &adw::EntryRow| row.title() == title)
                        .unwrap()
                        .set_text(text);
                }
                let subscribers = find(&dialog, &|row: &adw::SwitchRow| {
                    row.title() == "Только для подписчиков"
                })
                .unwrap();
                let public = find(&dialog, &|row: &adw::SwitchRow| {
                    row.title() == "Публичное голосование"
                })
                .unwrap();
                assert_eq!(subscribers.is_visible(), channel);
                assert_eq!(public.is_visible(), !channel);
                // Hidden controls must not leak flags even if their state changes.
                subscribers.set_active(true);
                public.set_active(true);
                let submit = find(&dialog, &|button: &gtk::Button| {
                    button.label().as_deref() == Some("Создать опрос")
                })
                .unwrap();
                settle(|| submit.is_mapped());
                assert!(submit.grab_focus());
                assert!(gtk::prelude::WidgetExt::activate(&submit));
                settle(|| sent.borrow().is_some() && window.visible_dialog().is_none());
                let draft = sent.borrow_mut().take().unwrap();
                assert_eq!(draft.subscribers_only, channel);
                assert_eq!(draft.public, !channel);
                assert!(!draft.open_answers);
                if channel {
                    let mut poll = draft.into_poll(49);
                    poll.countries = vec!["PL".into(), "UA".into()];
                    let country_hint = countries::description(&poll.countries, 6).unwrap();
                    assert!(
                        find(&card(&poll), &|label: &gtk::Label| label.text()
                            == country_hint)
                        .is_some()
                    );
                    assert!(
                        find(&card(&poll), &|label: &gtk::Label| label.text()
                            == SUBSCRIBER_VOTE_HINT)
                        .is_some()
                    );
                    vote(&window, &poll, |_| {});
                    settle(|| window.visible_dialog().is_some());
                    let vote_dialog = window.visible_dialog().unwrap();
                    assert!(
                        find(&vote_dialog, &|label: &gtk::Label| label.text()
                            == SUBSCRIBER_VOTE_HINT)
                        .is_some()
                    );
                    assert!(
                        find(&vote_dialog, &|label: &gtk::Label| label.text()
                            == country_hint)
                        .is_some()
                    );
                    vote_dialog.close();
                    settle(|| window.visible_dialog().is_none());
                }
            }
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn video_editor_retries_the_snapshot_and_replaces_media_in_a_narrow_window() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.PollVideoEditorTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let sent = Rc::new(RefCell::new(Vec::<(PollDraft, i64)>::new()));
            let captured = sent.clone();
            let (dialog, media, _, _) = build(
                &window,
                PollCreateOptions::default(),
                runtime.handle().clone(),
                move |draft, id| {
                    captured.borrow_mut().push((draft, id));
                    Box::pin(async { anyhow::bail!("Synthetic lost response") })
                },
            );
            settle(|| dialog.is_mapped());
            for (title, text) in [
                ("Вопрос", "Кто в видео?"),
                ("Вариант 1", "Кот"),
                ("Вариант 2", "Собака"),
            ] {
                find(&dialog, &|row: &adw::EntryRow| row.title() == title)
                    .unwrap()
                    .set_text(text);
            }
            let directory = tempfile::tempdir().unwrap();
            let video_path = directory.path().join("synthetic.webm");
            let bytes = include_bytes!("../data/demo-video.webm");
            std::fs::write(&video_path, bytes).unwrap();
            media.load(video_path.clone());
            assert!(media.selection().is_err());
            settle(|| media.selection().is_ok_and(|media| media.is_some()));
            let original = media.selection().unwrap().unwrap();
            assert_eq!(original.as_video().unwrap().dimensions(), (960, 540));
            assert!(find(&dialog, &|picture: &gtk::Picture| picture.is_visible()).is_some());
            assert!(
                find(&dialog, &|row: &adw::ActionRow| row
                    .subtitle()
                    .is_some_and(|text| text.contains("960×540")))
                .is_some()
            );
            std::fs::write(&video_path, b"Changed source").unwrap();
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Создать опрос")
            })
            .unwrap();
            let send = |count| {
                settle(|| submit.is_mapped() && submit.is_sensitive());
                assert!(submit.grab_focus());
                assert!(gtk::prelude::WidgetExt::activate(&submit));
                settle(|| sent.borrow().len() == count && submit.is_sensitive());
            };
            send(1);
            send(2);
            assert_eq!(sent.borrow()[0].1, sent.borrow()[1].1);
            assert!(sent.borrow()[1].0.attached_media.as_ref() == Some(&original));
            let mut playback = runtime
                .block_on(original.as_video().unwrap().playback())
                .unwrap();
            let mut actual = Vec::new();
            std::io::Read::read_to_end(&mut playback.file, &mut actual).unwrap();
            assert_eq!(actual, bytes);
            find(&dialog, &|row: &adw::SwitchRow| {
                row.title() == "Скрыть вложение спойлером"
            })
            .unwrap()
            .set_active(true);
            send(3);
            assert_ne!(sent.borrow()[1].1, sent.borrow()[2].1);
            assert!(
                sent.borrow()[2]
                    .0
                    .attached_media
                    .as_ref()
                    .unwrap()
                    .spoiler()
            );
            media.load(video_path.clone());
            settle(|| media.selection().is_ok());
            assert!(media.selection().unwrap().unwrap().as_video().is_some());
            assert!(
                find(&dialog, &|row: &adw::ActionRow| row.subtitle().is_some_and(
                    |text| text.contains("Осталось прежнее вложение")
                ))
                .is_some()
            );
            let photo_path = directory.path().join("synthetic.png");
            image::RgbImage::from_pixel(96, 48, image::Rgb([20u8, 100, 220]))
                .save(&photo_path)
                .unwrap();
            // A replacement invalidates pending video work and its late result.
            std::fs::write(&video_path, bytes).unwrap();
            media.load(video_path.clone());
            media.load(photo_path);
            settle(|| {
                media
                    .selection()
                    .is_ok_and(|media| media.is_some_and(|media| media.as_photo().is_some()))
            });
            send(4);
            assert_ne!(sent.borrow()[2].1, sent.borrow()[3].1);
            media.load(video_path.clone());
            settle(|| {
                media
                    .selection()
                    .is_ok_and(|media| media.is_some_and(|media| media.as_video().is_some()))
            });
            send(5);
            assert_ne!(sent.borrow()[3].1, sent.borrow()[4].1);
            media.load(video_path);
            dialog.close();
            settle(|| window.visible_dialog().is_none() && media.selection().is_err());
            let (_, fresh, _, _) = build(
                &window,
                PollCreateOptions::default(),
                runtime.handle().clone(),
                |_, _| Box::pin(async { Ok(()) }),
            );
            for _ in 0..30 {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(fresh.selection().unwrap().is_none());
            assert!(window.width() <= 360);
            window.close();
            crate::test_windows::close_application_window(&window);
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn photo_editor_freezes_retries_and_cancels_replaced_or_closed_preparations() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.PollPhotoEditorTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            settle(|| window.width() > 0);
            let sent = Rc::new(RefCell::new(Vec::<(PollDraft, i64)>::new()));
            let captured = sent.clone();
            let (dialog, photo, _, _) = build(
                &window,
                PollCreateOptions {
                    requested_quiz: None,
                    open_answers: true,
                    public_voters: true,
                    subscribers_only: true,
                },
                runtime.handle().clone(),
                move |draft, id| {
                    captured.borrow_mut().push((draft, id));
                    Box::pin(async { anyhow::bail!("Synthetic lost response") })
                },
            );
            settle(|| dialog.is_mapped());
            for (title, text) in [
                ("Вопрос", "Кто на фото?"),
                ("Вариант 1", "Кот"),
                ("Вариант 2", "Собака"),
            ] {
                find(&dialog, &|row: &adw::EntryRow| row.title() == title)
                    .unwrap()
                    .set_text(text);
            }
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("photo.png");
            let write = |color| {
                image::RgbImage::from_pixel(96, 48, image::Rgb(color))
                    .save(&path)
                    .unwrap()
            };
            write([20, 100, 220]);
            photo.load(path.clone());
            assert!(photo.selection().is_err());
            settle(|| photo.selection().is_ok_and(|photo| photo.is_some()));
            let original = photo.selection().unwrap().unwrap();
            assert!(find(&dialog, &|picture: &gtk::Picture| picture.is_visible()).is_some());
            std::fs::write(&path, b"changed source").unwrap();
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Создать опрос")
            })
            .unwrap();
            let send = |count| {
                settle(|| submit.is_mapped() && submit.width() > 0);
                assert!(submit.grab_focus());
                assert!(gtk::prelude::WidgetExt::activate(&submit));
                settle(|| sent.borrow().len() == count && submit.is_sensitive());
            };
            send(1);
            send(2);
            assert_eq!(sent.borrow()[0].1, sent.borrow()[1].1);
            assert!(
                sent.borrow()[0]
                    .0
                    .attached_media
                    .as_ref()
                    .is_some_and(|photo| photo == &original)
            );
            let spoiler = find(&dialog, &|row: &adw::SwitchRow| {
                row.title() == "Скрыть вложение спойлером"
            })
            .unwrap();
            spoiler.set_active(true);
            send(3);
            assert_ne!(sent.borrow()[1].1, sent.borrow()[2].1);
            assert!(
                sent.borrow()[2]
                    .0
                    .attached_media
                    .as_ref()
                    .unwrap()
                    .spoiler()
            );
            photo.load(path.clone());
            settle(|| photo.selection().is_ok());
            assert_eq!(
                photo
                    .selection()
                    .unwrap()
                    .unwrap()
                    .as_photo()
                    .unwrap()
                    .bytes(),
                original.as_photo().unwrap().bytes()
            );
            assert!(
                find(&dialog, &|row: &adw::ActionRow| row.subtitle().is_some_and(
                    |text| text.contains("Осталось прежнее вложение")
                ))
                .is_some()
            );
            write([200, 60, 20]);
            photo.load(path.clone());
            settle(|| {
                photo.selection().is_ok_and(|photo| {
                    photo.is_some_and(|photo| {
                        photo.as_photo().unwrap().bytes() != original.as_photo().unwrap().bytes()
                    })
                })
            });
            find(&dialog, &|row: &adw::SwitchRow| row.title() == "Викторина")
                .unwrap()
                .set_active(true);
            let second = find(&dialog, &|row: &adw::EntryRow| row.title() == "Вариант 2").unwrap();
            find(&second, &|_: &gtk::CheckButton| true)
                .unwrap()
                .set_active(true);
            send(4);
            assert_ne!(sent.borrow()[2].1, sent.borrow()[3].1);
            assert!(sent.borrow()[3].0.quiz.is_some());
            assert!(
                sent.borrow()[3]
                    .0
                    .attached_media
                    .as_ref()
                    .unwrap()
                    .spoiler()
            );
            let remove = find(&dialog, &|button: &gtk::Button| {
                button.tooltip_text().as_deref() == Some("Убрать вложение")
            })
            .unwrap();
            assert!(remove.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&remove));
            settle(|| photo.selection().is_ok_and(|photo| photo.is_none()));
            send(5);
            assert!(sent.borrow()[4].0.attached_media.is_none());
            photo.load(path.clone());
            remove.emit_clicked();
            for _ in 0..30 {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(photo.selection().unwrap().is_none());
            photo.load(path);
            dialog.close();
            settle(|| window.visible_dialog().is_none() && photo.selection().is_err());
            let (_, next, _, _) = build(
                &window,
                PollCreateOptions::default(),
                runtime.handle().clone(),
                |_, _| Box::pin(async { Ok(()) }),
            );
            for _ in 0..30 {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(next.selection().unwrap().is_none());
            assert!(window.width() <= 360);
            window.close();
            crate::test_windows::close_application_window(&window);
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn quiz_editor_normalizes_choices_and_retries_without_duplicate_operations() {
        gtk::test_synced(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.QuizEditorTest")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let attempts = Rc::new(RefCell::new(Vec::<(PollDraft, i64)>::new()));
            let sent = attempts.clone();
            let dialog = create(
                &window,
                PollCreateOptions {
                    requested_quiz: None,
                    open_answers: true,
                    public_voters: true,
                    subscribers_only: true,
                },
                runtime.handle().clone(),
                move |draft, id| {
                    sent.borrow_mut().push((draft, id));
                    Box::pin(async { anyhow::bail!("Synthetic send interruption") })
                },
            );
            settle(|| dialog.is_mapped());
            let entry =
                |title: &str| find(&dialog, &|row: &adw::EntryRow| row.title() == title).unwrap();
            let switch =
                |title: &str| find(&dialog, &|row: &adw::SwitchRow| row.title() == title).unwrap();
            let question = entry("Вопрос");
            question.set_text("Что видно ночью?");
            let first = entry("Вариант 1");
            first.set_text("Звёзды");
            switch("Викторина").set_active(true);
            let add = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Добавить вариант")
            })
            .unwrap();
            add.emit_clicked();
            let third = entry("Вариант 3");
            third.set_text("Луна");
            let correct = |row: &adw::EntryRow| find(row, &|_: &gtk::CheckButton| true).unwrap();
            let submit = find(&dialog, &|button: &gtk::Button| {
                button.label().as_deref() == Some("Создать викторину")
            })
            .unwrap();
            settle(|| submit.is_mapped());
            assert!(submit.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&submit));
            settle(|| {
                find(&dialog, &|label: &gtk::Label| {
                    label.is_visible() && label.text().contains("Отметьте правильный ответ")
                })
                .is_some()
            });
            assert!(attempts.borrow().is_empty());
            correct(&third).set_active(true);
            correct(&first).set_active(true);
            assert!(!correct(&third).is_active());
            correct(&third).set_active(true);
            let solution = find(&dialog, &|_: &gtk::TextView| true).unwrap();
            solution
                .buffer()
                .set_text("Луна отражает свет.\nЗвёзды светят сами.");
            let send = |count| {
                assert!(submit.grab_focus());
                assert!(gtk::prelude::WidgetExt::activate(&submit));
                settle(|| attempts.borrow().len() == count && submit.is_sensitive());
            };
            send(1);
            send(2);
            {
                let attempts = attempts.borrow();
                assert_eq!(attempts[0].1, attempts[1].1);
                let draft = &attempts[0].0;
                assert_eq!(
                    draft
                        .choices
                        .iter()
                        .map(|choice| choice.label.as_str())
                        .collect::<Vec<_>>(),
                    ["Звёзды", "Луна"]
                );
                assert_eq!(draft.quiz.as_ref().unwrap().correct, [1]);
                assert!(draft.quiz.as_ref().unwrap().solution.contains('\n'));
            }
            switch("Несколько ответов").set_active(true);
            correct(&first).set_active(true);
            switch("Публичное голосование").set_active(true);
            send(3);
            {
                let attempts = attempts.borrow();
                assert_ne!(attempts[1].1, attempts[2].1);
                assert_eq!(attempts[2].0.quiz.as_ref().unwrap().correct, [0, 1]);
                assert!(attempts[2].0.multiple && attempts[2].0.public);
            }
            switch("Несколько ответов").set_active(false);
            assert!(correct(&first).is_active());
            assert!(!correct(&third).is_active());
            first.set_text("");
            assert!(!correct(&first).is_active());
            assert!(!correct(&first).is_sensitive());
            first.set_text("Звёзды");
            switch("Викторина").set_active(false);
            assert!(!correct(&first).is_visible());
            send(4);
            assert!(attempts.borrow()[3].0.quiz.is_none());
            switch("Викторина").set_active(true);
            correct(&third).set_active(true);
            let timing = find(&dialog, &|row: &adw::ComboRow| {
                row.title() == "Завершение опроса"
            })
            .unwrap();
            timing.set_selected(1);
            let hidden = switch("Скрыть итоги до завершения");
            assert!(hidden.is_visible());
            hidden.set_active(true);
            send(5);
            assert_eq!(
                attempts.borrow()[4].0.deadline,
                Some(PollDeadline::After(60))
            );
            assert!(attempts.borrow()[4].0.hide_results_until_close);
            assert!(attempts.borrow()[4].0.quiz.is_some());
            timing.set_selected(CUSTOM_TIME);
            let date = entry("Дата и время");
            assert!(date.is_visible());
            date.set_text("2026-02-30 12:00");
            assert!(submit.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&submit));
            settle(|| {
                find(&dialog, &|label: &gtk::Label| {
                    label.is_visible() && label.text().contains("Введите местное время")
                })
                .is_some()
            });
            assert_eq!(attempts.borrow().len(), 5);
            let later = glib::DateTime::from_unix_local(unix_now() + 3600)
                .unwrap()
                .format("%Y-%m-%d %H:%M")
                .unwrap();
            date.set_text(&later);
            send(6);
            assert_eq!(
                attempts.borrow()[5].0.deadline,
                Some(PollDeadline::At(local_deadline(&later).unwrap()))
            );
            timing.set_selected(0);
            assert!(!hidden.is_visible() && !date.is_visible());
            send(7);
            assert!(attempts.borrow()[6].0.deadline.is_none());
            assert!(!attempts.borrow()[6].0.hide_results_until_close);
            let open = switch("Участники могут добавлять варианты");
            assert!(!open.is_visible());
            switch("Викторина").set_active(false);
            assert!(open.is_visible());
            open.set_active(true);
            send(8);
            assert!(attempts.borrow()[7].0.open_answers);
            switch("Викторина").set_active(true);
            assert!(!open.is_visible());
            send(9);
            assert!(!attempts.borrow()[8].0.open_answers);
            switch("Викторина").set_active(false);
            switch("Публичное голосование").set_active(false);
            assert!(!open.is_visible());
            send(10);
            assert!(!attempts.borrow()[9].0.open_answers);
            let lock = switch("Запретить переголосование");
            assert!(!lock.is_active() && lock.is_sensitive());
            lock.set_active(true);
            send(11);
            assert!(attempts.borrow()[10].0.revoting_disabled);
            switch("Викторина").set_active(true);
            assert!(lock.is_active() && !lock.is_sensitive());
            switch("Викторина").set_active(false);
            assert!(lock.is_active() && lock.is_sensitive());
            lock.set_active(false);
            switch("Викторина").set_active(true);
            send(12);
            assert!(attempts.borrow()[11].0.revoting_disabled);
            switch("Викторина").set_active(false);
            assert!(!lock.is_active() && lock.is_sensitive());
            let subscribers = switch("Только для подписчиков");
            assert!(subscribers.is_visible() && !subscribers.is_active());
            subscribers.set_active(true);
            let shuffle = switch("Перемешать варианты");
            shuffle.set_active(true);
            send(13);
            assert!(attempts.borrow()[12].0.shuffle_answers);
            assert!(attempts.borrow()[12].0.subscribers_only);
            assert!(attempts.borrow()[12].0.quiz.is_none());
            switch("Викторина").set_active(true);
            send(14);
            assert!(attempts.borrow()[13].0.shuffle_answers);
            assert!(attempts.borrow()[13].0.quiz.is_some());
            assert!(attempts.borrow()[13].0.subscribers_only);
            switch("Викторина").set_active(false);
            assert!(shuffle.is_active());
            let region = find(&dialog, &|row: &adw::ExpanderRow| {
                row.title() == "Ограничить участие по странам"
            })
            .unwrap();
            assert!(!region.enables_expansion());
            region.set_enable_expansion(true);
            assert!(submit.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&submit));
            settle(|| {
                find(&dialog, &|label: &gtk::Label| {
                    label.is_visible() && label.text() == "Выберите хотя бы одну страну"
                })
                .is_some()
            });
            assert_eq!(attempts.borrow().len(), 14);
            let country_search = find(&region, &|_: &gtk::SearchEntry| true).unwrap();
            for code in ["UA", "PL"] {
                country_search.set_text(code);
                let check = find(&region, &|button: &gtk::CheckButton| {
                    button
                        .child()
                        .and_downcast::<gtk::Label>()
                        .is_some_and(|label| label.text() == countries::name(code))
                })
                .unwrap();
                settle(|| check.is_mapped());
                assert!(check.grab_focus());
                assert!(gtk::prelude::WidgetExt::activate(&check));
                assert!(check.is_active());
            }
            country_search.set_text("No country matches this text");
            send(15);
            assert_eq!(attempts.borrow()[14].0.countries, ["PL", "UA"]);
            switch("Викторина").set_active(true);
            send(16);
            assert_eq!(attempts.borrow()[15].0.countries, ["PL", "UA"]);
            assert!(attempts.borrow()[15].0.quiz.is_some());
            region.set_enable_expansion(false);
            send(17);
            assert!(attempts.borrow()[16].0.countries.is_empty());
            region.set_enable_expansion(true);
            send(18);
            assert_eq!(attempts.borrow()[17].0.countries, ["PL", "UA"]);
            assert!(dialog.width() <= window.width());
            dialog.close();
            window.close();
        });
    }
}
