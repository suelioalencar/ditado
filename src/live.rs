//! Inserção ao vivo: digita as palavras enquanto a pessoa fala e corrige com Backspace o que o
//! reconhecedor revisar. Só apaga o que ela mesma digitou, e só enquanto nada mexeu no cursor.

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, WindowFromPoint,
};

use crate::foreground::{self, Kind};
use crate::inject;

#[derive(Default)]
pub struct Live {
    window: Option<HWND>,
    typed: String,
    /// O usuário clicou, teclou ou uma digitação falhou: não sabemos mais onde está o cursor.
    lost: bool,
}

/// Quantos caracteres apagar do fim de `typed` e o que digitar para chegar a `wanted`.
pub fn edit<'a>(typed: &str, wanted: &'a str) -> (usize, &'a str) {
    let same: usize = typed
        .chars()
        .zip(wanted.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    (typed[same..].chars().count(), &wanted[same..])
}

/// Teclas que movem o cursor ou escrevem. Ficam de fora modificadores, Esc (cancela),
/// VK_PACKET (a nossa própria digitação) e as teclas dos atalhos do Ditado.
fn relevant(vk: u16, ours: &[u16]) -> bool {
    !matches!(vk, 0x10..=0x12 | 0x14 | 0x1B | 0x5B | 0x5C | 0x90 | 0x91 | 0xA0..=0xB7 | 0xE7)
        && !ours.contains(&vk)
}

impl Live {
    pub fn reset(&mut self) {
        *self = Live::default();
    }

    pub fn started(&self) -> bool {
        !self.typed.is_empty()
    }

    pub fn window(&self) -> Option<HWND> {
        self.window
    }

    /// Chamado a cada quadro: nota cliques e teclas do usuário.
    pub fn watch(&mut self, ours: &[u16]) {
        if self.lost || !self.started() {
            return;
        }
        // SAFETY: sem pré-condições.
        let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
        let click = [1, 2, 4].into_iter().any(down) && {
            let mut p = POINT::default();
            // SAFETY: `p` é válido; as janelas são só consultadas.
            let under = unsafe {
                let _ = GetCursorPos(&mut p);
                GetAncestor(WindowFromPoint(p), GA_ROOT)
            };
            // clicar no Anel, na bandeja ou na nossa barra não move o cursor de texto
            foreground::kind(under) != Kind::Ignored
        };
        if click || (0x08..=0xFE).any(|vk| relevant(vk, ours) && down(vk)) {
            self.lost = true;
        }
    }

    /// Deixa no campo exatamente `wanted`. `false` se não foi possível agora.
    pub fn update(&mut self, wanted: &str) -> bool {
        if self.lost {
            return false;
        }
        if self.typed == wanted {
            return true;
        }
        let now = foreground::current();
        let window = match self.window {
            Some(w) if w == now => w,
            Some(_) => return false,
            None if foreground::kind(now) == Kind::App && !inject::is_elevated_above_us(now) => now,
            None => return false,
        };
        // Segurando Ctrl+Alt+Espaço, digitar agora viraria atalho no aplicativo.
        if inject::modifiers_down() {
            return false;
        }
        let first = self.window.is_none();
        self.window = Some(window);
        let (erase, add) = edit(&self.typed, wanted);
        if !inject::replace(window, erase, add, first) {
            self.lost = true;
            return false;
        }
        self.typed = wanted.to_string();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_only_the_differing_end() {
        assert_eq!(edit("", "Olá"), (0, "Olá"));
        assert_eq!(edit("Olá tudo", "Olá, tudo bem?"), (5, ", tudo bem?"));
        assert_eq!(edit("ação", "açaí"), (2, "aí"));
        assert_eq!(edit("igual", "igual"), (0, ""));
        assert_eq!(edit("apagar", ""), (6, ""));
    }

    #[test]
    fn own_and_modifier_keys_do_not_count_as_user_input() {
        assert!(relevant(0x25, &[])); // seta
        assert!(relevant(0x41, &[]));
        for vk in [0x11, 0x1B, 0xA2, 0xE7] {
            assert!(!relevant(vk, &[]));
        }
        assert!(!relevant(0x83, &[0x20, 0x83]));
    }
}
