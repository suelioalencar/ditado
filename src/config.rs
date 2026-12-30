//! %APPDATA%\Ditado\config.toml — tolera campos ausentes e nunca apaga um arquivo corrompido.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Digitar,
    Colar,
}

/// O que havia no OpenLogi antes de o Ditado vincular um botão ou espaço do anel.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub arquivo: String,
    pub dispositivo: String,
    /// "botao" ou "anel".
    pub tipo: String,
    pub alvo: String,
    pub atalho: String,
    /// Valor anterior em TOML (`v = …`); ausente se não havia nada.
    pub anterior: Option<String>,
    /// O Ditado precisou escrever o anel padrão inteiro.
    pub criou_anel: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub idioma: String,
    /// Vazio = microfone padrão do Windows.
    pub microfone: String,
    pub insercao: Mode,
    pub espaco_final: bool,
    /// Escreve no campo enquanto a pessoa fala (só no modo digitar).
    pub ao_vivo: bool,
    /// Segundos sem palavras novas para encerrar e inserir sozinho; 0 desliga.
    pub silencio_segundos: f32,
    pub atalho: String,
    pub atalho_ativo: bool,
    pub atalho_openlogi: String,
    pub threads: usize,
    /// Palavras preferidas e trocas; ver `vocab`.
    pub vocabulario: String,
    /// Ícone perto do relógio.
    pub mostrar_bandeja: bool,
    /// Centro da barra em fração da tela (x, y); ausente = embaixo, no meio.
    pub posicao: Option<[f32; 2]>,
    pub vinculos_openlogi: Vec<Link>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            idioma: "pt".into(),
            microfone: String::new(),
            insercao: Mode::Digitar,
            espaco_final: true,
            silencio_segundos: 3.0,
            ao_vivo: true,
            atalho: "Ctrl+Alt+Space".into(),
            atalho_ativo: true,
            atalho_openlogi: "F20".into(),
            threads: 4,
            vocabulario: String::new(),
            mostrar_bandeja: true,
            posicao: None,
            vinculos_openlogi: Vec::new(),
        }
    }
}

pub const LANGUAGES: [(&str, &str); 4] = [
    ("pt", "Português"),
    ("en", "English"),
    ("es", "Español"),
    ("it", "Italiano"),
];

pub fn path() -> PathBuf {
    // Teste nunca lê nem grava a configuração de quem usa o programa.
    if cfg!(test) {
        let dir = format!("ditado-teste-{}", std::process::id());
        return std::env::temp_dir().join(dir).join("config.toml");
    }
    let dir = std::env::var_os("DITADO_CONFIG_DIR").map_or_else(
        || PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Ditado"),
        PathBuf::from,
    );
    dir.join("config.toml")
}

/// Carrega; o segundo valor é um aviso para o usuário.
pub fn load_from(path: &Path) -> (Config, Option<String>) {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), None),
        Err(e) => {
            return (
                Config::default(),
                Some(format!("Não foi possível ler a configuração: {e}")),
            );
        }
    };
    let parsed = String::from_utf8(text)
        .map_err(|e| e.to_string())
        .and_then(|t| {
            toml::from_str::<Config>(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
        });
    match parsed {
        Ok(mut c) => {
            if !LANGUAGES.iter().any(|(code, _)| *code == c.idioma) {
                c.idioma = "pt".into();
            }
            (c, None)
        }
        Err(_) => {
            let mut bak = path.with_extension("toml.bak");
            if bak.exists() {
                bak = path.with_extension(format!("toml.{}.bak", crate::util::timestamp()));
            }
            let warning = match std::fs::rename(path, &bak) {
                Ok(()) => format!(
                    "A configuração estava inválida e foi renomeada para {}. Usando o padrão.",
                    bak.file_name().unwrap_or_default().to_string_lossy()
                ),
                Err(e) => format!("A configuração está inválida e não pôde ser renomeada: {e}"),
            };
            (Config::default(), Some(warning))
        }
    }
}

pub fn save_to(path: &Path, config: &Config) -> Result<(), String> {
    let text = toml::to_string_pretty(config).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| e.to_string())
}

pub fn load() -> (Config, Option<String>) {
    load_from(&path())
}

/// Relê do disco, aplica a mudança e grava (a linha de comando também escreve neste arquivo).
pub fn update(change: impl FnOnce(&mut Config)) -> Result<Config, String> {
    let path = path();
    let (mut config, _) = load_from(&path);
    change(&mut config);
    save_to(&path, &config)?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ditado-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    #[test]
    fn missing_fields_use_defaults_and_roundtrip() {
        let p = temp("partial");
        std::fs::write(&p, "idioma = \"es\"\ncampo_desconhecido = 1\n").unwrap();
        let (c, warn) = load_from(&p);
        assert!(warn.is_none());
        assert_eq!(
            (
                c.idioma.as_str(),
                c.atalho_openlogi.as_str(),
                c.espaco_final
            ),
            ("es", "F20", true)
        );
        save_to(&p, &c).unwrap();
        assert_eq!(load_from(&p).0, c);
    }

    #[test]
    fn corrupt_file_is_renamed_not_overwritten() {
        let p = temp("corrupt");
        std::fs::write(&p, "idioma = [").unwrap();
        let (c, warn) = load_from(&p);
        assert_eq!(c, Config::default());
        assert!(warn.is_some() && !p.exists());
        assert_eq!(
            std::fs::read_to_string(p.with_extension("toml.bak")).unwrap(),
            "idioma = ["
        );
    }
}
