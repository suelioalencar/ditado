//! O aplicativo da bandeja: estado do ditado, atalhos, mensagens e menus.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
    VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, FindWindowW, GetMessageTime, GetMessageW, IDYES, KillTimer,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
    MB_YESNO, MSG, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetForegroundWindow, SetTimer,
    TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_COPYDATA, WM_DESTROY,
    WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::audio::{self, Capture, CaptureError};
use crate::cli::Control;
use crate::config::{self, Config, LANGUAGES, Mode};
use crate::engine::{self, Flags, Msg, Output};
use crate::foreground::{self, Kind};
use crate::hotkey::{self, Chord, Hybrid};
use crate::inject::{self, Outcome};
use crate::live::Live;
use crate::openlogi::{self, Target};
use crate::overlay::{Overlay, View};
use crate::tray::{self, Node, Tray, WM_TRAY};
use crate::util::{log, wide};
use crate::vocab::Vocab;
use crate::{autostart, overlay, settings};

const CLASS: PCWSTR = w!("DitadoJanela");
const WM_COMMAND_IN: u32 = WM_APP + 2;
const WM_EVENTS: u32 = WM_APP + 3;
const WM_OVERLAY_CLICK: u32 = WM_APP + 4;
const WM_OVERLAY_DROP: u32 = WM_APP + 5;
/// Marca as mensagens WM_COPYDATA que são nossas.
const COPYDATA_MAGIC: usize = 0x4449_5441;

const HK_KEYBOARD: i32 = 1;
const HK_OPENLOGI: i32 = 2;
const HK_ESC: i32 = 3;

const TIMER_POLL: usize = 1;
const TIMER_FRAME: usize = 2;
const TIMER_LIMIT: usize = 3;
const TIMER_HIDE: usize = 4;
const TIMER_ICON: usize = 5;
const MAX_RECORDING_MS: u32 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Hotkey,
    Tray,
    Command,
}

enum Phase {
    Idle,
    Recording {
        id: u64,
        target: Option<HWND>,
        from_tray: bool,
    },
    Transcribing {
        id: u64,
        target: Option<HWND>,
        from_tray: bool,
    },
}

enum Ev {
    Engine(Output),
    Capture(u64, CaptureError),
}

/// Texto pronto, entregue fora do empréstimo do estado.
struct Delivery {
    target: Option<HWND>,
    restore: bool,
    text: String,
    paste: bool,
}

struct App {
    hwnd: HWND,
    config: Config,
    tray: Tray,
    overlay: Overlay,
    phase: Phase,
    hybrid: Hybrid,
    held: Option<Chord>,
    chords: [Option<Chord>; 2],
    capture: Option<Capture>,
    engine: Sender<Msg>,
    flags: Arc<Flags>,
    level: Arc<AtomicU32>,
    events: Receiver<Ev>,
    events_tx: Sender<Ev>,
    last_text: String,
    next_id: u64,
    /// Última vez que as palavras reconhecidas mudaram (ou o início da gravação).
    last_change: Instant,
    live: Live,
    /// Palavras reconhecidas até agora, sem pontuação nem maiúsculas.
    heard: String,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

fn wake(hwnd: isize) {
    // SAFETY: publicar numa janela que talvez já não exista é inofensivo.
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_EVENTS, WPARAM(0), LPARAM(0));
    }
}

fn is_down(chord: Chord) -> bool {
    // SAFETY: sem pré-condições.
    let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
    let mods = [
        (hotkey::MOD_CTRL, down(VK_CONTROL.0)),
        (hotkey::MOD_ALT, down(VK_MENU.0)),
        (hotkey::MOD_SHIFT, down(VK_SHIFT.0)),
        (hotkey::MOD_WIN, down(VK_LWIN.0) || down(VK_RWIN.0)),
    ];
    down(chord.vk)
        && mods
            .iter()
            .all(|&(bit, held)| chord.mods & bit == 0 || held)
}

fn register(hwnd: HWND, id: i32, chord: Chord) -> bool {
    // SAFETY: janela nossa.
    unsafe {
        RegisterHotKey(
            Some(hwnd),
            id,
            HOT_KEY_MODIFIERS(chord.mods) | MOD_NOREPEAT,
            u32::from(chord.vk),
        )
        .is_ok()
    }
}

impl App {
    fn timer(&self, id: usize, ms: u32) {
        // SAFETY: janela nossa.
        unsafe {
            SetTimer(Some(self.hwnd), id, ms, None);
        }
    }

