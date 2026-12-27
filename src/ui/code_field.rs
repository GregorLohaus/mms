//! A field a script is written in: coloured by what its words are, with what is wrong underlined,
//! what the word under the pointer does told, and what may come next suggested as it is typed.

use std::ops::Range;

use eframe::egui::text::{CCursor, CCursorRange, LayoutJob};
use eframe::egui::{self, Color32, FontId, Key, Modifiers, Stroke, TextFormat, pos2, vec2};

use super::theme;
use super::widgets::{List, ListRow, Table};
use crate::script::{self, Form, Kind, Language, Problem, Suggestion, Suggestions};

const HEIGHT: f32 = 330.0;
/// The room left of the lines for their numbers.
const NUMBERS_W: i8 = 38;
const TEXT: f32 = 12.5;
const INDENT: &str = "    ";
/// How tall the list of what is suggested gets, and how wide.
const LIST_H: f32 = 8.0 * theme::ROW_H;
const LIST_W: f32 = 420.0;

/// What a part of a script is, which it is coloured by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Token {
    Plain,
    Keyword,
    /// Something a script is given: `pattern`, `Note`.
    Given,
    /// What comes after a dot or a colon.
    Member,
    Number,
    Text,
    Comment,
}

impl Token {
    fn color(self) -> Color32 {
        match self {
            Token::Plain => theme::text(),
            Token::Keyword => theme::violet(),
            Token::Given => theme::accent(),
            Token::Member => theme::solo(),
            Token::Number => theme::clip_loop(),
            Token::Text => theme::live(),
            Token::Comment => theme::text_dim(),
        }
    }
}

const KEYWORDS: [&str; 22] = ["and", "break", "continue", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while"];

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The parts of `text`, which are all of it, one after another.
fn tokens(language: Language, text: &str) -> Vec<(Range<usize>, Token)> {
    let mut found: Vec<(Range<usize>, Token)> = Vec::new();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let up_to = |stop: &str| rest.find(stop).map_or(rest.len(), |i| i + stop.len());
        let while_in = |with: fn(char) -> bool| rest.find(|c| !with(c)).unwrap_or(rest.len());
        let (length, token) = if rest.starts_with("--[[") {
            (up_to("]]"), Token::Comment)
        } else if rest.starts_with("--") {
            (rest.find('\n').unwrap_or(rest.len()), Token::Comment)
        } else if rest.starts_with("[[") {
            (up_to("]]"), Token::Text)
        } else if matches!(c, '"' | '\'' | '`') {
            let mut escaped = false;
            let end = rest.char_indices().skip(1).find(|(_, n)| {
                let ends = !escaped && *n == c || *n == '\n';
                escaped = !escaped && *n == '\\';
                ends
            });
            (end.map_or(rest.len(), |(i, n)| if n == '\n' { i } else { i + 1 }), Token::Text)
        } else if c.is_ascii_digit() {
            (while_in(|c| in_word(c) || c == '.'), Token::Number)
        } else if in_word(c) {
            let length = while_in(in_word);
            let word = &rest[..length];
            let before = text[..at].trim_end();
            let member = before.ends_with([':', '.']) && !before.ends_with("..");
            let token = if KEYWORDS.contains(&word) {
                Token::Keyword
            } else if member {
                Token::Member
            } else if language.about("", word).is_some() {
                Token::Given
            } else {
                Token::Plain
            };
            (length, token)
        } else {
            (c.len_utf8(), Token::Plain)
        };
        match found.last_mut() {
            Some((last, was)) if *was == token && token == Token::Plain => last.end = at + length,
            _ => found.push((at..at + length, token)),
        }
        at += length;
    }
    found
}

