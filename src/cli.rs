//! Linha de comando.

use std::io::Write as _;
use std::path::PathBuf;

use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
};

use crate::openlogi::{self, Target};
use crate::{audio, engine};

/// Inicia sem abrir a janela.
pub const BACKGROUND: &str = "--segundo-plano";

pub const HELP: &str = "Ditado — ditado offline para Windows

Uso:
  ditado                            abre a janela de configurações
  ditado --segundo-plano            inicia sem abrir a janela
  ditado alternar                   começa ou termina o ditado
  ditado iniciar | parar | cancelar
  ditado sair                       encerra o programa em execução
  ditado transcrever <arquivo.wav>  imprime o texto de um arquivo WAV
  ditado openlogi listar            mostra botões e Anel de ações dos mouses
  ditado openlogi vincular --anel <Espaço> | --botao <Botão> [--dispositivo <chave>]
  ditado openlogi remover [--anel <Espaço> | --botao <Botão>]
  ditado --ajuda

Espaços do anel: Top, TopRight, Right, BottomRight, Bottom, BottomLeft, Left, TopLeft
Botões: MiddleClick, Back, Forward, DpiToggle, GestureButton, HapticPanel

Para capturar a saída no terminal, use um redirecionamento, por exemplo:
  ditado transcrever audio.wav > texto.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Alternar = 1,
    Iniciar,
    Parar,
    Cancelar,
    Sair,
    Abrir,
}

