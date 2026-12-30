//! Semântica híbrida do atalho (toque liga/desliga, segurar = falar enquanto segura) e leitura de atalhos.

use std::time::Duration;

/// Abaixo disto é um toque: a gravação fica travada até o próximo acionamento.
pub const TAP_MS: u32 = 350;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    Start,
    Stop,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    /// Gravando com a tecla (ainda) apertada desde `since` (ms).
    Held { since: u32 },
    /// Gravando até o próximo acionamento.
    Latched,
}

#[derive(Debug, Default)]
pub struct Hybrid {
    pub state: State,
}

impl Hybrid {
    /// Atalho acionado (WM_HOTKEY) no instante `now` (ms).
    pub fn press(&mut self, now: u32) -> Action {
        match self.state {
            State::Idle => {
                self.state = State::Held { since: now };
                Action::Start
            }
            State::Held { .. } | State::Latched => {
                self.state = State::Idle;
                Action::Stop
            }
        }
    }

    /// A tecla foi solta. `seen_down`: a sondagem chegou a ver a tecla apertada; se não,
    /// foi um pulso instantâneo (Anel de ações) e trava, mesmo que a sondagem tenha atrasado.
    pub fn release(&mut self, now: u32, seen_down: bool) -> Action {
        let State::Held { since } = self.state else {
            return Action::None;
        };
        if !seen_down || now.wrapping_sub(since) < TAP_MS {
            self.state = State::Latched;
            Action::None
        } else {
            self.state = State::Idle;
            Action::Stop
        }
    }

    /// Gravação iniciada por outro caminho (bandeja, linha de comando).
    pub fn latch(&mut self) {
        self.state = State::Latched;
    }

    pub fn reset(&mut self) {
        self.state = State::Idle;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Silence {
    Wait,
    /// Parou de falar: encerra e insere.
    Finish,
    /// Ninguém falou nada: fecha o microfone.
    GiveUp,
}

const NOTHING_SAID: Duration = Duration::from_secs(15);

/// `quiet`: há quanto tempo não surgem palavras novas; `limit` zero desliga.
pub fn on_silence(quiet: Duration, spoke: bool, limit: Duration) -> Silence {
    if limit.is_zero() {
        Silence::Wait
    } else if spoke && quiet >= limit {
        Silence::Finish
    } else if !spoke && quiet >= NOTHING_SAID.max(limit) {
        Silence::GiveUp
    } else {
        Silence::Wait
    }
}

/// Só as palavras: a pontuação que o modelo revisa na pausa não conta como fala.
pub fn spoken(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub const MOD_ALT: u32 = 1;
pub const MOD_CTRL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    /// Bits `MOD_*` (os mesmos de `RegisterHotKey`).
    pub mods: u32,
    pub vk: u16,
}

/// Lê "Ctrl+Alt+Space", "F20" etc.
pub fn parse(s: &str) -> Option<Chord> {
    let mut mods = 0;
    let mut vk = None;
    for part in s.split('+') {
        let p = part.trim().to_ascii_lowercase();
        match p.as_str() {
            "ctrl" | "control" => mods |= MOD_CTRL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            _ => {
                if vk.replace(key(&p)?).is_some() {
                    return None;
                }
            }
        }
    }
    let chord = Chord { mods, vk: vk? };
    // Ctrl+V é o que o modo "colar" envia; Esc cancela.
    if chord.vk == 0x1B || (chord.mods == MOD_CTRL && chord.vk == u16::from(b'V')) {
        return None;
    }
    Some(chord)
}

fn key(p: &str) -> Option<u16> {
    if let Some(n) = p.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then(|| 0x6F + n);
    }
    let mut chars = p.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii_alphanumeric()
    {
        return Some(c.to_ascii_uppercase() as u16);
    }
    Some(match p {
        "space" | "espaço" | "espaco" => 0x20,
        "enter" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "backspace" => 0x08,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "pause" => 0x13,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_is_push_to_talk() {
        let mut h = Hybrid::default();
        assert_eq!(h.press(1000), Action::Start);
        assert_eq!(h.release(1000 + TAP_MS, true), Action::Stop);
        assert_eq!(h.state, State::Idle);
    }

    #[test]
    fn tap_latches_until_next_press() {
        let mut h = Hybrid::default();
        assert_eq!(h.press(0), Action::Start);
        assert_eq!(h.release(TAP_MS - 1, true), Action::None);
        assert_eq!(h.state, State::Latched);
        assert_eq!(h.press(5000), Action::Stop);
        // soltar o segundo acionamento não faz nada
        assert_eq!(h.release(5100, true), Action::None);
        assert_eq!(h.state, State::Idle);
    }

    #[test]
    fn instant_ring_pulses_start_then_stop() {
        let mut h = Hybrid::default();
        assert_eq!(h.press(10), Action::Start);
        // pulso tão curto que a sondagem nunca viu a tecla, e ainda chegou atrasada
        assert_eq!(h.release(10 + 900, false), Action::None);
        assert_eq!(h.state, State::Latched);
        assert_eq!(h.press(3000), Action::Stop);
        assert_eq!(h.release(3001, false), Action::None);
        assert_eq!(h.press(4000), Action::Start);
    }

    #[test]
    fn external_start_stops_with_one_press() {
        let mut h = Hybrid::default();
        h.latch();
        assert_eq!(h.press(1), Action::Stop);
        h.latch();
        h.reset();
        assert_eq!(h.press(2), Action::Start);
    }

    #[test]
    fn silence_finishes_only_after_speech() {
        let s = Duration::from_secs;
        assert_eq!(on_silence(s(1), true, s(2)), Silence::Wait);
        assert_eq!(on_silence(s(2), true, s(2)), Silence::Finish);
        assert_eq!(on_silence(s(5), false, s(2)), Silence::Wait);
        assert_eq!(on_silence(s(15), false, s(2)), Silence::GiveUp);
        assert_eq!(on_silence(s(99), true, s(0)), Silence::Wait);
        assert_eq!(spoken("Olá, tudo bem?"), spoken("olá tudo bem"));
    }

    #[test]
    fn tick_wraparound() {
        let mut h = Hybrid::default();
        h.press(u32::MAX - 100);
        assert_eq!(h.release(400, true), Action::Stop);
    }

    #[test]
    fn chords() {
        assert_eq!(
            parse("Ctrl+Alt+Space"),
            Some(Chord {
                mods: MOD_CTRL | MOD_ALT,
                vk: 0x20
            })
        );
        assert_eq!(parse("F20"), Some(Chord { mods: 0, vk: 0x83 }));
        assert_eq!(parse("win+shift+d").map(|c| c.vk), Some(u16::from(b'D')));
        for bad in ["", "Ctrl", "F25", "Ctrl+V", "Esc", "A+B", "Ctrl+Foo"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
