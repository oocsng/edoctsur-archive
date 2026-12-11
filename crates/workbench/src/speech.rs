//! Speech-to-text service and native Windows speech recognition provider.
//! Ported from Code-OSS `src/vs/workbench/contrib/speech/common/speechService.ts`
//! and `src/vs/workbench/contrib/speech/browser/speechService.ts`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Status of a speech-to-text recognition event (`speechService.ts:26-32`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechToTextStatus {
    Started,
    Recognizing,
    Recognized,
    Stopped,
    Error,
}

/// Event emitted by an active speech-to-text session (`speechService.ts:34-37`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechToTextEvent {
    pub status: SpeechToTextStatus,
    pub text: Option<String>,
}

/// Options passed when starting a speech-to-text session (`speechService.ts:75-77`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeechToTextSessionOptions {
    pub language: Option<String>,
}

/// Active speech-to-text session (`speechService.ts:39-41`).
/// Dropping or calling `cancel` stops the underlying recognizer.
pub struct SpeechToTextSession {
    pub events: async_channel::Receiver<SpeechToTextEvent>,
    cancelled: Arc<AtomicBool>,
    on_cancel: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl SpeechToTextSession {
    pub fn new(
        events: async_channel::Receiver<SpeechToTextEvent>,
        on_cancel: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            events,
            cancelled: Arc::new(AtomicBool::new(false)),
            on_cancel: Some(Arc::new(on_cancel)),
        }
    }

