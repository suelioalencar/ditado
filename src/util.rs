use std::io::Write as _;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// UTF-16 terminado em zero.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Data e hora locais como `aaaammdd-hhmmss`.
pub fn timestamp() -> String {
    // SAFETY: sem pré-condições.
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Registro de diagnóstico, só quando `DITADO_LOG` aponta um arquivo. Nunca recebe o texto ditado.
pub fn log(msg: &str) {
    let Some(path) = std::env::var_os("DITADO_LOG") else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{} {msg}", timestamp());
    }
}

/// Caminho do executável de um processo.
pub fn process_path(pid: u32) -> Option<std::path::PathBuf> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: o buffer tem o tamanho informado; o handle é fechado.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let got = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        got.ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]).into())
}
