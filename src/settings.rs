//! A janela de configurações: controles nativos do Windows, sem diálogo modal.

use std::cell::{Cell, RefCell};
use std::sync::Once;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DeleteObject,
    GetStockObject, HDC, HFONT, OUT_TT_PRECIS, SetBkColor, SetTextColor, WHITE_BRUSH,
};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    ACTCTXW, ActivateActCtx, CreateActCtxW,
};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::app;
use crate::config::{Config, LANGUAGES};
use crate::hotkey::{self, Chord};
use crate::util::wide;

pub const CLASS_NAME: &str = "DitadoConfiguracoes";
const CLASS: PCWSTR = w!("DitadoConfiguracoes");
const WIDTH: i32 = 440;
const HEIGHT: i32 = 648;

const CHORD: u16 = 10;
const LANGUAGE: u16 = 11;
const MIC: u16 = 12;
const TRAY: u16 = 13;
const AUTOSTART: u16 = 14;
const LIVE: u16 = 15;
const TRY: u16 = 16;
const DESKTOP: u16 = 17;
const OPENLOGI: u16 = 18;
const QUIT: u16 = 19;
const STATUS: u16 = 20;
const CHORD_ON: u16 = 21;
const OPENLOGI_ON: u16 = 22;
const VOCAB: u16 = 23;
const HINT: u16 = 30;

#[derive(Clone, Copy, PartialEq)]
enum Face {
    Body,
    Strong,
    Title,
}

struct Control {
    hwnd: HWND,
    at: [i32; 4],
    face: Face,
}

struct Window {
    hwnd: HWND,
    controls: Vec<Control>,
    fonts: Vec<HFONT>,
    mics: Vec<String>,
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
}

fn hwnd() -> Option<HWND> {
    WINDOW.with_borrow(|w| w.as_ref().map(|w| w.hwnd))
}

fn child(id: u16) -> Option<HWND> {
    // SAFETY: janela nossa.
    unsafe { GetDlgItem(hwnd(), i32::from(id)) }.ok()
}

fn send(id: u16, msg: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: mensagens a controles nossos; os ponteiros vivem durante a chamada síncrona.
    child(id).map_or(0, |h| unsafe {
        SendMessageW(h, msg, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0
    })
}

fn set_text(id: u16, text: &str) {
    if let Some(h) = child(id) {
        let text = wide(text);
        // SAFETY: texto terminado em zero.
        unsafe {
            let _ = SetWindowTextW(h, PCWSTR(text.as_ptr()));
        }
    }
}

pub fn status(text: &str) {
    set_text(STATUS, text);
}

/// Liga o visual atual dos controles (comctl32 6) usando o manifesto que vem na shell32.
fn themed() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let source = crate::util::wide(&format!(r"{root}\System32\shell32.dll"));
        let context = ACTCTXW {
            cbSize: size_of::<ACTCTXW>() as u32,
            // RESOURCE_NAME_VALID. O manifesto do MinGW já é o padrão do processo, então este
            // é ativado só na thread das janelas.
            dwFlags: 0x08,
            lpSource: PCWSTR(source.as_ptr()),
            lpResourceName: PCWSTR(124 as *const u16),
            ..Default::default()
        };
        // SAFETY: estrutura preenchida; se falhar, ficam os controles clássicos.
        unsafe {
            if let Ok(context) = CreateActCtxW(&context) {
                let mut cookie = 0;
                let _ = ActivateActCtx(Some(context), &mut cookie);
            }
            let _ = LoadLibraryW(w!("comctl32.dll"));
        }
    });
}