    pub fn cancel(&self) {
        if !self.cancelled.swap(true, Ordering::SeqCst)
            && let Some(cb) = &self.on_cancel
        {
            cb();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl Drop for SpeechToTextSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Speech provider interface (`speechService.ts:83-89`).
pub trait SpeechProvider: Send + Sync {
    fn display_name(&self) -> &str;
    fn create_speech_to_text_session(&self, options: SpeechToTextSessionOptions) -> SpeechToTextSession;
}

/// Supported speech language tags (`speechService.ts:163-243`).
pub const SPEECH_LANGUAGES: &[&str] = &[
    "da-DK", "de-DE", "en-AU", "en-CA", "en-GB", "en-IE", "en-IN", "en-NZ", "en-US",
    "es-ES", "es-MX", "fr-CA", "fr-FR", "hi-IN", "it-IT", "ja-JP", "ko-KR", "nl-NL",
    "pt-PT", "pt-BR", "ru-RU", "sv-SE", "tr-TR", "zh-CN", "zh-HK", "zh-TW",
];

/// Resolves `accessibility.voice.speechLanguage` to a BCP-47 tag (`speechService.ts:245-261`).
pub fn speech_language_config_to_language(config: Option<&str>, display_lang: &str) -> String {
    if let Some(cfg) = config {
        if cfg == "auto" {
            if display_lang != "en" {
                let mut parts = display_lang.split('-');
                let first = parts.next().unwrap_or("");
                let second = parts.next().unwrap_or(first).to_ascii_uppercase();
                let candidate = format!("{first}-{second}");
                return speech_language_config_to_language(Some(&candidate), "en");
            }
        } else if SPEECH_LANGUAGES.contains(&cfg) {
            return cfg.to_string();
        }
    }
    "en-US".to_string()
}

/// Registry of speech providers (`speechService.ts:50-266`).
#[derive(Default)]
pub struct SpeechService {
    providers: Vec<(String, Arc<dyn SpeechProvider>)>,
}

impl SpeechService {
    pub fn with_default_provider() -> Self {
        let mut svc = Self::default();
        #[cfg(windows)]
        svc.register_provider("windows-speech", Arc::new(windows_speech::WindowsSpeechProvider));
        svc
    }

    pub fn has_speech_provider(&self) -> bool {
        !self.providers.is_empty()
    }

    pub fn register_provider(&mut self, id: impl Into<String>, provider: Arc<dyn SpeechProvider>) {
        let id = id.into();
        if let Some(slot) = self.providers.iter_mut().find(|(k, _)| k == &id) {
            slot.1 = provider;
        } else {
            self.providers.push((id, provider));
        }
    }

    pub fn clear_providers(&mut self) {
        self.providers.clear();
    }

    /// Starts a speech-to-text session using the first registered provider (`speechService.ts:170-266`).
    pub fn create_speech_to_text_session(
        &self,
        language_config: Option<&str>,
    ) -> Result<SpeechToTextSession, String> {
        let Some((_, provider)) = self.providers.first() else {
            return Err("No Speech provider is registered.".to_string());
        };
        let language = speech_language_config_to_language(language_config, "en");
        Ok(provider.create_speech_to_text_session(SpeechToTextSessionOptions {
            language: Some(language),
        }))
    }
}

#[cfg(windows)]
mod windows_speech {
    use super::{
        SpeechProvider, SpeechToTextEvent, SpeechToTextSession, SpeechToTextSessionOptions,
        SpeechToTextStatus,
    };
    use std::sync::{Arc, Condvar, Mutex};
    use windows::Foundation::TypedEventHandler;
    use windows::Globalization::Language;
    use windows::Media::SpeechRecognition::{
        SpeechContinuousRecognitionCompletedEventArgs,
        SpeechContinuousRecognitionResultGeneratedEventArgs, SpeechContinuousRecognitionSession,
        SpeechRecognitionHypothesisGeneratedEventArgs, SpeechRecognitionResultStatus,
        SpeechRecognizer,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::core::HSTRING;

    /// Offline Windows speech recognition provider backed by `Windows.Media.SpeechRecognition`.
    pub struct WindowsSpeechProvider;

    impl SpeechProvider for WindowsSpeechProvider {
        fn display_name(&self) -> &str {
            "Windows Speech Recognition"
        }

        fn create_speech_to_text_session(
            &self,
            options: SpeechToTextSessionOptions,
        ) -> SpeechToTextSession {
            let (tx, rx) = async_channel::unbounded();
            let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
            let stop_for_cancel = stop_signal.clone();
            let stop_for_thread = stop_signal;
            let language = options.language;

            std::thread::Builder::new()
                .name("edoctsur-speech".into())
                .spawn(move || {
                    run_recognition_thread(language, tx, stop_for_thread);
                })
                .ok();

            SpeechToTextSession::new(rx, move || {
                let (lock, cvar) = &*stop_for_cancel;
                if let Ok(mut stopped) = lock.lock() {
                    *stopped = true;
                    cvar.notify_all();
                }
            })
        }
    }

    fn run_recognition_thread(
        language: Option<String>,
        tx: async_channel::Sender<SpeechToTextEvent>,
        stop_signal: Arc<(Mutex<bool>, Condvar)>,
    ) {
        let com_inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let res = run_recognition_inner(language.as_deref(), &tx, &stop_signal);
        if let Err(err) = res {
            let _ = tx.send_blocking(SpeechToTextEvent {
                status: SpeechToTextStatus::Error,
                text: Some(err.to_string()),
            });
        }
        let _ = tx.send_blocking(SpeechToTextEvent {
            status: SpeechToTextStatus::Stopped,
            text: None,
        });
        if com_inited {
            unsafe { CoUninitialize() };
        }
    }

    fn run_recognition_inner(
        language: Option<&str>,
        tx: &async_channel::Sender<SpeechToTextEvent>,
        stop_signal: &Arc<(Mutex<bool>, Condvar)>,
    ) -> windows::core::Result<()> {
        let recognizer = match language {
            Some(tag) => Language::CreateLanguage(&HSTRING::from(tag))
                .and_then(|lang| SpeechRecognizer::Create(&lang))
                .or_else(|_| SpeechRecognizer::new())?,
            None => SpeechRecognizer::new()?,
        };

        let compilation = recognizer.CompileConstraintsAsync()?.join()?;
        if compilation.Status()? != SpeechRecognitionResultStatus::Success {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "Failed to compile Windows speech recognition dictation constraints.",
            ));
        }

        let session = recognizer.ContinuousRecognitionSession()?;

        let tx_hyp = tx.clone();
        let hyp_token = recognizer.HypothesisGenerated(&TypedEventHandler::<
            SpeechRecognizer,
            SpeechRecognitionHypothesisGeneratedEventArgs,
        >::new(move |_, args| {
            if let Some(args) = args.as_ref()
                && let Ok(hyp) = args.Hypothesis()
                && let Ok(text) = hyp.Text()
            {
                let text = text.to_string();
                if !text.is_empty() {
                    let _ = tx_hyp.send_blocking(SpeechToTextEvent {
                        status: SpeechToTextStatus::Recognizing,
                        text: Some(text),
                    });
                }
            }
            Ok(())
        }))?;

        let tx_res = tx.clone();
        let res_token = session.ResultGenerated(&TypedEventHandler::<
            SpeechContinuousRecognitionSession,
            SpeechContinuousRecognitionResultGeneratedEventArgs,
        >::new(move |_, args| {
            if let Some(args) = args.as_ref()
                && let Ok(result) = args.Result()
                && let Ok(text) = result.Text()
            {
                let text = text.to_string();
                if !text.is_empty() {
                    let _ = tx_res.send_blocking(SpeechToTextEvent {
                        status: SpeechToTextStatus::Recognized,
                        text: Some(text),
                    });
                }
            }
            Ok(())
        }))?;

        let stop_on_complete = stop_signal.clone();
        let completed_token = session.Completed(&TypedEventHandler::<
            SpeechContinuousRecognitionSession,
            SpeechContinuousRecognitionCompletedEventArgs,
        >::new(move |_, _| {
            let (lock, cvar) = &*stop_on_complete;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cvar.notify_all();
            }
            Ok(())
        }))?;

        session.StartAsync()?.join()?;
        let _ = tx.send_blocking(SpeechToTextEvent {
            status: SpeechToTextStatus::Started,
            text: None,
        });

        let (lock, cvar) = &**stop_signal;
        if let Ok(mut stopped) = lock.lock() {
            while !*stopped {
                stopped = match cvar.wait(stopped) {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
            }
        }

        let _ = session.CancelAsync().and_then(|op| op.join());
        let _ = session.RemoveResultGenerated(res_token);
        let _ = session.RemoveCompleted(completed_token);
        let _ = recognizer.RemoveHypothesisGenerated(hyp_token);
        let _ = recognizer.Close();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_language_resolution() {
        assert_eq!(speech_language_config_to_language(None, "en"), "en-US");
        assert_eq!(speech_language_config_to_language(Some("auto"), "en"), "en-US");
        assert_eq!(speech_language_config_to_language(Some("auto"), "de"), "de-DE");
        assert_eq!(speech_language_config_to_language(Some("auto"), "fr-ca"), "fr-CA");
        assert_eq!(speech_language_config_to_language(Some("ja-JP"), "en"), "ja-JP");
        assert_eq!(speech_language_config_to_language(Some("invalid-XX"), "en"), "en-US");
    }
}
