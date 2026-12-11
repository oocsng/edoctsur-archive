//! Terminal and editor dictation sessions.
//! Ported from Code-OSS `src/vs/workbench/contrib/terminalContrib/voice/browser/terminalVoice.ts`,
//! `terminalVoiceActions.ts`, and `src/vs/workbench/contrib/codeEditor/browser/dictation/editorDictation.ts`.

use crate::app::Workbench;
use crate::editor_view::EditorView;
use crate::speech::{SpeechToTextEvent, SpeechToTextSession, SpeechToTextStatus};
use crate::terminal::TerminalView;
use edoctsur_text::{Edit, Position, Range};
use gpui::{Context, Entity, Window};
use std::time::Duration;

/// Spoken-word to symbol substitutions applied to terminal dictation (`terminalVoice.ts:38-79`).
/// Multi-word phrases precede their single-word forms.
const SYMBOL_MAP: &[(&str, &str)] = &[
    ("dollar sign", "$"),
    ("double quote", "\""),
    ("open paren", "("),
    ("close paren", ")"),
    ("open parenthesis", "("),
    ("close parenthesis", ")"),
    ("open bracket", "["),
    ("close bracket", "]"),
    ("open brace", "{"),
    ("close brace", "}"),
    ("open angle bracket", "<"),
    ("close angle bracket", ">"),
    ("greater than", ">"),
    ("less than", "<"),
    ("ampersand", "&"),
    ("dollar", "$"),
    ("percent", "%"),
    ("asterisk", "*"),
    ("star", "*"),
    ("plus", "+"),
    ("equals", "="),
    ("exclamation", "!"),
    ("forward slash", "/"),
    ("slash", "/"),
    ("backslash", "\\"),
    ("pipe", "|"),
    ("tilde", "~"),
    ("caret", "^"),
    ("at sign", "@"),
    ("hashtag", "#"),
    ("pound", "#"),
    ("hash", "#"),
    ("colon", ":"),
    ("semicolon", ";"),
    ("underscore", "_"),
    ("hyphen", "-"),
    ("dash", "-"),
    ("dot", "."),
    ("period", "."),
    ("quote", "'"),
];

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn replace_word_ci(input: &str, needle: &str, replacement: &str) -> String {
    let bytes = input.as_bytes();
    let n_bytes = needle.as_bytes();
    let n_len = n_bytes.len();
    if n_len == 0 || bytes.len() < n_len {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + n_len <= bytes.len()
            && bytes[i..i + n_len].eq_ignore_ascii_case(n_bytes)
            && (i == 0 || !is_word_byte(bytes[i - 1]))
            && (i + n_len == bytes.len() || !is_word_byte(bytes[i + n_len]))
        {
            out.push_str(replacement);
            i += n_len;
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Applies terminal-specific normalization to dictated text (`terminalVoice.ts:82-91`).
pub fn post_process_terminal_dictation(text: &str) -> String {
    let mut input: String = text
        .chars()
        .filter(|c| !matches!(c, '.' | ',' | '?' | ';' | '!'))
        .collect();
    for &(spoken, symbol) in SYMBOL_MAP {
        input = replace_word_ci(&input, spoken, symbol);
    }
    // Lowercase the first word's leading ASCII capital (`terminalVoice.ts:89`).
    for (idx, ch) in input.char_indices() {
        if ch.is_whitespace() {
            continue;
        }
        if ch.is_ascii_uppercase() {
            let lower = ch.to_ascii_lowercase();
            let mut out = String::with_capacity(input.len());
            out.push_str(&input[..idx]);
            out.push(lower);
            out.push_str(&input[idx + ch.len_utf8()..]);
            return out;
        }
        break;
    }
    input
}

/// Visual state rendered on the active `TerminalView` while dictation is active
/// (`terminalVoice.ts:377-494`, `terminalVoice.css:6-51`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalVoiceOverlay {
    /// True once `SpeechToTextStatus::Started` has been received.
    pub recording: bool,
    /// Raw live transcript shown as ghost text during `Recognizing`.
    pub ghost_text: Option<String>,
    /// Character length of staged `_input` used to offset the mic decoration (`terminalVoice.ts:386-387`).
    pub staged_input_len: usize,
}

/// Active terminal dictation session owned by `Workbench` (`terminalVoice.ts:93-375`).
pub(crate) struct TerminalVoiceSession {
    pub(crate) terminal_id: u64,
    pub(crate) view: Entity<TerminalView>,
    pub(crate) input: String,
    pub(crate) active: bool,
    session: SpeechToTextSession,
    _task: gpui::Task<()>,
    timeout_task: Option<gpui::Task<()>>,
}

impl TerminalVoiceSession {
    fn cancel(self) {
        self.session.cancel();
    }
}

/// Active editor dictation session owned by `Workbench` (`editorDictation.ts:302-403`).
pub(crate) struct EditorVoiceSession {
    pub(crate) view: Entity<EditorView>,
    preview_start: Option<Position>,
    last_replace_len: usize,
    session: SpeechToTextSession,
    _task: gpui::Task<()>,
}

impl EditorVoiceSession {
    fn cancel(self) {
        self.session.cancel();
    }
}

impl Workbench {
    pub(crate) fn terminal_dictation_in_progress(&self) -> bool {
        self.terminal_voice.as_ref().is_some_and(|v| v.active)
    }

    pub(crate) fn editor_dictation_in_progress(&self) -> bool {
        self.editor_voice.is_some()
    }

    pub(crate) fn voice_settings(&self) -> crate::settings::VoiceSettings {
        if let Some(path) = self.user_file_path(crate::app::UserFile::Settings)
            && let Ok(text) = std::fs::read_to_string(path)
            && let Ok(s) = crate::settings::parse_voice_settings(&text)
        {
            return s;
        }
        crate::settings::VoiceSettings::default()
    }

    /// Toggles or starts terminal dictation (`terminalVoiceActions.ts:40-59`, `terminalVoice.ts:133-216`).
    pub(crate) fn start_terminal_voice(&mut self, window: &Window, cx: &mut Context<Self>) {
        // Toggle: invoking again while active stops and sends staged text (`terminalVoiceActions.ts:44-47`).
        if self.terminal_dictation_in_progress() {
            self.stop_terminal_voice(true, cx);
            return;
        }
        self.stop_terminal_voice(false, cx);

        let Some(view) = self.active_terminal(window, cx).cloned() else {
            return;
        };
        let terminal_id = view.read(cx).instance.id;
        view.update(cx, |v, cx| {
            v.dismiss_initial_hint(cx);
        });

        let voice_settings = self.voice_settings();
        let Ok(session) = self
            .speech
            .create_speech_to_text_session(Some(&voice_settings.speech_language))
        else {
            return;
        };

        let rx = session.events.clone();
        let timeout_ms = voice_settings.speech_timeout_ms;
        let task = cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let stop_loop = this
                    .update(cx, |wb, cx| wb.handle_terminal_voice_event(terminal_id, event, timeout_ms, cx))
                    .unwrap_or(true);
                if stop_loop {
                    break;
                }
            }
        });

        self.terminal_voice = Some(TerminalVoiceSession {
            terminal_id,
            view,
            input: String::new(),
            active: false,
            session,
            _task: task,
            timeout_task: None,
        });
        cx.notify();
    }

    /// Stops terminal dictation; if `send` is true, writes staged text to the PTY (`terminalVoice.ts:327-369`).
    pub(crate) fn stop_terminal_voice(&mut self, send: bool, cx: &mut Context<Self>) {
        let Some(voice) = self.terminal_voice.take() else {
            return;
        };
        let input = voice.input.clone();
        let view = voice.view.clone();
        voice.cancel();
        if send && !input.is_empty() {
            view.update(cx, |v, cx| v.send_text(&input, false, cx));
        }
        view.update(cx, |v, cx| {
            v.voice = None;
            cx.notify();
        });
        cx.notify();
    }

    /// Called when the active terminal changes or a terminal is closed (`terminalVoice.ts:138-148`).
    pub(crate) fn on_terminal_active_changed(&mut self, active_id: Option<u64>, cx: &mut Context<Self>) {
        if let Some(v) = &self.terminal_voice
            && Some(v.terminal_id) != active_id
        {
            self.stop_terminal_voice(false, cx);
        }
    }

    pub(crate) fn on_terminal_disposed(&mut self, disposed_id: u64, cx: &mut Context<Self>) {
        if let Some(v) = &self.terminal_voice
            && v.terminal_id == disposed_id
        {
            self.stop_terminal_voice(false, cx);
        }
    }

    fn handle_terminal_voice_event(
        &mut self,
        terminal_id: u64,
        event: SpeechToTextEvent,
        timeout_ms: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(voice) = self.terminal_voice.as_mut() else {
            return true;
        };
        if voice.terminal_id != terminal_id {
            return true;
        }
        match event.status {
            SpeechToTextStatus::Started => {
                voice.active = true;
                let staged_len = voice.input.chars().count();
                let view = voice.view.clone();
                view.update(cx, |v, cx| {
                    v.voice = Some(TerminalVoiceOverlay {
                        recording: true,
                        ghost_text: None,
                        staged_input_len: staged_len,
                    });
                    cx.notify();
                });
                cx.notify();
                false
            }
            SpeechToTextStatus::Recognizing => {
                if let Some(text) = &event.text {
                    voice.input = format!(" {}", post_process_terminal_dictation(text));
                }
                let staged_len = voice.input.chars().count();
                let ghost = event.text.filter(|t| !t.is_empty());
                let view = voice.view.clone();
                // Cancel any pending silence timeout while speech is streaming (`terminalVoice.ts:193-195`).
                if timeout_ms > 0 {
                    voice.timeout_task = None;
                }
                view.update(cx, |v, cx| {
                    v.voice = Some(TerminalVoiceOverlay {
                        recording: true,
                        ghost_text: ghost,
                        staged_input_len: staged_len,
                    });
                    cx.notify();
                });
                if timeout_ms > 0 {
                    let timer = cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(timeout_ms))
                            .await;
                        let _ = this.update(cx, |wb, cx| {
                            wb.stop_terminal_voice(true, cx);
                        });
                    });
                    if let Some(v) = self.terminal_voice.as_mut() {
                        v.timeout_task = Some(timer);
                    }
                }
                cx.notify();
                false
            }
            SpeechToTextStatus::Recognized => {
                if let Some(text) = &event.text {
                    voice.input = format!(" {}", post_process_terminal_dictation(text));
                }
                let to_send = std::mem::take(&mut voice.input);
                let view = voice.view.clone();
                voice.timeout_task = None;
                if !to_send.is_empty() {
                    view.update(cx, |v, cx| v.send_text(&to_send, false, cx));
                }
                view.update(cx, |v, cx| {
                    v.voice = Some(TerminalVoiceOverlay {
                        recording: true,
                        ghost_text: None,
                        staged_input_len: 0,
                    });
                    cx.notify();
                });
                cx.notify();
                false
            }
            SpeechToTextStatus::Stopped | SpeechToTextStatus::Error => {
                self.stop_terminal_voice(false, cx);
                true
            }
        }
    }

    /// Toggles or starts editor dictation (`editorDictation.ts:90-106, 302-389`).
    pub(crate) fn start_editor_dictation(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_voice.is_some() {
            self.stop_editor_dictation(cx);
            return;
        }
        let Some(view) = self.area.active_view().cloned() else {
            return;
        };
        let voice_settings = self.voice_settings();
        let Ok(session) = self
            .speech
            .create_speech_to_text_session(Some(&voice_settings.speech_language))
        else {
            return;
        };
        let rx = session.events.clone();
        let task = cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let stop_loop = this
                    .update(cx, |wb, cx| wb.handle_editor_voice_event(event, cx))
                    .unwrap_or(true);
                if stop_loop {
                    break;
                }
            }
        });
        self.editor_voice = Some(EditorVoiceSession {
            view,
            preview_start: None,
            last_replace_len: 0,
            session,
            _task: task,
        });
        cx.notify();
    }

    pub(crate) fn stop_editor_dictation(&mut self, cx: &mut Context<Self>) {
        if let Some(voice) = self.editor_voice.take() {
            voice.cancel();
            cx.notify();
        }
    }

    fn handle_editor_voice_event(&mut self, event: SpeechToTextEvent, cx: &mut Context<Self>) -> bool {
        let Some(voice) = self.editor_voice.as_mut() else {
            return true;
        };
        match event.status {
            SpeechToTextStatus::Started => false,
            SpeechToTextStatus::Recognizing => {
                if let Some(text) = event.text
                    && !text.is_empty()
                {
                    Self::replace_editor_dictation_text(voice, &text, true, cx);
                }
                false
            }
            SpeechToTextStatus::Recognized => {
                if let Some(text) = event.text
                    && !text.is_empty()
                {
                    let final_text = format!("{text} ");
                    Self::replace_editor_dictation_text(voice, &final_text, false, cx);
                }
                false
            }
            SpeechToTextStatus::Stopped | SpeechToTextStatus::Error => {
                self.stop_editor_dictation(cx);
                true
            }
        }
    }

    /// Replaces the in-progress preview range in the editor (`editorDictation.ts:320-353`).
    fn replace_editor_dictation_text(
        voice: &mut EditorVoiceSession,
        text: &str,
        is_preview: bool,
        cx: &mut Context<Self>,
    ) {
        let view = voice.view.clone();
        let start = voice.preview_start.unwrap_or_else(|| view.read(cx).state.primary().head);
        let prev_len = voice.last_replace_len;
        let end = Position { line: start.line, column: start.column + prev_len as u32 };
        let edit = Edit { range: Range { start, end }, text: text.to_string() };
        view.update(cx, |ed, cx| {
            ed.apply_server_edits(&[edit], is_preview, cx);
            cx.notify();
        });
        if is_preview {
            voice.preview_start = Some(start);
            voice.last_replace_len = text.chars().count();
        } else {
            voice.preview_start = None;
            voice.last_replace_len = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors Code-OSS `terminalVoice.test.ts:25-47`.
    #[test]
    fn post_process_terminal_dictation_matches_code_oss() {
        assert_eq!(post_process_terminal_dictation("ls dash la"), "ls - la");
        assert_eq!(post_process_terminal_dictation("echo dollar sign path"), "echo $ path");
        assert_eq!(post_process_terminal_dictation("git status."), "git status");
        assert_eq!(post_process_terminal_dictation("Echo hello"), "echo hello");
        assert_eq!(post_process_terminal_dictation("a ampersand b ampersand c"), "a & b & c");
        assert_eq!(post_process_terminal_dictation("  Cargo check?"), "  cargo check");
    }
}