/// `text` as it is shown, with `problems` underlined.
fn colored(language: Language, text: &str, problems: &[Problem]) -> LayoutJob {
    let font = FontId::monospace(TEXT);
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for (part, token) in tokens(language, text) {
        // Cut where a problem starts or ends.
        let mut cuts: Vec<usize> = problems.iter().flat_map(|p| [p.at.start, p.at.end]).filter(|c| part.contains(c) && *c > part.start && text.is_char_boundary(*c)).collect();
        cuts.extend([part.start, part.end]);
        cuts.sort_unstable();
        cuts.dedup();
        for piece in cuts.windows(2) {
            let mut format = TextFormat::simple(font.clone(), token.color());
            if problems.iter().any(|p| p.at.start < piece[1] && piece[0] < p.at.end) {
                format.underline = Stroke::new(1.5_f32, theme::arm());
            }
            job.append(&text[piece[0]..piece[1]], 0.0, format);
        }
    }
    if text.is_empty() {
        job.append("", 0.0, TextFormat::simple(font, theme::text()));
    }
    job
}

/// A change to a text: what is put in place of a part of it, and where the caret is then.
#[derive(Clone, PartialEq, Debug)]
struct Change {
    at: Range<usize>,
    put: String,
    caret: usize,
}

/// Enter at `at`: the new line starts where the one before does, further in after what opens, and
/// what closes is put on a line of its own.
fn new_line(text: &str, at: Range<usize>) -> Change {
    let line = &text[text[..at.start].rfind('\n').map_or(0, |i| i + 1)..at.start];
    let indent = &line[..line.len() - line.trim_start().len()];
    let said = line.trim_end();
    let opens = said.ends_with(['{', '(']) || ["then", "do", "else", "repeat"].iter().any(|w| said.ends_with(w)) || said.contains("function") && said.ends_with(')');
    let mut put = format!("\n{indent}{}", if opens { INDENT } else { "" });
    let caret = at.start + put.len();
    if opens && text[at.end..].trim_start_matches(' ').starts_with(['}', ')']) {
        put.push_str(&format!("\n{indent}"));
    }
    Change { at, put, caret }
}

/// `c` typed at `at`: a bracket opened is closed as well, and one closed that is there already is
/// stepped over. None where it goes in as it is.
fn bracket(text: &str, at: Range<usize>, c: char) -> Option<Change> {
    let after = text[at.end..].chars().next();
    let close = match c {
        '{' => '}',
        '(' => ')',
        '}' | ')' if at.is_empty() && after == Some(c) => {
            let open = if c == '}' { '{' } else { '(' };
            let count = |c: char| text.matches(c).count();
            return (count(open) == count(c)).then(|| Change { at: at.end..at.end + 1, put: c.to_string(), caret: at.end + 1 });
        }
        _ => return None,
    };
    let free = after.is_none_or(|a| a.is_whitespace() || matches!(a, ')' | '}' | ',' | ';'));
    (at.is_empty() && free).then(|| Change { put: format!("{c}{close}"), caret: at.start + 1, at })
}

/// The lines `at` is in moved a step in, or `out`.
fn indented(text: &str, at: Range<usize>, out: bool) -> Change {
    let start = text[..at.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at.end.max(start)..].find('\n').map_or(text.len(), |i| at.end + i);
    let put: Vec<String> = text[start..end]
        .split('\n')
        .map(|line| {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if out { line[spaces.min(INDENT.len())..].to_string() } else { format!("{INDENT}{line}") }
        })
        .collect();
    let put = put.join("\n");
    let caret = if at.is_empty() { (at.start + put.len()).saturating_sub(end - start).max(start) } else { start + put.len() };
    Change { at: start..end, put, caret }
}

/// `chosen` in place of the word written so far, with the brackets it is called with, the caret
/// where what it takes goes.
fn accepted(language: Language, text: &str, word: &Range<usize>, chosen: &Suggestion) -> Change {
    let rest = text[word.end..].trim_start_matches(' ');
    let (after, back) = if chosen.kind == Kind::Option {
        if rest.starts_with('=') { ("", 0) } else { (" = ", 0) }
    } else if rest.starts_with(['(', '{']) {
        ("", 0)
    } else {
        match language.form(chosen) {
            Form::Value => ("", 0),
            Form::Called => ("()", 0),
            Form::Taking => ("()", 1),
            Form::Options => (" {  }", 2),
        }
    };
    let put = format!("{}{after}", chosen.name);
    Change { at: word.clone(), caret: word.start + put.len() - back, put }
}

