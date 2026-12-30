//! Entrega do texto na janela de destino: digitação Unicode, colagem ou área de transferência.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_LWIN,
    VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::w;

const CF_UNICODETEXT: u32 = 13;
/// Unidades UTF-16 por lote de SendInput.
const BATCH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Inserted,
    /// Não deu para inserir; o texto está na área de transferência.
    Copied,
    /// Nem a área de transferência aceitou.
    Failed,
}

/// Uma linha só: nunca enviamos Enter.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// Divide em lotes de UTF-16 sem separar um par substituto.
pub fn batches(text: &str, max: usize) -> Vec<Vec<u16>> {
    let mut out: Vec<Vec<u16>> = vec![Vec::new()];
    for c in text.chars() {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units);
        if out
            .last()
            .is_some_and(|b| b.len() + units.len() > max && !b.is_empty())
        {
            out.push(Vec::new());
        }
        if let Some(last) = out.last_mut() {
            last.extend_from_slice(units);
        }
    }
    out.retain(|b| !b.is_empty());
    out
}

fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> bool {
    // SAFETY: fatia válida e tamanho correto da estrutura.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

pub fn modifiers_down() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .iter()
        // SAFETY: sem pré-condições.
        .any(|k| unsafe { GetAsyncKeyState(i32::from(k.0)) } < 0)
}

/// Espera o usuário soltar Ctrl/Alt/Shift/Win. `false` se passou do limite.
pub fn wait_modifiers(max: Duration) -> bool {
    let start = Instant::now();
    while modifiers_down() {
        if start.elapsed() > max {
            return false;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    true
}

fn integrity(process: HANDLE) -> Option<u32> {
    // SAFETY: o token aberto é fechado; o buffer tem o tamanho informado e alinhamento de u64.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut buf = [0u64; 16];
        let mut len = 0;
        let got = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        got.ok()?;
        let label = &*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let count = *GetSidSubAuthorityCount(label.Label.Sid);
        Some(*GetSidSubAuthority(
            label.Label.Sid,
            u32::from(count.checked_sub(1)?),
        ))
    }
}

/// O Windows descarta em silêncio o SendInput para um processo de integridade maior (UIPI).
pub fn is_elevated_above_us(window: HWND) -> bool {
    // SAFETY: consultas sobre uma janela; o handle do processo é fechado.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return true;
        };
        let theirs = integrity(process);
        let _ = CloseHandle(process);
        match (theirs, integrity(GetCurrentProcess())) {
            (Some(t), Some(ours)) => t > ours,
            _ => true,
        }
    }
}

fn foreground_is(window: HWND) -> bool {
    // SAFETY: sem pré-condições.
    unsafe { GetForegroundWindow() == window }
}

fn type_units(units: &[u16]) -> bool {
    let inputs: Vec<INPUT> = units
        .iter()
        .flat_map(|&u| {
            [
                key(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE),
                key(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
            ]
        })
        .collect();
    send(&inputs)
}

fn type_text(window: HWND, text: &str) -> bool {
    // O primeiro caractere vai sozinho: alguns aplicativos (WinForms, p. ex.) inicializam coisas
    // ao recebê-lo e, com mais teclas já na fila, trocam essa letra por uma posterior.
    let first = text.chars().next().map_or(0, char::len_utf8);
    let (head, rest) = text.split_at(first);
    let head = batches(head, BATCH).into_iter().map(|b| (b, 40));
    let rest = batches(rest, BATCH).into_iter().map(|b| (b, 5));
    for (batch, pause) in head.chain(rest) {
        if !foreground_is(window) || !type_units(&batch) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(pause));
    }
    true
}

