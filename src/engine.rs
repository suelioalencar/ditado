//! Thread de reconhecimento: modelos embutidos, texto parcial ao vivo e texto final.

use std::io::Read as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;

use tinyasr::{Event, Files, Models, Session, Transcription, Word};

use crate::audio::{RATE, Resampler};
use crate::vocab::Vocab;

const ASR: &[u8] = include_bytes!("../models/en-es-it-pt.tzf.gz");
const VAD: &[u8] = include_bytes!("../models/silero_vad.onnx.gz");

/// Até este tamanho o texto final vem de uma passada completa sobre toda a gravação.
const FULL_PASS_LIMIT: usize = 60 * RATE as usize;

pub enum Msg {
    Begin {
        id: u64,
        lang: String,
        vocab: Vocab,
        /// O texto já está sendo inserido: o final tem de continuar o parcial, sem refazer tudo.
        live: bool,
    },
    Audio {
        id: u64,
        rate: u32,
        samples: Vec<f32>,
    },
    End {
        id: u64,
    },
}

pub enum Output {
    Partial { id: u64, text: String },
    Final { id: u64, text: String },
    Failed(String),
}

/// Pedidos que passam na frente da fila de áudio.
#[derive(Default)]
pub struct Flags {
    /// Gravação encerrada: não vale mais gastar tempo com texto parcial.
    pub stopped: AtomicU64,
    pub cancelled: AtomicU64,
}

fn gunzip(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data)
        .read_to_end(&mut out)
        .map_err(|e| format!("modelo embutido corrompido: {e}"))?;
    Ok(out)
}

pub fn load(threads: usize) -> Result<Models, String> {
    let (asr, vad) = (gunzip(ASR)?, gunzip(VAD)?);
    let mut models = Models::load(Files {
        asr: &asr,
        vad: &vad,
    })
    .map_err(str::to_string)?;
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    models.set_threads(threads.clamp(1, cores));
    Ok(models)
}

pub fn join(words: &[Word]) -> String {
    let mut out = String::new();
    for w in words {
        if !out.is_empty() && !w.join {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out
}

/// Texto acumulado de uma sessão ao vivo.
#[derive(Default)]
pub struct Live {
    committed: Vec<Word>,
    pending: Vec<Word>,
}

impl Live {
    pub fn apply(&mut self, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Commit(words) => {
                    self.committed.extend(words);
                    self.pending.clear();
                }
                Event::Replace(words) => {
                    self.committed = words;
                    self.pending.clear();
                }
                Event::Partial { mut open, tail } => {
                    open.extend(tail);
                    self.pending = open;
                }
                Event::Eou { .. } => {}
            }
        }
    }

    pub fn committed(&self) -> String {
        join(&self.committed)
    }

    pub fn shown(&self) -> String {
        let mut all = self.committed.clone();
        all.extend_from_slice(&self.pending);
        join(&all)
    }
}

/// Preferência pelas palavras do usuário. O padrão do modelo (1,3) quase não mudava o resultado;
/// com 7, nomes próprios e siglas passam a sair certos sem alterar as frases comuns testadas.
const VOCAB_SCORE: f32 = 7.0;

/// Passada completa sobre uma gravação pronta (16 kHz).
pub fn transcribe(
    models: &Models,
    lang: &str,
    vocab: &Vocab,
    audio: &[f32],
) -> Result<String, String> {
    let mut t = Transcription::new(models, lang, tinyasr::DEFAULT_BEAM)?;
    let phrases: Vec<&str> = vocab.phrases.iter().map(String::as_str).collect();
    t.set_context_phrases(&phrases, VOCAB_SCORE);
    t.push(audio);
    t.finish();
    let words: Vec<Word> = t.flatten().collect();
    Ok(vocab.apply(&join(&words)))
}