/// What the field remembers from one pass to the next.
#[derive(Clone, Default)]
struct State {
    open: bool,
    /// The one of what is suggested that Enter takes; none where a new line is as likely.
    lit: Option<usize>,
    found: Suggestions,
    /// Where the caret was, and the text as this field left it.
    caret: usize,
    left: String,
    /// The place pointed at last, in a text this long, and what is told of it.
    told: Option<(usize, usize, Option<(String, String)>)>,
}

impl State {
    /// Looks up what goes at `caret` and opens the list where something does. `asked`: it was asked
    /// for, rather than a letter typed.
    fn look(&mut self, language: Language, text: &str, caret: usize, asked: bool) {
        self.found = language.suggest(text, caret);
        let typed = &text[self.found.word.clone()];
        let after = text[..self.found.word.start].ends_with(['.', ':']);
        self.open = !self.found.list.is_empty();
        self.lit = ((asked || after || !typed.is_empty()) && self.found.list.first().is_some_and(|s| s.name != typed)).then_some(0);
    }
}

/// The byte of the letter `at` of `text`.
fn byte(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(i, _)| i)
}

/// The part of `text` picked in the field `id`, or its caret, if it is being typed in.
fn picked(ctx: &egui::Context, id: egui::Id, text: &str) -> Option<Range<usize>> {
    let range = egui::TextEdit::load_state(ctx, id)?.cursor.char_range()?.as_sorted_char_range();
    Some(byte(text, range.start)..byte(text, range.end))
}

/// Makes `change` to the text of the field `id`, a step of its own in the field's undo.
fn make(ctx: &egui::Context, id: egui::Id, text: &mut String, change: Change) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let was = state.cursor.char_range().unwrap_or(CCursorRange::one(CCursor::new(0)));
    let mut undo = state.undoer();
    undo.add_undo(&(was, text.clone()));
    text.replace_range(change.at, &change.put);
    let caret = CCursorRange::one(CCursor::new(text[..change.caret].chars().count()));
    state.cursor.set_char_range(Some(caret));
    undo.add_undo(&(caret, text.clone()));
    state.set_undoer(undo);
    state.store(ctx, id);
}

/// What the keys pressed do that a field for text of any kind doesn't. Says whether they changed
/// `text`, and whether what may follow is to be suggested.
fn keys(language: Language, ctx: &egui::Context, id: egui::Id, text: &mut String, state: &mut State) -> (bool, bool) {
    let Some(at) = picked(ctx, id, text) else { return (false, false) };
    let pressed = |mods: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(mods, key));
    if state.open {
        let last = state.found.list.len().saturating_sub(1);
        let page = (LIST_H / theme::ROW_H) as isize - 1;
        for (key, by) in [(Key::ArrowDown, 1), (Key::ArrowUp, -1), (Key::PageDown, page), (Key::PageUp, -page)] {
            if pressed(Modifiers::NONE, key) {
                state.lit = Some(state.lit.map_or(if by > 0 { 0 } else { last }, |lit| lit.saturating_add_signed(by).min(last)));
            }
        }
        if pressed(Modifiers::NONE, Key::Escape) {
            state.open = false;
        }
        let taken = if pressed(Modifiers::NONE, Key::Tab) { Some(state.lit.unwrap_or(0)) } else { state.lit.filter(|_| pressed(Modifiers::NONE, Key::Enter)) };
        if let Some(chosen) = taken.and_then(|i| state.found.list.get(i)) {
            let change = accepted(language, text, &state.found.word, chosen);
            // What it takes is suggested next.
            let more = change.caret < change.at.start + change.put.len() || change.put.ends_with("= ");
            make(ctx, id, text, change);
            state.open = false;
            return (true, more);
        }
    }
    if pressed(Modifiers::CTRL, Key::Space) {
        return (false, true);
    }
    let typed = ctx.input(|i| {
        let mut texts = i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.clone()) } else { None });
        texts.next().filter(|_| texts.next().is_none())
    });
    let change = if pressed(Modifiers::SHIFT, Key::Tab) {
        Some(indented(text, at, true))
    } else if pressed(Modifiers::NONE, Key::Tab) {
        Some(if text[at.clone()].contains('\n') { indented(text, at, false) } else { Change { caret: at.start + INDENT.len(), at, put: INDENT.into() } })
    } else if pressed(Modifiers::NONE, Key::Enter) {
        Some(new_line(text, at))
    } else {
        let change = typed.and_then(|t| t.parse::<char>().ok()).and_then(|c| bracket(text, at, c));
        if change.is_some() {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
        }
        change
    };
    let Some(change) = change else { return (false, false) };
    make(ctx, id, text, change);
    state.open = false;
    (true, false)
}