    fn kill(&self, id: usize) {
        // SAFETY: janela nossa.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }

    /// Aviso do Windows. Sem ícone na bandeja, ele aparece só enquanto dura o aviso.
    fn notify(&mut self, text: &str) {
        if !self.config.mostrar_bandeja {
            self.tray.add();
            self.timer(TIMER_ICON, 10_000);
        }
        self.tray.balloon(text);
    }

    fn unregister_hotkeys(&mut self) {
        for (slot, id) in self.chords.iter_mut().zip([HK_KEYBOARD, HK_OPENLOGI]) {
            *slot = None;
            // SAFETY: janela nossa; desregistrar o que não existe só falha.
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
        }
    }

    fn register_hotkeys(&mut self) {
        let mut failed = Vec::new();
        let wanted = [
            (HK_KEYBOARD, self.config.atalho.clone()),
            (HK_OPENLOGI, self.config.atalho_openlogi.clone()),
        ];
        for (slot, (id, text)) in self.chords.iter_mut().zip(wanted) {
            // SAFETY: janela nossa; desregistrar o que não existe só falha.
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
            *slot = None;
            if text.trim().is_empty() || (id == HK_KEYBOARD && !self.config.atalho_ativo) {
                continue;
            }
            match hotkey::parse(&text) {
                Some(c) if register(self.hwnd, id, c) => *slot = Some(c),
                _ => failed.push(text),
            }
        }
        if !failed.is_empty() {
            self.notify(&format!(
                "Não foi possível registrar o atalho {} (inválido ou em uso por outro programa).",
                failed.join(" e ")
            ));
        }
    }

    fn reload_config(&mut self) {
        let (config, warning) = config::load();
        let rekey = config.atalho != self.config.atalho
            || config.atalho_ativo != self.config.atalho_ativo
            || config.atalho_openlogi != self.config.atalho_openlogi;
        self.config = config;
        if rekey {
            self.register_hotkeys();
        }
        if let Some(w) = warning {
            self.notify(&w);
        }
    }

    fn message(&mut self, text: &str) {
        let target = foreground::last_app();
        self.kill(TIMER_FRAME);
        self.overlay.show(target, View::Message(text.to_string()));
        self.timer(TIMER_HIDE, 2500);
    }

    fn live_mode(&self) -> bool {
        self.config.ao_vivo && self.config.insercao == Mode::Digitar
    }

    fn hide_overlay(&mut self) {
        self.kill(TIMER_FRAME);
        self.kill(TIMER_HIDE);
        self.overlay.hide();
    }

    fn start(&mut self, source: Source) -> bool {
        if !matches!(self.phase, Phase::Idle) {
            return false;
        }
        self.reload_config();
        let now = foreground::current();
        let target = match foreground::kind(now) {
            Kind::App => Some(now),
            Kind::Desktop if source == Source::Hotkey => None,
            _ => foreground::last_app(),
        };
        // Clicou na bandeja ou num atalho da área de trabalho: volta para onde estava escrevendo.
        if source != Source::Hotkey
            && target.is_some_and(|t| t != now)
            && let Some(t) = target
        {
            // SAFETY: janela existente; quem recebeu o clique nos cedeu o direito de trocar o foco.
            unsafe {
                let _ = SetForegroundWindow(t);
            }
        }
        self.last_change = Instant::now();
        self.heard.clear();
        self.live.reset();
        self.next_id += 1;
        let id = self.next_id;
        let _ = self.engine.send(Msg::Begin {
            id,
            lang: self.config.idioma.clone(),
            vocab: Vocab::parse(&self.config.vocabulario),
            live: self.live_mode(),
        });
        let (events, hwnd) = (self.events_tx.clone(), self.hwnd.0 as isize);
        self.level.store(0, Ordering::Relaxed);
        self.capture = Some(Capture::start(
            id,
            self.config.microfone.clone(),
            self.engine.clone(),
            self.level.clone(),
            move |e| {
                let _ = events.send(Ev::Capture(id, e));
                wake(hwnd);
            },
        ));
        self.phase = Phase::Recording {
            id,
            target,
            from_tray: source != Source::Hotkey,
        };
        if source != Source::Hotkey {
            self.hybrid.latch();
        }
        if !register(
            self.hwnd,
            HK_ESC,
            Chord {
                mods: 0,
                vk: VK_ESCAPE.0,
            },
        ) {
            log("Esc indisponível");
        }
        self.tray.set_recording(true);
        self.kill(TIMER_HIDE);
        self.overlay.compact = self.live_mode();
        self.overlay.place = self.config.posicao;
        self.overlay.show(target, View::Listening(String::new()));
        self.timer(TIMER_FRAME, 33);
        self.timer(TIMER_LIMIT, MAX_RECORDING_MS);
        log(&format!(
            "gravando {id} ({source:?}), destino {:?}",
            target.map(|t| t.0)
        ));
        true
    }

    /// Fecha o microfone e tudo o que só existe durante a gravação.
    fn end_recording(&mut self) {
        if let Some(c) = self.capture.take() {
            c.stop();
        }
        // SAFETY: janela nossa.
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HK_ESC);
        }
        self.kill(TIMER_POLL);
        self.kill(TIMER_LIMIT);
        self.hybrid.reset();
        self.held = None;
        self.tray.set_recording(false);
    }

    fn stop(&mut self, source: Source) {
        let Phase::Recording {
            id,
            target,
            from_tray,
        } = self.phase
        else {
            return;
        };
        self.flags.stopped.store(id, Ordering::SeqCst);
        self.end_recording();
        self.phase = Phase::Transcribing {
            id,
            target,
            from_tray: from_tray || source != Source::Hotkey,
        };
        self.overlay.view = View::Transcribing;
        log(&format!("parado {id} ({source:?})"));
    }

    fn cancel(&mut self) {
        let id = match self.phase {
            Phase::Idle => return,
            Phase::Recording { id, .. } | Phase::Transcribing { id, .. } => id,
        };
        self.flags.cancelled.store(id, Ordering::SeqCst);
        self.end_recording();
        // acorda a thread de reconhecimento para ela notar o cancelamento
        let _ = self.engine.send(Msg::End { id });
        self.phase = Phase::Idle;
        // cancelar também retira o que já tinha sido escrito
        self.live.update("");
        self.hide_overlay();
        log(&format!("cancelado {id}"));
    }

    fn toggle(&mut self, source: Source) {
        match self.phase {
            Phase::Idle => {
                self.start(source);
            }
            Phase::Recording { .. } => self.stop(source),
            Phase::Transcribing { .. } => {}
        }
    }

    fn on_hotkey(&mut self, id: i32) {
        if id == HK_ESC {
            if matches!(self.phase, Phase::Recording { .. }) {
                self.cancel();
            }
            return;
        }
        let index = usize::from(id == HK_OPENLOGI);
        let Some(chord) = self.chords.get(index).copied().flatten() else {
            return;
        };
        if matches!(self.phase, Phase::Transcribing { .. }) {
            return;
        }
        // SAFETY: instante da mensagem WM_HOTKEY em tratamento.
        let at = unsafe { GetMessageTime() } as u32;
        match self.hybrid.press(at) {
            hotkey::Action::Start => {
                // lido antes de abrir o microfone: um pulso já terminou a esta altura
                let down = is_down(chord);
                if !self.start(Source::Hotkey) {
                    self.hybrid.reset();
                } else if down {
                    self.held = Some(chord);
                    self.timer(TIMER_POLL, 15);
                } else {
                    self.hybrid.release(at, false);
                }
            }
            hotkey::Action::Stop => self.stop(Source::Hotkey),
            hotkey::Action::None => {}
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_POLL => {
                if self.held.is_some_and(is_down) {
                    return;
                }
                self.kill(TIMER_POLL);
                self.held = None;
                // SAFETY: mesmo relógio de GetMessageTime.
                let now = unsafe { GetTickCount() };
                if self.hybrid.release(now, true) == hotkey::Action::Stop {
                    self.stop(Source::Hotkey);
                }
            }
            TIMER_FRAME if self.overlay.visible => {
                self.overlay
                    .tick(f32::from_bits(self.level.load(Ordering::Relaxed)));
                let ours: Vec<u16> = self.chords.iter().flatten().map(|c| c.vk).collect();
                if !overlay::dragging() {
                    self.live.watch(&ours);
                }
                // Segurando a tecla quem decide é o usuário; travado, o silêncio encerra.
                if matches!(self.phase, Phase::Recording { .. })
                    && self.hybrid.state == hotkey::State::Latched
                {
                    match hotkey::on_silence(
                        self.last_change.elapsed(),
                        !self.heard.is_empty(),
                        Duration::from_secs_f32(self.config.silencio_segundos.clamp(0.0, 60.0)),
                    ) {
                        hotkey::Silence::Wait => {}
                        hotkey::Silence::Finish => self.stop(Source::Command),
                        hotkey::Silence::GiveUp => {
                            self.cancel();
                            self.message("Nada reconhecido");
                        }
                    }
                }
            }
            TIMER_LIMIT => {
                self.stop(Source::Command);
                self.notify("Limite de 10 minutos atingido; transcrevendo o que foi gravado.");
            }
            TIMER_HIDE => self.hide_overlay(),
            TIMER_ICON => {
                self.kill(id);
                if !self.config.mostrar_bandeja {
                    self.tray.remove();
                }
            }
            _ => self.kill(id),
        }
    }

    fn on_events(&mut self) -> Option<Delivery> {
        let mut partial = None;
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                Ev::Engine(Output::Partial { id, text }) => {
                    if matches!(self.phase, Phase::Recording { id: now, .. } if now == id) {
                        let words = hotkey::spoken(&text);
                        if words != self.heard {
                            self.heard = words;
                            self.last_change = Instant::now();
                        }
                        partial = Some(inject::sanitize(text.trim()));
                        self.overlay.view = View::Listening(text);
                    }
                }
                Ev::Engine(Output::Final { id, text }) => {
                    let Phase::Transcribing {
                        id: now,
                        target,
                        from_tray,
                    } = self.phase
                    else {
                        continue;
                    };
                    if now != id {
                        continue;
                    }
                    self.phase = Phase::Idle;
                    let mut text = inject::sanitize(text.trim());
                    log(&format!(
                        "resultado {id}: {} caracteres",
                        text.chars().count()
                    ));
                    if text.trim().is_empty() {
                        self.live.update("");
                        self.message("Nada reconhecido");
                        continue;
                    }
                    self.last_text.clone_from(&text);
                    if self.config.espaco_final {
                        text.push(' ');
                    }
                    if self.live.started() {
                        // parou pela bandeja: o foco ficou na barra de tarefas
                        if from_tray
                            && foreground::kind(foreground::current()) != Kind::App
                            && let Some(w) = self.live.window()
                        {
                            // SAFETY: janela possivelmente fechada; a chamada só falha.
                            unsafe {
                                let _ = SetForegroundWindow(w);
                            }
                            std::thread::sleep(Duration::from_millis(150));
                        }
                        // parou por Ctrl+Alt+Espaço: espera soltar as teclas
                        inject::wait_modifiers(Duration::from_secs(2));
                        let done = self.live.update(&text);
                        inject::set_clipboard(self.hwnd, Some(text.trim_end()), false);
                        if done {
                            self.hide_overlay();
                        } else {
                            self.message("Texto completo copiado, use Ctrl+V");
                        }
                        continue;
                    }
                    let paste = self.config.insercao == Mode::Colar;
                    return Some(Delivery {
                        target,
                        restore: from_tray,
                        text,
                        paste,
                    });
                }
                Ev::Engine(Output::Failed(e)) => {
                    self.cancel();
                    self.notify(&format!("Falha no reconhecimento: {e}"));
                }
                Ev::Capture(id, error) => {
                    if !matches!(self.phase, Phase::Recording { id: now, .. } if now == id) {
                        continue;
                    }
                    match error {
                        CaptureError::Open(e) => {
                            self.cancel();
                            self.notify(&format!(
                                "Não foi possível usar o microfone: {e}. Verifique a conexão e a privacidade do microfone no Windows."
                            ));
                        }
                        CaptureError::Lost(e) => {
                            self.stop(Source::Command);
                            self.notify(&format!("O microfone foi desconectado: {e}"));
                        }
                    }
                }
            }
        }
        // Só o parcial mais novo interessa.
        if let Some(text) = partial
            && matches!(self.phase, Phase::Recording { .. })
            && self.live_mode()
        {
            self.live.update(&text);
        }
        None
    }

    fn after_delivery(&mut self, outcome: Outcome) {
        log(&format!("entrega: {outcome:?}"));
        // um novo ditado pode já ter começado
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        match outcome {
            Outcome::Inserted => self.message("Texto inserido e copiado"),
            Outcome::Copied => self.message("Texto copiado, use Ctrl+V"),
            Outcome::Failed => {
                self.hide_overlay();
                self.notify(
                    "Não foi possível inserir nem copiar o texto. Use \"Copiar último texto\".",
                );
            }
        }
    }
}

