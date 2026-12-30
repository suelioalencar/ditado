//! Qual é a janela "de verdade" do usuário: ignora as nossas, a barra de tarefas e as
//! sobreposições do OpenLogi (o Anel de ações).

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    IsWindow, WINEVENT_OUTOFCONTEXT,
};

static LAST: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Pode receber texto.
    App,
    /// Área de trabalho: não recebe texto.
    Desktop,
    /// Nossa, barra de tarefas ou sobreposição: passa por cima, o usuário não "está" nela.
    Ignored,
}

pub fn classify(class: &str, exe: &str, ours: bool) -> Kind {
    // na janela de configurações há um campo para experimentar
    if (ours && class != crate::settings::CLASS_NAME)
        || exe.eq_ignore_ascii_case("openlogi-overlay.exe")
        || matches!(
            class,
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "ForegroundStaging"
                | "XamlExplorerHostIslandWindow"
        )
    {
        Kind::Ignored
    } else if matches!(class, "Progman" | "WorkerW") {
        Kind::Desktop
    } else {
        Kind::App
    }
}

/// Janela deste processo.
pub fn ours(window: HWND) -> bool {
    let mut pid = 0;
    // SAFETY: só consulta.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid == std::process::id()
}

pub fn kind(window: HWND) -> Kind {
    if window.0.is_null() {
        return Kind::Ignored;
    }
    let mut class = [0u16; 128];
    let mut pid = 0;
    // SAFETY: consultas sobre uma janela qualquer; o buffer tem o tamanho passado.
    let n = unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        GetClassNameW(window, &mut class)
    };
    let exe = crate::util::process_path(pid)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    classify(
        &String::from_utf16_lossy(&class[..n.max(0) as usize]),
        &exe,
        pid == std::process::id(),
    )
}

pub fn current() -> HWND {
    // SAFETY: sem pré-condições.
    unsafe { GetForegroundWindow() }
}

/// Última janela de aplicativo que esteve em primeiro plano.
pub fn last_app() -> Option<HWND> {
    let h = HWND(LAST.load(Ordering::Relaxed) as *mut _);
    // SAFETY: IsWindow aceita qualquer valor.
    (!h.0.is_null() && unsafe { IsWindow(Some(h)) }.as_bool()).then_some(h)
}

fn note(window: HWND) {
    if kind(window) == Kind::App {
        LAST.store(window.0 as isize, Ordering::Relaxed);
    }
}

unsafe extern "system" fn on_foreground(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    note(window);
}

/// Começa a acompanhar (na thread do laço de mensagens).
pub fn track() {
    note(current());
    // SAFETY: gancho fora de contexto; vale até o processo terminar.
    unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openlogi_overlay_and_taskbar_are_ignored() {
        assert_eq!(
            classify("Zed", "openlogi-overlay.exe", false),
            Kind::Ignored
        );
        assert_eq!(
            classify("Shell_TrayWnd", "explorer.exe", false),
            Kind::Ignored
        );
        assert_eq!(classify("Notepad", "Notepad.exe", true), Kind::Ignored);
        assert_eq!(
            classify("DitadoConfiguracoes", "ditado.exe", true),
            Kind::App
        );
        assert_eq!(classify("Progman", "explorer.exe", false), Kind::Desktop);
        assert_eq!(classify("Notepad", "Notepad.exe", false), Kind::App);
    }
}