impl Control {
    pub fn from_code(code: usize) -> Option<Control> {
        [
            Control::Alternar,
            Control::Iniciar,
            Control::Parar,
            Control::Cancelar,
            Control::Sair,
            Control::Abrir,
        ]
        .into_iter()
        .find(|c| *c as usize == code)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run {
        open: bool,
    },
    Control(Control),
    Transcribe(PathBuf),
    List,
    Link {
        target: Target,
        device: Option<String>,
    },
    Unlink(Option<Target>),
    Help,
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    Ok(match words.as_slice() {
        [] => Command::Run { open: true },
        [BACKGROUND] => Command::Run { open: false },
        ["alternar"] => Command::Control(Control::Alternar),
        ["iniciar"] => Command::Control(Control::Iniciar),
        ["parar"] => Command::Control(Control::Parar),
        ["cancelar"] => Command::Control(Control::Cancelar),
        ["sair"] => Command::Control(Control::Sair),
        ["transcrever", file] => Command::Transcribe(file.into()),
        ["openlogi", "listar"] => Command::List,
        ["openlogi", "vincular", rest @ ..] => {
            let (target, device) = options(rest)?;
            Command::Link {
                target: target.ok_or("informe --anel <Espaço> ou --botao <Botão>")?,
                device,
            }
        }
        ["openlogi", "remover", rest @ ..] => match options(rest)? {
            (target, None) => Command::Unlink(target),
            _ => return Err("\"remover\" não aceita --dispositivo".into()),
        },
        ["--ajuda" | "-h" | "--help" | "ajuda"] => Command::Help,
        _ => return Err(format!("argumentos não reconhecidos: {}", words.join(" "))),
    })
}

fn options(mut rest: &[&str]) -> Result<(Option<Target>, Option<String>), String> {
    let (mut target, mut device) = (None, None);
    while let [flag, value, tail @ ..] = rest {
        match *flag {
            "--anel" | "--botao" | "--botão" if target.is_none() => {
                let found = if *flag == "--anel" {
                    Target::slot(value)
                } else {
                    Target::button(value)
                };
                target = Some(found.ok_or_else(|| format!("nome desconhecido: {value}"))?);
            }
            "--dispositivo" if device.is_none() => device = Some((*value).to_string()),
            other => return Err(format!("opção não reconhecida: {other}")),
        }
        rest = tail;
    }
    match rest.first() {
        Some(extra) => Err(format!("argumento sem valor ou sobrando: {extra}")),
        None => Ok((target, device)),
    }
}

/// O executável não abre console; usa o do processo pai quando a saída não foi redirecionada.
pub fn attach_console() {
    // SAFETY: sem pré-condições.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| h.0.is_null() || h.is_invalid()) {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

pub fn print(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

pub fn error(text: &str) {
    let _ = writeln!(std::io::stderr(), "ditado: {text}");
}

pub fn transcribe(path: &std::path::Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (samples, rate) = audio::parse_wav(&bytes)?;
    let mut resampler = audio::Resampler::new(rate);
    let mut pcm = Vec::new();
    resampler.push(&samples, &mut pcm);
    resampler.finish(&mut pcm);
    let (config, _) = crate::config::load();
    let models = engine::load(config.threads)?;
    engine::transcribe(
        &models,
        &config.idioma,
        &crate::vocab::Vocab::parse(&config.vocabulario),
        &pcm,
    )
}

fn read_devices() -> Result<Vec<openlogi::Device>, String> {
    let doc = openlogi::parse(&openlogi::read(&openlogi::path())?)?;
    let (config, _) = crate::config::load();
    Ok(openlogi::devices(&doc, &config.atalho_openlogi))
}

pub fn list() -> Result<String, String> {
    let devices = read_devices()?;
    let mut out = vec![format!(
        "Configuração do OpenLogi: {}",
        openlogi::path().display()
    )];
    if devices.is_empty() {
        out.push("Nenhum mouse encontrado nela.".into());
    }
    for d in devices {
        out.push(format!("\n{} [{}]", d.name, d.key));
        for (title, entries) in [
            ("Anel de ações", &d.slots),
            ("Segurar para falar", &d.buttons),
        ] {
            out.push(format!("  {title}:"));
            for e in entries {
                let mark = if e.ours { "  <- Ditado" } else { "" };
                out.push(format!("    {:<14} {}{mark}", e.target.id(), e.current));
            }
        }
        out.extend(d.warnings.iter().map(|w| format!("  Atenção: {w}")));
    }
    Ok(out.join("\n"))
}

pub fn link(target: Target, device: Option<String>) -> Result<String, String> {
    let device = match device {
        Some(d) => d,
        None => {
            let mut all = read_devices()?;
            match all.len() {
                1 => all.remove(0).key,
                0 => return Err("nenhum mouse encontrado no config.toml do OpenLogi".into()),
                _ => {
                    let keys: Vec<String> = all
                        .iter()
                        .map(|d| format!("{} ({})", d.key, d.name))
                        .collect();
                    return Err(format!(
                        "há mais de um mouse; use --dispositivo com um de: {}",
                        keys.join(", ")
                    ));
                }
            }
        }
    };
    openlogi::do_link(&device, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Command, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn commands() {
        assert_eq!(p(""), Ok(Command::Run { open: true }));
        assert_eq!(p("--segundo-plano"), Ok(Command::Run { open: false }));
        assert_eq!(p("alternar"), Ok(Command::Control(Control::Alternar)));
        assert_eq!(
            p("transcrever a.wav"),
            Ok(Command::Transcribe("a.wav".into()))
        );
        assert_eq!(
            p("openlogi vincular --anel Left"),
            Ok(Command::Link {
                target: Target::Slot("Left"),
                device: None
            })
        );
        assert_eq!(
            p("openlogi vincular --botao back --dispositivo serial:x"),
            Ok(Command::Link {
                target: Target::Button("Back"),
                device: Some("serial:x".into())
            })
        );
        assert_eq!(p("openlogi remover"), Ok(Command::Unlink(None)));
        for bad in [
            "xyz",
            "alternar agora",
            "transcrever",
            "openlogi vincular",
            "openlogi vincular --anel Nada",
            "openlogi vincular --botao LeftClick",
            "openlogi vincular --anel Left --botao Back",
            "openlogi vincular --anel",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }
}