fn deliver_pending() {
    let Some(Some((d, owner))) = with(|a| a.on_events().map(|d| (d, a.hwnd))) else {
        return;
    };
    if d.restore
        && let Some(t) = d.target
        && foreground::kind(foreground::current()) != Kind::App
    {
        // SAFETY: janela possivelmente fechada; a chamada só falha.
        unsafe {
            let _ = SetForegroundWindow(t);
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    // O texto vai para onde o cursor está agora, não para onde estava no começo.
    let now = foreground::current();
    let target = if foreground::kind(now) == Kind::App {
        Some(now)
    } else {
        d.target
    };
    // Colar na nossa própria janela não dá: ela só leria a área de transferência depois.
    let paste = d.paste && !target.is_some_and(foreground::ours);
    let outcome = inject::deliver(owner, target, &d.text, paste);
    if outcome == Outcome::Inserted {
        // sempre dá para colar de novo com Ctrl+V
        inject::set_clipboard(owner, Some(d.text.trim_end()), false);
    }
    with(|a| a.after_delivery(outcome));
    // podem ter chegado eventos enquanto entregávamos
    wake(owner.0 as isize);
}

#[derive(Debug, Clone)]
enum Choice {
    Toggle,
    Language(&'static str),
    Mic(String),
    Insertion(Mode),
    Live,
    CopyLast,
    ResetPlace,
    Link(String, Target),
    Unlink,
    Autostart,
    Settings,
    Exit,
}

fn item(text: impl Into<String>, checked: bool, value: Choice) -> Node<Choice> {
    Node::Item {
        text: text.into(),
        checked,
        value,
    }
}

fn openlogi_menu(config: &Config) -> Vec<Node<Choice>> {
    let shortcut = &config.atalho_openlogi;
    let devices = openlogi::read(&openlogi::path())
        .and_then(|s| openlogi::parse(&s))
        .map(|doc| openlogi::devices(&doc, shortcut));
    let mut menu = Vec::new();
    match devices {
        Err(_) if !openlogi::path().exists() => {
            menu.push(Node::Info("OpenLogi não encontrado".into()))
        }
        Err(e) => menu.push(Node::Info(e)),
        Ok(devices) if devices.is_empty() => {
            menu.push(Node::Info("Nenhum mouse na configuração".into()))
        }
        Ok(devices) => {
            for d in devices {
                let entries = |list: &[openlogi::Entry], names: &[(&str, &str)]| {
                    list.iter()
                        .map(|e| {
                            let name = names
                                .iter()
                                .find(|n| n.0 == e.target.id())
                                .map_or("", |n| n.1);
                            item(
                                format!("{name}\t{}", e.current),
                                e.ours,
                                Choice::Link(d.key.clone(), e.target),
                            )
                        })
                        .collect()
                };
                let slot_names: Vec<(&str, &str)> =
                    openlogi::SLOTS.iter().map(|s| (s.0, s.1)).collect();
                let mut sub = vec![
                    Node::Sub("Anel de ações".into(), entries(&d.slots, &slot_names)),
                    Node::Sub(
                        "Segurar para falar".into(),
                        entries(&d.buttons, &openlogi::BUTTONS),
                    ),
                ];
                if !d.warnings.is_empty() {
                    sub.push(Node::Separator);
                    sub.extend(d.warnings.into_iter().map(Node::Info));
                }
                menu.push(Node::Sub(d.name, sub));
            }
        }
    }
    menu.push(Node::Separator);
    menu.push(item("Remover do OpenLogi", false, Choice::Unlink));
    menu
}

fn show_menu() {
    let Some((hwnd, config, recording, busy, last)) = with(|a| {
        a.reload_config();
        (
            a.hwnd,
            a.config.clone(),
            matches!(a.phase, Phase::Recording { .. }),
            matches!(a.phase, Phase::Transcribing { .. }),
            !a.last_text.is_empty(),
        )
    }) else {
        return;
    };
    let toggle = if recording {
        "Parar ditado"
    } else {
        "Iniciar ditado"
    };
    let mut mics = vec![item(
        "Padrão do Windows",
        config.microfone.is_empty(),
        Choice::Mic(String::new()),
    )];
    mics.extend(audio::input_names().into_iter().map(|n| {
        let checked = n == config.microfone;
        item(n.clone(), checked, Choice::Mic(n))
    }));
    let languages = LANGUAGES
        .iter()
        .map(|&(code, name)| item(name, config.idioma == code, Choice::Language(code)))
        .collect();
    let nodes = vec![
        if busy {
            Node::Info("Transcrevendo…".into())
        } else {
            item(toggle, false, Choice::Toggle)
        },
        Node::Separator,
        Node::Sub("Idioma".into(), languages),
        Node::Sub("Microfone".into(), mics),
        Node::Sub(
            "Modo de inserção".into(),
            vec![
                item(
                    "Digitar",
                    config.insercao == Mode::Digitar,
                    Choice::Insertion(Mode::Digitar),
                ),
                item(
                    "Colar",
                    config.insercao == Mode::Colar,
                    Choice::Insertion(Mode::Colar),
                ),
                Node::Separator,
                item("Escrever enquanto falo", config.ao_vivo, Choice::Live),
            ],
        ),
        if last {
            item("Copiar último texto", false, Choice::CopyLast)
        } else {
            Node::Info("Copiar último texto".into())
        },
        Node::Sub("OpenLogi".into(), openlogi_menu(&config)),
        Node::Separator,
        item(
            "Iniciar com o Windows",
            autostart::enabled(),
            Choice::Autostart,
        ),
        item(
            "Barra na posição padrão",
            config.posicao.is_none(),
            Choice::ResetPlace,
        ),
        item("Configurações…", false, Choice::Settings),
        Node::Separator,
        item("Sair", false, Choice::Exit),
    ];
    if let Some(choice) = tray::popup(hwnd, nodes) {
        choose(choice);
    }
}

pub fn save(change: impl FnOnce(&mut Config)) {
    let result = config::update(change);
    with(|a| match result {
        Ok(c) => a.config = c,
        Err(e) => a.notify(&format!("Não foi possível salvar a configuração: {e}")),
    });
    settings::refresh(&self::config());
}

pub fn config() -> Config {
    with(|a| a.config.clone()).unwrap_or_default()
}

/// Solta os atalhos enquanto o usuário escolhe um novo.
pub fn suspend_hotkeys() {
    with(App::unregister_hotkeys);
}

pub fn resume_hotkeys() {
    with(App::register_hotkeys);
}

/// Troca o atalho de teclado; se outro programa já o usa, mantém o anterior.
pub fn set_hotkey(text: &str) -> Result<(), String> {
    let free = with(|a| {
        a.unregister_hotkeys();
        let chord =
            hotkey::parse(text).filter(|c| Some(*c) != hotkey::parse(&a.config.atalho_openlogi));
        let ok = chord.is_some_and(|c| register(a.hwnd, HK_KEYBOARD, c));
        a.unregister_hotkeys();
        ok
    })
    .unwrap_or(false);
    if free {
        save(|c| {
            c.atalho = text.into();
            c.atalho_ativo = true;
        });
    }
    resume_hotkeys();
    if free {
        Ok(())
    } else {
        Err(format!(
            "{text} já está em uso por outro programa. Escolha outro."
        ))
    }
}

pub fn set_tray(on: bool) {
    save(|c| c.mostrar_bandeja = on);
    with(|a| if on { a.tray.add() } else { a.tray.remove() });
}

/// Algum botão ou espaço do anel aciona o Ditado?
pub fn openlogi_linked() -> bool {
    let shortcut = config().atalho_openlogi;
    openlogi::read(&openlogi::path())
        .and_then(|s| openlogi::parse(&s))
        .is_ok_and(|doc| {
            openlogi::devices(&doc, &shortcut)
                .iter()
                .any(|d| d.slots.iter().chain(&d.buttons).any(|e| e.ours))
        })
}

pub fn openlogi_unlink() {
    choose(Choice::Unlink);
}

pub fn openlogi_popup() {
    if let Some(h) = with(|a| a.hwnd)
        && let Some(choice) = tray::popup(h, openlogi_menu(&config()))
    {
        choose(choice);
    }
}

pub fn exit() {
    choose(Choice::Exit);
}

fn open_settings() {
    // SAFETY: módulo do próprio executável.
    let instance =
        unsafe { GetModuleHandleW(None) }.map_or(HINSTANCE::default(), |m| HINSTANCE(m.0));
    with(App::reload_config);
    settings::show(
        instance,
        &config(),
        audio::input_names(),
        openlogi::path().exists(),
    );
}

fn choose(choice: Choice) {
    match choice {
        Choice::Toggle => {
            with(|a| a.toggle(Source::Tray));
        }
        Choice::Language(code) => save(|c| c.idioma = code.into()),
        Choice::Mic(name) => save(|c| c.microfone = name),
        Choice::Insertion(mode) => save(|c| c.insercao = mode),
        Choice::Live => save(|c| c.ao_vivo = !c.ao_vivo),
        Choice::ResetPlace => {
            save(|c| c.posicao = None);
            with(|a| a.overlay.place = None);
        }
        Choice::CopyLast => {
            with(|a| {
                if !inject::set_clipboard(a.hwnd, Some(&a.last_text), false) {
                    a.notify("A área de transferência está ocupada.");
                }
            });
        }
        Choice::Link(device, target) => {
            std::thread::spawn(move || confirm_link(&device, target));
        }
        Choice::Unlink => {
            std::thread::spawn(|| {
                let question = "Restaurar no OpenLogi o que havia antes dos vínculos do Ditado?";
                if ask(question) {
                    report(openlogi::do_unlink(None));
                }
            });
        }
        Choice::Autostart => {
            if let Err(e) = autostart::set(!autostart::enabled()) {
                with(|a| a.notify(&format!("Não foi possível alterar a inicialização: {e}")));
            }
        }
        Choice::Settings => open_settings(),
        Choice::Exit => {
            if let Some(h) = with(|a| a.hwnd) {
                // SAFETY: janela nossa; WM_DESTROY não precisa do estado emprestado aqui.
                unsafe {
                    let _ = DestroyWindow(h);
                }
            }
        }
    }
}

fn message_box(
    text: &str,
    flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE,
) -> i32 {
    let text = wide(text);
    // SAFETY: textos terminados em zero.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("Ditado"),
            flags | MB_TOPMOST | MB_SETFOREGROUND,
        )
        .0
    }
}

fn ask(question: &str) -> bool {
    message_box(question, MB_YESNO | MB_ICONQUESTION) == IDYES.0
}

fn report(result: Result<String, String>) {
    match result {
        Ok(m) => message_box(&m, MB_OK | MB_ICONINFORMATION),
        Err(e) => message_box(&e, MB_OK | MB_ICONWARNING),
    };
}

/// Pergunta nomeando o que será substituído e então vincula.
fn confirm_link(device: &str, target: Target) {
    let preview = (|| {
        let (config, _) = config::load();
        let mut doc = openlogi::parse(&openlogi::read(&openlogi::path())?)?;
        openlogi::link(&mut doc, device, target, &config.atalho_openlogi)
    })();
    match preview {
        Err(e) => report(Err(e)),
        Ok(None) => report(Ok(format!(
            "Já está vinculado: {} aciona o Ditado.",
            target.describe()
        ))),
        Ok(Some(change)) => {
            let question = format!(
                "Fazer {} acionar o Ditado?\n\nSerá substituído: {}.\n\nUm backup do config.toml do OpenLogi é criado e \"Remover do OpenLogi\" desfaz.",
                target.describe(),
                change.replaced
            );
            if ask(&question) {
                report(openlogi::do_link(device, target));
            }
        }
    }
}

fn command(control: Control) {
    match control {
        Control::Sair => choose(Choice::Exit),
        Control::Abrir => open_settings(),
        _ => {
            with(|a| match control {
                Control::Alternar => a.toggle(Source::Command),
                Control::Iniciar => {
                    a.start(Source::Command);
                }
                Control::Parar => a.stop(Source::Command),
                Control::Cancelar => a.cancel(),
                Control::Sair | Control::Abrir => {}
            });
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: nome constante.
    let taskbar =
        *TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    match msg {
        WM_HOTKEY => {
            with(|a| a.on_hotkey(wparam.0 as i32));
        }
        WM_TIMER => {
            with(|a| a.on_timer(wparam.0));
        }
        WM_EVENTS => deliver_pending(),
        WM_OVERLAY_DROP => {
            if let Some(Some(at)) = with(|a| a.overlay.dropped()) {
                save(|c| c.posicao = Some(at));
            }
        }
        WM_OVERLAY_CLICK => {
            with(|a| a.stop(Source::Command));
        }
        WM_TRAY => match lparam.0 as u32 {
            WM_LBUTTONUP => {
                with(|a| a.toggle(Source::Tray));
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(),
            _ => {}
        },
        WM_COPYDATA => {
            // SAFETY: em WM_COPYDATA o lparam aponta uma COPYDATASTRUCT válida durante a chamada.
            let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            if data.dwData & !0xFF == COPYDATA_MAGIC << 8 {
                // responde já; o trabalho roda pela fila
                // SAFETY: janela nossa.
                unsafe {
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_COMMAND_IN,
                        WPARAM(data.dwData & 0xFF),
                        LPARAM(0),
                    );
                }
                return LRESULT(1);
            }
        }
        WM_COMMAND_IN => {
            if let Some(c) = Control::from_code(wparam.0) {
                command(c);
            }
        }
        WM_CLOSE => {
            // SAFETY: janela nossa.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        WM_DESTROY | WM_ENDSESSION => {
            with(|a| {
                a.cancel();
                a.tray.remove();
            });
            // SAFETY: encerra o laço.
            unsafe { PostQuitMessage(0) };
        }
        m if m == taskbar => {
            with(|a| {
                if a.config.mostrar_bandeja {
                    a.tray.add();
                }
            });
        }
        // SAFETY: repasse padrão.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

fn find() -> Option<HWND> {
    // SAFETY: nome de classe constante.
    unsafe { FindWindowW(CLASS, None) }.ok()
}

fn post_command(hwnd: HWND, control: Control) -> bool {
    let data = COPYDATASTRUCT {
        dwData: (COPYDATA_MAGIC << 8) | control as usize,
        cbData: 0,
        lpData: std::ptr::null_mut(),
    };
    // SAFETY: cede à instância em execução o direito de trazer janelas para a frente.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let mut reply = 0usize;
    // SAFETY: a estrutura vive durante o envio síncrono.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&raw const data as isize),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut reply),
        )
    };
    sent.0 != 0 && reply == 1
}

/// Envia à instância em execução; se não houver, abre uma e envia.
pub fn send(control: Control) -> Result<(), String> {
    let mut window = find();
    if window.is_none() {
        if control == Control::Sair {
            return Ok(());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        std::process::Command::new(exe)
            .arg(crate::cli::BACKGROUND)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("não foi possível iniciar o Ditado: {e}"))?;
        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            window = find();
            if window.is_some() {
                break;
            }
        }
    }
    match window {
        Some(h) if post_command(h, control) => Ok(()),
        _ => Err("o Ditado em execução não respondeu".into()),
    }
}

/// Laço principal. Volta quando o usuário sai.
pub fn run(open: bool) -> windows::core::Result<()> {
    // SAFETY: mutex nomeado; o handle fica aberto até o processo terminar.
    unsafe {
        let _mutex = CreateMutexW(None, false, w!(r"Local\DitadoInstancia"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            log("já em execução");
            if open {
                let _ = send(Control::Abrir);
            }
            return Ok(());
        }
    }
    let (config, warning) = config::load();
    // SAFETY: módulo do próprio executável; classe e janela com dados constantes.
    let (instance, hwnd) = unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            w!("Ditado"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        (instance, hwnd)
    };
    foreground::track();

    let (engine_tx, engine_rx) = channel();
    let (events_tx, events) = channel();
    let flags = Arc::new(Flags::default());
    {
        let (events, flags, hwnd, threads) = (
            events_tx.clone(),
            flags.clone(),
            hwnd.0 as isize,
            config.threads,
        );
        std::thread::spawn(move || {
            engine::run(engine_rx, threads, flags, move |out| {
                let _ = events.send(Ev::Engine(out));
                wake(hwnd);
            });
        });
    }
    let mut app = App {
        hwnd,
        tray: Tray::new(instance, hwnd),
        overlay: overlay::Overlay::new(instance, hwnd, WM_OVERLAY_CLICK, WM_OVERLAY_DROP)?,
        config,
        phase: Phase::Idle,
        hybrid: Hybrid::default(),
        held: None,
        chords: [None; 2],
        capture: None,
        engine: engine_tx,
        flags,
        level: Arc::default(),
        events,
        events_tx,
        last_text: String::new(),
        next_id: 0,
        last_change: Instant::now(),
        heard: String::new(),
        live: Live::default(),
    };
    if app.config.mostrar_bandeja {
        app.tray.add();
    }
    app.register_hotkeys();
    if let Some(w) = warning {
        app.notify(&w);
    }
    APP.with(|a| *a.borrow_mut() = Some(app));
    log("pronto");
    autostart::update();
    if open {
        open_settings();
    }

    let mut msg = MSG::default();
    // SAFETY: laço de mensagens padrão.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if settings::filter(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
