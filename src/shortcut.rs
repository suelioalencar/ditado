//! Atalho "Ditar" na área de trabalho, que começa e encerra o ditado.

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, IPersistFile,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
};
use windows::core::{Interface, PCWSTR, w};

use crate::util::wide;

pub fn create() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // SAFETY: COM nesta thread; o caminho devolvido é copiado e liberado.
    let folder = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).map(|p| {
            let s = p.to_string();
            CoTaskMemFree(Some(p.0.cast()));
            s
        })
    }
    .map_err(|e| e.message())?
    .map_err(|e| e.to_string())?;
    save(&exe, &std::path::Path::new(&folder).join("Ditar.lnk")).map_err(|e| e.message())
}

fn save(exe: &std::path::Path, link: &std::path::Path) -> windows::core::Result<()> {
    let (exe, link) = (wide(&exe.to_string_lossy()), wide(&link.to_string_lossy()));
    // SAFETY: textos terminados em zero que vivem durante as chamadas.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(PCWSTR(exe.as_ptr()))?;
        shell.SetArguments(w!("alternar"))?;
        shell.SetDescription(w!("Começa ou encerra o ditado"))?;
        shell.SetIconLocation(PCWSTR(exe.as_ptr()), 0)?;
        shell
            .cast::<IPersistFile>()?
            .Save(PCWSTR(link.as_ptr()), true)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_a_link() {
        let path = std::env::temp_dir().join(format!("ditado-{}.lnk", std::process::id()));
        super::save(&std::env::current_exe().unwrap(), &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let arguments: Vec<u8> = "alternar"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(bytes.windows(arguments.len()).any(|w| w == arguments));
    }
}