/// Apaga `erase` caracteres antes do cursor e digita `add`.
pub fn replace(window: HWND, erase: usize, add: &str, first: bool) -> bool {
    let none = KEYBD_EVENT_FLAGS(0);
    let mut left = erase;
    while left > 0 {
        let n = left.min(BATCH);
        let keys: Vec<INPUT> = (0..n)
            .flat_map(|_| [key(VK_BACK, 0, none), key(VK_BACK, 0, KEYEVENTF_KEYUP)])
            .collect();
        if !foreground_is(window) || !send(&keys) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
        left -= n;
    }
    if first {
        return type_text(window, add);
    }
    for batch in batches(add, BATCH) {
        if !foreground_is(window) || !type_units(&batch) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// Abre a área de transferência (outro programa pode estar com ela por um instante).
fn open_clipboard(owner: HWND) -> bool {
    for _ in 0..20 {
        // SAFETY: `owner` é uma janela nossa.
        if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Exige a área de transferência aberta.
fn put(format: u32, bytes: &[u8]) -> bool {
    // SAFETY: bloco móvel do tamanho dos dados; passa a ser do sistema se SetClipboardData aceitar.
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
            return false;
        };
        let p = GlobalLock(mem);
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(mem);
        if SetClipboardData(format, Some(HANDLE(mem.0))).is_err() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        true
    }
}

/// `private`: texto de passagem, que o histórico da área de transferência deve ignorar.
pub fn set_clipboard(owner: HWND, text: Option<&str>, private: bool) -> bool {
    if !open_clipboard(owner) {
        return false;
    }
    // SAFETY: área de transferência aberta por nós.
    let ok = unsafe { EmptyClipboard() }.is_ok()
        && text.is_none_or(|t| {
            let bytes: Vec<u8> = t
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect();
            if private {
                // SAFETY: nome constante.
                let f = unsafe {
                    RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"))
                };
                put(f, &[0; 4]);
            }
            put(CF_UNICODETEXT, &bytes)
        });
    // SAFETY: fecha o que abrimos.
    let _ = unsafe { CloseClipboard() };
    ok
}

enum Previous {
    Empty,
    Text(String),
    /// Imagem, arquivos, texto rico… não dá para restaurar.
    Other,
}

fn read_clipboard(owner: HWND) -> Previous {
    if !open_clipboard(owner) {
        return Previous::Other;
    }
    // SAFETY: área de transferência aberta; o bloco é lido dentro do tamanho que o sistema informa.
    let result = unsafe {
        let mut format = 0;
        let (mut any, mut other) = (false, false);
        loop {
            format = EnumClipboardFormats(format);
            if format == 0 {
                break;
            }
            any = true;
            // CF_TEXT, CF_OEMTEXT, CF_UNICODETEXT, CF_LOCALE
            other |= !matches!(format, 1 | 7 | 13 | 16);
        }
        match GetClipboardData(CF_UNICODETEXT) {
            _ if other => Previous::Other,
            _ if !any => Previous::Empty,
            Ok(h) => {
                let mem = HGLOBAL(h.0);
                let p = GlobalLock(mem).cast::<u16>();
                if p.is_null() {
                    Previous::Other
                } else {
                    let units = std::slice::from_raw_parts(p, GlobalSize(mem) / 2);
                    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
                    let text = String::from_utf16_lossy(&units[..end]);
                    let _ = GlobalUnlock(mem);
                    Previous::Text(text)
                }
            }
            Err(_) => Previous::Other,
        }
    };
    // SAFETY: fecha o que abrimos.
    let _ = unsafe { CloseClipboard() };
    result
}

fn paste(owner: HWND, window: HWND, text: &str) -> Option<bool> {
    let previous = read_clipboard(owner);
    if matches!(previous, Previous::Other) {
        return None; // melhor digitar do que perder o que está lá
    }
    if !set_clipboard(owner, Some(text), true) || !foreground_is(window) {
        return Some(false);
    }
    let none = KEYBD_EVENT_FLAGS(0);
    let ok = send(&[
        key(VK_CONTROL, 0, none),
        key(VK_V, 0, none),
        key(VK_V, 0, KEYEVENTF_KEYUP),
        key(VK_CONTROL, 0, KEYEVENTF_KEYUP),
    ]);
    if ok {
        // o destino lê a área de transferência de forma assíncrona
        std::thread::sleep(Duration::from_millis(400));
        match previous {
            Previous::Text(t) => set_clipboard(owner, Some(&t), false),
            _ => set_clipboard(owner, None, false),
        };
    }
    Some(ok)
}

/// Insere `text` em `window` se ela ainda for a janela em primeiro plano; senão copia.
pub fn deliver(owner: HWND, window: Option<HWND>, text: &str, use_paste: bool) -> Outcome {
    let released = wait_modifiers(Duration::from_secs(2));
    crate::util::log(&format!(
        "destino {:?}, primeiro plano {:?}, teclas soltas: {released}",
        window.map(|w| w.0),
        // SAFETY: sem pré-condições.
        unsafe { GetForegroundWindow() }.0
    ));
    let inserted = window.is_some_and(|w| {
        released
            && foreground_is(w)
            && !is_elevated_above_us(w)
            && match use_paste.then(|| paste(owner, w, text)).flatten() {
                Some(ok) => ok,
                None => type_text(w, text),
            }
    });
    if inserted {
        Outcome::Inserted
    } else if set_clipboard(owner, Some(text), false) {
        Outcome::Copied
    } else {
        Outcome::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_emits_newlines() {
        assert_eq!(sanitize("a\nb\r\nc\td\u{2028}e"), "a b  c d e");
    }

    #[test]
    fn batches_keep_surrogate_pairs() {
        let b = batches("ab😀cd", 3);
        let back: Vec<String> = b.iter().map(|x| String::from_utf16(x).unwrap()).collect();
        assert_eq!(back, ["ab", "😀c", "d"]);
    }
}