pub fn run(rx: Receiver<Msg>, threads: usize, flags: Arc<Flags>, out: impl Fn(Output)) {
    let models = match load(threads) {
        Ok(m) => m,
        Err(e) => return out(Output::Failed(e)),
    };
    crate::util::log("modelos carregados");
    let mut next = None;
    loop {
        let msg = match next.take() {
            Some(m) => m,
            None => match rx.recv() {
                Ok(m) => m,
                Err(_) => return,
            },
        };
        if let Msg::Begin {
            id,
            lang,
            vocab,
            live,
        } = msg
        {
            match record(&models, &rx, id, &lang, &vocab, live, &flags, &out) {
                Ok(pending) => next = pending,
                Err(e) => out(Output::Failed(e)),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Consome uma gravação. Devolve um `Begin` que tenha chegado no meio, para não perdê-lo.
fn record(
    models: &Models,
    rx: &Receiver<Msg>,
    id: u64,
    lang: &str,
    vocab: &Vocab,
    inserting: bool,
    flags: &Flags,
    out: &impl Fn(Output),
) -> Result<Option<Msg>, String> {
    let mut session = Session::new(models, lang, Default::default())?;
    let phrases: Vec<&str> = vocab.phrases.iter().map(String::as_str).collect();
    session.set_context_phrases(&phrases, VOCAB_SCORE);
    let mut live = Live::default();
    let mut shown = String::new();
    let mut resampler: Option<(u32, Resampler)> = None;
    let mut audio = Vec::new();
    let mut fed = 0;
    loop {
        let Ok(msg) = rx.recv() else { return Ok(None) };
        if flags.cancelled.load(Ordering::SeqCst) >= id {
            return Ok(matches!(msg, Msg::Begin { .. }).then_some(msg));
        }
        match msg {
            Msg::Audio {
                id: of,
                rate,
                samples,
            } if of == id => {
                if resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
                    resampler = Some((rate, Resampler::new(rate)));
                }
                if let Some((_, r)) = resampler.as_mut() {
                    r.push(&samples, &mut audio);
                }
                // Parada pedida numa gravação curta: a passada completa fará o texto.
                if !inserting
                    && flags.stopped.load(Ordering::SeqCst) >= id
                    && audio.len() <= FULL_PASS_LIMIT
                {
                    continue;
                }
                live.apply(session.push(&audio[fed..]));
                fed = audio.len();
                let text = vocab.apply(&live.shown());
                if text != shown {
                    shown.clone_from(&text);
                    out(Output::Partial { id, text });
                }
            }
            Msg::End { id: of } if of == id => break,
            Msg::Begin { .. } => return Ok(Some(msg)),
            _ => {}
        }
    }
    if let Some((_, r)) = resampler.as_mut() {
        r.finish(&mut audio);
    }
    let text = if !inserting && audio.len() <= FULL_PASS_LIMIT {
        transcribe(models, lang, vocab, &audio)?
    } else {
        live.apply(session.push(&audio[fed..]));
        live.apply(session.finish());
        vocab.apply(&live.committed())
    };
    out(Output::Final { id, text });
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, join: bool) -> Word {
        Word {
            text: text.into(),
            start: 0.0,
            end: 0.0,
            join,
        }
    }

    #[test]
    fn join_respects_join_flag() {
        assert_eq!(
            join(&[w("Olá,", false), w("mundo", false), w("!", true)]),
            "Olá, mundo!"
        );
        assert_eq!(join(&[]), "");
    }

    /// Fala gravada em DITADO_TEST_WAV: o texto ao vivo tem de terminar igual ao final.
    #[test]
    fn live_insertion_converges() {
        let Some(wav) = std::env::var_os("DITADO_TEST_WAV") else {
            return;
        };
        let (samples, rate) = crate::audio::parse_wav(&std::fs::read(wav).unwrap()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Msg::Begin {
            id: 1,
            lang: "pt".into(),
            vocab: Vocab::parse(&std::env::var("DITADO_TEST_VOCAB").unwrap_or_default()),
            live: true,
        })
        .unwrap();
        for block in samples.chunks(rate as usize / 10) {
            tx.send(Msg::Audio {
                id: 1,
                rate,
                samples: block.to_vec(),
            })
            .unwrap();
        }
        tx.send(Msg::End { id: 1 }).unwrap();
        drop(tx);
        let typed = std::cell::RefCell::new((String::new(), 0, 0, 0));
        run(rx, 4, Arc::default(), |o| {
            let (text, last) = match o {
                Output::Partial { text, .. } => (text, false),
                Output::Final { text, .. } => (text, true),
                Output::Failed(e) => panic!("{e}"),
            };
            let mut t = typed.borrow_mut();
            let (erase, add) = crate::live::edit(&t.0, &text);
            let mut chars: Vec<char> = t.0.chars().collect();
            chars.truncate(chars.len() - erase);
            let next: String = chars.into_iter().chain(add.chars()).collect();
            assert_eq!(next, text);
            println!("-{erase:3} {text}");
            *t = (next, t.1 + 1, t.2 + erase, t.3 + usize::from(last));
        });
        let t = typed.borrow();
        println!("FIM {:?}; {} atualizações, {} apagados", t.0, t.1, t.2);
        assert!(t.3 == 1 && t.1 > 3 && !t.0.is_empty());
    }

    #[test]
    fn commit_replace_partial() {
        let mut l = Live::default();
        l.apply(vec![Event::Partial {
            open: vec![w("bom", false)],
            tail: vec![w("di", false)],
        }]);
        assert_eq!((l.shown().as_str(), l.committed().as_str()), ("bom di", ""));
        l.apply(vec![Event::Commit(vec![w("Bom", false), w("dia.", false)])]);
        assert_eq!(l.shown(), "Bom dia.");
        l.apply(vec![
            Event::Partial {
                open: vec![],
                tail: vec![w("Tudo", false)],
            },
            Event::Eou { at: 1.0, p: 0.5 },
        ]);
        assert_eq!(l.shown(), "Bom dia. Tudo");
        l.apply(vec![Event::Commit(vec![
            w("Tudo", false),
            w("bem?", false),
        ])]);
        assert_eq!(l.committed(), "Bom dia. Tudo bem?");
        l.apply(vec![Event::Replace(vec![
            w("Bom", false),
            w("dia!", false),
        ])]);
        assert_eq!(l.shown(), "Bom dia!");
    }
}
