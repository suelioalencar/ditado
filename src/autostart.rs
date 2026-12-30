//! HKCU\...\Run.

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{PCWSTR, w};

use crate::util::wide;

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: &str = "Ditado";

pub fn read(name: &str) -> Option<String> {
    let name = wide(name);
    let mut buf = [0u16; 2048];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: buffer e tamanho em bytes corretos.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    let len = buf.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn enabled() -> bool {
    read(NAME).is_some()
}

/// Entradas de versões antigas abririam a janela a cada início do Windows.
pub fn update() {
    if read(NAME).is_some_and(|v| command().is_ok_and(|c| v != c && c.starts_with(&v))) {
        let _ = set(true);
    }
}

fn command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(format!("\"{}\" {}", exe.display(), crate::cli::BACKGROUND))
}

pub fn set(on: bool) -> Result<(), String> {
    let name = wide(NAME);
    let result = if on {
        let data = wide(&command()?);
        // SAFETY: texto UTF-16 terminado em zero, tamanho em bytes.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2) as u32,
            )
        }
    } else {
        // SAFETY: nomes terminados em zero.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, PCWSTR(name.as_ptr())) }
    };
    result.ok().map_err(|e| e.message())
}
