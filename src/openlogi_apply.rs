//! Faz o agente do OpenLogi reler a configuração. Ele não observa o arquivo; o caminho é
//! `openlogi api dpi --device <id> --set <atual> --save`, que grava e chama `reload_config`
//! mesmo sem mudança de valor. Nunca encerramos processos do OpenLogi.

use std::io::Read as _;
use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use toml_edit::{DocumentMut, Item};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const RESTART: &str =
    "Reinicie o OpenLogi (menu da bandeja > Sair e abra de novo) para a mudança valer.";

pub fn apply(doc: &DocumentMut) -> String {
    // Em modo de teste o arquivo não é o do OpenLogi em execução: nunca chamar a CLI.
    if std::env::var_os("DITADO_OPENLOGI_CONFIG").is_some() {
        return format!("Modo de teste: a CLI do OpenLogi não foi chamada. {RESTART}");
    }
    let Some(agent) = running_agent() else {
        return "O OpenLogi não está em execução; a mudança vale quando ele abrir.".into();
    };
    match reload(agent, doc) {
        Ok(()) => "O OpenLogi já recarregou a configuração.".into(),
        Err(e) => {
            crate::util::log(&format!("recarga do OpenLogi falhou: {e}"));
            RESTART.into()
        }
    }
}

/// Caminho do `openlogi-agent.exe` em execução, ou o registrado para iniciar com o Windows.
fn running_agent() -> Option<PathBuf> {
    let mut found = None;
    let mut running = false;
    // SAFETY: a estrutura tem `dwSize` preenchido; o snapshot é fechado.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(snapshot, &mut entry).is_ok();
        while next {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            if String::from_utf16_lossy(&entry.szExeFile[..len])
                .eq_ignore_ascii_case("openlogi-agent.exe")
            {
                running = true;
                found = crate::util::process_path(entry.th32ProcessID);
                break;
            }
            next = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    if !running {
        return None;
    }
    found.or_else(|| {
        let run = crate::autostart::read("OpenLogiAgent")?;
        let exe = match run.strip_prefix('"') {
            Some(rest) => rest.split('"').next()?,
            None => &run,
        };
        Some(PathBuf::from(exe))
    })
}

fn run(cli: &std::path::Path, args: &[&str]) -> Result<Value, String> {
    let mut child = Command::new(cli)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().ok_or("sem saída")?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if start.elapsed() > Duration::from_secs(10) {
            // o filho é nosso
            let _ = child.kill();
            return Err("a CLI do OpenLogi demorou demais".into());
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let out = reader.join().map_err(|_| "falha ao ler a CLI")?;
    let json: Value =
        serde_json::from_str(out.trim()).map_err(|e| format!("resposta inválida: {e}"))?;
    if json["ok"].as_bool() == Some(true) {
        Ok(json["data"].clone())
    } else {
        Err(json["error"]["message"]
            .as_str()
            .unwrap_or("erro da CLI")
            .to_string())
    }
}

/// Um mouse conectado que o config conhece: (id da CLI, DPI salvo).
pub fn pick_mouse(devices: &Value, doc: &DocumentMut) -> Option<(String, Option<i64>)> {
    let known = doc.get("devices").and_then(Item::as_table_like);
    let mice: Vec<&Value> = devices["devices"]
        .as_array()?
        .iter()
        .filter(|d| d["kind"] == "mouse" && d["online"] == true && d["id"].is_string())
        .collect();
    for mouse in &mice {
        let saved = known.and_then(|t| {
            t.iter().find(|(_, dev)| {
                let identity = dev.get("identity");
                ["display_name", "codename"].iter().any(|k| {
                    identity.and_then(|i| i.get(k)).and_then(Item::as_str) == mouse["name"].as_str()
                })
            })
        });
        if let Some((_, dev)) = saved {
            let dpi = dev.get("dpi").and_then(Item::as_integer);
            return Some((mouse["id"].as_str()?.to_string(), dpi));
        }
    }
    Some((mice.first()?["id"].as_str()?.to_string(), None))
}

fn reload(agent: PathBuf, doc: &DocumentMut) -> Result<(), String> {
    let cli = agent
        .parent()
        .ok_or("caminho do agente")?
        .join("bin")
        .join("openlogi.exe");
    let devices = run(&cli, &["api", "devices"])?;
    let (id, saved) = pick_mouse(&devices, doc).ok_or("nenhum mouse conectado")?;
    // Prefere o DPI já salvo, para não alterar a preferência; senão, o atual do mouse.
    let dpi = match saved {
        Some(v) => v,
        None => run(&cli, &["api", "dpi", "--device", &id])?["current"]
            .as_i64()
            .ok_or("DPI atual desconhecido")?,
    };
    let data = run(
        &cli,
        &[
            "api",
            "dpi",
            "--device",
            &id,
            "--set",
            &dpi.to_string(),
            "--save",
        ],
    )?;
    if data["persistence"] == "saved" {
        Ok(())
    } else {
        Err("a CLI não confirmou a recarga".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_online_mouse_known_to_the_config() {
        let devices: Value = serde_json::from_str(
            r#"{"inventory":"ready","devices":[
                {"id":"direct 046d:b377","name":"Pebble Keys 2 K380s","kind":"keyboard","online":true},
                {"id":"direct 046d:0001","name":"Outro","kind":"mouse","online":true},
                {"id":"direct 046d:b034","name":"MX Master 3S","kind":"mouse","online":true}]}"#,
        )
        .unwrap();
        let doc = crate::openlogi::parse(crate::openlogi::tests::FIXTURE).unwrap();
        assert_eq!(
            pick_mouse(&devices, &doc),
            Some(("direct 046d:b034".into(), Some(2800)))
        );
        assert_eq!(pick_mouse(&serde_json::json!({"devices": []}), &doc), None);
    }
}