fn build(hwnd: HWND, instance: HINSTANCE, openlogi: bool) -> Vec<Control> {
    let mut list = Vec::new();
    let mut add = |class: PCWSTR, text: &str, style: i32, id: u16, at: [i32; 4], face: Face| {
        let text = wide(text);
        let edge = if id == TRY || id == VOCAB {
            WS_EX_CLIENTEDGE
        } else {
            WINDOW_EX_STYLE(0)
        };
        // SAFETY: classe do sistema e janela pai nossa.
        let made = unsafe {
            CreateWindowExW(
                edge,
                class,
                PCWSTR(text.as_ptr()),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style as u32),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(id as usize as *mut _)),
                Some(instance),
                None,
            )
        };
        if let Ok(hwnd) = made {
            list.push(Control { hwnd, at, face });
        }
    };
    let tab = WS_TABSTOP.0 as i32;
    let (label, button) = (w!("STATIC"), w!("BUTTON"));
    let check = tab | BS_AUTOCHECKBOX;
    let combo = tab | CBS_DROPDOWNLIST | WS_VSCROLL.0 as i32;
    use Face::{Body, Strong, Title};

    add(label, "Ditado", 0, 1, [20, 16, 400, 34], Title);
    add(
        label,
        "Fale e o texto aparece onde está o cursor.",
        0,
        HINT,
        [20, 52, 400, 20],
        Body,
    );

    add(
        label,
        "Como você quer ditar",
        0,
        2,
        [20, 88, 400, 20],
        Strong,
    );
    add(
        button,
        "Atalho de teclado",
        check,
        CHORD_ON,
        [20, 113, 160, 24],
        Body,
    );
    add(button, "", tab, CHORD, [190, 110, 230, 30], Body);
    add(
        button,
        "Ícone na bandeja do sistema, perto do relógio",
        check,
        TRAY,
        [20, 147, 400, 24],
        Body,
    );
    let name = if openlogi {
        "OpenLogi (mouse Logitech)"
    } else {
        "OpenLogi (não encontrado neste PC)"
    };
    let off = if openlogi { 0 } else { WS_DISABLED.0 as i32 };
    add(
        button,
        name,
        check | off,
        OPENLOGI_ON,
        [20, 181, 280, 24],
        Body,
    );
    add(
        button,
        "Escolher…",
        tab | off,
        OPENLOGI,
        [310, 178, 110, 30],
        Body,
    );
    add(
        label,
        "Toque para começar e parar, ou segure enquanto fala.",
        0,
        HINT,
        [20, 214, 400, 20],
        Body,
    );

    add(label, "Idioma", 0, 3, [20, 250, 130, 20], Strong);
    add(
        w!("COMBOBOX"),
        "",
        combo,
        LANGUAGE,
        [20, 271, 130, 240],
        Body,
    );
    add(label, "Microfone", 0, 4, [162, 250, 258, 20], Strong);
    add(w!("COMBOBOX"), "", combo, MIC, [162, 271, 258, 240], Body);

    add(
        button,
        "Iniciar com o Windows",
        check,
        AUTOSTART,
        [20, 312, 400, 24],
        Body,
    );
    add(
        button,
        "Escrever enquanto falo",
        check,
        LIVE,
        [20, 338, 400, 24],
        Body,
    );

    add(
        label,
        "Palavras que você mais usa",
        0,
        6,
        [20, 376, 194, 20],
        Strong,
    );
    add(label, "Experimente", 0, 5, [226, 376, 194, 20], Strong);
    let edit = tab | ES_MULTILINE | ES_AUTOVSCROLL | WS_VSCROLL.0 as i32;
    add(w!("EDIT"), "", edit, VOCAB, [20, 398, 194, 66], Body);
    add(w!("EDIT"), "", edit, TRY, [226, 398, 194, 66], Body);
    let help = "Separe por vírgula. Para corrigir uma palavra: errado = certo";
    add(label, help, 0, HINT, [20, 469, 194, 40], Body);
    add(
        label,
        "Clique no campo, use o atalho e fale.",
        0,
        HINT,
        [226, 469, 194, 40],
        Body,
    );

    add(
        button,
        "Criar atalho na área de trabalho",
        tab,
        DESKTOP,
        [20, 518, 400, 32],
        Body,
    );
    add(label, "", 0, STATUS, [20, 558, 400, 38], Body);
    add(
        button,
        "Encerrar o Ditado",
        tab,
        QUIT,
        [20, 602, 150, 30],
        Body,
    );
    let close = tab | BS_DEFPUSHBUTTON;
    add(
        button,
        "Fechar",
        close,
        IDCANCEL.0 as u16,
        [320, 602, 100, 30],
        Body,
    );
    list
}