/// The field `id` for the script `text` in `language`, in which `problems` are wrong. Says whether it was changed.
pub fn show(table: &mut Table<'_>, id: egui::Id, language: Language, text: &mut String, problems: &[Problem]) -> bool {
    let ctx = table.ui().ctx().clone();
    let mut state: State = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let focused = ctx.memory(|m| m.has_focus(id));
    let (mut changed, mut ask) = (false, false);
    // Written by something else (undone, a preset, an agent), it has other places than were looked up.
    if state.left != *text {
        state.open = false;
    }
    if focused {
        (changed, ask) = keys(language, &ctx, id, text, &mut state);
    }
    let typed = focused && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_))));
    let deleted = focused && ctx.input(|i| i.key_pressed(Key::Backspace));
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| ui.fonts_mut(|f| f.layout_job(colored(language, text.as_str(), problems)));
    let output = table.area(|ui| {
        ui.painter().rect_filled(egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), HEIGHT)), 0.0, theme::bg());
        egui::ScrollArea::both().id_salt(id).max_height(HEIGHT).min_scrolled_height(HEIGHT).auto_shrink(false).show(ui, |ui| {
            let margin = egui::Margin { left: NUMBERS_W, right: 8, top: 6, bottom: 6 };
            let field = egui::TextEdit::multiline(text).id(id).code_editor().frame(false).margin(margin).desired_width(f32::INFINITY).min_size(vec2(0.0, HEIGHT)).char_limit(script::LONGEST).layouter(&mut layouter);
            let output = field.show(ui);
            for (i, row) in output.galley.rows.iter().enumerate() {
                let y = output.galley_pos.y + row.rect().center().y;
                let color = if problems.iter().any(|p| p.line == i + 1) { theme::arm() } else { theme::text_dim().gamma_multiply(0.7) };
                ui.painter().text(pos2(output.galley_pos.x - 12.0, y), egui::Align2::RIGHT_CENTER, i + 1, FontId::monospace(TEXT - 2.5), color);
            }
            output
        }).inner
    });
    super::widgets::name_area(&output.response, "Script");
    changed |= output.response.changed();
    // The window itself may be behind another while agents type in it.
    let focused = ctx.memory(|m| m.has_focus(id));
    let caret = picked(&ctx, id, text).map_or(0, |at| at.end);
    if ask {
        state.look(language, text, caret, true);
    } else if focused && changed && (typed || deleted && state.open) {
        let last = text[..caret].chars().next_back().unwrap_or(' ');
        state.look(language, text, caret, false);
        // Between words only what is wanted there is worth the room.
        state.open &= !state.found.word.is_empty() || matches!(last, '.' | ':') || typed && (state.found.wanted.is_some() || state.found.list.iter().all(|s| s.kind == Kind::Option));
        state.open &= !last.is_ascii_digit() || !text[state.found.word.clone()].starts_with(|c: char| c.is_ascii_digit());
    } else if caret != state.caret || changed {
        state.open = false;
    }
    state.caret = caret;
    if state.open {
        let place = output.galley.pos_from_cursor(CCursor::new(text[..state.found.word.start.min(text.len())].chars().count())).translate(output.galley_pos.to_vec2());
        let (clicked, over) = suggestions(language, &ctx, id, place, output.response.layer_id, &state);
        if let Some(chosen) = clicked.and_then(|i| state.found.list.get(i)) {
            let change = accepted(language, text, &state.found.word, chosen);
            make(&ctx, id, text, change);
            ctx.memory_mut(|m| m.request_focus(id));
            (changed, state.open) = (true, false);
            state.caret = picked(&ctx, id, text).map_or(0, |at| at.end);
        } else if !focused && !over {
            state.open = false;
        }
    } else if let Some(pointer) = output.response.hover_pos().filter(|_| !typed) {
        tell(language, &output, pointer, text, problems, &mut state);
    }
    if focused {
        // Escape closes the list before it leaves the field, and Tab stays in it.
        let filter = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: state.open };
        ctx.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    }
    state.left.clone_from(text);
    ctx.data_mut(|d| d.insert_temp(id, state));
    changed
}

