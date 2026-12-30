//! Ícone na bandeja, balões e menu.

use windows::Win32::Foundation::{HINSTANCE, HWND, POINT};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetSystemMetrics, HICON, HMENU,
    IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_NULL,
};
use windows::core::PCWSTR;

use crate::util::wide;

pub const WM_TRAY: u32 = WM_APP + 1;

pub struct Tray {
    hwnd: HWND,
    idle: HICON,
    recording: HICON,
    is_recording: bool,
}

fn copy_into(dst: &mut [u16], s: &str) {
    let max = dst.len() - 1;
    let mut n = 0;
    for c in s.chars() {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        if n + units.len() > max {
            break;
        }
        dst[n..n + units.len()].copy_from_slice(units);
        n += units.len();
    }
    dst[n] = 0;
}

impl Tray {
    pub fn new(instance: HINSTANCE, hwnd: HWND) -> Tray {
        let load = |id: u16| {
            // SAFETY: recurso de ícone embutido no executável, identificado por número.
            unsafe {
                let size = GetSystemMetrics(SM_CXSMICON);
                LoadImageW(
                    Some(instance),
                    PCWSTR(id as usize as *const u16),
                    IMAGE_ICON,
                    size,
                    size,
                    LR_DEFAULTCOLOR,
                )
                .map(|h| HICON(h.0))
                .unwrap_or_default()
            }
        };
        let tray = Tray {
            hwnd,
            idle: load(1),
            recording: load(2),
            is_recording: false,
        };
        tray.add();
        tray
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: if self.is_recording {
                self.recording
            } else {
                self.idle
            },
            ..Default::default()
        };
        copy_into(
            &mut d.szTip,
            if self.is_recording {
                "Ditado — gravando"
            } else {
                "Ditado"
            },
        );
        d
    }

    /// Também usado quando o Explorer reinicia (TaskbarCreated).
    pub fn add(&self) {
        // SAFETY: estrutura preenchida.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &self.data());
        }
    }

    pub fn remove(&self) {
        // SAFETY: estrutura preenchida.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }

    pub fn set_recording(&mut self, on: bool) {
        self.is_recording = on;
        // SAFETY: estrutura preenchida.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data());
        }
    }

    pub fn balloon(&self, text: &str) {
        crate::util::log(&format!("aviso: {text}"));
        let mut d = self.data();
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_WARNING;
        copy_into(&mut d.szInfoTitle, "Ditado");
        copy_into(&mut d.szInfo, text);
        // SAFETY: estrutura preenchida.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
}

/// Menu de contexto descrito por dados; cada item escolhível carrega um valor.
pub enum Node<T> {
    Item {
        text: String,
        checked: bool,
        value: T,
    },
    Info(String),
    Sub(String, Vec<Node<T>>),
    Separator,
}

fn build<T>(nodes: Vec<Node<T>>, values: &mut Vec<T>) -> Option<HMENU> {
    // SAFETY: menus recém-criados; os submenus passam a pertencer ao pai.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for node in nodes {
            let _ = match node {
                Node::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                Node::Info(text) => {
                    let text = wide(&text.replace('&', "&&"));
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(text.as_ptr()))
                }
                Node::Item {
                    text,
                    checked,
                    value,
                } => {
                    values.push(value);
                    let text = wide(&text.replace('&', "&&"));
                    let flags = if checked {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    AppendMenuW(menu, flags, values.len(), PCWSTR(text.as_ptr()))
                }
                Node::Sub(text, children) => {
                    let sub = build(children, values)?;
                    let text = wide(&text.replace('&', "&&"));
                    AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(text.as_ptr()))
                }
            };
        }
        Some(menu)
    }
}

/// Mostra o menu no cursor e devolve o valor escolhido. Roda um laço modal: o chamador não
/// pode estar segurando o estado do aplicativo.
pub fn popup<T>(hwnd: HWND, nodes: Vec<Node<T>>) -> Option<T> {
    let mut values = Vec::new();
    let menu = build(nodes, &mut values)?;
    // SAFETY: a sequência SetForegroundWindow/WM_NULL é a recomendada para menus de bandeja.
    let chosen = unsafe {
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, Default::default(), Default::default());
        let _ = DestroyMenu(menu);
        chosen.0
    };
    let index = usize::try_from(chosen).ok()?.checked_sub(1)?;
    (index < values.len()).then(|| values.swap_remove(index))
}