fn layout(w: &mut Window, dpi: u32) {
    let px = |v: i32| (v * dpi as i32 + 48) / 96;
    let font = |size: i32, weight: i32| {
        // SAFETY: nome de fonte constante.
        unsafe {
            CreateFontW(
                -px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            )
        }
    };
    let fonts = vec![font(14, 400), font(14, 600), font(26, 600)];
    for c in &w.controls {
        let f = fonts[match c.face {
            Face::Body => 0,
            Face::Strong => 1,
            Face::Title => 2,
        }];
        let [x, y, cx, cy] = c.at.map(px);
        // SAFETY: controles nossos.
        unsafe {
            SendMessageW(
                c.hwnd,
                WM_SETFONT,
                Some(WPARAM(f.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = SetWindowPos(c.hwnd, None, x, y, cx, cy, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    for old in std::mem::replace(&mut w.fonts, fonts) {
        // SAFETY: nenhuma janela usa mais a fonte antiga.
        unsafe {
            let _ = DeleteObject(old.into());
        }
    }
}

/// Mostra "Ctrl + Alt + Espaço".
fn chord_label(text: &str) -> String {
    if text.trim().is_empty() {
        return "Clique para definir".into();
    }
    text.replace("Space", "Espaço").replace('+', " + ")
}

/// Põe nos controles o que está valendo.
pub fn refresh(config: &Config) {
    if hwnd().is_none() {
        return;
    }
    if !CAPTURING.get() {
        set_text(CHORD, &chord_label(&config.atalho));
    }
    let language = LANGUAGES
        .iter()
        .position(|l| l.0 == config.idioma)
        .unwrap_or(0);
    send(LANGUAGE, CB_SETCURSEL, language, 0);
    let mic = WINDOW.with_borrow(|w| {
        w.as_ref()
            .and_then(|w| w.mics.iter().position(|m| *m == config.microfone))
    });
    // um microfone escolhido e agora desconectado: usa-se o padrão
    send(MIC, CB_SETCURSEL, mic.unwrap_or(0), 0);
    send(CHORD_ON, BM_SETCHECK, usize::from(config.atalho_ativo), 0);
    send(
        OPENLOGI_ON,
        BM_SETCHECK,
        usize::from(app::openlogi_linked()),
        0,
    );
    // não mexe no que está sendo digitado
    // SAFETY: sem pré-condições.
    let typing = child(VOCAB).is_some_and(|h| unsafe { GetFocus() } == h);
    let vocab = config.vocabulario.replace('\n', "\r\n");
    if !typing && vocab_text().is_some_and(|t| t != vocab) {
        set_text(VOCAB, &vocab);
    }
    send(TRAY, BM_SETCHECK, usize::from(config.mostrar_bandeja), 0);
    send(
        AUTOSTART,
        BM_SETCHECK,
        usize::from(crate::autostart::enabled()),
        0,
    );
    send(LIVE, BM_SETCHECK, usize::from(config.ao_vivo), 0);
}

fn create(
    instance: HINSTANCE,
    config: &Config,
    mics: Vec<String>,
    openlogi: bool,
    ex_style: WINDOW_EX_STYLE,
) -> windows::core::Result<HWND> {
    themed();
    static ONCE: Once = Once::new();
    // SAFETY: classe e janela com dados constantes; os controles são filhos dela.
    let hwnd = unsafe {
        let icon =
            LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default();
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        ONCE.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                lpszClassName: CLASS,
                hIcon: icon,
                hCursor: cursor,
                hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(GetStockObject(WHITE_BRUSH).0),
                ..Default::default()
            });
        });
        CreateWindowExW(
            ex_style | WS_EX_CONTROLPARENT,
            CLASS,
            w!("Ditado"),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    let controls = build(hwnd, instance, openlogi);
    let mut names = vec![String::new()];
    names.extend(mics);
    let mut window = Window {
        hwnd,
        controls,
        fonts: Vec::new(),
        mics: names,
    };
    // SAFETY: janela nossa.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    layout(&mut window, dpi);
    let labels: Vec<String> = window
        .mics
        .iter()
        .map(|m| {
            if m.is_empty() {
                "Padrão do Windows".into()
            } else {
                m.clone()
            }
        })
        .collect();
    WINDOW.set(Some(window));
    for (_, name) in LANGUAGES {
        send(LANGUAGE, CB_ADDSTRING, 0, wide(name).as_ptr() as isize);
    }
    for name in labels {
        send(MIC, CB_ADDSTRING, 0, wide(&name).as_ptr() as isize);
    }
    refresh(config);
    Ok(hwnd)
}

fn outer_size(hwnd: HWND, dpi: u32) -> (i32, i32) {
    let px = |v: i32| (v * dpi as i32 + 48) / 96;
    let mut r = RECT {
        left: 0,
        top: 0,
        right: px(WIDTH),
        bottom: px(HEIGHT),
    };
    // SAFETY: janela nossa e ponteiro válido.
    unsafe {
        let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WS_EX_CONTROLPARENT, dpi);
    }
    (r.right - r.left, r.bottom - r.top)
}

/// Abre a janela, ou traz para a frente a que já existe.
pub fn show(instance: HINSTANCE, config: &Config, mics: Vec<String>, openlogi: bool) {
    let window = match hwnd() {
        Some(h) => {
            refresh(config);
            h
        }
        None => {
            let Ok(h) = create(instance, config, mics, openlogi, WINDOW_EX_STYLE(0)) else {
                return;
            };
            // SAFETY: janela nossa.
            unsafe {
                let (cx, cy) = outer_size(h, GetDpiForWindow(h).max(96));
                let mut work = RECT::default();
                let _ = SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    Some((&raw mut work).cast()),
                    Default::default(),
                );
                let x = work.left + (work.right - work.left - cx) / 2;
                let y = (work.top + (work.bottom - work.top - cy) / 2).max(work.top);
                let _ = SetWindowPos(h, None, x, y, cx, cy, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            h
        }
    };
    // SAFETY: janela nossa.
    unsafe {
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window);
        if let Some(edit) = child(TRY) {
            let _ = SetFocus(Some(edit));
        }
    }
}

fn end_capture() {
    if CAPTURING.replace(false) {
        app::resume_hotkeys();
        refresh(&app::config());
    }
}

fn captured(vk: u16) {
    if vk == VK_ESCAPE.0 {
        return end_capture();
    }
    // SAFETY: sem pré-condições.
    let down = |k: u16| unsafe { GetKeyState(i32::from(k)) } < 0;
    let mut mods = 0;
    for (bit, held) in [
        (hotkey::MOD_CTRL, down(VK_CONTROL.0)),
        (hotkey::MOD_ALT, down(VK_MENU.0)),
        (hotkey::MOD_SHIFT, down(VK_SHIFT.0)),
        (hotkey::MOD_WIN, down(VK_LWIN.0) || down(VK_RWIN.0)),
    ] {
        if held {
            mods |= bit;
        }
    }
    let Some(text) = hotkey::name(Chord { mods, vk }) else {
        return status(
            "Essa combinação não serve. Use Ctrl, Alt ou Win com outra tecla, ou uma tecla F.",
        );
    };
    CAPTURING.set(false);
    status(&match app::set_hotkey(&text) {
        Ok(()) => "Atalho alterado.".to_string(),
        Err(e) => e,
    });
    refresh(&app::config());
}

/// Chamado pelo laço de mensagens; `true` se a mensagem já foi tratada.
pub fn filter(msg: &MSG) -> bool {
    let Some(window) = hwnd() else {
        return false;
    };
    // SAFETY: janelas possivelmente de outros; só consulta.
    let ours = msg.hwnd == window || unsafe { IsChild(window, msg.hwnd) }.as_bool();
    if CAPTURING.get() && ours {
        if matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
            let vk = msg.wParam.0 as u16;
            if !matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
                captured(vk);
            }
            return true;
        }
        if matches!(msg.message, WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR) {
            return true;
        }
    }
    // SAFETY: janela nossa e mensagem válida.
    unsafe { IsDialogMessageW(window, msg) }.as_bool()
}

fn on_command(id: u16, code: u32) {
    let checked = |id| send(id, BM_GETCHECK, 0, 0) == 1;
    match id {
        CHORD if code == BN_CLICKED => {
            if CAPTURING.get() {
                return end_capture();
            }
            app::suspend_hotkeys();
            CAPTURING.set(true);
            status("");
            set_text(CHORD, "Pressione… (Esc cancela)");
        }
        LANGUAGE if code == CBN_SELCHANGE => {
            let i = send(LANGUAGE, CB_GETCURSEL, 0, 0);
            if let Some((language, _)) = usize::try_from(i).ok().and_then(|i| LANGUAGES.get(i)) {
                app::save(|c| c.idioma = (*language).into());
            }
        }
        MIC if code == CBN_SELCHANGE => {
            let i = usize::try_from(send(MIC, CB_GETCURSEL, 0, 0)).unwrap_or(0);
            let mic = WINDOW.with_borrow(|w| w.as_ref().and_then(|w| w.mics.get(i).cloned()));
            if let Some(mic) = mic {
                app::save(|c| c.microfone = mic);
            }
        }
        TRAY if code == BN_CLICKED => {
            let on = checked(TRAY);
            app::set_tray(on);
            status(if on {
                ""
            } else {
                "O atalho continua funcionando. Para voltar a esta janela, abra o Ditado de novo."
            });
        }
        AUTOSTART if code == BN_CLICKED => {
            if let Err(e) = crate::autostart::set(checked(AUTOSTART)) {
                status(&format!("Não foi possível alterar a inicialização: {e}"));
                refresh(&app::config());
            }
        }
        LIVE if code == BN_CLICKED => {
            let on = checked(LIVE);
            app::save(|c| c.ao_vivo = on);
        }
        DESKTOP if code == BN_CLICKED => status(&match crate::shortcut::create() {
            Ok(()) => {
                "Atalho \"Ditar\" criado: dois cliques começam o ditado, e de novo encerram.".into()
            }
            Err(e) => format!("Não foi possível criar o atalho: {e}"),
        }),
        VOCAB if code == EN_KILLFOCUS => save_vocab(),
        CHORD_ON if code == BN_CLICKED => {
            end_capture();
            let on = checked(CHORD_ON);
            app::save(|c| c.atalho_ativo = on);
            app::resume_hotkeys();
        }
        OPENLOGI if code == BN_CLICKED => app::openlogi_popup(),
        OPENLOGI_ON if code == BN_CLICKED => {
            // o marcador só muda quando o vínculo muda de fato
            let on = checked(OPENLOGI_ON);
            refresh(&app::config());
            if on {
                app::openlogi_popup();
            } else {
                app::openlogi_unlink();
            }
        }
        QUIT if code == BN_CLICKED => app::exit(),
        id if i32::from(id) == IDCANCEL.0 => close(),
        _ => {}
    }
}

fn vocab_text() -> Option<String> {
    let h = child(VOCAB)?;
    // SAFETY: controle nosso; o buffer tem o tamanho informado.
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        let n = GetWindowTextW(h, &mut buf);
        Some(String::from_utf16_lossy(&buf[..n.max(0) as usize]))
    }
}