/// Tells what is wrong where the pointer is, or what the word there does.
fn tell(language: Language, output: &egui::text_edit::TextEditOutput, pointer: egui::Pos2, text: &str, problems: &[Problem], state: &mut State) {
    let on = output.galley.cursor_from_pos(pointer - output.galley_pos);
    let drawn = output.galley.pos_from_cursor(on).translate(output.galley_pos.to_vec2());
    if drawn.distance_to_pos(pointer) > 2.0 * TEXT {
        return;
    }
    let at = byte(text, on.index);
    if state.told.as_ref().is_none_or(|(was, long, _)| (*was, *long) != (at, text.len())) {
        let wrong = problems.iter().find(|p| p.at.start <= at && at <= p.at.end && !p.at.is_empty()).map(|p| (p.text.clone(), String::new()));
        let word = || language.word_at(text, at).map(|(_, said, declared)| (declared.to_string(), said.to_string()));
        state.told = Some((at, text.len(), wrong.or_else(word)));
    }
    if let Some((_, _, Some((first, then)))) = &state.told {
        output.response.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(first);
            if !then.is_empty() {
                ui.weak(then);
            }
        });
    }
}

/// The list of what is suggested at `place`, and what the one lit does. Says which was clicked, and
/// whether the pointer is over it.
fn suggestions(language: Language, ctx: &egui::Context, id: egui::Id, place: egui::Rect, layer: egui::LayerId, state: &State) -> (Option<usize>, bool) {
    let mut clicked = None;
    let shown = egui::Popup::new(id.with("suggested"), ctx.clone(), egui::PopupAnchor::ParentRect(place), layer).open(true).close_behavior(egui::PopupCloseBehavior::IgnoreClicks).width(LIST_W).gap(3.0).show(|ui| {
        super::widgets::table(ui, |table| {
            table.name("Suggestions");
            let moved = ctx.data(|d| d.get_temp::<Option<usize>>(id.with("lit"))).flatten() != state.lit;
            ctx.data_mut(|d| d.insert_temp(id.with("lit"), state.lit));
            List::new(id.with("list")).up_to(LIST_H).show(table, |table| {
                for (i, s) in state.found.list.iter().enumerate() {
                    let row = ListRow::new(&s.name).selected(state.lit == Some(i)).detail(language.gives(s)).show(table);
                    if row.clicked() {
                        clicked = Some(i);
                    }
                    if moved && state.lit == Some(i) {
                        row.scroll_to_me(None);
                    }
                }
            });
            if let Some(s) = state.found.list.get(state.lit.unwrap_or(0)) {
                match language.about(&s.owner, &s.name) {
                    Some((said, declared)) => {
                        table.paragraph(declared);
                        if !said.is_empty() {
                            table.note(said);
                        }
                    }
                    None if !s.of.is_empty() => {
                        table.note(format!("{}: {}", s.name, s.of));
                    }
                    None => {}
                }
            }
        });
    });
    (clicked, shown.is_some_and(|s| s.response.contains_pointer()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` with a bar where the caret is, changed by `act`.
    fn with(text: &str, act: impl Fn(&str, Range<usize>) -> Option<Change>) -> String {
        let at = text.find('|').unwrap();
        let mut plain = text.replacen('|', "", 1);
        let change = act(&plain, at..at).unwrap_or(Change { at: at..at, put: "!".into(), caret: at });
        plain.replace_range(change.at, &change.put);
        plain.insert(change.caret, '|');
        plain
    }

    #[test]
    fn words_are_coloured_by_what_they_are() {
        let text = "-- Ä note\nlocal keys = input:arp { rate = Length.Eighth } .. 'it\\'s' .. 1.5";
        let found = tokens(Language::Notes, text);
        assert!(found.iter().map(|(at, _)| at.len()).sum::<usize>() == text.len() && found.windows(2).all(|w| w[0].0.end == w[1].0.start));
        let of = |word: &str| found.iter().find(|(at, _)| text[at.clone()] == *word).map(|(_, t)| *t);
        assert_eq!(
            [of("-- Ä note"), of("local"), of("input"), of("arp"), of("Length"), of("Eighth"), of("'it\\'s'"), of("1.5")],
            [Token::Comment, Token::Keyword, Token::Given, Token::Member, Token::Given, Token::Member, Token::Text, Token::Number].map(Some)
        );
        for open in ["'", "[[", "--[[", "\"\\", ""] {
            tokens(Language::Notes, open);
        }
        let wrong = [Problem { at: 11..16, line: 2, text: String::new() }];
        let job = colored(Language::Notes, text, &wrong);
        assert_eq!(job.sections.iter().filter(|s| s.format.underline.width > 0.0).map(|s| &text[s.byte_range.clone()]).collect::<Vec<_>>(), ["local"]);
    }

    #[test]
    fn brackets_and_lines_are_kept_in_order() {
        let enter = |text: &str| with(text, |t, at| Some(new_line(t, at)));
        assert_eq!(enter("return pattern {|}"), "return pattern {\n    |\n}");
        assert_eq!(enter("    a,|"), "    a,\n    |");
        assert_eq!(enter("|"), "\n|");
        let typed = |text: &str, c: char| with(text, |t, at| bracket(t, at, c));
        assert_eq!(typed("merge |", '{'), "merge {|}");
        assert_eq!(typed("play|", '('), "play(|)");
        assert_eq!(typed("|play", '('), "!|play".replacen("!|", "|!", 1));
        assert_eq!(typed("play(a|)", ')'), "play(a)|");
        assert_eq!(typed("play((a|)", ')'), "play((a|!)");
        let tab = |text: &str, out: bool| with(text, |t, at| Some(indented(t, at, out)));
        assert_eq!(tab("a\n      b|\nc", true), "a\n  b|\nc");
        assert_eq!(tab("a|", true), "a|");
    }

    #[test]
    fn what_is_suggested_is_taken_with_what_it_is_called_with() {
        let first = |text: &str| {
            let at = text.find('|').unwrap();
            let plain = text.replacen('|', "", 1);
            let found = Language::Notes.suggest(&plain, at);
            with(text, |t, _| Some(accepted(Language::Notes, t, &found.word, &found.list[0])))
        };
        assert_eq!(first("return input:tr|"), "return input:transpose(|)");
        assert_eq!(first("return input:snap|"), "return input:snapToScale()|");
        assert_eq!(first("return input:ar|"), "return input:arp { | }");
        assert_eq!(first("return input:ar| { rate = Length.Half }"), "return input:arp| { rate = Length.Half }");
        assert_eq!(first("return input:arp { ra| }"), "return input:arp { rate = | }");
        assert_eq!(first("return merg|"), "return merge { | }");
        assert_eq!(first("return input:below(Note.|)"), "return input:below(Note.C3|)");
        assert_eq!(first("return generate { pick = Pick.Wa| }"), "return generate { pick = Pick.Walk { | } }");
        assert_eq!(first("return generate { chance = kno| }"), "return generate { chance = knob(|) }");
    }

    #[test]
    fn nothing_is_suggested_where_words_are_free() {
        for text in ["-- tr|\nreturn input", "local de| = 1 return input", "return input:chance(knob('Le|'))"] {
            let at = text.find('|').unwrap();
            assert_eq!(Language::Notes.suggest(&text.replacen('|', "", 1), at).list, [], "{text}");
        }
    }

    /// A field typed into, pass by pass.
    struct Typing {
        ctx: egui::Context,
        text: String,
        time: f64,
    }

    impl Typing {
        fn new(text: &str) -> Self {
            let mut typing = Self { ctx: egui::Context::default(), text: text.into(), time: 0.0 };
            typing.pass(Vec::new());
            typing.ctx.memory_mut(|m| m.request_focus(egui::Id::new("field")));
            typing.key(Key::End);
            typing
        }

        fn pass(&mut self, events: Vec<egui::Event>) {
            self.time += 0.02;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0));
            let input = egui::RawInput { events, time: Some(self.time), screen_rect: Some(screen), ..Default::default() };
            let text = &mut self.text;
            let _ = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    super::super::widgets::table(ui, |table| {
                        let problems = Language::Notes.make(&text.as_str().into());
                        show(table, egui::Id::new("field"), Language::Notes, text, problems.as_ref().as_ref().err().map_or(&[][..], Vec::as_slice));
                    });
                });
            });
        }

        fn key(&mut self, key: Key) {
            let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            self.pass(vec![event(true)]);
            self.pass(vec![event(false)]);
        }

        fn write(&mut self, text: &str) {
            for c in text.chars() {
                self.pass(vec![egui::Event::Text(c.to_string())]);
                self.pass(Vec::new());
            }
        }

        /// What is suggested now, while the list is open.
        fn suggested(&self) -> Vec<String> {
            let state: State = self.ctx.data(|d| d.get_temp(egui::Id::new("field"))).unwrap_or_default();
            if state.open { state.found.list.into_iter().map(|s| s.name).collect() } else { Vec::new() }
        }
    }

    #[test]
    fn a_script_is_written_with_a_few_letters_and_enter() {
        let mut typing = Typing::new("");
        typing.write("return input:ar");
        assert_eq!(typing.suggested().first().map(String::as_str), Some("arp"));
        typing.key(Key::Enter);
        assert_eq!(typing.text, "return input:arp {  }");
        assert!(typing.suggested().contains(&"rate".to_string()), "what it takes is suggested: {:?}", typing.suggested());
        typing.write("ra");
        typing.key(Key::Enter);
        assert_eq!(typing.suggested(), ["Length"]);
        typing.key(Key::Tab);
        typing.write(".Eigh");
        typing.key(Key::Enter);
        assert_eq!(typing.text, "return input:arp { rate = Length.Eighth }");
        assert!(typing.suggested().is_empty());
        // Enter where nothing was picked is a new line; Escape closes the list and stays in the field.
        typing.write(", ");
        assert!(!typing.suggested().is_empty());
        typing.key(Key::Escape);
        assert!(typing.suggested().is_empty() && typing.ctx.memory(|m| m.has_focus(egui::Id::new("field"))));
        typing.key(Key::Enter);
        assert_eq!(typing.text, "return input:arp { rate = Length.Eighth, \n }");
        // Another text put there while the list is open has nothing of it.
        typing.write("ga");
        assert!(!typing.suggested().is_empty());
        typing.text = "x".into();
        typing.key(Key::Enter);
        assert!(typing.suggested().is_empty() && !typing.text.contains("gate"), "{}", typing.text);
    }
}