fn save_vocab() {
    if let Some(text) = vocab_text().map(|t| t.replace("\r\n", "\n"))
        && text != app::config().vocabulario
    {
        app::save(|c| c.vocabulario = text);
    }
}

pub fn close() {
    end_capture();
    save_vocab();
    if let Some(h) = hwnd() {
        // SAFETY: janela nossa.
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => on_command(wparam.0 as u16, (wparam.0 >> 16) as u32 & 0xFFFF),
        WM_ACTIVATE if wparam.0 & 0xFFFF == 0 => end_capture(),
        // o vínculo com o OpenLogi pode ter mudado numa pergunta ou fora daqui
        WM_ACTIVATE => refresh(&app::config()),
        WM_CTLCOLORSTATIC => {
            // SAFETY: DC do controle, válido durante a mensagem.
            unsafe {
                let dc = HDC(wparam.0 as *mut _);
                let id = GetDlgCtrlID(HWND(lparam.0 as *mut _));
                let hint = id == i32::from(HINT) || id == i32::from(STATUS);
                SetTextColor(dc, COLORREF(if hint { 0x0060_5B5B } else { 0x001B_1A1A }));
                SetBkColor(dc, COLORREF(0x00FF_FFFF));
                return LRESULT(GetStockObject(WHITE_BRUSH).0 as isize);
            }
        }
        WM_DPICHANGED => {
            let dpi = wparam.0 as u32 & 0xFFFF;
            // SAFETY: o lparam aponta o retângulo sugerido durante a mensagem.
            let r = unsafe { *(lparam.0 as *const RECT) };
            WINDOW.with_borrow_mut(|w| {
                if let Some(w) = w {
                    layout(w, dpi);
                }
            });
            // SAFETY: janela nossa.
            unsafe {
                let _ = SetWindowPos(
                    h,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        WM_CLOSE => close(),
        WM_DESTROY => {
            CAPTURING.set(false);
            if let Some(w) = WINDOW.take() {
                for f in w.fonts {
                    // SAFETY: fontes nossas; a janela está acabando.
                    unsafe {
                        let _ = DeleteObject(f.into());
                    }
                }
            }
        }
        // SAFETY: repasse padrão.
        _ => return unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};

    /// Cria a janela fora da tela, sem foco nem botão na barra de tarefas. Com
    /// DITADO_TEST_IMG, grava a imagem dela para conferência.
    #[test]
    fn controls_reflect_the_config() {
        for (name, openlogi) in [("janela", false), ("janela-openlogi", true)] {
            let config = Config {
                idioma: "es".into(),
                mostrar_bandeja: false,
                vocabulario: "QGBT, eletroduto\nerado = errado".into(),
                ..Default::default()
            };
            let mics = vec!["Microfone (Realtek Audio)".to_string()];
            let h = create(
                HINSTANCE::default(),
                &config,
                mics,
                openlogi,
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            )
            .unwrap();
            assert_eq!(send(LANGUAGE, CB_GETCURSEL, 0, 0), 2);
            assert_eq!(send(MIC, CB_GETCOUNT, 0, 0), 2);
            assert_eq!(send(TRAY, BM_GETCHECK, 0, 0), 0);
            assert_eq!(send(LIVE, BM_GETCHECK, 0, 0), 1);
            // SAFETY: controle nosso.
            let enabled = unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(
                    child(OPENLOGI_ON).unwrap(),
                )
            };
            assert_eq!(enabled.as_bool(), openlogi);
            assert_eq!(vocab_text().unwrap(), "QGBT, eletroduto\r\nerado = errado");
            assert_eq!(send(CHORD_ON, BM_GETCHECK, 0, 0), 1);
            if let Some(dir) = std::env::var_os("DITADO_TEST_IMG") {
                // SAFETY: janela nossa, sempre fora da tela; bitmap do tamanho declarado.
                unsafe {
                    let (cx, cy) = outer_size(h, GetDpiForWindow(h).max(96));
                    let _ = SetWindowPos(
                        h,
                        None,
                        -30000,
                        -30000,
                        cx,
                        cy,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    let mut m = MSG::default();
                    for _ in 0..30 {
                        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                            DispatchMessageW(&m);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    let info = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: cx,
                            biHeight: -cy,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    let dc = CreateCompatibleDC(None);
                    let mut bits = std::ptr::null_mut();
                    let bitmap =
                        CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                            .unwrap();
                    SelectObject(dc, bitmap.into());
                    assert!(PrintWindow(h, dc, PRINT_WINDOW_FLAGS(2)).as_bool());
                    let mut f = b"BM".to_vec();
                    for v in [54 + cx * cy * 4, 0, 54, 40, cx, -cy] {
                        f.extend(v.to_le_bytes());
                    }
                    f.extend([1, 0, 32, 0]);
                    f.extend([0; 24]);
                    f.extend_from_slice(std::slice::from_raw_parts(
                        bits.cast::<u8>(),
                        (cx * cy * 4) as usize,
                    ));
                    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.bmp")), f)
                        .unwrap();
                }
            }
            close();
            assert!(hwnd().is_none());
        }
    }
}
